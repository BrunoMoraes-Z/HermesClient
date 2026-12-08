//! Properties tab of a local server (frames 45–46): `server.properties` as a grouped form
//! (General, World, Network) driven by the typed schema of the server's Minecraft version, plus
//! the raw "Advanced" list (every key, filters all/modified/unknown, per-key revert, unknown keys
//! kept). Inline validation, an unsaved-changes bar (Ctrl+S saves), the "restart to apply" banner
//! after saving while the server runs (keys that have a console command are applied live
//! instead), the danger banner for `online-mode=false` and "Add RCON connection" to the Hub.
//!
//! The file is edited losslessly ([`Properties`] keeps comments, order and unknown keys). The MOTD
//! row opens the MOTD editor ([`super::motd`]).

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, Image, ImageFormat, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, img, px,
};
use hermes_core::InstanceId;
use hermes_local_servers::properties::Properties;
use hermes_local_servers::schema::{self, PropertyIssue, PropertyType};

use super::LocalServerHandle;
use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::theme::colors;
use crate::ui::kit::{activatable, pill, segmented, stepper};
use crate::ui::server_hub::{btn, col_head};
use crate::ui::widgets::{ButtonKind, icon, keycap};

// ---------------------------------------------------------------------------
// View model (pure, unit tested)

/// Groups of the left navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    General,
    World,
    Network,
    Advanced,
}

pub const GENERAL_KEYS: &[&str] =
    &["motd", "max-players", "gamemode", "difficulty", "hardcore", "pvp", "online-mode", "white-list"];
pub const WORLD_KEYS: &[&str] = &[
    "level-name",
    "level-seed",
    "level-type",
    "generate-structures",
    "spawn-protection",
    "view-distance",
    "simulation-distance",
];
/// `query.port` is drawn on the `enable-query` row.
pub const NETWORK_KEYS: &[&str] =
    &["server-port", "server-ip", "enable-rcon", "rcon.port", "rcon.password", "enable-query", "query.port"];

impl Section {
    pub const ALL: [Section; 4] = [Section::General, Section::World, Section::Network, Section::Advanced];

    pub fn keys(self) -> &'static [&'static str] {
        match self {
            Section::General => GENERAL_KEYS,
            Section::World => WORLD_KEYS,
            Section::Network => NETWORK_KEYS,
            Section::Advanced => &[],
        }
    }

    /// Form keys of the section that exist in `game`.
    pub fn visible_keys(self, game: &str) -> Vec<&'static str> {
        self.keys().iter().copied().filter(|k| schema::lookup(k, game).is_some()).collect()
    }

    pub fn label_id(self) -> &'static str {
        match self {
            Section::General => "local-props-section-general",
            Section::World => "local-props-section-world",
            Section::Network => "local-props-section-network",
            Section::Advanced => "local-props-section-advanced",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Section::General => IconName::SlidersHorizontal,
            Section::World => IconName::Globe,
            Section::Network => IconName::Network,
            Section::Advanced => IconName::List,
        }
    }
}

/// Section of the form that shows `key` (everything else lives in Advanced only).
pub fn section_of(key: &str) -> Section {
    [Section::General, Section::World, Section::Network]
        .into_iter()
        .find(|s| s.keys().contains(&key))
        .unwrap_or(Section::Advanced)
}

/// Console command that applies `key = value` to a running server without a restart (`None`
/// when the key only takes effect after a restart).
pub fn live_command(key: &str, value: &str) -> Option<String> {
    const DIFFICULTIES: [&str; 4] = ["peaceful", "easy", "normal", "hard"];
    const MODES: [&str; 4] = ["survival", "creative", "adventure", "spectator"];
    let named = |names: [&'static str; 4]| -> Option<&'static str> {
        names
            .iter()
            .copied()
            .find(|n| *n == value)
            .or_else(|| value.parse::<usize>().ok().and_then(|i| names.get(i).copied()))
    };
    match key {
        "difficulty" => named(DIFFICULTIES).map(|d| format!("difficulty {d}")),
        "gamemode" => named(MODES).map(|m| format!("defaultgamemode {m}")),
        "white-list" => match value {
            "true" => Some("whitelist on".into()),
            "false" => Some("whitelist off".into()),
            _ => None,
        },
        _ => None,
    }
}

/// `server.properties` as loaded and as edited.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PropForm {
    pub original: Properties,
    pub current: Properties,
}

impl PropForm {
    pub fn new(p: Properties) -> Self {
        Self { original: p.clone(), current: p }
    }

    /// Value shown for `key`: the edited value, else the schema default for `game`, else empty.
    pub fn value(&self, key: &str, game: &str) -> String {
        self.current
            .get(key)
            .map(str::to_owned)
            .or_else(|| schema::lookup(key, game).map(|d| d.default.to_owned()))
            .unwrap_or_default()
    }

    pub fn set(&mut self, key: &str, value: &str) {
        if self.current.get(key) != Some(value) {
            self.current.set(key, value);
        }
    }

    /// Back to the loaded value (removed again when the file did not have the key).
    pub fn revert(&mut self, key: &str) {
        match self.original.get(key) {
            Some(v) => {
                let v = v.to_owned();
                self.current.set(key, &v);
            }
            None => {
                self.current.remove(key);
            }
        }
    }

    pub fn discard(&mut self) {
        self.current = self.original.clone();
    }

    pub fn is_modified(&self, key: &str) -> bool {
        self.original.get(key) != self.current.get(key)
    }

    /// Keys whose value differs from the loaded file, sorted.
    pub fn changed_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .original
            .keys()
            .into_iter()
            .chain(self.current.keys())
            .filter(|k| self.is_modified(k))
            .map(str::to_owned)
            .collect();
        keys.sort();
        keys.dedup();
        keys
    }

    pub fn is_dirty(&self) -> bool {
        !self.changed_keys().is_empty()
    }

    /// Problem with the current value of `key` (`None` when valid or not set).
    pub fn issue(&self, key: &str, game: &str) -> Option<PropertyIssue> {
        let v = self.current.get(key)?;
        schema::validate_value(key, v, game).err()
    }

    /// Edited keys with an invalid value: they block saving. A key that only exists in other
    /// versions is kept as is (the server ignores it), so it never blocks.
    pub fn blocking_issues(&self, game: &str) -> Vec<(String, PropertyIssue)> {
        self.changed_keys()
            .into_iter()
            .filter_map(|k| self.issue(&k, game).map(|i| (k, i)))
            .filter(|(_, i)| *i != PropertyIssue::NotInVersion)
            .collect()
    }

    pub fn can_save(&self, game: &str) -> bool {
        self.is_dirty() && self.blocking_issues(game).is_empty()
    }

    /// After a successful save: the edited file becomes the reference.
    pub fn mark_saved(&mut self) {
        self.original = self.current.clone();
    }

    /// What saving does while the server runs: console commands for the keys that apply live,
    /// and the keys that wait for a restart.
    pub fn save_plan(&self, running: bool) -> (Vec<String>, Vec<String>) {
        let changed = self.changed_keys();
        if !running {
            return (Vec::new(), Vec::new());
        }
        let mut commands = Vec::new();
        let mut restart = Vec::new();
        for k in changed {
            match self.current.get(&k).and_then(|v| live_command(&k, v)) {
                Some(cmd) => commands.push(cmd),
                None => restart.push(k),
            }
        }
        (commands, restart)
    }
}

