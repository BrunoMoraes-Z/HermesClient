//! Launcher log: a `tracing` subscriber whose filter can change while Hermes runs.
//!
//! The default filter comes from `RUST_LOG` (any `EnvFilter` directive, `info` when unset). The
//! level picked in Settings → Advanced replaces it live; picking "Default" goes back to `RUST_LOG`.

use std::sync::OnceLock;

use hermes_store::LogLevel;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::{EnvFilter, Registry, reload};

static FILTER: OnceLock<reload::Handle<EnvFilter, Registry>> = OnceLock::new();

/// The default filter: `RUST_LOG` when set (and valid), else `info`.
pub fn default_directive() -> String {
    std::env::var("RUST_LOG").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "info".to_owned())
}

fn default_filter() -> EnvFilter {
    EnvFilter::try_new(default_directive()).unwrap_or_else(|_| EnvFilter::new("info"))
}

/// Filter for a level picked by the user, or the default one.
fn filter_for(level: Option<LogLevel>) -> EnvFilter {
    match level {
        Some(l) => EnvFilter::new(l.as_str()),
        None => default_filter(),
    }
}

/// Installs the global subscriber with the default filter. Call once, first thing.
pub fn init() {
    let (filter, handle) = reload::Layer::new(default_filter());
    let _ = FILTER.set(handle);
    let _ = tracing_subscriber::registry().with(filter).with(tracing_subscriber::fmt::layer()).try_init();
}

/// Applies the level picked in the settings (`None` = default from `RUST_LOG`).
pub fn set_level(level: Option<LogLevel>) {
    let Some(handle) = FILTER.get() else { return };
    let directive = level.map_or_else(default_directive, |l| l.as_str().to_owned());
    match handle.reload(filter_for(level)) {
        Ok(()) => tracing::info!("log filter is now '{directive}'"),
        Err(e) => tracing::warn!("could not change the log filter: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_level_is_a_valid_filter() {
        for l in LogLevel::ALL {
            assert!(EnvFilter::try_new(l.as_str()).is_ok(), "{l:?}");
        }
    }
}
