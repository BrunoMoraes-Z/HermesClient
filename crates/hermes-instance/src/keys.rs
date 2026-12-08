//! Keybind model (`docs/04` §8): key codec (1.13+ named vs. LWJGL 2 numeric), Forge/NeoForge
//! modifiers, vanilla catalog and conflict detection.
//!
//! The LWJGL 2 table is built from the public `org.lwjgl.input.Keyboard` constant values
//! (DirectInput scancodes) and the 1.13+ names documented on minecraft.wiki.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use hermes_core::Message;

/// Canonical key reference.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyRef {
    Unbound,
    /// GLFW-style name without prefix: `w`, `left.shift`, `keypad.0`, `f3`.
    Keyboard(String),
    /// 0 = left, 1 = right, 2 = middle, 3.. = extra buttons.
    Mouse(u8),
    /// Numeric LWJGL 2 code without a known name (kept verbatim).
    RawCode(i32),
}

impl KeyRef {
    pub fn keyboard(name: &str) -> Self {
        Self::Keyboard(name.to_owned())
    }
}

/// Forge/NeoForge `KeyModifier`. Vanilla has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Modifier {
    Shift,
    Control,
    Alt,
}

impl Modifier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shift => "SHIFT",
            Self::Control => "CONTROL",
            Self::Alt => "ALT",
        }
    }
    fn parse(s: &str) -> Option<Option<Self>> {
        match s {
            "SHIFT" => Some(Some(Self::Shift)),
            "CONTROL" => Some(Some(Self::Control)),
            "ALT" => Some(Some(Self::Alt)),
            "NONE" => Some(None),
            _ => None,
        }
    }
}

/// Storage format of key values in `options.txt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCodec {
    /// Before 17w43a: LWJGL 2 numeric codes, mouse = button − 100.
    Lwjgl2Numeric,
    /// 17w43a+: `key.keyboard.<name>` / `key.mouse.<name>`.
    Named,
}

