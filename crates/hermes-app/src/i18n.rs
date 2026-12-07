//! UI localization with Project Fluent.
//!
//! All Fluent files of the workspace (`crates/*/locales/<locale>/*.ftl`) are embedded at build time by
//! `build.rs`. One bundle per supported [`Locale`] is built at startup; lookups fall back to `en-US` and,
//! as a last resort, to the message id itself. Domain crates hand us [`Message`] values, resolved by
//! [`I18n::message`].
//!
//! Numbers passed as Fluent arguments are formatted per locale (`10,532` in en-US, `10.532` in pt-BR)
//! through a custom bundle formatter; [`format_number`] exposes the same rules to Rust code.

use std::collections::{BTreeSet, HashMap};

use fluent_bundle::{FluentArgs, FluentBundle, FluentResource, FluentValue};
use hermes_core::{Locale, Message, MessageArg};
use unic_langid::LanguageIdentifier;

include!(concat!(env!("OUT_DIR"), "/ftl_resources.rs"));

/// The language preference stored in `config.toml` (`language`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguagePref {
    /// Follow the operating system locale.
    System,
    Fixed(Locale),
}

impl LanguagePref {
    /// From `GlobalConfig::language` (`None` = follow the OS).
    pub fn from_config(value: Option<Locale>) -> Self {
        value.map_or(LanguagePref::System, LanguagePref::Fixed)
    }

    pub fn to_config(self) -> Option<Locale> {
        match self {
            LanguagePref::System => None,
            LanguagePref::Fixed(l) => Some(l),
        }
    }

    /// The effective locale.
    pub fn resolve(self) -> Locale {
        match self {
            LanguagePref::System => system_locale(),
            LanguagePref::Fixed(l) => l,
        }
    }
}

/// The OS locale negotiated to a supported one (`en-US` when unknown).
pub fn system_locale() -> Locale {
    sys_locale::get_locale().map(|t| Locale::negotiate(&t)).unwrap_or_default()
}

/// Formats a number with the locale's grouping and decimal separators.
/// `max_fraction` digits are kept, trailing zeros are dropped.
pub fn format_number(value: f64, locale: Locale, max_fraction: usize) -> String {
    let (group, decimal) = match locale {
        Locale::EnUs => (',', '.'),
        Locale::PtBr => ('.', ','),
    };
    if !value.is_finite() {
        return value.to_string();
    }
    let s = format!("{:.*}", max_fraction, value.abs());
    let (int_part, frac_part) = match s.split_once('.') {
        Some((i, f)) => (i.to_string(), f.trim_end_matches('0').to_string()),
        None => (s.clone(), String::new()),
    };
    let mut grouped = String::with_capacity(int_part.len() + int_part.len() / 3);
    let digits = int_part.len();
    for (i, ch) in int_part.chars().enumerate() {
        if i > 0 && (digits - i) % 3 == 0 {
            grouped.push(group);
        }
        grouped.push(ch);
    }
    let negative = value < 0.0 && (grouped.chars().any(|c| c != '0' && c != group) || !frac_part.is_empty());
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    out.push_str(&grouped);
    if !frac_part.is_empty() {
        out.push(decimal);
        out.push_str(&frac_part);
    }
    out
}

fn fluent_number(value: &FluentValue, locale: Locale) -> Option<String> {
    match value {
        FluentValue::Number(n) => {
            let max = n.options.maximum_fraction_digits.unwrap_or(2);
            let mut s = format_number(n.value, locale, max);
            if let Some(min) = n.options.minimum_fraction_digits
                && min > 0
            {
                let decimal = if locale == Locale::PtBr { ',' } else { '.' };
                let current = s.split_once(decimal).map(|(_, f)| f.len()).unwrap_or(0);
                if current == 0 {
                    s.push(decimal);
                }
                for _ in current..min {
                    s.push('0');
                }
            }
            Some(s)
        }
        _ => None,
    }
}

fn format_en_us<M>(value: &FluentValue, _: &M) -> Option<String> {
    fluent_number(value, Locale::EnUs)
}

fn format_pt_br<M>(value: &FluentValue, _: &M) -> Option<String> {
    fluent_number(value, Locale::PtBr)
}

