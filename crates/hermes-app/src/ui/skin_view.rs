//! 2D front/back render of a Minecraft skin texture (64×64, or legacy 64×32), with the classic
//! (4 px) and slim (3 px) arm models and the second (overlay) layer. Painted as quads on a canvas.

use std::sync::Arc;

use gpui_kit::{Bounds, Hsla, IntoElement, Pixels, Rgba, Styled, canvas, fill, point, px, size};

/// Decoded RGBA texture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinTexture {
    pub width: u32,
    pub height: u32,
    rgba: Vec<u8>,
}

impl SkinTexture {
    /// Decodes an untrusted PNG skin (64×64 or 64×32 only).
    pub fn decode(png: &[u8]) -> Option<Self> {
        if png.len() > 1024 * 1024 {
            return None;
        }
        let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.to_rgba8();
        let (width, height) = img.dimensions();
        if width != 64 || !(height == 64 || height == 32) {
            return None;
        }
        Some(Self { width, height, rgba: img.into_raw() })
    }

    /// Decodes a cape texture (64×32, or multiples such as 22×17 HD variants are rejected).
    pub fn decode_cape(png: &[u8]) -> Option<Self> {
        if png.len() > 1024 * 1024 {
            return None;
        }
        let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.to_rgba8();
        let (width, height) = img.dimensions();
        if width < 22 || height < 17 || width > 512 || height > 256 {
            return None;
        }
        Some(Self { width, height, rgba: img.into_raw() })
    }

    pub fn is_legacy(&self) -> bool {
        self.height == 32
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0; 4];
        }
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }

    /// Built-in fallback ("Steve-like" colors drawn procedurally; no Mojang asset is bundled).
    pub fn fallback() -> Self {
        Self::fallback_with([0x2A, 0xA5, 0xA0, 255])
    }

    /// Fallback skin with another shirt color (mock skin library).
    pub fn fallback_with(shirt: [u8; 4]) -> Self {
        let mut rgba = vec![0u8; 64 * 64 * 4];
        let mut rect = |x0: u32, y0: u32, w: u32, h: u32, c: [u8; 4]| {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let i = ((y * 64 + x) * 4) as usize;
                    rgba[i..i + 4].copy_from_slice(&c);
                }
            }
        };
        let skin = [0xC4, 0x9A, 0x6C, 255];
        let hair = [0x3B, 0x2A, 0x1E, 255];
        let pants = [0x3A, 0x45, 0xA0, 255];
        let shoes = [0x55, 0x55, 0x55, 255];
        // Head (all faces) + hair on top rows.
        rect(0, 8, 32, 8, skin);
        rect(8, 0, 16, 8, hair);
        rect(0, 8, 32, 2, hair);
        rect(9, 12, 2, 1, [0xFF, 0xFF, 0xFF, 255]);
        rect(13, 12, 2, 1, [0xFF, 0xFF, 0xFF, 255]);
        rect(10, 12, 1, 1, [0x3A, 0x4F, 0xA0, 255]);
        rect(13, 12, 1, 1, [0x3A, 0x4F, 0xA0, 255]);
        rect(11, 14, 2, 1, [0x7A, 0x4E, 0x3A, 255]);
        // Body, arms, legs (base layer).
        rect(16, 16, 24, 16, shirt);
        rect(40, 16, 16, 16, shirt);
        rect(40, 26, 16, 6, skin);
        rect(32, 48, 16, 16, shirt);
        rect(32, 58, 16, 6, skin);
        rect(0, 16, 16, 16, pants);
        rect(0, 28, 16, 4, shoes);
        rect(16, 48, 16, 16, pants);
        rect(16, 60, 16, 4, shoes);
        Self { width: 64, height: 64, rgba }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Facing {
    Front,
    Back,
}

/// A face rectangle copied from the texture: `(src_x, src_y, w, h, dst_x, dst_y, mirror)`.
type Part = (u32, u32, u32, u32, u32, u32, bool);

/// Base and overlay parts for a facing on a 16×32 canvas grid.
fn parts(facing: Facing, slim: bool, legacy: bool) -> (Vec<Part>, Vec<Part>) {
    let aw = if slim { 3 } else { 4 };
    // Player's right arm/leg is on the viewer's left when facing front.
    match facing {
        Facing::Front => {
            let (la_x, la_y, la_m) = if legacy { (44, 20, true) } else { (36, 52, false) };
            let (ll_x, ll_y, ll_m) = if legacy { (4, 20, true) } else { (20, 52, false) };
            let base = vec![
                (8, 8, 8, 8, 4, 0, false),
                (20, 20, 8, 12, 4, 8, false),
                (44, 20, aw, 12, 4 - aw, 8, false),
                (la_x, la_y, aw, 12, 12, 8, la_m),
                (4, 20, 4, 12, 4, 20, false),
                (ll_x, ll_y, 4, 12, 8, 20, ll_m),
            ];
            let mut over = vec![(40, 8, 8, 8, 4, 0, false)];
            if !legacy {
                over.extend([
                    (20, 36, 8, 12, 4, 8, false),
                    (44, 36, aw, 12, 4 - aw, 8, false),
                    (52, 52, aw, 12, 12, 8, false),
                    (4, 36, 4, 12, 4, 20, false),
                    (4, 52, 4, 12, 8, 20, false),
                ]);
            }
            (base, over)
        }
        Facing::Back => {
            let ra_x = 52 - (4 - aw);
            let (la_x, la_y, la_m) = if legacy { (ra_x, 20, true) } else { (44 - (4 - aw), 52, false) };
            let (ll_x, ll_y, ll_m) = if legacy { (12, 20, true) } else { (28, 52, false) };
            let base = vec![
                (24, 8, 8, 8, 4, 0, false),
                (32, 20, 8, 12, 4, 8, false),
                (la_x, la_y, aw, 12, 4 - aw, 8, la_m),
                (ra_x, 20, aw, 12, 12, 8, false),
                (ll_x, ll_y, 4, 12, 4, 20, ll_m),
                (12, 20, 4, 12, 8, 20, false),
            ];
            let mut over = vec![(56, 8, 8, 8, 4, 0, false)];
            if !legacy {
                over.extend([
                    (32, 36, 8, 12, 4, 8, false),
                    (60 - (4 - aw), 52, aw, 12, 4 - aw, 8, false),
                    (ra_x, 36, aw, 12, 12, 8, false),
                    (12, 52, 4, 12, 4, 20, false),
                    (12, 36, 4, 12, 8, 20, false),
                ]);
            }
            (base, over)
        }
    }
}

