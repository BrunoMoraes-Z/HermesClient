//! Pure view-model logic of the Server Hub (no GPUI): console colours, log line classification,
//! command history and completion, `list` parsing, the public-RCON confirmation rule, the file
//! table (sorting, selection), resource series and the editor's change counter.

use std::collections::{BTreeSet, VecDeque};

use hermes_servers::NetworkScope;
use hermes_servers::panel::FileObject;
use hermes_servers::text::{NamedColor, TextColor};

// ---------------------------------------------------------------------------
// Console colours

/// Semantic token a console colour maps to. Server colours are never painted literally: they go
/// through the theme so text stays readable on every theme (light included).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConsoleTone {
    /// The console's default text colour (`text`).
    Default,
    Success,
    Danger,
    Warning,
    Accent,
    Muted,
}

/// Maps a `§`/ANSI colour to a theme token: green → success, red → danger, yellow/gold →
/// warning, blue/aqua/purple → accent, gray → muted. Black and white (unreadable on one of the
/// theme families) fall back to the default text colour.
pub fn tone_of(color: Option<TextColor>) -> ConsoleTone {
    match color {
        None => ConsoleTone::Default,
        Some(TextColor::Named(n)) => match n {
            NamedColor::Green | NamedColor::DarkGreen => ConsoleTone::Success,
            NamedColor::Red | NamedColor::DarkRed => ConsoleTone::Danger,
            NamedColor::Yellow | NamedColor::Gold => ConsoleTone::Warning,
            NamedColor::Blue
            | NamedColor::DarkBlue
            | NamedColor::Aqua
            | NamedColor::DarkAqua
            | NamedColor::LightPurple
            | NamedColor::DarkPurple => ConsoleTone::Accent,
            NamedColor::Gray | NamedColor::DarkGray => ConsoleTone::Muted,
            NamedColor::Black | NamedColor::White => ConsoleTone::Default,
        },
        Some(TextColor::Rgb(rgb)) => tone_of_rgb(rgb),
    }
}

/// Nearest semantic tone of an arbitrary RGB colour (hex `§x` codes, ANSI 256/true colour).
fn tone_of_rgb([r, g, b]: [u8; 3]) -> ConsoleTone {
    let (r, g, b) = (f32::from(r) / 255., f32::from(g) / 255., f32::from(b) / 255.);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let saturation = if max <= 0. { 0. } else { delta / max };
    if saturation < 0.25 || delta < 0.1 {
        // Grays: dark ones are secondary text, light ones the default colour.
        return if max < 0.75 { ConsoleTone::Muted } else { ConsoleTone::Default };
    }
    let hue = if max == r {
        60. * (((g - b) / delta).rem_euclid(6.))
    } else if max == g {
        60. * ((b - r) / delta + 2.)
    } else {
        60. * ((r - g) / delta + 4.)
    };
    match hue {
        h if !(20. ..300.).contains(&h) => ConsoleTone::Danger,
        h if h < 70. => ConsoleTone::Warning,
        h if h < 165. => ConsoleTone::Success,
        _ => ConsoleTone::Accent,
    }
}

// ---------------------------------------------------------------------------
// Panel console lines

/// Level badge of a panel console line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineLevel {
    Info,
    Warn,
    Error,
    /// Wings/panel messages (`[Pterodactyl Daemon]: ...`, daemon events).
    Panel,
    /// A command the user sent from Hermes.
    Command,
}

/// One classified console line: time (`HH:MM:SS` when the server printed one), level and the
/// rest of the text (still raw: it may contain formatting codes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassifiedLine {
    pub time: Option<String>,
    pub level: LineLevel,
    pub text: String,
}