/// Localized strings for every supported locale.
pub struct I18n {
    locale: Locale,
    bundles: HashMap<Locale, FluentBundle<FluentResource>>,
    /// Problems found while loading the embedded resources (parse errors, duplicate ids).
    pub load_errors: Vec<String>,
}

impl I18n {
    pub fn new(locale: Locale) -> Self {
        let mut bundles = HashMap::new();
        let mut load_errors = Vec::new();
        for loc in Locale::ALL {
            let langid: LanguageIdentifier = loc.tag().parse().unwrap_or_default();
            let mut bundle = FluentBundle::new(vec![langid]);
            // Bidi isolation marks render as boxes in some fonts and break copy/paste.
            bundle.set_use_isolating(false);
            match loc {
                Locale::EnUs => bundle.set_formatter(Some(format_en_us)),
                Locale::PtBr => bundle.set_formatter(Some(format_pt_br)),
            }
            for (tag, name, src) in FTL_RESOURCES.iter().filter(|(tag, _, _)| *tag == loc.tag()) {
                let res = match FluentResource::try_new((*src).to_string()) {
                    Ok(r) => r,
                    Err((r, errs)) => {
                        load_errors.push(format!("{tag}/{name}: {} parse error(s)", errs.len()));
                        r
                    }
                };
                if let Err(errs) = bundle.add_resource(res) {
                    for e in errs {
                        load_errors.push(format!("{tag}/{name}: {e}"));
                    }
                }
            }
            bundles.insert(loc, bundle);
        }
        for e in &load_errors {
            tracing::warn!("i18n: {e}");
        }
        Self { locale, bundles, load_errors }
    }

    pub fn locale(&self) -> Locale {
        self.locale
    }

    pub fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
    }

    /// Message ids available for a locale.
    pub fn ids(locale: Locale) -> BTreeSet<String> {
        let mut ids = BTreeSet::new();
        for (_, _, src) in FTL_RESOURCES.iter().filter(|(tag, _, _)| *tag == locale.tag()) {
            let res = match FluentResource::try_new((*src).to_string()) {
                Ok(r) | Err((r, _)) => r,
            };
            for entry in res.entries() {
                if let fluent_syntax::ast::Entry::Message(m) = entry {
                    ids.insert(m.id.name.to_string());
                }
            }
        }
        ids
    }

    fn format_in(&self, locale: Locale, id: &str, args: Option<&FluentArgs>) -> Option<String> {
        let bundle = self.bundles.get(&locale)?;
        let msg = bundle.get_message(id)?;
        let pattern = msg.value()?;
        let mut errors = Vec::new();
        let s = bundle.format_pattern(pattern, args, &mut errors);
        if !errors.is_empty() {
            tracing::debug!("i18n: errors formatting '{id}' ({}): {errors:?}", locale.tag());
        }
        Some(s.into_owned())
    }

    fn format(&self, id: &str, args: Option<&FluentArgs>) -> String {
        self.format_in(self.locale, id, args)
            .or_else(|| self.format_in(Locale::EnUs, id, args))
            .unwrap_or_else(|| {
                tracing::debug!("i18n: missing message '{id}'");
                id.to_string()
            })
    }

    /// Translates a message without arguments.
    pub fn t(&self, id: &str) -> String {
        self.format(id, None)
    }

    /// Translates a message with arguments.
    pub fn t_args(&self, id: &str, args: &[(&str, MessageArg)]) -> String {
        let mut fa = FluentArgs::new();
        for (k, v) in args {
            fa.set(*k, to_fluent(v));
        }
        self.format(id, Some(&fa))
    }

    /// Resolves a domain [`Message`].
    pub fn message(&self, m: &Message) -> String {
        let mut fa = FluentArgs::new();
        for (k, v) in &m.args {
            fa.set(k.clone(), to_fluent(v));
        }
        self.format(&m.id, Some(&fa))
    }

    /// Locale-aware number formatting (see [`format_number`]).
    pub fn number(&self, value: f64, max_fraction: usize) -> String {
        format_number(value, self.locale, max_fraction)
    }
}

