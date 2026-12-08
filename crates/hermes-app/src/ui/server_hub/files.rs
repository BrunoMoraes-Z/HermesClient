//! Files tab (frames 23, 24, 34): breadcrumb, sortable table with multi-selection and a batch
//! bar, uploads (button and drag and drop) and downloads as cancellable jobs, new file/folder,
//! rename/move, copy, compress/decompress, delete with confirmation, and the text editor (save
//! with Ctrl+S, unsaved-changes guard, size limit).

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, ExternalPaths, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use hermes_core::Message;
use hermes_core::jobs::JobKind;
use hermes_servers::panel::{BackupRequest, FileObject, RemotePath};
use hermes_servers::{PanelClient, PanelConfig};

use super::panel::{Load, PanelPage};
use super::{Dialog, Pending, PromptKind, btn};
use crate::app::HermesApp;
use crate::i18n::{t, ta};
use crate::services::server_hub::logic::{self, Editability, FileColumn, FileSelection, FileSort};
use crate::services::server_hub::{self as hub, HubError};
use crate::services::{AppModels, JobRequest};
use crate::theme::colors;
use crate::ui::kit::{activatable, check_box, format_bytes};
use crate::ui::menu::MenuEntry;
use crate::ui::widgets::{ButtonKind, icon, keycap};

/// Largest file opened in the text editor.
pub const EDIT_LIMIT: u64 = 4 * 1024 * 1024;

pub struct EditorDoc {
    pub path: RemotePath,
    pub state: Option<Entity<EditorState>>,
    pub original: String,
    pub size: u64,
    pub loading: bool,
    pub saving: bool,
    pub error: Option<HubError>,
    _sub: Option<Subscription>,
}

pub struct FilesState {
    pub dir: RemotePath,
    pub listing: Load<Vec<FileObject>>,
    pub sort: FileSort,
    pub selection: FileSelection,
    pub filter: Entity<InputState>,
    pub editor: Option<EditorDoc>,
    loaded_dir: Option<RemotePath>,
}

impl FilesState {
    pub fn new(window: &mut Window, cx: &mut Context<PanelPage>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx));
        let ph = t(cx, "hub-files-filter");
        filter.update(cx, |i, cx| i.set_placeholder(ph, window, cx));
        cx.subscribe(&filter, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            dir: RemotePath::root(),
            listing: Load::Idle,
            sort: FileSort::default(),
            selection: FileSelection::default(),
            filter,
            editor: None,
            loaded_dir: None,
        }
    }

    /// Whether the editor holds changes that were not saved.
    pub fn editor_dirty(&self, cx: &App) -> bool {
        self.editor.as_ref().is_some_and(|e| {
            !e.loading && e.state.as_ref().is_some_and(|s| s.read(cx).value().as_ref() != e.original.as_str())
        })
    }

    pub fn files(&self) -> &[FileObject] {
        self.listing.ready().map(Vec::as_slice).unwrap_or(&[])
    }
}

impl PanelPage {
    /// Lists `dir` (and makes it the current folder).
    pub fn load_dir(&mut self, dir: RemotePath, cx: &mut Context<Self>) {
        if self.files.dir != dir {
            self.files.selection.clear();
        }
        self.files.dir = dir.clone();
        self.files.loaded_dir = Some(dir.clone());
        if Self::mock(cx) {
            let mut list = hub::mock::files(dir.as_str());
            logic::sort_files(&mut list, self.files.sort);
            self.files.listing = Load::Ready(list);
            if std::env::var("HERMES_MOCK_HUB").is_ok_and(|v| v == "files-selected") {
                self.files.selection.toggle("ChestShop-3.12.2.jar");
                self.files.selection.toggle("EssentialsX-2.21.0.jar");
            }
            cx.notify();
            return;
        }
        self.files.listing = Load::Loading;
        let d = dir.clone();
        self.request(
            cx,
            move |c, id| async move { c.list_files(&id, &d).await },
            move |s, r, _| {
                if s.files.dir != dir {
                    return;
                }
                s.files.listing = match r {
                    Ok(mut list) => {
                        logic::sort_files(&mut list, s.files.sort);
                        s.files.selection.retain_existing(&list);
                        Load::Ready(list)
                    }
                    Err(e) => Load::Failed(e),
                };
            },
        );
        cx.notify();
    }

    pub fn reload_dir(&mut self, cx: &mut Context<Self>) {
        let d = self.files.dir.clone();
        self.load_dir(d, cx);
    }

    fn set_sort(&mut self, column: FileColumn, cx: &mut Context<Self>) {
        self.files.sort = self.files.sort.toggle(column);
        if let Load::Ready(list) = &mut self.files.listing {
            logic::sort_files(list, self.files.sort);
        }
        cx.notify();
    }

    /// Opens a text file in the editor.
    pub fn open_file(&mut self, file: &FileObject, window: &mut Window, cx: &mut Context<Self>) {
        match logic::editability(file, EDIT_LIMIT) {
            Editability::Editable => {}
            Editability::TooLarge => {
                super::toast_info(Message::new("hub-file-too-large").arg("limit", format_bytes(EDIT_LIMIT, cx)), cx);
                return;
            }
            Editability::Binary => {
                super::toast_info(Message::new("hub-file-binary"), cx);
                return;
            }
        }
        let Ok(path) = self.files.dir.join(&file.name) else { return };
        self.files.editor = Some(EditorDoc {
            path: path.clone(),
            state: None,
            original: String::new(),
            size: file.size,
            loading: true,
            saving: false,
            error: None,
            _sub: None,
        });
        let language = logic::language_of(&file.name);
        if Self::mock(cx) {
            let text = hub::mock::file_text(path.as_str());
            self.install_editor(text, language, window, cx);
            return;
        }
        let (Some(client), Some(id)) = (self.client.clone(), self.id()) else { return };
        let p = path.clone();
        let task = crate::rt::spawn(cx, async move { client.read_text_file(&id, &p).await });
        let job = cx.spawn_in(window, async move |this, cx| {
            let r = task.await;
            let _ = this.update_in(cx, |s, window, cx| match r {
                Ok(Ok(text)) => s.install_editor(text, language, window, cx),
                Ok(Err(e)) => {
                    if let Some(ed) = &mut s.files.editor {
                        ed.loading = false;
                        ed.error = Some((&e).into());
                    }
                    cx.notify();
                }
                Err(e) => {
                    if let Some(ed) = &mut s.files.editor {
                        ed.loading = false;
                        ed.error = Some(HubError::internal(e));
                    }
                    cx.notify();
                }
            });
        });
        self.tasks.push(job);
        cx.notify();
    }

