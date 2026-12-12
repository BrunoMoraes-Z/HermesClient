//! Launcher keyboard shortcuts (design system §6): the customizable actions, their default chords,
//! chord parsing/formatting (GPUI keystroke format: `ctrl-shift-k`, `alt-left`), the chords that
//! cannot be used, and the user's map (defaults + the `[shortcuts]` overrides of `config.toml`).
//!
//! Pure logic, no GPUI: [`crate::services::shortcuts`] turns the map into key bindings, runs the
//! key capture of Settings → Shortcuts and persists changes.
//!
//! ## Rules
//!
//! * A chord is one keystroke (no multi-key sequences): modifiers + one key.
//! * Without Ctrl/Alt/⌘ only function keys (`F1`…`F24`, optionally with Shift) are accepted:
//!   letters, digits, symbols and Space would type into text fields, and Tab/Enter/arrows/
//!   Backspace/Delete/Home/End/Page keys move focus or edit text.
//! * Clipboard/undo chords (Ctrl/⌘ + A, C, V, X, Z, Y, Shift+Z) stay with text editing.
//! * Chords owned by the operating system are refused (Alt+F4, Alt+Tab, Ctrl+Esc, Alt+Esc,
//!   Alt+Space, Ctrl+Alt+Del, Ctrl+Shift+Esc and any Win/Super combination on Windows/Linux;
//!   ⌘Q, ⌘W, ⌘H, ⌘M, ⌘Tab, ⌘Space, ⌘`, ⌥⌘Esc and ⇧⌘3/4/5 on macOS).
//! * Esc alone belongs to "close dialog / clear selection". It may also be given to **Back**, and
//!   then only runs when there is nothing to close (dismiss first). Esc with a modifier (Shift+Esc,
//!   Ctrl+Esc where the OS allows it) is an ordinary chord.
//! * A chord belongs to at most one action; assigning a used chord asks to move it.

use std::collections::BTreeMap;
use std::fmt;

/// Keyboard conventions of the host OS (modifier names, reserved chords, `secondary` modifier).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOs {
    Windows,
    Mac,
    Linux,
}

impl KeyOs {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            KeyOs::Mac
        } else if cfg!(target_os = "windows") {
            KeyOs::Windows
        } else {
            KeyOs::Linux
        }
    }
}

/// One keystroke: modifiers + a key, in GPUI's key names (`k`, `,`, `left`, `escape`, `f5`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// ⌘ on macOS, the Windows/Super key elsewhere.
    pub platform: bool,
    pub key: String,
}

/// Why a chord string could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChordError {
    #[error("empty chord")]
    Empty,
    #[error("key sequences are not supported: '{0}'")]
    Sequence(String),
    #[error("unknown modifier in '{0}'")]
    Modifier(String),
    #[error("unknown key in '{0}'")]
    Key(String),
}

/// Named keys accepted besides single printable characters and `f1`…`f24`.
const NAMED_KEYS: &[&str] = &[
    "escape",
    "enter",
    "tab",
    "backspace",
    "delete",
    "insert",
    "space",
    "home",
    "end",
    "pageup",
    "pagedown",
    "left",
    "right",
    "up",
    "down",
];

/// Keys that move focus or edit text (refused without Ctrl/Alt/⌘).
const NAVIGATION_KEYS: &[&str] = &[
    "enter",
    "tab",
    "backspace",
    "delete",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "left",
    "right",
    "up",
    "down",
];

/// Modifier key names GPUI reports for a lone modifier press.
const MODIFIER_KEYS: &[&str] = &["shift", "control", "alt", "platform", "function", "capslock"];

fn is_function_key(key: &str) -> bool {
    key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n))
}

fn normalize_key(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let key = match lower.as_str() {
        "esc" => "escape",
        "return" => "enter",
        "del" => "delete",
        "ins" => "insert",
        "pgup" => "pageup",
        "pgdn" => "pagedown",
        k => k,
    };
    let ok = NAMED_KEYS.contains(&key)
        || is_function_key(key)
        || (key.chars().count() == 1 && key.chars().all(|c| c.is_ascii_graphic()));
    ok.then(|| key.to_owned())
}

