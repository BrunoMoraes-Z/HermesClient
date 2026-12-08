//! Skin rendering in the UI, on top of the `hermes-skin-render` software rasterizer:
//!
//! - [`SkinTexture`]: decoded, validated and normalized skin (64×64) or cape textures;
//! - [`SkinPreview`]: the interactive 3D player (drag to rotate with inertia, double-click to
//!   reset, idle animation with arm bob and cape sway, honours "reduce motion"). Each frame is
//!   rasterized into a BGRA buffer at device resolution and painted as a GPUI image;
//! - [`skin_thumbnail`]: a static 3D render (skin library tiles), cached;
//! - [`head_canvas`] / [`account_head`]: the 8×8 face + hat avatar (nearest neighbour);
//! - [`cape_thumbnail`]: the cape's outer face, scaled with nearest neighbour.

use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use gpui_kit::{
    AnyElement, App, Bounds, Context, CursorStyle, DispatchPhase, Global, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, RenderImage, Rgba, Styled,
    Window, canvas, div, fill, point, px, size,
};
use hermes_auth::{AccountInfo, TextureKind};
use hermes_core::AccountKind;
use hermes_skin_render::{
    ArmModel, Camera, PixelOrder, Pose, Renderer, Scene, Texture, cape_front, cape_scale, default_model_is_slim,
    head_front, normalize_skin,
};

use crate::theme::colors;
use crate::ui::{skin_art, skin_store};

/// Largest PNG accepted for a local skin or a cape.
const MAX_PNG_BYTES: usize = 1024 * 1024;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A decoded texture: a normalized 64×64 skin, or a cape with a valid size.
#[derive(Debug)]
pub struct SkinTexture {
    /// Unique per instance (render caches).
    id: u64,
    tex: Texture,
}

impl PartialEq for SkinTexture {
    fn eq(&self, other: &Self) -> bool {
        self.tex == other.tex
    }
}

fn decode_png(png: &[u8], max_side: u32) -> Option<Texture> {
    if png.len() > MAX_PNG_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(4 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Texture::from_rgba(w, h, img.into_raw())
}

impl SkinTexture {
    fn wrap(tex: Texture) -> Self {
        Self { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), tex }
    }

    /// Decodes an untrusted skin PNG (64×64, or legacy 64×32 converted to 64×64).
    pub fn decode(png: &[u8]) -> Option<Self> {
        Self::from_skin_texture(&decode_png(png, 64)?)
    }

    /// Decodes an untrusted cape PNG (64×32 and multiples, or 22×17).
    pub fn decode_cape(png: &[u8]) -> Option<Self> {
        Self::from_cape_texture(decode_png(png, 512)?)
    }

    pub fn from_skin_texture(tex: &Texture) -> Option<Self> {
        normalize_skin(tex).map(Self::wrap)
    }

    pub fn from_cape_texture(tex: Texture) -> Option<Self> {
        cape_scale(&tex).map(|_| Self::wrap(tex))
    }

    pub fn texture(&self) -> &Texture {
        &self.tex
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        self.tex.pixel(x, y)
    }

    /// Built-in "Steve-like" skin (drawn procedurally; no Mojang asset is bundled).
    pub fn fallback() -> Self {
        Self::fallback_with([0x2A, 0xA5, 0xA0, 255])
    }

    /// Fallback skin with another shirt colour (mock skin library).
    pub fn fallback_with(shirt: [u8; 4]) -> Self {
        Self::from_skin_texture(&skin_art::steve_like(shirt))
            .unwrap_or_else(|| Self::wrap(Texture::transparent(64, 64)))
    }

    /// The default skin of a player without a custom one, from the UUID (Steve-like or
    /// Alex-like, as the game picks Steve or Alex) and whether it uses slim arms.
    pub fn default_for(uuid: uuid::Uuid) -> (Arc<SkinTexture>, bool) {
        static STEVE: OnceLock<Arc<SkinTexture>> = OnceLock::new();
        static ALEX: OnceLock<Arc<SkinTexture>> = OnceLock::new();
        if default_model_is_slim(uuid.as_u128()) {
            let t = ALEX.get_or_init(|| {
                Arc::new(
                    Self::from_skin_texture(&skin_art::alex_like())
                        .unwrap_or_else(|| Self::wrap(Texture::transparent(64, 64))),
                )
            });
            (t.clone(), true)
        } else {
            (STEVE.get_or_init(|| Arc::new(Self::fallback())).clone(), false)
        }
    }
}

