# svod-plugin-i18n

Locale negotiation, built-in English and Russian platform dictionaries, and opt-in dynamic plugin message catalogs for SVOD. Localize presentation text without translating domain records or changing HTTP status codes.

## Integrate

Register in your product's plugin list:

```rust
Box::new(svod_plugin_i18n::I18nPlugin),
```

Manifest ID `i18n`, kernel 0.4. The dictionary route is installed with the plugin. To localize API error responses and marked command messages, also use the exported `svod_plugin_i18n::layer` in your `Product::layer()` implementation:

```rust
fn layer(&self, api: axum::Router, state: &svod_kernel::AppState) -> axum::Router {
    svod_plugin_i18n::layer(api, state)
}
```

The layer passes the router through when the plugin is absent.

## First request

```sh
curl -H 'Accept-Language: ru-RU, en;q=0.8' \
  http://localhost:3000/api/v1/i18n/dictionary
```

Use the running product's actual origin. The response includes `locale` and a map of platform message keys; the English catalog is the fallback. See the [integration guide](docs/guide.md) for HTTP caching behavior, dynamic package-scoped catalogs and translation limits.

## Build from source

Use stable Rust (edition 2024). On Debian/Ubuntu install native prerequisites with `sudo apt-get install libpq-dev protobuf-compiler`. Cargo uses sibling path dependencies, including optional dependencies of transitive manifests. Check out a mutually compatible set of SVOD revisions in the same parent directory:

```sh
for repo in svod-kernel svod-tracing svod-plugin-host svod-plugin-rbac svod-plugin-sdk svod-plugin-protocol svod-plugin-auth svod-plugin-notifications svod-plugin-i18n; do
  git clone "https://github.com/svod-platform/$repo.git"
done
cd svod-plugin-i18n
cargo test
```

Add the crate to a sibling product checkout:

```toml
svod-plugin-i18n = { version = "0.4", path = "../svod-plugin-i18n" }
```

See the [SVOD platform overview](https://github.com/svod-platform) for the architecture and other modules.

See the [SVOD workspace setup and dependency map](https://github.com/svod-platform/.github/blob/main/docs/workspace.md) for the full source checkout.

## License

Licensed under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE) for attribution.

Applications built on SVOD may optionally include the attribution **Powered by SVOD**.