/// Splits a plain console line into time, level and message. Understands the Paper/Spigot format
/// (`[21:40:12 INFO]: text`), the vanilla/Fabric one (`[21:40:12] [Server thread/WARN]: text`) and
/// the daemon prefix (`[Pterodactyl Daemon]: text`). Anything else is `Info` without a time.
pub fn classify_line(plain: &str) -> ClassifiedLine {
    let trimmed = plain.trim_start();
    if trimmed.starts_with("[Pterodactyl Daemon]") || trimmed.starts_with("[Pelican Daemon]") {
        return ClassifiedLine { time: None, level: LineLevel::Panel, text: trimmed.to_owned() };
    }
    let level_of = |s: &str| {
        let up = s.to_ascii_uppercase();
        if up.ends_with("WARN") || up.ends_with("WARNING") {
            LineLevel::Warn
        } else if up.ends_with("ERROR") || up.ends_with("SEVERE") || up.ends_with("FATAL") {
            LineLevel::Error
        } else {
            LineLevel::Info
        }
    };
    // `[HH:MM:SS LEVEL]: text`
    if let Some(inner) = trimmed.strip_prefix('[')
        && let Some((head, rest)) = inner.split_once(']')
    {
        let mut words = head.split_whitespace();
        if let Some(time) = words.next().filter(|t| is_clock(t)) {
            let level_word = words.next();
            let rest = rest.trim_start();
            // Vanilla: `[time] [thread/LEVEL]: text`
            if level_word.is_none()
                && let Some(inner2) = rest.strip_prefix('[')
                && let Some((thread, rest2)) = inner2.split_once(']')
            {
                let level = level_of(thread.rsplit('/').next().unwrap_or(thread));
                let text = rest2.trim_start_matches(':').trim_start().to_owned();
                return ClassifiedLine { time: Some(time.to_owned()), level, text };
            }
            let level = level_word.map(level_of).unwrap_or(LineLevel::Info);
            let text = rest.trim_start_matches(':').trim_start().to_owned();
            return ClassifiedLine { time: Some(time.to_owned()), level, text };
        }
    }
    let level = if trimmed.starts_with("java.") || trimmed.starts_with("\tat ") || trimmed.starts_with("Caused by:") {
        LineLevel::Error
    } else {
        LineLevel::Info
    };
    ClassifiedLine { time: None, level, text: trimmed.to_owned() }
}

fn is_clock(s: &str) -> bool {
    let parts: Vec<&str> = s.split(':').collect();
    parts.len() == 3 && parts.iter().all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit()))
}

// ---------------------------------------------------------------------------
// Command history

/// Commands sent from a console, newest last, with ↑/↓ navigation that keeps the line being
/// typed (the "draft") when the user walks back down past the newest entry.
#[derive(Debug, Clone, Default)]
pub struct CommandHistory {
    entries: Vec<String>,
    /// Index into `entries` while navigating; `None` = editing the draft.
    cursor: Option<usize>,
    draft: String,
}

impl CommandHistory {
    pub const MAX: usize = 200;

    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Records a sent command (consecutive duplicates collapse) and leaves navigation.
    pub fn push(&mut self, command: &str) {
        let command = command.trim();
        self.cursor = None;
        self.draft.clear();
        if command.is_empty() {
            return;
        }
        if self.entries.last().is_some_and(|l| l == command) {
            return;
        }
        self.entries.push(command.to_owned());
        if self.entries.len() > Self::MAX {
            self.entries.remove(0);
        }
    }

    /// ↑: the previous (older) entry. `current` is the input's text, kept as the draft when
    /// navigation starts. `None` when there is nothing older.
    pub fn older(&mut self, current: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let next = match self.cursor {
            None => {
                self.draft = current.to_owned();
                self.entries.len() - 1
            }
            Some(0) => return None,
            Some(i) => i - 1,
        };
        self.cursor = Some(next);
        Some(self.entries[next].clone())
    }

    /// ↓: the next (newer) entry, or the draft after the newest one. `None` when not navigating.
    pub fn newer(&mut self) -> Option<String> {
        let i = self.cursor?;
        if i + 1 < self.entries.len() {
            self.cursor = Some(i + 1);
            Some(self.entries[i + 1].clone())
        } else {
            self.cursor = None;
            Some(std::mem::take(&mut self.draft))
        }
    }

    /// Most recent entry containing `needle` (case-insensitive) older than `before` (Ctrl+R).
    pub fn search(&self, needle: &str, before: Option<usize>) -> Option<(usize, &str)> {
        let needle = needle.to_lowercase();
        let end = before.unwrap_or(self.entries.len()).min(self.entries.len());
        self.entries[..end]
            .iter()
            .enumerate()
            .rev()
            .find(|(_, e)| e.to_lowercase().contains(&needle))
            .map(|(i, e)| (i, e.as_str()))
    }
}