/// Filter of the Advanced list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AdvFilter {
    #[default]
    All,
    Modified,
    Unknown,
}

/// One row of the Advanced list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvRow {
    pub key: String,
    pub value: String,
    /// Schema default for this version (`None` = unknown key).
    pub default: Option<&'static str>,
    /// Not in the schema at all (plugins, newer versions): kept verbatim.
    pub unknown: bool,
    pub modified: bool,
    /// Present in the file (or added in this session).
    pub in_file: bool,
}

/// Every key of the file plus the schema keys of `game` it does not have, sorted by key.
pub fn advanced_rows(form: &PropForm, game: &str) -> Vec<AdvRow> {
    let mut keys: Vec<String> = form.current.keys().into_iter().map(str::to_owned).collect();
    for d in schema::schema_for(game) {
        if !keys.iter().any(|k| k == d.key) {
            keys.push(d.key.to_owned());
        }
    }
    for k in form.original.keys() {
        if !keys.iter().any(|x| x == k) {
            keys.push(k.to_owned());
        }
    }
    keys.sort();
    keys.into_iter()
        .map(|k| {
            let def = schema::lookup(&k, game);
            let unknown = !schema::PROPERTIES.iter().any(|d| d.key == k);
            AdvRow {
                value: form.value(&k, game),
                default: def.map(|d| d.default),
                unknown,
                modified: form.is_modified(&k),
                in_file: form.current.contains(&k),
                key: k,
            }
        })
        .collect()
}

/// Rows that pass the filter and the text query (case-insensitive on key and value).
pub fn filter_rows(rows: &[AdvRow], filter: AdvFilter, query: &str) -> Vec<AdvRow> {
    let q = query.trim().to_lowercase();
    rows.iter()
        .filter(|r| match filter {
            AdvFilter::All => true,
            AdvFilter::Modified => r.modified,
            AdvFilter::Unknown => r.unknown,
        })
        .filter(|r| q.is_empty() || r.key.to_lowercase().contains(&q) || r.value.to_lowercase().contains(&q))
        .cloned()
        .collect()
}

/// Key a new custom entry may use: not empty, no whitespace/`=`/`:` and not already present.
pub fn valid_new_key(form: &PropForm, key: &str) -> bool {
    let k = key.trim();
    !k.is_empty()
        && k.len() <= 128
        && !k.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '=' | ':' | '#' | '!'))
        && !form.current.contains(k)
}

/// A random RCON password (20 characters, letters and digits).
pub fn generate_password() -> String {
    uuid::Uuid::new_v4().simple().to_string().chars().take(20).collect()
}

/// Example file shown in mock mode (screenshots of frames 45–46).
pub fn mock_properties() -> Properties {
    Properties::parse(concat!(
        "#Minecraft server properties\n",
        "#Mon Dec 08 21:42:10 BRT 2026\n",
        "accepts-transfers=false\n",
        "allow-flight=false\n",
        "allow-nether=true\n",
        "broadcast-console-to-ops=true\n",
        "broadcast-rcon-to-ops=true\n",
        "difficulty=normal\n",
        "enable-command-block=false\n",
        "enable-query=false\n",
        "enable-rcon=true\n",
        "enforce-secure-profile=true\n",
        "enforce-whitelist=false\n",
        "entity-broadcast-range-percentage=100\n",
        "force-gamemode=false\n",
        "function-permission-level=2\n",
        "gamemode=survival\n",
        "generate-structures=true\n",
        "hardcore=false\n",
        "hermes-backup.tag=diario\n",
        "level-name=world\n",
        "level-seed=-4172144997902289642\n",
        "level-type=minecraft\\:normal\n",
        "max-players=10\n",
        "max-tick-time=60000\n",
        "motd=\\u00A76\\u2726 \\u00A7a\\u00A7lSurvival da Fam\\u00EDlia \\u00A76\\u2726\\n\\u00A77Temporada 3 \\u00B7 \\u00A7e\\u00A7onovo mapa\\!\n",
        "network-compression-threshold=256\n",
        "online-mode=true\n",
        "op-permission-level=4\n",
        "player-idle-timeout=0\n",
        "pvp=true\n",
        "query.port=25565\n",
        "rcon.password=s3cr3t-pass-word\n",
        "rcon.port=25575\n",
        "server-ip=\n",
        "server-port=25565\n",
        "simulation-distance=9\n",
        "spawn-protection=16\n",
        "view-distance=12\n",
        "white-list=true\n",
    ))
}

// ---------------------------------------------------------------------------
// Screen state

pub struct PropsState {
    pub server: Option<InstanceId>,
    pub game: String,
    seen_rev: u64,
    /// `None` until the file is read.
    pub form: Option<PropForm>,
    pub load_error: Option<SharedString>,
    pub saving: bool,
    /// Keys saved while the server ran that wait for a restart (the banner).
    pub restart_keys: Vec<String>,
    pub show_secret: bool,
    pub adv_filter: AdvFilter,
    /// Which dropdown is open (`level-type`).
    pub open_dropdown: Option<&'static str>,
    pub search: Entity<InputState>,
    pub adv_query: Entity<InputState>,
    pub new_key: Entity<InputState>,
    pub new_value: Entity<InputState>,
    pub adding: bool,
    pub inputs: HashMap<String, Entity<InputState>>,
    /// `server-icon.png` for the MOTD previews.
    pub server_icon: Option<Arc<Image>>,
    pub scroll: ScrollHandle,
    pub section: Section,
    mock_motd_done: bool,
    subs: Vec<Subscription>,
    tasks: Vec<Task<()>>,
}