fn hsla(p: [u8; 4]) -> gpui_kit::Hsla {
    Rgba { r: p[0] as f32 / 255., g: p[1] as f32 / 255., b: p[2] as f32 / 255., a: p[3] as f32 / 255. }.into()
}

/// Paints a small texture as nearest-neighbour cells into `bounds` (avatars, cape thumbnails).
fn paint_texels(t: &Texture, bounds: Bounds<Pixels>, cell: f32, window: &mut Window) {
    for y in 0..t.height() {
        for x in 0..t.width() {
            let p = t.pixel(x, y);
            if p[3] == 0 {
                continue;
            }
            window.paint_quad(fill(
                Bounds::new(
                    point(bounds.origin.x + px(x as f32 * cell), bounds.origin.y + px(y as f32 * cell)),
                    // A hair larger than the cell so fractional cell sizes leave no seams.
                    size(px(cell + 0.25), px(cell + 0.25)),
                ),
                hsla(p),
            ));
        }
    }
}

/// Head (front face with the hat layer) at `side` pixels, used as the account avatar.
pub fn head_canvas(skin: Arc<SkinTexture>, side: f32) -> impl IntoElement {
    let head = head_front(&skin.tex);
    canvas(|_, _, _| (), move |bounds, (), window, _| paint_texels(&head, bounds, side / 8., window)).size(px(side))
}

/// Mojang's classic Steve skin, used for offline accounts (and players without a skin). It is
/// fetched at runtime from Mojang's texture server and cached like any other skin, never bundled
/// (it is Mojang's artwork). Offline (no network yet), the procedural Steve-like skin stands in.
pub const STEVE_SKIN_URL: &str =
    "https://textures.minecraft.net/texture/1a4af718455d4aab528e7a61f86fa25e6a369d1768dcb13f7df319a713eb810b";

/// The default skin for offline accounts: the real Steve once cached, else the built-in stand-in.
/// Classic (4 px) arms.
pub fn steve_skin(cx: &mut App) -> Arc<SkinTexture> {
    skin_store::skin(STEVE_SKIN_URL, cx).unwrap_or_else(|| {
        static FALLBACK: OnceLock<Arc<SkinTexture>> = OnceLock::new();
        FALLBACK.get_or_init(|| Arc::new(SkinTexture::fallback())).clone()
    })
}

/// The avatar of an account: its real skin head (Microsoft accounts with a custom skin), else the
/// default Steve/Alex-like head derived from the UUID. While a skin downloads, a neutral tile.
pub fn account_head(acc: &AccountInfo, side: f32, cx: &mut App) -> AnyElement {
    let url = if acc.kind == AccountKind::Microsoft { acc.skin_url.as_deref() } else { None };
    head_for(url, acc.profile.uuid, side, cx)
}

/// The single source of player heads (rail, accounts list, switcher menu, offline dialog): the
/// cached real skin of `skin_url` (face + hat, nearest neighbour), else Mojang's classic Steve
/// (offline accounts). While a skin downloads, a neutral tile (no default-skin flash). `_uuid` is
/// kept for callers; offline accounts no longer pick Steve/Alex from it.
pub fn head_for(skin_url: Option<&str>, _uuid: uuid::Uuid, side: f32, cx: &mut App) -> AnyElement {
    if let Some(url) = skin_url {
        if let Some(skin) = skin_store::skin(url, cx) {
            return head_canvas(skin, side).into_any_element();
        }
        if skin_store::is_loading(url, TextureKind::Skin, cx) {
            return div().size(px(side)).bg(colors(cx).surface3).into_any_element();
        }
    }
    if skin_store::is_loading(STEVE_SKIN_URL, TextureKind::Skin, cx) {
        return div().size(px(side)).bg(colors(cx).surface3).into_any_element();
    }
    head_canvas(steve_skin(cx), side).into_any_element()
}

/// The head of the default (active) account, for the rail; the built-in head without accounts.
pub fn active_account_head(side: f32, cx: &mut App) -> AnyElement {
    let account = crate::services::AppModels::get(cx).accounts.read(cx).default_account().cloned();
    match account {
        Some(acc) => account_head(&acc, side, cx),
        None => head_canvas(steve_skin(cx), side).into_any_element(),
    }
}