impl KeyCodec {
    /// Codec for a game version id (heuristic; prefer [`crate::options::OptionsFile::detect_codec`]
    /// when the file exists). Unknown formats default to `Named`.
    pub fn for_version(version: &str) -> Self {
        if let Some((yy, ww)) = parse_snapshot(version) {
            return if (yy, ww) >= (17, 43) { Self::Named } else { Self::Lwjgl2Numeric };
        }
        match compare_versions(version, "1.13") {
            Some(Ordering::Less) => Self::Lwjgl2Numeric,
            _ => Self::Named,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Binding {
    pub key: KeyRef,
    pub modifier: Option<Modifier>,
}

impl Binding {
    pub fn key(key: KeyRef) -> Self {
        Self { key, modifier: None }
    }

    /// Parses a value (`key.keyboard.e`, `key.keyboard.e:SHIFT`, `18`, `-100`).
    pub fn decode(value: &str, codec: KeyCodec) -> Option<Self> {
        let value = value.trim();
        let (key_part, modifier) = match value.rsplit_once(':') {
            Some((k, m)) => (k, Modifier::parse(m)?),
            None => (value, None),
        };
        let key = match codec {
            KeyCodec::Named => decode_named(key_part)?,
            KeyCodec::Lwjgl2Numeric => decode_numeric(key_part.parse().ok()?),
        };
        Some(Self { key, modifier })
    }

    pub fn encode(&self, codec: KeyCodec) -> String {
        let key = match codec {
            KeyCodec::Named => encode_named(&self.key),
            KeyCodec::Lwjgl2Numeric => encode_numeric(&self.key).to_string(),
        };
        match self.modifier {
            Some(m) => format!("{key}:{}", m.as_str()),
            None => key,
        }
    }
}

fn decode_named(s: &str) -> Option<KeyRef> {
    if let Some(name) = s.strip_prefix("key.keyboard.") {
        return Some(match name {
            "unknown" | "-1" => KeyRef::Unbound,
            n => KeyRef::Keyboard(n.to_owned()),
        });
    }
    if let Some(name) = s.strip_prefix("key.mouse.") {
        return Some(match name {
            "left" => KeyRef::Mouse(0),
            "right" => KeyRef::Mouse(1),
            "middle" => KeyRef::Mouse(2),
            n => KeyRef::Mouse(n.parse::<u8>().ok()?.checked_sub(1)?),
        });
    }
    if let Some(code) = s.strip_prefix("scancode.") {
        return code.parse().ok().map(KeyRef::RawCode);
    }
    None
}

fn encode_named(k: &KeyRef) -> String {
    match k {
        KeyRef::Unbound => "key.keyboard.unknown".into(),
        KeyRef::Keyboard(n) => format!("key.keyboard.{n}"),
        KeyRef::Mouse(0) => "key.mouse.left".into(),
        KeyRef::Mouse(1) => "key.mouse.right".into(),
        KeyRef::Mouse(2) => "key.mouse.middle".into(),
        KeyRef::Mouse(b) => format!("key.mouse.{}", u16::from(*b) + 1),
        KeyRef::RawCode(c) => format!("scancode.{c}"),
    }
}

fn decode_numeric(code: i32) -> KeyRef {
    if code == 0 {
        return KeyRef::Unbound;
    }
    if (-100..0).contains(&code) {
        return KeyRef::Mouse((code + 100) as u8);
    }
    LWJGL2
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, n)| KeyRef::Keyboard((*n).to_owned()))
        .unwrap_or(KeyRef::RawCode(code))
}

fn encode_numeric(k: &KeyRef) -> i32 {
    match k {
        KeyRef::Unbound => 0,
        KeyRef::Mouse(b) => i32::from(*b) - 100,
        KeyRef::RawCode(c) => *c,
        KeyRef::Keyboard(n) => LWJGL2.iter().find(|(_, name)| name == n).map(|(c, _)| *c).unwrap_or(0),
    }
}

/// LWJGL 2 `Keyboard.KEY_*` code → 1.13+ key name.
const LWJGL2: &[(i32, &str)] = &[
    (1, "escape"),
    (2, "1"),
    (3, "2"),
    (4, "3"),
    (5, "4"),
    (6, "5"),
    (7, "6"),
    (8, "7"),
    (9, "8"),
    (10, "9"),
    (11, "0"),
    (12, "minus"),
    (13, "equal"),
    (14, "backspace"),
    (15, "tab"),
    (16, "q"),
    (17, "w"),
    (18, "e"),
    (19, "r"),
    (20, "t"),
    (21, "y"),
    (22, "u"),
    (23, "i"),
    (24, "o"),
    (25, "p"),
    (26, "left.bracket"),
    (27, "right.bracket"),
    (28, "enter"),
    (29, "left.control"),
    (30, "a"),
    (31, "s"),
    (32, "d"),
    (33, "f"),
    (34, "g"),
    (35, "h"),
    (36, "j"),
    (37, "k"),
    (38, "l"),
    (39, "semicolon"),
    (40, "apostrophe"),
    (41, "grave.accent"),
    (42, "left.shift"),
    (43, "backslash"),
    (44, "z"),
    (45, "x"),
    (46, "c"),
    (47, "v"),
    (48, "b"),
    (49, "n"),
    (50, "m"),
    (51, "comma"),
    (52, "period"),
    (53, "slash"),
    (54, "right.shift"),
    (55, "keypad.multiply"),
    (56, "left.alt"),
    (57, "space"),
    (58, "caps.lock"),
    (59, "f1"),
    (60, "f2"),
    (61, "f3"),
    (62, "f4"),
    (63, "f5"),
    (64, "f6"),
    (65, "f7"),
    (66, "f8"),
    (67, "f9"),
    (68, "f10"),
    (69, "num.lock"),
    (70, "scroll.lock"),
    (71, "keypad.7"),
    (72, "keypad.8"),
    (73, "keypad.9"),
    (74, "keypad.subtract"),
    (75, "keypad.4"),
    (76, "keypad.5"),
    (77, "keypad.6"),
    (78, "keypad.add"),
    (79, "keypad.1"),
    (80, "keypad.2"),
    (81, "keypad.3"),
    (82, "keypad.0"),
    (83, "keypad.decimal"),
    (87, "f11"),
    (88, "f12"),
    (100, "f13"),
    (101, "f14"),
    (102, "f15"),
    (103, "f16"),
    (104, "f17"),
    (105, "f18"),
    (113, "f19"),
    (141, "keypad.equal"),
    (156, "keypad.enter"),
    (157, "right.control"),
    (181, "keypad.divide"),
    (183, "print.screen"),
    (184, "right.alt"),
    (197, "pause"),
    (199, "home"),
    (200, "up"),
    (201, "page.up"),
    (203, "left"),
    (205, "right"),
    (207, "end"),
    (208, "down"),
    (209, "page.down"),
    (210, "insert"),
    (211, "delete"),
    (219, "left.win"),
    (220, "right.win"),
    (221, "menu"),
];

// ---------------------------------------------------------------------- version ordering

fn parse_snapshot(v: &str) -> Option<(u32, u32)> {
    let b = v.as_bytes();
    if b.len() == 6 && b[2] == b'w' && b[5].is_ascii_lowercase() {
        return Some((v[0..2].parse().ok()?, v[3..5].parse().ok()?));
    }
    None
}

/// Sort key for release-like ids: `a1.x` < `b1.x` < `1.x.y` < `YY.N` (yearly scheme).
/// Pre-releases/RCs (`1.13-pre1`) compare by their base. Snapshots return `None`.
fn version_key(v: &str) -> Option<(u8, Vec<u32>)> {
    let base = v.split(['-', ' ']).next()?;
    let (era, rest) = if let Some(r) = base.strip_prefix('a') {
        (0, r)
    } else if let Some(r) = base.strip_prefix('b') {
        (1, r)
    } else {
        (2, base)
    };
    let nums: Vec<u32> = rest.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let era = if era == 2 && nums.first().is_some_and(|m| *m >= 20) { 3 } else { era };
    Some((era, nums))
}

/// Compares two release ids. `None` when either is not release-like (e.g. weekly snapshots);
/// callers with the manifest should order by `releaseTime` instead.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let (ea, mut na) = version_key(a)?;
    let (eb, mut nb) = version_key(b)?;
    let len = na.len().max(nb.len());
    na.resize(len, 0);
    nb.resize(len, 0);
    Some(ea.cmp(&eb).then(na.cmp(&nb)))
}