impl Chord {
    /// Parses a chord in GPUI keystroke format (`ctrl-shift-k`, `alt-left`, `ctrl--`). Modifiers:
    /// `ctrl`/`control`, `alt`/`option`, `shift`, `cmd`/`super`/`win`/`platform`, and `secondary`
    /// (⌘ on macOS, Ctrl elsewhere). Case-insensitive; an uppercase letter key implies Shift.
    pub fn parse(source: &str, os: KeyOs) -> Result<Self, ChordError> {
        let s = source.trim();
        if s.is_empty() {
            return Err(ChordError::Empty);
        }
        if s.split_whitespace().count() > 1 {
            return Err(ChordError::Sequence(s.to_owned()));
        }
        let (mods, key) = if s == "-" {
            ("", "-")
        } else if let Some(m) = s.strip_suffix("--") {
            (m, "-")
        } else {
            s.rsplit_once('-').unwrap_or(("", s))
        };
        let mut chord = Chord { ctrl: false, alt: false, shift: false, platform: false, key: String::new() };
        for m in mods.split('-').filter(|m| !m.is_empty()) {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => chord.ctrl = true,
                "alt" | "option" => chord.alt = true,
                "shift" => chord.shift = true,
                "cmd" | "super" | "win" | "platform" | "meta" => chord.platform = true,
                "secondary" => {
                    if os == KeyOs::Mac {
                        chord.platform = true;
                    } else {
                        chord.ctrl = true;
                    }
                }
                _ => return Err(ChordError::Modifier(s.to_owned())),
            }
        }
        if key.len() == 1 && key.as_bytes()[0].is_ascii_uppercase() {
            chord.shift = true;
        }
        chord.key = normalize_key(key).ok_or_else(|| ChordError::Key(s.to_owned()))?;
        Ok(chord)
    }

    /// Chord from a key event (GPUI key name + modifier state). `None` for a lone modifier press or
    /// an unknown key.
    pub fn from_event(key: &str, ctrl: bool, alt: bool, shift: bool, platform: bool) -> Option<Self> {
        if MODIFIER_KEYS.contains(&key) {
            return None;
        }
        let key = normalize_key(key)?;
        Some(Chord { ctrl, alt, shift, platform, key })
    }

    /// Plain Esc (no modifiers).
    pub fn is_plain_escape(&self) -> bool {
        self.key == "escape" && !self.has_modifiers()
    }

    fn has_modifiers(&self) -> bool {
        self.ctrl || self.alt || self.shift || self.platform
    }

    /// GPUI keystroke string (`ctrl-alt-shift-cmd-key`): what `config.toml` stores and what
    /// `KeyBinding::load` takes.
    pub fn to_gpui(&self) -> String {
        let mut s = String::new();
        for (on, name) in [(self.ctrl, "ctrl-"), (self.alt, "alt-"), (self.shift, "shift-"), (self.platform, "cmd-")] {
            if on {
                s.push_str(name);
            }
        }
        s.push_str(&self.key);
        s
    }

    /// Keycap labels in display order: `["Ctrl", "Shift", "K"]`, or `["⇧", "⌘", "K"]` on macOS.
    pub fn labels(&self, os: KeyOs) -> Vec<String> {
        let mut out = Vec::new();
        if os == KeyOs::Mac {
            for (on, sym) in [(self.ctrl, "⌃"), (self.alt, "⌥"), (self.shift, "⇧"), (self.platform, "⌘")] {
                if on {
                    out.push(sym.to_owned());
                }
            }
        } else {
            let win = if os == KeyOs::Windows { "Win" } else { "Super" };
            for (on, name) in [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.platform, win)] {
                if on {
                    out.push(name.to_owned());
                }
            }
        }
        out.push(key_label(&self.key, os));
        out
    }

    /// One-line form for tooltips and hints: `Ctrl+Shift+K` / `⇧⌘K`.
    pub fn display(&self, os: KeyOs) -> String {
        let labels = self.labels(os);
        if os == KeyOs::Mac { labels.concat() } else { labels.join("+") }
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_gpui())
    }
}

/// Label of a key on a keycap.
pub fn key_label(key: &str, os: KeyOs) -> String {
    let mac = os == KeyOs::Mac;
    let s = match key {
        "left" => "←",
        "right" => "→",
        "up" => "↑",
        "down" => "↓",
        "escape" => "Esc",
        "enter" if mac => "↩",
        "enter" => "Enter",
        "backspace" if mac => "⌫",
        "backspace" => "Backspace",
        "delete" if mac => "⌦",
        "delete" => "Del",
        "tab" if mac => "⇥",
        "tab" => "Tab",
        "space" => "Space",
        "insert" => "Ins",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PgUp",
        "pagedown" => "PgDn",
        k if is_function_key(k) => return k.to_ascii_uppercase(),
        k => return k.to_uppercase(),
    };
    s.to_owned()
}