    fn install_editor(&mut self, text: String, language: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let state = cx.new(|cx| {
            let mut s = EditorState::new(window, cx).language(language).line_number(true);
            s.set_value(text.clone(), window, cx);
            s
        });
        let sub = cx.observe(&state, |_, _, cx| cx.notify());
        if let Some(ed) = &mut self.files.editor {
            ed.state = Some(state);
            ed.original = text;
            ed.loading = false;
            ed._sub = Some(sub);
        }
        if std::env::var("HERMES_MOCK_HUB").is_ok_and(|v| v == "editor-dirty")
            && let Some(st) = self.files.editor.as_ref().and_then(|e| e.state.clone())
        {
            let edited = self
                .files
                .editor
                .as_ref()
                .map(|e| {
                    e.original
                        .replace("heal-cooldown: 60", "heal-cooldown: 30")
                        .replace("spawn-on-join: true", "spawn-on-join: false")
                })
                .unwrap_or_default();
            st.update(cx, |s, cx| s.set_value(edited, window, cx));
        }
        cx.notify();
    }

    /// Saves the editor; `restart` also restarts the server afterwards.
    pub fn save_file(&mut self, restart: bool, cx: &mut Context<Self>) {
        let Some(ed) = &mut self.files.editor else { return };
        let Some(state) = ed.state.clone() else { return };
        if ed.saving {
            return;
        }
        let text = state.read(cx).value().to_string();
        let path = ed.path.clone();
        if Self::mock(cx) {
            ed.original = text;
            if restart {
                self.power(hermes_servers::panel::PowerSignal::Restart, cx);
            }
            super::toast_info(
                Message::new("hub-file-saved").arg("name", path.file_name().unwrap_or("").to_owned()),
                cx,
            );
            cx.notify();
            return;
        }
        ed.saving = true;
        let saved = text.clone();
        self.request(
            cx,
            move |c, id| async move { c.write_file(&id, &path, text.into_bytes()).await },
            move |s, r, cx| {
                if let Some(ed) = &mut s.files.editor {
                    ed.saving = false;
                    match r {
                        Ok(()) => {
                            ed.original = saved;
                            ed.error = None;
                            if restart {
                                s.power(hermes_servers::panel::PowerSignal::Restart, cx);
                            }
                        }
                        Err(e) => ed.error = Some(e),
                    }
                }
            },
        );
        cx.notify();
    }

    fn files_action(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, &mut Context<Self>)) {
        if Self::mock(cx) {
            super::toast_info(Message::new("toast-mock-action"), cx);
            return;
        }
        f(self, cx);
    }

    /// Runs a file operation, then reloads the folder (errors as toasts).
    fn file_op<F, Fut>(&mut self, cx: &mut Context<Self>, f: F)
    where
        F: FnOnce(PanelClient, hermes_servers::panel::ServerId) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), hermes_servers::PanelError>> + Send + 'static,
    {
        self.files_action(cx, |s, cx| {
            s.request(cx, f, |s, r, cx| {
                if let Err(e) = r {
                    super::toast_error(&e, cx);
                }
                s.reload_dir(cx);
            })
        });
    }
}

// ---------------------------------------------------------------------------
// Operations (called from menus and dialogs)

fn page(app: &HermesApp, cx: &App) -> Option<Entity<PanelPage>> {
    super::panel::current(app, cx)
}

/// `(path, size, is_dir)` of entries of the current folder (delete confirmation).
pub fn describe(app: &HermesApp, names: &[String], cx: &App) -> Vec<(String, String, bool)> {
    let Some(p) = page(app, cx) else { return Vec::new() };
    let p = p.read(cx);
    names
        .iter()
        .map(|n| {
            let f = p.files.files().iter().find(|f| &f.name == n);
            let path = p
                .files
                .dir
                .join(n)
                .map(|x| x.as_str().trim_start_matches('/').to_owned())
                .unwrap_or_else(|_| n.clone());
            let dir = f.is_some_and(|f| f.is_directory());
            let size = f.filter(|f| f.is_file).map(|f| format_bytes(f.size, cx)).unwrap_or_else(|| "—".into());
            (path, size, dir)
        })
        .collect()
}

pub fn delete(
    app: &mut HermesApp,
    names: Vec<String>,
    backup_first: bool,
    _window: &mut Window,
    cx: &mut Context<HermesApp>,
) {
    let Some(p) = page(app, cx) else { return };
    if PanelPage::mock(cx) {
        p.update(cx, |s, cx| {
            if let Load::Ready(list) = &mut s.files.listing {
                list.retain(|f| !names.contains(&f.name));
            }
            s.files.selection.clear();
            cx.notify();
        });
        return;
    }
    let dir = p.read(cx).files.dir.clone();
    p.update(cx, |s, _| s.files.selection.clear());
    if backup_first {
        let (Some(client), Some(id)) = (p.read(cx).client.clone(), p.read(cx).id()) else { return };
        let title = Message::new("hub-job-backup-delete").arg("count", names.len() as i64);
        let weak = p.downgrade();
        AppModels::get(cx).jobs.update(cx, |jobs, cx| {
            jobs.submit(
                JobRequest::new(JobKind::UpdateContent, title),
                move |ctx| {
                    let (client, id, dir, names) = (client.clone(), id.clone(), dir.clone(), names.clone());
                    async move {
                        let err = |e: hermes_servers::PanelError| hub::job_error(&(&e).into());
                        let req = BackupRequest { name: None, ignored: None, is_locked: false };
                        let backup = client.create_backup(&id, &req).await.map_err(err)?;
                        // Wait for the node to finish the archive before deleting anything.
                        for _ in 0..600 {
                            if ctx.is_cancelled() {
                                return Ok(());
                            }
                            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                            let b = client.backup(&id, &backup.uuid).await.map_err(err)?;
                            if b.completed_at.is_some() {
                                if !b.is_successful {
                                    return Err(hub::job_error(&HubError::internal("backup failed")));
                                }
                                break;
                            }
                        }
                        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                        client.delete_files(&id, &dir, &refs).await.map_err(err)
                    }
                },
                move |(), cx| {
                    if let Some(p) = weak.upgrade() {
                        p.update(cx, |s, cx| s.reload_dir(cx));
                    }
                },
                cx,
            );
        });
        return;
    }
    p.update(cx, |s, cx| {
        s.file_op(cx, move |c, id| async move {
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            c.delete_files(&id, &dir, &refs).await
        })
    });
}

