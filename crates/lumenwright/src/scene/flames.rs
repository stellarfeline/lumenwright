//! The flames of lit candles, which the client draws as `small_flame` particles and no
//! block model holds. A picture shows each flame at its birth: the client replaces a flame
//! as it shrinks and drifts, so one of about this size stands over a lit wick at any moment.

use glam::{Quat, Vec3};

use super::{Alpha, EntityLight, Quad, Scene};
use crate::world::BlockState;

/// The sprite of `particles/small_flame.json`.
pub const TEXTURE: &str = "minecraft:particle/flame";

/// Half a small flame's side, blocks: `SingleQuadParticle.quadSize` is
/// `0.1 × (random × 0.5 + 0.5) × 2`, 0.15 in the mean, and `SmallFlameProvider` halves it.
const HALF: f32 = 0.075;

/// Where the wicks of a block stand, in sixteenths of it: `CandleBlock.PARTICLE_OFFSETS` by
/// the number of candles, and `CandleCakeBlock.PARTICLE_OFFSETS`. Empty for any other block
/// and for an unlit one.
fn wicks(s: &BlockState) -> &'static [[f32; 3]] {
    let name = s.short_name();
    if s.prop("lit") != Some("true") {
        return &[];
    }
    if name.ends_with("candle_cake") {
        return &[[8.0, 16.0, 8.0]];
    }
    if name != "candle" && !name.ends_with("_candle") {
        return &[];
    }
    match s.prop("candles") {
        Some("2") => &[[6.0, 7.0, 8.0], [10.0, 8.0, 7.0]],
        Some("3") => &[[8.0, 5.0, 10.0], [6.0, 7.0, 8.0], [9.0, 8.0, 7.0]],
        Some("4") => &[
            [7.0, 5.0, 9.0],
            [10.0, 7.0, 9.0],
            [6.0, 7.0, 6.0],
            [9.0, 8.0, 6.0],
        ],
        _ => &[[8.0, 8.0, 8.0]],
    }
}

/// Adds a flame over every lit wick in the volume, turned to a camera of this yaw and pitch.
/// In HQ mode it emits as Chunky's flames do, by its own small face.
pub fn build(scene: &mut Scene, [yaw, pitch]: [f32; 2]) {
    let by_state: Vec<&[[f32; 3]]> = scene.registry.states.iter().map(wicks).collect();
    if by_state.iter().all(|w| w.is_empty()) {
        return;
    }
    let turn = Quat::from_rotation_y((180.0 - yaw).to_radians())
        * Quat::from_rotation_x((-pitch).to_radians());
    let (right, up) = (turn * Vec3::X, turn * Vec3::Y);
    let sprite = scene.atlas.sprite(TEXTURE);
    let size = scene.volume.size_blocks();
    let [x0, y0, z0] = scene.volume.min_block();
    for y in 0..size[1] {
        for z in 0..size[2] {
            for x in 0..size[0] {
                let id = scene.volume.block(x0 + x, y0 + y, z0 + z);
                for w in by_state[id as usize] {
                    let first = scene.entity_quads.len();
                    let mid = Vec3::new(x as f32, y as f32, z as f32) + Vec3::from_array(*w) / 16.0;
                    scene.entity_quads.push(Quad {
                        p0: mid + (up - right) * HALF,
                        eu: right * (2.0 * HALF),
                        ev: up * (-2.0 * HALF),
                        uv0: [sprite.x as f32, sprite.y as f32],
                        uvs: [sprite.w as f32, 0.0],
                        uvt: [0.0, sprite.h as f32],
                        tint: [255; 4],
                        alpha: Alpha::Cutout,
                        water: false,
                        shade: false,
                        emission: 1.0,
                        emittance: 1.0,
                        cullface: None,
                        ao: false,
                    });
                    scene.entity_quad_light.push(EntityLight {
                        shade: false,
                        full_bright: true,
                        ..EntityLight::shaded([x, y, z])
                    });
                    scene.entity_emitters.push(first..first + 1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
        BlockState {
            name: format!("minecraft:{name}"),
            properties: props
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[test]
    fn a_lit_candle_has_a_wick_for_each_of_its_candles() {
        for n in 1..=4 {
            let c = n.to_string();
            let lit = |v| state("white_candle", &[("candles", &c), ("lit", v)]);
            assert_eq!(wicks(&lit("true")).len(), n);
            assert!(wicks(&lit("false")).is_empty());
        }
        assert_eq!(wicks(&state("candle_cake", &[("lit", "true")])).len(), 1);
        assert!(wicks(&state("campfire", &[("lit", "true")])).is_empty());
    }
}
