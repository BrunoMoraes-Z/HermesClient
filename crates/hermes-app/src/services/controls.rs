//! Keybinds of an instance (`options.txt`): rows per category, capture mapping, conflicts and
//! pending changes (written after the game closes or once `options.txt` exists).

use std::path::Path;

use hermes_instance::keys::{self, Binding, ConflictLevel, KeyCategory, KeyCodec, KeyConflict, KeyRef, Modifier};
use hermes_instance::{InstanceError, OptionsFile, PendingOptions};

/// One keybind row.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyRow {
    /// Action id (`key.forward`, or a mod's id).
    pub id: String,
    /// `None` = mod keybind.
    pub category: Option<KeyCategory>,
    pub binding: Binding,
    pub default: Option<Binding>,
}

impl KeyRow {
    pub fn is_default(&self) -> bool {
        self.default.as_ref().is_none_or(|d| *d == self.binding)
    }
}

/// Loaded keybinds of an instance.
#[derive(Debug, Clone, Default)]
pub struct Controls {
    pub rows: Vec<KeyRow>,
    pub codec: Option<KeyCodec>,
    /// `options.txt` exists and has a `version` field (direct writes are possible).
    pub writable: bool,
    /// Changes waiting in `.hermes/pending-options.json`.
    pub pending: usize,
}

/// Reads `options.txt` (+ pending changes) and merges them over the vanilla catalog.
pub fn load(instance_dir: &Path, game_dir: &Path, version: &str) -> Result<Controls, InstanceError> {
    let opts = OptionsFile::load(game_dir)?;
    let codec = opts.as_ref().and_then(OptionsFile::detect_codec).unwrap_or_else(|| KeyCodec::for_version(version));
    let mut rows: Vec<KeyRow> = keys::vanilla_keys_for(version)
        .into_iter()
        .map(|d| KeyRow {
            id: d.id.to_owned(),
            category: Some(d.category),
            binding: d.default_binding(),
            default: Some(d.default_binding()),
        })
        .collect();
    if let Some(o) = &opts {
        for (action, b) in o.bindings(codec) {
            let Some(b) = b else { continue };
            match rows.iter_mut().find(|r| r.id == action) {
                Some(r) => r.binding = b,
                None => rows.push(KeyRow { id: action, category: None, binding: b, default: None }),
            }
        }
    }
    let pending = PendingOptions::load(instance_dir)?.unwrap_or_default();
    for (action, value) in &pending.bindings {
        if let Some(b) = Binding::decode(value, KeyCodec::Named)
            && let Some(r) = rows.iter_mut().find(|r| &r.id == action)
        {
            r.binding = b;
        }
    }
    Ok(Controls {
        rows,
        codec: Some(codec),
        writable: opts.as_ref().is_some_and(|o| o.data_version().is_some()),
        pending: pending.bindings.len(),
    })
}

/// Saves changed bindings: straight into `options.txt` when possible, else as pending changes
/// (game running, or no valid `options.txt` yet). Returns `true` when written to `options.txt`.
pub fn save(
    instance_dir: &Path,
    game_dir: &Path,
    changes: &[(String, Binding)],
    running: bool,
) -> Result<bool, InstanceError> {
    if !running
        && let Some(mut opts) = OptionsFile::load(game_dir)?
        && opts.data_version().is_some()
    {
        let codec = opts.detect_codec().unwrap_or(KeyCodec::Named);
        for (action, b) in changes {
            opts.set_binding(action, b, codec);
        }
        opts.save(instance_dir, game_dir)?;
        return Ok(true);
    }
    let mut pending = PendingOptions::load(instance_dir)?.unwrap_or_default();
    for (action, b) in changes {
        let value = b.encode(KeyCodec::Named);
        match pending.bindings.iter_mut().find(|(a, _)| a == action) {
            Some(entry) => entry.1 = value,
            None => pending.bindings.push((action.clone(), value)),
        }
    }
    pending.save(instance_dir)?;
    Ok(false)
}

/// Conflicts worth showing (tolerated vanilla pairs are skipped).
pub fn conflicts(rows: &[KeyRow]) -> Vec<KeyConflict> {
    keys::find_conflicts(rows.iter().map(|r| (r.id.as_str(), &r.binding)))
        .into_iter()
        .filter(|c| c.level != ConflictLevel::Tolerated)
        .collect()
}

/// GPUI key name (`a`, `space`, `pageup`, `f3`, `-`...) → GLFW-style name used by the game.
pub fn key_from_gpui(key: &str) -> Option<KeyRef> {
    let name = match key {
        "space" | "enter" | "tab" | "backspace" | "delete" | "insert" | "home" | "end" | "up" | "down" | "left"
        | "right" | "escape" => key.to_owned(),
        "pageup" => "page.up".into(),
        "pagedown" => "page.down".into(),
        "capslock" => "caps.lock".into(),
        "shift" => "left.shift".into(),
        "control" | "ctrl" => "left.control".into(),
        "alt" => "left.alt".into(),
        "-" => "minus".into(),
        "=" => "equal".into(),
        "[" => "left.bracket".into(),
        "]" => "right.bracket".into(),
        ";" => "semicolon".into(),
        "'" => "apostrophe".into(),
        "`" => "grave.accent".into(),
        "\\" => "backslash".into(),
        "," => "comma".into(),
        "." => "period".into(),
        "/" => "slash".into(),
        k if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()) => k.to_ascii_lowercase(),
        k if k.starts_with('f') && k[1..].parse::<u8>().is_ok_and(|n| (1..=25).contains(&n)) => k.to_owned(),
        _ => return None,
    };
    Some(KeyRef::Keyboard(name))
}

