use std::{
    collections::VecDeque,
    pin::Pin,
    task::{Context, Poll},
};

use axum::{
    body::{Body, Bytes, to_bytes},
    http::{HeaderValue, Request, StatusCode, header},
    response::IntoResponse,
};
use http_body::{Body as HttpBody, Frame, SizeHint};
use serde_json::{Value, json};
use svod_kernel::error::AppError;
use tower::ServiceExt;

use super::*;

async fn app() -> anyhow::Result<Router> {
    let mut platform = Platform::new();
    // Use the built-in catalogs in tests regardless of the developer's environment.
    platform.provide(Arc::new(Catalogs::load(None)?));
    let state = Arc::new(platform);
    let router = I18nPlugin
        .routes()
        .route(
            "/limited",
            get(|| async {
                let mut response = AppError::RateLimited(17).into_response();
                response
                    .headers_mut()
                    .insert(header::VARY, HeaderValue::from_static("Origin"));
                response
            }),
        )
        .route(
            "/invalid",
            get(|| async {
                AppError::BadRequestWithDetails(
                    "Could not parse request address: check the identifier".into(),
                    vec!["invalid UUID: provided value".into()],
                )
            }),
        )
        .route(
            "/data",
            get(|| async {
                Json(json!({"error":"Authentication required","message":"Changes saved"}))
            }),
        )
        .route(
            "/stream",
            get(|| async {
                let mut trailers = HeaderMap::new();
                trailers.insert("x-result", axum::http::HeaderValue::from_static("complete"));
                let body = Body::new(JsonFrames(VecDeque::from([
                    Frame::data(Bytes::from_static(b"{\"error\":")),
                    Frame::data(Bytes::from_static(b"\"Authentication required\"}")),
                    Frame::trailers(trailers),
                ])));
                (
                    StatusCode::UNAUTHORIZED,
                    [(header::CONTENT_TYPE, "application/json")],
                    body,
                )
            }),
        )
        .with_state(state.clone());
    Ok(layer(router, &state))
}

async fn call(
    router: Router,
    path: &str,
    languages: &[&str],
) -> anyhow::Result<axum::response::Response> {
    let mut builder = Request::builder().uri(path);
    for value in languages {
        builder = builder.header(header::ACCEPT_LANGUAGE, *value);
    }
    Ok(router.oneshot(builder.body(Body::empty())?).await?)
}

#[tokio::test]
async fn dictionary_negotiates_with_regional_fallback_weights_and_exclusions() -> anyhow::Result<()>
{
    let router = app().await?;
    let russian: Value = serde_json::from_str(include_str!("../locales/ru.json"))?;
    for (languages, locale) in [
        (&[][..], "en"),
        (&["xx;q=0.9, RU-RU;q=0.8", "en;q=0.5"][..], "ru"),
        (&["ru;q=0, *;q=1"][..], "en"),
        (&["*;q=1, ru;q=0.9, en;q=0.1"][..], "ru"),
        (&["ru-RU;q=1, ru;q=0"][..], "en"),
        (&["ru;q=1.5, ??, en-US"][..], "en"),
        (&["xx-XX"][..], "en"),
    ] {
        let res = call(router.clone(), "/i18n/dictionary", languages).await?;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[header::CONTENT_LANGUAGE], locale);
        assert_eq!(res.headers()[header::VARY], "Accept-Language");
        let body: Value = serde_json::from_slice(&to_bytes(res.into_body(), 64 * 1024).await?)?;
        assert_eq!(body["locale"], locale);
        let expected = if locale == "ru" {
            russian["action.save"].as_str()
        } else {
            Some("Save")
        };
        assert_eq!(body["messages"]["action.save"].as_str(), expected);
    }
    Ok(())
}

#[tokio::test]
async fn errors_keep_status_retry_cache_variants_and_diagnostics() -> anyhow::Result<()> {
    let router = app().await?;
    let dictionary: Value = serde_json::from_str(include_str!("../locales/ru.json"))?;
    let english = call(router.clone(), "/limited", &[]).await?;
    assert_eq!(english.headers()[header::CONTENT_LANGUAGE], "en");
    assert_eq!(
        to_bytes(english.into_body(), 4096).await?.as_ref(),
        br#"{"error":"Execution limit exceeded"}"#
    );

    let russian = call(router.clone(), "/limited", &["ru"]).await?;
    assert_eq!(russian.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(russian.headers()[header::RETRY_AFTER], "17");
    assert_eq!(russian.headers()[header::CONTENT_LANGUAGE], "ru");
    let vary: Vec<_> = russian
        .headers()
        .get_all(header::VARY)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect();
    assert_eq!(vary, ["Origin", "Accept-Language"]);
    let body: Value = serde_json::from_slice(&to_bytes(russian.into_body(), 4096).await?)?;
    assert_eq!(body["error"], dictionary["error.rate_limited"]);

    let invalid = call(router, "/invalid", &["ru"]).await?;
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    let body: Value = serde_json::from_slice(&to_bytes(invalid.into_body(), 4096).await?)?;
    assert_eq!(body["details"], json!(["invalid UUID: provided value"]));
    assert_eq!(body["error"], dictionary["error.invalid_path"]);
    Ok(())
}

#[tokio::test]
async fn layer_without_installed_plugin_preserves_the_original_api() -> anyhow::Result<()> {
    let state = Arc::new(Platform::new());
    let api = Router::new().route("/forbidden", get(|| async { AppError::Forbidden }));
    let response = call(layer(api, &state), "/forbidden", &["ru"]).await?;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(!response.headers().contains_key(header::CONTENT_LANGUAGE));
    assert_eq!(
        to_bytes(response.into_body(), 4096).await?.as_ref(),
        br#"{"error":"Insufficient permissions for this action"}"#,
    );
    Ok(())
}

struct JsonFrames(VecDeque<Frame<Bytes>>);

impl HttpBody for JsonFrames {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        Poll::Ready(self.0.pop_front().map(Ok))
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(
            self.0
                .iter()
                .filter_map(Frame::data_ref)
                .map(|data| data.len() as u64)
                .sum(),
        )
    }
}

#[tokio::test]
async fn leaves_json_data_and_multiframe_responses_untouched() -> anyhow::Result<()> {
    let router = app().await?;
    let data = call(router.clone(), "/data", &["ru"]).await?;
    assert!(!data.headers().contains_key(header::CONTENT_LANGUAGE));
    let data: Value = serde_json::from_slice(&to_bytes(data.into_body(), 4096).await?)?;
    assert_eq!(
        data,
        json!({"error":"Authentication required", "message":"Changes saved"})
    );

    let stream = call(router, "/stream", &["ru"]).await?;
    assert_eq!(stream.status(), StatusCode::UNAUTHORIZED);
    assert!(!stream.headers().contains_key(header::CONTENT_LANGUAGE));
    let mut body = stream.into_body();
    for expected in [b"{\"error\":".as_slice(), b"\"Authentication required\"}"] {
        let frame = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx))
            .await
            .transpose()?
            .ok_or_else(|| anyhow::anyhow!("Missing data frame"))?;
        assert_eq!(frame.data_ref().map(|data| data.as_ref()), Some(expected));
    }
    let frame = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx))
        .await
        .transpose()?
        .ok_or_else(|| anyhow::anyhow!("Missing trailer frame"))?;
    assert_eq!(
        frame
            .trailers_ref()
            .and_then(|headers| headers.get("x-result"))
            .and_then(|value| value.to_str().ok()),
        Some("complete")
    );
    Ok(())
}