fn to_fluent(v: &MessageArg) -> FluentValue<'static> {
    match v {
        MessageArg::Str(s) => FluentValue::String(s.clone().into()),
        MessageArg::Int(i) => FluentValue::from(*i),
        MessageArg::Float(f) => FluentValue::from(*f),
    }
}

impl gpui_kit::Global for I18n {}

/// Translates `id` with the active locale.
pub fn t(cx: &gpui_kit::App, id: &str) -> gpui_kit::SharedString {
    cx.global::<I18n>().t(id).into()
}

/// Translates `id` with arguments.
pub fn ta(cx: &gpui_kit::App, id: &str, args: &[(&str, MessageArg)]) -> gpui_kit::SharedString {
    cx.global::<I18n>().t_args(id, args).into()
}

/// Shorthand for building argument lists: `args![("n", 3)]`.
#[macro_export]
macro_rules! args {
    ($(($k:expr, $v:expr)),* $(,)?) => {
        &[$(($k, ::hermes_core::MessageArg::from($v))),*]
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_id_exists_in_both_locales() {
        let en = I18n::ids(Locale::EnUs);
        let pt = I18n::ids(Locale::PtBr);
        assert!(en.len() > 50, "en-US resources look empty");
        let missing_pt: Vec<_> = en.difference(&pt).collect();
        let missing_en: Vec<_> = pt.difference(&en).collect();
        assert!(missing_pt.is_empty(), "ids missing in pt-BR: {missing_pt:?}");
        assert!(missing_en.is_empty(), "ids missing in en-US: {missing_en:?}");
    }

    #[test]
    fn resources_load_without_errors() {
        let i = I18n::new(Locale::EnUs);
        assert!(i.load_errors.is_empty(), "{:?}", i.load_errors);
    }

    #[test]
    fn number_formatting_follows_locale() {
        assert_eq!(format_number(10532.0, Locale::PtBr, 0), "10.532");
        assert_eq!(format_number(10532.0, Locale::EnUs, 0), "10,532");
        assert_eq!(format_number(38.2, Locale::PtBr, 1), "38,2");
        assert_eq!(format_number(38.2, Locale::EnUs, 1), "38.2");
        assert_eq!(format_number(1234567.5, Locale::EnUs, 2), "1,234,567.5");
        assert_eq!(format_number(999.0, Locale::PtBr, 0), "999");
        assert_eq!(format_number(-1000.0, Locale::PtBr, 0), "-1.000");
        assert_eq!(format_number(0.0, Locale::EnUs, 0), "0");
    }

    #[test]
    fn fluent_numbers_use_locale_grouping() {
        let mut i = I18n::new(Locale::PtBr);
        assert_eq!(i.t_args("hours-short", args![("hours", 10532_i64)]), "10.532 h");
        i.set_locale(Locale::EnUs);
        assert_eq!(i.t_args("hours-short", args![("hours", 10532_i64)]), "10,532 h");
    }

    #[test]
    fn fallback_and_missing() {
        let i = I18n::new(Locale::PtBr);
        assert_eq!(i.t("nav-library"), "Biblioteca");
        assert_eq!(i.t("does-not-exist"), "does-not-exist");
        let m = Message::new("library-instance-count").arg("count", 1_i64);
        assert!(!i.message(&m).is_empty());
    }

    #[test]
    fn plurals() {
        let i = I18n::new(Locale::EnUs);
        assert_eq!(i.t_args("time-days-ago", args![("count", 1_i64)]), "1 day ago");
        assert_eq!(i.t_args("time-days-ago", args![("count", 3_i64)]), "3 days ago");
        let p = I18n::new(Locale::PtBr);
        assert_eq!(p.t_args("time-days-ago", args![("count", 3_i64)]), "há 3 dias");
    }

    #[test]
    fn language_pref_roundtrip() {
        assert_eq!(LanguagePref::from_config(None), LanguagePref::System);
        assert_eq!(LanguagePref::from_config(Some(Locale::PtBr)), LanguagePref::Fixed(Locale::PtBr));
        assert_eq!(LanguagePref::Fixed(Locale::PtBr).to_config(), Some(Locale::PtBr));
        assert_eq!(LanguagePref::System.to_config(), None);
    }
}
