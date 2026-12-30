//! Quick account switching and offline play:
//!
//! - the account switcher (rail avatar, left or right click): every account with its head and a
//!   check on the active one, plus "Add Microsoft account", "Create offline profile" and
//!   "Manage accounts…";
//! - the "Play offline" dialog: asks for the player name (prefilled with the active Microsoft
//!   account's name), lists the offline profiles, validates `^[A-Za-z0-9_]{3,16}$` while typing and
//!   can save the name as an offline profile. The same dialog creates offline profiles.
//!
//! The default account (`AccountStore::default`) is the one Play uses everywhere.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use hermes_auth::AccountInfo;
use hermes_core::{AccountKind, Message};

use crate::app::{HermesApp, Overlay, Route};
use crate::i18n::{I18n, t, ta};
use crate::services::launch::LaunchOptions;
use crate::services::{AppModels, Services};
use crate::theme::colors;
use crate::ui::kit::{Tone, activatable, banner, checkbox, field_label, modal};
use crate::ui::menu::MenuEntry;
use crate::ui::widgets::{ButtonKind, button, icon, section_label};

// ------------------------------------------------------------------------------------ pure logic

/// One row of the account switcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitcherEntry {
    pub id: String,
    pub name: String,
    pub kind: AccountKind,
    pub active: bool,
    pub skin_url: Option<String>,
    /// Player UUID (picks the default Steve/Alex-like head without a custom skin).
    pub uuid: uuid::Uuid,
}

/// Switcher rows in registry order (the order the user arranged on the accounts screen); the
/// default account is marked active.
pub fn switcher_entries(accounts: &[AccountInfo], default: Option<&str>) -> Vec<SwitcherEntry> {
    accounts
        .iter()
        .map(|a| SwitcherEntry {
            id: a.id.clone(),
            name: a.profile.name.clone(),
            kind: a.kind,
            active: default == Some(a.id.as_str()),
            skin_url: a.skin_url.clone(),
            uuid: a.profile.uuid,
        })
        .collect()
}

/// What "Play offline" does with the current default account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfflinePlay {
    /// The active account already is an offline profile: play with it.
    Direct,
    /// Ask for the player name, prefilled with this one (the active Microsoft account's name).
    Ask { prefill: String },
}

pub fn offline_play_plan(default: Option<&AccountInfo>) -> OfflinePlay {
    match default {
        Some(a) if a.kind == AccountKind::Offline => OfflinePlay::Direct,
        Some(a) => OfflinePlay::Ask { prefill: a.profile.name.clone() },
        None => OfflinePlay::Ask { prefill: String::new() },
    }
}

/// Why an offline player name is rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    /// Not 3 to 16 characters.
    Length,
    /// Something other than letters, digits and `_`.
    Characters,
}

/// Validates an offline player name (`^[A-Za-z0-9_]{3,16}$`, the rule of `hermes-auth`).
pub fn check_offline_name(name: &str) -> Result<(), NameProblem> {
    if name.is_empty() {
        Err(NameProblem::Empty)
    } else if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Err(NameProblem::Characters)
    } else if !(3..=16).contains(&name.len()) {
        Err(NameProblem::Length)
    } else {
        Ok(())
    }
}

impl NameProblem {
    fn message_id(self) -> &'static str {
        match self {
            NameProblem::Empty => "offline-name-rule",
            NameProblem::Length => "offline-name-length",
            NameProblem::Characters => "offline-name-characters",
        }
    }
}

// ------------------------------------------------------------------------------------ heads

/// Player head (front face + hat): the shared, cached head of [`crate::ui::skin_view::head_for`], so
/// the switcher, the offline dialog, the rail and the accounts screen always match.
pub fn account_head(skin_url: Option<&str>, uuid: uuid::Uuid, side: f32, cx: &mut App) -> AnyElement {
    crate::ui::skin_view::head_for(skin_url, uuid, side, cx)
}

// ------------------------------------------------------------------------------------ dialog state

