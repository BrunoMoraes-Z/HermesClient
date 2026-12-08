//! Procedurally drawn textures: the built-in default heads/skins (no Mojang asset is bundled), and
//! the original test skin and capes used by mock mode and screenshots. Every face is drawn with a
//! distinct, asymmetric detail so wrong UVs or mirrored faces are easy to spot.

use hermes_skin_render::Texture;

type Rgba = [u8; 4];

const SKIN: Rgba = [0xC4, 0x9A, 0x6C, 255];
const SKIN_SHADE: Rgba = [0xB0, 0x86, 0x5A, 255];
const WHITE: Rgba = [0xF4, 0xF4, 0xF4, 255];

fn rect(t: &mut Texture, x: u32, y: u32, w: u32, h: u32, c: Rgba) {
    t.fill_rect(x, y, w, h, c);
}

/// Paints the six faces of a `w`×`h`×`d` box at `(u, v)` with one colour.
fn paint_box(t: &mut Texture, u: u32, v: u32, w: u32, h: u32, d: u32, c: Rgba) {
    rect(t, u + d, v, 2 * w, d, c);
    rect(t, u, v + d, 2 * (w + d), h, c);
}

/// Paints a horizontal band (rows `y0..y1` of the box's side faces) all around a box.
fn band(t: &mut Texture, u: u32, v: u32, w: u32, d: u32, rows: std::ops::Range<u32>, c: Rgba) {
    for y in rows {
        rect(t, u, v + d + y, 2 * (w + d), 1, c);
    }
}

/// Default "Steve-like" skin: brown hair, `shirt` coloured shirt, blue trousers (classic arms).
pub fn steve_like(shirt: Rgba) -> Texture {
    let mut t = Texture::transparent(64, 64);
    let hair = [0x3B, 0x2A, 0x1E, 255];
    let pants = [0x3A, 0x45, 0xA0, 255];
    let shoes = [0x55, 0x55, 0x55, 255];
    paint_box(&mut t, 0, 0, 8, 8, 8, SKIN);
    rect(&mut t, 8, 0, 8, 8, hair);
    band(&mut t, 0, 0, 8, 8, 0..2, hair);
    rect(&mut t, 24, 8, 8, 8, hair);
    face(&mut t, [0x3A, 0x4F, 0xA0, 255], [0x7A, 0x4E, 0x3A, 255]);
    paint_box(&mut t, 16, 16, 8, 12, 4, shirt);
    for (u, v) in [(40, 16), (32, 48)] {
        paint_box(&mut t, u, v, 4, 12, 4, SKIN);
        band(&mut t, u, v, 4, 4, 0..5, shirt);
        rect(&mut t, u + 4, v, 4, 4, shirt);
    }
    for (u, v) in [(0, 16), (16, 48)] {
        paint_box(&mut t, u, v, 4, 12, 4, pants);
        band(&mut t, u, v, 4, 4, 9..12, shoes);
        rect(&mut t, u + 8, v, 4, 4, shoes);
    }
    t
}

/// Default "Alex-like" skin (slim arms): ginger hair, green shirt, brown trousers.
pub fn alex_like() -> Texture {
    let mut t = Texture::transparent(64, 64);
    let hair = [0xD9, 0x7A, 0x2B, 255];
    let shirt = [0x5C, 0x9E, 0x4A, 255];
    let pants = [0x6B, 0x4A, 0x2F, 255];
    let shoes = [0x4A, 0x3A, 0x2E, 255];
    let skin = [0xEC, 0xC2, 0x96, 255];
    paint_box(&mut t, 0, 0, 8, 8, 8, skin);
    rect(&mut t, 8, 0, 8, 8, hair);
    band(&mut t, 0, 0, 8, 8, 0..2, hair);
    rect(&mut t, 24, 8, 8, 8, hair);
    // Long hair on the sides and the back.
    rect(&mut t, 0, 10, 3, 6, hair);
    rect(&mut t, 21, 10, 3, 6, hair);
    rect(&mut t, 8, 10, 1, 3, hair);
    face(&mut t, [0x3D, 0x8A, 0x4A, 255], [0xB8, 0x6A, 0x5A, 255]);
    paint_box(&mut t, 16, 16, 8, 12, 4, shirt);
    for (u, v) in [(40, 16), (32, 48)] {
        paint_box(&mut t, u, v, 3, 12, 4, skin);
        band(&mut t, u, v, 3, 4, 0..4, shirt);
        rect(&mut t, u + 4, v, 3, 4, shirt);
    }
    for (u, v) in [(0, 16), (16, 48)] {
        paint_box(&mut t, u, v, 4, 12, 4, pants);
        band(&mut t, u, v, 4, 4, 10..12, shoes);
        rect(&mut t, u + 8, v, 4, 4, shoes);
    }
    t
}

