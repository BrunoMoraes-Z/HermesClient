//! QR code for the device-code login: encoded with the `qrcode` crate (MIT/Apache-2.0) and painted
//! as quads on a canvas (no image round trip).

use std::sync::Arc;

use gpui_kit::{Bounds, IntoElement, ParentElement, Styled, canvas, div, fill, point, px, size, white};

/// Module matrix (`true` = dark), row-major, `width × width`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    pub width: usize,
    pub dark: Vec<bool>,
}

impl QrMatrix {
    pub fn encode(data: &str) -> Option<Self> {
        let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
        let width = code.width();
        let dark = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
        Some(Self { width, dark })
    }

    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        self.dark.get(y * self.width + x).copied().unwrap_or(false)
    }
}

/// White square with the QR modules in black (QR codes need dark-on-light regardless of the theme).
pub fn qr_view(matrix: Arc<QrMatrix>, side: f32) -> impl IntoElement {
    let quiet = 2usize;
    div().size(px(side)).rounded(px(8.)).bg(white()).overflow_hidden().child(
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<gpui_kit::Pixels>, (), window, _| {
                let n = matrix.width + quiet * 2;
                let cell = f32::from(bounds.size.width).min(f32::from(bounds.size.height)) / n as f32;
                for y in 0..matrix.width {
                    for x in 0..matrix.width {
                        if matrix.is_dark(x, y) {
                            let origin = point(
                                bounds.origin.x + px((x + quiet) as f32 * cell),
                                bounds.origin.y + px((y + quiet) as f32 * cell),
                            );
                            window.paint_quad(fill(
                                Bounds::new(origin, size(px(cell + 0.5), px(cell + 0.5))),
                                gpui_kit::black(),
                            ));
                        }
                    }
                }
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_a_url() {
        let m = QrMatrix::encode("https://www.microsoft.com/link?otc=F7K2QX9M").unwrap();
        assert!(m.width >= 21);
        assert_eq!(m.dark.len(), m.width * m.width);
        // Finder pattern: the top-left corner module is always dark.
        assert!(m.is_dark(0, 0));
    }
}