impl PropsState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mk = |cx: &mut Context<Self>, ph: &str, window: &mut Window| {
            let ph = t(cx, ph);
            cx.new(|cx| InputState::new(window, cx).placeholder(ph))
        };
        let search = mk(cx, "local-props-search", window);
        let adv_query = mk(cx, "local-props-adv-filter", window);
        let new_key = mk(cx, "local-props-new-key", window);
        let new_value = mk(cx, "local-props-new-value", window);
        let notify = |cx: &mut Context<Self>, e: &Entity<InputState>| {
            cx.subscribe(e, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            })
        };
        let subs = vec![notify(cx, &search), notify(cx, &adv_query), notify(cx, &new_key)];
        Self {
            server: None,
            game: String::new(),
            seen_rev: 0,
            form: None,
            load_error: None,
            saving: false,
            restart_keys: Vec::new(),
            show_secret: false,
            adv_filter: AdvFilter::All,
            open_dropdown: None,
            search,
            adv_query,
            new_key,
            new_value,
            adding: false,
            inputs: HashMap::new(),
            server_icon: None,
            scroll: ScrollHandle::new(),
            section: Section::General,
            mock_motd_done: false,
            subs,
            tasks: Vec::new(),
        }
    }

    /// Loads another server, or reloads when the server's revision moved and nothing is edited.
    fn ensure(&mut self, server: &LocalServerHandle, cx: &mut Context<Self>) {
        let rev = server.revision(cx);
        let game = server.game_version(cx);
        if self.server.as_ref() == Some(&server.id) {
            if self.seen_rev != rev && !self.form.as_ref().is_some_and(PropForm::is_dirty) {
                self.seen_rev = rev;
                self.game = game;
                self.reload(server, cx);
            }
            return;
        }
        self.server = Some(server.id.clone());
        self.seen_rev = rev;
        self.game = game;
        self.form = None;
        self.restart_keys.clear();
        self.inputs.clear();
        self.adding = false;
        self.section = Section::General;
        if std::env::var("HERMES_MOCK_LOCAL_PROPS").is_ok_and(|v| v == "advanced") {
            self.section = Section::Advanced;
        }
        self.reload(server, cx);
    }

    pub fn reload(&mut self, server: &LocalServerHandle, cx: &mut Context<Self>) {
        if server.mock(cx) {
            let mut form = PropForm::new(mock_properties());
            if std::env::var("HERMES_MOCK_LOCAL_PROPS").is_ok() {
                // Frames 45/46: a few unsaved edits, one invalid, and the restart banner.
                form.set("online-mode", "false");
                form.set("spawn-protection", "-4");
                form.set("enable-command-block", "true");
                form.set("player-idle-timeout", "15");
                self.restart_keys = vec!["max-players".into(), "view-distance".into()];
            }
            self.form = Some(form);
            self.load_error = None;
            self.server_icon =
                server.model.read(cx).server(&server.id).and_then(|s| s.icon_png()).and_then(|p| read_icon(&p));
            cx.notify();
            return;
        }
        let repo = server.repo(cx);
        let id = server.id.clone();
        let dir = server.dir(cx);
        let task = crate::rt::spawn_blocking(cx, move || {
            let props = repo.properties(&id);
            let icon = read_icon(&dir.join(hermes_local_servers::icon::ICON_FILE));
            (props, icon)
        });
        let want = server.id.clone();
        self.tasks.push(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.server.as_ref() != Some(&want) {
                    return;
                }
                match r {
                    Ok((Ok(p), icon)) => {
                        s.form = Some(PropForm::new(p));
                        s.load_error = None;
                        s.server_icon = icon;
                    }
                    Ok((Err(e), _)) => {
                        s.load_error = Some(cx.global::<I18n>().message(&hermes_core::Localize::message(&e)).into());
                    }
                    Err(e) => tracing::warn!("server.properties load task failed: {e}"),
                }
                cx.notify();
            });
        }));
    }

    pub fn set(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        if let Some(f) = self.form.as_mut() {
            f.set(key, value);
            cx.notify();
        }
    }

    /// Text input of `key`, created on first use with the current value.
    fn input(&mut self, key: &str, masked: bool, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(i) = self.inputs.get(key) {
            return i.clone();
        }
        let value = self.form.as_ref().map(|f| f.value(key, &self.game)).unwrap_or_default();
        let placeholder = match key {
            // Empty = every interface.
            "server-ip" => t(cx, "local-props-server-ip-empty"),
            "level-seed" => t(cx, "local-props-seed-random"),
            _ => SharedString::default(),
        };
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).masked(masked).placeholder(placeholder);
            s.set_value(value, window, cx);
            s
        });
        let k = key.to_owned();
        self.subs.push(cx.subscribe(&input, move |s, inp, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let v = inp.read(cx).value().to_string();
                s.set(&k, &v, cx);
            }
        }));
        self.inputs.insert(key.to_owned(), input.clone());
        input
    }

    /// Puts form values back into the inputs (after revert/discard/load).
    fn sync_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_ref() else { return };
        let wanted: Vec<(Entity<InputState>, String)> = self
            .inputs
            .iter()
            .filter_map(|(k, i)| {
                let v = form.value(k, &self.game);
                (i.read(cx).value().as_ref() != v.as_str()).then(|| (i.clone(), v))
            })
            .collect();
        for (i, v) in wanted {
            i.update(cx, |s, cx| s.set_value(v, window, cx));
        }
    }
}

fn read_icon(path: &std::path::Path) -> Option<Arc<Image>> {
    const MAX: u64 = 256 * 1024;
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    bytes.starts_with(b"\x89PNG").then(|| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)))
}

