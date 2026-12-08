//! Per-instance play time (`docs/04` §9.1): session tracking, persistence in `playtime.toml`
//! and locale-aware formatting.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hermes_core::instance::SessionRecord;
use hermes_core::{Locale, PlayTime};
use time::OffsetDateTime;

use crate::error::Result;
use crate::repo::{InstanceRepo, ListedInstance, PLAYTIME_FILE};

/// Write interval during a session.
pub const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(60);

/// Reads `playtime.toml` (missing or invalid = zero; the file is statistics only).
pub fn load_playtime(instance_dir: &Path) -> PlayTime {
    let path = instance_dir.join(PLAYTIME_FILE);
    if !path.exists() {
        return PlayTime::default();
    }
    match hermes_store::read_toml(&path) {
        Ok(pt) => pt,
        Err(e) => {
            tracing::warn!(error = %e, "invalid playtime.toml; ignoring");
            PlayTime::default()
        }
    }
}

/// Tracks one game session.
///
/// The file is always derived from `base` (state before the session) + the current session, so
/// repeated checkpoints never double count; if the launcher dies, the last checkpoint already
/// contains the session so far.
#[derive(Debug)]
pub struct PlaytimeTracker {
    path: PathBuf,
    base: PlayTime,
    start_wall: OffsetDateTime,
    start: Instant,
}

impl PlaytimeTracker {
    /// Starts counting now (call when the game process is created).
    pub fn start(instance_dir: &Path) -> Self {
        let now = OffsetDateTime::now_utc();
        Self {
            path: instance_dir.join(PLAYTIME_FILE),
            base: load_playtime(instance_dir),
            start_wall: now.replace_nanosecond(0).unwrap_or(now),
            start: Instant::now(),
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    fn snapshot(&self, exit_code: Option<i32>) -> PlayTime {
        let mut pt = self.base.clone();
        pt.record(SessionRecord { start: self.start_wall, duration_secs: self.elapsed().as_secs(), exit_code });
        pt
    }

    /// Writes the partial state (atomic write).
    pub fn checkpoint(&self) -> Result<PlayTime> {
        let pt = self.snapshot(None);
        hermes_store::write_toml(&self.path, &pt)?;
        Ok(pt)
    }

    /// Ends the session (process exited) and writes.
    pub fn finish(self, exit_code: Option<i32>) -> Result<PlayTime> {
        let pt = self.snapshot(exit_code);
        hermes_store::write_toml(&self.path, &pt)?;
        Ok(pt)
    }

    /// Tracks until `exit` resolves (with the exit code), writing every `interval`.
    pub async fn track_until<F>(instance_dir: &Path, interval: Duration, exit: F) -> Result<PlayTime>
    where
        F: Future<Output = Option<i32>>,
    {
        let tracker = Self::start(instance_dir);
        let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
        tokio::pin!(exit);
        loop {
            tokio::select! {
                code = &mut exit => return tracker.finish(code),
                _ = ticker.tick() => {
                    if let Err(e) = tracker.checkpoint() {
                        tracing::warn!(error = %e, "failed to write play time checkpoint");
                    }
                }
            }
        }
    }
}

/// Total play time of every loadable instance (Library header).
/// To honor filters, use [`total_secs_for`] with the visible folders.
pub fn total_secs(repo: &InstanceRepo) -> Result<u64> {
    let dirs: Vec<PathBuf> = repo
        .list()?
        .into_iter()
        .filter_map(|i| match i {
            ListedInstance::Ok(inst) => Some(inst.dir),
            ListedInstance::Broken { .. } => None,
        })
        .collect();
    Ok(total_secs_for(dirs.iter().map(PathBuf::as_path)))
}

pub fn total_secs_for<'a>(instance_dirs: impl IntoIterator<Item = &'a Path>) -> u64 {
    instance_dirs.into_iter().map(|d| load_playtime(d).total_secs).sum()
}

/// Integer with the locale's thousands separator (`10532` → `10,532` en-US / `10.532` pt-BR).
pub fn format_thousands(n: u64, locale: Locale) -> String {
    let sep = match locale {
        Locale::EnUs => ',',
        Locale::PtBr => '.',
    };
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

/// Library card: `—` (never played), `25 min`, `41 h 12 min` (under 100 h) and `10,532 h` /
/// `10.532 h` (100 h or more: minutes are dropped). Units `h`/`min` are the same in both locales.
pub fn format_card(secs: u64, locale: Locale) -> String {
    if secs == 0 {
        return "—".into();
    }
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    if hours == 0 {
        format!("{mins} min")
    } else if hours >= 100 {
        format!("{} h", format_thousands(hours, locale))
    } else if mins == 0 {
        format!("{hours} h")
    } else {
        format!("{hours} h {mins} min")
    }
}

/// Instance header (always with minutes): `41 h 12 min`, `10,532 h 5 min`, `25 min`, `—`.
pub fn format_full(secs: u64, locale: Locale) -> String {
    if secs == 0 {
        return "—".into();
    }
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    match (hours, mins) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{} h", format_thousands(h, locale)),
        (h, m) => format!("{} h {m} min", format_thousands(h, locale)),
    }
}

/// Library total in whole hours: `11,287 h` / `11.287 h`.
pub fn format_total_hours(secs: u64, locale: Locale) -> String {
    format!("{} h", format_thousands(secs / 3600, locale))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let (pt, en) = (Locale::PtBr, Locale::EnUs);
        assert_eq!(format_card(0, pt), "—");
        assert_eq!(format_card(25 * 60 + 7, en), "25 min");
        assert_eq!(format_card(41 * 3600 + 12 * 60, pt), "41 h 12 min");
        assert_eq!(format_card(41 * 3600, en), "41 h");
        assert_eq!(format_card(10_532 * 3600 + 59 * 60, pt), "10.532 h");
        assert_eq!(format_card(10_532 * 3600 + 59 * 60, en), "10,532 h");
        assert_eq!(format_full(10_532 * 3600 + 5 * 60, pt), "10.532 h 5 min");
        assert_eq!(format_full(41 * 3600 + 12 * 60, en), "41 h 12 min");
        assert_eq!(format_total_hours(11_287 * 3600, pt), "11.287 h");
        assert_eq!(format_thousands(1_234_567, en), "1,234,567");
        assert_eq!(format_thousands(999, pt), "999");
    }

    #[test]
    fn checkpoint_never_double_counts() {
        let d = tempfile::tempdir().unwrap();
        hermes_store::write_toml(
            &d.path().join(PLAYTIME_FILE),
            &PlayTime { total_secs: 100, sessions: 1, ..Default::default() },
        )
        .unwrap();
        let mut t = PlaytimeTracker::start(d.path());
        t.start -= Duration::from_secs(30);
        t.checkpoint().unwrap();
        t.checkpoint().unwrap();
        let mid = load_playtime(d.path());
        assert_eq!(mid.sessions, 2);
        assert!(mid.total_secs >= 130);
        let fin = t.finish(Some(0)).unwrap();
        assert_eq!(fin.sessions, 2);
        assert!(fin.total_secs >= 130 && fin.total_secs < 140);
        assert_eq!(fin.last_session.unwrap().exit_code, Some(0));
        assert_eq!(total_secs_for([d.path()]), fin.total_secs);
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn track_until_checkpoints() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().to_owned();
        let exit = async {
            tokio::time::sleep(Duration::from_secs(125)).await;
            Some(0)
        };
        let pt = PlaytimeTracker::track_until(&path, CHECKPOINT_INTERVAL, exit).await.unwrap();
        assert_eq!(pt.sessions, 1);
        assert!(path.join(PLAYTIME_FILE).exists());
    }
}