// ---------------------------------------------------------------------------
// Tab completion

/// Commands offered by Tab completion (vanilla server commands plus `save-all`/`tps`).
pub const COMMON_COMMANDS: &[&str] = &[
    "ban",
    "ban-ip",
    "banlist",
    "clear",
    "deop",
    "difficulty",
    "effect",
    "gamemode",
    "gamerule",
    "give",
    "help",
    "kick",
    "kill",
    "list",
    "me",
    "msg",
    "op",
    "pardon",
    "pardon-ip",
    "save-all",
    "save-off",
    "save-on",
    "say",
    "seed",
    "setworldspawn",
    "spawnpoint",
    "stop",
    "tell",
    "time",
    "tp",
    "tps",
    "weather",
    "whitelist",
    "xp",
];

/// Sub-arguments of commands, keyed by the words before the one being completed.
fn sub_arguments(prefix: &[&str]) -> Option<&'static [&'static str]> {
    Some(match prefix {
        ["whitelist"] => &["add", "list", "off", "on", "reload", "remove"],
        ["gamemode"] => &["adventure", "creative", "spectator", "survival"],
        ["weather"] => &["clear", "rain", "thunder"],
        ["time"] => &["add", "query", "set"],
        ["time", "set"] => &["day", "midnight", "night", "noon"],
        ["time", "query"] => &["day", "daytime", "gametime"],
        ["difficulty"] => &["easy", "hard", "normal", "peaceful"],
        _ => return None,
    })
}

/// Whether the word after `prefix` is a player name.
fn expects_player(prefix: &[&str]) -> bool {
    matches!(
        prefix,
        ["whitelist", "add" | "remove"]
            | ["op" | "deop" | "kick" | "ban" | "pardon" | "tp" | "give" | "msg" | "tell" | "kill" | "clear" | "xp"]
            | ["gamemode", _]
            | ["tp", _]
    )
}

/// A completion candidate: the full line after accepting it, and the inserted word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub line: String,
    pub word: String,
    /// The word is a player name (shown with a person icon).
    pub player: bool,
}

/// Candidates for the last word of `input`: command names for the first word, known
/// sub-arguments, else player names (`players`, most relevant first). Case-insensitive prefix
/// match; at most `limit` results.
pub fn complete(input: &str, players: &[String], limit: usize) -> Vec<Completion> {
    let trailing_space = input.ends_with(' ');
    let mut words: Vec<&str> = input.split_whitespace().collect();
    let current = if trailing_space { "" } else { words.pop().unwrap_or("") };
    let current_lower = current.to_lowercase();
    let head: String = if words.is_empty() { String::new() } else { format!("{} ", words.join(" ")) };
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let prefix: Vec<&str> = lower.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    let mut push = |word: &str, player: bool| {
        if word.to_lowercase().starts_with(&current_lower) && !word.eq_ignore_ascii_case(current) {
            out.push(Completion { line: format!("{head}{word}"), word: word.to_owned(), player });
        }
    };
    if prefix.is_empty() {
        for c in COMMON_COMMANDS {
            push(c, false);
        }
    } else if let Some(args) = sub_arguments(&prefix) {
        for a in args {
            push(a, false);
        }
    } else if expects_player(&prefix) {
        let mut seen = BTreeSet::new();
        for p in players {
            if seen.insert(p.to_lowercase()) {
                push(p, true);
            }
        }
    }
    out.truncate(limit);
    out
}

// ---------------------------------------------------------------------------
// `list` response

/// Online players from the `list` command.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlayerList {
    pub online: u32,
    pub max: u32,
    pub names: Vec<String>,
}

