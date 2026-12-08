//! The rasterizer: perspective projection, back-face culling for the opaque base layer, z-buffer,
//! perspective-correct nearest-neighbour texturing, alpha test/blend for the second layer and the
//! cape, flat directional shading and optional supersampling (docs/03 §2.5.2, option A).

use crate::model::{
    ArmModel, CAPE_SIZE, Face, Pose, UvRect, Vec3, box_face_uv, cape_to_model, face_corners, player_parts, rotate_part,
    rotate_x, rotate_y,
};
use crate::texture::{Texture, blend, cape_scale};

/// Orbit camera looking at the player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// Turn around the vertical axis, radians. 0 shows the front; positive turns the player's
    /// front towards the viewer's right.
    pub yaw: f32,
    /// Tilt, radians. Positive looks down on the player from above.
    pub pitch: f32,
    /// Output pixels per model texel at the depth of `target`.
    pub scale: f32,
    /// Distance from the eye to `target`, in texels. Larger is flatter (less perspective).
    pub distance: f32,
    /// Model-space point drawn at the centre of the image.
    pub target: Vec3,
}

impl Camera {
    /// Default eye distance: a mild perspective, close to a 30° field of view on the model.
    pub const DEFAULT_DISTANCE: f32 = 64.;

    /// A camera that fits the whole player (with the hat layer and the cape) in a `width`×`height`
    /// image.
    pub fn fit(width: u32, height: u32, yaw: f32, pitch: f32) -> Self {
        let scale = (height as f32 / 41.).min(width as f32 / 27.).max(0.1);
        Self { yaw, pitch, scale, distance: Self::DEFAULT_DISTANCE, target: [0., 15.5, 0.] }
    }

    /// Model space → camera space (`z` towards the eye).
    fn view(&self, p: Vec3) -> Vec3 {
        let p = [p[0] - self.target[0], p[1] - self.target[1], p[2] - self.target[2]];
        rotate_x(rotate_y(p, self.yaw), self.pitch)
    }
}

/// What to draw.
#[derive(Clone, Copy, Debug)]
pub struct Scene<'a> {
    /// A normalized 64×64 skin ([`crate::normalize_skin`]).
    pub skin: &'a Texture,
    /// A cape texture (see [`crate::cape_scale`]); invalid sizes are ignored.
    pub cape: Option<&'a Texture>,
    pub arms: ArmModel,
    /// Draw the second layer (hat, jacket, sleeves, pants).
    pub overlay: bool,
    pub pose: Pose,
    pub camera: Camera,
}

/// Byte order of [`Renderer::render`]'s output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelOrder {
    Rgba,
    /// What GPUI's `RenderImage` expects.
    Bgra,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Skin,
    Cape(u32),
}

/// A textured quad in camera space.
#[derive(Clone, Copy)]
struct Quad {
    /// TL, TR, BR, BL of the texture rectangle.
    corners: [Vec3; 4],
    uv: UvRect,
    source: Source,
    /// Drop faces turned away from the eye (closed opaque boxes only).
    cull: bool,
    /// Second layer: alpha-tested and blended.
    translucent: bool,
}

#[derive(Clone, Copy)]
struct Vertex {
    x: f32,
    y: f32,
    /// 1 / eye distance.
    iw: f32,
    u_iw: f32,
    v_iw: f32,
}

/// Reusable software renderer. Keeps its buffers between frames; allocates only on resize.
pub struct Renderer {
    width: u32,
    height: u32,
    samples: u32,
    color: Vec<[u8; 4]>,
    depth: Vec<f32>,
    out: Vec<u8>,
    quads: Vec<Quad>,
    /// Supersampled-pixel bounds touched by the current frame (`x0, y0, x1, y1`, exclusive).
    drawn: [i32; 4],
    /// Output-pixel bounds written by the previous frame: only that area is cleared.
    dirty: Option<[usize; 4]>,
}

const EMPTY: [i32; 4] = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];

