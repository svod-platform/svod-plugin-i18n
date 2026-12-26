use std::cmp::Reverse;

use axum::http::{HeaderMap, HeaderValue, header::ACCEPT_LANGUAGE};

pub(crate) const DEFAULT: &str = "en";

#[derive(Default)]
pub(crate) struct Preferences(Vec<(String, u16)>);

impl Preferences {
    pub(crate) fn from_headers(headers: &HeaderMap) -> Self {
        Self::from_values(headers.get_all(ACCEPT_LANGUAGE).iter())
    }

    pub(crate) fn from_values<'a>(values: impl Iterator<Item = &'a HeaderValue>) -> Self {
        let mut ranges: Vec<_> = values
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .take(64)
            .filter_map(parse_range)
            .collect();
        ranges.sort_by_key(|(_, quality)| Reverse(*quality));
        Self(ranges)
    }

    pub(crate) fn select<'a>(&self, available: impl Iterator<Item = &'a str> + Clone) -> &'a str {
        for (range, quality) in &self.0 {
            if *quality == 0 {
                break;
            }
            let allowed = |locale: &str| {
                !self.0.iter().any(|(other, quality)| {
                    includes(other, locale)
                        && if includes(range, locale) {
                            (other != "*" && (range == "*" || other.len() > range.len()))
                                || (other == range && *quality == 0)
                        } else {
                            other != "*" && *quality == 0
                        }
                })
            };
            if range == "*" {
                if available
                    .clone()
                    .any(|locale| locale == DEFAULT && allowed(locale))
                {
                    return DEFAULT;
                }
                if let Some(locale) = available.clone().find(|locale| allowed(locale)) {
                    return locale;
                }
                continue;
            }
            let mut candidate = range.as_str();
            loop {
                if let Some(locale) = available
                    .clone()
                    .find(|locale| *locale == candidate && allowed(locale))
                {
                    return locale;
                }
                let Some((parent, _)) = candidate.rsplit_once('-') else {
                    break;
                };
                candidate = parent;
            }
            if let Some(locale) = available
                .clone()
                .find(|locale| includes(range, locale) && allowed(locale))
            {
                return locale;
            }
        }
        DEFAULT
    }
}

fn includes(range: &str, locale: &str) -> bool {
    range == "*"
        || range == locale
        || locale
            .strip_prefix(range)
            .is_some_and(|rest| rest.starts_with('-'))
}

fn parse_range(value: &str) -> Option<(String, u16)> {
    let (range, quality) = match value.split_once(';') {
        Some((range, weight)) => {
            let (name, value) = weight.trim().split_once('=')?;
            if !name.trim().eq_ignore_ascii_case("q") {
                return None;
            }
            (range.trim(), parse_quality(value.trim())?)
        }
        None => (value.trim(), 1000),
    };
    (range == "*" || valid_tag(range)).then(|| (range.to_ascii_lowercase(), quality))
}

fn parse_quality(value: &str) -> Option<u16> {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if fraction.len() > 3 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match whole {
        "0" => Some(
            fraction
                .bytes()
                .zip([100, 10, 1])
                .map(|(b, place)| u16::from(b - b'0') * place)
                .sum(),
        ),
        "1" if fraction.bytes().all(|b| b == b'0') => Some(1000),
        _ => None,
    }
}

pub(crate) fn valid_tag(tag: &str) -> bool {
    if tag.len() > 63 {
        return false;
    }
    let mut parts = tag.split('-');
    parts.next().is_some_and(|first| {
        (1..=8).contains(&first.len()) && first.bytes().all(|b| b.is_ascii_alphabetic())
    }) && parts.all(|part| {
        (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}