/// Eyes and mouth on the head front (8, 8).
fn face(t: &mut Texture, iris: Rgba, mouth: Rgba) {
    rect(t, 9, 12, 2, 1, WHITE);
    rect(t, 13, 12, 2, 1, WHITE);
    rect(t, 10, 12, 1, 1, iris);
    rect(t, 13, 12, 1, 1, iris);
    rect(t, 11, 14, 2, 1, mouth);
    rect(t, 12, 13, 1, 1, SKIN_SHADE);
}

/// Original test skin "Courier" (mock mode, screenshots): winged helmet on the hat layer, blue
/// tunic with a sash on the jacket layer, a red wristband on the right arm only, a gold bracelet on
/// the left arm only, a wing emblem on the back and winged boots on the trousers layer.
pub fn courier_skin() -> Texture {
    let mut t = Texture::transparent(64, 64);
    let skin = [0xE0, 0xAC, 0x7E, 255];
    let hair = [0xD9, 0xA4, 0x2B, 255];
    let tunic = [0x2E, 0x5E, 0xC8, 255];
    let tunic_dark = [0x23, 0x48, 0x9A, 255];
    let gold = [0xF2, 0xC2, 0x3D, 255];
    let silver = [0xC8, 0xD0, 0xD8, 255];
    let red = [0xD0, 0x3A, 0x3A, 255];
    let brown = [0x6B, 0x45, 0x2A, 255];
    let trousers = [0x3A, 0x3F, 0x4A, 255];

    // Head: skin, golden hair on top/back/upper sides, face details.
    paint_box(&mut t, 0, 0, 8, 8, 8, skin);
    rect(&mut t, 8, 0, 8, 8, hair);
    band(&mut t, 0, 0, 8, 8, 0..2, hair);
    rect(&mut t, 24, 8, 8, 6, hair);
    rect(&mut t, 0, 10, 2, 3, hair); // sideburn on the right side (back edge)
    rect(&mut t, 9, 12, 2, 1, WHITE);
    rect(&mut t, 13, 12, 2, 1, WHITE);
    rect(&mut t, 10, 12, 1, 1, [0x2A, 0x6F, 0xD0, 255]);
    rect(&mut t, 13, 12, 1, 1, [0x2A, 0x6F, 0xD0, 255]);
    rect(&mut t, 9, 11, 2, 1, [0x8A, 0x60, 0x20, 255]); // one raised eyebrow
    rect(&mut t, 11, 14, 3, 1, [0x9A, 0x4E, 0x3A, 255]);
    rect(&mut t, 14, 13, 1, 1, red); // scar on the player's left cheek (viewer's right)

    // Hat layer: silver helmet band, white wings on both sides, silver crest on top.
    band(&mut t, 32, 0, 8, 8, 1..3, silver);
    rect(&mut t, 44, 0, 2, 8, silver);
    for (x0, flip) in [(32u32, false), (48u32, true)] {
        // Wing: three feathers growing towards the back of the head.
        for (row, len) in [(3u32, 6u32), (4, 5), (5, 3)] {
            for i in 0..len {
                let x = if flip { x0 + i } else { x0 + 7 - i };
                t.set_pixel(x, 8 + row, WHITE);
            }
        }
        t.set_pixel(if flip { x0 + 6 } else { x0 + 1 }, 8 + 2, WHITE);
    }

    // Body: tunic, belt with a buckle, wing emblem on the back.
    paint_box(&mut t, 16, 16, 8, 12, 4, tunic);
    band(&mut t, 16, 16, 8, 4, 8..9, brown);
    rect(&mut t, 23, 28, 2, 1, gold);
    rect(&mut t, 20, 30, 8, 2, tunic_dark);
    for (x, y) in [(35, 23), (36, 23), (34, 24), (35, 24), (36, 24), (37, 24), (33, 25), (34, 25), (38, 25)] {
        t.set_pixel(x, y, gold);
        t.set_pixel(71 - x, y, gold);
    }
    // Jacket layer: gold collar and a red sash from the right shoulder to the left hip.
    rect(&mut t, 20, 36, 8, 1, gold);
    for i in 0..8u32 {
        t.set_pixel(20 + i, 37 + i, red);
        t.set_pixel(20 + i, 38 + i, red);
    }

    // Arms (classic): tunic sleeves, skin hands. Right arm: red wristband. Left arm: gold bracelet.
    for (u, v, mark) in [(40u32, 16u32, red), (32, 48, gold)] {
        paint_box(&mut t, u, v, 4, 12, 4, skin);
        band(&mut t, u, v, 4, 4, 0..4, tunic);
        rect(&mut t, u + 4, v, 4, 4, tunic);
        band(&mut t, u, v, 4, 4, 9..10, mark);
    }
    // Sleeve layers: gold cuffs.
    band(&mut t, 40, 32, 4, 4, 3..4, gold);
    band(&mut t, 48, 48, 4, 4, 3..4, gold);

    // Legs: trousers and brown boots; left boot has a gold toe cap.
    for (u, v) in [(0u32, 16u32), (16, 48)] {
        paint_box(&mut t, u, v, 4, 12, 4, trousers);
        band(&mut t, u, v, 4, 4, 8..12, brown);
        rect(&mut t, u + 8, v, 4, 4, brown);
    }
    rect(&mut t, 20, 63, 4, 1, gold);
    // Trousers layers: little wings on the outer side of each boot.
    for (x, y) in [(3, 44), (2, 44), (1, 44), (0, 45), (1, 45), (3, 45)] {
        t.set_pixel(x, y, WHITE); // right leg, right side face (0..4)
    }
    for (x, y) in [(8, 60), (9, 60), (10, 60), (11, 61), (10, 61), (8, 61)] {
        t.set_pixel(x, y, WHITE); // left leg, left side face (8..12)
    }
    t
}