/// Faces closer than this to the eye are skipped (no near-plane clipping needed for an orbiting
/// camera that stays outside the model).
const NEAR: f32 = 1.0;

impl Renderer {
    /// A renderer for `width`×`height` output pixels, with `samples`×`samples` supersampling
    /// (1 = none; clamped to 1..=4).
    pub fn new(width: u32, height: u32, samples: u32) -> Self {
        let mut r = Self {
            width: 0,
            height: 0,
            samples: samples.clamp(1, 4),
            color: Vec::new(),
            depth: Vec::new(),
            out: Vec::new(),
            quads: Vec::with_capacity(96),
            drawn: EMPTY,
            dirty: None,
        };
        r.resize(width, height);
        r
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn samples(&self) -> u32 {
        self.samples
    }

    /// Changes the output size (sides clamped to 1..=4096).
    pub fn resize(&mut self, width: u32, height: u32) {
        let (width, height) = (width.clamp(1, 4096), height.clamp(1, 4096));
        if (width, height) == (self.width, self.height) {
            return;
        }
        self.width = width;
        self.height = height;
        let n = (width * self.samples) as usize * (height * self.samples) as usize;
        self.color = vec![[0; 4]; n];
        self.depth = vec![0.; n];
        self.out = vec![0; (width * height * 4) as usize];
        self.dirty = None;
    }

    /// Clears what the previous frame drew (buffers outside it are still clear).
    fn clear_dirty(&mut self) {
        let Some([x0, y0, x1, y1]) = self.dirty.take() else { return };
        let s = self.samples as usize;
        let (w, fw) = (self.width as usize, self.width as usize * s);
        for y in y0 * s..y1 * s {
            self.color[y * fw + x0 * s..y * fw + x1 * s].fill([0; 4]);
            self.depth[y * fw + x0 * s..y * fw + x1 * s].fill(0.);
        }
        for y in y0..y1 {
            self.out[(y * w + x0) * 4..(y * w + x1) * 4].fill(0);
        }
    }

    /// Renders the scene on a transparent background and returns the `width`×`height` image
    /// (straight alpha, rows top to bottom). The camera's `scale` is in output pixels.
    pub fn render(&mut self, scene: &Scene, order: PixelOrder) -> &[u8] {
        self.clear_dirty();
        self.drawn = EMPTY;
        self.build_quads(scene);
        let s = self.samples as f32;
        let (cx, cy) = (self.width as f32 * s / 2., self.height as f32 * s / 2.);
        let cam = scene.camera;
        let focal = cam.scale * s * cam.distance;
        let quads = std::mem::take(&mut self.quads);
        // Opaque first (z-buffered, any order), then the translucent second layer back to front.
        let mut translucent: Vec<(f32, Quad)> = Vec::new();
        for q in &quads {
            if q.translucent {
                let z = q.corners.iter().map(|c| c[2]).sum::<f32>() / 4.;
                translucent.push((z, *q));
                continue;
            }
            self.draw_quad(q, scene, focal, cx, cy);
        }
        translucent.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, q) in &translucent {
            self.draw_quad(q, scene, focal, cx, cy);
        }
        self.quads = quads;
        if self.drawn[0] < self.drawn[2] {
            let s = self.samples as i32;
            let d = self.drawn;
            let rect = [
                (d[0] / s).max(0) as usize,
                (d[1] / s).max(0) as usize,
                ((d[2] + s - 1) / s).min(self.width as i32) as usize,
                ((d[3] + s - 1) / s).min(self.height as i32) as usize,
            ];
            self.resolve(rect, order);
            self.dirty = Some(rect);
        }
        &self.out
    }