pub fn state(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> Entity<PropsState> {
    app.screen::<PropsState>(cx, |cx| cx.new(|cx| PropsState::new(window, cx)))
}

/// Unsaved edits of the Properties tab of `server` (navigation guards, the page shell).
pub fn is_dirty(app: &HermesApp, server: &InstanceId, cx: &App) -> bool {
    app.screen_existing::<PropsState>(cx).is_some_and(|s| {
        let s = s.read(cx);
        s.server.as_ref() == Some(server) && s.form.as_ref().is_some_and(PropForm::is_dirty)
    })
}

// ---------------------------------------------------------------------------
// Actions

fn save(server: &LocalServerHandle, st: &Entity<PropsState>, cx: &mut App) {
    let (form, game) = {
        let s = st.read(cx);
        let Some(f) = s.form.clone() else { return };
        (f, s.game.clone())
    };
    if !form.can_save(&game) || st.read(cx).saving {
        return;
    }
    let running = server.is_running(cx);
    let (commands, restart) = form.save_plan(running);
    if server.mock(cx) {
        st.update(cx, |s, cx| {
            if let Some(f) = s.form.as_mut() {
                f.mark_saved();
            }
            merge_restart(&mut s.restart_keys, restart);
            cx.notify();
        });
        return;
    }
    let repo = server.repo(cx);
    let id = server.id.clone();
    let props = form.current.clone();
    st.update(cx, |s, cx| {
        s.saving = true;
        cx.notify();
    });
    let task = crate::rt::spawn_blocking(cx, move || repo.save_properties(&id, &props));
    let server = server.clone();
    let st2 = st.clone();
    cx.spawn(async move |cx| {
        let r = task.await;
        cx.update(|cx| {
            let ok = matches!(r, Ok(Ok(())));
            st2.update(cx, |s, cx| {
                s.saving = false;
                if ok && let Some(f) = s.form.as_mut() {
                    f.mark_saved();
                    merge_restart(&mut s.restart_keys, restart.clone());
                }
                cx.notify();
            });
            match r {
                Ok(Ok(())) => {
                    for c in &commands {
                        server.send_command(c, cx);
                    }
                    server.changed(cx);
                }
                Ok(Err(e)) => {
                    let err = crate::services::user_error(&e);
                    crate::services::AppModels::get(cx).toasts.update(cx, |t, cx| t.error(&err, cx));
                }
                Err(e) => tracing::warn!("server.properties save task failed: {e}"),
            }
        });
    })
    .detach();
}

fn merge_restart(into: &mut Vec<String>, keys: Vec<String>) {
    for k in keys {
        if !into.contains(&k) {
            into.push(k);
        }
    }
}

// ---------------------------------------------------------------------------
// Rendering

pub fn render(
    app: &mut HermesApp,
    server: &LocalServerHandle,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let st = state(app, window, cx);
    st.update(cx, |s, cx| {
        s.ensure(server, cx);
        s.sync_inputs(window, cx);
    });
    let s = st.read(cx);
    if let Some(e) = s.load_error.clone() {
        return div().flex().flex_1().items_center().justify_center().text_color(c.danger).child(e).into_any_element();
    }
    let Some(form) = s.form.clone() else {
        return div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .child(crate::ui::widgets::spinner(20., c.muted))
            .into_any_element();
    };
    let game = s.game.clone();
    let section = s.section;
    let query = s.search.read(cx).value().to_string();
    // Mock mode only: `HERMES_MOCK_LOCAL_PROPS=motd` opens the MOTD editor once (frame 47).
    if server.mock(cx) && !s.mock_motd_done && std::env::var("HERMES_MOCK_LOCAL_PROPS").is_ok_and(|v| v == "motd") {
        st.update(cx, |s, _| s.mock_motd_done = true);
        let raw = form.value("motd", &game);
        super::motd::open(app, server, &raw, window, cx);
    }
    let s = st.read(cx);
    let restart_keys = s.restart_keys.clone();
    let st_key = st.clone();
    let server_key = server.clone();
    let nav = nav_column(&st, &form, &game, server, cx);
    let body: AnyElement = if section == Section::Advanced {
        advanced(&st, &form, &game, window, cx)
    } else {
        let mut sections: Vec<AnyElement> = Vec::new();
        if !restart_keys.is_empty() {
            sections.push(restart_banner(&st, server, &restart_keys, cx));
        }
        for sec in [Section::General, Section::World, Section::Network] {
            sections.push(form_section(&st, server, &form, &game, sec, &query, window, cx));
        }
        div()
            .id("local-props-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap(px(20.))
            .pb(px(24.))
            .overflow_y_scroll()
            .track_scroll(&st.read(cx).scroll)
            .children(sections)
            .into_any_element()
    };
    div()
        .id("local-props")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .on_key_down(cx.listener(move |_, ev: &KeyDownEvent, _, cx| {
            let k = &ev.keystroke;
            if k.modifiers.control && k.key == "s" {
                cx.stop_propagation();
                save(&server_key, &st_key, cx);
            }
        }))
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .gap(px(24.))
                .px(px(28.))
                .pt(px(16.))
                .child(nav)
                .child(div().flex().flex_col().flex_1().min_w_0().min_h_0().child(body)),
        )
        .child(unsaved_bar(&st, server, &form, &game, cx))
        .into_any_element()
}

fn nav_column(
    st: &Entity<PropsState>,
    form: &PropForm,
    game: &str,
    server: &LocalServerHandle,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let s = st.read(cx);
    let active = s.section;
    let search = s.search.clone();
    let adv_count = advanced_rows(form, game).len();
    let mut items: Vec<AnyElement> = Vec::new();
    for (i, sec) in Section::ALL.into_iter().enumerate() {
        let count = if sec == Section::Advanced {
            adv_count
        } else {
            sec.visible_keys(game).iter().filter(|k| **k != "query.port").count()
        };
        let st2 = st.clone();
        let is_active = sec == active;
        let el = div()
            .id(("local-props-nav", i))
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(34.))
            .px(px(10.))
            .rounded(px(8.))
            .cursor_pointer()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .when(is_active, |d| d.bg(c.accent_soft).text_color(c.text).font_weight(FontWeight::SEMIBOLD))
            .when(!is_active, |d| d.text_color(c.muted).hover(move |s| s.bg(c.surface2)))
            .child(icon(sec.icon(), 15., if is_active { c.accent } else { c.muted }))
            .child(div().flex_1().child(t(cx, sec.label_id())))
            .child(div().text_size(px(12.)).text_color(c.subtle).child(count.to_string()));
        items.push(
            activatable(el, cx, move |_, _, cx| {
                st2.update(cx, |s, cx| {
                    s.section = sec;
                    s.open_dropdown = None;
                    if sec != Section::Advanced {
                        // Sections are stacked; the restart banner (when shown) is child 0.
                        let offset = usize::from(!s.restart_keys.is_empty());
                        s.scroll.scroll_to_item(offset + i);
                    }
                    cx.notify();
                })
            })
            .into_any_element(),
        );
    }
    let file = server.dir(cx).join("server.properties");
    let mock = server.mock(cx);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(220.))
        .gap(px(4.))
        .child(
            div()
                .mb(px(10.))
                .child(Input::new(&search).prefix(icon(IconName::Search, 14., c.muted)).suffix(keycap("Ctrl F", &c))),
        )
        .children(items)
        .child(
            div()
                .mt(px(12.))
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .rounded(px(10.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border)
                .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child("server.properties"))
                .child(div().text_size(px(11.)).text_color(c.muted).child(t(cx, "local-props-file-note")))
                .child(
                    div()
                        .id("local-props-open-file")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .mt(px(4.))
                        .text_color(c.accent)
                        .cursor_pointer()
                        .child(icon(IconName::FileCode, 14., c.accent))
                        .child(t(cx, "local-props-open-file"))
                        .on_click(move |_, _, cx| {
                            if !mock && file.is_file() {
                                cx.open_with_system(&file);
                            }
                        }),
                ),
        )
        .into_any_element()
}

fn restart_banner(
    st: &Entity<PropsState>,
    server: &LocalServerHandle,
    keys: &[String],
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let st_later = st.clone();
    let st_now = st.clone();
    let server2 = server.clone();
    let players = server.model.read(cx).runtime(&server.id).map(|r| r.players.len()).unwrap_or(0);
    let detail = ta(
        cx,
        "local-props-restart-detail",
        crate::args![("keys", keys.join(", ")), ("players", players as i64), ("count", keys.len() as i64)],
    );
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(10.))
        .bg(c.warning_soft)
        .border_1()
        .border_color(c.warning.opacity(0.5))
        .child(icon(IconName::RotateCcw, 16., c.warning))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(ta(
                    cx,
                    "local-props-restart-title",
                    crate::args![("count", keys.len() as i64)],
                )))
                .child(div().text_size(px(12.)).text_color(c.muted).child(detail)),
        )
        .child(btn(
            "local-props-restart-later",
            ButtonKind::Ghost,
            None,
            t(cx, "local-props-later"),
            cx,
            move |_, _, cx| {
                st_later.update(cx, |s, cx| {
                    s.restart_keys.clear();
                    cx.notify();
                })
            },
        ))
        .when(server.is_running(cx) || server.mock(cx), |d| {
            d.child(btn(
                "local-props-restart-now",
                ButtonKind::Secondary,
                Some(IconName::RotateCcw),
                t(cx, "local-props-restart-now"),
                cx,
                move |_, _, cx| {
                    let id = server2.id.clone();
                    server2.model.update(cx, |m, cx| m.restart(&id, cx));
                    st_now.update(cx, |s, cx| {
                        s.restart_keys.clear();
                        cx.notify();
                    });
                },
            ))
        })
        .into_any_element()
}

/// Label of a form row (`local-props-key-<key>`, falling back to the key).
fn key_label(key: &str, cx: &App) -> SharedString {
    let id = format!("local-props-key-{}", key.replace('.', "-"));
    let s = t(cx, &id);
    if s.as_ref() == id { key.to_owned().into() } else { s }
}