/// "Play offline" / "Create offline profile" dialog.
pub struct OfflineDialog {
    /// Instance to launch (`id`, `name`); `None` creates an offline profile.
    instance: Option<(String, String)>,
    input: Entity<InputState>,
    save: bool,
    _subs: Vec<Subscription>,
}

impl OfflineDialog {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe(&input, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        Self { instance: None, input, save: false, _subs: vec![sub] }
    }
}

fn offline_allowed(cx: &App) -> bool {
    let services = Services::get(cx);
    services.mock || services.accounts.as_ref().is_some_and(|m| m.offline_allowed())
}

impl HermesApp {
    fn offline_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<OfflineDialog> {
        let fresh = self.screen_existing::<OfflineDialog>(cx).is_none();
        let dlg = self.screen::<OfflineDialog>(cx, |cx| cx.new(|cx| OfflineDialog::new(window, cx)));
        if fresh {
            // Enter submits (the subscription lives as long as the dialog state).
            let input = dlg.read(cx).input.clone();
            let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit_offline_dialog(window, cx);
                }
            });
            dlg.update(cx, |d, _| d._subs.push(sub));
        }
        dlg
    }

    fn open_offline_dialog(
        &mut self,
        instance: Option<(String, String)>,
        prefill: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dlg = self.offline_dialog(window, cx);
        let placeholder = t(cx, "offline-name-placeholder");
        dlg.update(cx, |d, cx| {
            d.instance = instance;
            d.save = false;
            d.input.update(cx, |i, cx| {
                i.set_placeholder(placeholder, window, cx);
                i.set_value(prefill, window, cx);
                i.focus(window, cx);
            });
            cx.notify();
        });
        self.menu = None;
        self.overlay = Overlay::OfflinePlay;
        cx.notify();
    }

    /// "Play offline": plays at once with an active offline profile, otherwise asks for the name.
    pub fn play_offline(&mut self, instance_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let models = AppModels::get(cx);
        let name = models.instances.read(cx).get(instance_id).map(|i| i.name.clone()).unwrap_or_default();
        let plan = offline_play_plan(models.accounts.read(cx).default_account());
        match plan {
            OfflinePlay::Direct => {
                let opts = LaunchOptions { offline: true, ..Default::default() };
                models.sessions.update(cx, |s, cx| s.play(instance_id, opts, cx));
            }
            OfflinePlay::Ask { prefill } => {
                self.open_offline_dialog(Some((instance_id.to_owned(), name)), prefill, window, cx)
            }
        }
    }

    /// "Create offline profile" (switcher, command palette).
    pub fn create_offline_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_offline_dialog(None, String::new(), window, cx);
    }

    /// "Add Microsoft account": opens the login flow on the accounts screen.
    pub fn add_microsoft_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Accounts, cx);
        let st = self.screen::<crate::ui::accounts_view::AccountsState>(cx, |cx| {
            let app = cx.entity().downgrade();
            cx.new(|cx| crate::ui::accounts_view::AccountsState::new(app, window, cx))
        });
        st.update(cx, |s, cx| s.start_microsoft(cx));
    }

    /// Makes `id` the default account (used by Play everywhere).
    pub fn switch_account(&mut self, id: &str, cx: &mut Context<Self>) {
        let accounts = AppModels::get(cx).accounts;
        let Some(name) = display_name(&accounts.read(cx).accounts, id) else { return };
        if accounts.read(cx).default.as_deref() == Some(id) {
            return;
        }
        accounts.update(cx, |s, cx| s.set_default(id, cx));
        AppModels::get(cx)
            .toasts
            .update(cx, |t, cx| t.info(Message::new("switcher-switched").arg("name", name.to_string()), cx));
    }

    /// The account switcher menu (rail avatar).
    pub fn open_account_switcher(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (entries, ms_available) = {
            let s = AppModels::get(cx).accounts.read(cx);
            (switcher_entries(&s.accounts, s.default.as_deref()), s.microsoft_available)
        };
        let mut menu = vec![MenuEntry::Header(t(cx, "switcher-title"))];
        if entries.is_empty() {
            menu.push(MenuEntry::Header(t(cx, "switcher-empty")));
        }
        for e in entries {
            let detail =
                t(cx, if e.kind == AccountKind::Microsoft { "switcher-microsoft" } else { "switcher-offline" });
            let id = e.id.clone();
            menu.push(MenuEntry::Account {
                name: e.name.into(),
                detail,
                skin_url: e.skin_url,
                uuid: e.uuid,
                active: e.active,
                action: Rc::new(move |this: &mut HermesApp, _: &mut Window, cx: &mut Context<HermesApp>| {
                    this.switch_account(&id, cx)
                }),
            });
        }
        menu.push(MenuEntry::Separator);
        menu.push(
            MenuEntry::item(IconName::UserPlus, t(cx, "switcher-add-microsoft"), |this, w, cx| {
                this.add_microsoft_account(w, cx)
            })
            .disabled(!ms_available),
        );
        menu.push(MenuEntry::item(IconName::UserRoundPlus, t(cx, "switcher-create-offline"), |this, w, cx| {
            this.create_offline_profile(w, cx)
        }));
        menu.push(MenuEntry::item(IconName::UserCog, t(cx, "switcher-manage"), |this, _, cx| {
            this.navigate(Route::Accounts, cx)
        }));
        self.open_menu(position, menu, cx);
    }

    fn submit_offline_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dlg) = self.screen_existing::<OfflineDialog>(cx) else { return };
        if self.overlay != Overlay::OfflinePlay {
            return;
        }
        let (instance, name, save) = {
            let d = dlg.read(cx);
            (d.instance.clone(), d.input.read(cx).value().trim().to_string(), d.save)
        };
        if check_offline_name(&name).is_err() || !offline_allowed(cx) {
            return;
        }
        let models = AppModels::get(cx);
        let exists =
            models.accounts.read(cx).accounts.iter().any(|a| a.kind == AccountKind::Offline && a.profile.name == name);
        match instance {
            Some((id, _)) => {
                if save && !exists {
                    models.accounts.update(cx, |s, cx| s.add_offline_profile(&name, false, false, cx));
                }
                let opts = LaunchOptions { offline: true, offline_name: Some(name), ..Default::default() };
                models.sessions.update(cx, |s, cx| s.play(&id, opts, cx));
            }
            None => {
                // A new profile becomes the active account (that is why it was created here).
                models.accounts.update(cx, |s, cx| s.add_offline_profile(&name, false, true, cx));
            }
        }
        self.close_overlay(window, cx);
    }

    /// The dialog (drawn as an overlay while `Overlay::OfflinePlay` is open).
    pub fn render_offline_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let dlg = self.offline_dialog(window, cx);
        let (instance, input, save) = {
            let d = dlg.read(cx);
            (d.instance.clone(), d.input.clone(), d.save)
        };
        let name = input.read(cx).value().trim().to_string();
        let check = check_offline_name(&name);
        let allowed = offline_allowed(cx);
        let profiles: Vec<SwitcherEntry> = {
            let s = AppModels::get(cx).accounts.read(cx);
            switcher_entries(&s.accounts, s.default.as_deref())
                .into_iter()
                .filter(|e| e.kind == AccountKind::Offline)
                .collect()
        };
        let existing = profiles.iter().any(|p| p.name == name);
        let play_mode = instance.is_some();
        let valid = check.is_ok() && allowed;

        let (title, desc) = match &instance {
            Some((_, inst)) => {
                (t(cx, "offline-play-title"), ta(cx, "offline-play-desc", crate::args![("instance", inst.clone())]))
            }
            None => (t(cx, "offline-create-title"), t(cx, "offline-create-desc")),
        };
        let rule: AnyElement = match check {
            Ok(()) => div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(c.success)
                .child(icon(IconName::CircleCheck, 13., c.success))
                .child(t(cx, "offline-name-ok"))
                .into_any_element(),
            Err(NameProblem::Empty) => {
                div().text_size(px(12.)).text_color(c.muted).child(t(cx, "offline-name-rule")).into_any_element()
            }
            Err(p) => div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(c.danger)
                .child(icon(IconName::CircleX, 13., c.danger))
                .child(t(cx, p.message_id()))
                .into_any_element(),
        };

        let profile_rows: Vec<AnyElement> = profiles
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                let picked = p.name == name;
                let head = account_head(p.skin_url.as_deref(), p.uuid, 20., cx);
                let pname = p.name.clone();
                let input = input.clone();
                let el = div()
                    .id(("offline-profile", i))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(34.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if picked { c.accent } else { gpui_kit::transparent_black() })
                    .when(picked, |d| d.bg(c.accent_soft))
                    .cursor_pointer()
                    .hover(move |s| s.bg(c.surface2))
                    .child(div().flex_none().size(px(20.)).rounded(px(3.)).overflow_hidden().child(head))
                    .child(div().flex_1().min_w_0().truncate().child(p.name.clone()))
                    .when(p.active, |d| {
                        d.child(div().text_size(px(11.)).text_color(c.muted).child(t(cx, "offline-profile-active")))
                    })
                    .when(picked, |d| d.child(icon(IconName::Check, 14., c.accent)));
                activatable(el, cx, move |_, w, cx| {
                    let v = pname.clone();
                    input.update(cx, |s, cx| s.set_value(v, w, cx));
                })
                .into_any_element()
            })
            .collect();
        let has_profiles = !profile_rows.is_empty();

        let dlg_save = dlg.clone();
        let save_row = (play_mode && !existing).then(|| {
            checkbox("offline-save", t(cx, "offline-save-profile"), save, None, cx, move |_, on, _, cx| {
                dlg_save.update(cx, |d, cx| {
                    d.save = on;
                    cx.notify();
                })
            })
        });

        let primary_label = if play_mode { t(cx, "action-play") } else { t(cx, "offline-create-action") };
        let primary = button(
            "offline-submit",
            ButtonKind::Primary,
            Some(if play_mode { IconName::Play } else { IconName::UserRoundPlus }),
            primary_label,
            false,
            cx,
        )
        .when(!valid, |d| d.opacity(0.5).cursor_default());
        let primary = activatable(primary, cx, |this, w, cx| this.submit_offline_dialog(w, cx));
        let cancel = activatable(
            button("offline-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), false, cx),
            cx,
            |this, w, cx| this.close_overlay(w, cx),
        );

        let mono = cx.global::<crate::theme::ActiveTheme>().fonts.mono.clone();
        let uuid = (check.is_ok()).then(|| hermes_auth::offline_uuid(&name).hyphenated().to_string());
        let not_allowed = (!allowed).then(|| {
            cx.global::<I18n>().message(&hermes_core::Localize::message(&hermes_auth::AuthError::OfflineNotAllowed))
        });

        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(20.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon(if play_mode { IconName::WifiOff } else { IconName::UserRoundPlus }, 18., c.accent))
                    .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title)),
            )
            .child(div().text_size(px(12.)).text_color(c.muted).child(desc))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field_label(t(cx, "offline-name-label"), &c))
                    .child(Input::new(&input).prefix(icon(IconName::User, 14., c.muted)))
                    .child(rule)
                    .when_some(uuid, |d, u| {
                        d.child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .text_size(px(11.))
                                .text_color(c.subtle)
                                .child(t(cx, "offline-uuid"))
                                .child(div().font_family(mono).child(u)),
                        )
                    }),
            )
            .when(has_profiles, |d| {
                d.child(
                    div().flex().flex_col().gap(px(4.)).child(section_label(t(cx, "offline-profiles"), &c)).child(
                        div()
                            .id("offline-profiles")
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .max_h(px(150.))
                            .overflow_y_scroll()
                            .children(profile_rows),
                    ),
                )
            })
            .when_some(save_row, |d, r| d.child(r))
            .when_some(not_allowed, |d, m| d.child(banner(Tone::Danger, m.into(), None, &c)))
            .child(div().flex().justify_end().gap(px(8.)).pt(px(4.)).child(cancel).child(primary));
        modal("offline-dialog", 440., body, cx, |this, w, cx| this.close_overlay(w, cx))
    }
}

