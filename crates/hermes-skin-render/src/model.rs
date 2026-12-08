//! Player model geometry (docs/03 §2.5.1): boxes, Minecraft's box UV layout, idle pose.
//!
//! Model space, in texture pixels: `x` points to the player's left (the viewer's right when the
//! player faces the viewer), `y` up from the soles, `z` out of the player's chest.

use std::f32::consts::PI;

pub type Vec3 = [f32; 3];

/// Arm width: classic ("Steve", 4 px) or slim ("Alex", 3 px).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ArmModel {
    #[default]
    Classic,
    Slim,
}

impl ArmModel {
    pub fn width(self) -> u32 {
        match self {
            Self::Classic => 4,
            Self::Slim => 3,
        }
    }
}

/// A face of a box. `Right` is the player's right side (`-x`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    Front,
    Back,
    Right,
    Left,
    Top,
    Bottom,
}

impl Face {
    pub const ALL: [Face; 6] = [Face::Front, Face::Back, Face::Right, Face::Left, Face::Top, Face::Bottom];

    /// Outward normal in the box's local space.
    pub fn normal(self) -> Vec3 {
        match self {
            Self::Front => [0., 0., 1.],
            Self::Back => [0., 0., -1.],
            Self::Right => [-1., 0., 0.],
            Self::Left => [1., 0., 0.],
            Self::Top => [0., 1., 0.],
            Self::Bottom => [0., -1., 0.],
        }
    }
}

/// A texel rectangle of a texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UvRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Minecraft's box UV layout for a `w`×`h`×`d` box whose texture starts at `(u, v)`: top and
/// bottom on the first row; right side, front, left side and back on the second row.
pub fn box_face_uv(u: u32, v: u32, w: u32, h: u32, d: u32, face: Face) -> UvRect {
    let (x, y, fw, fh) = match face {
        Face::Top => (u + d, v, w, d),
        Face::Bottom => (u + d + w, v, w, d),
        Face::Right => (u, v + d, d, h),
        Face::Front => (u + d, v + d, w, h),
        Face::Left => (u + d + w, v + d, d, h),
        Face::Back => (u + 2 * d + w, v + d, w, h),
    };
    UvRect { x, y, w: fw, h: fh }
}

/// Corners of a box face, ordered as the texture's top-left, top-right, bottom-right and
/// bottom-left texels when the face is seen from outside the box.
pub fn face_corners(min: Vec3, max: Vec3, face: Face) -> [Vec3; 4] {
    let [x0, y0, z0] = min;
    let [x1, y1, z1] = max;
    match face {
        Face::Front => [[x0, y1, z1], [x1, y1, z1], [x1, y0, z1], [x0, y0, z1]],
        Face::Back => [[x1, y1, z0], [x0, y1, z0], [x0, y0, z0], [x1, y0, z0]],
        Face::Right => [[x0, y1, z0], [x0, y1, z1], [x0, y0, z1], [x0, y0, z0]],
        Face::Left => [[x1, y1, z1], [x1, y1, z0], [x1, y0, z0], [x1, y0, z1]],
        Face::Top => [[x0, y1, z0], [x1, y1, z0], [x1, y1, z1], [x0, y1, z1]],
        Face::Bottom => [[x0, y0, z1], [x1, y0, z1], [x1, y0, z0], [x0, y0, z0]],
    }
}

/// The parts of the player model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BodyPart {
    Head,
    Body,
    RightArm,
    LeftArm,
    RightLeg,
    LeftLeg,
}

impl BodyPart {
    pub const ALL: [BodyPart; 6] =
        [BodyPart::Head, BodyPart::Body, BodyPart::RightArm, BodyPart::LeftArm, BodyPart::RightLeg, BodyPart::LeftLeg];
}

/// Geometry and texture layout of one part.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartSpec {
    pub part: BodyPart,
    /// Box size in texels (`w`, `h`, `d`).
    pub size: [u32; 3],
    /// Box corner with the smallest coordinates, in model space.
    pub min: Vec3,
    /// Texture origin of the base layer.
    pub base_uv: (u32, u32),
    /// Texture origin of the second layer.
    pub overlay_uv: (u32, u32),
    /// How much the second layer grows on each side.
    pub inflate: f32,
    /// Rotation pivot (shoulders for the arms).
    pub pivot: Vec3,
}

