use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use serde_json::{Value, json};

use super::*;
use crate::response::translate;

fn prefs(value: &'static str) -> Preferences {
    let mut headers = HeaderMap::new();
    headers.insert(header::ACCEPT_LANGUAGE, HeaderValue::from_static(value));
    Preferences::from_headers(&headers)
}

const EXAMPLE_FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/locales/example-plugin-fr.json"
);

fn config(locale: &str) -> Result<Value> {
    let mut example: Value =
        serde_json::from_str(include_str!("../locales/example-plugin-fr.json"))?;
    example["catalogs"][0]["locale"] = json!(locale);
    Ok(example)
}

#[test]
fn dynamic_catalog_is_connection_and_package_scoped_and_opt_in() -> Result<()> {
    let catalogs = Catalogs::load(Some(Path::new(EXAMPLE_FILE)))?;
    let example = config("fr")?;
    assert!(catalogs.scoped("reports-west", "reports").is_none());
    assert!(catalogs.scoped("reports-east", "billing").is_none());
    assert_eq!(catalogs.dictionary(&prefs("fr-FR")).locale, "en");

    let scope = catalogs.scoped("reports-east", "reports");
    let preferences = prefs("fr-FR, ru;q=0.9");
    let messages = catalogs.interface_messages(&preferences, "reports-east", "reports");
    assert_eq!(
        messages["report.saved"],
        example["catalogs"][0]["messages"]["report.saved"]
    );
    assert_eq!(
        messages["action.save"],
        catalogs.dictionary(&prefs("ru")).messages["action.save"]
    );
    for (id, package) in [("reports-east", "billing"), ("reports-west", "reports")] {
        assert!(
            !catalogs
                .interface_messages(&preferences, id, package)
                .contains_key("report.saved")
        );
    }
    let bytes = br#"{"message":"Report saved","_i18n":{"field":"message","key":"report.saved"},"data":{"message":"Report saved","amount":1234567890123456789012345}}"#;
    let (language, body) =
        translate(&catalogs, scope, true, StatusCode::OK, &preferences, bytes)
            .ok_or_else(|| anyhow::anyhow!("Expected a localized command message"))?;
    assert_eq!(language, "fr");
    let body = body.ok_or_else(|| anyhow::anyhow!("Expected translated bytes"))?;
    assert!(std::str::from_utf8(&body)?.contains("1234567890123456789012345"));
    let value: Value = serde_json::from_slice(&body)?;
    assert_eq!(
        value["message"],
        example["catalogs"][0]["messages"]["report.saved"]
    );
    assert_eq!(value["data"]["message"], "Report saved");
    assert!(translate(&catalogs, scope, false, StatusCode::OK, &preferences, bytes).is_none());
    assert!(translate(&catalogs, None, true, StatusCode::OK, &preferences, bytes).is_none());
    assert!(
        translate(
            &catalogs,
            scope,
            true,
            StatusCode::OK,
            &preferences,
            br#"{"message":"Report saved"}"#
        )
        .is_none()
    );

    let same = translate(&catalogs, scope, true, StatusCode::OK, &prefs("de"), bytes);
    assert_eq!(same, Some((HeaderValue::from_static("en"), None)));
    let expected_error = example["catalogs"][0]["errors"]["error.plugin_parameters"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Missing error translation in the example catalog"))?;
    assert_eq!(
        catalogs.error(400, "Plugin rejected parameters", scope, &preferences),
        Some(("fr", expected_error))
    );
    let russian = catalogs.dictionary(&prefs("ru"));
    assert_eq!(
        catalogs.error(400, "Plugin rejected parameters", None, &preferences),
        Some(("ru", russian.messages["error.plugin_parameters"].as_str())),
    );
    assert_eq!(
        catalogs.error(
            403,
            "Insufficient permissions for this action",
            scope,
            &preferences
        ),
        Some(("ru", russian.messages["error.forbidden"].as_str())),
    );
    assert!(
        catalogs
            .error(409, "Customer record changed", scope, &preferences)
            .is_none()
    );
    Ok(())
}

#[test]
fn rejects_overrides_of_platform_permissions_or_english_and_duplicate_scopes() -> Result<()> {
    let mut unauthorized = config("fr")?;
    unauthorized["catalogs"][0]["errors"] = json!({"error.forbidden": "Granted"});
    assert!(
        Catalogs::load(None)?
            .add_dynamic(serde_json::from_value(unauthorized)?)
            .is_err()
    );
    assert!(
        Catalogs::load(None)?
            .add_dynamic(serde_json::from_value(config("en")?)?)
            .is_err()
    );
    assert!(
        Catalogs::load(None)?
            .add_dynamic(serde_json::from_value(config("../ru")?)?)
            .is_err()
    );

    let mut catalog = Catalogs::load(Some(Path::new(EXAMPLE_FILE)))?;
    assert!(
        catalog
            .add_dynamic(serde_json::from_value(config("fr")?)?)
            .is_err()
    );
    let mut wrong_package = config("ru")?;
    wrong_package["catalogs"][0]["package"] = json!("billing");
    assert!(
        catalog
            .add_dynamic(serde_json::from_value(wrong_package)?)
            .is_err()
    );
    Ok(())
}
