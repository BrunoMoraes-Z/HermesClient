//! Discover screen (Modrinth/CurseForge/Technic/FTB search and install). The screen state is
//! [`DiscoverState`](crate::ui::discover_view::DiscoverState), created on first render and kept for
//! the app's life. Other screens open it with [`open_with`] / [`open_for_instance`].

use gpui_kit::{AnyElement, AppContext as _, Context, Entity, IntoElement, Window};
use hermes_platforms::{Platform, ProjectType};

use crate::app::{HermesApp, Route};
use crate::services::AppModels;
use crate::ui::discover_view::{DiscoverState, InstanceContext, WorldTarget};

type Pending = (Option<Platform>, Option<ProjectType>, Option<Option<InstanceContext>>);

/// Discover state plus a request made before the screen was first drawn.
pub struct DiscoverHandle {
    state: Option<Entity<DiscoverState>>,
    pending: Option<Pending>,
}

fn handle(app: &mut HermesApp, cx: &mut Context<HermesApp>) -> Entity<DiscoverHandle> {
    app.screen::<DiscoverHandle>(cx, |cx| cx.new(|_| DiscoverHandle { state: None, pending: None }))
}

fn apply(state: &Entity<DiscoverState>, p: Pending, cx: &mut Context<HermesApp>) {
    state.update(cx, |s, cx| {
        if let Some(ctx) = p.2 {
            s.set_context(ctx, cx);
        }
        if p.0.is_some() || p.1.is_some() {
            s.set_platform_and_type(p.0, p.1, cx);
        }
    });
}

pub fn render(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    let h = handle(app, cx);
    let state = match h.read(cx).state.clone() {
        Some(s) => s,
        None => {
            let weak = cx.entity().downgrade();
            let s = cx.new(|cx| DiscoverState::new(weak, window, cx));
            cx.observe(&s, |_, _, cx| cx.notify()).detach();
            h.update(cx, |h, _| h.state = Some(s.clone()));
            s
        }
    };
    if let Some(p) = h.update(cx, |h, _| h.pending.take()) {
        apply(&state, p, cx);
    }
    state.into_any_element()
}

/// "Refresh" shortcut on the Discover screen: runs the search again (ignored while one runs).
pub fn refresh(app: &mut HermesApp, cx: &mut Context<HermesApp>) {
    if let Some(s) = handle(app, cx).read(cx).state.clone() {
        s.update(cx, |s, cx| s.refresh(cx));
    }
}

fn request(app: &mut HermesApp, p: Pending, cx: &mut Context<HermesApp>) {
    let h = handle(app, cx);
    match h.read(cx).state.clone() {
        Some(s) => apply(&s, p, cx),
        None => h.update(cx, |h, _| h.pending = Some(p)),
    }
    app.navigate(Route::Discover, cx);
}

/// Opens Discover on a platform / project type (e.g. "Modrinth" in the new-instance sources).
pub fn open_with(
    app: &mut HermesApp,
    platform: Option<Platform>,
    ptype: Option<ProjectType>,
    cx: &mut Context<HermesApp>,
) {
    request(app, (platform, ptype, None), cx);
}

/// Opens Discover locked to an instance ("Browse content" in the instance Content tab): the game
/// version and loader filters follow the instance and "Install" goes straight into it. `ptype`
/// opens on the content type of the tab the user came from (mods, resource packs, shaders).
pub fn open_for_instance(
    app: &mut HermesApp,
    instance_id: &str,
    ptype: Option<ProjectType>,
    cx: &mut Context<HermesApp>,
) {
    let ctx = AppModels::get(cx).instances.read(cx).get(instance_id).map(|vm| InstanceContext {
        id: vm.id.clone(),
        name: vm.name.clone(),
        game_version: vm.mc_version.clone(),
        loader: vm.loader,
        dir: vm.dir.clone(),
        world: None,
    });
    request(app, (None, ptype, Some(ctx)), cx);
}

/// Opens Discover on data packs for a world of an instance ("Browse data packs" in the Worlds
/// tab): filtered to the instance's game version, and "Install" puts the pack into that world.
pub fn open_for_world(app: &mut HermesApp, instance_id: &str, world: WorldTarget, cx: &mut Context<HermesApp>) {
    let ctx = AppModels::get(cx).instances.read(cx).get(instance_id).map(|vm| InstanceContext {
        id: vm.id.clone(),
        name: vm.name.clone(),
        game_version: vm.mc_version.clone(),
        loader: vm.loader,
        dir: vm.dir.clone(),
        world: Some(world),
    });
    request(app, (None, Some(ProjectType::DataPack), Some(ctx)), cx);
}