/// Parses the `list` reply (formatting already stripped): vanilla `There are 3 of a max of 10
/// players online: a, b, c`, Paper/Spigot `There are 3 out of maximum 10 players online.` with the
/// names on the following lines (`default: a, b`). `None` when the text is not a `list` reply.
pub fn parse_player_list(plain: &str) -> Option<PlayerList> {
    let mut lines = plain.lines();
    let first = lines.next()?.trim();
    let lower = first.to_lowercase();
    if !lower.starts_with("there are") {
        return None;
    }
    let numbers: Vec<u32> = first
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .take(2)
        .collect();
    let (online, max) = match numbers.as_slice() {
        [a, b, ..] => (*a, *b),
        _ => return None,
    };
    let mut names = Vec::new();
    let mut add_names = |s: &str| {
        for n in s.split(',') {
            let n = n.trim();
            // Ranks or prefixes may precede the name (`[Admin] Bruno_MC`): keep the last word.
            let n = n.rsplit(' ').next().unwrap_or(n).trim();
            if !n.is_empty() && n.len() <= 32 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                names.push(n.to_owned());
            }
        }
    };
    if let Some((_, after)) = first.split_once(':') {
        add_names(after);
    }
    for line in lines {
        let line = line.trim();
        let names_part = line.split_once(':').map(|(_, a)| a).unwrap_or(line);
        add_names(names_part);
    }
    Some(PlayerList { online, max, names })
}

// ---------------------------------------------------------------------------
// RCON on public addresses

/// Whether connecting needs the extra "send the password in clear text over the internet?"
/// confirmation: the address is not loopback/private (a host name that could not be resolved
/// counts as public) and the user has not accepted it for this connection yet.
pub fn rcon_needs_confirmation(scope: NetworkScope, accepted: bool) -> bool {
    scope.plaintext_warning() && !accepted
}

/// Key under which an acceptance is remembered: the connection plus its address, so editing the
/// host or port asks again.
pub fn acceptance_key(connection: &str, host: &str, port: u16) -> String {
    format!("{connection}@{}:{port}", host.trim().to_ascii_lowercase())
}

// ---------------------------------------------------------------------------
// File table

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileColumn {
    #[default]
    Name,
    Size,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileSort {
    pub column: FileColumn,
    pub ascending: bool,
}

impl Default for FileSort {
    fn default() -> Self {
        Self { column: FileColumn::Name, ascending: true }
    }
}

impl FileSort {
    /// Header click: the same column flips the direction, another column starts ascending.
    pub fn toggle(self, column: FileColumn) -> Self {
        if self.column == column {
            Self { column, ascending: !self.ascending }
        } else {
            Self { column, ascending: true }
        }
    }
}

/// Sorts a listing: folders first, then by the column (name ties broken case-insensitively).
pub fn sort_files(files: &mut [FileObject], sort: FileSort) {
    files.sort_by(|a, b| {
        let dirs = b.is_directory().cmp(&a.is_directory());
        if dirs != std::cmp::Ordering::Equal {
            return dirs;
        }
        let by_name = a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name));
        let ord = match sort.column {
            FileColumn::Name => by_name,
            FileColumn::Size => a.size.cmp(&b.size).then(by_name),
            FileColumn::Modified => a.modified_at.cmp(&b.modified_at).then(by_name),
        };
        if sort.ascending { ord } else { ord.reverse() }
    });
}

/// Keeps the entries whose name contains `filter` (case-insensitive).
pub fn filter_files<'a>(files: &'a [FileObject], filter: &str) -> Vec<&'a FileObject> {
    let f = filter.trim().to_lowercase();
    files.iter().filter(|x| f.is_empty() || x.name.to_lowercase().contains(&f)).collect()
}

/// Multi-selection of the file table (by name inside the current folder).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileSelection {
    names: BTreeSet<String>,
}

impl FileSelection {
    pub fn toggle(&mut self, name: &str) {
        if !self.names.remove(name) {
            self.names.insert(name.to_owned());
        }
    }