fn description(key: &str, game: &str, cx: &App) -> Option<SharedString> {
    let d = schema::lookup(key, game)?;
    let s = t(cx, d.description_id);
    (s.as_ref() != d.description_id).then_some(s)
}

fn issue_text(issue: &PropertyIssue, cx: &App) -> SharedString {
    cx.global::<I18n>().message(&hermes_core::Localize::message(issue)).into()
}

#[allow(clippy::too_many_arguments)]
fn form_section(
    st: &Entity<PropsState>,
    server: &LocalServerHandle,
    form: &PropForm,
    game: &str,
    sec: Section,
    query: &str,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let q = query.trim().to_lowercase();
    let keys: Vec<&'static str> = sec
        .visible_keys(game)
        .into_iter()
        .filter(|k| *k != "query.port")
        .filter(|k| q.is_empty() || k.contains(&q) || key_label(k, cx).to_lowercase().contains(&q))
        .collect();
    let count = sec.visible_keys(game).iter().filter(|k| **k != "query.port").count();
    let mut rows: Vec<AnyElement> = Vec::new();
    for (i, key) in keys.iter().enumerate() {
        rows.push(form_row(st, server, form, game, key, i + 1 == keys.len(), window, cx));
        if *key == "rcon.password" && form.value("enable-rcon", game) == "true" {
            rows.push(rcon_offer(server, form, game, cx));
        }
    }
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(sec.icon(), 15., c.muted))
                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, sec.label_id())))
                .child(div().text_size(px(12.)).text_color(c.subtle).child(ta(
                    cx,
                    "local-props-count",
                    crate::args![("count", count as i64)],
                ))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .rounded(px(12.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border)
                .overflow_hidden()
                .when(rows.is_empty(), |d| {
                    d.child(div().p(px(16.)).text_color(c.muted).child(t(cx, "local-props-no-match")))
                })
                .children(rows),
        )
        .into_any_element()
}

fn live_tag(cx: &App) -> Div {
    let c = colors(cx);
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(20.))
        .px(px(6.))
        .rounded(px(4.))
        .bg(c.accent_soft)
        .text_color(c.accent)
        .text_size(px(11.))
        .child(icon(IconName::Zap, 11., c.accent))
        .child(t(cx, "local-props-live"))
}

#[allow(clippy::too_many_arguments)]
fn form_row(
    st: &Entity<PropsState>,
    server: &LocalServerHandle,
    form: &PropForm,
    game: &str,
    key: &'static str,
    last: bool,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let Some(def) = schema::lookup(key, game) else { return div().into_any_element() };
    let value = form.value(key, game);
    let modified = form.is_modified(key);
    let issue = form.issue(key, game);
    let live = live_command(key, &value).is_some();
    let control = control(st, server, form, key, def.ty, &value, window, cx);
    let label_col = div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .w(px(330.))
        .flex_none()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().font_weight(FontWeight::MEDIUM).child(key_label(key, cx)))
                .when(live, |d| d.child(live_tag(cx))),
        )
        .child(div().text_size(px(11.)).text_color(c.subtle).child(key))
        .when_some(description(key, game, cx), |d, s| d.child(div().text_size(px(12.)).text_color(c.muted).child(s)));
    let danger_online = key == "online-mode" && value == "false";
    let marked = modified || issue.is_some();
    div()
        .flex()
        .items_start()
        .gap(px(22.))
        .pr(px(16.))
        .py(px(14.))
        .when(!last, |d| d.border_b_1().border_color(c.border))
        .when(marked, |d| d.bg(c.surface2))
        .child(
            div()
                .flex_none()
                .w(px(2.))
                .h(px(20.))
                .rounded(px(1.))
                .bg(if issue.is_some() { c.danger } else { c.accent })
                .when(!marked, |d| d.opacity(0.)),
        )
        .child(label_col)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(6.))
                .child(control)
                .when_some(issue, |d, i| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(c.danger)
                            .child(icon(IconName::CircleAlert, 13., c.danger))
                            .child(issue_text(&i, cx)),
                    )
                })
                .when(danger_online, |d| d.child(online_mode_banner(cx))),
        )
        .into_any_element()
}

fn online_mode_banner(cx: &App) -> AnyElement {
    let c = colors(cx);
    div()
        .flex()
        .items_start()
        .gap(px(10.))
        .p(px(12.))
        .rounded(px(10.))
        .bg(c.danger_soft)
        .border_1()
        .border_color(c.danger.opacity(0.6))
        .child(icon(IconName::CircleX, 16., c.danger))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-props-offline-title")))
                .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "local-props-offline-body"))),
        )
        .into_any_element()
}

fn rcon_offer(server: &LocalServerHandle, form: &PropForm, game: &str, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let port: u16 = form.value("rcon.port", game).trim().parse().unwrap_or(25575);
    let name = server.name(cx);
    div()
        .m(px(12.))
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(10.))
        .bg(c.accent_soft)
        .border_1()
        .border_color(c.accent.opacity(0.5))
        .child(icon(IconName::Plug, 16., c.accent))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t(cx, "local-props-rcon-title")))
                .child(div().text_size(px(12.)).text_color(c.muted).child(ta(
                    cx,
                    "local-props-rcon-body",
                    crate::args![("name", name), ("port", port.to_string())],
                ))),
        )
        .child(btn(
            "local-props-rcon-add",
            ButtonKind::Secondary,
            Some(IconName::Plus),
            t(cx, "local-props-rcon-add"),
            cx,
            move |app, window, cx| crate::ui::server_hub::open_add_rcon(app, "localhost", port, window, cx),
        ))
        .into_any_element()
}

fn enum_label(key: &str, value: &str, cx: &App) -> SharedString {
    let id = format!("local-props-{key}-{}", value.replace([':', '_'], "-"));
    let s = t(cx, &id);
    if s.as_ref() == id { value.to_owned().into() } else { s }
}