/// Player name of the account `id`.
pub fn display_name(accounts: &[AccountInfo], id: &str) -> Option<SharedString> {
    accounts.iter().find(|a| a.id == id).map(|a| a.profile.name.clone().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermes_auth::AccountStatus;
    use hermes_core::PlayerProfile;

    fn acc(id: &str, name: &str, kind: AccountKind) -> AccountInfo {
        AccountInfo {
            id: id.into(),
            kind,
            profile: PlayerProfile { uuid: hermes_auth::offline_uuid(name), name: name.into() },
            status: AccountStatus::Ok,
            owns_game: kind == AccountKind::Microsoft,
            owns_bedrock: None,
            ownership_checked_at: None,
            token_expires_at: None,
            added_at: time::OffsetDateTime::UNIX_EPOCH,
            last_used: None,
            skin_url: None,
            skin_variant: None,
        }
    }

    fn sample() -> Vec<AccountInfo> {
        vec![
            acc("o1", "Alt_One", AccountKind::Offline),
            acc("m1", "Bruno_MC", AccountKind::Microsoft),
            acc("o2", "Builder", AccountKind::Offline),
            acc("m2", "brunoAlt", AccountKind::Microsoft),
        ]
    }

    #[test]
    fn rows_follow_the_user_order_and_the_default_is_active() {
        let rows = switcher_entries(&sample(), Some("o2"));
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["o1", "m1", "o2", "m2"], "no grouping by kind: registry order wins");
        let active: Vec<&str> = rows.iter().filter(|r| r.active).map(|r| r.id.as_str()).collect();
        assert_eq!(active, ["o2"]);
        assert!(switcher_entries(&sample(), None).iter().all(|r| !r.active));
        assert!(switcher_entries(&sample(), Some("gone")).iter().all(|r| !r.active));
        assert!(switcher_entries(&[], Some("m1")).is_empty());
    }

    #[test]
    fn switching_moves_the_check_mark() {
        let accounts = sample();
        let mut default = Some("m1".to_string());
        assert_eq!(
            offline_play_plan(accounts.iter().find(|a| Some(&a.id) == default.as_ref())),
            OfflinePlay::Ask { prefill: "Bruno_MC".into() }
        );
        // Switch to an offline profile: Play offline no longer asks.
        default = Some("o1".into());
        let rows = switcher_entries(&accounts, default.as_deref());
        assert_eq!(rows.iter().find(|r| r.active).map(|r| r.name.as_str()), Some("Alt_One"));
        assert_eq!(offline_play_plan(accounts.iter().find(|a| Some(&a.id) == default.as_ref())), OfflinePlay::Direct);
        assert_eq!(display_name(&accounts, "o1").as_deref(), Some("Alt_One"));
        assert_eq!(display_name(&accounts, "nope"), None);
    }

    #[test]
    fn offline_play_without_accounts_asks_with_an_empty_name() {
        assert_eq!(offline_play_plan(None), OfflinePlay::Ask { prefill: String::new() });
    }

    #[test]
    fn username_validation() {
        for ok in ["abc", "Steve", "Player_123", "ABCDEFGHIJKLMNOP", "___"] {
            assert_eq!(check_offline_name(ok), Ok(()), "{ok}");
        }
        assert_eq!(check_offline_name(""), Err(NameProblem::Empty));
        assert_eq!(check_offline_name("ab"), Err(NameProblem::Length));
        assert_eq!(check_offline_name("ABCDEFGHIJKLMNOPQ"), Err(NameProblem::Length));
        for bad in ["with space", "dash-name", "ação", "emoji😀", "dot.name"] {
            assert_eq!(check_offline_name(bad), Err(NameProblem::Characters), "{bad}");
        }
    }

    #[test]
    fn validation_matches_hermes_auth() {
        for name in ["", "ab", "abc", "Steve", "a b", "ABCDEFGHIJKLMNOPQ", "ação", "x_y_z", "1234567890123456"] {
            assert_eq!(check_offline_name(name).is_ok(), hermes_auth::is_valid_offline_name(name), "{name:?}");
        }
    }
}