/// The customizable launcher actions. Each variant has one row in [`ACTIONS`] (same order).
///
/// ## Adding an action (extension point)
///
/// 1. Add a variant here and its row at the same position in [`ACTIONS`] (id, Fluent label id,
///    default chords, optional `enabled` predicate). Ids are stable: they are `config.toml` keys.
/// 2. Map it to its GPUI action in `services::shortcuts::action_of`, and handle that action
///    (`on_action`) where it applies.
/// 3. Add the label to `locales/{en-US,pt-BR}/screens.ftl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ShortcutAction {
    CommandPalette,
    NewInstance,
    OpenSettings,
    GoBack,
    GoForward,
    FocusFilter,
    /// Server Hub (only while `[features] server_hub` is on).
    OpenServerHub,
    /// Reload the current screen (Discover: run the search again).
    Refresh,
    /// Share world (only while `[features] share_world` is on).
    OpenShareWorld,
}

/// One row of the action registry.
pub struct ActionSpec {
    pub action: ShortcutAction,
    /// Stable id: the key of `[shortcuts]` in `config.toml`.
    pub id: &'static str,
    /// Fluent id of the action's name (Settings → Shortcuts, tooltips).
    pub label_id: &'static str,
    /// Default chords in GPUI format; `secondary` = ⌘ on macOS, Ctrl elsewhere.
    pub defaults: &'static [&'static str],
    /// Whether the action is available with this configuration (e.g. an opt-in feature). `None` =
    /// always. A disabled action is hidden in Settings and not bound, but keeps its chords so
    /// re-enabling it restores them.
    pub enabled: Option<fn(&hermes_store::GlobalConfig) -> bool>,
}

/// The action registry, in display order (`ACTIONS[i].action as usize == i`).
pub const ACTIONS: &[ActionSpec] = &[
    ActionSpec {
        action: ShortcutAction::CommandPalette,
        id: "command-palette",
        label_id: "settings-shortcut-palette",
        defaults: &["secondary-k"],
        enabled: None,
    },
    ActionSpec {
        action: ShortcutAction::NewInstance,
        id: "new-instance",
        label_id: "settings-shortcut-new-instance",
        defaults: &["secondary-n"],
        enabled: None,
    },
    ActionSpec {
        action: ShortcutAction::OpenSettings,
        id: "open-settings",
        label_id: "settings-shortcut-settings",
        defaults: &["secondary-,"],
        enabled: None,
    },
    ActionSpec {
        action: ShortcutAction::GoBack,
        id: "go-back",
        label_id: "settings-shortcut-back",
        defaults: &["alt-left"],
        enabled: None,
    },
    ActionSpec {
        action: ShortcutAction::GoForward,
        id: "go-forward",
        label_id: "settings-shortcut-forward",
        defaults: &["alt-right"],
        enabled: None,
    },
    ActionSpec {
        action: ShortcutAction::FocusFilter,
        id: "focus-filter",
        label_id: "settings-shortcut-filter",
        defaults: &["secondary-f"],
        enabled: None,
    },
    ActionSpec {
        action: ShortcutAction::OpenServerHub,
        id: "open-server-hub",
        label_id: "settings-shortcut-server-hub",
        defaults: &["secondary-shift-s"],
        enabled: Some(|c| c.features.server_hub),
    },
    ActionSpec {
        action: ShortcutAction::Refresh,
        id: "refresh",
        label_id: "settings-shortcut-refresh",
        defaults: &["f5"],
        enabled: None,
    },
    ActionSpec {
        action: ShortcutAction::OpenShareWorld,
        id: "open-share-world",
        label_id: "settings-shortcut-share-world",
        defaults: &["secondary-shift-w"],
        enabled: Some(|c| c.features.share_world),
    },
];

impl ShortcutAction {
    /// Every action, in display order.
    pub fn all() -> impl Iterator<Item = ShortcutAction> {
        ACTIONS.iter().map(|s| s.action)
    }