// ---------------------------------------------------------------------- vanilla catalog

/// Keybind category. [`KeyCategory::game_key`] is the game's translation key (resolved from the
/// game's own lang files); [`KeyCategory::message`] is the launcher's Fluent id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyCategory {
    Movement,
    Gameplay,
    Inventory,
    Multiplayer,
    Interface,
    Creative,
    Misc,
}

impl KeyCategory {
    pub fn game_key(self) -> &'static str {
        match self {
            Self::Movement => "key.categories.movement",
            Self::Gameplay => "key.categories.gameplay",
            Self::Inventory => "key.categories.inventory",
            Self::Multiplayer => "key.categories.multiplayer",
            Self::Interface => "key.categories.ui",
            Self::Creative => "key.categories.creative",
            Self::Misc => "key.categories.misc",
        }
    }

    pub fn message(self) -> Message {
        Message::new(match self {
            Self::Movement => "instance-key-category-movement",
            Self::Gameplay => "instance-key-category-gameplay",
            Self::Inventory => "instance-key-category-inventory",
            Self::Multiplayer => "instance-key-category-multiplayer",
            Self::Interface => "instance-key-category-interface",
            Self::Creative => "instance-key-category-creative",
            Self::Misc => "instance-key-category-misc",
        })
    }
}

/// Vanilla keybind definition. `id` is also the translation key in the game's lang files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyActionDef {
    pub id: &'static str,
    pub category: KeyCategory,
    /// First release with this action (manifest id).
    pub since: &'static str,
    /// First release without it (exclusive), if removed/renamed.
    pub until: Option<&'static str>,
    /// Default in the 1.13+ named format.
    pub default: &'static str,
}

impl KeyActionDef {
    /// `Some(true/false)` for release-like ids, `None` when the version can't be ordered.
    pub fn available_in(&self, version: &str) -> Option<bool> {
        let after_start = compare_versions(version, self.since)? != Ordering::Less;
        let before_end = match self.until {
            Some(u) => compare_versions(version, u)? == Ordering::Less,
            None => true,
        };
        Some(after_start && before_end)
    }

    pub fn default_binding(&self) -> Binding {
        Binding::decode(self.default, KeyCodec::Named).unwrap_or(Binding::key(KeyRef::Unbound))
    }
}

macro_rules! k {
    ($id:literal, $cat:ident, $since:literal, $def:literal) => {
        KeyActionDef { id: $id, category: KeyCategory::$cat, since: $since, until: None, default: $def }
    };
    ($id:literal, $cat:ident, $since:literal .. $until:literal, $def:literal) => {
        KeyActionDef { id: $id, category: KeyCategory::$cat, since: $since, until: Some($until), default: $def }
    };
}

