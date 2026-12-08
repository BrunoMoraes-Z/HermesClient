//! Group management in the Library: the group header menu (right click or the "…" button), inline
//! rename and "New group" (Enter saves, Esc cancels), "Collapse all"/"Expand all" and "Delete
//! group" with a confirmation dialog. Deleting a group never deletes its instances: they move to
//! "Ungrouped".

use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use hermes_core::Message;
use hermes_instance::GROUP_NAME_MAX;
use hermes_store::LibraryGroupBy;

use crate::app::{HermesApp, Overlay, Route};
use crate::i18n::{t, ta};
use crate::model::Group;
use crate::services::AppModels;
use crate::services::toasts::ToastKind;
use crate::theme::colors;
use crate::ui::kit::{activatable, modal};
use crate::ui::menu::MenuEntry;
use crate::ui::widgets::{ButtonKind, button, icon};

/// Why a group name typed in the header is rejected (checked while typing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupNameProblem {
    Empty,
    TooLong,
    ControlChars,
    Duplicate,
}

impl GroupNameProblem {
    pub fn message(self) -> Message {
        match self {
            Self::Empty => Message::new("library-group-name-empty"),
            Self::TooLong => Message::new("library-group-name-too-long").arg("max", GROUP_NAME_MAX as u32),
            Self::ControlChars => Message::new("library-group-name-invalid"),
            Self::Duplicate => Message::new("library-group-name-duplicate"),
        }
    }
}

/// Validates a group name against the existing groups (`editing` = the group being renamed, which
/// may keep its own name). Same rules as `hermes_instance::validate_group_name` plus uniqueness
/// (case-insensitive). Returns the trimmed name.
pub fn check_group_name(raw: &str, groups: &[Group], editing: Option<&str>) -> Result<String, GroupNameProblem> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(GroupNameProblem::Empty);
    }
    if name.chars().count() > GROUP_NAME_MAX {
        return Err(GroupNameProblem::TooLong);
    }
    if name.chars().any(char::is_control) {
        return Err(GroupNameProblem::ControlChars);
    }
    let lower = name.to_lowercase();
    let taken = groups
        .iter()
        .filter(|g| !g.id.is_empty() && Some(g.id.as_str()) != editing)
        .any(|g| g.name.trim().to_lowercase() == lower);
    if taken {
        return Err(GroupNameProblem::Duplicate);
    }
    Ok(name.to_owned())
}

/// What the inline header editor is editing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupEdit {
    Rename(String),
    New,
}

/// Group pending deletion (confirmation dialog).
#[derive(Debug, Clone)]
pub struct PendingDelete {
    pub id: String,
    pub name: String,
    pub count: usize,
}

/// Screen-local state of the group editor and the delete dialog.
pub struct GroupUi {
    pub editing: Option<GroupEdit>,
    pub input: Entity<InputState>,
    _subs: Vec<Subscription>,
}

impl GroupUi {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe(&input, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        Self { editing: None, input, _subs: vec![sub] }
    }
}

/// Instances of `group` (`""` = ungrouped).
fn member_ids(group: &str, cx: &gpui_kit::App) -> Vec<(String, String)> {
    AppModels::get(cx)
        .instances
        .read(cx)
        .instances
        .iter()
        .filter(|i| i.group == group)
        .map(|i| (i.id.clone(), i.name.clone()))
        .collect()
}