    /// The registry row of this action.
    pub fn spec(self) -> &'static ActionSpec {
        // Invariant (checked by `registry_matches_enum`): `ACTIONS` lists the variants in order.
        &ACTIONS[self as usize]
    }

    /// Stable id used as the key of `[shortcuts]` in `config.toml`.
    pub fn id(self) -> &'static str {
        self.spec().id
    }

    pub fn from_id(id: &str) -> Option<Self> {
        ACTIONS.iter().find(|s| s.id == id).map(|s| s.action)
    }

    /// Fluent id of the action's name.
    pub fn label_id(self) -> &'static str {
        self.spec().label_id
    }

    pub fn defaults(self, os: KeyOs) -> Vec<Chord> {
        self.spec().defaults.iter().filter_map(|s| Chord::parse(s, os).ok()).collect()
    }

    /// Whether the action is available with `config` (see [`ActionSpec::enabled`]).
    pub fn is_enabled(self, config: &hermes_store::GlobalConfig) -> bool {
        self.spec().enabled.is_none_or(|f| f(config))
    }

    /// Whether Esc alone may be bound to this action (it then runs only when nothing is open).
    pub fn allows_plain_escape(self) -> bool {
        self == ShortcutAction::GoBack
    }
}

/// Why a chord cannot be bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reserved {
    /// Types text (a letter, digit, symbol or Space without Ctrl/Alt/⌘).
    TextInput,
    /// Moves focus or edits text (Tab, Enter, arrows, Backspace... without Ctrl/Alt/⌘).
    Navigation,
    /// Clipboard and undo (Ctrl/⌘ + A, C, V, X, Z, Y).
    Editing,
    /// Taken by the operating system.
    System,
    /// Esc alone, for an action other than Back.
    Escape,
}

impl Reserved {
    /// Fluent id of the explanation shown in Settings.
    pub fn message_id(self) -> &'static str {
        match self {
            Reserved::TextInput => "settings-shortcuts-reserved-text",
            Reserved::Navigation => "settings-shortcuts-reserved-navigation",
            Reserved::Editing => "settings-shortcuts-reserved-editing",
            Reserved::System => "settings-shortcuts-reserved-system",
            Reserved::Escape => "settings-shortcuts-reserved-escape",
        }
    }
}

fn any_of(chord: &Chord, list: &[&str], os: KeyOs) -> bool {
    list.iter().any(|s| Chord::parse(s, os).is_ok_and(|c| &c == chord))
}

/// Whether `chord` may be bound to `action` on `os` (`None` = allowed).
pub fn reserved(chord: &Chord, action: ShortcutAction, os: KeyOs) -> Option<Reserved> {
    if !(chord.ctrl || chord.alt || chord.platform) {
        if chord.key == "escape" {
            return (!chord.shift && !action.allows_plain_escape()).then_some(Reserved::Escape);
        }
        if is_function_key(&chord.key) {
            return None;
        }
        if NAVIGATION_KEYS.contains(&chord.key.as_str()) {
            return Some(Reserved::Navigation);
        }
        return Some(Reserved::TextInput);
    }
    let system: &[&str] = match os {
        KeyOs::Mac => &[
            "cmd-q",
            "cmd-w",
            "cmd-h",
            "cmd-m",
            "cmd-tab",
            "shift-cmd-tab",
            "cmd-space",
            "cmd-`",
            "alt-cmd-escape",
            "shift-cmd-3",
            "shift-cmd-4",
            "shift-cmd-5",
            "ctrl-space",
        ],
        KeyOs::Windows | KeyOs::Linux => &[
            "alt-f4",
            "alt-tab",
            "alt-shift-tab",
            "ctrl-escape",
            "alt-escape",
            "alt-space",
            "ctrl-alt-delete",
            "ctrl-shift-escape",
        ],
    };
    if (os != KeyOs::Mac && chord.platform) || any_of(chord, system, os) {
        return Some(Reserved::System);
    }
    let editing =
        ["secondary-a", "secondary-c", "secondary-v", "secondary-x", "secondary-z", "secondary-y", "secondary-shift-z"];
    if any_of(chord, &editing, os) {
        return Some(Reserved::Editing);
    }
    None
}

/// Result of checking a chord before assigning it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Ok,
    /// The action already has this chord.
    Unchanged,
    Reserved(Reserved),
    /// Another action has it (assigning moves it).
    Conflict(ShortcutAction),
}

/// Most chords per action (primary + aliases).
pub const MAX_CHORDS: usize = 4;

/// The effective shortcuts: every action with its chords (first = primary, the rest = aliases).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutMap {
    os: KeyOs,
    bindings: BTreeMap<ShortcutAction, Vec<Chord>>,
}

