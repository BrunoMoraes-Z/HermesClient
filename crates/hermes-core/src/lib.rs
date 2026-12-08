//! Domain types and shared contracts of Hermes Client.
//!
//! Rules (see `docs/01-architecture.md` §2.3):
//! - no I/O, no tokio, no GPUI;
//! - every type that crosses a crate boundary lives here;
//! - changes here affect the whole workspace: keep them backwards compatible.

pub mod account;
pub mod deps;
pub mod i18n;
pub mod ids;
pub mod instance;
pub mod jobs;
pub mod launch;
pub mod loader;
pub mod progress;
pub mod sandbox;
pub mod secret;
pub mod update;

pub use account::{AccountKind, AccountRef, PlayerProfile};
pub use i18n::{Locale, Localize, Message, MessageArg};
pub use ids::{GroupId, InstanceId};
pub use instance::{InstanceConfig, PlayTime};
pub use launch::{Arg, FsGrants, LaunchPlan, LogFormat, NetworkIntent};
pub use loader::LoaderKind;
pub use progress::{LogLevel, NullProgress, ProgressSink, Stage};
pub use sandbox::{Permission, SandboxPolicy, SandboxProfile};
pub use secret::SecretString;
pub use update::UpdateChannel;