/// The cape's outer face scaled with nearest neighbour into a `w`×`h` slot (centred, whole
/// texels).
pub fn cape_thumbnail(cape: &SkinTexture, w: f32, h: f32) -> impl IntoElement {
    let front = cape_front(&cape.tex);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let Some(front) = &front else { return };
            let cell = (w / front.width() as f32).min(h / front.height() as f32);
            let cell = if cell >= 1. { cell.floor() } else { cell };
            let (fw, fh) = (front.width() as f32 * cell, front.height() as f32 * cell);
            let origin =
                point(bounds.origin.x + px(((w - fw) / 2.).round()), bounds.origin.y + px(((h - fh) / 2.).round()));
            paint_texels(front, Bounds::new(origin, size(px(fw), px(fh))), cell, window);
        },
    )
    .w(px(w))
    .h(px(h))
}

// ------------------------------------------------------------------------------- static renders

/// Cached static renders: (texture id, slim, width, height) → image.
#[derive(Default)]
struct ThumbnailCache(HashMap<(u64, bool, u32, u32), Arc<RenderImage>>);

impl Global for ThumbnailCache {}

/// Yaw of the default three-quarter view.
const DEFAULT_YAW: f32 = -0.45;
const DEFAULT_PITCH: f32 = 0.12;

fn to_render_image(width: u32, height: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

/// A static three-quarter 3D render of a skin (library tiles), `w`×`h` logical pixels.
pub fn skin_thumbnail(skin: Arc<SkinTexture>, slim: bool, w: f32, h: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let sf = window.scale_factor();
            let (dw, dh) = ((w * sf).round().max(1.) as u32, (h * sf).round().max(1.) as u32);
            if !cx.has_global::<ThumbnailCache>() {
                cx.set_global(ThumbnailCache::default());
            }
            let key = (skin.id, slim, dw, dh);
            let image = match cx.global::<ThumbnailCache>().0.get(&key) {
                Some(img) => img.clone(),
                None => {
                    let mut r = Renderer::new(dw, dh, 2);
                    let scene = Scene {
                        skin: &skin.tex,
                        cape: None,
                        arms: if slim { ArmModel::Slim } else { ArmModel::Classic },
                        overlay: true,
                        pose: Pose::rest(),
                        camera: Camera::fit(dw, dh, DEFAULT_YAW, DEFAULT_PITCH),
                    };
                    let Some(img) = to_render_image(dw, dh, r.render(&scene, PixelOrder::Bgra).to_vec()) else {
                        return;
                    };
                    cx.global_mut::<ThumbnailCache>().0.insert(key, img.clone());
                    img
                }
            };
            let _ = window.paint_image(bounds, bounds, Default::default(), image, 0, false);
        },
    )
    .w(px(w))
    .h(px(h))
}

// ------------------------------------------------------------------------------ interactive 3D

/// Radians per logical pixel of drag.
const DRAG_YAW: f32 = 0.0125;
const DRAG_PITCH: f32 = 0.006;
const PITCH_RANGE: (f32, f32) = (-0.35, 0.5);
/// Inertia decay per second (exponential) and the speed under which it stops.
const INERTIA_DECAY: f32 = 4.5;
const MIN_SPIN: f32 = 0.05;
/// Largest buffer rendered per frame (device pixels); bigger previews are upscaled by GPUI.
const MAX_BUFFER: u32 = 1400;

struct Drag {
    last: Point<Pixels>,
    at: Instant,
}

/// Interactive 3D skin preview (GPUI view).
pub struct SkinPreview {
    skin: Arc<SkinTexture>,
    cape: Option<Arc<SkinTexture>>,
    slim: bool,
    overlay: bool,
    yaw: f32,
    pitch: f32,
    /// Spin after a drag, radians per second.
    velocity: f32,
    /// Smooth turn towards this yaw (Front/Back button, reset).
    target: Option<(f32, f32)>,
    drag: Option<Drag>,
    epoch: Instant,
    last_frame: Option<Instant>,
    renderer: Renderer,
    image: Option<Arc<RenderImage>>,
    /// Size and samples of the last frame, and whether anything changed since (static frames are
    /// not re-rendered).
    rendered: Option<(u32, u32)>,
    dirty: bool,
    /// Average render time of the last frames (debug log).
    stats: (u32, std::time::Duration),
}