impl ShortcutMap {
    pub fn defaults(os: KeyOs) -> Self {
        Self { os, bindings: ShortcutAction::all().map(|a| (a, a.defaults(os))).collect() }
    }

    pub fn os(&self) -> KeyOs {
        self.os
    }

    /// Builds the map from the `[shortcuts]` overrides. Unknown actions, unparsable or reserved
    /// chords and chords already taken by another action are dropped; each drop is described in
    /// the returned warnings (for the log). A list whose every entry was dropped keeps the defaults.
    pub fn from_config(overrides: &BTreeMap<String, Vec<String>>, os: KeyOs) -> (Self, Vec<String>) {
        let mut map = Self::defaults(os);
        let mut warnings = Vec::new();
        let mut overridden = Vec::new();
        for (id, sources) in overrides {
            let Some(action) = ShortcutAction::from_id(id) else {
                warnings.push(format!("unknown shortcut action '{id}' ignored"));
                continue;
            };
            let mut chords: Vec<Chord> = Vec::new();
            for src in sources {
                match Chord::parse(src, os) {
                    Ok(c) => {
                        if let Some(r) = reserved(&c, action, os) {
                            warnings.push(format!("shortcut '{id}': '{src}' is reserved ({r:?}); ignored"));
                        } else if chords.contains(&c) {
                            warnings.push(format!("shortcut '{id}': duplicate '{src}' ignored"));
                        } else if chords.len() >= MAX_CHORDS {
                            warnings.push(format!("shortcut '{id}': more than {MAX_CHORDS} chords; '{src}' ignored"));
                        } else {
                            chords.push(c);
                        }
                    }
                    Err(e) => warnings.push(format!("shortcut '{id}': {e}; ignored")),
                }
            }
            if chords.is_empty() && !sources.is_empty() {
                warnings.push(format!("shortcut '{id}': no usable chord; defaults kept"));
                continue;
            }
            map.bindings.insert(action, chords);
            overridden.push(action);
        }
        // One owner per chord: overridden actions first (the user's intent), then the defaults.
        let order: Vec<ShortcutAction> =
            overridden.iter().copied().chain(ShortcutAction::all().filter(|a| !overridden.contains(a))).collect();
        let mut seen: Vec<Chord> = Vec::new();
        for action in order {
            if let Some(list) = map.bindings.get_mut(&action) {
                list.retain(|c| {
                    if seen.contains(c) {
                        warnings.push(format!("shortcut '{}': '{c}' already used; ignored", action.id()));
                        false
                    } else {
                        seen.push(c.clone());
                        true
                    }
                });
            }
        }
        (map, warnings)
    }

    /// The `[shortcuts]` table: only actions whose chords differ from the defaults.
    pub fn to_config(&self) -> BTreeMap<String, Vec<String>> {
        self.bindings
            .iter()
            .filter(|(a, list)| **list != a.defaults(self.os))
            .map(|(a, list)| (a.id().to_owned(), list.iter().map(Chord::to_gpui).collect()))
            .collect()
    }