    pub fn contains(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    pub fn clear(&mut self) {
        self.names.clear();
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn names(&self) -> Vec<String> {
        self.names.iter().cloned().collect()
    }

    /// Header checkbox: selects every visible entry, or clears when all of them are selected.
    pub fn toggle_all(&mut self, visible: &[&str]) {
        if !visible.is_empty() && visible.iter().all(|n| self.names.contains(*n)) {
            self.names.clear();
        } else {
            self.names = visible.iter().map(|n| (*n).to_owned()).collect();
        }
    }

    /// Whether every visible entry is selected (header checkbox state).
    pub fn all_selected(&self, visible: &[&str]) -> bool {
        !visible.is_empty() && visible.iter().all(|n| self.names.contains(*n))
    }

    /// Drops names that are no longer listed (after a refresh).
    pub fn retain_existing(&mut self, files: &[FileObject]) {
        self.names.retain(|n| files.iter().any(|f| &f.name == n));
    }

    /// Total size of the selected files (folders count 0).
    pub fn total_size(&self, files: &[FileObject]) -> u64 {
        files.iter().filter(|f| self.names.contains(&f.name) && f.is_file).map(|f| f.size).sum()
    }
}

/// Archives the panel can extract.
pub fn is_archive(name: &str) -> bool {
    let n = name.to_lowercase();
    [".zip", ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".rar", ".gz"]
        .iter()
        .any(|e| n.ends_with(e))
}

/// Why a file cannot be opened in the text editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Editability {
    Editable,
    TooLarge,
    Binary,
}

/// Extensions treated as binary regardless of the reported mimetype.
const BINARY_EXTENSIONS: &[&str] = &[
    "jar", "zip", "gz", "tgz", "tar", "rar", "7z", "png", "jpg", "jpeg", "gif", "webp", "ico", "dat", "dat_old", "mca",
    "mcr", "nbt", "db", "sqlite", "class", "so", "dll", "exe", "bin", "lck", "ogg", "mp3", "wav",
];

pub fn editability(file: &FileObject, limit: u64) -> Editability {
    let ext = file.name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    if !file.is_file || BINARY_EXTENSIONS.contains(&ext.as_str()) {
        return Editability::Binary;
    }
    let mime = file.mimetype.to_lowercase();
    let textual = mime.is_empty()
        || mime.starts_with("text/")
        || mime.contains("json")
        || mime.contains("yaml")
        || mime.contains("xml")
        || mime.contains("toml")
        || mime.contains("javascript")
        || mime == "inode/x-empty"
        || mime == "application/x-empty";
    if !textual {
        return Editability::Binary;
    }
    if file.size > limit { Editability::TooLarge } else { Editability::Editable }
}

/// Editor language name from the file extension (status bar and highlighting).
pub fn language_of(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).as_deref() {
        Some("yml" | "yaml") => "yaml",
        Some("json" | "mcmeta") => "json",
        Some("toml") => "toml",
        Some("properties" | "cfg" | "conf" | "ini") => "properties",
        Some("js") => "javascript",
        Some("sh") => "bash",
        Some("xml") => "xml",
        Some("md") => "markdown",
        _ => "text",
    }
}

/// Number of lines that differ between the saved text and the buffer (line by line, plus added
/// or removed lines at the end): the "2 unsaved changes" counter.
pub fn changed_lines(original: &str, current: &str) -> usize {
    if original == current {
        return 0;
    }
    let a: Vec<&str> = original.lines().collect();
    let b: Vec<&str> = current.lines().collect();
    // Common prefix and suffix, then the larger of the two middles.
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..].iter().rev().zip(b[prefix..].iter().rev()).take_while(|(x, y)| x == y).count();
    let changed = (a.len() - prefix - suffix).max(b.len() - prefix - suffix);
    // Only a trailing newline differs.
    changed.max(1)
}

// ---------------------------------------------------------------------------
// Resource series

/// Last `cap` samples of a metric (sparklines).
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    cap: usize,
    values: VecDeque<f32>,
}

impl Series {
    pub fn new(cap: usize) -> Self {
        Self { cap: cap.max(2), values: VecDeque::new() }
    }

    pub fn push(&mut self, v: f32) {
        let v = if v.is_finite() { v.max(0.) } else { 0. };
        self.values.push_back(v);
        while self.values.len() > self.cap {
            self.values.pop_front();
        }
    }

    pub fn values(&self) -> impl Iterator<Item = f32> + '_ {
        self.values.iter().copied()
    }

    pub fn last(&self) -> Option<f32> {
        self.values.back().copied()
    }

    pub fn max(&self) -> f32 {
        self.values.iter().copied().fold(0., f32::max)
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn clear(&mut self) {
        self.values.clear();
    }
}

