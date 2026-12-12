//! Runtime side of the launcher shortcuts ([`crate::shortcuts`]): the [`Shortcuts`] global (the
//! effective map plus the key-capture state of Settings → Shortcuts), the GPUI key bindings built
//! from it, and persistence in `config.toml` (`[shortcuts]`).
//!
//! Rebinding keeps every binding that is not ours (gpui-component's text input, lists, menus...)
//! and replaces only the `hermes::` ones, so contexts and text inputs keep working. Esc alone is
//! never bound directly: it stays the shell's `Dismiss`, which runs the action bound to Esc only
//! when there is nothing to close.
//!
//! Key capture uses a keystroke interceptor, which runs before key bindings: while capturing,
//! `Ctrl+K` is recorded instead of opening the palette.

use gpui_kit::{Action, App, Global, KeyBinding, KeystrokeEvent, Window};

use crate::app::{Dismiss, FocusFilter, GoBack, GoForward, NewInstance, OpenPalette, OpenSettings, SHELL_CONTEXT};
use crate::settings::AppSettings;
use crate::shortcuts::{Check, Chord, KeyOs, Reserved, ShortcutAction, ShortcutMap};

/// The slot of an action being captured (`slot == len` adds an alias).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capture {
    pub action: ShortcutAction,
    pub slot: usize,
}

/// A captured chord that another action already uses, waiting for "Replace" or "Cancel".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub action: ShortcutAction,
    pub slot: usize,
    pub chord: Chord,
    pub other: ShortcutAction,
}

pub struct Shortcuts {
    pub map: ShortcutMap,
    pub capture: Option<Capture>,
    pub conflict: Option<Conflict>,
    /// Last chord refused during the current capture (shown under the row).
    pub refused: Option<(ShortcutAction, Chord, Reserved)>,
}

impl Global for Shortcuts {}

impl Shortcuts {
    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }
}

/// The GPUI action of a shortcut action.
pub fn action_of(a: ShortcutAction) -> Box<dyn Action> {
    match a {
        ShortcutAction::CommandPalette => Box::new(OpenPalette),
        ShortcutAction::NewInstance => Box::new(NewInstance),
        ShortcutAction::OpenSettings => Box::new(OpenSettings),
        ShortcutAction::GoBack => Box::new(GoBack),
        ShortcutAction::GoForward => Box::new(GoForward),
        ShortcutAction::FocusFilter => Box::new(FocusFilter),
        ShortcutAction::OpenServerHub => Box::new(crate::ui::server_hub::OpenServerHub),
        ShortcutAction::Refresh => Box::new(crate::app::Refresh),
        ShortcutAction::OpenShareWorld => Box::new(crate::ui::share_world::OpenShareWorld),
    }
}

/// Loads the map from the configuration (logging what was ignored), binds it and installs the
/// capture interceptor.
pub fn init(cx: &mut App) {
    let os = KeyOs::current();
    let (map, warnings) = ShortcutMap::from_config(&cx.global::<AppSettings>().config.shortcuts, os);
    for w in warnings {
        tracing::warn!("config: {w}");
    }
    cx.set_global(Shortcuts { map, capture: None, conflict: None, refused: None });
    mock_state(cx);
    bind(cx);
    cx.intercept_keystrokes(on_keystroke).detach();
}

/// Mock mode only: `HERMES_MOCK_SHORTCUTS=custom|capture|conflict|refused` sets up the Settings →
/// Shortcuts page for screenshots (Back gets an Esc alias, then the given state).
fn mock_state(cx: &mut App) {
    if !crate::services::Services::get(cx).mock {
        return;
    }
    let Ok(mode) = std::env::var("HERMES_MOCK_SHORTCUTS") else { return };
    let os = KeyOs::current();
    let s = cx.global_mut::<Shortcuts>();
    if let Ok(esc) = Chord::parse("escape", os) {
        s.map.set(ShortcutAction::GoBack, 1, esc);
    }
    if let Ok(f3) = Chord::parse("f3", os) {
        s.map.set(ShortcutAction::FocusFilter, 1, f3);
    }
    match mode.as_str() {
        "capture" => s.capture = Some(Capture { action: ShortcutAction::GoForward, slot: 1 }),
        "refused" => {
            s.capture = Some(Capture { action: ShortcutAction::GoForward, slot: 1 });
            if let Ok(c) = Chord::parse("secondary-v", os) {
                s.refused = Some((ShortcutAction::GoForward, c, Reserved::Editing));
            }
        }
        "conflict" => {
            if let Ok(chord) = Chord::parse("secondary-k", os) {
                s.conflict = Some(Conflict {
                    action: ShortcutAction::GoForward,
                    slot: 1,
                    chord,
                    other: ShortcutAction::CommandPalette,
                });
            }
        }
        _ => {}
    }
}

/// Replaces our key bindings with the current map, keeping everyone else's.
fn bind(cx: &mut App) {
    let mut ours = Vec::new();
    for a in ShortcutAction::all() {
        // Disabled actions (opt-in features off) keep their chords but are not bound.
        if !a.is_enabled(&cx.global::<AppSettings>().config) {
            continue;
        }
        for chord in cx.global::<Shortcuts>().map.chords(a) {
            // Esc alone goes through `Dismiss` (dismiss first, then this action).
            if chord.is_plain_escape() {
                continue;
            }
            match KeyBinding::load(&chord.to_gpui(), action_of(a), None, false, None, cx) {
                Ok(b) => ours.push(b),
                Err(e) => tracing::warn!("shortcut '{}': cannot bind '{chord}': {e}", a.id()),
            }
        }
    }
    ours.push(KeyBinding::new("escape", Dismiss, Some(SHELL_CONTEXT)));
    let keymap = cx.key_bindings();
    let others: Vec<KeyBinding> =
        keymap.borrow().bindings().filter(|b| !b.action().name().starts_with("hermes::")).cloned().collect();
    cx.clear_key_bindings();
    cx.bind_keys(others);
    cx.bind_keys(ours);
}