    pub fn chords(&self, action: ShortcutAction) -> &[Chord] {
        self.bindings.get(&action).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn primary(&self, action: ShortcutAction) -> Option<&Chord> {
        self.chords(action).first()
    }

    pub fn is_default(&self, action: ShortcutAction) -> bool {
        self.chords(action) == action.defaults(self.os).as_slice()
    }

    pub fn is_all_default(&self) -> bool {
        ShortcutAction::all().all(|a| self.is_default(a))
    }

    /// Action that has `chord`, if any.
    pub fn owner(&self, chord: &Chord) -> Option<ShortcutAction> {
        self.bindings.iter().find(|(_, list)| list.contains(chord)).map(|(a, _)| *a)
    }

    /// Action bound to Esc alone (runs when Esc has nothing to close).
    pub fn plain_escape_action(&self) -> Option<ShortcutAction> {
        self.bindings.iter().find(|(_, list)| list.iter().any(Chord::is_plain_escape)).map(|(a, _)| *a)
    }

    /// Checks `chord` for `action` (the slot being edited does not matter: a chord the action
    /// already has is [`Check::Unchanged`]).
    pub fn check(&self, action: ShortcutAction, chord: &Chord) -> Check {
        if let Some(r) = reserved(chord, action, self.os) {
            return Check::Reserved(r);
        }
        match self.owner(chord) {
            Some(a) if a == action => Check::Unchanged,
            Some(a) => Check::Conflict(a),
            None => Check::Ok,
        }
    }

    /// Puts `chord` in `slot` of `action` (`slot >= len` adds an alias), taking it away from any
    /// other action. Reserved chords are refused (returns `false`).
    pub fn set(&mut self, action: ShortcutAction, slot: usize, chord: Chord) -> bool {
        if reserved(&chord, action, self.os).is_some() {
            return false;
        }
        for (a, list) in self.bindings.iter_mut() {
            if *a != action {
                list.retain(|c| c != &chord);
            }
        }
        let list = self.bindings.entry(action).or_default();
        if let Some(pos) = list.iter().position(|c| c == &chord) {
            // Already there: moving it to `slot` only reorders.
            let c = list.remove(pos);
            let at = slot.min(list.len());
            list.insert(at, c);
            return true;
        }
        if slot < list.len() {
            list[slot] = chord;
        } else if list.len() < MAX_CHORDS {
            list.push(chord);
        } else {
            return false;
        }
        true
    }

    /// Removes the chord in `slot` (the next alias becomes the primary).
    pub fn remove(&mut self, action: ShortcutAction, slot: usize) {
        if let Some(list) = self.bindings.get_mut(&action)
            && slot < list.len()
        {
            list.remove(slot);
        }
    }

    /// Restores the defaults of `action`; default chords now used by other actions are taken back.
    pub fn reset(&mut self, action: ShortcutAction) {
        let defaults = action.defaults(self.os);
        for (a, list) in self.bindings.iter_mut() {
            if *a != action {
                list.retain(|c| !defaults.contains(c));
            }
        }
        self.bindings.insert(action, defaults);
    }

    pub fn reset_all(&mut self) {
        *self = Self::defaults(self.os);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: KeyOs = KeyOs::Windows;
    const M: KeyOs = KeyOs::Mac;

    fn c(s: &str) -> Chord {
        Chord::parse(s, W).unwrap()
    }

    #[test]
    fn registry_matches_enum() {
        for (i, spec) in ACTIONS.iter().enumerate() {
            assert_eq!(spec.action as usize, i, "{} is out of order", spec.id);
            assert_eq!(ShortcutAction::from_id(spec.id), Some(spec.action));
            for d in spec.defaults {
                assert!(Chord::parse(d, W).is_ok() && Chord::parse(d, M).is_ok(), "{d}");
            }
        }
        let ids: std::collections::BTreeSet<_> = ACTIONS.iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), ACTIONS.len(), "ids are unique");
        // Opt-in actions are off with the default configuration and on with their feature.
        let defaults = hermes_store::GlobalConfig::default();
        let opt_in = [ShortcutAction::OpenServerHub, ShortcutAction::OpenShareWorld];
        assert!(ShortcutAction::all().filter(|a| !opt_in.contains(a)).all(|a| a.is_enabled(&defaults)));
        assert!(!ShortcutAction::OpenServerHub.is_enabled(&defaults));
        assert!(!ShortcutAction::OpenShareWorld.is_enabled(&defaults));
        let mut hub_on = defaults.clone();
        hub_on.features.server_hub = true;
        assert!(ShortcutAction::OpenServerHub.is_enabled(&hub_on));
        let mut share_on = defaults.clone();
        share_on.features.share_world = true;
        assert!(ShortcutAction::OpenShareWorld.is_enabled(&share_on));
    }

    #[test]
    fn parse_format_round_trip() {
        for s in ["ctrl-k", "alt-left", "ctrl-,", "ctrl--", "ctrl-alt-shift-f5", "shift-escape", "f2", "cmd-k"] {
            let chord = c(s);
            assert_eq!(Chord::parse(&chord.to_gpui(), W).unwrap(), chord, "{s}");
        }
        assert_eq!(c("Shift-Ctrl-K").to_gpui(), "ctrl-shift-k");
        assert_eq!(c("ctrl-K").to_gpui(), "ctrl-shift-k", "uppercase letter implies shift");
        assert_eq!(c("ctrl--").key, "-");
        assert_eq!(c("alt-Esc").to_gpui(), "alt-escape");
        assert_eq!(Chord::parse("secondary-k", M).unwrap().to_gpui(), "cmd-k");
        assert_eq!(Chord::parse("secondary-k", W).unwrap().to_gpui(), "ctrl-k");
        assert_eq!(Chord::parse("", W), Err(ChordError::Empty));
        assert!(matches!(Chord::parse("ctrl-k ctrl-s", W), Err(ChordError::Sequence(_))));
        assert!(matches!(Chord::parse("hyper-k", W), Err(ChordError::Modifier(_))));
        assert!(matches!(Chord::parse("ctrl-banana", W), Err(ChordError::Key(_))));
        assert!(matches!(Chord::parse("ctrl-f25", W), Err(ChordError::Key(_))));
    }

