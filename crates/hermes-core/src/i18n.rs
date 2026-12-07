//! Localizable messages.
//!
//! Domain crates never build user-facing text. They return a [`Message`]: a Fluent message id
//! plus named arguments. `hermes-app` resolves it against the active locale (`en-US`, `pt-BR`).
//!
//! Each crate that emits messages ships its Fluent resources in
//! `crates/<crate>/locales/<locale>/<crate>.ftl`. Message ids are kebab-case and prefixed with the
//! crate area, e.g. `auth-xsts-no-xbox-account`, `java-incompatible-major`.

use serde::{Deserialize, Serialize};

/// Supported UI locales. `EnUs` is the fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Locale {
    #[default]
    #[serde(rename = "en-US")]
    EnUs,
    #[serde(rename = "pt-BR")]
    PtBr,
}

impl Locale {
    pub const ALL: [Locale; 2] = [Locale::EnUs, Locale::PtBr];

    pub fn tag(self) -> &'static str {
        match self {
            Locale::EnUs => "en-US",
            Locale::PtBr => "pt-BR",
        }
    }

    /// Picks the best supported locale for an OS/BCP-47 tag (`pt`, `pt-BR`, `pt_PT`, `en-GB`...).
    pub fn negotiate(tag: &str) -> Locale {
        let lang = tag.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
        match lang.as_str() {
            "pt" => Locale::PtBr,
            _ => Locale::EnUs,
        }
    }
}

/// Argument value for a Fluent message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MessageArg {
    Str(String),
    Int(i64),
    Float(f64),
}

impl From<&str> for MessageArg {
    fn from(v: &str) -> Self {
        Self::Str(v.to_owned())
    }
}
impl From<String> for MessageArg {
    fn from(v: String) -> Self {
        Self::Str(v)
    }
}
impl From<i64> for MessageArg {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}
impl From<u32> for MessageArg {
    fn from(v: u32) -> Self {
        Self::Int(v.into())
    }
}
impl From<u64> for MessageArg {
    fn from(v: u64) -> Self {
        Self::Int(i64::try_from(v).unwrap_or(i64::MAX))
    }
}
impl From<f64> for MessageArg {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}

/// A user-facing message to be localized by the UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Fluent message id (kebab-case).
    pub id: String,
    pub args: Vec<(String, MessageArg)>,
}

impl Message {
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into(), args: Vec::new() }
    }

    pub fn arg(mut self, name: impl Into<String>, value: impl Into<MessageArg>) -> Self {
        self.args.push((name.into(), value.into()));
        self
    }
}

/// Implemented by domain errors that have a localized explanation for the user.
pub trait Localize {
    fn message(&self) -> Message;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiate_locale() {
        assert_eq!(Locale::negotiate("pt-BR"), Locale::PtBr);
        assert_eq!(Locale::negotiate("pt_PT"), Locale::PtBr);
        assert_eq!(Locale::negotiate("en-GB"), Locale::EnUs);
        assert_eq!(Locale::negotiate("de"), Locale::EnUs);
    }
}