/// Vanilla keybinds (minecraft.wiki, *Options.txt*). Dates per `docs/04` §8.2.
pub const VANILLA_KEYS: &[KeyActionDef] = &[
    k!("key.forward", Movement, "b1.0", "key.keyboard.w"),
    k!("key.left", Movement, "b1.0", "key.keyboard.a"),
    k!("key.back", Movement, "b1.0", "key.keyboard.s"),
    k!("key.right", Movement, "b1.0", "key.keyboard.d"),
    k!("key.jump", Movement, "b1.0", "key.keyboard.space"),
    k!("key.sneak", Movement, "b1.0", "key.keyboard.left.shift"),
    k!("key.sprint", Movement, "1.7.2", "key.keyboard.left.control"),
    k!("key.attack", Gameplay, "b1.8", "key.mouse.left"),
    k!("key.use", Gameplay, "b1.8", "key.mouse.right"),
    k!("key.pickItem", Gameplay, "b1.8", "key.mouse.middle"),
    k!("key.spectatorHotbar", Gameplay, "1.21.9", "key.mouse.middle"),
    k!("key.drop", Inventory, "b1.0", "key.keyboard.q"),
    k!("key.inventory", Inventory, "b1.0", "key.keyboard.e"),
    k!("key.swapHands", Inventory, "1.9".."1.16", "key.keyboard.f"),
    k!("key.swapOffhand", Inventory, "1.16", "key.keyboard.f"),
    k!("key.hotbar.1", Inventory, "1.7.2", "key.keyboard.1"),
    k!("key.hotbar.2", Inventory, "1.7.2", "key.keyboard.2"),
    k!("key.hotbar.3", Inventory, "1.7.2", "key.keyboard.3"),
    k!("key.hotbar.4", Inventory, "1.7.2", "key.keyboard.4"),
    k!("key.hotbar.5", Inventory, "1.7.2", "key.keyboard.5"),
    k!("key.hotbar.6", Inventory, "1.7.2", "key.keyboard.6"),
    k!("key.hotbar.7", Inventory, "1.7.2", "key.keyboard.7"),
    k!("key.hotbar.8", Inventory, "1.7.2", "key.keyboard.8"),
    k!("key.hotbar.9", Inventory, "1.7.2", "key.keyboard.9"),
    k!("key.repeatRecipeOrTrade", Inventory, "26.4", "key.keyboard.r"),
    k!("key.chat", Multiplayer, "b1.0", "key.keyboard.t"),
    k!("key.playerlist", Multiplayer, "b1.8", "key.keyboard.tab"),
    k!("key.command", Multiplayer, "1.3.1", "key.keyboard.slash"),
    k!("key.socialInteractions", Multiplayer, "1.16.4".."26.4", "key.keyboard.p"),
    k!("key.otherPlayers", Multiplayer, "26.4", "key.keyboard.p"),
    k!("key.friends", Multiplayer, "26.2", "key.keyboard.o"),
    k!("key.quickActions", Multiplayer, "1.21.6", "key.keyboard.g"),
    k!("key.streamStartStop", Multiplayer, "1.7.2".."1.9", "key.keyboard.unknown"),
    k!("key.streamPauseUnpause", Multiplayer, "1.7.2".."1.9", "key.keyboard.unknown"),
    k!("key.streamCommercial", Multiplayer, "1.7.2".."1.9", "key.keyboard.unknown"),
    k!("key.streamToggleMic", Multiplayer, "1.7.2".."1.9", "key.keyboard.unknown"),
    k!("key.toggleGui", Interface, "1.21.11", "key.keyboard.f1"),
    k!("key.debug.overlay", Interface, "1.21.11", "key.keyboard.f3"),
    k!("key.debug.modifier", Interface, "1.21.11", "key.keyboard.f3"),
    k!("key.debug.reloadChunk", Interface, "1.21.11", "key.keyboard.a"),
    k!("key.debug.showHitboxes", Interface, "1.21.11", "key.keyboard.b"),
    k!("key.debug.showChunkBorders", Interface, "1.21.11", "key.keyboard.g"),
    k!("key.debug.copyLocation", Interface, "1.21.11", "key.keyboard.c"),
    k!("key.debug.crash", Interface, "1.21.11", "key.keyboard.c"),
    k!("key.saveToolbarActivator", Creative, "1.12", "key.keyboard.c"),
    k!("key.loadToolbarActivator", Creative, "1.12", "key.keyboard.x"),
    k!("key.fog", Misc, "b1.0".."b1.8", "key.keyboard.f"),
    k!("key.screenshot", Misc, "1.7.2", "key.keyboard.f2"),
    k!("key.togglePerspective", Misc, "1.7.2", "key.keyboard.f5"),
    k!("key.smoothCamera", Misc, "1.7.2", "key.keyboard.unknown"),
    k!("key.fullscreen", Misc, "1.7.4", "key.keyboard.f11"),
    k!("key.spectatorOutlines", Misc, "1.8", "key.keyboard.unknown"),
    k!("key.advancements", Misc, "1.12", "key.keyboard.l"),
    k!("key.toggleSpectatorShaderEffects", Misc, "1.21.11", "key.keyboard.f4"),
];

