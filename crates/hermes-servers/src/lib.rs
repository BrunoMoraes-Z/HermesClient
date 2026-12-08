//! Server Hub domain layer (opt-in feature `[features] server_hub` in `config.toml`):
//! administer Minecraft servers from the launcher.
//!
//! - [`rcon`]: async Minecraft RCON client ([`RconClient`]): login, commands, fragmented
//!   responses, timeouts, reconnection.
//! - [`panel`]: Pterodactyl/Pelican Client API ([`PanelClient`]): servers, resources, power,
//!   commands, live console websocket, files, backups, databases, schedules, allocations and
//!   startup variables.
//! - [`connections`]: saved connections ([`ConnectionStore`]) with secrets kept in the
//!   encrypted vault.
//! - [`text`]: `§` codes / ANSI escapes → styled spans ([`StyledText`]).
//! - [`log_line`]: console lines without terminal noise, with the server's time/level prefix
//!   parsed ([`log_line::LogParser`]).
//! - [`NetworkScope`]: loopback/private/public, for the "RCON is not encrypted" warning.
//!
//! No UI here: every user-facing error implements [`hermes_core::Localize`] with ids from
//! `locales/<locale>/hermes-servers.ftl`.

pub mod connections;
pub mod log_line;
pub mod panel;
pub mod rcon;
mod scope;
pub mod text;

pub use connections::{
    ConnectionDraft, ConnectionError, ConnectionId, ConnectionStore, ConnectionTarget, SavedConnection,
};
pub use panel::{PanelClient, PanelConfig, PanelError};
pub use rcon::{RconClient, RconConfig, RconError, RconResponse};
pub use scope::NetworkScope;
pub use text::{StyledText, strip_formatting};

#[cfg(test)]
mod locale_tests {
    fn ids(ftl: &str) -> Vec<&str> {
        let mut v: Vec<&str> = ftl
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with(' ') && l.contains(" = "))
            .filter_map(|l| l.split(" = ").next())
            .collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn locales_have_the_same_ids_and_cover_emitted_messages() {
        let en = ids(include_str!("../locales/en-US/hermes-servers.ftl"));
        let pt = ids(include_str!("../locales/pt-BR/hermes-servers.ftl"));
        assert_eq!(en, pt);
        for id in EMITTED {
            assert!(en.contains(id), "missing Fluent id {id}");
        }
    }

    const EMITTED: &[&str] = &[
        "servers-rcon-invalid-address",
        "servers-rcon-connection-refused",
        "servers-rcon-unreachable",
        "servers-rcon-timeout",
        "servers-rcon-auth-failed",
        "servers-rcon-command-too-long",
        "servers-rcon-invalid-command",
        "servers-rcon-protocol",
        "servers-rcon-response-too-large",
        "servers-rcon-disconnected",
        "servers-rcon-io",
        "servers-rcon-plaintext-warning",
        "servers-panel-invalid-url",
        "servers-panel-insecure",
        "servers-panel-invalid-key",
        "servers-panel-application-key",
        "servers-panel-invalid-input",
        "servers-panel-invalid-command",
        "servers-panel-server-offline",
        "servers-panel-unauthorized",
        "servers-panel-forbidden",
        "servers-panel-not-found",
        "servers-panel-conflict",
        "servers-panel-rejected",
        "servers-panel-rate-limited",
        "servers-panel-server-error",
        "servers-panel-connect",
        "servers-panel-timeout",
        "servers-panel-request-failed",
        "servers-panel-invalid-response",
        "servers-panel-too-large",
        "servers-panel-io",
        "servers-panel-console-error",
        "servers-panel-console-auth",
        "servers-connection-not-found",
        "servers-connection-invalid-name",
        "servers-connection-invalid-host",
        "servers-connection-invalid-port",
        "servers-connection-invalid-secret",
        "servers-connection-read-only",
    ];
}
