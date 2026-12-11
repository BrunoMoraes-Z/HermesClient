//! Accounts & skins (prototype frames "Contas e skins" and "Adicionar conta Microsoft"): account
//! list (Microsoft/offline, active, status, remove), Microsoft login modal (system browser with the
//! loopback flow plus a device code + QR alternative, steps Browser → Xbox Live → Minecraft →
//! Profile), offline account creation with name validation, 3D skin viewer (drag to rotate, idle
//! animation, classic/slim, second layer, cape), local skin library (`<data>/skins`), upload/apply and
//! cape selection with the real cape textures.
//!
//! Accounts keep the user's order (drag a row, Alt+↑/↓ or the row's context menu). Library skins can
//! be multi-selected (Ctrl+click toggles, Shift+click selects a range) and removed (context menu or
//! Delete) after a confirmation; the files go to the launcher trash.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, ClipboardItem, Context, ElementId, Entity, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, div, px,
};
use hermes_auth::{
    AccountInfo, AccountManager, AccountStatus, AuthError, Cape, LoginStep, MinecraftProfile, Skin, SkinUrlError,
    SkinVariant, TextureKind, TextureState,
};
use hermes_core::jobs::{ErrorAction, UserFacingError};
use hermes_core::{AccountKind, Locale, Localize as _};
use tokio_util::sync::CancellationToken;

use crate::app::HermesApp;
use crate::i18n::{I18n, t, ta};
use crate::services::{AppModels, Services};
use crate::theme::colors;
use crate::ui::kit::{Tone, activatable, banner, modal, pill, segmented};
use crate::ui::menu::MenuEntry;
use crate::ui::qr::{QrMatrix, qr_view};
use crate::ui::skin_art::MOCK_CAPES;
use crate::ui::skin_store::{self, MOCK_CAPE_PREFIX, MOCK_SKIN_PREFIX};
use crate::ui::skin_view::{SkinPreview, SkinTexture, account_head, cape_thumbnail, skin_thumbnail};
use crate::ui::widgets::{ButtonKind, button, icon, icon_button, section_label, spinner};

/// A skin in the local library.
#[derive(Clone)]
struct LibrarySkin {
    name: String,
    /// File in the skins folder (`None` in mock mode).
    path: Option<PathBuf>,
    png: Option<Arc<Vec<u8>>>,
    texture: Arc<SkinTexture>,
    slim: bool,
}

/// Microsoft login flow state.
struct LoginFlow {
    step: LoginStep,
    browser_url: Option<String>,
    device: Option<(String, String)>,
    qr: Option<Arc<QrMatrix>>,
    expires_at: Option<std::time::Instant>,
    error: Option<UserFacingError>,
    cancel: CancellationToken,
    _tasks: Vec<Task<()>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Modal {
    None,
    Microsoft,
    Offline,
    ConfirmRemove,
    ConfirmRemoveSkins,
    /// "Import skin from URL".
    ImportUrl,
}

/// Why the last "import from URL" failed, as shown in the modal.
struct ImportFailure {
    /// The site refused (login wall, captcha, bot protection): offers "Open in browser".
    blocked: bool,
    /// A web page came back instead of an image (a warning, not an error).
    web_page: bool,
    message: SharedString,
}

/// A running "import from URL" download.
struct ImportJob {
    cancel: CancellationToken,
    started: std::time::Instant,
}

/// An account row being dragged to a new position.
struct DraggedAccount {
    index: usize,
    name: SharedString,
}

struct AccountDragPreview(SharedString);

impl Render for AccountDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        div()
            .px(px(12.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(c.surface2)
            .border_1()
            .border_color(c.accent)
            .child(self.0.clone())
    }
}

pub struct AccountsState {
    /// The app (owner of the context menu).
    app: WeakEntity<HermesApp>,
    selected: Option<String>,
    modal: Modal,
    login: Option<LoginFlow>,
    offline_name: Entity<InputState>,
    offline_error: Option<SharedString>,
    remove_target: Option<String>,
    profiles: HashMap<String, Arc<MinecraftProfile>>,
    profile_errors: HashMap<String, SharedString>,
    library: Vec<LibrarySkin>,
    picked_skin: Option<usize>,
    /// Library skins selected for bulk actions (indices into `library`).
    skin_selection: BTreeSet<usize>,
    /// Where the next Shift+click range starts.
    skin_anchor: Option<usize>,
    /// Skins the "remove skins" confirmation is about.
    skins_to_remove: Vec<LibrarySkin>,
    picked_cape: Option<Option<String>>,
    slim: Option<bool>,
    preview: Entity<SkinPreview>,
    overlay: bool,
    show_cape: bool,
    applying: bool,
    apply_error: Option<SharedString>,
    placeholder: Option<Locale>,
    import_url: Entity<InputState>,
    import_name: Entity<InputState>,
    import_job: Option<ImportJob>,
    import_error: Option<ImportFailure>,
    /// Library file to pick once the library reloads (a skin just imported).
    pending_pick: Option<PathBuf>,
    /// Clear the import inputs the next time the modal opens.
    import_reset: bool,
    _subs: Vec<Subscription>,
}

/// Title id of the "client ID not approved by Mojang yet" error (the modal adds an offline action).
const NOT_APPROVED_TITLE: &str = "accounts-login-not-approved-title";
/// Minecraft Help article about app registrations (the link Mojang returns with the 403).
const APP_REG_INFO_URL: &str = "https://aka.ms/AppRegInfo";

/// Login error for the modal. "App not approved" (HTTP 403 from `login_with_xbox` after Microsoft
/// and Xbox accepted the account) gets its own explanation: the account is fine, this build's
/// client ID is still waiting for Mojang.
fn login_error(e: &AuthError) -> UserFacingError {
    match e {
        AuthError::AppNotApproved => UserFacingError {
            title: hermes_core::Message::new(NOT_APPROVED_TITLE),
            message: hermes_core::Message::new("accounts-login-not-approved"),
            actions: vec![ErrorAction::OpenUrl(APP_REG_INFO_URL.into())],
            technical: e.to_string(),
        },
        other => other.user_facing(),
    }
}

fn manager(cx: &App) -> Option<Arc<AccountManager>> {
    Services::get(cx).accounts.clone()
}

fn skins_dir(cx: &App) -> PathBuf {
    Services::get(cx).dirs.root.join("skins")
}

impl AccountsState {
    pub fn new(app: WeakEntity<HermesApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let offline_name = cx.new(|cx| InputState::new(window, cx));
        let import_url = cx.new(|cx| InputState::new(window, cx));
        let import_name = cx.new(|cx| InputState::new(window, cx));
        let subs = vec![
            cx.subscribe_in(&import_url, window, |this, _, ev: &InputEvent, w, cx| match ev {
                InputEvent::Change => {
                    this.import_error = None;
                    let raw = this.import_url.read(cx).value().to_string();
                    let hint: SharedString = hermes_auth::parse_skin_url(&raw)
                        .map(|u| hermes_auth::suggested_skin_name(&u))
                        .unwrap_or_default()
                        .into();
                    this.import_name.update(cx, |s, cx| s.set_placeholder(hint, w, cx));
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.start_import(cx),
                _ => {}
            }),
            cx.subscribe_in(&import_name, window, |this, _, ev: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.start_import(cx);
                }
            }),
            cx.subscribe_in(&offline_name, window, |this, _, ev: &InputEvent, w, cx| match ev {
                InputEvent::Change => {
                    this.offline_error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.add_offline(w, cx),
                _ => {}
            }),
            cx.observe(&AppModels::get(cx).accounts, |_, _, cx| cx.notify()),
            cx.observe_global::<I18n>(|_, cx| cx.notify()),
        ];
        let mut this = Self {
            app,
            selected: None,
            modal: Modal::None,
            login: None,
            offline_name,
            offline_error: None,
            remove_target: None,
            profiles: HashMap::new(),
            profile_errors: HashMap::new(),
            library: Vec::new(),
            picked_skin: None,
            skin_selection: BTreeSet::new(),
            skin_anchor: None,
            skins_to_remove: Vec::new(),
            picked_cape: None,
            slim: None,
            preview: cx.new(|_| SkinPreview::new(Arc::new(SkinTexture::fallback()))),
            overlay: true,
            show_cape: true,
            applying: false,
            apply_error: None,
            placeholder: None,
            import_url,
            import_name,
            import_job: None,
            import_error: None,
            pending_pick: None,
            import_reset: false,
            _subs: subs,
        };
        this.load_library(cx);
        if Self::mock(cx) && std::env::var_os("HERMES_MOCK_LOGIN").is_some() {
            this.start_microsoft(cx);
        }
        this
    }

    fn mock(cx: &App) -> bool {
        Services::get(cx).mock
    }

    fn accounts(cx: &App) -> (Vec<AccountInfo>, Option<String>, bool) {
        let s = AppModels::get(cx).accounts.read(cx);
        (s.accounts.clone(), s.default.clone(), s.microsoft_available)
    }

    fn current(&self, cx: &App) -> Option<AccountInfo> {
        let (accounts, default, _) = Self::accounts(cx);
        let id = self.selected.clone().or(default)?;
        accounts.into_iter().find(|a| a.id == id)
    }

    fn select(&mut self, id: String, cx: &mut Context<Self>) {
        self.selected = Some(id.clone());
        self.picked_cape = None;
        self.picked_skin = None;
        self.slim = None;
        self.apply_error = None;
        AppModels::get(cx).accounts.update(cx, |s, cx| s.set_default(&id, cx));
        cx.notify();
    }