pub fn vanilla_key(id: &str) -> Option<&'static KeyActionDef> {
    VANILLA_KEYS.iter().find(|k| k.id == id)
}

/// Vanilla actions for a version. Unorderable versions (snapshots) get the current set.
pub fn vanilla_keys_for(version: &str) -> Vec<&'static KeyActionDef> {
    VANILLA_KEYS.iter().filter(|k| k.available_in(version).unwrap_or(k.until.is_none())).collect()
}

/// Pairs that share a key on purpose in vanilla (different contexts or F3 combos).
pub const TOLERATED_PAIRS: &[(&str, &str)] = &[
    ("key.debug.overlay", "key.debug.modifier"),
    ("key.spectatorHotbar", "key.pickItem"),
    ("key.debug.copyLocation", "key.debug.crash"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConflictLevel {
    /// Known-valid duplicate (grey).
    Tolerated,
    /// Involves a mod keybind; Forge/NeoForge contexts may make it harmless (yellow).
    Mod,
    /// Real conflict between vanilla actions (red).
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyConflict {
    pub binding: Binding,
    pub actions: Vec<String>,
    pub level: ConflictLevel,
}

fn tolerated(a: &str, b: &str) -> bool {
    TOLERATED_PAIRS.iter().any(|(x, y)| (*x == a && *y == b) || (*x == b && *y == a))
}

/// Groups actions by `(key, modifier)`; unbound keys never conflict.
pub fn find_conflicts<'a>(bindings: impl IntoIterator<Item = (&'a str, &'a Binding)>) -> Vec<KeyConflict> {
    let mut by_key: BTreeMap<(KeyRef, Option<Modifier>), Vec<&str>> = BTreeMap::new();
    for (action, b) in bindings {
        if b.key != KeyRef::Unbound {
            by_key.entry((b.key.clone(), b.modifier)).or_default().push(action);
        }
    }
    by_key
        .into_iter()
        .filter(|(_, acts)| acts.len() > 1)
        .map(|((key, modifier), acts)| {
            let all_tolerated = acts.iter().enumerate().all(|(i, a)| acts.iter().skip(i + 1).all(|b| tolerated(a, b)));
            let has_mod = acts.iter().any(|a| vanilla_key(a).is_none());
            let level = if all_tolerated {
                ConflictLevel::Tolerated
            } else if has_mod {
                ConflictLevel::Mod
            } else {
                ConflictLevel::Conflict
            };
            KeyConflict {
                binding: Binding { key, modifier },
                actions: acts.into_iter().map(str::to_owned).collect(),
                level,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_1_12_vs_1_20() {
        assert_eq!(KeyCodec::for_version("1.12.2"), KeyCodec::Lwjgl2Numeric);
        assert_eq!(KeyCodec::for_version("1.20.1"), KeyCodec::Named);
        assert_eq!(KeyCodec::for_version("b1.7.3"), KeyCodec::Lwjgl2Numeric);
        assert_eq!(KeyCodec::for_version("17w43a"), KeyCodec::Named);
        assert_eq!(KeyCodec::for_version("17w31a"), KeyCodec::Lwjgl2Numeric);
        assert_eq!(KeyCodec::for_version("26.1"), KeyCodec::Named);
        assert_eq!(KeyCodec::for_version("1.13-pre1"), KeyCodec::Named);

        let old = Binding::decode("17", KeyCodec::Lwjgl2Numeric).unwrap();
        let new = Binding::decode("key.keyboard.w", KeyCodec::Named).unwrap();
        assert_eq!(old, new);
        assert_eq!(new.encode(KeyCodec::Lwjgl2Numeric), "17");
        for (num, named) in [
            ("-100", "key.mouse.left"),
            ("-99", "key.mouse.right"),
            ("-98", "key.mouse.middle"),
            ("-97", "key.mouse.4"),
            ("0", "key.keyboard.unknown"),
            ("42", "key.keyboard.left.shift"),
            ("57", "key.keyboard.space"),
        ] {
            let a = Binding::decode(num, KeyCodec::Lwjgl2Numeric).unwrap();
            assert_eq!(a.encode(KeyCodec::Named), named, "{num}");
            assert_eq!(Binding::decode(named, KeyCodec::Named).unwrap().encode(KeyCodec::Lwjgl2Numeric), num);
        }
        assert_eq!(Binding::decode("key.keyboard.-1", KeyCodec::Named).unwrap().key, KeyRef::Unbound);
        assert_eq!(Binding::decode("999", KeyCodec::Lwjgl2Numeric).unwrap().encode(KeyCodec::Lwjgl2Numeric), "999");
    }

    #[test]
    fn forge_modifiers() {
        let b = Binding::decode("key.keyboard.e:SHIFT", KeyCodec::Named).unwrap();
        assert_eq!(b.modifier, Some(Modifier::Shift));
        assert_eq!(b.encode(KeyCodec::Named), "key.keyboard.e:SHIFT");
        assert_eq!(b.encode(KeyCodec::Lwjgl2Numeric), "18:SHIFT");
        assert_eq!(Binding::decode("18:NONE", KeyCodec::Lwjgl2Numeric).unwrap().modifier, None);
        assert!(Binding::decode("key.keyboard.e:BOGUS", KeyCodec::Named).is_none());
    }

    #[test]
    fn version_order_and_catalog() {
        assert_eq!(compare_versions("1.21.11", "1.21.9"), Some(Ordering::Greater));
        assert_eq!(compare_versions("26.1", "1.21.11"), Some(Ordering::Greater));
        assert_eq!(compare_versions("b1.8", "1.0"), Some(Ordering::Less));
        assert_eq!(compare_versions("24w14a", "1.0"), None);
        let v1122: Vec<_> = vanilla_keys_for("1.12.2").iter().map(|k| k.id).collect();
        assert!(v1122.contains(&"key.swapHands") && !v1122.contains(&"key.swapOffhand"));
        assert!(v1122.contains(&"key.advancements") && !v1122.contains(&"key.streamStartStop"));
        let v120: Vec<_> = vanilla_keys_for("1.20.1").iter().map(|k| k.id).collect();
        assert!(v120.contains(&"key.swapOffhand") && v120.contains(&"key.socialInteractions"));
        assert!(!v120.contains(&"key.toggleGui"));
        assert_eq!(vanilla_key("key.jump").unwrap().default_binding().encode(KeyCodec::Lwjgl2Numeric), "57");
    }

    #[test]
    fn conflicts() {
        let w = Binding::decode("key.keyboard.w", KeyCodec::Named).unwrap();
        let f3 = Binding::decode("key.keyboard.f3", KeyCodec::Named).unwrap();
        let mid = Binding::decode("key.mouse.middle", KeyCodec::Named).unwrap();
        let none = Binding::key(KeyRef::Unbound);
        let list = [
            ("key.forward", &w),
            ("key.jump", &w),
            ("key.debug.overlay", &f3),
            ("key.debug.modifier", &f3),
            ("key.pickItem", &mid),
            ("key.journeymap.map", &mid),
            ("key.smoothCamera", &none),
            ("key.spectatorOutlines", &none),
        ];
        let c = find_conflicts(list);
        assert_eq!(c.len(), 3);
        let level = |a: &str| c.iter().find(|x| x.actions.iter().any(|y| y == a)).unwrap().level;
        assert_eq!(level("key.forward"), ConflictLevel::Conflict);
        assert_eq!(level("key.debug.overlay"), ConflictLevel::Tolerated);
        assert_eq!(level("key.pickItem"), ConflictLevel::Mod);
    }
}