fn target_path(dir: &RemotePath, value: &str) -> Result<RemotePath, hermes_servers::PanelError> {
    if value.starts_with('/') {
        RemotePath::parse(value)
    } else {
        RemotePath::parse(&format!("{}/{}", dir.as_str(), value))
    }
}

pub fn rename(app: &mut HermesApp, from: String, to: String, cx: &mut Context<HermesApp>) {
    let Some(p) = page(app, cx) else { return };
    let dir = p.read(cx).files.dir.clone();
    let (Ok(from), Ok(to)) = (dir.join(&from), target_path(&dir, &to)) else {
        super::toast_error(&(&hermes_servers::PanelError::InvalidPath("invalid name")).into(), cx);
        return;
    };
    p.update(cx, |s, cx| s.file_op(cx, move |c, id| async move { c.rename(&id, &from, &to).await }));
}

pub fn move_to(app: &mut HermesApp, names: Vec<String>, folder: String, cx: &mut Context<HermesApp>) {
    let Some(p) = page(app, cx) else { return };
    let dir = p.read(cx).files.dir.clone();
    let Ok(target) = target_path(&dir, &folder) else {
        super::toast_error(&(&hermes_servers::PanelError::InvalidPath("invalid folder")).into(), cx);
        return;
    };
    p.update(cx, |s, cx| {
        s.files.selection.clear();
        s.file_op(cx, move |c, id| async move {
            for n in &names {
                c.rename(&id, &dir.join(n)?, &target.join(n)?).await?;
            }
            Ok(())
        })
    });
}

pub fn create_folder(app: &mut HermesApp, name: String, cx: &mut Context<HermesApp>) {
    let Some(p) = page(app, cx) else { return };
    let dir = p.read(cx).files.dir.clone();
    p.update(cx, |s, cx| s.file_op(cx, move |c, id| async move { c.create_folder(&id, &dir, &name).await }));
}

pub fn create_file(app: &mut HermesApp, name: String, window: &mut Window, cx: &mut Context<HermesApp>) {
    let Some(p) = page(app, cx) else { return };
    if PanelPage::mock(cx) {
        super::toast_info(Message::new("toast-mock-action"), cx);
        return;
    }
    let dir = p.read(cx).files.dir.clone();
    let Ok(path) = dir.join(&name) else {
        super::toast_error(&(&hermes_servers::PanelError::InvalidPath("invalid name")).into(), cx);
        return;
    };
    let file = FileObject { name: name.clone(), is_file: true, mimetype: "text/plain".into(), ..Default::default() };
    let handle = window.window_handle();
    p.update(cx, |s, cx| {
        s.request(
            cx,
            move |c, id| async move { c.write_file(&id, &path, Vec::new()).await },
            move |s, r, cx| match r {
                Ok(()) => {
                    s.reload_dir(cx);
                    let page = cx.entity();
                    let file = file.clone();
                    let _ = handle.update(cx, |_, window, cx| page.update(cx, |s, cx| s.open_file(&file, window, cx)));
                }
                Err(e) => super::toast_error(&e, cx),
            },
        )
    });
}

/// "Discard" in the unsaved-changes dialog: drops the edits, then does what was asked.
pub fn discard_and(app: &mut HermesApp, pending: Pending, window: &mut Window, cx: &mut Context<HermesApp>) {
    if let Some(p) = page(app, cx) {
        p.update(cx, |s, cx| {
            s.files.editor = None;
            cx.notify();
        });
    }
    // Local server Properties edits.
    if let Some(props) = app.screen_existing::<super::local::properties::PropsState>(cx) {
        props.update(cx, |s, cx| {
            if let Some(f) = s.form.as_mut() {
                f.discard();
            }
            cx.notify();
        });
    }
    match pending {
        Pending::Navigate(r) => app.navigate(r, cx),
        Pending::Back => app.go_back(&crate::app::GoBack, window, cx),
        Pending::Forward => app.go_forward(&crate::app::GoForward, window, cx),
        Pending::CloseEditor => {}
        Pending::OpenDir(d) => {
            if let (Some(p), Ok(dir)) = (page(app, cx), RemotePath::parse(&d)) {
                p.update(cx, |s, cx| s.load_dir(dir, cx));
            }
        }
        Pending::Tab(tab) => {
            if let crate::app::Route::ServerHub(super::HubRoute::Panel { conn, server, .. }) =
                app.history.current.clone()
            {
                app.replace_route(crate::app::Route::ServerHub(super::HubRoute::Panel { conn, server, tab }), cx);
            }
        }
    }
}