fn color(px_: [u8; 4]) -> Hsla {
    Rgba { r: px_[0] as f32 / 255., g: px_[1] as f32 / 255., b: px_[2] as f32 / 255., a: px_[3] as f32 / 255. }.into()
}

/// Renders the skin (16×32 logical pixels scaled by `scale`). `cape` is drawn behind the body
/// when facing back.
pub fn skin_canvas(
    skin: Arc<SkinTexture>,
    cape: Option<Arc<SkinTexture>>,
    facing: Facing,
    slim: bool,
    overlay: bool,
    scale: f32,
) -> impl IntoElement {
    let (base, over) = parts(facing, slim, skin.is_legacy());
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window, _| {
            let origin = bounds.origin;
            let mut paint = |gx: f32, gy: f32, c: Hsla| {
                window.paint_quad(fill(
                    Bounds::new(
                        point(origin.x + px(gx * scale), origin.y + px(gy * scale)),
                        size(px(scale), px(scale)),
                    ),
                    c,
                ));
            };
            if facing == Facing::Back
                && let Some(cape) = &cape
            {
                // Cape outer face: (1,1) 10×16 on a 64×32 texture (scaled for HD capes).
                let k = cape.width as f32 / 64.;
                for y in 0..16u32 {
                    for x in 0..10u32 {
                        let p = cape.pixel(((1 + x) as f32 * k) as u32, ((1 + y) as f32 * k) as u32);
                        if p[3] > 0 {
                            paint(3. + x as f32, 8. + y as f32, color(p));
                        }
                    }
                }
            }
            let layers: Vec<&Vec<Part>> = if overlay { vec![&base, &over] } else { vec![&base] };
            for (li, layer) in layers.into_iter().enumerate() {
                for &(sx, sy, w, h, dx, dy, mirror) in layer {
                    for y in 0..h {
                        for x in 0..w {
                            let tx = if mirror { sx + w - 1 - x } else { sx + x };
                            let p = skin.pixel(tx, sy + y);
                            // The base layer is opaque by definition; transparent overlay pixels are skipped.
                            if p[3] == 0 {
                                continue;
                            }
                            let p = if li == 0 { [p[0], p[1], p[2], 255] } else { p };
                            paint((dx + x) as f32, (dy + y) as f32, color(p));
                        }
                    }
                }
            }
        },
    )
    .w(px(16. * scale))
    .h(px(32. * scale))
}

/// Head (front face + hat) at `side` pixels, used as the account avatar.
pub fn head_canvas(skin: Arc<SkinTexture>, side: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window, _| {
            let cell = side / 8.;
            for (sx, sy, base) in [(8u32, 8u32, true), (40, 8, false)] {
                for y in 0..8 {
                    for x in 0..8 {
                        let p = skin.pixel(sx + x, sy + y);
                        if p[3] == 0 {
                            continue;
                        }
                        let p = if base { [p[0], p[1], p[2], 255] } else { p };
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.origin.x + px(x as f32 * cell), bounds.origin.y + px(y as f32 * cell)),
                                size(px(cell + 0.3), px(cell + 0.3)),
                            ),
                            color(p),
                        ));
                    }
                }
            }
        },
    )
    .size(px(side))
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
    fn decodes_modern_and_legacy_rejects_other_sizes() {
        assert!(!SkinTexture::decode(&png(64, 64)).unwrap().is_legacy());
        assert!(SkinTexture::decode(&png(64, 32)).unwrap().is_legacy());
        assert!(SkinTexture::decode(&png(32, 32)).is_none());
        assert!(SkinTexture::decode(b"not a png").is_none());
    }

    #[test]
    fn parts_stay_inside_texture_and_grid() {
        for facing in [Facing::Front, Facing::Back] {
            for slim in [false, true] {
                for legacy in [false, true] {
                    let (b, o) = parts(facing, slim, legacy);
                    for (sx, sy, w, h, dx, dy, _) in b.iter().chain(o.iter()) {
                        assert!(sx + w <= 64 && sy + h <= if legacy { 32 } else { 64 }, "{facing:?} {slim} {legacy}");
                        assert!(dx + w <= 16 && dy + h <= 32);
                    }
                }
            }
        }
    }

    #[test]
    fn fallback_is_valid() {
        let s = SkinTexture::fallback();
        assert_eq!(s.pixel(8, 8)[3], 255);
        assert_eq!(s.pixel(100, 0), [0; 4]);
    }
}
