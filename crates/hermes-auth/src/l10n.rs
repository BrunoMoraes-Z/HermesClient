//! Embedded Fluent resources of this crate.
//!
//! The app loads `locales/<locale>/hermes-auth.ftl` into its Fluent bundle. The only text this
//! crate renders itself is the loopback page shown in the browser (the app is not involved
//! there), so it reads simple messages (single line, no placeables) from the same files.

use hermes_core::Locale;

pub const EN_US_FTL: &str = include_str!("../locales/en-US/hermes-auth.ftl");
pub const PT_BR_FTL: &str = include_str!("../locales/pt-BR/hermes-auth.ftl");

/// Fluent source for a locale (`(locale tag, source)`), for the app to register.
pub fn fluent_resources() -> [(Locale, &'static str); 2] {
    [(Locale::EnUs, EN_US_FTL), (Locale::PtBr, PT_BR_FTL)]
}

fn source(locale: Locale) -> &'static str {
    match locale {
        Locale::EnUs => EN_US_FTL,
        Locale::PtBr => PT_BR_FTL,
    }
}

fn find(src: &'static str, id: &str) -> Option<&'static str> {
    src.lines().find_map(|line| {
        let (key, value) = line.split_once(" = ")?;
        (key.trim() == id).then(|| value.trim())
    })
}

/// Simple message lookup with en-US fallback; returns the id itself if missing.
pub(crate) fn text(locale: Locale, id: &'static str) -> &'static str {
    find(source(locale), id).or_else(|| find(EN_US_FTL, id)).unwrap_or(id)
}

#[cfg(test)]
pub(crate) fn ids(src: &str) -> std::collections::BTreeSet<String> {
    src.lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with(' '))
        .filter_map(|l| l.split_once(" = ").map(|(k, _)| k.trim().to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_have_same_ids() {
        let en = ids(EN_US_FTL);
        let pt = ids(PT_BR_FTL);
        assert!(!en.is_empty());
        assert_eq!(en, pt);
        assert!(en.iter().all(|id| id.starts_with("auth-")));
    }

    #[test]
    fn lookup_with_fallback() {
        assert_eq!(text(Locale::PtBr, "auth-step-profile"), "Perfil");
        assert_eq!(text(Locale::EnUs, "auth-step-profile"), "Profile");
        assert_eq!(text(Locale::EnUs, "auth-does-not-exist"), "auth-does-not-exist");
    }
}
