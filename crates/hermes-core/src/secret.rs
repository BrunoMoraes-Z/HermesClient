use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Sensitive string (tokens). `Debug`/`Display`/`Serialize` always mask the value.
///
/// Use [`SecretString::expose`] to read the real value only at the point of use
/// (e.g. building the command line inside the sandbox).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct SecretString(String);

impl SecretString {
    pub const MASK: &'static str = "********";

    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(Self::MASK)
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(Self::MASK)
    }
}

/// Serializes masked: a `SecretString` never reaches disk by accident.
impl Serialize for SecretString {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(Self::MASK)
    }
}

impl<'de> Deserialize<'de> for SecretString {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d).map(SecretString)
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        // Best effort: zero the buffer before freeing it.
        // SAFETY: we only write 0 bytes (valid UTF-8) within the current length.
        unsafe {
            for b in self.0.as_bytes_mut() {
                std::ptr::write_volatile(b, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_leaks_in_debug_or_serde() {
        let s = SecretString::new("eyJhbGciOi.token");
        assert_eq!(format!("{s:?}"), SecretString::MASK);
        assert_eq!(format!("{s}"), SecretString::MASK);
        assert_eq!(serde_json::to_string(&s).unwrap(), "\"********\"");
        assert_eq!(s.expose(), "eyJhbGciOi.token");
    }
}