    fn build_quads(&mut self, scene: &Scene) {
        self.quads.clear();
        let cam = &scene.camera;
        for spec in player_parts(scene.arms) {
            let rot = scene.pose.rotation(spec.part);
            let [w, h, d] = spec.size;
            let min = spec.min;
            let max = [min[0] + w as f32, min[1] + h as f32, min[2] + d as f32];
            let layers: &[(bool, (u32, u32), f32)] = if scene.overlay {
                &[(false, spec.base_uv, 0.), (true, spec.overlay_uv, spec.inflate)]
            } else {
                &[(false, spec.base_uv, 0.)]
            };
            for &(translucent, (u, v), grow) in layers {
                let lo = [min[0] - grow, min[1] - grow, min[2] - grow];
                let hi = [max[0] + grow, max[1] + grow, max[2] + grow];
                for face in Face::ALL {
                    let uv = box_face_uv(u, v, w, h, d, face);
                    if translucent && !any_visible(scene.skin, uv) {
                        continue;
                    }
                    let corners = face_corners(lo, hi, face).map(|c| cam.view(rotate_part(c, spec.pivot, rot)));
                    self.quads.push(Quad { corners, uv, source: Source::Skin, cull: !translucent, translucent });
                }
            }
        }
        if let Some(cape) = scene.cape
            && let Some(k) = cape_scale(cape)
        {
            let [w, h, d] = CAPE_SIZE;
            let lo = [-(w as f32) / 2., -(h as f32), 0.];
            let hi = [w as f32 / 2., 0., d as f32];
            for face in Face::ALL {
                let corners = face_corners(lo, hi, face).map(|c| cam.view(cape_to_model(c, scene.pose.cape_tilt)));
                let r = box_face_uv(0, 0, w, h, d, face);
                self.quads.push(Quad {
                    corners,
                    uv: UvRect { x: r.x * k, y: r.y * k, w: r.w * k, h: r.h * k },
                    source: Source::Cape(k),
                    cull: false,
                    translucent: false,
                });
            }
        }
    }

    fn draw_quad(&mut self, q: &Quad, scene: &Scene, focal: f32, cx: f32, cy: f32) {
        let dist = scene.camera.distance;
        if q.corners.iter().any(|c| dist - c[2] < NEAR) {
            return;
        }
        let r = q.uv;
        let uvs = [
            (r.x as f32, r.y as f32),
            ((r.x + r.w) as f32, r.y as f32),
            ((r.x + r.w) as f32, (r.y + r.h) as f32),
            (r.x as f32, (r.y + r.h) as f32),
        ];
        let verts: [Vertex; 4] = std::array::from_fn(|i| {
            let c = q.corners[i];
            let iw = 1. / (dist - c[2]);
            Vertex {
                x: cx + c[0] * focal * iw,
                y: cy - c[1] * focal * iw,
                iw,
                u_iw: uvs[i].0 * iw,
                v_iw: uvs[i].1 * iw,
            }
        });
        if q.cull {
            let a = verts[0];
            let (b, c) = (verts[1], verts[2]);
            let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
            if area <= 0. {
                return;
            }
        }
        let shade = shade(q.corners);
        let texture = match q.source {
            Source::Skin => scene.skin,
            Source::Cape(_) => match scene.cape {
                Some(t) => t,
                None => return,
            },
        };
        let face = FaceRaster { tex: texture, uv: r, shade: (shade * 256.) as u32, blend: q.translucent };
        self.quad(verts, &face);
    }

