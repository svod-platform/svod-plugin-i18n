mod catalog;
mod locale;
mod response;

use std::{path::Path, sync::Arc};

use axum::{
    Json, Router, extract::State, http::HeaderMap, middleware, response::IntoResponse, routing::get,
};
use svod_kernel::{
    AppState,
    platform::{Platform, Port},
    plugin::{Plugin, PluginManifest},
};
use svod_plugin_host::Registry;
use utoipa::OpenApi;

use catalog::{Catalogs, Dictionary};
use locale::Preferences;

svod_kernel::port!(Catalogs, "I18nCatalogs");

pub struct I18nPlugin;

#[async_trait::async_trait]
impl Plugin for I18nPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "i18n",
            version: env!("CARGO_PKG_VERSION"),
            kernel: "0.4",
            name: "Internationalization",
            deps: &[],
            default_enabled: true,
            requires: &[],
            provides: &[Catalogs::NAME],
            features: &["i18n"],
        }
    }

    async fn provide_ports(&self, platform: &mut Platform) -> anyhow::Result<()> {
        let path = std::env::var_os("SVOD_I18N_CATALOG_FILE").filter(|path| !path.is_empty());
        platform.provide(Arc::new(Catalogs::load(path.as_deref().map(Path::new))?));
        Ok(())
    }

    fn routes(&self) -> Router<AppState> {
        Router::new().route("/i18n/dictionary", get(dictionary))
    }

    fn openapi(&self) -> Option<utoipa::openapi::OpenApi> {
        Some(Api::openapi())
    }
}

/// Resolve messages only for the package currently bound to this connection.
pub fn interface_messages(
    state: &AppState,
    headers: &HeaderMap,
    connection: &svod_plugin_host::Connection,
) -> std::collections::BTreeMap<String, String> {
    state.require::<Catalogs>().interface_messages(
        &Preferences::from_headers(headers),
        &connection.id,
        &connection.package,
    )
}

/// Localize presentation text in the product API when the i18n plugin is enabled.
pub fn layer(router: Router, state: &AppState) -> Router {
    let Some(catalogs) = state.get::<Catalogs>() else {
        return router;
    };
    router.layer(middleware::from_fn_with_state(
        response::LayerState {
            catalogs,
            registry: state.get::<Registry>(),
        },
        response::localize,
    ))
}

#[derive(OpenApi)]
#[openapi(paths(dictionary), components(schemas(Dictionary)))]
struct Api;

#[utoipa::path(
    get, path = "/api/v1/i18n/dictionary", tag = "Internationalization",
    params(("Accept-Language" = Option<String>, Header, description = "Preferred language; English is the fallback")),
    responses((status = 200, description = "Platform interface messages only", body = Dictionary,
        headers(("Content-Language" = String), ("Vary" = String))))
)]
async fn dictionary(State(state): State<AppState>, headers: HeaderMap) -> axum::response::Response {
    let catalogs = state.require::<Catalogs>();
    let dictionary = catalogs.dictionary(&Preferences::from_headers(&headers));
    let mut response = Json(dictionary).into_response();
    if let Ok(language) = dictionary.locale.parse() {
        response::set_language(response.headers_mut(), language);
    }
    response
}

#[cfg(test)]
mod tests;