/// The three original mock capes, by id.
pub const MOCK_CAPES: [(&str, &str); 3] = [("courier", "Courier"), ("tide", "Tide"), ("ember", "Ember")];

/// An original 64×32 cape (mock mode, screenshots). Unknown ids get the "courier" cape.
pub fn mock_cape(id: &str) -> Texture {
    let mut t = Texture::transparent(64, 32);
    let (base, edge) = match id {
        "tide" => ([0x1E, 0x8C, 0x93, 255], [0x0F, 0x55, 0x5C, 255]),
        "ember" => ([0xC8, 0x4A, 0x1E, 255], [0x7A, 0x22, 0x10, 255]),
        _ => ([0x6B, 0x3F, 0xC4, 255], [0x3E, 0x22, 0x7A, 255]),
    };
    // Whole box (front, back, edges) in the base colour; inner face darker.
    rect(&mut t, 0, 0, 22, 17, base);
    rect(&mut t, 12, 1, 10, 16, edge);
    let (fx, fy) = (1u32, 1u32); // outer face origin, 10×16
    match id {
        "tide" => {
            for y in 0..16u32 {
                for x in 0..10u32 {
                    if (x + 2 * (y % 4 == 0) as u32 + y / 4).is_multiple_of(5) && y % 4 < 2 {
                        t.set_pixel(fx + x, fy + y, [0xBF, 0xEE, 0xF0, 255]);
                    }
                }
            }
            rect(&mut t, fx, fy + 15, 10, 1, edge);
        }
        "ember" => {
            for x in 0..10u32 {
                let h = 3 + (x * 7 % 5);
                rect(&mut t, fx + x, fy + 16 - h, 1, h, [0xF2, 0xA0, 0x2A, 255]);
                rect(&mut t, fx + x, fy + 16 - h / 2, 1, h / 2, [0xFF, 0xE0, 0x6A, 255]);
            }
            rect(&mut t, fx, fy, 10, 1, edge);
        }
        _ => {
            let gold = [0xF2, 0xC2, 0x3D, 255];
            // Gold border, a white wing in the middle, a gold mark in the top-left corner.
            rect(&mut t, fx, fy, 10, 1, gold);
            rect(&mut t, fx, fy + 15, 10, 1, gold);
            rect(&mut t, fx, fy, 1, 16, gold);
            rect(&mut t, fx + 9, fy, 1, 16, gold);
            rect(&mut t, fx + 1, fy + 1, 2, 2, gold);
            for (row, x0, len) in [(6u32, 2u32, 6u32), (7, 3, 5), (8, 4, 4), (9, 5, 2)] {
                rect(&mut t, fx + x0, fy + row, len, 1, WHITE);
            }
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn textures_are_valid_and_distinct() {
        let courier = courier_skin();
        assert_eq!((courier.width(), courier.height()), (64, 64));
        assert!(hermes_skin_render::normalize_skin(&courier).is_some());
        assert_ne!(steve_like([1, 2, 3, 255]), alex_like());
        // Right and left arms differ (asymmetric marks).
        assert_ne!(courier.pixel(44, 29), courier.pixel(36, 61));
        for (id, _) in MOCK_CAPES {
            let c = mock_cape(id);
            assert_eq!(hermes_skin_render::cape_scale(&c), Some(1));
            assert_eq!(hermes_skin_render::cape_front(&c).unwrap().pixel(0, 0)[3], 255);
        }
        assert_ne!(mock_cape("tide"), mock_cape("ember"));
    }
}