/// Uploads local files into the current folder, one job each (Tasks panel, cancellable).
fn upload(p: &Entity<PanelPage>, paths: Vec<PathBuf>, cx: &mut App) {
    if PanelPage::mock(cx) {
        super::toast_info(Message::new("toast-mock-action"), cx);
        return;
    }
    let (Some(client), Some(id)) = (p.read(cx).client.clone(), p.read(cx).id()) else { return };
    let dir = p.read(cx).files.dir.clone();
    let mut skipped = 0;
    for path in paths {
        if !path.is_file() {
            skipped += 1;
            continue;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        let (client, id, dir) = (client.clone(), id.clone(), dir.clone());
        let weak = p.downgrade();
        let title = Message::new("hub-job-upload").arg("name", name.clone());
        AppModels::get(cx).jobs.update(cx, |jobs, cx| {
            jobs.submit(
                JobRequest::new(JobKind::UpdateContent, title),
                move |ctx| {
                    let (client, id, dir, name, path) =
                        (client.clone(), id.clone(), dir.clone(), name.clone(), path.clone());
                    async move {
                        let sink = ctx.sink();
                        client
                            .upload_file(&id, &dir, &name, &path, move |done, total| sink.bytes(done, Some(total)))
                            .await
                            .map(drop)
                            .map_err(|e| hub::job_error(&(&e).into()))
                    }
                },
                move |(), cx| {
                    if let Some(p) = weak.upgrade() {
                        p.update(cx, |s, cx| s.reload_dir(cx));
                    }
                },
                cx,
            );
        });
    }
    if skipped > 0 {
        super::toast_info(Message::new("hub-upload-folders-skipped").arg("count", skipped as i64), cx);
    }
}

fn pick_upload(p: &Entity<PanelPage>, cx: &mut App) {
    if PanelPage::mock(cx) {
        super::toast_info(Message::new("toast-mock-action"), cx);
        return;
    }
    let p = p.clone();
    let title = t(cx, "hub-upload").to_string();
    cx.spawn(async move |cx| {
        let Some(files) = rfd::AsyncFileDialog::new().set_title(title).pick_files().await else { return };
        let paths: Vec<PathBuf> = files.iter().map(|f| f.path().to_path_buf()).collect();
        cx.update(|cx| upload(&p, paths, cx));
    })
    .detach();
}

/// Downloads files of the current folder: one asks where to save it, several ask for a folder.
fn download(p: &Entity<PanelPage>, names: Vec<String>, cx: &mut App) {
    if PanelPage::mock(cx) {
        super::toast_info(Message::new("toast-mock-action"), cx);
        return;
    }
    let (Some(client), Some(id)) = (p.read(cx).client.clone(), p.read(cx).id()) else { return };
    let dir = p.read(cx).files.dir.clone();
    let files: Vec<String> =
        names.into_iter().filter(|n| p.read(cx).files.files().iter().any(|f| &f.name == n && f.is_file)).collect();
    if files.is_empty() {
        super::toast_info(Message::new("hub-download-files-only"), cx);
        return;
    }
    cx.spawn(async move |cx| {
        let targets: Vec<(String, PathBuf)> = if files.len() == 1 {
            let Some(f) = rfd::AsyncFileDialog::new().set_file_name(files[0].clone()).save_file().await else { return };
            vec![(files[0].clone(), f.path().to_path_buf())]
        } else {
            let Some(folder) = rfd::AsyncFileDialog::new().pick_folder().await else { return };
            files.iter().map(|n| (n.clone(), folder.path().join(n))).collect()
        };
        cx.update(|cx| {
            for (name, dest) in targets {
                let (client, id, dir) = (client.clone(), id.clone(), dir.clone());
                let title = Message::new("hub-job-download").arg("name", name.clone());
                AppModels::get(cx).jobs.update(cx, |jobs, cx| {
                    jobs.submit(
                        JobRequest::new(JobKind::UpdateContent, title),
                        move |ctx| {
                            let (client, id, dir, name, dest) =
                                (client.clone(), id.clone(), dir.clone(), name.clone(), dest.clone());
                            async move {
                                let sink = ctx.sink();
                                let file = dir.join(&name).map_err(|e| hub::job_error(&(&e).into()))?;
                                client
                                    .download_file(&id, &file, &dest, move |done, total| sink.bytes(done, total))
                                    .await
                                    .map(drop)
                                    .map_err(|e| hub::job_error(&(&e).into()))
                            }
                        },
                        |(), _| {},
                        cx,
                    );
                });
            }
        });
    })
    .detach();
}

fn open_entry(
    p: &Entity<PanelPage>,
    app: &mut HermesApp,
    f: &FileObject,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) {
    if f.is_directory() {
        let Ok(dir) = p.read(cx).files.dir.join(&f.name) else { return };
        if super::guard_navigation(app, Pending::OpenDir(dir.as_str().to_owned()), cx) {
            return;
        }
        p.update(cx, |s, cx| s.load_dir(dir, cx));
    } else {
        p.update(cx, |s, cx| s.open_file(f, window, cx));
    }
}

fn row_menu(p: &Entity<PanelPage>, f: &FileObject, cx: &mut Context<HermesApp>) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    let name = f.name.clone();
    let editable = logic::editability(f, EDIT_LIMIT) == Editability::Editable;
    {
        let (p, file) = (p.clone(), f.clone());
        let label = if f.is_directory() { t(cx, "hub-open") } else { t(cx, "hub-edit") };
        entries.push(
            MenuEntry::item(
                if f.is_directory() { IconName::FolderOpen } else { IconName::FilePen },
                label,
                move |this, w, cx| open_entry(&p, this, &file, w, cx),
            )
            .disabled(!f.is_directory() && !editable),
        );
    }
    let n = name.clone();
    entries.push(MenuEntry::item(IconName::Pencil, t(cx, "hub-rename"), move |this, w, cx| {
        super::dialog::open_prompt(this, PromptKind::Rename(n.clone()), &n, w, cx)
    }));
    let n = name.clone();
    let dir = p.read(cx).files.dir.as_str().to_owned();
    entries.push(MenuEntry::item(IconName::FolderInput, t(cx, "hub-move"), move |this, w, cx| {
        super::dialog::open_prompt(this, PromptKind::Move(vec![n.clone()]), &dir, w, cx)
    }));
    if f.is_file {
        let (p2, n) = (p.clone(), name.clone());
        entries.push(MenuEntry::item(IconName::Copy, t(cx, "hub-copy"), move |_, _, cx| {
            let n = n.clone();
            p2.update(cx, |s, cx| {
                let Ok(path) = s.files.dir.join(&n) else { return };
                s.file_op(cx, move |c, id| async move { c.copy_file(&id, &path).await })
            })
        }));
        let (p2, n) = (p.clone(), name.clone());
        entries.push(MenuEntry::item(IconName::Download, t(cx, "hub-download"), move |_, _, cx| {
            download(&p2, vec![n.clone()], cx)
        }));
    }
    if f.is_file && logic::is_archive(&name) {
        let (p2, n) = (p.clone(), name.clone());
        entries.push(MenuEntry::item(IconName::PackageOpen, t(cx, "hub-decompress"), move |_, _, cx| {
            let n = n.clone();
            p2.update(cx, |s, cx| {
                let dir = s.files.dir.clone();
                s.file_op(cx, move |c, id| async move { c.decompress(&id, &dir, &n).await })
            })
        }));
    } else {
        let (p2, n) = (p.clone(), name.clone());
        entries.push(MenuEntry::item(IconName::Package, t(cx, "hub-compress"), move |_, _, cx| {
            let n = n.clone();
            p2.update(cx, |s, cx| {
                let dir = s.files.dir.clone();
                s.file_op(cx, move |c, id| async move { c.compress(&id, &dir, &[n.as_str()]).await.map(drop) })
            })
        }));
    }
    entries.push(MenuEntry::Separator);
    let n = name;
    entries.push(
        MenuEntry::item(IconName::Trash, t(cx, "action-delete"), move |this, w, cx| {
            ask_delete(this, vec![n.clone()], w, cx)
        })
        .danger(),
    );
    entries
}

