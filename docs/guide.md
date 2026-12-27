# Internationalization integration guide

## Locale negotiation and platform messages

Request `GET /api/v1/i18n/dictionary` with the HTTP `Accept-Language` header. The plugin negotiates a supported locale using quality weights, regional fallback and exclusions, with English as the final fallback. For example `ru-RU` selects `ru`, while unsupported `xx-XX` falls back to `en`. The result shape is:

```json
{
  "locale": "ru",
  "messages": {
    "action.save": "Сохранить"
  }
}
```

The example shows one entry; the endpoint returns the entire selected platform dictionary. Responses include `Content-Language` and `Vary: Accept-Language`. Do not cache a response across language preferences without honoring these headers.

The built-in [English catalog](../locales/en.json) declares interface messages and stock error definitions; the [Russian catalog](../locales/ru.json) must contain exactly the same message keys. Edit both when adding new platform messages. Built-in language negotiation uses en and ru; adding another language for a dynamic plugin does not add it to the platform dictionary endpoint.

## Optional deployment catalog

Set the following environment variable before product startup:

| Variable | Meaning |
| --- | --- |
| `SVOD_I18N_CATALOG_FILE` | Optional path to a regular JSON catalog file (maximum 512 KiB). Unset/empty uses built-in catalogs only. |

Use [the provided sample](../locales/example-plugin-fr.json), or create a file like:

```json
{
  "catalogs": [
    {
      "connection": "reports-east",
      "package": "reports",
      "locale": "fr",
      "messages": {"report.saved": "Rapport enregistré"},
      "errors": {"error.plugin_parameters": "Paramètres du rapport non valides"}
    }
  ]
}
```

Copy it to a deployment-specific path and set `export SVOD_I18N_CATALOG_FILE=/path/to/catalog.json` before starting the host. Each entry is specific to the dynamic connection and package pair; register distinct entries for distinct locales. Locale tags must be lowercase, valid tags, and not en (which is built in). Empty catalogs, blank text, duplicate locale scopes, inconsistent packages for one connection, unsupported error overrides and malformed data fail initialization. The file is loaded at startup, not requested per HTTP call.

Translations are selected only for the package currently bound to that connection. A dynamic plugin UI can use the exported `interface_messages(state, headers, connection)` integration function to obtain scoped interface messages alongside the platform dictionary. Only the matching connection/package translations are visible; do not call this helper when i18n is disabled, because it requires the catalog port. The dynamic connection IDs must not be derived from an unverified caller-provided package name.

## Localizing responses

Registering the plugin publishes the dictionary. Applying the layer as described in the README enables response localization. The layer translates recognized stock error strings paired with their expected HTTP status and preserves the HTTP status, retry headers, unrelated JSON fields and diagnostics. It does not translate arbitrary API payloads.

For a marked successful dynamic command response, the command can include an explicit presentation marker:

```json
{
  "message": "Report saved",
  "_i18n": {"field":"message","key":"report.saved"},
  "data": {"recordId": "123"}
}
```

The response layer recognizes an authorized matching connection for POST command routes under `/plugin-host/connections/{id}/commands/{command}` and localizes the marked message or error field when applicable. It supports scoped errors on dynamic command and extension routes. It rechecks current connection binding after execution; if the binding changed, scoped translation is not applied. Custom catalogs cannot override platform permission errors.

Localization is intentionally narrow: only eligible single-frame JSON responses of at most 64 KiB are inspected. Encoded, streamed, already localized and integrity-tagged responses are passed through, as are ordinary successful data responses. Domain data, error details and large/streaming payloads are not rewritten. If content is changed, stale Content-Length is removed; language and Vary headers describe the resulting presentation.

## Tests

`cargo test` exercises weighted negotiation, regional fallback, exclusions, unchanged domain data, scoped connection/package overrides, malformed catalogs, response status/headers and streaming preservation. See [src/tests.rs](../src/tests.rs) and [src/catalog_tests.rs](../src/catalog_tests.rs).
