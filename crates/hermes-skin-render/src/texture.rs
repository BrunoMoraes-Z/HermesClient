//! RGBA textures, skin normalization (legacy 64×32 → 64×64) and cape helpers (docs/03 §2.4–2.5).

/// Largest accepted texture side. Skins are 64 px; HD capes go up to 512 px.
pub const MAX_TEXTURE_SIDE: u32 = 1024;

/// A decoded straight-alpha RGBA8 texture, rows top to bottom.
#[derive(Clone, PartialEq, Eq)]
pub struct Texture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl std::fmt::Debug for Texture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Texture({}x{})", self.width, self.height)
    }
}

impl Texture {
    /// Wraps raw RGBA8 pixels. `None` when the buffer does not match the dimensions or a side is 0
    /// or larger than [`MAX_TEXTURE_SIDE`].
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 || width > MAX_TEXTURE_SIDE || height > MAX_TEXTURE_SIDE {
            return None;
        }
        if rgba.len() != (width as usize) * (height as usize) * 4 {
            return None;
        }
        Some(Self { width, height, rgba })
    }

    /// A fully transparent texture. Sides are clamped to `1..=MAX_TEXTURE_SIDE`.
    pub fn transparent(width: u32, height: u32) -> Self {
        let (width, height) = (width.clamp(1, MAX_TEXTURE_SIDE), height.clamp(1, MAX_TEXTURE_SIDE));
        Self { width, height, rgba: vec![0; (width as usize) * (height as usize) * 4] }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn as_rgba(&self) -> &[u8] {
        &self.rgba
    }

    pub fn into_rgba(self) -> Vec<u8> {
        self.rgba
    }

    /// The pixel at `(x, y)`, transparent black outside the texture.
    #[inline]
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0; 4];
        }
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }

    /// Sets a pixel; writes outside the texture are ignored.
    pub fn set_pixel(&mut self, x: u32, y: u32, p: [u8; 4]) {
        if x < self.width && y < self.height {
            let i = ((y * self.width + x) * 4) as usize;
            self.rgba[i..i + 4].copy_from_slice(&p);
        }
    }

    /// Fills a rectangle (clipped to the texture).
    pub fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, p: [u8; 4]) {
        for yy in y..y.saturating_add(h).min(self.height) {
            for xx in x..x.saturating_add(w).min(self.width) {
                self.set_pixel(xx, yy, p);
            }
        }
    }

    /// Copies a `w`×`h` block from `(sx, sy)` to `(dx, dy)`, mirrored horizontally.
    fn copy_mirrored(&mut self, (sx, sy): (u32, u32), (dx, dy): (u32, u32), w: u32, h: u32) {
        for y in 0..h {
            for x in 0..w {
                let p = self.pixel(sx + w - 1 - x, sy + y);
                self.set_pixel(dx + x, dy + y, p);
            }
        }
    }

    /// `true` for a legacy (pre-1.8) 64×32 skin.
    pub fn is_legacy_skin(&self) -> bool {
        self.width == 64 && self.height == 32
    }
}

