//! What stands between the lens and the sky in HQ mode, when a caller asks for it: the
//! client's clouds, drawn into the lens's sky map, and its environmental fog, laid over the
//! traced frame by the distance of what each pixel sees. Both are Lumenwright's own way to
//! show what the client shows; the kernel knows neither, so they cast no shadow and no
//! light, as in the game.

use glam::{DVec3, Vec3};
use lumenwright_kernel::math::{GAMMA, V3, v3};
use lumenwright_kernel::{Params, SceneView};
use rayon::prelude::*;

use super::sky::map_direction;
use crate::assets::environment::EnvironmentState;
use crate::assets::source::ResourceStore;

/// The client's cloud texture (`CloudRenderer.TEXTURE_LOCATION`).
const TEXTURE: &str = "assets/minecraft/textures/environment/clouds.png";
/// A cloud cell's side and height, blocks (`CloudInfo.CellSize`).
const CELL: f64 = 12.0;
const THICKNESS: f64 = 4.0;
/// Blocks the clouds drift west in a tick (`CloudRenderer.render`).
const DRIFT: f64 = 0.030000001;
/// The clouds' offset to the south (`CloudRenderer.render`).
const OFFSET_Z: f64 = 3.96;
/// The client's *Cloud Distance* option at its default, 128 chunks, in blocks.
const RANGE: f32 = 2048.0;

/// The size of the lens's sky map when clouds are drawn into it, in texels: 0.044° a
/// texel, two pixels of a 2160-line frame at a 50° field of view.
pub const CLOUD_LENS_MAP: [u32; 2] = [8192, 4096];

/// The cloud layer over one camera (`net.minecraft.client.renderer.CloudRenderer` with
/// fancy clouds, and `rendertype_clouds`).
pub struct Clouds {
    cells: Vec<bool>,
    width: i64,
    height: i64,
    /// The camera in the layer: x and z from the texture's corner, y from the layer's floor.
    eye: DVec3,
    /// `visual/cloud_color`, sRGB 0..1, and its alpha.
    color: Vec3,
    alpha: f32,
    fog_end: f32,
}

impl Clouds {
    /// The layer over a camera at `eye` (world blocks), `ticks` into the game's time.
    /// `None` when the environment draws none or the jar has no cloud texture.
    pub fn new(
        store: &ResourceStore,
        env: &EnvironmentState,
        eye: DVec3,
        ticks: f64,
    ) -> Option<Clouds> {
        let c = env.cloud_color;
        if c >> 24 == 0 {
            return None;
        }
        let image = image::load_from_memory(store.get(TEXTURE)?)
            .ok()?
            .to_rgba8();
        let (width, height) = (image.width() as i64, image.height() as i64);
        let ch = |s: u32| ((c >> s) & 0xFF) as f32 / 255.0;
        Some(Clouds {
            // `CloudRenderer.isCellEmpty`: an alpha under 10.
            cells: image.pixels().map(|p| p.0[3] >= 10).collect(),
            width,
            height,
            eye: DVec3::new(
                eye.x + ticks.rem_euclid(width as f64 * 400.0) * DRIFT,
                eye.y - env.cloud_height as f64,
                eye.z + OFFSET_Z,
            ),
            color: Vec3::new(ch(16), ch(8), ch(0)),
            alpha: ch(24),
            fog_end: RANGE.min(env.cloud_fog_end),
        })
    }

    fn filled(&self, x: i64, z: i64) -> bool {
        let i = x.rem_euclid(self.width) + z.rem_euclid(self.height) * self.width;
        self.cells[i as usize]
    }