/// Short label of a key for the keycap (`W`, `Space`, `L Shift`, `Mouse 4`). Words that need
/// translation return a Fluent id in the first element.
pub fn key_label(b: &Binding) -> (Option<&'static str>, String) {
    let base: (Option<&'static str>, String) = match &b.key {
        KeyRef::Unbound => (Some("key-unbound"), String::new()),
        KeyRef::Mouse(0) => (Some("key-mouse-left"), String::new()),
        KeyRef::Mouse(1) => (Some("key-mouse-right"), String::new()),
        KeyRef::Mouse(2) => (Some("key-mouse-middle"), String::new()),
        KeyRef::Mouse(n) => (Some("key-mouse-button"), (u16::from(*n) + 1).to_string()),
        KeyRef::RawCode(c) => (None, format!("#{c}")),
        KeyRef::Keyboard(n) => match n.as_str() {
            "space" => (Some("key-space"), String::new()),
            "left.shift" => (Some("key-left-shift"), String::new()),
            "right.shift" => (Some("key-right-shift"), String::new()),
            "left.control" => (Some("key-left-control"), String::new()),
            "right.control" => (Some("key-right-control"), String::new()),
            "left.alt" => (Some("key-left-alt"), String::new()),
            "right.alt" => (Some("key-right-alt"), String::new()),
            "enter" => (None, "Enter".into()),
            "tab" => (None, "Tab".into()),
            "escape" => (None, "Esc".into()),
            "backspace" => (None, "Backspace".into()),
            "caps.lock" => (None, "Caps Lock".into()),
            "grave.accent" => (None, "`".into()),
            "minus" => (None, "-".into()),
            "equal" => (None, "=".into()),
            "left.bracket" => (None, "[".into()),
            "right.bracket" => (None, "]".into()),
            "semicolon" => (None, ";".into()),
            "apostrophe" => (None, "'".into()),
            "backslash" => (None, "\\".into()),
            "comma" => (None, ",".into()),
            "period" => (None, ".".into()),
            "slash" => (None, "/".into()),
            other => (
                None,
                other
                    .split('.')
                    .map(|p| {
                        let mut c = p.chars();
                        c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
        },
    };
    match b.modifier {
        Some(m) => {
            let prefix = match m {
                Modifier::Shift => "Shift",
                Modifier::Control => "Ctrl",
                Modifier::Alt => "Alt",
            };
            (base.0, format!("{prefix}+{}", base.1))
        }
        None => base,
    }
}

/// Fluent id of a vanilla action name (`key.forward` → `key-action-forward`).
pub fn action_label_id(action: &str) -> String {
    format!("key-action-{}", action.trim_start_matches("key.").replace('.', "-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_merges_options_and_mod_keys() {
        let d = tempfile::tempdir().unwrap();
        let game = d.path().join(".minecraft");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(
            game.join("options.txt"),
            "version:3955\nkey_key.forward:key.keyboard.up\nkey_key.cobblemon.menu:key.keyboard.q\n",
        )
        .unwrap();
        let c = load(d.path(), &game, "1.21.1").unwrap();
        assert!(c.writable);
        let fwd = c.rows.iter().find(|r| r.id == "key.forward").unwrap();
        assert_eq!(fwd.binding.key, KeyRef::keyboard("up"));
        assert!(!fwd.is_default());
        let m = c.rows.iter().find(|r| r.id == "key.cobblemon.menu").unwrap();
        assert!(m.category.is_none());
        // key.drop defaults to Q: conflict with the mod key.
        assert!(conflicts(&c.rows).iter().any(|k| k.actions.contains(&"key.cobblemon.menu".to_string())));
    }

    #[test]
    fn save_writes_or_defers() {
        let d = tempfile::tempdir().unwrap();
        let game = d.path().join(".minecraft");
        std::fs::create_dir_all(&game).unwrap();
        let change = vec![("key.jump".to_string(), Binding::key(KeyRef::keyboard("j")))];
        // No options.txt yet: pending.
        assert!(!save(d.path(), &game, &change, false).unwrap());
        let c = load(d.path(), &game, "1.21.1").unwrap();
        assert_eq!(c.pending, 1);
        assert_eq!(c.rows.iter().find(|r| r.id == "key.jump").unwrap().binding.key, KeyRef::keyboard("j"));
        std::fs::write(game.join("options.txt"), "version:3955\n").unwrap();
        assert!(save(d.path(), &game, &change, false).unwrap());
        let text = std::fs::read_to_string(game.join("options.txt")).unwrap();
        assert!(text.contains("key_key.jump:key.keyboard.j"));
    }

    #[test]
    fn key_mapping() {
        assert_eq!(key_from_gpui("a"), Some(KeyRef::keyboard("a")));
        assert_eq!(key_from_gpui("pageup"), Some(KeyRef::keyboard("page.up")));
        assert_eq!(key_from_gpui("f3"), Some(KeyRef::keyboard("f3")));
        assert_eq!(key_from_gpui("["), Some(KeyRef::keyboard("left.bracket")));
        assert_eq!(key_from_gpui("f99"), None);
        assert_eq!(key_label(&Binding::key(KeyRef::keyboard("w"))).1, "W");
        assert_eq!(key_label(&Binding::key(KeyRef::keyboard("page.up"))).1, "Page Up");
        assert_eq!(action_label_id("key.hotbar.1"), "key-action-hotbar-1");
    }
}