    fn load_profile(&mut self, acc: &AccountInfo, cx: &mut Context<Self>) {
        if acc.kind == AccountKind::Microsoft && Self::mock(cx) && !self.profiles.contains_key(&acc.id) {
            self.profiles.insert(acc.id.clone(), Arc::new(mock_profile(acc)));
            return;
        }
        if acc.kind != AccountKind::Microsoft
            || Self::mock(cx)
            || self.profiles.contains_key(&acc.id)
            || self.profile_errors.contains_key(&acc.id)
        {
            return;
        }
        let Some(m) = manager(cx) else { return };
        self.profile_errors.insert(acc.id.clone(), SharedString::default());
        let id = acc.id.clone();
        let task = crate::rt::spawn(cx, async move { m.profile(&id).await });
        let id = acc.id.clone();
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(Ok(p)) => {
                        this.profile_errors.remove(&id);
                        this.profiles.insert(id, Arc::new(p));
                    }
                    Ok(Err(e)) => {
                        let msg = cx.global::<I18n>().message(&e.message());
                        this.profile_errors.insert(id, msg.into());
                    }
                    Err(e) => {
                        this.profile_errors.insert(id, e.to_string().into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The skin shown for an account and whether it is slim: its active skin when it has one
    /// (Microsoft), else the default Steve/Alex-like skin derived from the UUID.
    fn account_skin(&self, acc: &AccountInfo, cx: &mut Context<Self>) -> (Arc<SkinTexture>, Option<bool>) {
        let url = if acc.kind == AccountKind::Microsoft {
            self.profiles
                .get(&acc.id)
                .and_then(|p| p.active_skin().map(|s| s.url.clone()))
                .or_else(|| acc.skin_url.clone())
        } else {
            None
        };
        if let Some(skin) = url.and_then(|u| skin_store::skin(&u, cx)) {
            return (skin, None);
        }
        if acc.kind != AccountKind::Microsoft {
            // Offline accounts always show Mojang's classic Steve.
            return (crate::ui::skin_view::steve_skin(cx), Some(false));
        }
        let (skin, slim) = SkinTexture::default_for(acc.profile.uuid);
        (skin, Some(slim))
    }

    // ------------------------------------------------------------------ skin library

    fn load_library(&mut self, cx: &mut Context<Self>) {
        if Self::mock(cx) {
            let colors = [
                ("Current", [0x2A, 0xA5, 0xA0, 255]),
                ("Knight", [0x8A, 0x92, 0x9C, 255]),
                ("Astronaut", [0xE8, 0xE8, 0xE8, 255]),
                ("Ninja", [0x2B, 0x2F, 0x36, 255]),
                ("Creator", [0x3D, 0xBE, 0x7E, 255]),
                ("Summer", [0xF2, 0xC2, 0x3D, 255]),
            ];
            self.library = colors
                .into_iter()
                .map(|(n, c)| LibrarySkin {
                    name: n.into(),
                    path: None,
                    png: None,
                    texture: Arc::new(if n == "Current" {
                        SkinTexture::from_skin_texture(&crate::ui::skin_art::courier_skin())
                            .unwrap_or_else(SkinTexture::fallback)
                    } else {
                        SkinTexture::fallback_with(c)
                    }),
                    slim: false,
                })
                .collect();
            return;
        }
        let dir = skins_dir(cx);
        let task = crate::rt::spawn_blocking(cx, move || {
            let mut out = Vec::new();
            let Ok(rd) = std::fs::read_dir(&dir) else { return out };
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_none_or(|x| !x.eq_ignore_ascii_case("png")) {
                    continue;
                }
                if e.metadata().is_ok_and(|m| m.len() as usize > hermes_auth::MAX_SKIN_BYTES * 4) {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&p) else { continue };
                let Some(tex) = SkinTexture::decode(&bytes) else { continue };
                let slim = hermes_auth::validate_skin_png(&bytes)
                    .ok()
                    .and_then(|c| c.suggested_variant)
                    .is_some_and(|v| v == SkinVariant::Slim);
                let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                out.push(LibrarySkin { name, path: Some(p), png: Some(Arc::new(bytes)), texture: Arc::new(tex), slim });
            }
            out.sort_by_key(|s| s.name.to_lowercase());
            out
        });
        cx.spawn(async move |this, cx| {
            if let Ok(lib) = task.await {
                let _ = this.update(cx, |this, cx| this.set_library(lib, cx));
            }
        })
        .detach();
    }

    /// Replaces the library, keeping the picked skin, the selection and the range anchor on the same
    /// files (a reload can shift indices; removed files drop out).
    fn set_library(&mut self, lib: Vec<LibrarySkin>, cx: &mut Context<Self>) {
        let old: Vec<PathBuf> = self.library.iter().map(library_key).collect();
        let new: Vec<PathBuf> = lib.iter().map(library_key).collect();
        self.picked_skin = remap_index(&old, &new, self.picked_skin);
        self.skin_anchor = remap_index(&old, &new, self.skin_anchor);
        self.skin_selection = self.skin_selection.iter().filter_map(|&i| remap_index(&old, &new, Some(i))).collect();
        if let Some(path) = self.pending_pick.take() {
            self.picked_skin = new.iter().position(|k| *k == path).or(self.picked_skin);
        }
        self.library = lib;
        cx.notify();
    }

    /// Click on library tile `i`. A plain click picks the skin for preview/apply (or unpicks it) and
    /// clears the selection; Ctrl (Cmd on macOS) toggles it in the selection; Shift selects the range
    /// from the anchor.
    fn click_skin(&mut self, i: usize, toggle: bool, range: bool, cx: &mut Context<Self>) {
        if toggle || range {
            // The picked skin counts as selected when a multi-selection starts from it.
            let mut sel = std::mem::take(&mut self.skin_selection);
            if sel.is_empty()
                && let Some(p) = self.picked_skin
            {
                sel.insert(p);
            }
            let anchor = self.skin_anchor.or(self.picked_skin);
            let (sel, anchor) = click_selection(&sel, anchor, i, toggle, range);
            self.skin_selection = sel;
            self.skin_anchor = anchor;
        } else {
            self.picked_skin = if self.picked_skin == Some(i) { None } else { Some(i) };
            self.slim = None;
            self.skin_selection.clear();
            self.skin_anchor = Some(i);
        }
        cx.notify();
    }

    /// Skins a remove action applies to: the selection, else the picked skin.
    fn removal_targets(&self) -> Vec<usize> {
        if self.skin_selection.is_empty() {
            self.picked_skin.into_iter().filter(|&i| i < self.library.len()).collect()
        } else {
            self.skin_selection.iter().copied().filter(|&i| i < self.library.len()).collect()
        }
    }

    /// Opens the confirmation for removing the targeted skins.
    fn ask_remove_skins(&mut self, cx: &mut Context<Self>) {
        let targets: Vec<LibrarySkin> =
            self.removal_targets().into_iter().filter_map(|i| self.library.get(i).cloned()).collect();
        if targets.is_empty() || self.modal != Modal::None {
            return;
        }
        self.skins_to_remove = targets;
        self.modal = Modal::ConfirmRemoveSkins;
        cx.notify();
    }

    /// Right click on tile `i`: selects it unless it is already part of the selection, then opens the
    /// context menu.
    fn skin_menu(&mut self, i: usize, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let in_selection =
            self.skin_selection.contains(&i) || (self.skin_selection.is_empty() && self.picked_skin == Some(i));
        if !in_selection {
            self.skin_selection = BTreeSet::from([i]);
            self.skin_anchor = Some(i);
        }
        let count = self.removal_targets().len();
        let st = cx.entity().downgrade();
        let entries = vec![
            MenuEntry::item(
                IconName::Trash,
                ta(cx, "accounts-skin-remove", crate::args![("count", count as u64)]),
                move |_, _, cx| {
                    let _ = st.update(cx, |s, cx| s.ask_remove_skins(cx));
                },
            )
            .danger(),
        ];
        let position = ev.position;
        let _ = self.app.update(cx, |app, cx| app.open_menu(position, entries, cx));
        cx.notify();
    }

    /// Removes the confirmed skins: their files go to the launcher trash (off the UI thread), then the
    /// library reloads.
    fn remove_skins(&mut self, cx: &mut Context<Self>) {
        let targets = std::mem::take(&mut self.skins_to_remove);
        self.skin_selection.clear();
        self.skin_anchor = None;
        if Self::mock(cx) {
            let gone: Vec<PathBuf> = targets.iter().map(library_key).collect();
            let lib: Vec<LibrarySkin> =
                self.library.iter().filter(|s| !gone.contains(&library_key(s))).cloned().collect();
            self.set_library(lib, cx);
            return;
        }
        let paths: Vec<PathBuf> = targets.into_iter().filter_map(|s| s.path).collect();
        if paths.is_empty() {
            return;
        }
        let total = paths.len();
        let dir = skins_dir(cx);
        let trash = hermes_instance::Trash::for_data(&Services::get(cx).dirs);
        let task = crate::rt::spawn_blocking(cx, move || trash_skin_files(&dir, &trash, &paths));
        cx.spawn(async move |this, cx| {
            let failed = task.await.unwrap_or(total);
            let _ = this.update(cx, |this, cx| {
                if failed > 0 {
                    this.apply_error =
                        Some(ta(cx, "accounts-skin-remove-failed", crate::args![("count", failed as u64)]));
                }
                this.load_library(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Opens the context menu of account row `i`: move up/down and remove.
    fn account_menu(&mut self, i: usize, len: usize, id: String, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let st = cx.entity().downgrade();
        let (up, down) = (id.clone(), id.clone());
        let entries = vec![
            MenuEntry::item(IconName::ArrowUp, t(cx, "accounts-move-up"), move |_, _, cx| {
                AppModels::get(cx).accounts.update(cx, |s, cx| s.move_account(&up, i.saturating_sub(1), cx));
            })
            .disabled(i == 0),
            MenuEntry::item(IconName::ArrowDown, t(cx, "accounts-move-down"), move |_, _, cx| {
                AppModels::get(cx).accounts.update(cx, |s, cx| s.move_account(&down, i + 1, cx));
            })
            .disabled(i + 1 >= len),
            MenuEntry::Separator,
            MenuEntry::item(IconName::Trash, t(cx, "accounts-remove"), move |_, _, cx| {
                let id = id.clone();
                let _ = st.update(cx, |s, cx| {
                    s.remove_target = Some(id);
                    s.modal = Modal::ConfirmRemove;
                    cx.notify();
                });
            })
            .danger(),
        ];
        let position = ev.position;
        let _ = self.app.update(cx, |app, cx| app.open_menu(position, entries, cx));
    }

    fn upload_to_library(&mut self, cx: &mut Context<Self>) {
        if Self::mock(cx) {
            return;
        }
        let title = t(cx, "accounts-skin-dialog-title").to_string();
        let filter = t(cx, "accounts-skin-filter").to_string();
        let dir = skins_dir(cx);
        cx.spawn(async move |this, cx| {
            let Some(f) = rfd::AsyncFileDialog::new().set_title(title).add_filter(filter, &["png"]).pick_file().await
            else {
                return;
            };
            let src = f.path().to_path_buf();
            let r = tokio_free_copy(src, dir);
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(()) => this.load_library(cx),
                    Err(e) => this.apply_error = Some(cx.global::<I18n>().message(&e.message()).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ------------------------------------------------------------------ import from URL

    fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = Modal::ImportUrl;
        self.import_error = None;
        if std::mem::take(&mut self.import_reset) {
            self.import_url.update(cx, |s, cx| s.set_value("", window, cx));
            self.import_name.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.set_placeholder("", window, cx);
            });
        }
        self.import_url.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Downloads, validates and stores the skin at the typed URL; the modal closes and the new
    /// skin is picked when it worked, else the failure is shown in the modal.
    fn start_import(&mut self, cx: &mut Context<Self>) {
        if self.import_job.is_some() {
            return;
        }
        let raw = self.import_url.read(cx).value().trim().to_string();
        if let Err(e) = hermes_auth::parse_skin_url(&raw) {
            self.import_error = Some(import_failure(&e, cx));
            cx.notify();
            return;
        }
        if Self::mock(cx) {
            self.close_modal(cx);
            return;
        }
        let name = self.import_name.read(cx).value().trim().to_string();
        let http = Services::get(cx).http.clone();
        let dir = skins_dir(cx);
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let task = crate::rt::spawn(cx, async move {
            let skin = hermes_auth::download_skin(&http, &raw, &token).await.map_err(ImportError::Url)?;
            let stem = if name.is_empty() { skin.suggested_name.clone() } else { name };
            tokio::task::spawn_blocking(move || store_skin(&dir, &stem, &skin.bytes))
                .await
                .map_err(|_| ImportError::Url(SkinUrlError::Cancelled))?
                .map_err(ImportError::Store)
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.import_job = None;
                match r {
                    Ok(Ok(path)) => {
                        this.pending_pick = Some(path);
                        this.skin_selection.clear();
                        this.load_library(cx);
                        this.close_modal(cx);
                        this.clear_import_inputs(cx);
                    }
                    Ok(Err(ImportError::Url(SkinUrlError::Cancelled))) => {}
                    Ok(Err(ImportError::Url(e))) => this.import_error = Some(import_failure(&e, cx)),
                    Ok(Err(ImportError::Store(e))) => {
                        this.import_error = Some(ImportFailure {
                            blocked: false,
                            web_page: false,
                            message: cx.global::<I18n>().message(&e.message()).into(),
                        })
                    }
                    Err(e) => {
                        this.import_error =
                            Some(ImportFailure { blocked: false, web_page: false, message: e.to_string().into() })
                    }
                }
                cx.notify();
            });
        })
        .detach();
        // Keeps the elapsed-seconds counter moving while the download runs.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let Ok(running) = this.update(cx, |this, cx| {
                    cx.notify();
                    this.import_job.is_some()
                }) else {
                    return;
                };
                if !running {
                    return;
                }
            }
        })
        .detach();
        self.import_error = None;
        self.import_job = Some(ImportJob { cancel, started: std::time::Instant::now() });
        cx.notify();
    }

    /// After a successful import the next "Import from URL" starts empty (the inputs need a
    /// window, so they are cleared when the modal opens again).
    fn clear_import_inputs(&mut self, _cx: &mut Context<Self>) {
        self.import_reset = true;
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let Some(acc) = self.current(cx) else { return };
        if Self::mock(cx) {
            self.picked_skin = None;
            self.picked_cape = None;
            cx.notify();
            return;
        }
        if acc.kind != AccountKind::Microsoft {
            return;
        }
        let Some(m) = manager(cx) else { return };
        let skin = self.picked_skin.and_then(|i| self.library.get(i)).and_then(|s| s.png.clone().map(|p| (p, s.slim)));
        let variant = if self.slim.unwrap_or(skin.as_ref().is_some_and(|s| s.1)) {
            SkinVariant::Slim
        } else {
            SkinVariant::Classic
        };
        let cape = self.picked_cape.clone();
        let id = acc.id.clone();
        self.applying = true;
        self.apply_error = None;
        let task = crate::rt::spawn(cx, async move {
            let mut last = None;
            if let Some((png, _)) = skin {
                last = Some(m.upload_skin(&id, png.as_ref().clone(), variant).await?);
            }
            if let Some(cape) = cape {
                last = Some(match cape {
                    Some(c) => m.set_cape(&id, &c).await?,
                    None => m.hide_cape(&id).await?,
                });
            }
            Ok::<_, AuthError>(last)
        });
        let id = acc.id.clone();
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.applying = false;
                match r {
                    Ok(Ok(p)) => {
                        if let Some(p) = p {
                            this.profiles.insert(id, Arc::new(p));
                        }
                        this.picked_skin = None;
                        this.picked_cape = None;
                        AppModels::get(cx).accounts.update(cx, |s, cx| s.refresh(cx));
                    }
                    Ok(Err(e)) => this.apply_error = Some(cx.global::<I18n>().message(&e.message()).into()),
                    Err(e) => this.apply_error = Some(e.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ------------------------------------------------------------------ Microsoft login

    pub(crate) fn start_microsoft(&mut self, cx: &mut Context<Self>) {
        self.modal = Modal::Microsoft;
        let cancel = CancellationToken::new();
        let mut flow = LoginFlow {
            step: LoginStep::Browser,
            browser_url: None,
            device: None,
            qr: None,
            expires_at: None,
            error: None,
            cancel: cancel.clone(),
            _tasks: Vec::new(),
        };
        // Keeps the device-code countdown ticking while the modal is open (dropped with the flow).
        flow._tasks.push(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
        if Self::mock(cx) {
            flow.step = LoginStep::XboxLive;
            flow.browser_url = Some("https://login.live.com/oauth20_authorize.srf".into());
            flow.device = Some(("F7K2-QX9M".into(), "https://www.microsoft.com/link".into()));
            flow.qr = QrMatrix::encode("https://www.microsoft.com/link?otc=F7K2QX9M").map(Arc::new);
            flow.expires_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(14 * 60 + 32));
            // Screenshots of the error state: `HERMES_MOCK_LOGIN=not-approved`.
            if std::env::var("HERMES_MOCK_LOGIN").is_ok_and(|v| v == "not-approved") {
                flow.step = LoginStep::Minecraft;
                flow.error = Some(login_error(&AuthError::AppNotApproved));
            }
            self.login = Some(flow);
            cx.notify();
            return;
        }
        let Some(m) = manager(cx).filter(|m| m.microsoft_available()) else {
            flow.error = Some(AuthError::MicrosoftUnavailable.user_facing());
            self.login = Some(flow);
            cx.notify();
            return;
        };
        let locale = cx.global::<I18n>().locale();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<LoginStep>();
        // Progress pump (tokio channels work on any executor).
        flow._tasks.push(cx.spawn(async move |this, cx| {
            while let Some(step) = rx.recv().await {
                if this
                    .update(cx, |this, cx| {
                        if let Some(f) = this.login.as_mut() {
                            f.step = step;
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        // Browser (loopback) flow.
        let (m1, tx1, c1) = (m.clone(), tx.clone(), cancel.clone());
        let (rt1, rt2) = (crate::rt::Tokio::handle(cx), crate::rt::Tokio::handle(cx));
        let m0 = m.clone();
        let begin = crate::rt::spawn(cx, async move { m0.begin_browser_login(locale).await });
        flow._tasks.push(cx.spawn(async move |this, cx| {
            let login = match begin.await {
                Ok(Ok(l)) => l,
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| this.login_failed(e, cx));
                    return;
                }
                Err(_) => return,
            };
            let url = login.authorize_url().to_owned();
            let _ = this.update(cx, |this, cx| {
                cx.open_url(&url);
                if let Some(f) = this.login.as_mut() {
                    f.browser_url = Some(url);
                }
                cx.notify();
            });
            let run = {
                let c = c1.clone();
                rt1.spawn(async move { m1.login_with_browser(login, &tx1, c).await })
            };
            let r = run.await;
            let _ = this.update(cx, |this, cx| this.login_finished(r.ok(), cx));
        }));
        // Device code flow (other device / QR).
        let (m2, tx2, c2) = (m, tx, cancel);
        flow._tasks.push(cx.spawn(async move |this, cx| {
            let begin = {
                let m2 = m2.clone();
                rt2.spawn(async move { m2.begin_device_login().await })
            };
            let Ok(Ok(dev)) = begin.await else { return };
            let (code, uri) = (dev.user_code.clone(), dev.verification_uri.clone());
            let expires = dev.expires_in;
            let qr_link = format!("{uri}?otc={}", code.replace('-', ""));
            let _ = this.update(cx, |this, cx| {
                if let Some(f) = this.login.as_mut() {
                    f.qr = QrMatrix::encode(&qr_link).map(Arc::new);
                    f.device = Some((code, uri));
                    f.expires_at = Some(std::time::Instant::now() + expires);
                }
                cx.notify();
            });
            let run = rt2.spawn(async move { m2.login_with_device(dev, &tx2, c2).await });
            let r = run.await;
            let _ = this.update(cx, |this, cx| this.login_finished(r.ok(), cx));
        }));
        self.login = Some(flow);
        cx.notify();
    }

    fn login_failed(&mut self, e: AuthError, cx: &mut Context<Self>) {
        if matches!(e, AuthError::Cancelled) {
            return;
        }
        if let Some(f) = self.login.as_mut()
            && f.error.is_none()
        {
            f.error = Some(login_error(&e));
        }
        cx.notify();
    }

    fn login_finished(&mut self, r: Option<Result<hermes_core::AccountRef, AuthError>>, cx: &mut Context<Self>) {
        match r {
            Some(Ok(acc)) => {
                if let Some(f) = self.login.take() {
                    f.cancel.cancel();
                }
                self.modal = Modal::None;
                self.selected = Some(acc.id);
                AppModels::get(cx).accounts.update(cx, |s, cx| s.refresh(cx));
                cx.notify();
            }
            Some(Err(e)) => self.login_failed(e, cx),
            None => {}
        }
    }

    fn close_modal(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.login.take() {
            f.cancel.cancel();
        }
        if let Some(job) = self.import_job.take() {
            job.cancel.cancel();
        }
        self.import_error = None;
        self.modal = Modal::None;
        self.offline_error = None;
        self.skins_to_remove.clear();
        cx.notify();
    }

    fn add_offline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.offline_name.read(cx).value().trim().to_string();
        if !hermes_auth::is_valid_offline_name(&name) {
            self.offline_error = Some(cx.global::<I18n>().message(&AuthError::InvalidOfflineName.message()).into());
            cx.notify();
            return;
        }
        if !Self::mock(cx) && manager(cx).is_some_and(|m| !m.offline_allowed()) {
            self.offline_error = Some(cx.global::<I18n>().message(&AuthError::OfflineNotAllowed.message()).into());
            cx.notify();
            return;
        }
        AppModels::get(cx).accounts.update(cx, |s, cx| s.add_offline(&name, false, cx));
        self.offline_name.update(cx, |s, cx| s.set_value("", window, cx));
        self.modal = Modal::None;
        cx.notify();
    }
}

/// Validates the PNG with `hermes-auth` and copies it into the library folder.
fn tokio_free_copy(src: PathBuf, dir: PathBuf) -> Result<(), AuthError> {
    let meta = std::fs::metadata(&src).map_err(|_| AuthError::InvalidSkin(hermes_auth::SkinProblem::NotPng))?;
    if meta.len() as usize > hermes_auth::MAX_SKIN_BYTES * 4 {
        return Err(AuthError::InvalidSkin(hermes_auth::SkinProblem::TooLarge {
            bytes: meta.len() as usize,
            max: hermes_auth::MAX_SKIN_BYTES,
        }));
    }
    let bytes = std::fs::read(&src).map_err(|_| AuthError::InvalidSkin(hermes_auth::SkinProblem::NotPng))?;
    hermes_auth::validate_skin_png(&bytes)?;
    let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "skin.png".into());
    let name: String = name.chars().map(|c| if c.is_alphanumeric() || "-_. ".contains(c) { c } else { '_' }).collect();
    hermes_store::write_atomic(&dir.join(name), &bytes).map_err(AuthError::Store)
}

/// Writes a downloaded skin into the library as `<stem>.png`, never replacing an existing file
/// (`<stem> (2).png`, ...). Returns the written path.
fn store_skin(dir: &Path, stem: &str, bytes: &[u8]) -> Result<PathBuf, hermes_store::StoreError> {
    let stem: String =
        stem.chars().map(|c| if c.is_alphanumeric() || "-_ ".contains(c) { c } else { '_' }).take(64).collect();
    let stem = stem.trim();
    let stem = if stem.is_empty() { "skin" } else { stem };
    let mut path = dir.join(format!("{stem}.png"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem} ({n}).png"));
        n += 1;
    }
    hermes_store::write_atomic(&path, bytes)?;
    Ok(path)
}

/// Failure of an import: the download, or writing the file into the library.
enum ImportError {
    Url(SkinUrlError),
    Store(hermes_store::StoreError),
}

/// What the modal shows for a failed import.
fn import_failure(e: &SkinUrlError, cx: &App) -> ImportFailure {
    ImportFailure {
        blocked: matches!(e, SkinUrlError::Blocked { .. }),
        web_page: matches!(e, SkinUrlError::WebPage { .. }),
        message: cx.global::<I18n>().message(&e.message()).into(),
    }
}

/// Identity of a library skin across reloads: its file, or its name in mock mode.
fn library_key(s: &LibrarySkin) -> PathBuf {
    s.path.clone().unwrap_or_else(|| PathBuf::from(&s.name))
}

/// Index in `new` of the item at `i` in `old` (`None` when it is gone).
fn remap_index<K: PartialEq>(old: &[K], new: &[K], i: Option<usize>) -> Option<usize> {
    let key = old.get(i?)?;
    new.iter().position(|k| k == key)
}

/// Multi-selection after a Ctrl (`toggle`) and/or Shift (`range`) click on item `i`; returns the new
/// selection and range anchor. Shift selects `anchor..=i` (added to the selection with Ctrl too) and
/// keeps the anchor; Ctrl alone toggles `i` and moves the anchor to it.
fn click_selection(
    sel: &BTreeSet<usize>,
    anchor: Option<usize>,
    i: usize,
    toggle: bool,
    range: bool,
) -> (BTreeSet<usize>, Option<usize>) {
    if range {
        let a = anchor.unwrap_or(i);
        let span = a.min(i)..=a.max(i);
        let out = if toggle { sel.iter().copied().chain(span).collect() } else { span.collect() };
        return (out, Some(a));
    }
    let mut out = sel.clone();
    if toggle && !out.remove(&i) {
        out.insert(i);
    }
    (out, Some(i))
}

/// Moves skin files to the trash, refusing anything that is not a file directly inside `dir`
/// (paths come from a directory listing, but they are checked again before anything is touched).
/// Returns how many could not be removed.
fn trash_skin_files(dir: &Path, trash: &hermes_instance::Trash, paths: &[PathBuf]) -> usize {
    let Ok(root) = dir.canonicalize() else { return paths.len() };
    let mut failed = 0;
    for p in paths {
        let inside = p.canonicalize().is_ok_and(|c| c.is_file() && c.parent() == Some(root.as_path()));
        if !inside {
            tracing::warn!(path = %p.display(), "refusing to remove a skin outside the skins folder");
            failed += 1;
            continue;
        }
        if let Err(e) = trash.put(p) {
            tracing::warn!(path = %p.display(), error = %e, "could not move a skin to the trash");
            failed += 1;
        }
    }
    failed
}

// ---------------------------------------------------------------------- render

impl AccountsState {
    fn render_accounts(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let (accounts, default, ms_available) = Self::accounts(cx);
        let current = self.selected.clone().or(default.clone());
        let unavailable = AppModels::get(cx).accounts.read(cx).unavailable;
        let len = accounts.len();
        let rows: Vec<AnyElement> = accounts
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let active = current.as_deref() == Some(a.id.as_str());
                let is_default = default.as_deref() == Some(a.id.as_str());
                let head = account_head(a, 32., cx);
                let (status_text, status_icon, status_color) = account_status(a, cx);
                let id = a.id.clone();
                let rid = a.id.clone();
                let (menu_id, key_id, drop_id) = (a.id.clone(), a.id.clone(), a.id.clone());
                let name: SharedString = a.profile.name.clone().into();
                // Keyed by account so keyboard focus follows the account when it moves.
                let el = div()
                    .id(ElementId::Name(format!("account-row-{}", a.id).into()))
                    .group("account-row")
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(56.))
                    .px(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if active { c.border_strong } else { gpui_kit::transparent_black() })
                    .when(active, |d| d.bg(c.surface2))
                    .when(!active, |d| d.hover(move |s| s.bg(c.surface2)))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.account_menu(i, len, menu_id.clone(), ev, cx);
                        }),
                    )
                    .on_key_down(cx.listener(move |_, ev: &KeyDownEvent, _, cx| {
                        let ks = &ev.keystroke;
                        if !ks.modifiers.alt || ks.modifiers.control || ks.modifiers.shift {
                            return;
                        }
                        let to = match ks.key.as_str() {
                            "up" if i > 0 => i - 1,
                            "down" if i + 1 < len => i + 1,
                            _ => return,
                        };
                        cx.stop_propagation();
                        AppModels::get(cx).accounts.update(cx, |s, cx| s.move_account(&key_id, to, cx));
                    }))
                    .on_drag(DraggedAccount { index: i, name }, |d, _, _, cx| {
                        cx.new(|_| AccountDragPreview(d.name.clone()))
                    })
                    .drag_over::<DraggedAccount>(move |st, _, _, _| st.border_color(c.accent))
                    .on_drop(cx.listener(move |_, d: &DraggedAccount, _, cx| {
                        if d.index != i {
                            // Dropping on row `i` puts the dragged account at position `i`.
                            let id = AppModels::get(cx).accounts.read(cx).accounts.get(d.index).map(|a| a.id.clone());
                            if let Some(id) = id.filter(|id| *id != drop_id) {
                                AppModels::get(cx).accounts.update(cx, |s, cx| s.move_account(&id, i, cx));
                            }
                        }
                    }))
                    .child(div().size(px(32.)).rounded(px(4.)).overflow_hidden().child(head))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(a.profile.name.clone()),
                                    )
                                    .when(is_default, |d| {
                                        d.child(pill(t(cx, "accounts-active"), c.success, c.success_soft))
                                    }),
                            )
                            .child(div().truncate().text_size(px(12.)).text_color(c.muted).child(status_text)),
                    )
                    .child(icon(status_icon, 15., status_color))
                    .when(active, |d| {
                        d.child(
                            icon_button(("account-remove", i), IconName::Trash, 26., false, cx)
                                .tab_index(0)
                                .tooltip({
                                    let tip = t(cx, "accounts-remove");
                                    move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.remove_target = Some(rid.clone());
                                    this.modal = Modal::ConfirmRemove;
                                    cx.notify();
                                })),
                        )
                    });
                activatable(el, cx, move |this, _, cx| this.select(id.clone(), cx)).into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(290.))
            .h_full()
            .p(px(20.))
            .gap(px(6.))
            .border_r_1()
            .border_color(c.border)
            .child(div().text_size(px(17.)).font_weight(FontWeight::BOLD).pb(px(8.)).child(t(cx, "accounts-title")))
            .when(unavailable, |d| d.child(banner(Tone::Danger, t(cx, "accounts-unavailable"), None, &c)))
            .when(accounts.is_empty() && !unavailable, |d| {
                d.child(div().text_color(c.muted).py(px(8.)).child(t(cx, "accounts-empty")))
            })
            .children(rows)
            .when(len > 1, |d| {
                d.child(div().px(px(10.)).text_size(px(11.)).text_color(c.subtle).child(t(cx, "accounts-reorder-hint")))
            })
            .child(div().h(px(10.)))
            .child({
                let b = button(
                    "accounts-add-ms",
                    ButtonKind::Secondary,
                    Some(IconName::LogIn),
                    t(cx, "accounts-add-microsoft"),
                    false,
                    cx,
                )
                .justify_center();
                activatable(b, cx, |this, _, cx| this.start_microsoft(cx))
            })
            .when(!ms_available && !Self::mock(cx), |d| {
                d.child(
                    div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "accounts-microsoft-unavailable-hint")),
                )
            })
            .child(activatable(
                button(
                    "accounts-add-offline",
                    ButtonKind::Ghost,
                    Some(IconName::UserPlus),
                    t(cx, "accounts-add-offline"),
                    false,
                    cx,
                )
                .justify_center()
                .border_1()
                .border_color(gpui_kit::transparent_black()),
                cx,
                |this, w, cx| {
                    this.modal = Modal::Offline;
                    let input = this.offline_name.clone();
                    w.defer(cx, move |w, cx| input.update(cx, |s, cx| s.focus(w, cx)));
                    cx.notify();
                },
            ))
            .into_any_element()
    }

    fn render_viewer(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let acc = self.current(cx);
        let Some(acc) = acc else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(c.muted)
                .child(t(cx, "accounts-select"))
                .into_any_element();
        };
        self.load_profile(&acc, cx);
        let picked = self.picked_skin.and_then(|i| self.library.get(i)).cloned();
        let (account_skin, default_slim) = self.account_skin(&acc, cx);
        let skin = picked.as_ref().map(|s| s.texture.clone()).unwrap_or(account_skin);
        let account_slim = default_slim.unwrap_or_else(|| {
            self.profiles
                .get(&acc.id)
                .and_then(|p| p.active_skin().and_then(|s| s.variant))
                .or(acc.skin_variant)
                .is_some_and(|v| v == SkinVariant::Slim)
        });
        let slim = self.slim.unwrap_or_else(|| picked.as_ref().map_or(account_slim, |s| s.slim));
        let cape_url = match &self.picked_cape {
            Some(Some(id)) => {
                self.profiles.get(&acc.id).and_then(|p| p.capes.iter().find(|c| &c.id == id).map(|c| c.url.clone()))
            }
            Some(None) => None,
            None => self.profiles.get(&acc.id).and_then(|p| p.active_cape().map(|c| c.url.clone())),
        };
        let cape = if self.show_cape { cape_url.and_then(|u| skin_store::cape(&u, cx)) } else { None };
        let overlay = self.overlay;
        self.preview.update(cx, |p, cx| p.set_model(skin, cape, slim, overlay, cx));
        let variant = segmented(
            "accounts-variant",
            vec![(t(cx, "accounts-variant-classic"), !slim, true), (t(cx, "accounts-variant-slim"), slim, true)],
            false,
            cx,
            |this, i, _, cx| {
                this.slim = Some(i == 1);
                cx.notify();
            },
        );
        let toggle = |id: &'static str,
                      glyph: IconName,
                      label: SharedString,
                      on: bool,
                      cx: &mut Context<Self>,
                      f: fn(&mut Self)| {
            let el = div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(30.))
                .px(px(10.))
                .rounded(px(6.))
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .cursor_pointer()
                .when(on, |d| d.bg(c.surface3).text_color(c.text))
                .when(!on, |d| d.text_color(c.muted))
                .child(icon(glyph, 14., if on { c.accent } else { c.muted }))
                .child(label);
            activatable(el, cx, move |this, _, cx| {
                f(this);
                cx.notify();
            })
        };
        let facing_back = self.preview.read(cx).facing_back();
        let facing = {
            let el = div()
                .id("accounts-facing")
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(30.))
                .px(px(10.))
                .rounded(px(6.))
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .cursor_pointer()
                .when(facing_back, |d| d.bg(c.surface3).text_color(c.text))
                .when(!facing_back, |d| d.text_color(c.muted))
                .child(icon(IconName::RefreshCw, 14., if facing_back { c.accent } else { c.muted }))
                .child(if facing_back { t(cx, "accounts-back") } else { t(cx, "accounts-front") });
            activatable(el, cx, |this, _, cx| this.preview.update(cx, |p, cx| p.toggle_facing(cx)))
        };
        let controls = div()
            .flex()
            .gap(px(4.))
            .p(px(4.))
            .rounded(px(8.))
            .bg(c.surface)
            .border_1()
            .border_color(c.border)
            .child(toggle("accounts-layer", IconName::Layers, t(cx, "accounts-second-layer"), self.overlay, cx, |s| {
                s.overlay = !s.overlay
            }))
            .child(facing)
            .child(toggle("accounts-cape", IconName::Sparkles, t(cx, "accounts-cape"), self.show_cape, cx, |s| {
                s.show_cape = !s.show_cape
            }));
        let profile_error = self.profile_errors.get(&acc.id).filter(|e| !e.is_empty()).cloned();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .p(px(20.))
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_size(px(18.))
                            .font_weight(FontWeight::BOLD)
                            .child(acc.profile.name.clone()),
                    )
                    .child(variant),
            )
            .when_some(profile_error, |d, e| d.child(banner(Tone::Warning, e, None, &c)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .pb(px(18.))
                    .gap(px(12.))
                    .rounded(px(14.))
                    .bg(c.rail)
                    .border_1()
                    .border_color(c.border)
                    .overflow_hidden()
                    .child(div().flex_1().min_h_0().w_full().child(self.preview.clone()))
                    .child(controls),
            )
            .into_any_element()
    }

    fn render_library(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let acc = self.current(cx);
        let is_ms = acc.as_ref().is_some_and(|a| a.kind == AccountKind::Microsoft);
        let tiles: Vec<AnyElement> = self
            .library
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let active = self.picked_skin == Some(i);
                let selected = self.skin_selection.contains(&i);
                div()
                    .id(("skin-tile", i))
                    .relative()
                    .flex()
                    .flex_col()
                    .h(px(128.))
                    .p(px(6.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if active { c.accent } else { c.border })
                    .bg(if selected { c.accent_soft } else { c.surface })
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(move |s| s.border_2().border_color(c.accent))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        let m = ev.modifiers();
                        this.click_skin(i, m.secondary(cx), m.shift, cx);
                    }))
                    .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                        if matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                            cx.stop_propagation();
                            let m = ev.keystroke.modifiers;
                            this.click_skin(i, m.secondary(cx), m.shift, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.skin_menu(i, ev, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .bg(c.rail)
                            .child(skin_thumbnail(s.texture.clone(), s.slim, 64., 86.)),
                    )
                    .child(
                        div()
                            .pt(px(4.))
                            .truncate()
                            .text_size(px(12.))
                            .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(s.name.clone()),
                    )
                    .when(selected, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(10.))
                                .right(px(10.))
                                .size(px(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(9.))
                                .bg(c.accent)
                                .child(icon(IconName::Check, 12., c.accent_fg)),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let capes: Vec<(Option<String>, String, Option<String>)> =
            match acc.as_ref().and_then(|a| self.profiles.get(&a.id)) {
                Some(p) => std::iter::once((None, t(cx, "accounts-cape-none").to_string(), None))
                    .chain(p.capes.iter().map(|c| {
                        (Some(c.id.clone()), c.alias.clone().unwrap_or_else(|| c.id.clone()), Some(c.url.clone()))
                    }))
                    .collect(),
                None => Vec::new(),
            };
        let active_cape: Option<String> = match &self.picked_cape {
            Some(x) => x.clone(),
            None => {
                acc.as_ref().and_then(|a| self.profiles.get(&a.id)).and_then(|p| p.active_cape().map(|c| c.id.clone()))
            }
        };
        let cape_tiles: Vec<AnyElement> = capes
            .iter()
            .enumerate()
            .map(|(i, (id, label, url))| {
                let active = &active_cape == id;
                let texture = url.as_deref().and_then(|u| skin_store::cape(u, cx));
                let loading = url.as_deref().is_some_and(|u| skin_store::is_loading(u, TextureKind::Cape, cx));
                let id2 = id.clone();
                let el = div()
                    .id(("cape-tile", i))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .w(px(80.))
                    .h(px(84.))
                    .pt(px(4.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if active { c.accent } else { gpui_kit::transparent_black() })
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(36.))
                            .h(px(52.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .bg(c.rail)
                            .border_1()
                            .border_color(c.border)
                            .when_some(texture, |d, tex| d.child(cape_thumbnail(&tex, 30., 48.)))
                            .when(loading, |d| d.child(spinner(14., c.muted))),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(if active { c.text } else { c.muted })
                            .child(label.clone()),
                    );
                activatable(el, cx, move |this, _, cx| {
                    this.picked_cape = Some(id2.clone());
                    cx.notify();
                })
                .into_any_element()
            })
            .collect();
        let dirty = self.picked_skin.is_some() || self.picked_cape.is_some() || self.slim.is_some();
        let can_apply = dirty && (is_ms || Self::mock(cx)) && !self.applying;
        let error = self.apply_error.clone();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(470.))
            .h_full()
            .p(px(20.))
            .gap(px(12.))
            .border_l_1()
            .border_color(c.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(cx, "accounts-library")),
                    )
                    .child(
                        icon_button("accounts-upload", IconName::Upload, 34., true, cx)
                            .tab_index(0)
                            .tooltip({
                                let tip = t(cx, "accounts-upload");
                                move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.upload_to_library(cx))),
                    )
                    .child(
                        icon_button("accounts-import-url", IconName::Link, 34., true, cx)
                            .tab_index(0)
                            .tooltip({
                                let tip = t(cx, "accounts-import-url");
                                move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                            })
                            .on_click(cx.listener(|this, _, w, cx| this.open_import(w, cx))),
                    )
                    .child(
                        icon_button("accounts-open-folder", IconName::FolderOpen, 34., true, cx)
                            .tab_index(0)
                            .tooltip({
                                let tip = t(cx, "accounts-open-folder");
                                move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                            })
                            .on_click(cx.listener(|_, _, _, cx| {
                                if !Services::get(cx).mock {
                                    let d = skins_dir(cx);
                                    let _ = std::fs::create_dir_all(&d);
                                    cx.open_with_system(&d);
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .id("accounts-library-grid")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                        if this.modal != Modal::None {
                            return;
                        }
                        match ev.keystroke.key.as_str() {
                            "delete" if !this.removal_targets().is_empty() => {
                                cx.stop_propagation();
                                this.ask_remove_skins(cx);
                            }
                            "escape" if !this.skin_selection.is_empty() => {
                                cx.stop_propagation();
                                this.skin_selection.clear();
                                cx.notify();
                            }
                            _ => {}
                        }
                    }))
                    .child(div().grid().grid_cols(3).gap(px(8.)).children(tiles))
                    .when(self.library.len() > 1, |d| {
                        d.child(
                            div().text_size(px(11.)).text_color(c.subtle).child(t(cx, "accounts-skin-selection-hint")),
                        )
                    })
                    .when(self.library.is_empty(), |d| {
                        d.child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "accounts-library-empty")))
                    })
                    .when(!capes.is_empty(), |d| {
                        d.child(section_label(t(cx, "accounts-capes"), &c))
                            .child(div().flex().flex_wrap().gap(px(8.)).children(cape_tiles))
                    }),
            )
            .when(acc.is_some() && !is_ms && !Self::mock(cx), |d| {
                d.child(banner(Tone::Info, t(cx, "accounts-offline-skin-note"), None, &c))
            })
            .when_some(error, |d, e| d.child(banner(Tone::Danger, e, None, &c)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(activatable(
                        button("accounts-discard", ButtonKind::Ghost, None, t(cx, "accounts-discard"), false, cx)
                            .border_1()
                            .border_color(gpui_kit::transparent_black()),
                        cx,
                        |this, _, cx| {
                            this.picked_skin = None;
                            this.picked_cape = None;
                            this.slim = None;
                            this.skin_selection.clear();
                            cx.notify();
                        },
                    ))
                    .child(div().flex_1())
                    .child({
                        let label = if self.applying { t(cx, "accounts-applying") } else { t(cx, "accounts-apply") };
                        let b = button("accounts-apply", ButtonKind::Primary, Some(IconName::Check), label, false, cx)
                            .border_1()
                            .border_color(gpui_kit::transparent_black());
                        if can_apply {
                            activatable(b, cx, |this, _, cx| this.apply(cx)).into_any_element()
                        } else {
                            b.opacity(0.5).cursor_default().into_any_element()
                        }
                    }),
            )
            .into_any_element()
    }

    fn render_login(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let Some(flow) = &self.login else { return div().into_any_element() };
        let steps = [LoginStep::Browser, LoginStep::XboxLive, LoginStep::Minecraft, LoginStep::Profile];
        let cur = steps.iter().position(|s| *s == flow.step).unwrap_or(steps.len());
        let i18n = cx.global::<I18n>();
        let step_labels: Vec<String> = steps.iter().map(|s| i18n.message(&s.message())).collect();
        let stepper = div().flex().items_center().gap(px(8.)).children(steps.iter().enumerate().flat_map(|(i, _)| {
            let done = i < cur;
            let active = i == cur;
            let mut parts: Vec<AnyElement> = Vec::new();
            if i > 0 {
                parts.push(
                    div()
                        .flex_1()
                        .h(px(2.))
                        .rounded(px(1.))
                        .bg(if i <= cur { c.accent } else { c.border })
                        .into_any_element(),
                );
            }
            parts.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.))
                            .rounded(px(11.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::BOLD)
                            .bg(if done || active { c.accent } else { c.surface3 })
                            .text_color(if done || active { c.accent_fg } else { c.muted })
                            .map(|d| {
                                if done {
                                    d.child(icon(IconName::Check, 12., c.accent_fg))
                                } else {
                                    d.child((i + 1).to_string())
                                }
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(if active || done { c.text } else { c.muted })
                            .child(step_labels[i].clone()),
                    )
                    .into_any_element(),
            );
            parts
        }));
        let (status_title, status_body) = match flow.step {
            LoginStep::Browser => (t(cx, "accounts-login-browser-title"), t(cx, "accounts-login-browser-body")),
            LoginStep::XboxLive => (t(cx, "accounts-login-xbox-title"), t(cx, "accounts-login-xbox-body")),
            LoginStep::Minecraft => (t(cx, "accounts-login-minecraft-title"), t(cx, "accounts-login-minecraft-body")),
            LoginStep::Profile | LoginStep::Done => {
                (t(cx, "accounts-login-profile-title"), t(cx, "accounts-login-profile-body"))
            }
        };
        let url = flow.browser_url.clone();
        let status: AnyElement = match &flow.error {
            Some(err) => {
                let i18n = cx.global::<I18n>();
                let title: SharedString = i18n.message(&err.title).into();
                let msg: SharedString = i18n.message(&err.message).into();
                let link = err
                    .actions
                    .iter()
                    .find_map(|a| if let ErrorAction::OpenUrl(u) = a { Some(u.clone()) } else { None });
                let not_approved = err.title.id == NOT_APPROVED_TITLE;
                let offline_ok = Self::mock(cx) || manager(cx).is_some_and(|m| m.offline_allowed());
                let offline_hint: Option<SharedString> = not_approved.then(|| {
                    if offline_ok {
                        t(cx, "accounts-login-not-approved-offline")
                    } else {
                        t(cx, "accounts-login-not-approved-no-offline")
                    }
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(16.))
                    .rounded(px(12.))
                    .bg(c.danger_soft)
                    .border_1()
                    .border_color(c.danger)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon(IconName::CircleX, 16., c.danger))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title)),
                    )
                    .child(div().text_color(c.text).child(msg))
                    .when_some(offline_hint, |d, h| d.child(div().text_size(px(12.)).text_color(c.muted).child(h)))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .when(not_approved && offline_ok, |d| {
                                d.child(activatable(
                                    button(
                                        "login-use-offline",
                                        ButtonKind::Primary,
                                        Some(IconName::WifiOff),
                                        t(cx, "accounts-login-use-offline"),
                                        true,
                                        cx,
                                    )
                                    .border_1()
                                    .border_color(gpui_kit::transparent_black()),
                                    cx,
                                    |this, w, cx| {
                                        if let Some(f) = this.login.take() {
                                            f.cancel.cancel();
                                        }
                                        this.modal = Modal::Offline;
                                        let input = this.offline_name.clone();
                                        w.defer(cx, move |w, cx| input.update(cx, |s, cx| s.focus(w, cx)));
                                        cx.notify();
                                    },
                                ))
                            })
                            .child(activatable(
                                button(
                                    "login-retry",
                                    ButtonKind::Secondary,
                                    Some(IconName::RotateCcw),
                                    t(cx, "accounts-login-retry"),
                                    true,
                                    cx,
                                ),
                                cx,
                                |this, _, cx| {
                                    if let Some(f) = this.login.take() {
                                        f.cancel.cancel();
                                    }
                                    this.start_microsoft(cx);
                                },
                            ))
                            .when_some(link, |d, u| {
                                d.child(activatable(
                                    button(
                                        "login-help",
                                        ButtonKind::Ghost,
                                        Some(IconName::ExternalLink),
                                        t(cx, "accounts-login-help"),
                                        true,
                                        cx,
                                    )
                                    .border_1()
                                    .border_color(gpui_kit::transparent_black()),
                                    cx,
                                    move |_, _, cx| cx.open_url(&u),
                                ))
                            }),
                    )
                    .into_any_element()
            }
            None => div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(16.))
                .rounded(px(12.))
                .bg(c.bg)
                .border_1()
                .border_color(c.border)
                .child(
                    div().flex().gap(px(12.)).child(spinner(18., c.accent)).child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(status_title))
                            .child(div().text_size(px(12.)).text_color(c.muted).child(status_body)),
                    ),
                )
                .when_some(url, |d, u| {
                    let (u1, u2) = (u.clone(), u);
                    d.child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .pl(px(24.))
                            .child(activatable(
                                button(
                                    "login-reopen",
                                    ButtonKind::Ghost,
                                    Some(IconName::ExternalLink),
                                    t(cx, "accounts-login-reopen"),
                                    true,
                                    cx,
                                )
                                .border_1()
                                .border_color(gpui_kit::transparent_black()),
                                cx,
                                move |_, _, cx| cx.open_url(&u1),
                            ))
                            .child(activatable(
                                button(
                                    "login-copy",
                                    ButtonKind::Ghost,
                                    Some(IconName::Copy),
                                    t(cx, "accounts-login-copy"),
                                    true,
                                    cx,
                                )
                                .border_1()
                                .border_color(gpui_kit::transparent_black()),
                                cx,
                                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(u2.clone())),
                            )),
                    )
                })
                .into_any_element(),
        };
        let device: Option<AnyElement> = flow.device.clone().map(|(code, uri)| {
            let host = uri.trim_start_matches("https://").trim_start_matches("www.").to_owned();
            let left =
                flow.expires_at.map(|e| e.saturating_duration_since(std::time::Instant::now()).as_secs()).unwrap_or(0);
            let code2 = code.clone();
            div()
                .flex()
                .items_center()
                .gap(px(16.))
                .when_some(flow.qr.clone(), |d, q| d.child(qr_view(q, 104.)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(div().text_size(px(13.)).text_color(c.muted).child(ta(
                            cx,
                            "accounts-login-device",
                            crate::args![("site", host)],
                        )))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().text_size(px(24.)).font_weight(FontWeight::BOLD).child(code))
                                .child(
                                    icon_button("login-copy-code", IconName::Copy, 30., true, cx)
                                        .tab_index(0)
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(code2.clone()))
                                        }),
                                ),
                        )
                        .child(div().text_size(px(12.)).text_color(c.subtle).child(ta(
                            cx,
                            "accounts-login-expires",
                            crate::args![("time", format!("{}:{:02}", left / 60, left % 60))],
                        ))),
                )
                .into_any_element()
        });
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(22.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(36.))
                            .rounded(px(8.))
                            .bg(c.accent_soft)
                            .child(icon(IconName::LogIn, 18., c.accent)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t(cx, "accounts-login-title")),
                            )
                            .child(
                                div().text_size(px(12.)).text_color(c.muted).child(t(cx, "accounts-login-subtitle")),
                            ),
                    )
                    .child(
                        icon_button("login-close", IconName::X, 30., false, cx)
                            .tab_index(0)
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    ),
            )
            .child(stepper)
            .child(status)
            .when_some(device, |d, dev| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().flex_1().h(px(1.)).bg(c.border))
                        .child(
                            div().text_size(px(12.)).text_color(c.subtle).child(t(cx, "accounts-login-other-device")),
                        )
                        .child(div().flex_1().h(px(1.)).bg(c.border)),
                )
                .child(dev)
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .pt(px(12.))
                    .border_t_1()
                    .border_color(c.border)
                    .child(icon(IconName::ShieldCheck, 15., c.success))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.))
                            .text_color(c.muted)
                            .child(t(cx, "accounts-login-note")),
                    )
                    .child(activatable(
                        button("login-cancel", ButtonKind::Secondary, None, t(cx, "action-cancel"), false, cx),
                        cx,
                        |this, _, cx| this.close_modal(cx),
                    )),
            )
            .into_any_element()
    }

    fn render_import(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let busy = self.import_job.as_ref().map(|j| j.started.elapsed().as_secs());
        let raw = self.import_url.read(cx).value().trim().to_string();
        let host = hermes_auth::parse_skin_url(&raw).ok().and_then(|u| u.host_str().map(str::to_owned));
        let can_import = busy.is_none() && host.is_some();
        let failure = self.import_error.as_ref();
        let field_label = |id: &str, cx: &App| {
            div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(c.muted).child(t(cx, id))
        };
        let hint = |id: &str, cx: &App| div().text_size(px(11.)).text_color(c.subtle).child(t(cx, id));
        let url_input = div()
            .rounded(px(8.))
            .border_1()
            .border_color(if failure.is_some() { c.danger } else { gpui_kit::transparent_black() })
            .when(busy.is_some(), |d| d.opacity(0.6))
            .child(Input::new(&self.import_url).disabled(busy.is_some()).prefix(icon(IconName::Link, 15., c.subtle)));
        let name_input = div().when(busy.is_some(), |d| d.opacity(0.6)).child(
            Input::new(&self.import_name)
                .disabled(busy.is_some())
                .suffix(div().text_size(px(12.)).text_color(c.subtle).child(".png")),
        );
        let progress = busy.map(|secs| {
            let frac = (secs as f32 / hermes_auth::SKIN_URL_TIMEOUT.as_secs_f32()).min(1.);
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(8.))
                .bg(c.bg)
                .border_1()
                .border_color(c.border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .child(spinner(14., c.accent))
                        .child(div().flex_1().truncate().child(ta(
                            cx,
                            "accounts-import-url-downloading",
                            crate::args![("host", host.clone().unwrap_or_default())],
                        )))
                        .child(div().text_color(c.subtle).child(format!("{secs} s"))),
                )
                .child(
                    div()
                        .h(px(4.))
                        .w_full()
                        .rounded(px(2.))
                        .bg(c.surface3)
                        .child(div().h_full().w(gpui_kit::relative(frac.max(0.04))).rounded(px(2.)).bg(c.accent)),
                )
                .child(div().text_size(px(11.)).text_color(c.subtle).child(ta(
                    cx,
                    "accounts-import-url-limit",
                    crate::args![("seconds", hermes_auth::SKIN_URL_TIMEOUT.as_secs())],
                )))
        });
        let error = failure.map(|f| {
            let (tone, title) = if f.web_page {
                (Tone::Warning, "accounts-import-url-page-title")
            } else if f.blocked {
                (Tone::Danger, "accounts-import-url-blocked-title")
            } else {
                (Tone::Danger, "accounts-import-url-failed-title")
            };
            let (fg, bg, glyph) = match tone {
                Tone::Warning => (c.warning, c.warning_soft, IconName::TriangleAlert),
                _ => (c.danger, c.danger_soft, if f.blocked { IconName::ShieldAlert } else { IconName::CircleX }),
            };
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(8.))
                .bg(bg)
                .border_1()
                .border_color(fg)
                .child(icon(glyph, 16., fg))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(3.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(fg).child(t(cx, title)))
                        .child(div().text_size(px(12.)).child(f.message.clone())),
                )
        });
        let blocked = failure.is_some_and(|f| f.blocked);
        let retry = failure.is_some();
        let primary = {
            let (glyph, label) = if busy.is_some() {
                (IconName::LoaderCircle, t(cx, "accounts-import-url-busy"))
            } else if retry {
                (IconName::RotateCcw, t(cx, "accounts-import-url-retry"))
            } else {
                (IconName::Download, t(cx, "accounts-import-url-action"))
            };
            let b = button("import-url-go", ButtonKind::Primary, Some(glyph), label, false, cx)
                .border_1()
                .border_color(gpui_kit::transparent_black());
            if can_import {
                activatable(b, cx, |this, _, cx| this.start_import(cx)).into_any_element()
            } else {
                b.opacity(0.5).cursor_default().into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(22.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(40.))
                            .rounded(px(20.))
                            .bg(c.accent_soft)
                            .child(icon(IconName::Link, 20., c.accent)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t(cx, "accounts-import-url-title")),
                            )
                            .child(div().text_color(c.muted).child(t(cx, "accounts-import-url-desc"))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .pl(px(54.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(field_label("accounts-import-url-field", cx))
                            .child(url_input)
                            .child(hint("accounts-import-url-hint", cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(field_label("accounts-import-url-name", cx))
                            .child(name_input)
                            .child(hint("accounts-import-url-name-hint", cx)),
                    )
                    .when_some(progress, |d, p| d.child(p))
                    .when_some(error, |d, e| d.child(e)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(activatable(
                        button("import-url-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), false, cx)
                            .border_1()
                            .border_color(gpui_kit::transparent_black()),
                        cx,
                        |this, _, cx| this.close_modal(cx),
                    ))
                    .when(blocked, |d| {
                        let url = hermes_auth::parse_skin_url(&raw).ok().map(|u| u.to_string());
                        d.child(activatable(
                            button(
                                "import-url-browser",
                                ButtonKind::Secondary,
                                Some(IconName::ExternalLink),
                                t(cx, "accounts-import-url-open-browser"),
                                false,
                                cx,
                            ),
                            cx,
                            move |_, _, cx| {
                                if let Some(u) = &url {
                                    cx.open_url(u);
                                }
                            },
                        ))
                    })
                    .child(primary),
            )
            .into_any_element()
    }

    fn render_offline(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let name = self.offline_name.read(cx).value().to_string();
        let valid = hermes_auth::is_valid_offline_name(name.trim());
        let preview =
            (!name.trim().is_empty()).then(|| hermes_auth::offline_uuid(name.trim()).hyphenated().to_string());
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(22.))
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(t(cx, "accounts-offline-title")))
            .child(div().text_size(px(12.)).text_color(c.muted).child(t(cx, "accounts-offline-policy")))
            .child(Input::new(&self.offline_name))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(if valid || name.is_empty() { c.muted } else { c.danger })
                    .child(icon(
                        if valid { IconName::CircleCheck } else { IconName::Info },
                        13.,
                        if valid { c.success } else { c.muted },
                    ))
                    .child(t(cx, "accounts-offline-rule")),
            )
            .when_some(preview.filter(|_| valid), |d, u| {
                d.child(div().text_size(px(11.)).text_color(c.subtle).child(ta(
                    cx,
                    "accounts-offline-uuid",
                    crate::args![("uuid", u)],
                )))
            })
            .when_some(self.offline_error.clone(), |d, e| d.child(banner(Tone::Danger, e, None, &c)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(10.))
                    .child(activatable(
                        button("offline-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), false, cx)
                            .border_1()
                            .border_color(gpui_kit::transparent_black()),
                        cx,
                        |this, _, cx| this.close_modal(cx),
                    ))
                    .child({
                        let b = button(
                            "offline-create",
                            ButtonKind::Primary,
                            Some(IconName::UserPlus),
                            t(cx, "accounts-offline-create"),
                            false,
                            cx,
                        )
                        .border_1()
                        .border_color(gpui_kit::transparent_black());
                        if valid {
                            activatable(b, cx, |this, w, cx| this.add_offline(w, cx)).into_any_element()
                        } else {
                            b.opacity(0.5).cursor_default().into_any_element()
                        }
                    }),
            )
            .into_any_element()
    }

    fn render_confirm_remove(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let (accounts, _, _) = Self::accounts(cx);
        let name = self
            .remove_target
            .as_ref()
            .and_then(|id| accounts.iter().find(|a| &a.id == id))
            .map(|a| a.profile.name.clone())
            .unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(22.))
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(ta(
                cx,
                "accounts-remove-title",
                crate::args![("name", name)],
            )))
            .child(div().text_color(c.muted).child(t(cx, "accounts-remove-body")))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(10.))
                    .child(activatable(
                        button("remove-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), false, cx)
                            .border_1()
                            .border_color(gpui_kit::transparent_black()),
                        cx,
                        |this, _, cx| this.close_modal(cx),
                    ))
                    .child(activatable(
                        button(
                            "remove-confirm",
                            ButtonKind::Danger,
                            Some(IconName::Trash),
                            t(cx, "accounts-remove"),
                            false,
                            cx,
                        )
                        .border_1()
                        .border_color(gpui_kit::transparent_black()),
                        cx,
                        |this, _, cx| {
                            if let Some(id) = this.remove_target.take() {
                                if this.selected.as_deref() == Some(id.as_str()) {
                                    this.selected = None;
                                }
                                AppModels::get(cx).accounts.update(cx, |s, cx| s.remove(&id, cx));
                            }
                            this.close_modal(cx);
                        },
                    )),
            )
            .into_any_element()
    }

    fn render_confirm_remove_skins(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let count = self.skins_to_remove.len();
        let name = self.skins_to_remove.first().map(|s| s.name.clone()).unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(22.))
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(ta(
                cx,
                "accounts-skin-remove-title",
                crate::args![("count", count as u64), ("name", name)],
            )))
            .child(div().text_color(c.muted).child(ta(
                cx,
                "accounts-skin-remove-body",
                crate::args![("count", count as u64)],
            )))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(10.))
                    .child(activatable(
                        button("remove-skins-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), false, cx)
                            .border_1()
                            .border_color(gpui_kit::transparent_black()),
                        cx,
                        |this, _, cx| this.close_modal(cx),
                    ))
                    .child(activatable(
                        button(
                            "remove-skins-confirm",
                            ButtonKind::Danger,
                            Some(IconName::Trash),
                            t(cx, "accounts-skin-remove-confirm"),
                            false,
                            cx,
                        )
                        .border_1()
                        .border_color(gpui_kit::transparent_black()),
                        cx,
                        |this, _, cx| {
                            this.remove_skins(cx);
                            this.close_modal(cx);
                        },
                    )),
            )
            .into_any_element()
    }
}

