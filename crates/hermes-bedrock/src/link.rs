//! URIs Windows opens for us. The `minecraft://` forms come from a community list read from the
//! game client (`docs/03-integrations.md` §12).

use hermes_core::instance::BedrockTarget;

/// Family name of the release package.
pub const PACKAGE_FAMILY: &str = "Microsoft.MinecraftUWP_8wekyb3d8bbwe";

/// Opens the Xbox app (where the account the game uses is chosen).
pub const XBOX_APP: &str = "xbox:";

/// The game's own list of servers, where one can be added.
pub const SERVERS_TAB: &str = "minecraft://openServersTab";

/// The game's page in the Microsoft Store.
pub fn store_page() -> String {
    format!("ms-windows-store://pdp/?PFN={PACKAGE_FAMILY}")
}

/// Joins an experience; `None` for anything that is not an experience id.
pub fn experience_uri(id: &str) -> Option<String> {
    crate::experiences::is_valid_id(id).then(|| format!("minecraft://joinExperience?experienceId={id}"))
}

/// Percent-encodes everything outside the URI unreserved set.
fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A host name or IP address that is safe to place in a URI.
pub fn is_valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
}

/// The URI that starts the game on `target`. An unusable server address falls back to the menu.
pub fn play_uri(target: &BedrockTarget) -> String {
    match target {
        BedrockTarget::World { id, .. } if !id.is_empty() => format!("minecraft://?load={}", encode(id)),
        BedrockTarget::Server { host, port, .. } if is_valid_host(host) => {
            format!("minecraft://connect/?serverUrl={}&serverPort={port}", encode(host))
        }
        _ => "minecraft://".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_are_encoded() {
        assert_eq!(play_uri(&BedrockTarget::Menu), "minecraft://");
        let world = BedrockTarget::World { id: "ng-gtji+UVMo=".into(), name: "x".into() };
        assert_eq!(play_uri(&world), "minecraft://?load=ng-gtji%2BUVMo%3D");
        let server = |host: &str| BedrockTarget::Server { name: "x".into(), host: host.into(), port: 19133 };
        assert_eq!(
            play_uri(&server("play.example.com")),
            "minecraft://connect/?serverUrl=play.example.com&serverPort=19133"
        );
        assert_eq!(play_uri(&server("a&b=c")), "minecraft://");
        assert_eq!(play_uri(&server("")), "minecraft://");
    }
}
