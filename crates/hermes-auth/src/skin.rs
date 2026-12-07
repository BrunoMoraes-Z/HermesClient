//! Local validation of skin PNGs before upload (docs/03 §2.4).

use std::io::Cursor;

use image::{ImageFormat, ImageReader, Limits};

use crate::error::{AuthError, Result, SkinProblem};
use crate::minecraft::SkinVariant;

/// Maximum accepted skin file size.
pub const MAX_SKIN_BYTES: usize = 24 * 1024;

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkinCheck {
    pub width: u32,
    pub height: u32,
    /// Legacy 64×32 format (pre-1.8).
    pub legacy: bool,
    /// Variant suggested by the arm heuristic (64×64 only).
    pub suggested_variant: Option<SkinVariant>,
}

fn invalid(p: SkinProblem) -> AuthError {
    AuthError::InvalidSkin(p)
}

/// Validates a skin PNG: signature, chunk structure (rejects APNG), file size, 64×64 or 64×32
/// dimensions, and a full decode under memory limits.
pub fn validate_skin_png(bytes: &[u8]) -> Result<SkinCheck> {
    if bytes.len() > MAX_SKIN_BYTES {
        return Err(invalid(SkinProblem::TooLarge { bytes: bytes.len(), max: MAX_SKIN_BYTES }));
    }
    check_chunks(bytes)?;

    let mut limits = Limits::default();
    limits.max_image_width = Some(64);
    limits.max_image_height = Some(64);
    limits.max_alloc = Some(1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| match e {
        image::ImageError::Limits(_) => invalid(SkinProblem::BadDimensions { width: 0, height: 0 }),
        other => invalid(SkinProblem::Corrupt(other.to_string())),
    })?;
    let (width, height) = (img.width(), img.height());
    let legacy = match (width, height) {
        (64, 64) => false,
        (64, 32) => true,
        _ => return Err(invalid(SkinProblem::BadDimensions { width, height })),
    };
    let suggested_variant = (!legacy).then(|| {
        let rgba = img.to_rgba8();
        // Right arm (base at x=40..56, y=16..32): on the slim model the x=54..56 strip of the
        // front/back faces (y=20..32) is empty.
        let empty = (20..32).all(|y| (54..56).all(|x| rgba.get_pixel(x, y)[3] == 0));
        if empty { SkinVariant::Slim } else { SkinVariant::Classic }
    });
    Ok(SkinCheck { width, height, legacy, suggested_variant })
}

/// Walks the chunks: requires the signature, `IHDR` first and `IEND` at the end; rejects APNG
/// (`acTL`). Also reads the real dimensions from `IHDR` for a precise error message.
fn check_chunks(bytes: &[u8]) -> Result<()> {
    let corrupt = |msg: &str| invalid(SkinProblem::Corrupt(msg.to_owned()));
    if bytes.len() < 8 || &bytes[..8] != PNG_SIGNATURE {
        return Err(invalid(SkinProblem::NotPng));
    }
    let mut pos = 8usize;
    let mut first = true;
    loop {
        let header = bytes.get(pos..pos + 8).ok_or_else(|| corrupt("truncated"))?;
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let kind = &header[4..8];
        if first {
            if kind != b"IHDR" || len < 8 {
                return Err(corrupt("missing IHDR"));
            }
            let ihdr = bytes.get(pos + 8..pos + 16).ok_or_else(|| corrupt("truncated"))?;
            let width = u32::from_be_bytes([ihdr[0], ihdr[1], ihdr[2], ihdr[3]]);
            let height = u32::from_be_bytes([ihdr[4], ihdr[5], ihdr[6], ihdr[7]]);
            if !matches!((width, height), (64, 64) | (64, 32)) {
                return Err(invalid(SkinProblem::BadDimensions { width, height }));
            }
        }
        first = false;
        if kind == b"acTL" {
            return Err(invalid(SkinProblem::Animated));
        }
        let end = pos.checked_add(12).and_then(|p| p.checked_add(len)).ok_or_else(|| corrupt("bad chunk length"))?;
        if end > bytes.len() {
            return Err(corrupt("truncated"));
        }
        pos = end;
        if kind == b"IEND" {
            return Ok(());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::{ImageEncoder, Rgba, RgbaImage};

    pub(crate) fn png(width: u32, height: u32, slim: bool) -> Vec<u8> {
        let mut img = RgbaImage::from_pixel(width, height, Rgba([120, 80, 40, 255]));
        if slim {
            for y in 20..32 {
                for x in 54..56 {
                    img.put_pixel(x, y, Rgba([0, 0, 0, 0]));
                }
            }
        }
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(img.as_raw(), width, height, image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    #[test]
    fn accepts_modern_and_legacy() {
        let c = validate_skin_png(&png(64, 64, false)).unwrap();
        assert!(!c.legacy);
        assert_eq!(c.suggested_variant, Some(SkinVariant::Classic));
        assert_eq!(validate_skin_png(&png(64, 64, true)).unwrap().suggested_variant, Some(SkinVariant::Slim));
        let c = validate_skin_png(&png(64, 32, false)).unwrap();
        assert!(c.legacy && c.suggested_variant.is_none());
    }

    #[test]
    fn rejects_bad_inputs() {
        assert!(matches!(
            validate_skin_png(&png(128, 128, false)),
            Err(AuthError::InvalidSkin(SkinProblem::BadDimensions { width: 128, height: 128 }))
        ));
        assert!(matches!(
            validate_skin_png(&png(32, 32, false)),
            Err(AuthError::InvalidSkin(SkinProblem::BadDimensions { .. }))
        ));
        assert!(matches!(validate_skin_png(b"GIF89a....."), Err(AuthError::InvalidSkin(SkinProblem::NotPng))));
        let mut truncated = png(64, 64, false);
        truncated.truncate(truncated.len() - 20);
        assert!(matches!(validate_skin_png(&truncated), Err(AuthError::InvalidSkin(SkinProblem::Corrupt(_)))));
        assert!(matches!(
            validate_skin_png(&vec![0u8; MAX_SKIN_BYTES + 1]),
            Err(AuthError::InvalidSkin(SkinProblem::TooLarge { .. }))
        ));
        // APNG: inject an acTL chunk right after IHDR (8 + 25 bytes).
        let mut apng = png(64, 64, false);
        let mut actl = vec![0, 0, 0, 8];
        actl.extend_from_slice(b"acTL");
        actl.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
        apng.splice(33..33, actl);
        assert!(matches!(validate_skin_png(&apng), Err(AuthError::InvalidSkin(SkinProblem::Animated))));
    }
}