/// The six parts of the 64×64 player model.
pub fn player_parts(arms: ArmModel) -> [PartSpec; 6] {
    let aw = arms.width();
    let awf = aw as f32;
    [
        PartSpec {
            part: BodyPart::Head,
            size: [8, 8, 8],
            min: [-4., 24., -4.],
            base_uv: (0, 0),
            overlay_uv: (32, 0),
            inflate: 0.5,
            pivot: [0., 24., 0.],
        },
        PartSpec {
            part: BodyPart::Body,
            size: [8, 12, 4],
            min: [-4., 12., -2.],
            base_uv: (16, 16),
            overlay_uv: (16, 32),
            inflate: 0.25,
            pivot: [0., 24., 0.],
        },
        PartSpec {
            part: BodyPart::RightArm,
            size: [aw, 12, 4],
            min: [-4. - awf, 12., -2.],
            base_uv: (40, 16),
            overlay_uv: (40, 32),
            inflate: 0.25,
            pivot: [-5., 22., 0.],
        },
        PartSpec {
            part: BodyPart::LeftArm,
            size: [aw, 12, 4],
            min: [4., 12., -2.],
            base_uv: (32, 48),
            overlay_uv: (48, 48),
            inflate: 0.25,
            pivot: [5., 22., 0.],
        },
        PartSpec {
            part: BodyPart::RightLeg,
            size: [4, 12, 4],
            min: [-4., 0., -2.],
            base_uv: (0, 16),
            overlay_uv: (0, 32),
            inflate: 0.25,
            pivot: [-2., 12., 0.],
        },
        PartSpec {
            part: BodyPart::LeftLeg,
            size: [4, 12, 4],
            min: [0., 0., -2.],
            base_uv: (16, 48),
            overlay_uv: (0, 48),
            inflate: 0.25,
            pivot: [2., 12., 0.],
        },
    ]
}

/// Cape box: 10×16×1 texels, texture origin (0, 0) of the cape texture.
pub const CAPE_SIZE: [u32; 3] = [10, 16, 1];
/// Where the cape hangs from: the top of the back, just behind the jacket layer.
pub const CAPE_PIVOT: Vec3 = [0., 24., -2.3];

/// Rotation angles (radians) of a part around its pivot: `x` (pitch, forward/back swing) then `z`
/// (roll, sideways).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct PartRotation {
    pub x: f32,
    pub z: f32,
}

/// Animated state of the model.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Pose {
    pub right_arm: PartRotation,
    pub left_arm: PartRotation,
    /// Backward tilt of the cape, radians (0 = hanging straight down).
    pub cape_tilt: f32,
}

impl Pose {
    /// Standing still, no animation (reduce motion).
    pub fn rest() -> Self {
        Self::idle(0.)
    }

    /// The game's idle animation at `seconds`: the arms bob slightly away from the body and swing
    /// a little forward/back (20 ticks per second), and the cape sways gently.
    pub fn idle(seconds: f32) -> Self {
        let ticks = seconds * 20.;
        let roll = (ticks * 0.09).cos() * 0.05 + 0.05;
        let swing = (ticks * 0.067).sin() * 0.05;
        Self {
            right_arm: PartRotation { x: swing, z: -roll },
            left_arm: PartRotation { x: -swing, z: roll },
            cape_tilt: (6. + 2. * (ticks * 0.05).sin() + 0.8 * (ticks * 0.13).sin()) * PI / 180.,
        }
    }

    pub(crate) fn rotation(&self, part: BodyPart) -> PartRotation {
        match part {
            BodyPart::RightArm => self.right_arm,
            BodyPart::LeftArm => self.left_arm,
            _ => PartRotation::default(),
        }
    }
}

pub(crate) fn rotate_x(p: Vec3, a: f32) -> Vec3 {
    let (s, c) = a.sin_cos();
    [p[0], p[1] * c - p[2] * s, p[1] * s + p[2] * c]
}

pub(crate) fn rotate_y(p: Vec3, a: f32) -> Vec3 {
    let (s, c) = a.sin_cos();
    [p[0] * c + p[2] * s, p[1], -p[0] * s + p[2] * c]
}

