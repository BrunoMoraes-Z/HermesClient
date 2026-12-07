//! 8-bit-per-channel RGBA color with hex parsing/serialization and WCAG contrast math.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// sRGB color with alpha (0–255 per channel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

/// Error parsing a hex color.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid color '{0}': use #RRGGBB or #RRGGBBAA")]
pub struct ParseColorError(pub String);

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Builds from `0xRRGGBB` (opaque).
    pub const fn hex(v: u32) -> Self {
        Self::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// Builds from `0xRRGGBBAA`.
    pub const fn hexa(v: u32) -> Self {
        Self::new((v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// Same color with another alpha.
    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// Valor `0xRRGGBBAA`.
    pub const fn to_u32(self) -> u32 {
        ((self.r as u32) << 24) | ((self.g as u32) << 16) | ((self.b as u32) << 8) | self.a as u32
    }

    /// Composites this color (with alpha) over an opaque background.
    pub fn over(self, bg: Rgba) -> Rgba {
        let a = f64::from(self.a) / 255.0;
        let mix = |f: u8, b: u8| -> u8 {
            (f64::from(f) * a + f64::from(b) * (1.0 - a)).round().clamp(0.0, 255.0) as u8
        };
        Rgba::rgb(mix(self.r, bg.r), mix(self.g, bg.g), mix(self.b, bg.b))
    }

    /// Linear interpolation towards `other` (t in 0..=1), ignoring alpha.
    pub fn mix(self, other: Rgba, t: f64) -> Rgba {
        let t = t.clamp(0.0, 1.0);
        let m = |x: u8, y: u8| -> u8 {
            (f64::from(x) + (f64::from(y) - f64::from(x)) * t).round().clamp(0.0, 255.0) as u8
        };
        Rgba::new(m(self.r, other.r), m(self.g, other.g), m(self.b, other.b), self.a)
    }

    /// Relative luminance (WCAG 2.x), ignoring alpha.
    pub fn relative_luminance(self) -> f64 {
        fn channel(c: u8) -> f64 {
            let c = f64::from(c) / 255.0;
            if c <= 0.039_28 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// WCAG contrast ratio between `self` (foreground) and `bg`.
    /// If `self` is translucent it is composited over `bg` first.
    pub fn contrast_ratio(self, bg: Rgba) -> f64 {
        let bg = bg.with_alpha(255);
        let fg = if self.a < 255 { self.over(bg) } else { self };
        let (l1, l2) = (fg.relative_luminance(), bg.relative_luminance());
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// `true` if the color is "light" (luminance above the perceptual midpoint).
    pub fn is_light(self) -> bool {
        self.relative_luminance() > 0.179
    }
}

impl FromStr for Rgba {
    type Err = ParseColorError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseColorError(s.to_string());
        let hex = s.trim().strip_prefix('#').ok_or_else(err)?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(err());
        }
        let v = u32::from_str_radix(hex, 16).map_err(|_| err())?;
        match hex.len() {
            6 => Ok(Rgba::hex(v)),
            8 => Ok(Rgba::hexa(v)),
            3 => {
                let r = ((v >> 8) & 0xF) as u8;
                let g = ((v >> 4) & 0xF) as u8;
                let b = (v & 0xF) as u8;
                Ok(Rgba::rgb(r * 17, g * 17, b * 17))
            }
            _ => Err(err()),
        }
    }
}

impl fmt::Display for Rgba {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.a == 255 {
            write!(f, "#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            write!(f, "#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }
}

impl Serialize for Rgba {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_display_roundtrip() {
        let c: Rgba = "#4F8CFF".parse().unwrap();
        assert_eq!(c, Rgba::rgb(0x4F, 0x8C, 0xFF));
        assert_eq!(c.to_string(), "#4F8CFF");
        let c: Rgba = "#05070acc".parse().unwrap();
        assert_eq!(c, Rgba::new(5, 7, 10, 0xCC));
        assert_eq!(c.to_string(), "#05070ACC");
        assert_eq!("#fff".parse::<Rgba>().unwrap(), Rgba::rgb(255, 255, 255));
    }

    #[test]
    fn rejects_invalid() {
        for s in ["4F8CFF", "#4F8CF", "#GGGGGG", "#+1234567", ""] {
            assert!(s.parse::<Rgba>().is_err(), "{s}");
        }
    }

    #[test]
    fn contrast_extremes() {
        let w = Rgba::rgb(255, 255, 255);
        let b = Rgba::rgb(0, 0, 0);
        assert!((w.contrast_ratio(b) - 21.0).abs() < 1e-9);
        assert!((b.contrast_ratio(b) - 1.0).abs() < 1e-9);
        // known reference value: #777 on white ≈ 4.48
        let g = Rgba::hex(0x777777);
        assert!((g.contrast_ratio(w) - 4.48).abs() < 0.01);
    }
}