/// Mock mode: a profile with the account's mock skin and the three original mock capes (the first
/// account wears the first cape).
fn mock_profile(acc: &AccountInfo) -> MinecraftProfile {
    let skin_url = acc.skin_url.clone().unwrap_or_else(|| format!("{MOCK_SKIN_PREFIX}steve"));
    let wears_cape = acc.id == "mock-1";
    MinecraftProfile {
        id: acc.profile.uuid,
        name: acc.profile.name.clone(),
        skins: vec![Skin {
            id: "mock-skin".into(),
            state: TextureState::Active,
            url: skin_url,
            variant: acc.skin_variant.or(Some(SkinVariant::Classic)),
        }],
        capes: MOCK_CAPES
            .iter()
            .enumerate()
            .map(|(i, (id, alias))| Cape {
                id: (*id).into(),
                state: if wears_cape && i == 0 { TextureState::Active } else { TextureState::Inactive },
                url: format!("{MOCK_CAPE_PREFIX}{id}"),
                alias: Some((*alias).into()),
            })
            .collect(),
    }
}

fn account_status(a: &AccountInfo, cx: &App) -> (SharedString, IconName, gpui_kit::Hsla) {
    let c = colors(cx);
    match (a.kind, a.status) {
        (AccountKind::Offline, _) => (t(cx, "accounts-status-offline"), IconName::WifiOff, c.muted),
        (_, AccountStatus::RequiresLogin) => (t(cx, "accounts-status-relogin"), IconName::TriangleAlert, c.warning),
        (_, AccountStatus::NoGame) => (t(cx, "accounts-status-no-game"), IconName::CircleX, c.danger),
        (_, AccountStatus::Ok) => {
            let hours = a.token_expires_at.map(|e| (e - time::OffsetDateTime::now_utc()).whole_hours());
            match hours {
                Some(h) if h > 0 => {
                    (ta(cx, "accounts-status-renews", crate::args![("hours", h)]), IconName::CircleCheck, c.accent)
                }
                _ => (t(cx, "accounts-status-verified"), IconName::CircleCheck, c.accent),
            }
        }
    }
}