fn ask_delete(app: &mut HermesApp, names: Vec<String>, window: &mut Window, cx: &mut Context<HermesApp>) {
    if super::dialog::confirm_enabled(cx) {
        super::dialog::ask(app, Dialog::DeleteFiles(names), window, cx);
    } else {
        delete(app, names, false, window, cx);
    }
}

// ---------------------------------------------------------------------------
// Rendering

pub fn render(
    app: &mut HermesApp,
    p: &Entity<PanelPage>,
    window: &mut Window,
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    if p.read(cx).files.loaded_dir.is_none() {
        p.update(cx, |s, cx| {
            // Screenshots: `HERMES_MOCK_HUB=files-selected|editor|editor-dirty` open /plugins.
            let start = if PanelPage::mock(cx) { "/plugins" } else { "/" };
            s.load_dir(RemotePath::parse(start).unwrap_or_else(|_| RemotePath::root()), cx);
        });
        if PanelPage::mock(cx) && std::env::var("HERMES_MOCK_HUB").is_ok_and(|v| v.starts_with("editor")) {
            let file = FileObject {
                name: "config.yml".into(),
                is_file: true,
                size: 12_697,
                mimetype: "text/plain".into(),
                ..Default::default()
            };
            p.update(cx, |s, cx| {
                s.files.dir = RemotePath::parse("/plugins/EssentialsX").unwrap_or_else(|_| RemotePath::root());
                s.open_file(&file, window, cx);
            });
        }
    }
    if p.read(cx).files.editor.is_some() {
        return editor(app, p, window, cx);
    }
    table(app, p, cx)
}

fn breadcrumb(p: &Entity<PanelPage>, path: &RemotePath, file: Option<&str>, cx: &mut Context<HermesApp>) -> AnyElement {
    let c = colors(cx);
    let mut parts: Vec<(String, RemotePath)> = Vec::new();
    let mut cur = Some(path.clone());
    while let Some(pth) = cur {
        if let Some(n) = pth.file_name() {
            parts.push((n.to_owned(), pth.clone()));
        }
        cur = pth.parent();
    }
    parts.reverse();
    let last_dir = parts.len();
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(34.))
        .px(px(10.))
        .rounded(px(8.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
        .child(icon(IconName::HardDrive, 14., c.muted));
    let crumb = |id: String, label: String, target: RemotePath, bold: bool, cx: &mut Context<HermesApp>| {
        let p = p.clone();
        activatable(
            div()
                .id(gpui_kit::ElementId::Name(id.into()))
                .text_color(if bold { c.text } else { c.muted })
                .when(bold, |d| d.font_weight(FontWeight::SEMIBOLD))
                .cursor_pointer()
                .hover(move |s| s.text_color(c.accent))
                .child(label),
            cx,
            move |this, _, cx| {
                if super::guard_navigation(this, Pending::OpenDir(target.as_str().to_owned()), cx) {
                    return;
                }
                let t = target.clone();
                p.update(cx, |s, cx| {
                    s.files.editor = None;
                    s.load_dir(t, cx)
                });
            },
        )
    };
    row = row.child(crumb(
        "hub-crumb-root".into(),
        "container".into(),
        RemotePath::root(),
        last_dir == 0 && file.is_none(),
        cx,
    ));
    for (i, (name, target)) in parts.into_iter().enumerate() {
        let bold = i + 1 == last_dir && file.is_none();
        row = row.child(icon(IconName::ChevronRight, 13., c.subtle)).child(crumb(
            format!("hub-crumb-{i}"),
            name,
            target,
            bold,
            cx,
        ));
    }
    if let Some(f) = file {
        row = row
            .child(icon(IconName::ChevronRight, 13., c.subtle))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(f.to_owned()));
    }
    let copy = match file {
        Some(f) => format!("{}/{f}", path.as_str().trim_end_matches('/')),
        None => path.as_str().to_owned(),
    };
    row.child(
        div()
            .id("hub-crumb-copy")
            .cursor_pointer()
            .child(icon(IconName::Copy, 13., c.muted))
            .on_click(move |_, _, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(copy.clone()))),
    )
    .into_any_element()
}