pub(crate) fn rotate_z(p: Vec3, a: f32) -> Vec3 {
    let (s, c) = a.sin_cos();
    [p[0] * c - p[1] * s, p[0] * s + p[1] * c, p[2]]
}

/// Applies a part rotation around `pivot` (x first, then z).
pub(crate) fn rotate_part(p: Vec3, pivot: Vec3, r: PartRotation) -> Vec3 {
    if r.x == 0. && r.z == 0. {
        return p;
    }
    let local = [p[0] - pivot[0], p[1] - pivot[1], p[2] - pivot[2]];
    let q = rotate_z(rotate_x(local, r.x), r.z);
    [q[0] + pivot[0], q[1] + pivot[1], q[2] + pivot[2]]
}

/// Transforms a cape-local point (box spanning `x` -5..5, `y` -16..0, `z` 0..1, with its "front"
/// at `+z`) into model space: tilted back by `tilt`, turned to face backwards and hung at
/// [`CAPE_PIVOT`].
pub(crate) fn cape_to_model(p: Vec3, tilt: f32) -> Vec3 {
    // A negative x rotation moves the bottom edge (y < 0) towards +z, which becomes "behind the
    // player" once the cape is turned around.
    let q = rotate_y(rotate_x(p, -tilt), PI);
    [q[0] + CAPE_PIVOT[0], q[1] + CAPE_PIVOT[1], q[2] + CAPE_PIVOT[2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_uv_layout() {
        let uv = |f| box_face_uv(0, 0, 8, 8, 8, f);
        assert_eq!(uv(Face::Top), UvRect { x: 8, y: 0, w: 8, h: 8 });
        assert_eq!(uv(Face::Bottom), UvRect { x: 16, y: 0, w: 8, h: 8 });
        assert_eq!(uv(Face::Right), UvRect { x: 0, y: 8, w: 8, h: 8 });
        assert_eq!(uv(Face::Front), UvRect { x: 8, y: 8, w: 8, h: 8 });
        assert_eq!(uv(Face::Left), UvRect { x: 16, y: 8, w: 8, h: 8 });
        assert_eq!(uv(Face::Back), UvRect { x: 24, y: 8, w: 8, h: 8 });
        // Hat.
        assert_eq!(box_face_uv(32, 0, 8, 8, 8, Face::Front), UvRect { x: 40, y: 8, w: 8, h: 8 });
    }

    #[test]
    fn body_and_limb_uv_layout() {
        assert_eq!(box_face_uv(16, 16, 8, 12, 4, Face::Front), UvRect { x: 20, y: 20, w: 8, h: 12 });
        assert_eq!(box_face_uv(16, 16, 8, 12, 4, Face::Back), UvRect { x: 32, y: 20, w: 8, h: 12 });
        assert_eq!(box_face_uv(16, 16, 8, 12, 4, Face::Top), UvRect { x: 20, y: 16, w: 8, h: 4 });
        // Right leg.
        assert_eq!(box_face_uv(0, 16, 4, 12, 4, Face::Front), UvRect { x: 4, y: 20, w: 4, h: 12 });
        assert_eq!(box_face_uv(0, 16, 4, 12, 4, Face::Back), UvRect { x: 12, y: 20, w: 4, h: 12 });
        // Classic right arm: front 44..48, left side 48..52, back 52..56.
        assert_eq!(box_face_uv(40, 16, 4, 12, 4, Face::Front), UvRect { x: 44, y: 20, w: 4, h: 12 });
        assert_eq!(box_face_uv(40, 16, 4, 12, 4, Face::Left), UvRect { x: 48, y: 20, w: 4, h: 12 });
        assert_eq!(box_face_uv(40, 16, 4, 12, 4, Face::Back), UvRect { x: 52, y: 20, w: 4, h: 12 });
        assert_eq!(box_face_uv(40, 16, 4, 12, 4, Face::Bottom), UvRect { x: 48, y: 16, w: 4, h: 4 });
        // Slim right arm: front 44..47, left side 47..51, back 51..54, bottom 47..50.
        assert_eq!(box_face_uv(40, 16, 3, 12, 4, Face::Front), UvRect { x: 44, y: 20, w: 3, h: 12 });
        assert_eq!(box_face_uv(40, 16, 3, 12, 4, Face::Left), UvRect { x: 47, y: 20, w: 4, h: 12 });
        assert_eq!(box_face_uv(40, 16, 3, 12, 4, Face::Back), UvRect { x: 51, y: 20, w: 3, h: 12 });
        assert_eq!(box_face_uv(40, 16, 3, 12, 4, Face::Bottom), UvRect { x: 47, y: 16, w: 3, h: 4 });
        // Cape outer face.
        assert_eq!(box_face_uv(0, 0, 10, 16, 1, Face::Front), UvRect { x: 1, y: 1, w: 10, h: 16 });
        assert_eq!(box_face_uv(0, 0, 10, 16, 1, Face::Back), UvRect { x: 12, y: 1, w: 10, h: 16 });
    }

    #[test]
    fn every_face_stays_inside_the_skin() {
        for arms in [ArmModel::Classic, ArmModel::Slim] {
            for p in player_parts(arms) {
                for (u, v) in [p.base_uv, p.overlay_uv] {
                    for f in Face::ALL {
                        let r = box_face_uv(u, v, p.size[0], p.size[1], p.size[2], f);
                        assert!(r.x + r.w <= 64 && r.y + r.h <= 64, "{arms:?} {:?} {f:?}", p.part);
                    }
                }
            }
        }
    }

    #[test]
    fn parts_are_placed_like_the_game() {
        let parts = player_parts(ArmModel::Slim);
        let right_arm = parts.iter().find(|p| p.part == BodyPart::RightArm).unwrap();
        assert_eq!(right_arm.min, [-7., 12., -2.]);
        let left_arm = parts.iter().find(|p| p.part == BodyPart::LeftArm).unwrap();
        assert_eq!(left_arm.min[0] + left_arm.size[0] as f32, 7.);
        let head = parts.iter().find(|p| p.part == BodyPart::Head).unwrap();
        assert_eq!(head.min[1] + head.size[1] as f32, 32.);
    }

    #[test]
    fn face_corners_wind_clockwise_from_outside() {
        // Looking at a face from outside, TL→TR→BR must turn clockwise: (TR-TL) × (BR-TL) points
        // along the outward normal.
        for f in Face::ALL {
            let c = face_corners([0., 0., 0.], [1., 2., 3.], f);
            let a = [c[1][0] - c[0][0], c[1][1] - c[0][1], c[1][2] - c[0][2]];
            let b = [c[2][0] - c[0][0], c[2][1] - c[0][1], c[2][2] - c[0][2]];
            let cross = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
            let n = f.normal();
            let dot = cross[0] * n[0] + cross[1] * n[1] + cross[2] * n[2];
            assert!(dot < 0., "{f:?}: {dot}");
        }
    }

    #[test]
    fn idle_arms_move_away_from_the_body() {
        let pose = Pose::idle(1.0);
        let parts = player_parts(ArmModel::Classic);
        let ra = parts.iter().find(|p| p.part == BodyPart::RightArm).unwrap();
        let hand = [ra.min[0], 12., 0.];
        let moved = rotate_part(hand, ra.pivot, pose.right_arm);
        assert!(moved[0] < hand[0], "right hand moves outwards (-x)");
        let la = parts.iter().find(|p| p.part == BodyPart::LeftArm).unwrap();
        let hand = [la.min[0] + 4., 12., 0.];
        assert!(rotate_part(hand, la.pivot, pose.left_arm)[0] > hand[0]);
    }

    #[test]
    fn cape_hangs_behind_and_tilts_back() {
        let tilt = Pose::rest().cape_tilt;
        assert!(tilt > 0.05 && tilt < 0.25);
        let top_outer = cape_to_model([0., 0., 1.], tilt);
        let bottom_outer = cape_to_model([0., -16., 1.], tilt);
        assert!(top_outer[2] < -3.0, "outer face is behind the body");
        assert!(bottom_outer[2] < top_outer[2], "bottom swings back");
        assert!(bottom_outer[1] > 7.0 && bottom_outer[1] < 9.0);
        // Turned around: the texture's left column (local -x) ends up on the player's left (+x),
        // which is the viewer's left when looking at the player's back.
        assert!(cape_to_model([-5., 0., 0.], tilt)[0] > 0.);
    }
}
