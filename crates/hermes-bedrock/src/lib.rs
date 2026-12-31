//! Minecraft Bedrock Edition ("Minecraft for Windows").
//!
//! The game is installed and updated by the Microsoft Store: there is exactly one install per
//! Windows user, and it signs in with the account of the Xbox app. Hermes never downloads it
//! and does not sandbox it. The only file it writes in the game's folders is the list of saved
//! servers, when the player edits it. It detects the install, reads the worlds, the servers and the
//! recent experiences, asks Windows to open the game (optionally on a server or a world)
//! and can ask the Store whether an update is waiting.
//!
//! Errors implement [`hermes_core::Localize`]; the strings live in
//! `locales/<locale>/hermes-bedrock.ftl`.

pub mod data;
pub mod error;
pub mod experiences;
pub mod link;
pub mod platform;
pub mod servers;
pub mod store;
pub mod version;
pub mod window;

pub use data::{BedrockData, Server, World};
pub use error::{BedrockError, Result};
pub use experiences::Experience;
pub use platform::{Install, detect, find_game, has_window, is_supported, open_uri, request_close, wait_exit};
pub use window::WindowWatch;

/// Fluent resources shipped by this crate, for `hermes-app` to load.
pub const FLUENT_EN_US: &str = include_str!("../locales/en-US/hermes-bedrock.ftl");
pub const FLUENT_PT_BR: &str = include_str!("../locales/pt-BR/hermes-bedrock.ftl");

#[cfg(test)]
mod tests {
    fn ids(ftl: &str) -> std::collections::BTreeSet<&str> {
        ftl.lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with(' '))
            .filter_map(|l| l.split_once(" = ").map(|(k, _)| k.trim()))
            .collect()
    }

    #[test]
    fn locales_have_same_ids() {
        let en = ids(super::FLUENT_EN_US);
        assert!(!en.is_empty() && en.iter().all(|i| i.starts_with("bedrock-")));
        assert_eq!(en, ids(super::FLUENT_PT_BR));
    }
}
