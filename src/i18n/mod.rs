//! Interface translations: English and Traditional Chinese.
//!
//! `en` is the base dictionary; a test checks that `zh_tw` has exactly the
//! same keys. Every user-visible string goes through [`translate`]. Not
//! translated: the tray menu and the `AppError` prefixes.

pub mod en;
pub mod zh_tw;

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Locale {
    #[default]
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh-TW")]
    ZhTw,
}

impl Locale {
    /// Name of the locale in its own language, for the language switcher.
    pub fn name(self) -> &'static str {
        match self {
            Locale::En => "English",
            Locale::ZhTw => "繁體中文",
        }
    }

    #[must_use]
    pub fn toggled(self) -> Self {
        match self {
            Locale::En => Locale::ZhTw,
            Locale::ZhTw => Locale::En,
        }
    }
}

/// A message is either a plain template or a set of plural forms selected by
/// the `count` param. Languages without plural inflection only need `other`.
#[derive(Debug, Clone, Copy)]
pub enum Message {
    Plain(&'static str),
    Plural {
        one: Option<&'static str>,
        other: &'static str,
    },
}

/// Pick the first supported language from the user's preference list. Every
/// Chinese variant maps to zh-TW — it is the only Chinese translation.
pub fn detect_locale<S: AsRef<str>>(languages: &[S]) -> Locale {
    for language in languages {
        let lower = language.as_ref().to_lowercase();
        let primary = lower.split(['-', '_', '.', '@']).next().unwrap_or_default();
        match primary {
            "zh" => return Locale::ZhTw,
            "en" => return Locale::En,
            _ => {}
        }
    }
    Locale::default()
}

/// The desktop's language preference, most preferred first: `LANGUAGE` (a
/// colon-separated list), then `LC_ALL`, `LC_MESSAGES`, `LANG`.
pub fn system_languages() -> Vec<String> {
    let mut languages = Vec::new();
    if let Ok(list) = std::env::var("LANGUAGE") {
        languages.extend(list.split(':').filter(|s| !s.is_empty()).map(String::from));
    }
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(var)
            && !value.is_empty()
        {
            languages.push(value);
        }
    }
    languages
}

fn dictionary(locale: Locale) -> &'static HashMap<&'static str, Message> {
    static EN: OnceLock<HashMap<&'static str, Message>> = OnceLock::new();
    static ZH_TW: OnceLock<HashMap<&'static str, Message>> = OnceLock::new();
    match locale {
        Locale::En => EN.get_or_init(|| en::MESSAGES.iter().copied().collect()),
        Locale::ZhTw => ZH_TW.get_or_init(|| zh_tw::MESSAGES.iter().copied().collect()),
    }
}

/// Replace `{name}` placeholders. Unknown placeholders are left as-is.
pub fn interpolate(template: &str, params: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let known = after.find('}').and_then(|close| {
            let name = &after[..close];
            params
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (value, close))
        });
        if let Some((value, close)) = known {
            out.push_str(value);
            rest = &after[close + 1..];
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn select_form(locale: Locale, message: Message, params: &[(&str, String)]) -> &'static str {
    match message {
        Message::Plain(text) => text,
        Message::Plural { one, other } => {
            // English: "one" for exactly 1. Chinese has no plural forms.
            let is_one = locale == Locale::En
                && params
                    .iter()
                    .any(|(key, value)| *key == "count" && value == "1");
            if is_one { one.unwrap_or(other) } else { other }
        }
    }
}

/// Translate `key`. A key missing from the locale falls back to English; a
/// key missing everywhere is returned as-is (and fails the debug assertion).
pub fn translate(locale: Locale, key: &str, params: &[(&str, String)]) -> String {
    let message = dictionary(locale)
        .get(key)
        .or_else(|| dictionary(Locale::En).get(key));
    if let Some(message) = message {
        interpolate(select_form(locale, *message, params), params)
    } else {
        debug_assert!(false, "unknown message key: {key}");
        key.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(n: i64) -> Vec<(&'static str, String)> {
        vec![("count", n.to_string())]
    }

    #[test]
    fn locales_have_the_same_keys() {
        let en: Vec<&str> = en::MESSAGES.iter().map(|(k, _)| *k).collect();
        let zh: Vec<&str> = zh_tw::MESSAGES.iter().map(|(k, _)| *k).collect();
        assert_eq!(en, zh);
    }

    #[test]
    fn keys_are_unique() {
        assert_eq!(dictionary(Locale::En).len(), en::MESSAGES.len());
        assert_eq!(dictionary(Locale::ZhTw).len(), zh_tw::MESSAGES.len());
    }

    #[test]
    fn detects_chinese_variants_and_english() {
        assert_eq!(detect_locale(&["zh_TW.UTF-8"]), Locale::ZhTw);
        assert_eq!(detect_locale(&["zh-CN"]), Locale::ZhTw);
        assert_eq!(detect_locale(&["en_US.UTF-8"]), Locale::En);
        assert_eq!(detect_locale(&["fr_FR", "zh_HK"]), Locale::ZhTw);
        assert_eq!(detect_locale(&["fr_FR"]), Locale::En);
        assert_eq!(detect_locale::<&str>(&[]), Locale::En);
    }

    #[test]
    fn english_plural_uses_one_only_for_exactly_one() {
        assert_eq!(
            translate(Locale::En, "common.trackCount", &count(1)),
            "1 track"
        );
        assert_eq!(
            translate(Locale::En, "common.trackCount", &count(0)),
            "0 tracks"
        );
        assert_eq!(
            translate(Locale::En, "common.trackCount", &count(2)),
            "2 tracks"
        );
    }

    #[test]
    fn chinese_has_a_single_plural_form() {
        assert_eq!(
            translate(Locale::ZhTw, "common.trackCount", &count(1)),
            "1 首曲目"
        );
        assert_eq!(
            translate(Locale::ZhTw, "common.trackCount", &count(5)),
            "5 首曲目"
        );
    }

    #[test]
    fn interpolation_leaves_unknown_placeholders() {
        let params = [("name", "Mix".to_string())];
        assert_eq!(interpolate("to {name}", &params), "to Mix");
        assert_eq!(
            interpolate("{other} and {name}", &params),
            "{other} and Mix"
        );
        assert_eq!(interpolate("no braces", &params), "no braces");
        assert_eq!(interpolate("dangling { brace", &params), "dangling { brace");
    }

    #[test]
    fn locale_round_trips_through_its_stored_name() {
        assert_eq!(serde_json::to_string(&Locale::ZhTw).unwrap(), "\"zh-TW\"");
        assert_eq!(
            serde_json::from_str::<Locale>("\"en\"").unwrap(),
            Locale::En
        );
    }
}
