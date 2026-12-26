use std::{
    collections::BTreeMap,
    future::poll_fn,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::Response,
};
use http_body::{Body as HttpBody, Frame, SizeHint};
use serde::Deserialize;
use serde_json::value::{RawValue, to_raw_value};
use svod_plugin_host::{Connection, Registry};

use crate::{
    catalog::{self, Catalogs, Locales},
    locale::Preferences,
};

const MAX_JSON_BYTES: u64 = 64 * 1024;

#[derive(Clone)]
pub(crate) struct LayerState {
    pub(crate) catalogs: Arc<Catalogs>,
    pub(crate) registry: Option<Arc<Registry>>,
}

pub(crate) async fn localize(
    axum::extract::State(state): axum::extract::State<LayerState>,
    request: Request,
    next: Next,
) -> Response {
    let accept_language = request.headers().get_all(header::ACCEPT_LANGUAGE);
    let mut languages = accept_language.iter().cloned();
    let first_language = languages.next();
    let other_languages: Vec<_> = languages.collect();
    let target = dynamic_target(&state, &request);
    let mut response = next.run(request).await;
    let command = target.as_ref().is_some_and(|(_, command)| *command);
    let status = response.status();
    let scoped = target.as_ref().and_then(|(connection, _)| {
        let current = state.registry.as_ref()?.snapshot();
        current
            .connections
            .get(&connection.id)
            .filter(|live| Arc::ptr_eq(live, connection))?;
        state.catalogs.scoped(&connection.id, &connection.package)
    });
    let Some(size) = inspectable(&response, command && scoped.is_some()) else {
        return response;
    };
    let body = response.body_mut();
    // Axum JSON is one ready frame. Leave pending and multi-frame bodies unbuffered.
    let Poll::Ready(Some(frame)) =
        poll_fn(|cx| Poll::Ready(Pin::new(&mut *body).poll_frame(cx))).await
    else {
        return response;
    };
    let frame = match frame {
        Ok(frame) if body.is_end_stream() => match frame.into_data() {
            Ok(bytes) => bytes,
            Err(frame) => {
                replay(body, Ok(frame), size);
                return response;
            }
        },
        other => {
            replay(body, other, size);
            return response;
        }
    };
    let replacement = (frame.len() as u64 <= MAX_JSON_BYTES)
        .then(|| {
            let preferences =
                Preferences::from_values(first_language.iter().chain(&other_languages));
            translate(
                &state.catalogs,
                scoped,
                command,
                status,
                &preferences,
                &frame,
            )
        })
        .flatten();
    let Some((language, translated)) = replacement else {
        *body = Body::from(frame);
        return response;
    };
    let changed = translated.is_some();
    *body = translated.map_or_else(|| Body::from(frame), Body::from);
    if changed {
        response.headers_mut().remove(header::CONTENT_LENGTH);
    }
    set_language(response.headers_mut(), language);
    response
}

fn dynamic_target(state: &LayerState, request: &Request) -> Option<(Arc<Connection>, bool)> {
    if request.method() != Method::POST {
        return None;
    }
    let path = request.uri().path();
    let mut parts = path
        .strip_prefix("/api/v1/")
        .or_else(|| path.strip_prefix('/'))?
        .split('/');
    let (connection, command) = match parts.next()? {
        "plugin-host" if parts.next()? == "connections" => {
            let id = parts.next()?;
            if parts.next()? != "commands" {
                return None;
            }
            (id, true)
        }
        "extensions" => (parts.next()?, false),
        _ => return None,
    };
    if parts.next()?.is_empty() || (!command && parts.next()?.is_empty()) || parts.next().is_some()
    {
        return None;
    }
    let expected = state.catalogs.package(connection)?;
    let snapshot = state.registry.as_ref()?.snapshot();
    let connection = snapshot.connections.get(connection)?;
    (connection.package == expected).then(|| (connection.clone(), command))
}

fn inspectable(response: &Response, command: bool) -> Option<u64> {
    let status = response.status();
    let headers = response.headers();
    if !(status.is_client_error()
        || status.is_server_error()
        || command && status == StatusCode::OK)
        || [
            header::CONTENT_LANGUAGE,
            header::CONTENT_ENCODING,
            header::CONTENT_RANGE,
            header::CONTENT_DISPOSITION,
            header::TRAILER,
            header::ETAG,
            header::HeaderName::from_static("content-md5"),
            header::HeaderName::from_static("content-digest"),
            header::HeaderName::from_static("repr-digest"),
            header::HeaderName::from_static("digest"),
        ]
        .iter()
        .any(|name| headers.contains_key(name))
        || !headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .split(';')
                    .next()
                    .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
            })
    {
        return None;
    }
    response
        .body()
        .size_hint()
        .exact()
        .filter(|size| (1..=MAX_JSON_BYTES).contains(size))
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum DisplayField {
    Message,
    Error,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    field: DisplayField,
    key: String,
}

pub(crate) fn translate(
    catalogs: &Catalogs,
    scoped: Option<&Locales>,
    command: bool,
    status: StatusCode,
    preferences: &Preferences,
    bytes: &[u8],
) -> Option<(HeaderValue, Option<Vec<u8>>)> {
    let fields: BTreeMap<String, &RawValue> = serde_json::from_slice(bytes).ok()?;
    let marker = if status == StatusCode::OK && command {
        Some(serde_json::from_str::<Marker>(fields.get("_i18n")?.get()).ok()?)
    } else if (status.is_client_error() || status.is_server_error())
        && fields
            .keys()
            .all(|key| matches!(key.as_str(), "error" | "details"))
    {
        None
    } else {
        return None;
    };
    let field = match marker.as_ref().map(|marker| &marker.field) {
        Some(DisplayField::Message) => "message",
        _ => "error",
    };
    let english: String = serde_json::from_str(fields.get(field)?.get()).ok()?;
    let (locale, text) = if let Some(marker) = marker {
        catalog::message(scoped?, &marker.key, &english, preferences)?
    } else {
        catalogs.error(status.as_u16(), &english, scoped, preferences)?
    };
    let language = HeaderValue::from_str(locale).ok()?;
    if text == english {
        return Some((language, None));
    }
    let text = to_raw_value(text).ok()?;
    let mut fields = fields;
    fields.insert(field.into(), text.as_ref());
    Some((language, Some(serde_json::to_vec(&fields).ok()?)))
}

pub(crate) fn set_language(headers: &mut HeaderMap, language: HeaderValue) {
    headers.insert(header::CONTENT_LANGUAGE, language);
    if !headers
        .get_all(header::VARY)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|value| {
            value.trim() == "*"
                || value
                    .trim()
                    .eq_ignore_ascii_case(header::ACCEPT_LANGUAGE.as_str())
        })
    {
        headers.append(header::VARY, HeaderValue::from_static("Accept-Language"));
    }
}

type BodyFrame = Result<Frame<Bytes>, axum::Error>;

fn replay(body: &mut Body, first: BodyFrame, size: u64) {
    let rest = std::mem::replace(body, Body::empty());
    *body = Body::new(Replay {
        first: Some(first),
        rest,
        size,
    });
}

struct Replay {
    first: Option<BodyFrame>,
    rest: Body,
    size: u64,
}

impl HttpBody for Replay {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<BodyFrame>> {
        if let Some(frame) = self.first.take() {
            return Poll::Ready(Some(frame));
        }
        Pin::new(&mut self.rest).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.first.is_none() && self.rest.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        if self.first.is_some() {
            SizeHint::with_exact(self.size)
        } else {
            self.rest.size_hint()
        }
    }
}