fn table(app: &mut HermesApp, p: &Entity<PanelPage>, cx: &mut Context<HermesApp>) -> AnyElement {
    let _ = app;
    let c = colors(cx);
    let (dir, listing, sort, selection, filter) = {
        let s = p.read(cx);
        (s.files.dir.clone(), s.files.listing.clone(), s.files.sort, s.files.selection.clone(), s.files.filter.clone())
    };
    let query = filter.read(cx).value().to_string();
    let all = listing.ready().cloned().unwrap_or_default();
    let visible: Vec<FileObject> = logic::filter_files(&all, &query).into_iter().cloned().collect();
    let names: Vec<&str> = visible.iter().map(|f| f.name.as_str()).collect();
    let total: u64 = all.iter().filter(|f| f.is_file).map(|f| f.size).sum();
    let summary =
        ta(cx, "hub-files-summary", crate::args![("count", all.len() as i64), ("size", format_bytes(total, cx))]);
    let (p_ref, p_file, p_folder, p_up) = (p.clone(), p.clone(), p.clone(), p.clone());
    let toolbar = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(breadcrumb(p, &dir, None, cx))
        .child(div().text_size(px(12.)).text_color(c.muted).child(summary))
        .child(div().flex_1())
        .child(
            div()
                .w(px(220.))
                .child(Input::new(&filter).prefix(icon(IconName::Search, 15., c.muted)).suffix(keycap("Ctrl F", &c))),
        )
        .child(super::icon_btn("hub-files-refresh", IconName::RefreshCw, t(cx, "hub-refresh"), cx, move |_, _, cx| {
            p_ref.update(cx, |s, cx| s.reload_dir(cx))
        }))
        .child(btn(
            "hub-new-file",
            ButtonKind::Secondary,
            Some(IconName::FilePlus),
            t(cx, "hub-new-file"),
            cx,
            move |this, w, cx| {
                let _ = &p_file;
                super::dialog::open_prompt(this, PromptKind::NewFile, "", w, cx)
            },
        ))
        .child(btn(
            "hub-new-folder",
            ButtonKind::Secondary,
            Some(IconName::FolderPlus),
            t(cx, "hub-new-folder"),
            cx,
            move |this, w, cx| {
                let _ = &p_folder;
                super::dialog::open_prompt(this, PromptKind::NewFolder, "", w, cx)
            },
        ))
        .child(btn(
            "hub-upload",
            ButtonKind::Primary,
            Some(IconName::Upload),
            t(cx, "hub-upload"),
            cx,
            move |_, _, cx| pick_upload(&p_up, cx),
        ));

    let p_all = p.clone();
    let all_selected = selection.all_selected(&names);
    let names_owned: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
    let sort_head = |id: &'static str,
                     label: SharedString,
                     col: FileColumn,
                     w: Option<f32>,
                     right: bool,
                     cx: &mut Context<HermesApp>| {
        let p = p.clone();
        let active = sort.column == col;
        let arrow = if sort.ascending { IconName::ArrowUp } else { IconName::ArrowDown };
        activatable(
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(4.))
                .when_some(w, |d, w| d.w(px(w)))
                .when(w.is_none(), |d| d.flex_1())
                .when(right, |d| d.justify_end())
                .cursor_pointer()
                .child(super::col_head(label, &c))
                .when(active, |d| d.child(icon(arrow, 11., c.muted))),
            cx,
            move |_, _, cx| p.update(cx, |s, cx| s.set_sort(col, cx)),
        )
    };
    let header = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(34.))
        .px(px(12.))
        .border_b_1()
        .border_color(c.border)
        .child(activatable(div().id("hub-files-all").child(check_box(all_selected, &c)), cx, move |_, _, cx| {
            let names: Vec<&str> = names_owned.iter().map(String::as_str).collect();
            p_all.update(cx, |s, cx| {
                s.files.selection.toggle_all(&names);
                cx.notify();
            })
        }))
        .child(div().w(px(16.)))
        .child(sort_head("hub-sort-name", t(cx, "hub-col-name"), FileColumn::Name, None, false, cx))
        .child(sort_head("hub-sort-size", t(cx, "hub-col-size"), FileColumn::Size, Some(90.), true, cx))
        .child(sort_head("hub-sort-modified", t(cx, "hub-col-modified"), FileColumn::Modified, Some(150.), false, cx))
        .child(div().w(px(30.)));

    let mut rows: Vec<AnyElement> = Vec::new();
    if let Some(parent) = dir.parent() {
        let p2 = p.clone();
        rows.push(
            activatable(
                div()
                    .id("hub-files-up")
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(40.))
                    .px(px(12.))
                    .border_b_1()
                    .border_color(c.border)
                    .cursor_pointer()
                    .hover(move |s| s.bg(c.surface2))
                    .child(div().w(px(16.)))
                    .child(icon(IconName::FolderUp, 16., c.muted))
                    .child(div().text_color(c.muted).child(ta(
                        cx,
                        "hub-files-up",
                        crate::args![("path", parent.as_str().to_owned())],
                    ))),
                cx,
                move |_, _, cx| {
                    let parent = parent.clone();
                    p2.update(cx, |s, cx| s.load_dir(parent, cx))
                },
            )
            .into_any_element(),
        );
    }
    for (i, f) in visible.iter().enumerate() {
        let selected = selection.contains(&f.name);
        let dir_entry = f.is_directory();
        let glyph = if dir_entry {
            IconName::Folder
        } else if logic::is_archive(&f.name) {
            IconName::FileArchive
        } else if f.name.ends_with(".jar") {
            IconName::FileCog
        } else {
            IconName::FileText
        };
        let (p_sel, p_open, p_menu) = (p.clone(), p.clone(), p.clone());
        let (name_sel, file_open, file_menu) = (f.name.clone(), f.clone(), f.clone());
        let size: SharedString = if f.is_file { format_bytes(f.size, cx).into() } else { "—".into() };
        let modified =
            if f.modified_at.is_empty() { SharedString::from("—") } else { super::when(&f.modified_at, true, cx) };
        rows.push(
            div()
                .id(("hub-file", i))
                .flex()
                .items_center()
                .gap(px(12.))
                .h(px(42.))
                .px(px(12.))
                .border_b_1()
                .border_color(c.border)
                .when(selected, |d| d.bg(c.accent_soft))
                .hover(move |s| s.bg(if selected { c.accent_soft } else { c.surface2.opacity(0.5) }))
                .child(activatable(
                    div().id(("hub-file-check", i)).child(check_box(selected, &c)),
                    cx,
                    move |_, _, cx| {
                        let n = name_sel.clone();
                        p_sel.update(cx, |s, cx| {
                            s.files.selection.toggle(&n);
                            cx.notify();
                        })
                    },
                ))
                .child(icon(glyph, 16., if dir_entry { c.accent } else { c.muted }))
                .child(
                    div()
                        .id(("hub-file-name", i))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .cursor_pointer()
                        .hover(move |s| s.text_color(c.accent))
                        .child(f.name.clone())
                        .on_click(cx.listener(move |this, _, w, cx| open_entry(&p_open, this, &file_open, w, cx))),
                )
                .child(div().w(px(90.)).flex().justify_end().text_color(c.muted).child(size))
                .child(div().w(px(150.)).text_color(c.muted).child(modified))
                .child(
                    crate::ui::widgets::icon_button(("hub-file-more", i), IconName::Ellipsis, 28., false, cx)
                        .on_mouse_down(
                            gpui_kit::MouseButton::Left,
                            cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let entries = row_menu(&p_menu, &file_menu, cx);
                                this.open_menu(ev.position, entries, cx);
                            }),
                        ),
                )
                .on_mouse_down(gpui_kit::MouseButton::Right, {
                    let (p_menu, file_menu) = (p.clone(), f.clone());
                    cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                        let entries = row_menu(&p_menu, &file_menu, cx);
                        this.open_menu(ev.position, entries, cx);
                    })
                })
                .into_any_element(),
        );
    }
    let body: AnyElement = match &listing {
        Load::Failed(e) => div()
            .p(px(20.))
            .child(crate::ui::kit::banner(crate::ui::kit::Tone::Danger, super::error_text(e, cx), None, &c))
            .into_any_element(),
        Load::Loading | Load::Idle => {
            div().flex().justify_center().p(px(30.)).child(crate::ui::widgets::spinner(20., c.muted)).into_any_element()
        }
        Load::Ready(_) if visible.is_empty() && dir.is_root() => {
            div().p(px(30.)).text_center().text_color(c.muted).child(t(cx, "hub-files-empty")).into_any_element()
        }
        Load::Ready(_) => {
            div().id("hub-files-rows").flex().flex_col().children(rows).overflow_y_scrollbar().into_any_element()
        }
    };
    let limit = format_bytes(PanelConfig::default().max_upload_bytes, cx);
    let p_drop = p.clone();
    let footer = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(40.))
        .border_t_1()
        .border_color(c.border)
        .text_size(px(12.))
        .text_color(c.subtle)
        .child(icon(IconName::Upload, 13., c.subtle))
        .child(ta(cx, "hub-files-drop-hint", crate::args![("limit", limit)]));
    let batch = (!selection.is_empty()).then(|| batch_bar(p, &selection, &all, cx));
    let table = div()
        .id("hub-files-table")
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .rounded(px(12.))
        .bg(c.surface)
        .border_1()
        .border_color(c.border)
        .overflow_hidden()
        .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(c.accent).bg(c.accent_soft))
        .on_drop(cx.listener(move |_, paths: &ExternalPaths, _, cx| {
            cx.stop_propagation();
            upload(&p_drop, paths.paths().to_vec(), cx);
        }))
        .child(header)
        .child(div().flex().flex_col().flex_1().min_h_0().child(body))
        .child(footer)
        .when_some(batch, |d, b| d.child(b));
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap(px(12.))
        .px(px(28.))
        .py(px(14.))
        .child(toolbar)
        .child(table)
        .into_any_element()
}