/// Bytes/second from cumulative counters (`stats` events carry totals since start).
#[derive(Debug, Clone, Copy, Default)]
pub struct RateMeter {
    last: Option<(u64, f64)>,
}

impl RateMeter {
    /// `total` bytes at time `secs`; returns the rate since the previous sample (0 on the first
    /// sample or when the counter went backwards, i.e. the server restarted).
    pub fn sample(&mut self, total: u64, secs: f64) -> f64 {
        let rate = match self.last {
            Some((prev, t)) if total >= prev && secs > t => (total - prev) as f64 / (secs - t),
            _ => 0.,
        };
        self.last = Some((total, secs));
        rate
    }
}

/// Splits a duration in milliseconds into (days, hours, minutes) for display.
pub fn split_uptime(ms: u64) -> (u64, u64, u64) {
    let mins = ms / 60_000;
    (mins / (24 * 60), (mins / 60) % 24, mins % 60)
}

/// Fraction `used/limit` clamped to 0..=1; `None` when the limit is unlimited (0).
pub fn usage_fraction(used: f64, limit: f64) -> Option<f32> {
    (limit > 0.).then(|| (used / limit).clamp(0., 1.) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_colours_map_to_semantic_tokens() {
        let n = |c| tone_of(Some(TextColor::Named(c)));
        assert_eq!(n(NamedColor::Green), ConsoleTone::Success);
        assert_eq!(n(NamedColor::DarkGreen), ConsoleTone::Success);
        assert_eq!(n(NamedColor::Red), ConsoleTone::Danger);
        assert_eq!(n(NamedColor::Gold), ConsoleTone::Warning);
        assert_eq!(n(NamedColor::Yellow), ConsoleTone::Warning);
        assert_eq!(n(NamedColor::Aqua), ConsoleTone::Accent);
        assert_eq!(n(NamedColor::DarkBlue), ConsoleTone::Accent);
        assert_eq!(n(NamedColor::Gray), ConsoleTone::Muted);
        assert_eq!(n(NamedColor::DarkGray), ConsoleTone::Muted);
        // Unreadable on one theme family: the default text colour instead.
        assert_eq!(n(NamedColor::Black), ConsoleTone::Default);
        assert_eq!(n(NamedColor::White), ConsoleTone::Default);
        assert_eq!(tone_of(None), ConsoleTone::Default);
    }

    #[test]
    fn rgb_colours_map_by_hue() {
        let rgb = |r, g, b| tone_of(Some(TextColor::Rgb([r, g, b])));
        assert_eq!(rgb(255, 0, 128), ConsoleTone::Danger);
        assert_eq!(rgb(255, 0, 0), ConsoleTone::Danger);
        assert_eq!(rgb(255, 170, 0), ConsoleTone::Warning);
        assert_eq!(rgb(40, 200, 90), ConsoleTone::Success);
        assert_eq!(rgb(60, 120, 255), ConsoleTone::Accent);
        assert_eq!(rgb(128, 128, 128), ConsoleTone::Muted);
        assert_eq!(rgb(240, 240, 240), ConsoleTone::Default);
        // Parsed text keeps working end to end.
        let t = hermes_servers::StyledText::parse("§aok §cfail §7dim");
        let tones: Vec<_> = t.spans.iter().map(|s| tone_of(s.style.color)).collect();
        assert_eq!(tones, vec![ConsoleTone::Success, ConsoleTone::Danger, ConsoleTone::Muted]);
    }

    #[test]
    fn console_lines_are_classified() {
        let l = classify_line("[21:40:12 INFO]: Starting minecraft server version 1.21.4");
        assert_eq!(l.time.as_deref(), Some("21:40:12"));
        assert_eq!(l.level, LineLevel::Info);
        assert_eq!(l.text, "Starting minecraft server version 1.21.4");

        let l = classify_line("[22:04:11 WARN]: Can't keep up!");
        assert_eq!(l.level, LineLevel::Warn);

        let l = classify_line("[22:07:15] [Server thread/ERROR]: Could not pass event");
        assert_eq!(l.time.as_deref(), Some("22:07:15"));
        assert_eq!(l.level, LineLevel::Error);
        assert_eq!(l.text, "Could not pass event");

        let l = classify_line("[Pterodactyl Daemon]: Server marked as running...");
        assert_eq!(l.level, LineLevel::Panel);

        let l = classify_line("java.lang.NullPointerException: boom");
        assert_eq!((l.time, l.level), (None, LineLevel::Error));

        let l = classify_line("plain text");
        assert_eq!((l.time, l.level, l.text.as_str()), (None, LineLevel::Info, "plain text"));
        // Brackets that are not a clock stay in the text.
        assert_eq!(classify_line("[Server] hi").text, "[Server] hi");
    }

    #[test]
    fn history_navigation_keeps_the_draft() {
        let mut h = CommandHistory::default();
        assert_eq!(h.older("x"), None);
        h.push("list");
        h.push("tps");
        h.push("tps");
        h.push("  ");
        assert_eq!(h.entries(), ["list", "tps"]);
        assert_eq!(h.older("say hel").as_deref(), Some("tps"));
        assert_eq!(h.older("ignored").as_deref(), Some("list"));
        assert_eq!(h.older("ignored"), None, "stays on the oldest");
        assert_eq!(h.newer().as_deref(), Some("tps"));
        assert_eq!(h.newer().as_deref(), Some("say hel"), "back to the draft");
        assert_eq!(h.newer(), None);
        h.push("say hello");
        assert_eq!(h.search("SAY", None), Some((2, "say hello")));
        assert_eq!(h.search("say", Some(2)), None);
        for i in 0..250 {
            h.push(&format!("c{i}"));
        }
        assert_eq!(h.len(), CommandHistory::MAX);
    }

    #[test]
    fn completion_of_commands_arguments_and_players() {
        let players = vec!["Steve_Builder".to_owned(), "Stella_R".to_owned(), "steve_builder".to_owned()];
        let c = complete("whi", &players, 8);
        assert_eq!(c[0].line, "whitelist");
        let c = complete("whitelist a", &players, 8);
        assert_eq!(c.iter().map(|c| c.line.as_str()).collect::<Vec<_>>(), ["whitelist add"]);
        let c = complete("whitelist add Ste", &players, 8);
        assert_eq!(c.len(), 2, "names are de-duplicated case-insensitively");
        assert_eq!(c[0].line, "whitelist add Steve_Builder");
        assert!(c[0].player);
        let c = complete("time set ", &players, 8);
        assert!(c.iter().any(|c| c.line == "time set day"));
        let c = complete("gamemode creative St", &players, 8);
        assert_eq!(c.len(), 2);
        assert!(complete("say Ste", &players, 8).is_empty(), "free text is not completed");
        assert!(complete("list", &players, 8).is_empty(), "exact match offers nothing");
    }

    #[test]
    fn list_replies_are_parsed() {
        let p = parse_player_list("There are 3 of a max of 10 players online: Bruno_MC, Lucas_Gamer, Ana_Bia").unwrap();
        assert_eq!((p.online, p.max), (3, 10));
        assert_eq!(p.names, ["Bruno_MC", "Lucas_Gamer", "Ana_Bia"]);
        let p = parse_player_list("There are 0 of a max of 20 players online: ").unwrap();
        assert_eq!((p.online, p.max, p.names.len()), (0, 20, 0));
        let p = parse_player_list("There are 2 out of maximum 50 players online.\ndefault: [Admin] Bruno_MC, Ana_Bia")
            .unwrap();
        assert_eq!(p.names, ["Bruno_MC", "Ana_Bia"]);
        assert!(parse_player_list("Unknown command").is_none());
    }

    #[test]
    fn public_rcon_needs_one_confirmation() {
        assert!(!rcon_needs_confirmation(NetworkScope::Loopback, false));
        assert!(!rcon_needs_confirmation(NetworkScope::Private, false));
        assert!(rcon_needs_confirmation(NetworkScope::Public, false));
        assert!(rcon_needs_confirmation(NetworkScope::Unresolved, false), "unknown counts as public");
        assert!(!rcon_needs_confirmation(NetworkScope::Public, true));
        assert_eq!(acceptance_key("abc", " MC.Example.com ", 25575), "abc@mc.example.com:25575");
        assert_ne!(acceptance_key("abc", "a", 1), acceptance_key("abc", "a", 2));
    }

    fn file(name: &str, dir: bool, size: u64, modified: &str) -> FileObject {
        FileObject {
            name: name.into(),
            is_file: !dir,
            size,
            modified_at: modified.into(),
            mimetype: if dir { "inode/directory".into() } else { "text/plain".into() },
            ..Default::default()
        }
    }

    #[test]
    fn file_table_sorts_folders_first() {
        let mut files = vec![
            file("b.jar", false, 10, "2026-01-02"),
            file("Zeta", true, 0, "2026-01-01"),
            file("a.yml", false, 30, "2026-01-03"),
            file("alpha", true, 0, "2026-01-05"),
        ];
        sort_files(&mut files, FileSort::default());
        assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["alpha", "Zeta", "a.yml", "b.jar"]);
        let sort = FileSort::default().toggle(FileColumn::Size).toggle(FileColumn::Size);
        assert!(!sort.ascending);
        sort_files(&mut files, sort);
        assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Zeta", "alpha", "a.yml", "b.jar"]);
        sort_files(&mut files, FileSort { column: FileColumn::Modified, ascending: true });
        assert_eq!(files[2].name, "b.jar");
        assert_eq!(filter_files(&files, "A.").len(), 1);
        assert_eq!(filter_files(&files, "  ").len(), 4);
    }

    #[test]
    fn file_selection() {
        let files = vec![file("a", false, 5, ""), file("b", false, 7, ""), file("dir", true, 0, "")];
        let mut s = FileSelection::default();
        s.toggle("a");
        s.toggle("dir");
        assert_eq!(s.len(), 2);
        assert_eq!(s.total_size(&files), 5);
        s.toggle("a");
        assert!(!s.contains("a"));
        let visible = ["a", "b", "dir"];
        s.toggle_all(&visible);
        assert!(s.all_selected(&visible));
        s.toggle_all(&visible);
        assert!(s.is_empty());
        s.toggle("gone");
        s.toggle("b");
        s.retain_existing(&files);
        assert_eq!(s.names(), ["b"]);
    }

    #[test]
    fn editability_and_archives() {
        let limit = 1024;
        assert_eq!(editability(&file("config.yml", false, 10, ""), limit), Editability::Editable);
        assert_eq!(editability(&file("big.log", false, 4096, ""), limit), Editability::TooLarge);
        assert_eq!(editability(&file("paper.jar", false, 10, ""), limit), Editability::Binary);
        assert_eq!(editability(&file("plugins", true, 0, ""), limit), Editability::Binary);
        assert!(is_archive("backup.tar.gz") && is_archive("x.ZIP") && !is_archive("x.yml"));
        assert_eq!(language_of("config.YML"), "yaml");
    }

    #[test]
    fn changed_line_counter() {
        assert_eq!(changed_lines("a\nb\nc", "a\nb\nc"), 0);
        assert_eq!(changed_lines("a\nb\nc", "a\nX\nc"), 1);
        assert_eq!(changed_lines("a\nb\nc", "a\nX\nY"), 2);
        assert_eq!(changed_lines("a\nb", "a\nb\nc\nd"), 2);
        assert_eq!(changed_lines("a\nb\n", "a\nb"), 1);
    }

    #[test]
    fn series_and_rates() {
        let mut s = Series::new(3);
        for v in [1., 5., f32::NAN, -2.] {
            s.push(v);
        }
        assert_eq!(s.values().collect::<Vec<_>>(), [5., 0., 0.]);
        assert_eq!(s.max(), 5.);
        let mut r = RateMeter::default();
        assert_eq!(r.sample(1000, 0.), 0.);
        assert_eq!(r.sample(3000, 2.), 1000.);
        assert_eq!(r.sample(10, 3.), 0., "counter reset after a restart");
        assert_eq!(split_uptime(((3 * 60) + 12) * 60_000), (0, 3, 12));
        assert_eq!(split_uptime(26 * 3_600_000), (1, 2, 0));
        assert_eq!(usage_fraction(3., 6.), Some(0.5));
        assert_eq!(usage_fraction(3., 0.), None);
    }
}