impl SkinPreview {
    pub fn new(skin: Arc<SkinTexture>) -> Self {
        // `HERMES_SKIN_VIEW=<yaw°>[,<pitch°>]` opens the preview at that angle (screenshots).
        let start = std::env::var("HERMES_SKIN_VIEW").ok().map(|v| {
            let mut it = v.split(',').map(|x| x.trim().parse::<f32>().ok());
            let yaw = it.next().flatten().map_or(DEFAULT_YAW, f32::to_radians);
            let pitch =
                it.next().flatten().map_or(DEFAULT_PITCH, |p| p.to_radians().clamp(PITCH_RANGE.0, PITCH_RANGE.1));
            (yaw, pitch)
        });
        let (yaw, pitch) = start.unwrap_or((DEFAULT_YAW, DEFAULT_PITCH));
        Self {
            skin,
            cape: None,
            slim: false,
            overlay: true,
            yaw,
            pitch,
            velocity: 0.,
            target: None,
            drag: None,
            epoch: Instant::now(),
            last_frame: None,
            renderer: Renderer::new(1, 1, 1),
            image: None,
            rendered: None,
            dirty: true,
            stats: (0, std::time::Duration::ZERO),
        }
    }

    /// Updates what is shown; re-renders only when something changed.
    pub fn set_model(
        &mut self,
        skin: Arc<SkinTexture>,
        cape: Option<Arc<SkinTexture>>,
        slim: bool,
        overlay: bool,
        cx: &mut Context<Self>,
    ) {
        let same_cape = match (&self.cape, &cape) {
            (None, None) => true,
            (Some(a), Some(b)) => a.id == b.id,
            _ => false,
        };
        if self.skin.id != skin.id || !same_cape || self.slim != slim || self.overlay != overlay {
            self.skin = skin;
            self.cape = cape;
            self.slim = slim;
            self.overlay = overlay;
            self.dirty = true;
            cx.notify();
        }
    }

    /// The back of the player is turned to the viewer.
    pub fn facing_back(&self) -> bool {
        let yaw = self.target.map_or(self.yaw, |t| t.0);
        yaw.cos() < 0.
    }

    /// "Front"/"Back" button: from a rotated front view, back to the default front view; from the
    /// default front view, turn to the back; from the back, to the front.
    pub fn toggle_facing(&mut self, cx: &mut Context<Self>) {
        let yaw = wrap_angle(self.target.map_or(self.yaw, |t| t.0));
        let at_default = (yaw - DEFAULT_YAW).abs() < 0.05 && (self.pitch - DEFAULT_PITCH).abs() < 0.05;
        if self.facing_back() || !at_default {
            self.turn_to(DEFAULT_YAW, cx);
        } else {
            self.turn_to(DEFAULT_YAW + PI, cx);
        }
    }