#[allow(clippy::too_many_arguments)]
fn control(
    st: &Entity<PropsState>,
    server: &LocalServerHandle,
    form: &PropForm,
    key: &'static str,
    ty: PropertyType,
    value: &str,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    match (key, ty) {
        ("motd", _) => super::motd::motd_row(st, server, value, cx),
        (_, PropertyType::Bool) => {
            let on = value == "true";
            let st2 = st.clone();
            let modified = form.is_modified(key);
            let mut row = div().flex().items_center().gap(px(10.)).child(
                Switch::new(SharedString::from(format!("local-prop-{key}"))).checked(on).on_click(move |v, _, cx| {
                    let v = if *v { "true" } else { "false" };
                    st2.update(cx, |s, cx| s.set(key, v, cx));
                }),
            );
            if key == "online-mode" && !on {
                row = row
                    .child(div().text_color(c.danger).font_weight(FontWeight::MEDIUM).child(t(cx, "local-props-off")));
            }
            if modified {
                row = row.child(pill(t(cx, "local-props-unsaved"), c.accent, c.accent_soft));
            }
            if key == "enable-query" {
                let port = st.update(cx, |s, cx| s.input("query.port", false, window, cx));
                row = row
                    .child(div().w(px(120.)).child(Input::new(&port).disabled(!on)))
                    .child(div().text_size(px(12.)).text_color(c.subtle).child("query.port"));
            }
            row.into_any_element()
        }
        ("max-players" | "view-distance" | "simulation-distance", PropertyType::Int { min, max }) => {
            let n: i64 = value.trim().parse().unwrap_or(0);
            let st2 = st.clone();
            let (lo, hi) = (min, max.min(1_000_000));
            div()
                .flex()
                .child(stepper(stepper_id(key), n.to_string().into(), cx, move |_, delta, _, cx| {
                    let next = (n + i64::from(delta)).clamp(lo, hi);
                    st2.update(cx, |s, cx| s.set(key, &next.to_string(), cx));
                }))
                .into_any_element()
        }
        (_, PropertyType::Enum(values)) if values.len() <= 4 => {
            let options: Vec<(SharedString, bool, bool)> =
                values.iter().map(|v| (enum_label(key, v, cx), *v == value, true)).collect();
            let st2 = st.clone();
            div()
                .flex()
                .child(segmented(
                    SharedString::from(format!("local-prop-seg-{key}")),
                    options,
                    false,
                    cx,
                    move |_, i, _, cx| {
                        if let Some(v) = values.get(i) {
                            st2.update(cx, |s, cx| s.set(key, v, cx));
                        }
                    },
                ))
                .into_any_element()
        }
        ("difficulty" | "gamemode", PropertyType::Int { .. }) => {
            // Before 1.14 the file stores the number; show the names anyway.
            let names: &[&str] = if key == "difficulty" {
                &["peaceful", "easy", "normal", "hard"]
            } else {
                &["survival", "creative", "adventure", "spectator"]
            };
            let cur: usize = value.trim().parse().unwrap_or(0);
            let options: Vec<(SharedString, bool, bool)> =
                names.iter().enumerate().map(|(i, v)| (enum_label(key, v, cx), i == cur, true)).collect();
            let st2 = st.clone();
            div()
                .flex()
                .child(segmented(
                    SharedString::from(format!("local-prop-seg-{key}")),
                    options,
                    false,
                    cx,
                    move |_, i, _, cx| {
                        st2.update(cx, |s, cx| s.set(key, &i.to_string(), cx));
                    },
                ))
                .into_any_element()
        }
        (_, PropertyType::Enum(values)) => {
            let open = st.read(cx).open_dropdown == Some(key);
            let st_t = st.clone();
            let st_p = st.clone();
            let trigger = crate::ui::kit::dropdown_trigger(
                SharedString::from(format!("local-prop-dd-{key}")),
                None,
                enum_label(key, value, cx),
                open,
                cx,
                move |_, _, cx| {
                    st_t.update(cx, |s, cx| {
                        s.open_dropdown = if s.open_dropdown == Some(key) { None } else { Some(key) };
                        cx.notify();
                    })
                },
            );
            let items: Vec<(SharedString, bool)> =
                values.iter().map(|v| (enum_label(key, v, cx), *v == value)).collect();
            div()
                .relative()
                .child(trigger)
                .when(open, |d| {
                    d.child(crate::ui::kit::float(crate::ui::kit::dropdown_menu(
                        format!("local-prop-dd-{key}"),
                        items,
                        cx,
                        move |_, i, _, cx| {
                            if let Some(v) = values.get(i) {
                                st_p.update(cx, |s, cx| {
                                    s.open_dropdown = None;
                                    s.set(key, v, cx);
                                });
                            }
                        },
                    )))
                })
                .into_any_element()
        }
        (_, PropertyType::Secret) => {
            let show = st.read(cx).show_secret;
            let input = st.update(cx, |s, cx| s.input(key, true, window, cx));
            input.update(cx, |i, cx| i.set_masked(!show, window, cx));
            let st_eye = st.clone();
            let st_gen = st.clone();
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div().flex_1().child(
                        Input::new(&input).suffix(
                            div()
                                .id("local-props-eye")
                                .cursor_pointer()
                                .child(icon(if show { IconName::EyeOff } else { IconName::Eye }, 14., c.muted))
                                .on_click(move |_, _, cx| {
                                    st_eye.update(cx, |s, cx| {
                                        s.show_secret = !s.show_secret;
                                        cx.notify();
                                    })
                                }),
                        ),
                    ),
                )
                .child(btn(
                    "local-props-gen-password",
                    ButtonKind::Secondary,
                    Some(IconName::KeyRound),
                    t(cx, "local-props-generate"),
                    cx,
                    move |_, _, cx| {
                        let pw = generate_password();
                        st_gen.update(cx, |s, cx| s.set(key, &pw, cx));
                    },
                ))
                .into_any_element()
        }
        _ => {
            let input = st.update(cx, |s, cx| s.input(key, false, window, cx));
            let width = match ty {
                PropertyType::Int { .. } => Some(160.),
                _ => None,
            };
            let mut inp = Input::new(&input);
            if key == "spawn-protection" {
                inp = inp.suffix(div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "local-props-unit-blocks")));
            }
            div().when_some(width, |d, w| d.w(px(w))).child(inp).into_any_element()
        }
    }
}

fn stepper_id(key: &str) -> &'static str {
    match key {
        "max-players" => "local-props-step-max-players",
        "view-distance" => "local-props-step-view-distance",
        _ => "local-props-step-simulation-distance",
    }
}

fn unsaved_bar(
    st: &Entity<PropsState>,
    server: &LocalServerHandle,
    form: &PropForm,
    game: &str,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let changed = form.changed_keys();
    if changed.is_empty() {
        return div().into_any_element();
    }
    let issues = form.blocking_issues(game);
    let saving = st.read(cx).saving;
    let detail: SharedString = match issues.first() {
        Some((k, _)) => ta(
            cx,
            "local-props-errors",
            crate::args![
                ("count", issues.len() as i64),
                ("section", t(cx, section_of(k).label_id()).to_string()),
                ("key", k.clone())
            ],
        ),
        None => t(cx, "local-props-after-restart"),
    };
    let st_discard = st.clone();
    let st_save = st.clone();
    let server2 = server.clone();
    let can_save = issues.is_empty() && !saving;
    let save_btn = if can_save {
        btn(
            "local-props-save",
            ButtonKind::Primary,
            Some(IconName::Save),
            t(cx, "local-props-save"),
            cx,
            move |_, _, cx| save(&server2, &st_save, cx),
        )
        .child(keycap("Ctrl S", &c))
        .into_any_element()
    } else {
        crate::ui::server_hub::btn_disabled("local-props-save-off", Some(IconName::Save), t(cx, "local-props-save"), cx)
            .child(keycap("Ctrl S", &c))
            .into_any_element()
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.))
        .h(px(56.))
        .px(px(28.))
        .border_t_1()
        .border_color(c.border)
        .bg(c.surface)
        .child(crate::ui::server_hub::dot(c.accent))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(ta(
            cx,
            "local-props-unsaved-count",
            crate::args![("count", changed.len() as i64)],
        )))
        .child(
            div()
                .text_size(px(12.))
                .text_color(if issues.is_empty() { c.subtle } else { c.danger })
                .child(SharedString::from(format!("· {detail}"))),
        )
        .child(div().flex_1())
        .child(btn(
            "local-props-discard",
            ButtonKind::Ghost,
            None,
            t(cx, "local-props-discard"),
            cx,
            move |_, _, cx| {
                st_discard.update(cx, |s, cx| {
                    if let Some(f) = s.form.as_mut() {
                        f.discard();
                    }
                    cx.notify();
                })
            },
        ))
        .child(save_btn)
        .into_any_element()
}

