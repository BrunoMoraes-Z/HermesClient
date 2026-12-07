use std::fmt;

use serde::{Deserialize, Serialize};

/// Stable instance identifier: slug + short suffix (e.g. `cobblemon-official-7f3k`).
/// Also the folder name under `<data>/instances/`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct InstanceId(String);

impl InstanceId {
    /// Builds an id from the display name. `suffix` must be random (4 base36 chars).
    pub fn from_name(name: &str, suffix: &str) -> Self {
        let mut slug = String::with_capacity(name.len());
        let mut last_dash = true;
        for ch in name.chars().flat_map(char::to_lowercase) {
            let c = match ch {
                'a'..='z' | '0'..='9' => Some(ch),
                'á' | 'à' | 'â' | 'ã' | 'ä' => Some('a'),
                'é' | 'è' | 'ê' | 'ë' => Some('e'),
                'í' | 'ì' | 'î' | 'ï' => Some('i'),
                'ó' | 'ò' | 'ô' | 'õ' | 'ö' => Some('o'),
                'ú' | 'ù' | 'û' | 'ü' => Some('u'),
                'ç' => Some('c'),
                _ => None,
            };
            match c {
                Some(c) => {
                    slug.push(c);
                    last_dash = false;
                }
                None if !last_dash => {
                    slug.push('-');
                    last_dash = true;
                }
                None => {}
            }
            if slug.len() >= 48 {
                break;
            }
        }
        let slug = slug.trim_matches('-');
        let slug = if slug.is_empty() { "instance" } else { slug };
        Self(format!("{slug}-{suffix}"))
    }

    /// Validates an id coming from disk/external input (prevents path traversal).
    pub fn parse(raw: &str) -> Option<Self> {
        let ok = !raw.is_empty()
            && raw.len() <= 64
            && raw.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !raw.starts_with('-');
        ok.then(|| Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for InstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GroupId(pub String);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_from_name() {
        assert_eq!(InstanceId::from_name("Create: Above & Beyond", "7f3k").as_str(), "create-above-beyond-7f3k");
        assert_eq!(InstanceId::from_name("Coração ÉPICO", "a1b2").as_str(), "coracao-epico-a1b2");
        assert_eq!(InstanceId::from_name("???", "zz00").as_str(), "instance-zz00");
    }

    #[test]
    fn parse_rejects_traversal() {
        assert!(InstanceId::parse("../etc").is_none());
        assert!(InstanceId::parse("ok-id-1").is_some());
        assert!(InstanceId::parse("C:\\x").is_none());
    }
}