    /// The cloud a ray towards the unit direction `d` meets first: its colour (sRGB) and
    /// its alpha after the cloud fog. The nearest face alone shows, as the client's depth
    /// test leaves it. A camera inside a cloud sees out of it.
    pub fn along(&self, d: Vec3) -> Option<(Vec3, f32)> {
        let d = d.as_dvec3();
        // The part of the ray inside the layer's slab.
        let (mut t, end) = if d.y.abs() < 1e-9 {
            if !(0.0..THICKNESS).contains(&self.eye.y) {
                return None;
            }
            (0.0, self.fog_end as f64)
        } else {
            let (a, b) = (-self.eye.y / d.y, (THICKNESS - self.eye.y) / d.y);
            (a.min(b).max(0.0), a.max(b).min(self.fog_end as f64))
        };
        if t >= end {
            return None;
        }
        let at = self.eye + d * (t + 1e-6);
        let mut cell = [(at.x / CELL).floor() as i64, (at.z / CELL).floor() as i64];
        // `rendertype_clouds.vsh` `faceColors`: 0.7 below, 1 above, 0.8 on the north and
        // south faces, 0.9 on the west and east.
        let mut shade = if d.y > 0.0 { 0.7 } else { 1.0 };
        let mut inside = t == 0.0 && self.filled(cell[0], cell[1]);
        let (dir, eye) = ([d.x, d.z], [self.eye.x, self.eye.z]);
        loop {
            if self.filled(cell[0], cell[1]) {
                if !inside {
                    let fade = 1.0 - (t as f32 / self.fog_end).clamp(0.0, 1.0);
                    return Some((self.color * shade, self.alpha * fade));
                }
            } else {
                inside = false;
            }
            // The next cell border the ray crosses.
            let border = |a: usize| {
                if dir[a] == 0.0 {
                    f64::INFINITY
                } else {
                    let edge = cell[a] + (dir[a] > 0.0) as i64;
                    (edge as f64 * CELL - eye[a]) / dir[a]
                }
            };
            let (tx, tz) = (border(0), border(1));
            let a = (tz < tx) as usize;
            t = tx.min(tz);
            if t >= end {
                return None;
            }
            cell[a] += if dir[a] > 0.0 { 1 } else { -1 };
            shade = if a == 0 { 0.9 } else { 0.8 };
        }
    }

    /// Blends the clouds over a `w` × `h` map of linear RGB, in display values as the
    /// client blends.
    pub fn draw(&self, map: &mut [f32], w: u32, h: u32) {
        map.par_chunks_mut(3).enumerate().for_each(|(k, t)| {
            let d = map_direction(k as u32 % w, k as u32 / w, w, h);
            if let Some((c, a)) = self.along(d) {
                let under = Vec3::from_slice(t).max(Vec3::ZERO).powf(1.0 / GAMMA);
                under.lerp(c, a).powf(GAMMA).write_to_slice(t);
            }
        });
    }
}

/// Azimuth steps of the fog's colours.
const FOG_AZIMUTHS: usize = 720;
/// The fog's distance is read at this many points across a pixel, each way.
const FOG_SAMPLES: u32 = 2;

/// `under` (linear RGB) behind an amount `f` of fog: mixed in display values, as the
/// client's `apply_fog` mixes. Mixed in linear light, a little fog hides a dark scene.
fn fogged(under: Vec3, fog: Vec3, f: f32) -> Vec3 {
    let display = |c: Vec3| c.max(Vec3::ZERO).powf(1.0 / GAMMA);
    display(under).lerp(display(fog), f).powf(GAMMA)
}