impl Render for AccountsState {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = cx.global::<I18n>().locale();
        if self.placeholder != Some(locale) {
            self.placeholder = Some(locale);
            let p = t(cx, "accounts-offline-placeholder");
            self.offline_name.update(cx, |s, cx| s.set_placeholder(p, window, cx));
            self.import_url
                .update(cx, |s, cx| s.set_placeholder("https://textures.minecraft.net/texture/…", window, cx));
        }
        let accounts = self.render_accounts(cx);
        let viewer = self.render_viewer(cx);
        let library = self.render_library(cx);
        let overlay: Option<AnyElement> = match self.modal {
            Modal::None => None,
            Modal::Microsoft => {
                let body = self.render_login(cx);
                Some(modal("accounts-login-modal", 540., body, cx, |this, _, cx| this.close_modal(cx)))
            }
            Modal::Offline => {
                let body = self.render_offline(cx);
                Some(modal("accounts-offline-modal", 440., body, cx, |this, _, cx| this.close_modal(cx)))
            }
            Modal::ConfirmRemove => {
                let body = self.render_confirm_remove(cx);
                Some(modal("accounts-remove-modal", 420., body, cx, |this, _, cx| this.close_modal(cx)))
            }
            Modal::ImportUrl => {
                let body = self.render_import(cx);
                Some(modal("accounts-import-url-modal", 540., body, cx, |this, _, cx| this.close_modal(cx)))
            }
            Modal::ConfirmRemoveSkins => {
                let body = self.render_confirm_remove_skins(cx);
                Some(modal("accounts-remove-skins-modal", 420., body, cx, |this, _, cx| this.close_modal(cx)))
            }
        };
        div()
            .relative()
            .flex()
            .size_full()
            .on_key_down(cx.listener(|this, ev: &gpui_kit::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && this.modal != Modal::None {
                    cx.stop_propagation();
                    this.close_modal(cx);
                }
            }))
            .child(accounts)
            .child(viewer)
            .child(library)
            .when_some(overlay, |d, o| d.child(o))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[usize]) -> BTreeSet<usize> {
        items.iter().copied().collect()
    }

    #[test]
    fn ctrl_click_toggles_and_moves_the_anchor() {
        let (sel, anchor) = click_selection(&set(&[1]), Some(1), 3, true, false);
        assert_eq!((sel.clone(), anchor), (set(&[1, 3]), Some(3)));
        let (sel, anchor) = click_selection(&sel, anchor, 1, true, false);
        assert_eq!((sel, anchor), (set(&[3]), Some(1)));
    }

    #[test]
    fn shift_click_selects_a_range_from_the_anchor() {
        let (sel, anchor) = click_selection(&set(&[0]), Some(4), 1, false, true);
        assert_eq!((sel.clone(), anchor), (set(&[1, 2, 3, 4]), Some(4)), "replaces the selection, keeps the anchor");
        let (sel, _) = click_selection(&sel, anchor, 6, false, true);
        assert_eq!(sel, set(&[4, 5, 6]));
        // Ctrl+Shift adds the range to the selection.
        let (sel, _) = click_selection(&set(&[0]), Some(2), 3, true, true);
        assert_eq!(sel, set(&[0, 2, 3]));
        // No anchor yet: the range is just the clicked item.
        assert_eq!(click_selection(&BTreeSet::new(), None, 5, false, true), (set(&[5]), Some(5)));
    }

    #[test]
    fn indices_follow_their_files_across_reloads() {
        let old = ["a", "b", "c", "d"];
        let new = ["a", "c", "d", "e"];
        assert_eq!(remap_index(&old, &new, Some(2)), Some(1));
        assert_eq!(remap_index(&old, &new, Some(1)), None, "removed");
        assert_eq!(remap_index(&old, &new, None), None);
        assert_eq!(remap_index(&old, &new, Some(9)), None);
    }

    #[test]
    fn only_files_inside_the_skins_folder_are_trashed() {
        let tmp = tempfile::tempdir().unwrap();
        let skins = tmp.path().join("skins");
        std::fs::create_dir_all(skins.join("nested")).unwrap();
        let (a, b) = (skins.join("a.png"), skins.join("b.png"));
        let nested = skins.join("nested").join("c.png");
        let outside = tmp.path().join("outside.png");
        for p in [&a, &b, &nested, &outside] {
            std::fs::write(p, b"png").unwrap();
        }
        let trash = hermes_instance::Trash::new(tmp.path().join("trash"));
        let escape = skins.join("..").join("outside.png");
        let missing = skins.join("missing.png");
        let failed = trash_skin_files(&skins, &trash, &[a.clone(), b.clone(), nested.clone(), escape, missing]);
        assert_eq!(failed, 3, "nested, outside and missing files are refused");
        assert!(!a.exists() && !b.exists(), "skins in the folder go to the trash");
        assert!(nested.exists() && outside.exists(), "nothing else is touched");
        assert_eq!(std::fs::read_dir(tmp.path().join("trash")).unwrap().count(), 2);
    }
}