    /// Back to the default front view (double-click).
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.turn_to(DEFAULT_YAW, cx);
    }

    fn turn_to(&mut self, yaw: f32, cx: &mut Context<Self>) {
        self.velocity = 0.;
        // Shortest way around.
        let delta = wrap_angle(yaw - self.yaw);
        self.target = Some((self.yaw + delta, DEFAULT_PITCH));
        self.dirty = true;
        cx.notify();
    }

    fn drag_to(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        let dx = f32::from(pos.x - drag.last.x);
        let dy = f32::from(pos.y - drag.last.y);
        let now = Instant::now();
        let dt = now.duration_since(drag.at).as_secs_f32().max(1. / 240.);
        drag.last = pos;
        drag.at = now;
        self.yaw += dx * DRAG_YAW;
        self.pitch = (self.pitch + dy * DRAG_PITCH).clamp(PITCH_RANGE.0, PITCH_RANGE.1);
        // Smoothed angular speed for the inertia after release.
        self.velocity = self.velocity * 0.5 + (dx * DRAG_YAW / dt) * 0.5;
        self.dirty = true;
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.take() {
            // Released after holding still: no spin.
            if drag.at.elapsed().as_secs_f32() > 0.08 {
                self.velocity = 0.;
            }
            self.yaw = wrap_angle(self.yaw);
            cx.notify();
        }
    }

    /// Advances inertia and smooth turns. Returns whether more frames are needed for them.
    fn advance(&mut self, now: Instant, reduce_motion: bool) -> bool {
        let dt = self.last_frame.map_or(0., |t| now.duration_since(t).as_secs_f32().min(0.1));
        self.last_frame = Some(now);
        let mut moving = false;
        if let Some((yaw, pitch)) = self.target {
            if reduce_motion {
                self.yaw = yaw;
                self.pitch = pitch;
                self.target = None;
            } else {
                let k = 1. - (-dt * 12.).exp();
                self.yaw += (yaw - self.yaw) * k;
                self.pitch += (pitch - self.pitch) * k;
                if (yaw - self.yaw).abs() < 0.002 && (pitch - self.pitch).abs() < 0.002 {
                    self.yaw = wrap_angle(yaw);
                    self.pitch = pitch;
                    self.target = None;
                }
                moving = true;
            }
            self.dirty = true;
        } else if self.drag.is_none() && self.velocity != 0. {
            if reduce_motion || self.velocity.abs() < MIN_SPIN {
                self.velocity = 0.;
            } else {
                self.yaw = wrap_angle(self.yaw + self.velocity * dt);
                self.velocity *= (-dt * INERTIA_DECAY).exp();
                self.dirty = true;
                moving = true;
            }
        }
        moving
    }

    /// Renders a frame if needed. Returns the image to paint, the image to drop (replaced) and
    /// the camera (for the ground shadow).
    fn frame(
        &mut self,
        width: u32,
        height: u32,
        reduce_motion: bool,
    ) -> (Option<Arc<RenderImage>>, Option<Arc<RenderImage>>, Camera, bool) {
        let now = Instant::now();
        let moving = self.advance(now, reduce_motion);
        let animate = !reduce_motion;
        let camera = Camera::fit(width, height, self.yaw, self.pitch);
        if !(self.dirty || animate || self.rendered != Some((width, height))) && self.image.is_some() {
            return (self.image.clone(), None, camera, moving);
        }
        self.renderer.resize(width, height);
        let pose = if animate { Pose::idle(now.duration_since(self.epoch).as_secs_f32()) } else { Pose::rest() };
        let scene = Scene {
            skin: &self.skin.tex,
            cape: self.cape.as_ref().map(|c| &c.tex),
            arms: if self.slim { ArmModel::Slim } else { ArmModel::Classic },
            overlay: self.overlay,
            pose,
            camera,
        };
        let started = Instant::now();
        let bgra = self.renderer.render(&scene, PixelOrder::Bgra).to_vec();
        self.stats.0 += 1;
        self.stats.1 += started.elapsed();
        if self.stats.0 == 120 {
            tracing::debug!(
                "skin preview {width}x{height}: {:?} per frame (software rasterizer)",
                self.stats.1 / self.stats.0
            );
            self.stats = (0, std::time::Duration::ZERO);
        }
        let new = to_render_image(width, height, bgra);
        let old = if new.is_some() { std::mem::replace(&mut self.image, new) } else { None };
        self.rendered = Some((width, height));
        self.dirty = false;
        (self.image.clone(), old, camera, moving || animate)
    }
}

fn wrap_angle(a: f32) -> f32 {
    let a = a.rem_euclid(TAU);
    if a > PI { a - TAU } else { a }
}

/// Reduce motion: the app setting (Settings → Appearance) or GPUI's flag.
fn reduce_motion(cx: &App) -> bool {
    cx.reduce_motion()
        || cx.try_global::<crate::settings::AppSettings>().is_some_and(|s| s.config.appearance.reduce_motion)
}

impl Render for SkinPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let dragging = self.drag.is_some();
        let shadow = colors(cx).surface3;
        div()
            .id("skin-preview")
            .size_full()
            .cursor(if dragging { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        this.drag = None;
                        this.reset(cx);
                        return;
                    }
                    this.target = None;
                    this.velocity = 0.;
                    this.drag = Some(Drag { last: ev.position, at: Instant::now() });
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        let sf = window.scale_factor();
                        let w = (f32::from(bounds.size.width) * sf).round().clamp(1., MAX_BUFFER as f32) as u32;
                        let h = (f32::from(bounds.size.height) * sf).round().clamp(1., MAX_BUFFER as f32) as u32;
                        let reduce = reduce_motion(cx);
                        let (image, old, camera, more) = entity.update(cx, |this, _| this.frame(w, h, reduce));
                        if let Some(old) = old {
                            let _ = window.drop_image(old);
                        }
                        // Ground shadow under the feet.
                        let feet = project(&camera, [0., 0., 0.], w, h);
                        let (sw, sh) = (camera.scale * 12. / sf, camera.scale * (1.4 + 5. * camera.pitch.max(0.)) / sf);
                        let center = point(
                            bounds.origin.x + px(feet[0] * f32::from(bounds.size.width) / w as f32),
                            bounds.origin.y + px(feet[1] * f32::from(bounds.size.height) / h as f32),
                        );
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    point(center.x - px(sw / 2.), center.y - px(sh / 2.)),
                                    size(px(sw), px(sh)),
                                ),
                                shadow,
                            )
                            .corner_radii(px(sh / 2.)),
                        );
                        if let Some(image) = image {
                            let _ = window.paint_image(bounds, bounds, Default::default(), image, 0, false);
                        }
                        if more {
                            window.request_animation_frame();
                        }
                        if dragging {
                            let e = entity.clone();
                            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    e.update(cx, |this, cx| this.drag_to(ev.position, cx));
                                }
                            });
                            let e = entity.clone();
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    e.update(cx, |this, cx| this.end_drag(cx));
                                }
                            });
                        }
                    },
                )
                .size_full(),
            )
    }
}

