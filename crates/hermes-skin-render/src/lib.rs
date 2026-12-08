//! Software renderer of the Minecraft player model for the skin preview, thumbnails and avatars
//! (docs/03 §2.5, decision D15): no GPU, no I/O, no GPUI. Input: decoded RGBA textures and view
//! parameters; output: an RGBA/BGRA image.
//!
//! - [`normalize_skin`] turns 64×64 and legacy 64×32 skins into the 64×64 layout.
//! - [`Renderer`] draws a [`Scene`] (skin, optional cape, arm model, second layer, [`Pose`],
//!   [`Camera`]).
//! - [`cape_front`], [`head_front`] and [`scale_nearest`] build thumbnails and avatars.

mod model;
mod raster;
mod texture;

pub use model::{
    ArmModel, BodyPart, CAPE_PIVOT, CAPE_SIZE, Face, PartRotation, PartSpec, Pose, UvRect, Vec3, box_face_uv,
    face_corners, player_parts,
};
pub use raster::{Camera, PixelOrder, Renderer, Scene};
pub use texture::{
    MAX_TEXTURE_SIDE, Texture, cape_front, cape_scale, default_model_is_slim, head_front, normalize_skin, scale_nearest,
};