/// Rebinds after a configuration change that enables or disables actions (e.g. an opt-in feature).
pub fn refresh_bindings(cx: &mut App) {
    bind(cx);
}

/// Saves the map in `config.toml`, rebinds and redraws.
fn commit(cx: &mut App) {
    let table = cx.global::<Shortcuts>().map.to_config();
    cx.global_mut::<AppSettings>().config.shortcuts = table;
    AppSettings::save(cx);
    bind(cx);
    cx.refresh_windows();
}

fn on_keystroke(ev: &KeystrokeEvent, _window: &mut Window, cx: &mut App) {
    let Some(capture) = cx.global::<Shortcuts>().capture else { return };
    let k = &ev.keystroke;
    let m = &k.modifiers;
    let plain = !(m.control || m.alt || m.shift || m.platform);
    if plain && k.key == "escape" {
        cx.stop_propagation();
        cancel_capture(cx);
        return;
    }
    if plain && matches!(k.key.as_str(), "backspace" | "delete") {
        cx.stop_propagation();
        cx.global_mut::<Shortcuts>().capture = None;
        remove(capture.action, capture.slot, cx);
        return;
    }
    // A lone modifier press: wait for the key.
    let Some(chord) = Chord::from_event(&k.key, m.control, m.alt, m.shift, m.platform) else { return };
    cx.stop_propagation();
    captured(capture, chord, cx);
}

/// Applies a captured chord: refused (stays in capture), conflict (asks), or assigned.
pub fn captured(capture: Capture, chord: Chord, cx: &mut App) {
    let s = cx.global_mut::<Shortcuts>();
    match s.map.check(capture.action, &chord) {
        Check::Reserved(r) => {
            s.refused = Some((capture.action, chord, r));
            cx.refresh_windows();
        }
        Check::Conflict(other) => {
            s.capture = None;
            s.refused = None;
            s.conflict = Some(Conflict { action: capture.action, slot: capture.slot, chord, other });
            cx.refresh_windows();
        }
        Check::Ok | Check::Unchanged => {
            s.capture = None;
            s.refused = None;
            s.map.set(capture.action, capture.slot, chord);
            commit(cx);
        }
    }
}

/// Starts capturing a chord for `slot` of `action` (`slot == len` adds an alias).
pub fn start_capture(action: ShortcutAction, slot: usize, cx: &mut App) {
    let s = cx.global_mut::<Shortcuts>();
    s.capture = Some(Capture { action, slot });
    s.conflict = None;
    s.refused = None;
    cx.refresh_windows();
}

pub fn cancel_capture(cx: &mut App) {
    let s = cx.global_mut::<Shortcuts>();
    if s.capture.is_some() || s.refused.is_some() {
        s.capture = None;
        s.refused = None;
        cx.refresh_windows();
    }
}

/// Whether a capture or a conflict question is open (Esc closes it first).
pub fn is_busy(cx: &App) -> bool {
    let s = cx.global::<Shortcuts>();
    s.capture.is_some() || s.conflict.is_some()
}

/// "Use Esc" in the capture box (Esc itself cancels the capture).
pub fn capture_escape(cx: &mut App) {
    let Some(capture) = cx.global::<Shortcuts>().capture else { return };
    if let Ok(esc) = Chord::parse("escape", KeyOs::current()) {
        captured(capture, esc, cx);
    }
}

/// Answers the conflict question: `replace` moves the chord, otherwise nothing changes.
pub fn resolve_conflict(replace: bool, cx: &mut App) {
    let Some(c) = cx.global_mut::<Shortcuts>().conflict.take() else { return };
    if replace {
        cx.global_mut::<Shortcuts>().map.set(c.action, c.slot, c.chord);
        commit(cx);
    } else {
        cx.refresh_windows();
    }
}

pub fn remove(action: ShortcutAction, slot: usize, cx: &mut App) {
    cx.global_mut::<Shortcuts>().map.remove(action, slot);
    commit(cx);
}

pub fn reset(action: ShortcutAction, cx: &mut App) {
    let s = cx.global_mut::<Shortcuts>();
    s.conflict = None;
    s.capture = None;
    s.refused = None;
    s.map.reset(action);
    commit(cx);
}

pub fn reset_all(cx: &mut App) {
    let s = cx.global_mut::<Shortcuts>();
    s.conflict = None;
    s.capture = None;
    s.refused = None;
    s.map.reset_all();
    commit(cx);
}

/// The primary chord of `action` as one line (`Ctrl+K`, `⌘K`), for hints and tooltips.
pub fn primary_display(action: ShortcutAction, cx: &App) -> Option<String> {
    let map = &cx.global::<Shortcuts>().map;
    map.primary(action).map(|c| c.display(map.os()))
}

/// Tooltip text: `"<label> (<primary chord>)"`, or just the label when unbound.
pub fn tooltip(label: &str, action: ShortcutAction, cx: &App) -> String {
    match primary_display(action, cx) {
        Some(k) => format!("{label} ({k})"),
        None => label.to_owned(),
    }
}

/// Runs the action bound to Esc alone, if any (called by `Dismiss` when nothing was closed).
pub fn run_plain_escape(window: &mut Window, cx: &mut App) {
    if let Some(a) = cx.global::<Shortcuts>().map.plain_escape_action() {
        window.dispatch_action(action_of(a), cx);
    }
}