impl HermesApp {
    pub fn group_ui(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<GroupUi> {
        let fresh = self.screen_existing::<GroupUi>(cx).is_none();
        let ui = self.screen::<GroupUi>(cx, |cx| cx.new(|cx| GroupUi::new(window, cx)));
        if fresh {
            // Enter saves; leaving the field saves a valid name and drops an invalid one.
            let input = ui.read(cx).input.clone();
            let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.commit_group_edit(false, window, cx),
                InputEvent::Blur => this.commit_group_edit(true, window, cx),
                _ => {}
            });
            ui.update(cx, |u, _| u._subs.push(sub));
        }
        ui
    }

    /// The group being edited in a header, if any.
    pub fn group_editing(&self, cx: &gpui_kit::App) -> Option<GroupEdit> {
        self.screen_existing::<GroupUi>(cx).and_then(|u| u.read(cx).editing.clone())
    }

    fn start_group_edit(&mut self, edit: GroupEdit, value: String, window: &mut Window, cx: &mut Context<Self>) {
        let ui = self.group_ui(window, cx);
        let placeholder = t(cx, "library-group-name-placeholder");
        ui.update(cx, |u, cx| {
            u.editing = Some(edit);
            u.input.update(cx, |i, cx| {
                i.set_placeholder(placeholder, window, cx);
                i.set_value(value, window, cx);
                i.focus(window, cx);
                i.select_all(window, cx);
            });
            cx.notify();
        });
        cx.notify();
    }

    /// Inline rename in the group header.
    pub fn start_group_rename(&mut self, group: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) =
            AppModels::get(cx).instances.read(cx).groups.iter().find(|g| g.id == group).map(|g| g.name.clone())
        else {
            return;
        };
        if group.is_empty() {
            return;
        }
        self.start_group_edit(GroupEdit::Rename(group.to_owned()), name, window, cx);
    }

    /// "New group": an editable header at the top of the library (switches to "Group: Groups").
    pub fn start_new_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.history.current, Route::Library) {
            self.navigate(Route::Library, cx);
        }
        let settings = cx.global_mut::<crate::settings::AppSettings>();
        if settings.config.library.group_by != LibraryGroupBy::Group {
            settings.config.library.group_by = LibraryGroupBy::Group;
            crate::settings::AppSettings::save(cx);
        }
        self.start_group_edit(GroupEdit::New, String::new(), window, cx);
    }

    pub fn cancel_group_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ui) = self.screen_existing::<GroupUi>(cx) else { return };
        if ui.read(cx).editing.is_none() {
            return;
        }
        ui.update(cx, |u, cx| {
            u.editing = None;
            cx.notify();
        });
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Saves the header editor. An invalid name keeps the editor open with the reason, unless the
    /// field lost focus (`on_blur`), which drops the edit.
    fn commit_group_edit(&mut self, on_blur: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ui) = self.screen_existing::<GroupUi>(cx) else { return };
        let Some(edit) = ui.read(cx).editing.clone() else { return };
        let raw = ui.read(cx).input.read(cx).value().to_string();
        let instances = AppModels::get(cx).instances;
        let groups = instances.read(cx).groups.clone();
        let current = match &edit {
            GroupEdit::Rename(id) => groups.iter().find(|g| &g.id == id).map(|g| g.name.clone()),
            GroupEdit::New => None,
        };
        let editing_id = match &edit {
            GroupEdit::Rename(id) => Some(id.as_str()),
            GroupEdit::New => None,
        };
        match check_group_name(&raw, &groups, editing_id) {
            Ok(name) => {
                ui.update(cx, |u, _| u.editing = None);
                match edit {
                    GroupEdit::Rename(id) if current.as_deref() != Some(name.as_str()) => {
                        instances.update(cx, |l, cx| l.rename_group(&id, name, cx));
                    }
                    GroupEdit::Rename(_) => {}
                    GroupEdit::New => instances.update(cx, |l, cx| l.create_group(name, None, cx)),
                }
                if !on_blur {
                    self.focus.focus(window, cx);
                }
            }
            Err(_) if on_blur => ui.update(cx, |u, _| u.editing = None),
            Err(_) => {} // the editor shows why
        }
        cx.notify();
    }

    /// Context menu of a group header (`""` = the implicit "Ungrouped" section).
    pub fn group_menu(&self, group: &str, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let groups = AppModels::get(cx).instances.read(cx).groups.clone();
        let any_expanded = groups.iter().any(|g| !g.collapsed);
        let mut entries = Vec::new();
        if !group.is_empty() {
            let g1 = group.to_owned();
            entries.push(MenuEntry::item(IconName::FolderPen, t(cx, "library-group-rename"), move |this, w, cx| {
                this.start_group_rename(&g1, w, cx)
            }));
        }
        entries.push(MenuEntry::item(IconName::FolderPlus, t(cx, "library-new-group"), |this, w, cx| {
            this.start_new_group(w, cx)
        }));
        entries.push(MenuEntry::Separator);
        entries.push(
            MenuEntry::item(IconName::ChevronsDownUp, t(cx, "library-collapse-all"), |_, _, cx| {
                set_all_collapsed(true, cx)
            })
            .disabled(!any_expanded),
        );
        entries.push(
            MenuEntry::item(IconName::ChevronsUpDown, t(cx, "library-expand-all"), |_, _, cx| {
                set_all_collapsed(false, cx)
            })
            .disabled(groups.iter().all(|g| !g.collapsed)),
        );
        if !group.is_empty() {
            let g2 = group.to_owned();
            entries.push(MenuEntry::Separator);
            entries.push(
                MenuEntry::item(IconName::Trash, t(cx, "library-group-delete"), move |this, _, cx| {
                    this.request_delete_group(&g2, cx)
                })
                .danger(),
            );
        }
        entries
    }

    pub fn open_group_menu(&mut self, group: &str, position: Point<Pixels>, cx: &mut Context<Self>) {
        let entries = self.group_menu(group, cx);
        self.open_menu(position, entries, cx);
    }

    /// A member held by an exclusive job (install, update, loader change) could rewrite its
    /// `instance.toml` with the old group: refuse and say which one. A running game never writes
    /// `instance.toml`, so it does not block.
    fn busy_member(&self, group: &str, cx: &mut Context<Self>) -> Option<String> {
        let jobs = AppModels::get(cx).jobs;
        member_ids(group, cx).into_iter().find(|(id, _)| jobs.read(cx).is_locked(id)).map(|(_, name)| name)
    }

    fn toast_group_busy(&self, group_name: &str, instance: String, cx: &mut Context<Self>) {
        let msg = Message::new("toast-group-busy").arg("name", group_name.to_owned()).arg("instance", instance);
        AppModels::get(cx).toasts.update(cx, |t, cx| t.push(ToastKind::Warning, msg, None, cx));
    }

    /// Opens the delete confirmation (or explains why the group cannot be deleted now).
    pub fn request_delete_group(&mut self, group: &str, cx: &mut Context<Self>) {
        if group.is_empty() {
            return;
        }
        let Some(name) =
            AppModels::get(cx).instances.read(cx).groups.iter().find(|g| g.id == group).map(|g| g.name.clone())
        else {
            return;
        };
        if let Some(busy) = self.busy_member(group, cx) {
            self.toast_group_busy(&name, busy, cx);
            return;
        }
        let count = member_ids(group, cx).len();
        self.pending_group_delete = Some(PendingDelete { id: group.to_owned(), name, count });
        self.overlay = Overlay::DeleteGroup;
        cx.notify();
    }

    fn confirm_delete_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.pending_group_delete.clone() else { return };
        if let Some(busy) = self.busy_member(&p.id, cx) {
            self.toast_group_busy(&p.name, busy, cx);
        } else {
            AppModels::get(cx).instances.update(cx, |l, cx| l.delete_group(&p.id, cx));
        }
        self.close_delete_group(window, cx);
    }

    fn close_delete_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_group_delete = None;
        self.close_overlay(window, cx);
    }

    /// Confirmation dialog of "Delete group" (drawn while `Overlay::DeleteGroup` is open).
    pub fn render_delete_group_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let Some(p) = self.pending_group_delete.clone() else { return div().into_any_element() };
        let title = ta(cx, "library-group-delete-title", crate::args![("name", p.name.clone())]);
        let body = ta(cx, "library-group-delete-body", crate::args![("count", p.count as i64)]);
        let cancel = activatable(
            button("group-delete-cancel", ButtonKind::Ghost, None, t(cx, "action-cancel"), false, cx),
            cx,
            |this, w, cx| this.close_delete_group(w, cx),
        );
        let confirm = activatable(
            button(
                "group-delete-confirm",
                ButtonKind::Danger,
                Some(IconName::Trash),
                t(cx, "library-group-delete-action"),
                false,
                cx,
            ),
            cx,
            |this, w, cx| this.confirm_delete_group(w, cx),
        );
        let content = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(20.))
            .child(div().flex().items_center().gap(px(10.)).child(icon(IconName::Trash, 18., c.danger)).child(
                div().flex_1().min_w_0().truncate().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title),
            ))
            .child(div().text_color(c.muted).child(body))
            .child(div().flex().justify_end().gap(px(8.)).pt(px(4.)).child(cancel).child(confirm));
        modal("group-delete", 420., content, cx, |this, w, cx| this.close_delete_group(w, cx))
    }

    /// The inline name editor of a group header (rename or new group), with the validation result.
    pub fn render_group_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let ui = self.group_ui(window, cx);
        let (input, edit) = {
            let u = ui.read(cx);
            (u.input.clone(), u.editing.clone())
        };
        let groups = AppModels::get(cx).instances.read(cx).groups.clone();
        let editing_id = match &edit {
            Some(GroupEdit::Rename(id)) => Some(id.as_str()),
            _ => None,
        };
        let problem = check_group_name(input.read(cx).value().as_ref(), &groups, editing_id).err();
        // An empty field is only a hint, not an error.
        let error = problem.filter(|p| *p != GroupNameProblem::Empty).map(|p| {
            let i18n = cx.global::<crate::i18n::I18n>();
            SharedString::from(i18n.message(&p.message()))
        });
        let hint = t(cx, "library-group-edit-hint");
        div()
            .id("group-editor")
            .flex()
            .items_center()
            .gap(px(10.))
            .min_w_0()
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, w, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel_group_edit(w, cx);
                }
            }))
            .child(div().w(px(280.)).flex_none().child(Input::new(&input).small()))
            .map(|d| match error {
                Some(e) => d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .min_w_0()
                        .text_size(px(12.))
                        .text_color(c.danger)
                        .child(icon(IconName::CircleX, 13., c.danger))
                        .child(div().truncate().child(e)),
                ),
                None => d.child(div().text_size(px(12.)).text_color(c.subtle).truncate().child(hint)),
            })
            .into_any_element()
    }
}