fn advanced(
    st: &Entity<PropsState>,
    form: &PropForm,
    game: &str,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let all = advanced_rows(form, game);
    let (filter, query_in, adding, new_key, new_value) = {
        let s = st.read(cx);
        (s.adv_filter, s.adv_query.clone(), s.adding, s.new_key.clone(), s.new_value.clone())
    };
    let query = query_in.read(cx).value().to_string();
    let rows = filter_rows(&all, filter, &query);
    let modified = all.iter().filter(|r| r.modified).count();
    let unknown = all.iter().filter(|r| r.unknown).count();
    let st_f = st.clone();
    let filters = segmented(
        "local-props-adv-filter",
        vec![
            (t(cx, "local-props-filter-all"), filter == AdvFilter::All, true),
            (
                ta(cx, "local-props-filter-modified", crate::args![("count", modified as i64)]),
                filter == AdvFilter::Modified,
                true,
            ),
            (
                ta(cx, "local-props-filter-unknown", crate::args![("count", unknown as i64)]),
                filter == AdvFilter::Unknown,
                true,
            ),
        ],
        false,
        cx,
        move |_, i, _, cx| {
            st_f.update(cx, |s, cx| {
                s.adv_filter = [AdvFilter::All, AdvFilter::Modified, AdvFilter::Unknown][i.min(2)];
                cx.notify();
            })
        },
    );
    let st_add = st.clone();
    let header = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .w(px(260.))
                .child(Input::new(&query_in).prefix(icon(IconName::Search, 14., c.muted)).suffix(keycap("Ctrl F", &c))),
        )
        .child(filters)
        .child(div().flex_1())
        .child(btn(
            "local-props-add-key",
            ButtonKind::Secondary,
            Some(IconName::Plus),
            t(cx, "local-props-add-key"),
            cx,
            move |_, _, cx| {
                st_add.update(cx, |s, cx| {
                    s.adding = !s.adding;
                    cx.notify();
                })
            },
        ));
    let mut list: Vec<AnyElement> = vec![
        div()
            .flex()
            .items_center()
            .h(px(32.))
            .px(px(16.))
            .border_b_1()
            .border_color(c.border)
            .child(div().w(px(280.)).child(col_head(t(cx, "local-props-col-key"), &c)))
            .child(div().w(px(296.)).child(col_head(t(cx, "local-props-col-value"), &c)))
            .child(div().flex_1().child(col_head(t(cx, "local-props-col-default"), &c)))
            .into_any_element(),
    ];
    if adding {
        let key = new_key.read(cx).value().to_string();
        let ok = valid_new_key(form, &key);
        let st_ok = st.clone();
        let (nk, nv) = (new_key.clone(), new_value.clone());
        list.push(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(16.))
                .py(px(8.))
                .border_b_1()
                .border_color(c.border)
                .bg(c.surface2)
                .child(div().w(px(270.)).child(Input::new(&new_key)))
                .child(div().w(px(286.)).child(Input::new(&new_value)))
                .child(div().flex_1())
                .child(if ok {
                    btn(
                        "local-props-add-ok",
                        ButtonKind::Primary,
                        Some(IconName::Check),
                        t(cx, "local-props-add"),
                        cx,
                        move |_, window, cx| {
                            let k = nk.read(cx).value().trim().to_owned();
                            let v = nv.read(cx).value().to_string();
                            st_ok.update(cx, |s, cx| {
                                s.set(&k, &v, cx);
                                s.adding = false;
                            });
                            nk.update(cx, |i, cx| i.set_value("", window, cx));
                            nv.update(cx, |i, cx| i.set_value("", window, cx));
                        },
                    )
                    .into_any_element()
                } else {
                    crate::ui::server_hub::btn_disabled(
                        "local-props-add-off",
                        Some(IconName::Check),
                        t(cx, "local-props-add"),
                        cx,
                    )
                    .into_any_element()
                })
                .into_any_element(),
        );
    }
    let n = rows.len();
    for (i, r) in rows.into_iter().enumerate() {
        list.push(adv_row(st, game, &r, i, i + 1 == n, window, cx));
    }
    if n == 0 {
        list.push(div().p(px(16.)).text_color(c.muted).child(t(cx, "local-props-no-match")).into_any_element());
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(IconName::List, 15., c.muted))
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t(cx, "local-props-section-advanced")),
                )
                .child(div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "local-props-adv-desc"))),
        )
        .child(header)
        .child(
            div()
                .id("local-props-adv-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .mb(px(16.))
                .rounded(px(12.))
                .bg(c.surface)
                .border_1()
                .border_color(c.border)
                .overflow_y_scroll()
                .children(list),
        )
        .into_any_element()
}

fn adv_row(
    st: &Entity<PropsState>,
    game: &str,
    r: &AdvRow,
    i: usize,
    last: bool,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let def = schema::lookup(&r.key, game);
    let key = r.key.clone();
    let issue = def.and_then(|d| d.validate(&r.value).err());
    let value_el: AnyElement = match def.map(|d| d.ty) {
        Some(PropertyType::Bool) => {
            let st2 = st.clone();
            let k = key.clone();
            div()
                .flex()
                .child(segmented(
                    SharedString::from(format!("local-adv-bool-{i}")),
                    vec![("true".into(), r.value == "true", true), ("false".into(), r.value == "false", true)],
                    false,
                    cx,
                    move |_, idx, _, cx| {
                        let v = if idx == 0 { "true" } else { "false" };
                        st2.update(cx, |s, cx| s.set(&k, v, cx));
                    },
                ))
                .into_any_element()
        }
        Some(PropertyType::Motd) => div()
            .w(px(280.))
            .truncate()
            .text_size(px(12.))
            .text_color(c.muted)
            .child(SharedString::from(r.value.replace('\n', "\\n")))
            .into_any_element(),
        ty => {
            let masked = matches!(ty, Some(PropertyType::Secret));
            let input = st.update(cx, |s, cx| s.input(&key, masked, window, cx));
            div().w(px(280.)).child(Input::new(&input)).into_any_element()
        }
    };
    let st_rev = st.clone();
    let k_rev = key.clone();
    let default_text = r.default.map(|d| if d.is_empty() { "\"\"" } else { d }).unwrap_or("—").to_owned();
    div()
        .id(("local-adv-row", i))
        .flex()
        .items_center()
        .min_h(px(44.))
        .px(px(16.))
        .py(px(6.))
        .when(!last, |d| d.border_b_1().border_color(c.border))
        .when(r.modified, |d| d.bg(c.surface2))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .w(px(280.))
                .min_w_0()
                .when(r.modified, |d| d.child(crate::ui::server_hub::dot(c.accent)))
                .when(r.unknown, |d| d.child(icon(IconName::Puzzle, 13., c.warning)))
                .child(
                    div()
                        .truncate()
                        .text_color(if r.in_file { c.text } else { c.muted })
                        .child(SharedString::from(r.key.clone())),
                ),
        )
        .child(div().flex().flex_col().gap(px(2.)).w(px(296.)).child(value_el).when_some(issue, |d, iss| {
            d.child(div().text_size(px(11.)).text_color(c.danger).child(issue_text(&iss, cx)))
        }))
        .child(div().flex_1().text_size(px(12.)).text_color(c.subtle).child(SharedString::from(default_text)))
        .when(r.unknown && !r.modified, |d| d.child(pill(t(cx, "local-props-unknown-kept"), c.warning, c.warning_soft)))
        .when(r.modified, |d| {
            d.child(pill(t(cx, "local-props-modified"), c.accent, c.accent_soft)).child(div().ml(px(8.)).child(
                crate::ui::server_hub::icon_btn(
                    ("local-adv-revert", i),
                    IconName::Undo2,
                    t(cx, "local-props-revert"),
                    cx,
                    move |_, _, cx| {
                        st_rev.update(cx, |s, cx| {
                            if let Some(f) = s.form.as_mut() {
                                f.revert(&k_rev);
                            }
                            cx.notify();
                        })
                    },
                ),
            ))
        })
        .into_any_element()
}