    #[test]
    fn display_is_platform_specific() {
        let chord = c("ctrl-shift-k");
        assert_eq!(chord.labels(W), ["Ctrl", "Shift", "K"]);
        assert_eq!(chord.display(W), "Ctrl+Shift+K");
        assert_eq!(c("alt-left").display(KeyOs::Linux), "Alt+←");
        let mac = Chord::parse("secondary-shift-k", M).unwrap();
        assert_eq!(mac.display(M), "⇧⌘K");
        assert_eq!(Chord::parse("ctrl-alt-enter", M).unwrap().display(M), "⌃⌥↩");
        assert_eq!(c("f5").display(W), "F5");
        assert_eq!(c("ctrl-,").display(W), "Ctrl+,");
        assert_eq!(c("win-e").display(W), "Win+E");
    }

    #[test]
    fn event_chords_ignore_lone_modifiers() {
        assert_eq!(Chord::from_event("shift", false, false, true, false), None);
        assert_eq!(Chord::from_event("control", true, false, false, false), None);
        assert_eq!(Chord::from_event("k", true, false, false, false), Some(c("ctrl-k")));
        assert_eq!(Chord::from_event("left", false, true, false, false), Some(c("alt-left")));
    }

    #[test]
    fn reserved_chords() {
        use ShortcutAction::*;
        let r = |s: &str, os| reserved(&Chord::parse(s, os).unwrap(), CommandPalette, os);
        assert_eq!(r("k", W), Some(Reserved::TextInput));
        assert_eq!(r("shift-k", W), Some(Reserved::TextInput));
        assert_eq!(r("5", W), Some(Reserved::TextInput));
        assert_eq!(r("space", W), Some(Reserved::TextInput));
        assert_eq!(r("tab", W), Some(Reserved::Navigation));
        assert_eq!(r("shift-tab", W), Some(Reserved::Navigation));
        assert_eq!(r("enter", W), Some(Reserved::Navigation));
        assert_eq!(r("left", W), Some(Reserved::Navigation));
        assert_eq!(r("alt-f4", W), Some(Reserved::System));
        assert_eq!(r("alt-tab", W), Some(Reserved::System));
        assert_eq!(r("ctrl-escape", W), Some(Reserved::System));
        assert_eq!(r("win-k", W), Some(Reserved::System));
        assert_eq!(r("super-k", KeyOs::Linux), Some(Reserved::System));
        assert_eq!(r("cmd-q", M), Some(Reserved::System));
        assert_eq!(r("ctrl-c", W), Some(Reserved::Editing));
        assert_eq!(r("cmd-v", M), Some(Reserved::Editing));
        assert_eq!(r("ctrl-shift-z", W), Some(Reserved::Editing));
        // Allowed.
        assert_eq!(r("ctrl-k", W), None);
        assert_eq!(r("cmd-k", M), None);
        assert_eq!(r("ctrl-c", M), None, "Ctrl+C is not the macOS copy chord");
        assert_eq!(r("f5", W), None);
        assert_eq!(r("shift-f5", W), None);
        assert_eq!(r("shift-escape", W), None);
        assert_eq!(r("ctrl-alt-left", W), None);
        // Esc alone: only Back.
        assert_eq!(r("escape", W), Some(Reserved::Escape));
        assert_eq!(reserved(&c("escape"), GoBack, W), None);
        assert_eq!(reserved(&c("escape"), GoForward, W), Some(Reserved::Escape));
    }

    #[test]
    fn defaults_follow_the_platform() {
        let w = ShortcutMap::defaults(W);
        assert_eq!(w.primary(ShortcutAction::CommandPalette), Some(&c("ctrl-k")));
        assert_eq!(w.primary(ShortcutAction::GoBack), Some(&c("alt-left")));
        let m = ShortcutMap::defaults(M);
        assert_eq!(m.primary(ShortcutAction::OpenSettings).unwrap().to_gpui(), "cmd-,");
        assert!(w.is_all_default());
        assert!(w.to_config().is_empty());
        // No default is reserved or shared.
        for os in [W, M, KeyOs::Linux] {
            let map = ShortcutMap::defaults(os);
            for a in ShortcutAction::all() {
                for ch in map.chords(a) {
                    assert_eq!(reserved(ch, a, os), None, "{a:?} {ch}");
                    assert_eq!(map.owner(ch), Some(a));
                }
            }
        }
    }