/// Converts a skin to the 64×64 layout used by the renderer:
///
/// - legacy 64×32 skins get their left arm and left leg as the mirror image of the right ones
///   (each face flipped horizontally, the two side faces swapped), as the game does;
/// - the base layer (head, body, arms and legs) is made opaque, because the game ignores its alpha;
/// - on legacy skins, a hat layer without any transparent pixel has its black pixels made
///   transparent (old skins painted the unused hat area black).
///
/// Returns `None` for textures that are not 64×64 or 64×32.
pub fn normalize_skin(skin: &Texture) -> Option<Texture> {
    let legacy = match (skin.width, skin.height) {
        (64, 64) => false,
        (64, 32) => true,
        _ => return None,
    };
    let mut out = Texture::transparent(64, 64);
    let rows = if legacy { 32 } else { 64 };
    out.rgba[..(64 * rows * 4) as usize].copy_from_slice(&skin.rgba[..(64 * rows * 4) as usize]);
    if legacy {
        // Mirror a 4×12×4 limb box at (u, v) into the box at (du, dv).
        let mirror_limb = |t: &mut Texture, u: u32, v: u32, du: u32, dv: u32| {
            t.copy_mirrored((u + 4, v), (du + 4, dv), 4, 4); // top
            t.copy_mirrored((u + 8, v), (du + 8, dv), 4, 4); // bottom
            t.copy_mirrored((u, v + 4), (du + 8, dv + 4), 4, 12); // right side → left side
            t.copy_mirrored((u + 4, v + 4), (du + 4, dv + 4), 4, 12); // front
            t.copy_mirrored((u + 8, v + 4), (du, dv + 4), 4, 12); // left side → right side
            t.copy_mirrored((u + 12, v + 4), (du + 12, dv + 4), 4, 12); // back
        };
        mirror_limb(&mut out, 0, 16, 16, 48); // right leg → left leg
        mirror_limb(&mut out, 40, 16, 32, 48); // right arm → left arm
        notch_hat_transparency(&mut out);
    }
    // Base regions are opaque.
    for (x0, y0, x1, y1) in [(0, 0, 32, 16), (0, 16, 64, 32), (16, 48, 48, 64)] {
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * 64 + x) * 4 + 3) as usize;
                out.rgba[i] = 255;
            }
        }
    }
    Some(out)
}

fn notch_hat_transparency(t: &mut Texture) {
    let region = || (0..16u32).flat_map(|y| (32..64u32).map(move |x| (x, y)));
    if region().any(|(x, y)| t.pixel(x, y)[3] < 128) {
        return;
    }
    for (x, y) in region() {
        let p = t.pixel(x, y);
        if p[0] == 0 && p[1] == 0 && p[2] == 0 {
            t.set_pixel(x, y, [0; 4]);
        }
    }
}

/// Pixel scale of a cape texture: 64×32 (and multiples up to 512×256) → `w / 64`; the old
/// 22×17 layout → 1. `None` for anything else.
pub fn cape_scale(cape: &Texture) -> Option<u32> {
    match (cape.width, cape.height) {
        (22, 17) => Some(1),
        (w, h) if w.is_multiple_of(64) && h * 2 == w && (64..=512).contains(&w) => Some(w / 64),
        _ => None,
    }
}

/// The cape's outer face (the side seen from behind the player): the 10×16 block at (1, 1),
/// scaled by [`cape_scale`]. Used for thumbnails.
pub fn cape_front(cape: &Texture) -> Option<Texture> {
    let k = cape_scale(cape)?;
    let (w, h) = (10 * k, 16 * k);
    let mut out = Texture::transparent(w, h);
    for y in 0..h {
        for x in 0..w {
            out.set_pixel(x, y, cape.pixel(k + x, k + y));
        }
    }
    Some(out)
}

/// Scales a texture by an integer factor with nearest-neighbour sampling (thumbnails, avatars).
pub fn scale_nearest(t: &Texture, factor: u32) -> Texture {
    let factor = factor.clamp(1, MAX_TEXTURE_SIDE / t.width.max(t.height)).max(1);
    let mut out = Texture::transparent(t.width * factor, t.height * factor);
    for y in 0..out.height {
        for x in 0..out.width {
            out.set_pixel(x, y, t.pixel(x / factor, y / factor));
        }
    }
    out
}

/// The 8×8 player head as seen in the tab list: face with the hat layer composited on top.
/// `skin` must be normalized ([`normalize_skin`]).
pub fn head_front(skin: &Texture) -> Texture {
    let mut out = Texture::transparent(8, 8);
    for y in 0..8 {
        for x in 0..8 {
            let base = skin.pixel(8 + x, 8 + y);
            let hat = skin.pixel(40 + x, 8 + y);
            out.set_pixel(x, y, blend([base[0], base[1], base[2], 255], hat));
        }
    }
    out
}

