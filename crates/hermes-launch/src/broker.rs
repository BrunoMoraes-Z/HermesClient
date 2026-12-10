//! Link broker: requests from the sandboxed game to open a link or a folder
//! (docs/02-sandbox.md §5.2).
//!
//! The sandbox blocks child processes, so Minecraft's "open link" (`rundll32
//! url.dll,FileProtocolHandler`), "open folder" buttons and `java.awt.Desktop` fail
//! inside it. The Java agent in the shim jar (`java-shim/src/hermesclient/broker/`,
//! installed with `-javaagent`) catches those calls and writes one line per request on
//! the game's real standard error:
//!
//! ```text
//! ##hermes-broker/1 open https://example.com/page
//! ##hermes-broker/1 open file:/Z:/instances/a/.minecraft/screenshots/
//! ```
//!
//! Any code in the game can write that line, so it is hostile input: this module only
//! accepts `http`/`https` links without credentials (≤ 2 KiB) and paths that resolve to an
//! existing item inside the instance folder. The app asks the user before opening a link.

use std::path::{Path, PathBuf};

use hermes_core::{Localize, Message};
use hermes_sandbox::{DriveMapping, host_any};

/// Prefix of a request line (must match `Hook.PREFIX` in the Java agent).
pub const PREFIX: &str = "##hermes-broker/1 open ";
/// Longest link accepted.
pub const MAX_URL_LEN: usize = 2048;
/// Longest target the agent sends (paths can be longer than links).
pub const MAX_TARGET_LEN: usize = 4096;

/// A validated request from the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameRequest {
    /// Open a web page. Ask the user first, showing `host`.
    OpenUrl {
        /// Normalized `http`/`https` URL.
        url: String,
        /// The real host, in ASCII (internationalized names in punycode).
        host: String,
    },
    /// Show a file or folder inside the instance folder (host path, canonical). Never
    /// open or run it: show folders, select files.
    ShowPath(PathBuf),
}

/// Why a request was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BrokerRejection {
    #[error("the game asked to open {target:?}, which is not a web link")]
    Scheme { target: String },
    #[error("the game asked to open an invalid link {target:?}")]
    InvalidUrl { target: String },
    #[error("the game asked to open {path:?}, outside the instance folder or missing")]
    Path { path: PathBuf },
}

/// Longest target quoted back in a message.
const QUOTE_LEN: usize = 200;

fn quote(target: &str) -> String {
    if target.chars().count() <= QUOTE_LEN {
        return target.to_owned();
    }
    let mut s: String = target.chars().take(QUOTE_LEN).collect();
    s.push('…');
    s
}

impl Localize for BrokerRejection {
    fn message(&self) -> Message {
        match self {
            Self::Scheme { target } => Message::new("launch-broker-rejected-scheme").arg("target", quote(target)),
            Self::InvalidUrl { target } => Message::new("launch-broker-rejected-url").arg("target", quote(target)),
            Self::Path { path } => {
                Message::new("launch-broker-rejected-path").arg("path", path.to_string_lossy().into_owned())
            }
        }
    }
}

/// The payload of a request line, or `None` for any other output.
pub fn request_target(line: &str) -> Option<&str> {
    line.strip_prefix(PREFIX).map(str::trim)
}

/// What the broker needs to turn the game's view of a path into a host path.
#[derive(Debug, Clone)]
pub struct BrokerContext {
    /// Virtual drives of the session (the game sees the data root as `Z:\`).
    pub drives: Vec<DriveMapping>,
    /// The instance folder: the only place whose items may be shown.
    pub instance_dir: PathBuf,
}

impl BrokerContext {
    pub fn new(drives: Vec<DriveMapping>, instance_dir: impl Into<PathBuf>) -> Self {
        Self { drives, instance_dir: instance_dir.into() }
    }