/// Collapses or expands every group (the "Ungrouped" section included).
fn set_all_collapsed(collapsed: bool, cx: &mut Context<HermesApp>) {
    let instances = AppModels::get(cx).instances;
    let ids: Vec<String> =
        instances.read(cx).groups.iter().filter(|g| g.collapsed != collapsed).map(|g| g.id.clone()).collect();
    instances.update(cx, |l, cx| {
        for id in ids {
            l.set_group_collapsed(&id, collapsed, cx);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups() -> Vec<Group> {
        vec![
            Group { id: "tech".into(), name: "Technology".into(), collapsed: false },
            Group { id: "adv".into(), name: "Adventure & RPG".into(), collapsed: true },
            Group { id: String::new(), name: String::new(), collapsed: false },
        ]
    }

    #[test]
    fn group_names_are_trimmed_and_unique() {
        let g = groups();
        assert_eq!(check_group_name("  Modpacks ", &g, None), Ok("Modpacks".into()));
        assert_eq!(check_group_name("technology", &g, None), Err(GroupNameProblem::Duplicate));
        // A group may keep its own name (or change its case) while renaming.
        assert_eq!(check_group_name("TECHNOLOGY", &g, Some("tech")), Ok("TECHNOLOGY".into()));
        assert_eq!(check_group_name("adventure & rpg", &g, Some("tech")), Err(GroupNameProblem::Duplicate));
        // The implicit "Ungrouped" section has no name and never collides.
        assert!(check_group_name("Ungrouped", &g, None).is_ok());
    }

    #[test]
    fn group_names_are_validated() {
        let g = groups();
        assert_eq!(check_group_name("   ", &g, None), Err(GroupNameProblem::Empty));
        assert_eq!(check_group_name(&"x".repeat(GROUP_NAME_MAX + 1), &g, None), Err(GroupNameProblem::TooLong));
        assert!(check_group_name(&"x".repeat(GROUP_NAME_MAX), &g, None).is_ok());
        assert_eq!(check_group_name("a\tb", &g, None), Err(GroupNameProblem::ControlChars));
    }
}