    #[test]
    fn conflict_detection_and_replace() {
        use ShortcutAction::*;
        let mut map = ShortcutMap::defaults(W);
        assert_eq!(map.check(GoBack, &c("ctrl-k")), Check::Conflict(CommandPalette));
        assert_eq!(map.check(GoBack, &c("alt-left")), Check::Unchanged);
        assert_eq!(map.check(GoBack, &c("ctrl-b")), Check::Ok);
        assert_eq!(map.check(GoBack, &c("ctrl-v")), Check::Reserved(Reserved::Editing));
        // Replace: the chord moves.
        assert!(map.set(GoBack, 1, c("ctrl-k")));
        assert_eq!(map.chords(GoBack), [c("alt-left"), c("ctrl-k")]);
        assert!(map.chords(CommandPalette).is_empty());
        assert_eq!(map.owner(&c("ctrl-k")), Some(GoBack));
        // Reserved chords are refused.
        assert!(!map.set(GoForward, 0, c("tab")));
        // Reset takes the default back.
        map.reset(CommandPalette);
        assert_eq!(map.chords(CommandPalette), [c("ctrl-k")]);
        assert_eq!(map.chords(GoBack), [c("alt-left")]);
    }

    #[test]
    fn aliases_edit_remove_reset() {
        use ShortcutAction::*;
        let mut map = ShortcutMap::defaults(W);
        assert!(map.set(GoBack, 5, c("escape")));
        assert!(!map.set(GoBack, 5, c("ctrl-escape")), "Ctrl+Esc opens the Start menu on Windows");
        assert!(map.set(GoBack, 9, c("shift-escape")));
        assert_eq!(map.chords(GoBack), [c("alt-left"), c("escape"), c("shift-escape")]);
        assert_eq!(map.plain_escape_action(), Some(GoBack));
        // Change the primary.
        assert!(map.set(GoBack, 0, c("ctrl-alt-left")));
        assert_eq!(map.primary(GoBack), Some(&c("ctrl-alt-left")));
        // Remove the primary: the first alias is promoted.
        map.remove(GoBack, 0);
        assert_eq!(map.primary(GoBack), Some(&c("escape")));
        // At most MAX_CHORDS.
        for k in ["f1", "f2", "f3", "f4"] {
            map.set(GoForward, 99, c(k));
        }
        assert_eq!(map.chords(GoForward).len(), MAX_CHORDS);
        assert!(!map.is_all_default());
        map.reset_all();
        assert!(map.is_all_default());
    }

    #[test]
    fn config_overrides_round_trip_and_validation() {
        use ShortcutAction::*;
        let mut map = ShortcutMap::defaults(W);
        map.set(GoBack, 1, c("escape"));
        map.set(CommandPalette, 0, c("ctrl-p"));
        map.remove(NewInstance, 0);
        let cfg = map.to_config();
        assert_eq!(cfg.len(), 3, "{cfg:?}");
        assert_eq!(cfg["go-back"], ["alt-left", "escape"]);
        assert_eq!(cfg["new-instance"], Vec::<String>::new());
        let (back, warnings) = ShortcutMap::from_config(&cfg, W);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back, map);

        let mut raw = BTreeMap::new();
        raw.insert("future-action".to_owned(), vec!["f6".to_owned()]);
        raw.insert("go-forward".to_owned(), vec!["banana-x".into(), "k".into(), "alt-right".into(), "ctrl-k".into()]);
        raw.insert("focus-filter".to_owned(), vec!["tab".into()]);
        let (m, warnings) = ShortcutMap::from_config(&raw, W);
        assert_eq!(warnings.len(), 6, "{warnings:?}");
        // The override wins over the default owner of Ctrl+K.
        assert_eq!(m.chords(GoForward), [c("alt-right"), c("ctrl-k")]);
        assert!(m.chords(CommandPalette).is_empty());
        // All entries invalid: defaults kept.
        assert_eq!(m.chords(FocusFilter), [c("ctrl-f")]);
    }
}
