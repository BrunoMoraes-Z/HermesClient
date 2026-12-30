//! When is the game over? Its process can outlive the window by a long while (saving, syncing),
//! so a window that disappeared also ends the session.

use std::time::{Duration, Instant};

/// How long the window must stay away. The game may recreate it while starting up.
pub const WINDOW_GONE_GRACE: Duration = Duration::from_secs(5);

/// Follows the visibility of the game's window.
#[derive(Debug, Default)]
pub struct WindowWatch {
    seen: bool,
    gone_since: Option<Instant>,
}

impl WindowWatch {
    /// Feeds one observation; `true` once a window that was there has been gone long enough.
    pub fn closed(&mut self, visible: bool, now: Instant) -> bool {
        if visible {
            self.seen = true;
            self.gone_since = None;
            return false;
        }
        self.seen && now.duration_since(*self.gone_since.get_or_insert(now)) >= WINDOW_GONE_GRACE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closes_only_after_a_seen_window_stays_away() {
        let t = Instant::now();
        let at = |s| t + Duration::from_secs(s);
        let mut w = WindowWatch::default();
        assert!(!w.closed(false, at(0)) && !w.closed(false, at(60)), "no window yet: starting up");
        assert!(!w.closed(true, at(61)));
        assert!(!w.closed(false, at(62)) && !w.closed(false, at(66)));
        assert!(!w.closed(true, at(67)), "came back");
        assert!(!w.closed(false, at(70)) && !w.closed(false, at(74)));
        assert!(w.closed(false, at(75)));
    }
}