fn batch_bar(
    p: &Entity<PanelPage>,
    selection: &FileSelection,
    files: &[FileObject],
    cx: &mut Context<HermesApp>,
) -> AnyElement {
    let c = colors(cx);
    let names = selection.names();
    let size = format_bytes(selection.total_size(files), cx);
    let item = |id: &'static str,
                glyph: IconName,
                label: SharedString,
                danger: bool,
                cx: &mut Context<HermesApp>,
                f: super::Action| {
        let fg = if danger { c.danger } else { c.text };
        activatable(
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(7.))
                .h(px(32.))
                .px(px(10.))
                .rounded(px(7.))
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .text_color(fg)
                .cursor_pointer()
                .hover(move |s| s.bg(c.surface3))
                .child(icon(glyph, 15., fg))
                .child(label),
            cx,
            move |this, w, cx| f(this, w, cx),
        )
    };
    let dir = p.read(cx).files.dir.as_str().to_owned();
    let (n1, n2, n3, n4) = (names.clone(), names.clone(), names.clone(), names.clone());
    let (p2, p3, p4) = (p.clone(), p.clone(), p.clone());
    div()
        .absolute()
        .bottom(px(52.))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .id("hub-batch-bar")
                .occlude()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(48.))
                .pl(px(16.))
                .pr(px(8.))
                .rounded(px(12.))
                .bg(c.surface2)
                .border_1()
                .border_color(c.border_strong)
                .shadow_lg()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(ta(
                    cx,
                    "hub-selected",
                    crate::args![("count", names.len() as i64)],
                )))
                .child(div().text_size(px(12.)).text_color(c.muted).pr(px(24.)).child(format!("· {size}")))
                .child(item(
                    "hub-batch-move",
                    IconName::FolderInput,
                    t(cx, "hub-move"),
                    false,
                    cx,
                    Box::new(move |this, w, cx| {
                        super::dialog::open_prompt(this, PromptKind::Move(n1.clone()), &dir, w, cx)
                    }),
                ))
                .child(item(
                    "hub-batch-compress",
                    IconName::Package,
                    t(cx, "hub-compress"),
                    false,
                    cx,
                    Box::new(move |_, _, cx| {
                        let names = n2.clone();
                        p2.update(cx, |s, cx| {
                            let dir = s.files.dir.clone();
                            s.files.selection.clear();
                            s.file_op(cx, move |c, id| async move {
                                let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                                c.compress(&id, &dir, &refs).await.map(drop)
                            })
                        })
                    }),
                ))
                .child(item(
                    "hub-batch-download",
                    IconName::Download,
                    t(cx, "hub-download"),
                    false,
                    cx,
                    Box::new(move |_, _, cx| download(&p3, n3.clone(), cx)),
                ))
                .child(item(
                    "hub-batch-delete",
                    IconName::Trash,
                    t(cx, "action-delete"),
                    true,
                    cx,
                    Box::new(move |this, w, cx| ask_delete(this, n4.clone(), w, cx)),
                ))
                .child(super::icon_btn(
                    "hub-batch-close",
                    IconName::X,
                    t(cx, "hub-clear-selection"),
                    cx,
                    move |_, _, cx| {
                        p4.update(cx, |s, cx| {
                            s.files.selection.clear();
                            cx.notify();
                        })
                    },
                )),
        )
        .into_any_element()
}

