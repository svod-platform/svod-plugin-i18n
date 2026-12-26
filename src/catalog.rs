use std::{collections::BTreeMap, fs::File, io::Read, path::Path};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::locale::{DEFAULT, Preferences, valid_tag};

const MAX_CATALOG_BYTES: u64 = 512 * 1024;
type Messages = BTreeMap<String, String>;
pub(crate) type Locales = BTreeMap<String, PluginMessages>;

#[derive(Serialize, ToSchema)]
pub(crate) struct Dictionary {
    pub(crate) locale: String,
    pub(crate) messages: BTreeMap<String, String>,
}

pub(crate) struct Catalogs {
    english: Dictionary,
    russian: Dictionary,
    stock: BTreeMap<u16, BTreeMap<String, StockMessage>>,
    dynamic: BTreeMap<String, Scope>,
}

struct StockMessage {
    key: String,
    scoped: bool,
}

struct Scope {
    package: String,
    locales: Locales,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct English {
    messages: Messages,
    errors: BTreeMap<String, EnglishError>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnglishError {
    status: u16,
    text: String,
    #[serde(default)]
    scoped: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    catalogs: Vec<DynamicCatalog>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DynamicCatalog {
    connection: String,
    package: String,
    locale: String,
    #[serde(default)]
    messages: Messages,
    #[serde(default)]
    errors: Messages,
}

pub(crate) struct PluginMessages {
    messages: Messages,
    errors: Messages,
}

impl Catalogs {
    pub(crate) fn load(path: Option<&Path>) -> Result<Self> {
        let English {
            mut messages,
            errors,
        } = serde_json::from_str(include_str!("../locales/en.json"))?;
        let mut stock = BTreeMap::<_, BTreeMap<_, _>>::new();
        for (key, error) in errors {
            ensure!(
                messages.insert(key.clone(), error.text.clone()).is_none(),
                "Duplicate platform message key {key}"
            );
            ensure!(
                stock
                    .entry(error.status)
                    .or_default()
                    .insert(
                        error.text,
                        StockMessage {
                            key,
                            scoped: error.scoped
                        }
                    )
                    .is_none(),
                "Duplicate platform error text for status {}",
                error.status
            );
        }
        let russian: Messages = serde_json::from_str(include_str!("../locales/ru.json"))?;
        ensure!(
            messages.keys().eq(russian.keys()),
            "English and Russian platform dictionary keys differ"
        );
        let mut catalogs = Self {
            english: Dictionary {
                locale: DEFAULT.into(),
                messages,
            },
            russian: Dictionary {
                locale: "ru".into(),
                messages: russian,
            },
            stock,
            dynamic: BTreeMap::new(),
        };
        if let Some(path) = path {
            catalogs
                .load_file(path)
                .with_context(|| format!("Invalid SVOD_I18N_CATALOG_FILE: {}", path.display()))?;
        }
        Ok(catalogs)
    }

    fn load_file(&mut self, path: &Path) -> Result<()> {
        ensure!(
            path.metadata()?.is_file(),
            "The catalog must be a regular file"
        );
        let file = File::open(path)?;
        let mut bytes = Vec::new();
        file.take(MAX_CATALOG_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_CATALOG_BYTES,
            "The catalog exceeds {MAX_CATALOG_BYTES} bytes"
        );
        self.add_dynamic(serde_json::from_slice(&bytes)?)
    }

    fn add_dynamic(&mut self, config: Config) -> Result<()> {
        for DynamicCatalog {
            connection,
            package,
            locale,
            messages,
            errors,
        } in config.catalogs
        {
            ensure!(
                valid_key(&connection) && valid_key(&package),
                "Invalid catalog connection or package name"
            );
            ensure!(
                valid_tag(&locale)
                    && !locale.bytes().any(|b| b.is_ascii_uppercase())
                    && locale != DEFAULT,
                "Invalid catalog locale {locale}; en is the built-in fallback"
            );
            ensure!(
                !messages.is_empty() || !errors.is_empty(),
                "Empty catalog for {connection} ({locale})"
            );
            for (key, text) in messages.iter().chain(&errors) {
                ensure!(
                    valid_key(key) && !text.trim().is_empty() && !text.contains('\0'),
                    "Invalid translation in catalog for {connection} ({locale})"
                );
            }
            for key in errors.keys() {
                ensure!(
                    self.stock
                        .values()
                        .flatten()
                        .any(|(_, error)| error.scoped && error.key == *key),
                    "Error key {key} cannot be overridden by a plugin catalog"
                );
            }
            let scope = self
                .dynamic
                .entry(connection.clone())
                .or_insert_with(|| Scope {
                    package: package.clone(),
                    locales: BTreeMap::new(),
                });
            ensure!(
                scope.package == package,
                "Multiple packages configured for connection {connection}"
            );
            ensure!(
                scope
                    .locales
                    .insert(locale.clone(), PluginMessages { messages, errors })
                    .is_none(),
                "Duplicate catalog for {connection} ({locale})"
            );
        }
        Ok(())
    }

    pub(crate) fn package(&self, connection: &str) -> Option<&str> {
        Some(&self.dynamic.get(connection)?.package)
    }

    pub(crate) fn scoped(&self, connection: &str, package: &str) -> Option<&Locales> {
        let scope = self.dynamic.get(connection)?;
        (scope.package == package).then_some(&scope.locales)
    }

    pub(crate) fn dictionary(&self, preferences: &Preferences) -> &Dictionary {
        match preferences.select([DEFAULT, "ru"].into_iter()) {
            "ru" => &self.russian,
            _ => &self.english,
        }
    }

    pub(crate) fn interface_messages(
        &self,
        preferences: &Preferences,
        id: &str,
        package: &str,
    ) -> Messages {
        let mut messages = self.dictionary(preferences).messages.clone();
        if let Some(locales) = self.scoped(id, package) {
            let locale = preferences
                .select(std::iter::once(DEFAULT).chain(locales.keys().map(String::as_str)));
            if let Some(scoped) = locales.get(locale) {
                messages.extend(scoped.messages.clone());
            }
        }
        messages
    }

    pub(crate) fn error<'a>(
        &'a self,
        status: u16,
        english: &'a str,
        scoped: Option<&'a Locales>,
        preferences: &Preferences,
    ) -> Option<(&'a str, &'a str)> {
        let entry = self.stock.get(&status)?.get(english)?;
        let scoped = scoped.filter(|_| entry.scoped);
        let overrides = scoped
            .into_iter()
            .flatten()
            .filter_map(|(locale, catalog)| {
                catalog
                    .errors
                    .contains_key(&entry.key)
                    .then_some(locale.as_str())
            });
        let locale = preferences.select([DEFAULT, "ru"].into_iter().chain(overrides));
        let text = scoped
            .and_then(|catalogs| catalogs.get(locale))
            .and_then(|catalog| catalog.errors.get(&entry.key))
            .or_else(|| {
                if locale == "ru" {
                    self.russian.messages.get(&entry.key)
                } else {
                    None
                }
            });
        Some((locale, text.map_or(english, String::as_str)))
    }
}

pub(crate) fn message<'a>(
    catalogs: &'a Locales,
    key: &str,
    english: &'a str,
    preferences: &Preferences,
) -> Option<(&'a str, &'a str)> {
    let locales = catalogs.iter().filter_map(|(locale, catalog)| {
        catalog
            .messages
            .contains_key(key)
            .then_some(locale.as_str())
    });
    locales.clone().next()?;
    let locale = preferences.select(std::iter::once(DEFAULT).chain(locales));
    Some((
        locale,
        catalogs
            .get(locale)
            .and_then(|catalog| catalog.messages.get(key))
            .map_or(english, String::as_str),
    ))
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