/// `src` over `dst` (straight alpha).
pub(crate) fn blend(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    let sa = src[3] as u32;
    if sa == 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    let da = dst[3] as u32;
    let out_a = sa + da * (255 - sa) / 255;
    if out_a == 0 {
        return [0; 4];
    }
    let ch = |s: u8, d: u8| ((s as u32 * sa + d as u32 * da * (255 - sa) / 255) / out_a) as u8;
    [ch(src[0], dst[0]), ch(src[1], dst[1]), ch(src[2], dst[2]), out_a as u8]
}

/// Java's `UUID.hashCode()`, which picks a player's default skin model.
fn java_uuid_hash(uuid: u128) -> i32 {
    let msb = (uuid >> 64) as u64;
    let lsb = uuid as u64;
    let x = msb ^ lsb;
    ((x >> 32) as i32) ^ (x as i32)
}

/// Whether a player without a custom skin gets the slim ("Alex") model: odd `UUID.hashCode()`,
/// as in the classic Steve/Alex rule.
pub fn default_model_is_slim(uuid: u128) -> bool {
    java_uuid_hash(uuid) & 1 == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tagged(width: u32, height: u32) -> Texture {
        // Every pixel encodes its own coordinates: (x, y, 1, 255).
        let mut t = Texture::transparent(width, height);
        for y in 0..height {
            for x in 0..width {
                t.set_pixel(x, y, [x as u8, y as u8, 1, 255]);
            }
        }
        t
    }

    #[test]
    fn from_rgba_checks_dimensions() {
        assert!(Texture::from_rgba(2, 2, vec![0; 16]).is_some());
        assert!(Texture::from_rgba(2, 2, vec![0; 15]).is_none());
        assert!(Texture::from_rgba(0, 2, vec![]).is_none());
        assert!(Texture::from_rgba(2048, 1, vec![0; 2048 * 4]).is_none());
    }

    #[test]
    fn normalize_rejects_other_sizes_and_keeps_modern() {
        assert!(normalize_skin(&Texture::transparent(32, 32)).is_none());
        assert!(normalize_skin(&Texture::transparent(128, 128)).is_none());
        let modern = tagged(64, 64);
        let n = normalize_skin(&modern).unwrap();
        assert_eq!(n, modern);
    }

    #[test]
    fn base_layer_becomes_opaque_overlay_keeps_alpha() {
        let mut t = Texture::transparent(64, 64);
        t.set_pixel(8, 8, [10, 20, 30, 0]); // head front (base)
        t.set_pixel(40, 8, [10, 20, 30, 0]); // hat
        t.set_pixel(20, 52, [1, 2, 3, 7]); // left leg front (base)
        t.set_pixel(4, 36, [1, 2, 3, 7]); // right leg pants
        let n = normalize_skin(&t).unwrap();
        assert_eq!(n.pixel(8, 8), [10, 20, 30, 255]);
        assert_eq!(n.pixel(40, 8)[3], 0);
        assert_eq!(n.pixel(20, 52)[3], 255);
        assert_eq!(n.pixel(4, 36)[3], 7);
    }

    #[test]
    fn legacy_skin_gets_mirrored_left_limbs() {
        let legacy = tagged(64, 32);
        let n = normalize_skin(&legacy).unwrap();
        assert_eq!((n.width(), n.height()), (64, 64));
        // Upper half copied as is.
        assert_eq!(n.pixel(10, 10), [10, 10, 1, 255]);
        // Left leg front (20..24, 52..64) = right leg front (4..8, 20..32) mirrored.
        assert_eq!(n.pixel(20, 52), [7, 20, 1, 255]);
        assert_eq!(n.pixel(23, 63), [4, 31, 1, 255]);
        // Left leg's right side (16..20) = right leg's left side (8..12) mirrored.
        assert_eq!(n.pixel(16, 52), [11, 20, 1, 255]);
        // Left leg's left side (24..28) = right leg's right side (0..4) mirrored.
        assert_eq!(n.pixel(24, 52), [3, 20, 1, 255]);
        // Left leg back (28..32) = right leg back (12..16) mirrored.
        assert_eq!(n.pixel(28, 52), [15, 20, 1, 255]);
        // Top (20..24, 48..52) = right leg top (4..8, 16..20) mirrored.
        assert_eq!(n.pixel(20, 48), [7, 16, 1, 255]);
        // Left arm front (36..40, 52..) = right arm front (44..48, 20..) mirrored.
        assert_eq!(n.pixel(36, 52), [47, 20, 1, 255]);
        assert_eq!(n.pixel(39, 52), [44, 20, 1, 255]);
        // Overlay areas of the lower half stay empty.
        assert_eq!(n.pixel(4, 40)[3], 0);
        assert_eq!(n.pixel(52, 56)[3], 0);
    }

    #[test]
    fn notch_hack_only_when_hat_is_fully_opaque() {
        let mut t = Texture::transparent(64, 32);
        t.fill_rect(32, 0, 32, 16, [0, 0, 0, 255]);
        t.set_pixel(40, 8, [200, 0, 0, 255]);
        let n = normalize_skin(&t).unwrap();
        assert_eq!(n.pixel(41, 8)[3], 0);
        assert_eq!(n.pixel(40, 8), [200, 0, 0, 255]);
        // A hat that already has transparency is left alone.
        t.set_pixel(60, 0, [0, 0, 0, 0]);
        let n = normalize_skin(&t).unwrap();
        assert_eq!(n.pixel(41, 8), [0, 0, 0, 255]);
    }

    #[test]
    fn cape_scale_and_front_crop() {
        assert_eq!(cape_scale(&Texture::transparent(64, 32)), Some(1));
        assert_eq!(cape_scale(&Texture::transparent(128, 64)), Some(2));
        assert_eq!(cape_scale(&Texture::transparent(22, 17)), Some(1));
        assert_eq!(cape_scale(&Texture::transparent(64, 64)), None);
        assert_eq!(cape_scale(&Texture::transparent(96, 48)), None);

        let front = cape_front(&tagged(64, 32)).unwrap();
        assert_eq!((front.width(), front.height()), (10, 16));
        assert_eq!(front.pixel(0, 0), [1, 1, 1, 255]);
        assert_eq!(front.pixel(9, 15), [10, 16, 1, 255]);

        let hd = cape_front(&tagged(128, 64)).unwrap();
        assert_eq!((hd.width(), hd.height()), (20, 32));
        assert_eq!(hd.pixel(0, 0), [2, 2, 1, 255]);
    }

    #[test]
    fn scale_nearest_repeats_texels() {
        let t = tagged(2, 2);
        let s = scale_nearest(&t, 3);
        assert_eq!((s.width(), s.height()), (6, 6));
        assert_eq!(s.pixel(2, 2), t.pixel(0, 0));
        assert_eq!(s.pixel(3, 5), t.pixel(1, 1));
    }

    #[test]
    fn head_front_composites_hat() {
        let mut t = Texture::transparent(64, 64);
        t.fill_rect(8, 8, 8, 8, [100, 50, 25, 255]);
        t.set_pixel(40, 8, [255, 255, 255, 255]);
        t.set_pixel(41, 8, [0, 0, 0, 128]);
        let h = head_front(&t);
        assert_eq!(h.pixel(0, 0), [255, 255, 255, 255]);
        assert_eq!(h.pixel(1, 0)[3], 255);
        assert!(h.pixel(1, 0)[0] < 100);
        assert_eq!(h.pixel(2, 0), [100, 50, 25, 255]);
    }

    #[test]
    fn default_model_follows_java_hash() {
        // UUID 00000000-0000-0000-0000-000000000001: hashCode = 1 → slim.
        assert!(default_model_is_slim(1));
        assert!(!default_model_is_slim(2));
        // msb = 1 << 32: hashCode = 1 → slim.
        assert!(default_model_is_slim(1u128 << 96));
    }
}