/// The server icon (64×64 PNG) or a tile.
pub fn server_icon_el(icon_img: Option<Arc<Image>>, size: f32, cx: &App) -> AnyElement {
    let c = colors(cx);
    match icon_img {
        Some(i) => div()
            .flex_none()
            .size(px(size))
            .rounded(px(6.))
            .overflow_hidden()
            .child(img(i).size(px(size)))
            .into_any_element(),
        None => crate::ui::server_hub::tile(IconName::TreePine, size, c.accent_fg, c.success).into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: &str = "1.21.4";

    fn form(text: &str) -> PropForm {
        PropForm::new(Properties::parse(text))
    }

    #[test]
    fn diffing_tracks_edits_and_reverts() {
        let mut f = form("#comment\npvp=true\nmax-players=20\nmy-plugin.key=x\n");
        assert!(!f.is_dirty());
        f.set("pvp", "false");
        f.set("view-distance", "12");
        assert_eq!(f.changed_keys(), vec!["pvp".to_owned(), "view-distance".to_owned()]);
        f.set("pvp", "true");
        assert_eq!(f.changed_keys(), vec!["view-distance".to_owned()]);
        f.revert("view-distance");
        assert!(!f.is_dirty());
        assert!(!f.current.contains("view-distance"), "a key the file did not have is removed again");
        f.set("max-players", "8");
        f.discard();
        assert!(!f.is_dirty());
        // Comments and unknown keys survive.
        f.set("pvp", "false");
        let text = f.current.to_string();
        assert!(text.starts_with("#comment\n"));
        assert!(text.contains("my-plugin.key=x"));
        f.mark_saved();
        assert!(!f.is_dirty());
    }

    #[test]
    fn values_fall_back_to_schema_defaults() {
        let f = form("pvp=false\n");
        assert_eq!(f.value("pvp", G), "false");
        assert_eq!(f.value("max-players", G), "20");
        assert_eq!(f.value("difficulty", "1.12.2"), "1");
        assert_eq!(f.value("nope", G), "");
    }

    #[test]
    fn validation_blocks_only_edited_keys() {
        let mut f = form("server-port=99999\n");
        // Pre-existing invalid value: shown, but does not block saving other edits.
        assert!(f.issue("server-port", G).is_some());
        f.set("pvp", "false");
        assert!(f.can_save(G));
        f.set("spawn-protection", "-4");
        let issues = f.blocking_issues(G);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].0, "spawn-protection");
        assert!(!f.can_save(G));
        assert_eq!(section_of("spawn-protection"), Section::World);
        f.set("spawn-protection", "0");
        assert!(f.can_save(G));
        // Keys of other versions never block.
        let mut old = form("");
        old.set("simulation-distance", "8");
        assert!(old.can_save("1.16.5"));
    }

    #[test]
    fn live_commands_and_restart_plan() {
        assert_eq!(live_command("difficulty", "hard"), Some("difficulty hard".into()));
        assert_eq!(live_command("difficulty", "2"), Some("difficulty normal".into()));
        assert_eq!(live_command("white-list", "true"), Some("whitelist on".into()));
        assert_eq!(live_command("gamemode", "creative"), Some("defaultgamemode creative".into()));
        assert_eq!(live_command("max-players", "5"), None);
        assert_eq!(live_command("difficulty", "insane"), None);
        let mut f = form("difficulty=easy\nmax-players=20\n");
        f.set("difficulty", "hard");
        f.set("max-players", "10");
        assert_eq!(f.save_plan(false), (vec![], vec![]));
        assert_eq!(f.save_plan(true), (vec!["difficulty hard".to_owned()], vec!["max-players".to_owned()]));
    }

    #[test]
    fn advanced_rows_and_filters() {
        let mut f = form("pvp=true\nhermes-backup.tag=diario\n");
        f.set("enable-command-block", "true");
        let rows = advanced_rows(&f, G);
        assert!(rows.windows(2).all(|w| w[0].key < w[1].key), "sorted by key");
        let unknown: Vec<_> = rows.iter().filter(|r| r.unknown).map(|r| r.key.as_str()).collect();
        assert_eq!(unknown, vec!["hermes-backup.tag"]);
        let ecb = rows.iter().find(|r| r.key == "enable-command-block").unwrap();
        assert!(ecb.modified && ecb.in_file);
        assert_eq!(ecb.default, Some("false"));
        let missing = rows.iter().find(|r| r.key == "max-players").unwrap();
        assert!(!missing.in_file && !missing.modified);
        assert_eq!(missing.value, "20");
        assert_eq!(filter_rows(&rows, AdvFilter::Modified, "").len(), 1);
        assert_eq!(filter_rows(&rows, AdvFilter::Unknown, "").len(), 1);
        assert_eq!(filter_rows(&rows, AdvFilter::All, "BACKUP").len(), 1);
        assert!(filter_rows(&rows, AdvFilter::Unknown, "pvp").is_empty());
    }

    #[test]
    fn new_keys_and_sections() {
        let f = form("pvp=true\n");
        assert!(valid_new_key(&f, "my.key"));
        assert!(!valid_new_key(&f, "pvp"));
        assert!(!valid_new_key(&f, "a b"));
        assert!(!valid_new_key(&f, "a=b"));
        assert!(!valid_new_key(&f, "  "));
        assert_eq!(Section::World.visible_keys("1.17.1").len(), 6, "no simulation-distance before 1.18");
        assert_eq!(Section::World.visible_keys(G).len(), 7);
        assert_eq!(section_of("motd"), Section::General);
        assert_eq!(section_of("rcon.port"), Section::Network);
        assert_eq!(section_of("sync-chunk-writes"), Section::Advanced);
        let pw = generate_password();
        assert_eq!(pw.len(), 20);
        assert!(pw.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn mock_file_is_valid() {
        let f = PropForm::new(mock_properties());
        assert!(schema::validate_all(&f.current, G).is_empty(), "{:?}", schema::validate_all(&f.current, G));
        assert!(f.current.get("motd").is_some_and(|m| m.contains('§') && m.contains('\n')));
    }
}