    /// Validates a target sent by the game.
    pub fn resolve(&self, target: &str) -> Result<GameRequest, BrokerRejection> {
        let invalid = || BrokerRejection::InvalidUrl { target: target.to_owned() };
        // The agent sends ASCII (`URI.toASCIIString()`): anything else did not come from it.
        if target.len() > MAX_TARGET_LEN || !target.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(invalid());
        }
        let url = url::Url::parse(target).map_err(|_| invalid())?;
        match url.scheme() {
            "http" | "https" => {
                if url.as_str().len() > MAX_URL_LEN || !url.username().is_empty() || url.password().is_some() {
                    return Err(invalid());
                }
                let host = url.host_str().filter(|h| !h.is_empty()).ok_or_else(invalid)?.to_owned();
                Ok(GameRequest::OpenUrl { url: url.into(), host })
            }
            "file" => {
                let game_path = url.to_file_path().map_err(|()| invalid())?;
                self.show_path(&game_path)
            }
            _ => Err(BrokerRejection::Scheme { target: target.to_owned() }),
        }
    }

    fn show_path(&self, game_path: &Path) -> Result<GameRequest, BrokerRejection> {
        let host = host_any(&self.drives, game_path).unwrap_or_else(|| game_path.to_path_buf());
        let rejected = || BrokerRejection::Path { path: host.clone() };
        // Canonical paths: junctions planted by the game cannot point outside.
        let real = std::fs::canonicalize(&host).map_err(|_| rejected())?;
        let root = std::fs::canonicalize(&self.instance_dir).map_err(|_| rejected())?;
        if !real.starts_with(&root) {
            return Err(rejected());
        }
        Ok(GameRequest::ShowPath(real))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(dir: &Path) -> BrokerContext {
        BrokerContext::new(vec![DriveMapping::new('Z', dir)], dir.join("instances").join("a"))
    }

    #[test]
    fn only_request_lines_are_taken() {
        assert_eq!(request_target("##hermes-broker/1 open https://a.b/"), Some("https://a.b/"));
        assert_eq!(request_target("[12:00:00] [Render thread/INFO]: ##hermes-broker/1 open https://a.b/"), None);
        assert_eq!(request_target("##hermes-broker/2 open https://a.b/"), None);
    }

    #[test]
    fn web_links_are_normalized_and_show_the_real_host() {
        let tmp = tempfile::tempdir().unwrap();
        let c = ctx(tmp.path());
        assert_eq!(
            c.resolve("https://www.minecraft.net/en-us?x=1#y").unwrap(),
            GameRequest::OpenUrl {
                url: "https://www.minecraft.net/en-us?x=1#y".into(),
                host: "www.minecraft.net".into()
            }
        );
        // Internationalized names are shown in punycode (no look-alike letters).
        let GameRequest::OpenUrl { host, .. } = c.resolve("https://xn--mnecraft-5ob.net/").unwrap() else {
            panic!("not a link")
        };
        assert_eq!(host, "xn--mnecraft-5ob.net");
        let GameRequest::OpenUrl { host, .. } = c.resolve("http://EXAMPLE.com:8080/a").unwrap() else {
            panic!("not a link")
        };
        assert_eq!(host, "example.com");
    }

    #[test]
    fn hostile_links_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let c = ctx(tmp.path());
        for bad in [
            "https://user:pass@example.com/",
            "https://minecraft.net@evil.example/",
            "https://",
            "https://exa mple.com/",
            "not a url",
            "https://example.com/\u{202e}gpj.exe",
            "https://example.com/a\nb",
        ] {
            assert!(matches!(c.resolve(bad), Err(BrokerRejection::InvalidUrl { .. })), "{bad}");
        }
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL_LEN));
        assert!(matches!(c.resolve(&long), Err(BrokerRejection::InvalidUrl { .. })));
        for scheme in ["javascript:alert(1)", "ms-settings:privacy", "steam://run/1", "mailto:a@b.c", "C:/x"] {
            assert!(matches!(c.resolve(scheme), Err(BrokerRejection::Scheme { .. })), "{scheme}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn paths_resolve_through_the_drive_and_stay_in_the_instance() {
        let tmp = tempfile::tempdir().unwrap();
        let instance = tmp.path().join("instances").join("a");
        let shots = instance.join(".minecraft").join("screenshots");
        std::fs::create_dir_all(&shots).unwrap();
        std::fs::create_dir_all(tmp.path().join("instances").join("b")).unwrap();
        let c = ctx(tmp.path());
        let real = std::fs::canonicalize(&shots).unwrap();
        assert_eq!(
            c.resolve("file:/Z:/instances/a/.minecraft/screenshots/").unwrap(),
            GameRequest::ShowPath(real.clone())
        );
        // Spaces arrive percent-encoded; host paths are accepted too.
        std::fs::create_dir_all(instance.join("my packs")).unwrap();
        assert!(c.resolve("file:/Z:/instances/a/my%20packs").is_ok());
        let host = url::Url::from_file_path(&shots).unwrap();
        assert_eq!(c.resolve(host.as_str()).unwrap(), GameRequest::ShowPath(real));
        // Another instance, the data root, a parent escape and missing items are refused.
        for bad in [
            "file:/Z:/instances/b",
            "file:/Z:/",
            "file:/Z:/instances/a/../b",
            "file:/Z:/instances/a/missing",
            "file:/C:/Windows/System32",
        ] {
            assert!(matches!(c.resolve(bad), Err(BrokerRejection::Path { .. })), "{bad}");
        }
    }

    #[test]
    fn rejections_are_localized_and_quote_briefly() {
        let r = BrokerRejection::Scheme { target: "x".repeat(500) };
        let m = r.message();
        assert_eq!(m.id, "launch-broker-rejected-scheme");
        assert!(format!("{:?}", m.args).len() < 400);
    }
}