/// The client's environmental fog over a traced frame: `linear_fog_value` of
/// `visual/fog_start_distance` and `visual/fog_end_distance` over the distance of the first
/// surface each pixel sees. The client fades to one colour; here a pixel fades to the sky's
/// at the horizon behind it, which `horizon` gives for a level direction (linear RGB), so
/// far ground meets the sky without a seam under a sunset too.
pub fn lay_fog(
    hdr: &mut [[f32; 3]],
    scene: &SceneView,
    range: (f32, f32),
    horizon: impl Fn(Vec3) -> Vec3 + Sync,
) {
    let (start, end) = range;
    let colours: Vec<Vec3> = (0..FOG_AZIMUTHS)
        .map(|i| {
            let a = (i as f32 + 0.5) / FOG_AZIMUTHS as f32 * std::f32::consts::TAU;
            horizon(Vec3::new(a.cos(), 0.0, a.sin()))
        })
        .collect();
    let p: &Params = scene.params;
    let (w, h) = (p.frame[0], p.frame[1]);
    let o = V3::from4(p.cam_pos);
    let n = FOG_SAMPLES;
    hdr.par_iter_mut().enumerate().for_each(|(k, px)| {
        let (x, y) = (k as u32 % w, k as u32 / w);
        let (mut sum, mut mid) = (0.0f32, v3(0.0, 0.0, 1.0));
        for s in 0..n * n {
            let jx = ((s % n) as f32 + 0.5) / n as f32;
            let jy = ((s / n) as f32 + 0.5) / n as f32;
            let sx = (2.0 * (x as f32 + jx) / w as f32 - 1.0) * p.cam_fwd[3] * p.cam_pos[3];
            let sy = (1.0 - 2.0 * (y as f32 + jy) / h as f32) * p.cam_pos[3];
            let d = (V3::from4(p.cam_fwd) + V3::from4(p.cam_right) * sx + V3::from4(p.cam_up) * sy)
                .normalize();
            mid = d;
            let hit = lumenwright_kernel::trace::trace(scene, o, d, 0.0, f32::INFINITY);
            let plane = lumenwright_kernel::integrator::water_plane(scene, o, d);
            let t = match (hit.map(|h| h.t), plane) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) | (None, Some(a)) => a,
                (None, None) => continue,
            };
            sum += if t <= start {
                0.0
            } else if t >= end {
                1.0
            } else {
                (t - start) / (end - start)
            };
        }
        let f = sum / (n * n) as f32;
        if f > 0.0 {
            let turn = mid.z.atan2(mid.x).rem_euclid(std::f32::consts::TAU);
            let i = (turn / std::f32::consts::TAU * FOG_AZIMUTHS as f32) as usize;
            let colour = colours[i.min(FOG_AZIMUTHS - 1)];
            *px = fogged(Vec3::from_array(*px), colour, f).to_array();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_mixes_as_the_display_shows_it() {
        let shown = |c: Vec3| c.powf(1.0 / GAMMA);
        let (dark, fog) = (Vec3::splat(0.004), Vec3::new(0.5, 0.1, 0.1));
        for f in [0.0, 0.2, 0.5, 1.0] {
            let want = shown(dark).lerp(shown(fog), f);
            assert!((shown(fogged(dark, fog, f)) - want).length() < 1e-4, "{f}");
        }
        // A fifth of the way into this fog the frame shows a fifth of its step in red.
        assert!(shown(fogged(dark, fog, 0.2)).x < 0.25);
    }

    /// One filled cell at (2, 0) of an 8 × 8 texture, 10 blocks above the eye.
    fn one_cloud() -> Clouds {
        let mut cells = vec![false; 64];
        cells[2] = true;
        Clouds {
            cells,
            width: 8,
            height: 8,
            eye: DVec3::new(6.0, -10.0, 6.0),
            color: Vec3::ONE,
            alpha: 0.8,
            fog_end: 2048.0,
        }
    }

    #[test]
    fn a_ray_meets_the_face_the_client_draws() {
        let c = one_cloud();
        let look = |x: f32, y: f32, z: f32| c.along(Vec3::new(x, y, z).normalize());
        // From below through its floor: 0.7. It spans x 24..36 at a height of 10.
        let (floor, a) = look(24.0, 10.0, 0.0).unwrap();
        assert!((floor.x - 0.7).abs() < 1e-6 && a < 0.8 && a > 0.78);
        // Through its west side, above the floor: 0.9.
        let (west, _) = look(18.0, 12.0, 0.0).unwrap();
        assert!((west.x - 0.9).abs() < 1e-6);
        // Beside it, and below the horizon: nothing.
        assert!(look(6.0, 10.0, 0.0).is_none());
        assert!(look(24.0, -10.0, 0.0).is_none());
        // The texture repeats every 96 blocks.
        assert!(look(24.0 + 96.0, 10.0, 0.0).is_some());
    }

    #[test]
    fn a_cloud_fades_with_distance() {
        let mut c = one_cloud();
        c.fog_end = 20.0;
        assert!(c.along(Vec3::new(24.0, 10.0, 0.0).normalize()).is_none());
        c.fog_end = 52.0;
        let (_, a) = c.along(Vec3::new(24.0, 10.0, 0.0).normalize()).unwrap();
        assert!((a - 0.4).abs() < 1e-3, "{a}");
    }
}