    /// Rasterizes a projected planar quad (convex on screen) in one pass: four edge functions,
    /// and `1/w`, `u/w`, `v/w` interpolated as screen-space planes (perspective-correct).
    fn quad(&mut self, mut v: [Vertex; 4], face: &FaceRaster) {
        let area2 = |v: &[Vertex; 4]| {
            (0..4)
                .map(|i| {
                    let (a, b) = (v[i], v[(i + 1) % 4]);
                    a.x * b.y - b.x * a.y
                })
                .sum::<f32>()
        };
        let area = area2(&v);
        if area.abs() < 1e-4 {
            return;
        }
        if area < 0. {
            // Seen from behind (second layer and cape are not culled): flip to positive winding.
            v = [v[0], v[3], v[2], v[1]];
        }
        let fw = (self.width * self.samples) as i32;
        let fh = (self.height * self.samples) as i32;
        let (mut lx, mut ly, mut hx, mut hy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in &v {
            lx = lx.min(p.x);
            ly = ly.min(p.y);
            hx = hx.max(p.x);
            hy = hy.max(p.y);
        }
        let min_x = (lx.floor() as i32).max(0);
        let max_x = (hx.ceil() as i32).min(fw - 1);
        let min_y = (ly.floor() as i32).max(0);
        let max_y = (hy.ceil() as i32).min(fh - 1);
        if min_x > max_x || min_y > max_y {
            return;
        }
        // Attribute planes from the corner triple with the largest area (robust for slivers).
        let tri = |i: usize, j: usize, k: usize| {
            let (a, b, c) = (v[i], v[j], v[k]);
            ((b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y), a, b, c)
        };
        let (t_area, a, b, c) = [tri(0, 1, 2), tri(0, 2, 3), tri(1, 2, 3), tri(0, 1, 3)]
            .into_iter()
            .max_by(|x, y| x.0.abs().total_cmp(&y.0.abs()))
            .unwrap_or(tri(0, 1, 2));
        if t_area.abs() < 1e-6 {
            return;
        }
        let plane = |fa: f32, fb: f32, fc: f32| {
            let dx = ((fb - fa) * (c.y - a.y) - (fc - fa) * (b.y - a.y)) / t_area;
            let dy = ((fc - fa) * (b.x - a.x) - (fb - fa) * (c.x - a.x)) / t_area;
            (fa, dx, dy)
        };
        let piw = plane(a.iw, b.iw, c.iw);
        let pu = plane(a.u_iw, b.u_iw, c.u_iw);
        let pv = plane(a.v_iw, b.v_iw, c.v_iw);
        let at = |p: (f32, f32, f32), x: f32, y: f32| p.0 + p.1 * (x - a.x) + p.2 * (y - a.y);

        self.drawn = [
            self.drawn[0].min(min_x),
            self.drawn[1].min(min_y),
            self.drawn[2].max(max_x + 1),
            self.drawn[3].max(max_y + 1),
        ];
        // Edge i runs from v[i] to v[i + 1]; e(p) >= 0 inside.
        let mut ex = [0f32; 4];
        let mut ey = [0f32; 4];
        let px0 = min_x as f32 + 0.5;
        let py0 = min_y as f32 + 0.5;
        let mut row_e = [0f32; 4];
        for i in 0..4 {
            let (p0, p1) = (v[i], v[(i + 1) % 4]);
            ex[i] = -(p1.y - p0.y);
            ey[i] = p1.x - p0.x;
            row_e[i] = (p1.x - p0.x) * (py0 - p0.y) - (p1.y - p0.y) * (px0 - p0.x);
        }
        let uv = face.uv;
        let (u_lo, u_hi) = (uv.x as f32, (uv.x + uv.w) as f32 - 0.001);
        let (v_lo, v_hi) = (uv.y as f32, (uv.y + uv.h) as f32 - 0.001);
        let (mut row_iw, mut row_u, mut row_v) = (at(piw, px0, py0), at(pu, px0, py0), at(pv, px0, py0));
        for y in min_y..=max_y {
            let mut e = row_e;
            let (mut iw, mut u_iw, mut v_iw) = (row_iw, row_u, row_v);
            let row = (y * fw) as usize;
            let mut entered = false;
            for x in min_x..=max_x {
                if e[0] >= 0. && e[1] >= 0. && e[2] >= 0. && e[3] >= 0. {
                    entered = true;
                    let i = row + x as usize;
                    if iw > self.depth[i] {
                        let inv = 1. / iw;
                        let u = (u_iw * inv).clamp(u_lo, u_hi);
                        let vv = (v_iw * inv).clamp(v_lo, v_hi);
                        let texel = face.tex.pixel(u as u32, vv as u32);
                        if texel[3] != 0 {
                            if !face.blend {
                                self.color[i] = lit([texel[0], texel[1], texel[2], 255], face.shade);
                                self.depth[i] = iw;
                            } else if texel[3] == 255 {
                                self.color[i] = lit(texel, face.shade);
                                self.depth[i] = iw;
                            } else {
                                self.color[i] = blend(self.color[i], lit(texel, face.shade));
                            }
                        }
                    }
                } else if entered {
                    // Convex: once out again, the rest of the row is outside.
                    break;
                }
                for k in 0..4 {
                    e[k] += ex[k];
                }
                iw += piw.1;
                u_iw += pu.1;
                v_iw += pv.1;
            }
            for k in 0..4 {
                row_e[k] += ey[k];
            }
            row_iw += piw.2;
            row_u += pu.2;
            row_v += pv.2;
        }
    }

    /// Box-filters the supersampled buffer into the output (premultiplied average, straight
    /// alpha out).
    fn resolve(&mut self, [x0, y0, x1, y1]: [usize; 4], order: PixelOrder) {
        let s = self.samples as usize;
        let fw = self.width as usize * s;
        let n = (s * s) as u32;
        for y in y0..y1 {
            for x in x0..x1 {
                let (mut r, mut g, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
                for sy in 0..s {
                    let row = (y * s + sy) * fw + x * s;
                    for p in &self.color[row..row + s] {
                        let pa = p[3] as u32;
                        r += p[0] as u32 * pa;
                        g += p[1] as u32 * pa;
                        b += p[2] as u32 * pa;
                        a += pa;
                    }
                }
                let o = (y * self.width as usize + x) * 4;
                let px = match (r.checked_div(a), g.checked_div(a), b.checked_div(a)) {
                    (Some(r), Some(g), Some(b)) => [r as u8, g as u8, b as u8, (a / n) as u8],
                    _ => [0; 4],
                };
                let px = match order {
                    PixelOrder::Rgba => px,
                    PixelOrder::Bgra => [px[2], px[1], px[0], px[3]],
                };
                self.out[o..o + 4].copy_from_slice(&px);
            }
        }
    }
}

/// `true` when the rectangle has at least one non-transparent texel (empty second-layer faces
/// are skipped).
fn any_visible(tex: &Texture, r: UvRect) -> bool {
    (r.y..r.y + r.h).any(|y| (r.x..r.x + r.w).any(|x| tex.pixel(x, y)[3] != 0))
}

struct FaceRaster<'a> {
    tex: &'a Texture,
    uv: UvRect,
    /// Light factor in 1/256 steps.
    shade: u32,
    blend: bool,
}

/// Flat shading from the face's camera-space normal: a key light from the upper left in front of
/// the player plus ambient light, so faces turned to the viewer are bright, the top slightly less
/// and the sides darker, as in the game's entity lighting.
fn shade(c: [Vec3; 4]) -> f32 {
    let e1 = [c[1][0] - c[0][0], c[1][1] - c[0][1], c[1][2] - c[0][2]];
    let e2 = [c[3][0] - c[0][0], c[3][1] - c[0][1], c[3][2] - c[0][2]];
    // Outward normal = e2 × e1 (see `face_corners`).
    let n = [e2[1] * e1[2] - e2[2] * e1[1], e2[2] * e1[0] - e2[0] * e1[2], e2[0] * e1[1] - e2[1] * e1[0]];
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if len == 0. {
        return 1.;
    }
    const L: Vec3 = [-0.29, 0.62, 0.73]; // normalized (-0.3, 0.65, 0.75)
    let ndl = (n[0] * L[0] + n[1] * L[1] + n[2] * L[2]) / len;
    (0.58 + 0.45 * ndl.max(0.)).min(1.)
}

#[inline]
fn lit(p: [u8; 4], shade: u32) -> [u8; 4] {
    let f = |c: u8| ((c as u32 * shade + 128) >> 8).min(255) as u8;
    [f(p[0]), f(p[1]), f(p[2]), p[3]]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BodyPart;
    use crate::texture::normalize_skin;
    use std::f32::consts::PI;

    fn part_center(part: BodyPart) -> Vec3 {
        let p = player_parts(ArmModel::Classic).into_iter().find(|p| p.part == part).unwrap();
        [p.min[0] + p.size[0] as f32 / 2., p.min[1] + p.size[1] as f32 / 2., p.min[2] + p.size[2] as f32 / 2.]
    }

    /// A skin where every face of every base box has its own colour: (face × 30, part × 30, 200).
    /// The blue channel is a reference that survives shading.
    fn face_coded_skin() -> Texture {
        let mut t = Texture::transparent(64, 64);
        for (pi, p) in player_parts(ArmModel::Classic).iter().enumerate() {
            let (u, v) = p.base_uv;
            for (fi, f) in Face::ALL.iter().enumerate() {
                let r = box_face_uv(u, v, p.size[0], p.size[1], p.size[2], *f);
                t.fill_rect(r.x, r.y, r.w, r.h, [fi as u8 * 30, pi as u8 * 30, 200, 255]);
            }
        }
        t
    }

    /// (face index in `Face::ALL`, part index in `player_parts`) of a pixel of `face_coded_skin`.
    fn ids(px: [u8; 4]) -> (usize, usize) {
        assert_eq!(px[3], 255, "{px:?}");
        let k = 200. / px[2] as f32;
        ((px[0] as f32 * k / 30.).round() as usize, (px[1] as f32 * k / 30.).round() as usize)
    }

    fn camera(yaw: f32, pitch: f32) -> Camera {
        let mut cam = Camera::fit(160, 240, yaw, pitch);
        cam.distance = 10_000.; // nearly orthographic: easy to reason about positions
        cam
    }

    fn render(skin: &Texture, cape: Option<&Texture>, yaw: f32, pitch: f32, overlay: bool) -> Vec<u8> {
        let mut r = Renderer::new(160, 240, 1);
        let scene =
            Scene { skin, cape, arms: ArmModel::Classic, overlay, pose: Pose::default(), camera: camera(yaw, pitch) };
        r.render(&scene, PixelOrder::Rgba).to_vec()
    }

    /// Projects a model point with the same camera as `render` and reads the pixel there.
    fn pixel_at(out: &[u8], p: Vec3, yaw: f32, pitch: f32) -> [u8; 4] {
        let cam = camera(yaw, pitch);
        let c = cam.view(p);
        let iw = 1. / (cam.distance - c[2]);
        let x = (80. + c[0] * cam.scale * cam.distance * iw) as usize;
        let y = (120. - c[1] * cam.scale * cam.distance * iw) as usize;
        let i = (y * 160 + x) * 4;
        [out[i], out[i + 1], out[i + 2], out[i + 3]]
    }

    #[test]
    fn front_view_shows_front_faces() {
        let out = render(&face_coded_skin(), None, 0., 0., false);
        let head = part_center(BodyPart::Head);
        assert_eq!(ids(pixel_at(&out, [head[0], head[1], 4.], 0., 0.)), (0, 0));
        // The player's right arm is on the viewer's left.
        let arm = part_center(BodyPart::RightArm);
        assert!(arm[0] < 0.);
        assert_eq!(ids(pixel_at(&out, [arm[0], arm[1], 2.], 0., 0.)), (0, 2));
        let leg = part_center(BodyPart::LeftLeg);
        assert_eq!(ids(pixel_at(&out, [leg[0], leg[1], 2.], 0., 0.)), (0, 5));
    }

    #[test]
    fn back_view_shows_back_faces() {
        let out = render(&face_coded_skin(), None, PI, 0., false);
        let body = part_center(BodyPart::Body);
        assert_eq!(ids(pixel_at(&out, [body[0], body[1], -2.], PI, 0.)), (1, 1));
        let arm = part_center(BodyPart::LeftArm);
        assert_eq!(ids(pixel_at(&out, [arm[0], arm[1], -2.], PI, 0.)), (1, 3));
    }

    #[test]
    fn side_and_top_views_pick_the_right_faces() {
        let skin = face_coded_skin();
        // Turned so the player's left side (+x) faces the viewer.
        let out = render(&skin, None, -PI / 2., 0., false);
        assert_eq!(ids(pixel_at(&out, [4., 28., 0.], -PI / 2., 0.)), (3, 0));
        // And the right side (-x).
        let out = render(&skin, None, PI / 2., 0., false);
        assert_eq!(ids(pixel_at(&out, [-4., 28., 0.], PI / 2., 0.)), (2, 0));
        // From above: the head's top.
        let pitch = PI / 2. - 0.01;
        let out = render(&skin, None, 0., pitch, false);
        assert_eq!(ids(pixel_at(&out, [0., 32., 0.], 0., pitch)), (4, 0));
        // From below: the soles.
        let out = render(&skin, None, 0., -pitch, false);
        assert_eq!(ids(pixel_at(&out, [-2., 0., 0.], 0., -pitch)), (5, 4));
    }

    #[test]
    fn depth_order_near_face_wins() {
        let skin = face_coded_skin();
        for (yaw, z, face) in [(0.0, 4., 0), (PI, -4., 1), (0.3, 4., 0), (PI - 0.3, -4., 1)] {
            let out = render(&skin, None, yaw, 0.1, false);
            assert_eq!(ids(pixel_at(&out, [0., 28., z], yaw, 0.1)).0, face, "yaw {yaw}");
        }
        // The head is in front of the body seen from above-front.
        let out = render(&skin, None, 0., 0.6, false);
        assert_eq!(ids(pixel_at(&out, [0., 24.5, 4.], 0., 0.6)).1, 0);
    }

    #[test]
    fn texel_orientation_on_the_front_face() {
        // The head front's top-left texel (8, 8) must appear at the top of the player's right
        // side (-x), which is the viewer's top-left.
        let mut skin = normalize_skin(&Texture::transparent(64, 64)).unwrap();
        skin.fill_rect(8, 8, 8, 8, [0, 0, 255, 255]);
        skin.set_pixel(8, 8, [255, 0, 0, 255]);
        let out = render(&skin, None, 0., 0., false);
        let p = pixel_at(&out, [-3.5, 31.5, 4.], 0., 0.);
        assert!(p[0] > 100 && p[2] == 0, "{p:?}");
        let p = pixel_at(&out, [3.5, 31.5, 4.], 0., 0.);
        assert!(p[2] > 100 && p[0] == 0, "{p:?}");
    }

    #[test]
    fn overlay_is_drawn_in_front_and_transparent_texels_show_the_base() {
        let mut skin = Texture::transparent(64, 64);
        skin.fill_rect(0, 0, 64, 64, [0, 0, 200, 255]);
        let mut skin = normalize_skin(&skin).unwrap();
        // Hat: clear everything, then one opaque red texel at the front's top-left.
        skin.fill_rect(32, 0, 32, 16, [0, 0, 0, 0]);
        skin.set_pixel(40, 8, [255, 0, 0, 255]);
        let out = render(&skin, None, 0., 0., true);
        let hat = pixel_at(&out, [-3.6, 31.6, 4.5], 0., 0.);
        assert!(hat[0] > 100, "hat texel visible: {hat:?}");
        let base = pixel_at(&out, [2., 28., 4.], 0., 0.);
        assert!(base[2] > 100 && base[0] == 0, "transparent hat shows the face: {base:?}");
        let out = render(&skin, None, 0., 0., false);
        let p = pixel_at(&out, [-3.6, 31.6, 4.], 0., 0.);
        assert_eq!(p[0], 0, "no second layer: {p:?}");
    }

    #[test]
    fn cape_is_visible_from_behind_only() {
        let skin = normalize_skin(&Texture::transparent(64, 64)).unwrap();
        let mut cape = Texture::transparent(64, 32);
        cape.fill_rect(0, 0, 22, 17, [0, 255, 0, 255]);
        let back = render(&skin, Some(&cape), PI, 0., false);
        let p = pixel_at(&back, [0., 18., -4.], PI, 0.);
        assert!(p[1] > 100 && p[0] == 0, "cape seen from behind: {p:?}");
        let front = render(&skin, Some(&cape), 0., 0., false);
        let p = pixel_at(&front, [0., 18., 2.], 0., 0.);
        assert_eq!(p[1], 0, "the body hides the cape from the front: {p:?}");
        // An invalid cape size is ignored.
        let bad = Texture::transparent(30, 30);
        assert_eq!(render(&skin, Some(&bad), PI, 0., false), render(&skin, None, PI, 0., false));
    }

    #[test]
    fn slim_arms_are_narrower() {
        let skin = normalize_skin(&Texture::transparent(64, 64)).unwrap();
        let cam = camera(0., 0.);
        let mut widths = Vec::new();
        for arms in [ArmModel::Classic, ArmModel::Slim] {
            let mut r = Renderer::new(160, 240, 1);
            let scene = Scene { skin: &skin, cape: None, arms, overlay: false, pose: Pose::default(), camera: cam };
            let out = r.render(&scene, PixelOrder::Rgba).to_vec();
            // Opaque pixels on a row through the arms and the body (y = 18).
            let y = (120. - (18. - cam.target[1]) * cam.scale) as usize;
            widths.push((0..160).filter(|x| out[(y * 160 + x) * 4 + 3] > 0).count());
        }
        let expected = 2. * cam.scale; // one texel narrower per arm
        assert!(((widths[0] - widths[1]) as f32 - expected).abs() <= 2., "{widths:?}");
    }

    #[test]
    fn supersampling_keeps_size_and_order() {
        let skin = face_coded_skin();
        let mut r = Renderer::new(80, 120, 2);
        let scene = Scene {
            skin: &skin,
            cape: None,
            arms: ArmModel::Classic,
            overlay: true,
            pose: Pose::idle(0.5),
            camera: Camera::fit(80, 120, 0.6, 0.2),
        };
        let rgba = r.render(&scene, PixelOrder::Rgba).to_vec();
        let bgra = r.render(&scene, PixelOrder::Bgra).to_vec();
        assert_eq!(rgba.len(), 80 * 120 * 4);
        for (a, b) in rgba.chunks(4).zip(bgra.chunks(4)) {
            assert_eq!([a[2], a[1], a[0], a[3]], [b[0], b[1], b[2], b[3]]);
        }
        assert!(rgba.chunks(4).any(|p| p[3] == 255));
        assert_eq!(&rgba[0..4], &[0, 0, 0, 0]);
    }

    #[test]
    fn frame_time_is_small() {
        // Not a benchmark: guards against accidental quadratic work. Worst case: every overlay
        // texel opaque, cape on, ~400×500 output.
        let mut skin = Texture::transparent(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                skin.set_pixel(x, y, [(x * 4) as u8, (y * 4) as u8, 90, if (x + y) % 3 == 0 { 0 } else { 255 }]);
            }
        }
        let skin = normalize_skin(&skin).unwrap();
        let mut cape = Texture::transparent(64, 32);
        cape.fill_rect(0, 0, 22, 17, [0, 255, 0, 255]);
        for samples in [1, 2] {
            let mut r = Renderer::new(400, 500, samples);
            let start = std::time::Instant::now();
            let frames = 30;
            for i in 0..frames {
                let scene = Scene {
                    skin: &skin,
                    cape: Some(&cape),
                    arms: ArmModel::Classic,
                    overlay: true,
                    pose: Pose::idle(i as f32 / 60.),
                    camera: Camera::fit(400, 500, i as f32 * 0.1, 0.15),
                };
                r.render(&scene, PixelOrder::Bgra);
            }
            let per_frame = start.elapsed() / frames;
            eprintln!("400x500, {samples}x{samples} samples: {per_frame:?} per frame");
            assert!(per_frame < std::time::Duration::from_millis(500));
        }
    }
}