fn editor(app: &mut HermesApp, p: &Entity<PanelPage>, _window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let _ = app;
    let c = colors(cx);
    let (path, state, original, size, loading, saving, error) = {
        let s = p.read(cx);
        let Some(ed) = s.files.editor.as_ref() else { return div().into_any_element() };
        (ed.path.clone(), ed.state.clone(), ed.original.clone(), ed.size, ed.loading, ed.saving, ed.error.clone())
    };
    let name = path.file_name().unwrap_or("").to_owned();
    let dir = path.parent().unwrap_or_else(RemotePath::root);
    let current = state.as_ref().map(|s| s.read(cx).value().to_string());
    let changes = current.as_ref().map(|t| logic::changed_lines(&original, t)).unwrap_or(0);
    let (p_back, p_down, p_discard, p_save, p_restart) = (p.clone(), p.clone(), p.clone(), p.clone(), p.clone());
    let n_down = name.clone();
    let toolbar = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(super::icon_btn(
            "hub-editor-back",
            IconName::ArrowLeft,
            t(cx, "hub-editor-close"),
            cx,
            move |this, _, cx| {
                if super::guard_navigation(this, Pending::CloseEditor, cx) {
                    return;
                }
                p_back.update(cx, |s, cx| {
                    s.files.editor = None;
                    cx.notify();
                })
            },
        ))
        .child(breadcrumb(p, &dir, Some(&name), cx))
        .when(changes > 0, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(c.warning)
                    .child(super::dot(c.warning))
                    .child(ta(cx, "hub-unsaved-count", crate::args![("count", changes as i64)])),
            )
        })
        .child(div().flex_1())
        .child(btn(
            "hub-editor-download",
            ButtonKind::Ghost,
            Some(IconName::Download),
            t(cx, "hub-download"),
            cx,
            move |_, _, cx| download(&p_down, vec![n_down.clone()], cx),
        ))
        .child(btn(
            "hub-editor-discard",
            ButtonKind::Ghost,
            Some(IconName::Undo2),
            t(cx, "hub-discard"),
            cx,
            move |_, w, cx| {
                p_discard.update(cx, |s, cx| {
                    if let Some(ed) = &s.files.editor
                        && let Some(st) = ed.state.clone()
                    {
                        let orig = ed.original.clone();
                        st.update(cx, |e, cx| e.set_value(orig, w, cx));
                    }
                    cx.notify();
                })
            },
        ))
        .child(
            btn(
                "hub-editor-save",
                ButtonKind::Primary,
                Some(if saving { IconName::LoaderCircle } else { IconName::Save }),
                t(cx, "action-save"),
                cx,
                move |_, _, cx| p_save.update(cx, |s, cx| s.save_file(false, cx)),
            )
            .child(
                keycap("Ctrl S", &c).bg(c.accent_hover).text_color(c.accent_fg).border_color(c.accent_fg.opacity(0.3)),
            ),
        )
        .child(btn(
            "hub-editor-save-restart",
            ButtonKind::Secondary,
            Some(IconName::RotateCcw),
            t(cx, "hub-save-restart"),
            cx,
            move |_, _, cx| p_restart.update(cx, |s, cx| s.save_file(true, cx)),
        ));
    let mono = cx.global::<crate::theme::ActiveTheme>().fonts.mono.clone();
    let body: AnyElement = match (&state, loading) {
        (_, true) => div()
            .flex()
            .flex_1()
            .justify_center()
            .pt(px(40.))
            .child(crate::ui::widgets::spinner(20., c.muted))
            .into_any_element(),
        (Some(st), false) => div()
            .flex_1()
            .min_h_0()
            .font_family(mono)
            .text_size(px(13.))
            .child(Editor::new(st).h_full().bordered(false))
            .into_any_element(),
        (None, false) => div().p(px(20.)).into_any_element(),
    };
    let (line, col) = state
        .as_ref()
        .map(|s| {
            let pos = s.read(cx).cursor_position();
            (pos.line + 1, pos.character + 1)
        })
        .unwrap_or((1, 1));
    let status = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(18.))
        .h(px(30.))
        .px(px(14.))
        .border_t_1()
        .border_color(c.border)
        .text_size(px(11.))
        .text_color(c.muted)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(icon(IconName::FileText, 12., c.muted))
                .child(logic::language_of(&name).to_uppercase()),
        )
        .child(div().flex_1())
        .child(ta(cx, "hub-editor-position", crate::args![("line", line as i64), ("col", col as i64)]))
        .child("UTF-8")
        .child("LF")
        .child(format_bytes(current.as_ref().map(|t| t.len() as u64).unwrap_or(size), cx));
    let p_key = p.clone();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap(px(12.))
        .px(px(28.))
        .py(px(14.))
        .child(toolbar)
        .when_some(error, |d, e| {
            d.child(crate::ui::kit::banner(crate::ui::kit::Tone::Danger, super::error_text(&e, cx), None, &c))
        })
        .child(
            div()
                .id("hub-editor")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .rounded(px(12.))
                .bg(c.rail)
                .border_1()
                .border_color(c.border)
                .overflow_hidden()
                .child(body)
                .child(status)
                .capture_key_down(cx.listener(move |_, ev: &KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "s" && ev.keystroke.modifiers.secondary(cx) {
                        cx.stop_propagation();
                        p_key.update(cx, |s, cx| s.save_file(false, cx));
                    }
                })),
        )
        .into_any_element()
}