/// Projects a model point to output pixels with the renderer's camera conventions.
fn project(cam: &Camera, p: [f32; 3], width: u32, height: u32) -> [f32; 2] {
    let q = [p[0] - cam.target[0], p[1] - cam.target[1], p[2] - cam.target[2]];
    let (sy, cy) = cam.yaw.sin_cos();
    let q = [q[0] * cy + q[2] * sy, q[1], -q[0] * sy + q[2] * cy];
    let (sp, cp) = cam.pitch.sin_cos();
    let q = [q[0], q[1] * cp - q[2] * sp, q[1] * sp + q[2] * cp];
    let k = cam.scale * cam.distance / (cam.distance - q[2]).max(1.);
    [width as f32 / 2. + q[0] * k, height as f32 / 2. - q[1] * k]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([1, 2, 3, 255]));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn decodes_skins_and_capes() {
        assert!(SkinTexture::decode(&png(64, 64)).is_some());
        let legacy = SkinTexture::decode(&png(64, 32)).unwrap();
        assert_eq!(legacy.texture().height(), 64, "legacy skins are converted");
        assert!(SkinTexture::decode(&png(32, 32)).is_none());
        assert!(SkinTexture::decode(&png(128, 128)).is_none());
        assert!(SkinTexture::decode(b"not a png").is_none());
        assert!(SkinTexture::decode_cape(&png(64, 32)).is_some());
        assert!(SkinTexture::decode_cape(&png(22, 17)).is_some());
        assert!(SkinTexture::decode_cape(&png(64, 64)).is_none());
    }

    #[test]
    fn default_heads_follow_the_uuid() {
        let steve = uuid::Uuid::from_u128(2);
        let alex = uuid::Uuid::from_u128(1);
        assert!(!SkinTexture::default_for(steve).1);
        assert!(SkinTexture::default_for(alex).1);
        assert_ne!(SkinTexture::default_for(steve).0.pixel(8, 0), SkinTexture::default_for(alex).0.pixel(8, 0));
    }

    #[test]
    fn angles_wrap_and_projection_centres_the_model() {
        assert!((wrap_angle(3. * PI) - PI).abs() < 1e-4);
        assert!((wrap_angle(-0.5) + 0.5).abs() < 1e-6);
        let cam = Camera::fit(400, 500, 0., 0.);
        let c = project(&cam, cam.target, 400, 500);
        assert!((c[0] - 200.).abs() < 1e-3 && (c[1] - 250.).abs() < 1e-3);
        let feet = project(&cam, [0., 0., 0.], 400, 500);
        assert!(feet[1] > 250. && feet[1] < 500.);
    }

    #[test]
    fn inertia_decays_and_turns_settle() {
        let mut p = SkinPreview::new(Arc::new(SkinTexture::fallback()));
        p.velocity = 3.;
        let t0 = Instant::now();
        p.last_frame = Some(t0);
        let mut t = t0;
        for _ in 0..200 {
            t += std::time::Duration::from_millis(16);
            p.advance(t, false);
        }
        assert_eq!(p.velocity, 0.);
        p.target = Some((1.0, DEFAULT_PITCH));
        for _ in 0..200 {
            t += std::time::Duration::from_millis(16);
            p.advance(t, false);
        }
        assert!(p.target.is_none() && (p.yaw - 1.0).abs() < 0.01);
        // Reduce motion: turns are immediate, spins stop.
        p.target = Some((-1.0, DEFAULT_PITCH));
        p.velocity = 2.;
        p.advance(t, true);
        assert_eq!(p.yaw, -1.0);
    }
}
