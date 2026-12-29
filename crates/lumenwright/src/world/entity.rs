//! Entity records from `entities/*.mca` (1.17+) and legacy in-chunk lists.

use fastnbt::Value;

use std::collections::BTreeMap;

use super::nbt::{self, Compound};

/// A model part set by hand, over what the body's state gives it. Parts are named as
/// vanilla names them ([`crate::scene::entities::EntityModels::part_names`] lists a kind's).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Joint {
    /// Rotation about the part's pivot in degrees, x, y, z (applied in Z-Y-X order), in
    /// place of the pose's own. Positive x swings a hanging arm or leg backwards.
    pub rotation: Option<[f32; 3]>,
    /// Added to the part's pivot, in model pixels (1/16 block; y points down).
    pub offset: [f32; 3],
    /// Leaves the part and its children out.
    pub hidden: bool,
}

/// An item in use (a raised shield, a drawn bow, an aimed trident).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Using {
    /// Ticks since the use began.
    pub ticks: f32,
    /// The off hand's item is the one in use.
    pub offhand: bool,
}

/// The moment a body is caught in: the state the client animates a model from and a save
/// does not hold. The default is a body at rest.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Posture {
    /// It rides something, and sits. Set for the passengers a save holds.
    pub riding: bool,
    /// Where the head faces: a yaw in the world, in degrees. `None` is the body's.
    pub head_yaw: Option<f32>,
    /// How far through its walk the body is (vanilla's walk animation position; a full
    /// stride of two steps is 2π / 0.6662 ≈ 9.43).
    pub walk_position: f32,
    /// How wide it steps: 0 stands, 1 runs.
    pub walk_speed: f32,
    /// How far through the swing of its main hand it is, 0 (none) to 1.
    pub attack: f32,
    /// The item it is using.
    pub using: Option<Using>,
    /// A mob that has seen its target: a zombie's arms up, a drowned's trident raised, a
    /// skeleton's bow drawn.
    pub aggressive: bool,
    /// Ticks since it died, 0 while it lives: the body falls over in 20.
    pub dying: f32,
    /// Parts set by hand, by name; they win over all the above.
    pub joints: BTreeMap<String, Joint>,
}

#[derive(Clone, Debug)]
/// One entity read from the save.
pub struct Entity {
    /// Namespaced id, e.g. `minecraft:pig`.
    pub id: String,
    /// Position in world coordinates (blocks).
    pub pos: [f64; 3],
    /// Yaw in degrees, Minecraft convention (0 = south, 90 = west).
    pub yaw: f32,
    /// Pitch in degrees; positive looks down.
    pub pitch: f32,
    /// The full entity compound, for model-specific fields (variants, facing...).
    pub nbt: Compound,
    /// The moment the body is caught in; the default for a stored entity, but for riding.
    pub posture: Posture,
}

impl Entity {
    /// An entity at rest, from its compound: `id`, `Pos` and `Rotation` are read from it.
    /// `None` without an id and a position. Its `Passengers` are not entered.
    pub fn from_nbt(c: &Compound) -> Option<Entity> {
        let id = nbt::get_str(c, "id").filter(|i| !i.is_empty())?.to_string();
        let pos = nbt::get(c, "Pos").and_then(nbt::as_f64_list)?;
        let pos: [f64; 3] = pos.try_into().ok()?;
        let rot = nbt::get(c, "Rotation")
            .and_then(nbt::as_f64_list)
            .unwrap_or_default();
        Some(Entity {
            id,
            pos,
            yaw: rot.first().copied().unwrap_or(0.0) as f32,
            pitch: rot.get(1).copied().unwrap_or(0.0) as f32,
            nbt: c.clone(),
            posture: Posture::default(),
        })
    }

    /// The id without the `minecraft:` namespace.
    pub fn short_id(&self) -> &str {
        self.id.strip_prefix("minecraft:").unwrap_or(&self.id)
    }

    /// A string field of the entity compound; `key` may be a dotted path.
    pub fn str_field(&self, key: &str) -> Option<&str> {
        nbt::get_str(&self.nbt, key)
    }

    /// A numeric field of the entity compound as `f64`; `key` may be a dotted path.
    pub fn num_field(&self, key: &str) -> Option<f64> {
        nbt::get_f64(&self.nbt, key)
    }

    /// Whether a numeric field is present and non-zero; `key` may be a dotted path.
    pub fn flag(&self, key: &str) -> bool {
        nbt::get_bool(&self.nbt, key)
    }
}

/// Decodes one entity compound, flattening passengers into `out`; a passenger rides.
pub fn collect_entity(v: &Value, out: &mut Vec<Entity>) {
    collect(v, false, out);
}

fn collect(v: &Value, riding: bool, out: &mut Vec<Entity>) {
    let Some(c) = nbt::compound(v) else { return };
    if let Some(mut e) = Entity::from_nbt(c) {
        e.posture.riding = riding;
        out.push(e);
    }
    if let Some(Value::List(passengers)) = c.get("Passengers") {
        for p in passengers {
            collect(p, true, out);
        }
    }
}

/// Decodes an entity-region chunk (`{DataVersion, Position, Entities}`).
pub fn parse_entity_chunk(nbt_bytes: &[u8]) -> anyhow::Result<Vec<Entity>> {
    let root: Value = fastnbt::from_bytes(nbt_bytes)?;
    let mut out = Vec::new();
    if let Some(Value::List(list)) = nbt::compound(&root).and_then(|c| c.get("Entities")) {
        for e in list {
            collect_entity(e, &mut out);
        }
    }
    Ok(out)
}
