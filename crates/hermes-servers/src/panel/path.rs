//! Remote (server-side) paths for the file manager.
//!
//! Wings confines every path to the server's root, but paths are still validated here so a bad
//! value (from the user or from a listing sent by a compromised node) is never forwarded:
//! no `..`, no NUL/control characters, no backslashes, bounded length.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::PanelError;

const MAX_PATH_LEN: usize = 4096;
const MAX_NAME_LEN: usize = 255;

/// Normalized absolute path inside a server (`/`, `/plugins/config.yml`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RemotePath(String);

impl RemotePath {
    pub fn root() -> Self {
        Self("/".to_owned())
    }

    /// Parses and normalizes (`a//b/./c` → `/a/b/c`). Rejects `..` instead of resolving it.
    pub fn parse(raw: &str) -> Result<Self, PanelError> {
        if raw.len() > MAX_PATH_LEN {
            return Err(PanelError::InvalidPath("path too long"));
        }
        if raw.chars().any(char::is_control) {
            return Err(PanelError::InvalidPath("control character"));
        }
        if raw.contains('\\') {
            return Err(PanelError::InvalidPath("backslash"));
        }
        let mut out = String::with_capacity(raw.len() + 1);
        for seg in raw.split('/') {
            match seg {
                "" | "." => {}
                ".." => return Err(PanelError::InvalidPath("parent directory segment")),
                s => {
                    if s.len() > MAX_NAME_LEN {
                        return Err(PanelError::InvalidPath("name too long"));
                    }
                    out.push('/');
                    out.push_str(s);
                }
            }
        }
        if out.is_empty() {
            out.push('/');
        }
        Ok(Self(out))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_root(&self) -> bool {
        self.0 == "/"
    }

    /// Appends one name (validated with [`validate_file_name`]).
    pub fn join(&self, name: &str) -> Result<Self, PanelError> {
        validate_file_name(name)?;
        let joined = if self.is_root() { format!("/{name}") } else { format!("{}/{name}", self.0) };
        if joined.len() > MAX_PATH_LEN {
            return Err(PanelError::InvalidPath("path too long"));
        }
        Ok(Self(joined))
    }

    /// Parent directory (`None` for the root).
    pub fn parent(&self) -> Option<Self> {
        if self.is_root() {
            return None;
        }
        let idx = self.0.rfind('/').unwrap_or(0);
        Some(if idx == 0 { Self::root() } else { Self(self.0[..idx].to_owned()) })
    }

    /// Last component (`None` for the root).
    pub fn file_name(&self) -> Option<&str> {
        if self.is_root() { None } else { self.0.rsplit('/').next() }
    }
}

impl fmt::Display for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for RemotePath {
    type Error = PanelError;
    fn try_from(v: String) -> Result<Self, Self::Error> {
        Self::parse(&v)
    }
}

impl From<RemotePath> for String {
    fn from(p: RemotePath) -> Self {
        p.0
    }
}

/// A single file or folder name (rename target, new folder, upload name).
pub fn validate_file_name(name: &str) -> Result<(), PanelError> {
    if name.is_empty() || name == "." || name == ".." {
        return Err(PanelError::InvalidPath("empty or relative name"));
    }
    if name.len() > MAX_NAME_LEN {
        return Err(PanelError::InvalidPath("name too long"));
    }
    if name.contains(['/', '\\']) || name.chars().any(char::is_control) {
        return Err(PanelError::InvalidPath("invalid character in name"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_rejects() {
        assert_eq!(RemotePath::parse("").unwrap().as_str(), "/");
        assert_eq!(RemotePath::parse("plugins//./Essentials/").unwrap().as_str(), "/plugins/Essentials");
        assert!(RemotePath::parse("/a/../etc").is_err());
        assert!(RemotePath::parse("..").is_err());
        assert!(RemotePath::parse("a\\b").is_err());
        assert!(RemotePath::parse("a\0b").is_err());
        assert!(RemotePath::parse(&"a".repeat(300)).is_err());

        let p = RemotePath::parse("/world/region").unwrap();
        assert_eq!(p.parent().unwrap().as_str(), "/world");
        assert_eq!(p.parent().unwrap().parent().unwrap(), RemotePath::root());
        assert_eq!(RemotePath::root().parent(), None);
        assert_eq!(p.file_name(), Some("region"));
        assert_eq!(RemotePath::root().join("server.properties").unwrap().as_str(), "/server.properties");
        assert!(p.join("..").is_err());
        assert!(p.join("a/b").is_err());
        assert!(validate_file_name("ok name.txt").is_ok());
    }
}
