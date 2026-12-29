//! Entity geometry: data-driven cuboid mob models (`assets/entity_models.json`),
//! block displays, paintings, item frames, the items entities carry (dropped
//! items, item displays, frame contents, held items and worn armour) and hitbox
//! fallbacks.

use std::collections::{BTreeMap, HashMap};

use glam::{Mat4, Quat, Vec3};
use serde::Deserialize;

use super::block_entities::HeadItem;
use super::items::{ItemBakery, Prepared, bounds, rendered_amount};
use super::{Alpha, EntityLight, Quad, Scene};
use crate::assets::atlas::{AtlasBuilder, WHITE_TEXTURE};
use crate::assets::blockstate::pos_hash;
use crate::assets::items::{DisplayContext, ItemStack};
use crate::assets::source::{ResourceStore, norm_loc};
use crate::world::nbt::{self, Compound};
use crate::world::{BlockState, Entity};

const BUILTIN_MODELS: &str = include_str!("../../assets/entity_models.json");

#[derive(Deserialize, Clone, Debug)]
/// One cuboid of a model part, in vanilla's `CubeListBuilder` terms. Lengths are
/// model pixels (1/16 block).
pub struct CubeDef {
    /// Top-left corner of the cube's box-UV layout, in texture pixels.
    pub uv: [f32; 2],
    /// Minimum corner, relative to the part's pivot.
    pub origin: [f32; 3],
    /// Extent along x, y and z.
    pub size: [f32; 3],
    #[serde(default)]
    /// Grows the cube by this much on every side without changing its UVs.
    pub inflate: f32,
    #[serde(default)]
    /// Mirrors the box-UV layout left to right.
    pub mirror: bool,
    /// Faces to emit (vanilla `addBox(..., Set<Direction>)`), by direction name in
    /// model space; all six when absent.
    #[serde(default)]
    pub faces: Option<Vec<String>>,
}

#[derive(Deserialize, Clone, Debug)]
/// A model part in vanilla's `PartDefinition` terms: a pose, cubes and child parts.
pub struct PartDef {
    /// Part name, as vanilla names it; poses address parts by it.
    pub name: String,
    #[serde(default)]
    /// Pivot, in model pixels relative to the parent part.
    pub pivot: [f32; 3],
    #[serde(default)]
    /// Rotation about the pivot in radians, x, y, z, applied in Z-Y-X order.
    pub rotation: [f32; 3],
    /// Part scale (vanilla `PartPose.scaled`), applied after the rotation.
    #[serde(default = "unit_scale")]
    pub scale: [f32; 3],
    #[serde(default)]
    /// The part's cuboids.
    pub cubes: Vec<CubeDef>,
    #[serde(default)]
    /// Parts posed relative to this one.
    pub children: Vec<PartDef>,
}

#[derive(Deserialize, Clone, Debug)]
/// Picks an entity's texture from one of its NBT fields.
pub struct TextureVariants {
    /// NBT field whose string value names the variant.
    pub field: String,
    /// Texture location with `{name}` standing for the value's path (its namespace dropped).
    pub pattern: String,
    /// For a field holding a number: the names its values stand for, by value (the
    /// variant enum's order).
    #[serde(default)]
    pub names: Option<Vec<String>>,
}

impl TextureVariants {
    /// The variant's name an entity's field gives, if it holds one.
    fn name<'a>(&'a self, e: &'a Entity) -> Option<&'a str> {
        match &self.names {
            Some(names) => names
                .get(usize::try_from(e.num_field(&self.field)? as i64).ok()?)
                .map(String::as_str),
            None => {
                let v = e.str_field(&self.field)?;
                Some(v.rsplit(':').next().unwrap_or(v))
            }
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
/// One entity model: its texture, its scale and hitbox, and its parts.
pub struct ModelDef {
    /// Vanilla class and method the geometry is transcribed from.
    #[serde(default)]
    pub source: Option<String>,
    /// Default texture; block-entity models pick theirs in code and leave it empty.
    #[serde(default)]
    pub texture: String,
    /// Texture picked from the entity's NBT; the default texture when absent or unset.
    pub texture_variants: Option<TextureVariants>,
    /// Texture width and height in pixels, the space the cube UVs are in.
    pub texture_size: [f32; 2],
    #[serde(default = "one")]
    /// Uniform scale of the whole model (halved again for babies and small armour stands).
    pub scale: f32,
    #[serde(default = "default_hitbox")]
    /// Hitbox width and height in blocks; the quick-mode light sample sits at half
    /// the height.
    pub hitbox: [f32; 2],
    /// The root parts.
    #[serde(default)]
    pub parts: Vec<PartDef>,
    /// Another model of the same file whose `parts` and `texture_size` this one draws
    /// with its own texture (the boats of every wood share one geometry).
    #[serde(default)]
    pub parts_from: Option<String>,
    /// The model a baby draws in place of this one, as vanilla bakes a separate baby
    /// layer; without it a baby draws this model at half scale.
    #[serde(default)]
    pub baby: Option<Box<ModelDef>>,
    /// The model drawn for a profile whose skin is `slim` (`PlayerModel` with three-pixel
    /// arms), in place of this one.
    #[serde(default)]
    pub slim: Option<Box<ModelDef>>,
    /// The layers vanilla's renderer draws over the body (`RenderLayer`s), in order.
    #[serde(default)]
    pub layers: Vec<LayerDef>,
    /// How the entity's renderer places the model.
    #[serde(default)]
    pub placement: Placement,
    /// The block light the renderer lights the body at, at least (its
    /// `getBlockLightLevel`: 15 for a body that glows).
    #[serde(default)]
    pub block_light: u8,
}

#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
/// How an entity's renderer places its model in the world; each is code that names
/// the vanilla renderer it follows.
pub enum Placement {
    /// `LivingEntityRenderer`: turned by the body's yaw, flipped and lifted 1.501.
    #[default]
    Living,
    /// `AbstractBoatRenderer`: lifted 0.375, turned by the yaw and a quarter turn.
    Boat,
    /// `AbstractMinecartRenderer`: lifted 0.375, turned by the yaw and pitch, with its
    /// display block.
    Minecart,
    /// `SquidRenderer.setupRotations` at rest: a living entity's, lowered by 0.7 (0.35
    /// for a baby).
    Squid,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
/// What a layer draws and when; each kind is code that names its vanilla layer.
pub enum LayerKind {
    /// `SheepWoolLayer`: the fleece, dyed the sheep's `Color`, gone when `Sheared`.
    SheepWool,
    /// `SheepWoolUndercoatLayer`: the body's dyed undercoat, drawn for a coloured sheep.
    SheepUndercoat,
    /// `EyesLayer`: the body again in a texture drawn at full brightness.
    Eyes,
    /// `LivingEntityEmissiveLayer` at full opacity: a texture drawn at full
    /// brightness and blended over the body by its alpha.
    Emissive,
    /// `SimpleEquipmentLayer`: the item in the body slot through its equipment asset's
    /// layers of `equipment` type.
    Equipment,
    /// `RenderLayer.coloredCutoutModelCopyLayerRender` with no colour: a second skin worn
    /// over the body in its own texture (`DrownedOuterLayer`).
    Overlay,
    /// `VillagerProfessionLayer`: the clothes of a villager's `VillagerData`, its type's,
    /// then its profession's and its level's badge. `texture` is the folder of the kind's
    /// clothes (`entity/villager`).
    Villager,
}

#[derive(Deserialize, Clone, Debug)]
/// One layer drawn over an entity's body (a vanilla `RenderLayer`).
pub struct LayerDef {
    /// Vanilla class and method the layer and its geometry are transcribed from.
    #[serde(default)]
    pub source: Option<String>,
    /// What the layer draws and when.
    pub kind: LayerKind,
    /// The layer's texture; an equipment layer takes the item's instead.
    #[serde(default)]
    pub texture: String,
    /// The equipment layer type (`EquipmentClientInfo.LayerType`) of an equipment layer.
    #[serde(default)]
    pub equipment: Option<String>,
    /// The equipment slot whose item an equipment layer draws (`body` when absent).
    #[serde(default)]
    pub slot: Option<String>,
    /// Texture size of the layer's own parts; the model's when absent.
    #[serde(default)]
    pub texture_size: Option<[f32; 2]>,
    /// The layer's own geometry; the body's parts, posed as the body is, when absent.
    #[serde(default)]
    pub parts: Option<Vec<PartDef>>,
}

fn one() -> f32 {
    1.0
}
fn unit_scale() -> [f32; 3] {
    [1.0; 3]
}
fn default_hitbox() -> [f32; 2] {
    [0.6, 1.8]
}

#[derive(Deserialize)]
/// The entity models bundled with the crate (`assets/entity_models.json`), by entity id.
pub struct EntityModels {
    /// Version of the file format.
    pub format: u32,
    /// Model definitions by namespaced entity id.
    pub models: HashMap<String, ModelDef>,
}

impl EntityModels {
    /// Parses the bundled model file.
    pub fn load_builtin() -> EntityModels {
        let mut m: EntityModels =
            serde_json::from_str(BUILTIN_MODELS).expect("bundled entity_models.json is valid");
        m.resolve_shared_parts();
        m
    }

    /// The names of the parts of a kind's model, parents before children: what
    /// [`crate::world::Posture::joints`] may set. `None` for a kind with no model.
    pub fn part_names(&self, id: &str) -> Option<Vec<&str>> {
        fn add<'a>(parts: &'a [PartDef], out: &mut Vec<&'a str>) {
            for p in parts {
                out.push(&p.name);
                add(&p.children, out);
            }
        }
        let mut out = Vec::new();
        add(&self.models.get(&norm_loc(id))?.parts, &mut out);
        Some(out)
    }

    /// The model an entity draws, a baby's or a slim skin's in place of its kind's, and
    /// the model's own scale.
    fn of(&self, e: &Entity) -> Option<(&ModelDef, f32)> {
        let def = self.models.get(&e.id)?;
        Some(match (&def.baby, is_baby(e)) {
            (Some(baby), true) => (baby.as_ref(), baby.scale),
            (None, true) => (def, def.scale * 0.5),
            _ => match &def.slim {
                Some(slim) if is_slim(e) => (slim.as_ref(), slim.scale),
                _ => (def, def.scale),
            },
        })
    }

    /// Gives every model with `parts_from` the parts and texture size it names.
    fn resolve_shared_parts(&mut self) {
        // A slim skin changes the arms alone: the model file states those, and the rest is
        // the wide model's.
        for d in self.models.values_mut() {
            let Some(slim) = &d.slim else { continue };
            let mut full = d.clone();
            full.slim = None;
            for p in &slim.parts {
                let at = full.parts.iter().position(|q| q.name == p.name);
                full.parts[at.expect("a slim part replaces one of the model's")] = p.clone();
            }
            d.slim = Some(Box::new(full));
        }
        let shared: Vec<(String, String)> = self
            .models
            .iter()
            .filter_map(|(k, d)| Some((k.clone(), d.parts_from.clone()?)))
            .collect();
        for (id, from) in shared {
            let src = &self.models[&from];
            assert!(
                src.parts_from.is_none(),
                "{id}: parts_from {from} shares parts itself"
            );
            let (parts, size) = (src.parts.clone(), src.texture_size);
            let d = self.models.get_mut(&id).expect("listed");
            d.parts = parts;
            d.texture_size = size;
        }
    }
}

/// What the entity pass drew, by kind (entity ids without the namespace).
#[derive(Default, Debug, Clone)]
pub struct EntityStats {
    /// Entities with something of them drawn: a body, or for a dropped item,
    /// an item display or an invisible holder, the item.
    pub rendered: BTreeMap<String, usize>,
    /// Entities with no model drawn as a box the size of their hitbox.
    pub fallback_boxes: BTreeMap<String, usize>,
    /// Entities nothing of which is drawn: a kind without a model under
    /// `UnknownEntities::Skip`, or a dropped item or item display whose item
    /// cannot be drawn.
    pub skipped: BTreeMap<String, usize>,
    /// Item stacks drawn (dropped, displayed, framed, held or worn), by item id.
    pub items_rendered: BTreeMap<String, usize>,
    /// Item stacks that could not be drawn, by item id (the reason is logged):
    /// a special model other than the shield, a definition the resources lack.
    pub items_skipped: BTreeMap<String, usize>,
}

/// Entities that have no visible body.
fn is_invisible_kind(id: &str) -> bool {
    matches!(
        id,
        "marker" | "interaction" | "area_effect_cloud" | "lightning_bolt"
    )
}

/// Hitbox sizes for common entities without a model, so fallback boxes look sane.
fn fallback_hitbox(id: &str) -> [f32; 2] {
    match id {
        "squid" | "glow_squid" => [0.8, 0.8],
        "bat" => [0.5, 0.9],
        "item" | "experience_orb" => [0.25, 0.25],
        "boat" | "chest_boat" => [1.375, 0.5625],
        "minecart" | "chest_minecart" | "hopper_minecart" | "tnt_minecart" | "furnace_minecart" => {
            [0.98, 0.7]
        }
        "tnt" | "falling_block" => [0.98, 0.98],
        "dolphin" => [0.9, 0.6],
        "turtle" => [1.2, 0.4],
        "axolotl" => [0.75, 0.42],
        "cod" | "salmon" | "tropical_fish" | "pufferfish" => [0.5, 0.4],
        "allay" | "vex" => [0.35, 0.6],
        "parrot" => [0.5, 0.9],
        "warden" => [0.9, 2.9],
        "camel" => [1.7, 2.375],
        "sniffer" => [1.9, 1.75],
        "armadillo" => [0.7, 0.65],
        "breeze" => [0.6, 1.77],
        "creaking" => [0.9, 2.7],
        "happy_ghast" => [4.0, 4.0],
        _ => [0.6, 1.8],
    }
}

/// Text displays: laid out and placed before the atlas is packed, drawn after.
pub mod text_display;

mod posture;

use posture::Stance;

fn texture_exists(store: &ResourceStore, loc: &str) -> bool {
    store.resolve("textures", loc, "png").is_some()
}

/// The texture an entity should use (variant, mannequin skin...), as `ns:path`.
fn entity_texture(def: &ModelDef, e: &Entity, store: &ResourceStore) -> String {
    let default = norm_loc(&def.texture);
    if let Some(v) = &def.texture_variants
        && let Some(name) = v.name(e)
    {
        let loc = norm_loc(&v.pattern.replace("{name}", name));
        if texture_exists(store, &loc) {
            return loc;
        }
    }
    if (e.short_id() == "mannequin" || e.short_id() == "player")
        && let Some(tex) = nbt::get_str(&e.nbt, "profile.texture")
    {
        let (ns, path) = crate::assets::source::split_loc(tex);
        for cand in [format!("{ns}:{path}"), format!("{ns}:entity/{path}")] {
            if texture_exists(store, &cand) {
                return cand;
            }
        }
        // As the client does: a skin that is not there is the missing texture, not another skin.
        return format!("{ns}:{path}");
    }
    default
}

fn painting_variant(e: &Entity) -> Option<String> {
    let v = e.str_field("variant").or_else(|| e.str_field("Motive"))?;
    let (ns, path) = crate::assets::source::split_loc(v);
    Some(format!("{ns}:painting/{path}"))
}

/// Block states referenced by block displays (interned before baking).
pub fn display_states(entities: &[Entity]) -> Vec<BlockState> {
    entities
        .iter()
        .filter_map(|e| {
            if e.short_id() == "block_display" {
                block_state_from_nbt(nbt::get(&e.nbt, "block_state").and_then(nbt::compound)?)
            } else if e.short_id().ends_with("minecart") {
                minecart_display(e).map(|(s, _)| s)
            } else {
                item_frame_state(e)
            }
        })
        .collect()
}

/// Item frames render through their vanilla block model.
fn item_frame_state(e: &Entity) -> Option<BlockState> {
    match e.short_id() {
        "item_frame" | "glow_item_frame" => Some(BlockState::new(&e.id).with("map", "false")),
        _ => None,
    }
}

/// Moves a scene-space quad by `m`. Mirroring transforms flip the winding;
/// that is undone so normals stay outward.
pub(crate) fn transform_quad(q: &mut Quad, m: &Mat4) {
    let p0 = m.transform_point3(q.p0);
    q.eu = m.transform_vector3(q.eu);
    q.ev = m.transform_vector3(q.ev);
    q.p0 = p0;
    q.cullface = None;
    if m.determinant() < 0.0 {
        q.p0 += q.eu;
        q.eu = -q.eu;
        q.uv0 = [q.uv0[0] + q.uvs[0], q.uv0[1] + q.uvs[1]];
        q.uvs = [-q.uvs[0], -q.uvs[1]];
    }
}

/// Emits the baked model of a block state, transformed by `m` (block-local 0..1 in).
fn push_block_model(
    scene: &mut Scene,
    state: &BlockState,
    m: &Mat4,
    rel: Vec3,
    scratch: &mut Vec<u32>,
    quads: &mut Vec<Quad>,
) {
    let sid = scene.registry.intern(state);
    let info = scene.blocks.get(sid as usize).cloned().unwrap_or_default();
    let p = rel.floor();
    info.models
        .choose(p.x as i32, p.y as i32, p.z as i32, scratch);
    for &mid in scratch.iter() {
        let model = &scene.baked[mid as usize];
        for bq in &model.quads {
            let mut q = scene.resolve_quad(bq, 0xFFFFFF, false, info.translucent, info.emission);
            transform_quad(&mut q, m);
            quads.push(q);
        }
    }
}

fn block_state_from_nbt(c: &Compound) -> Option<BlockState> {
    let name = nbt::get_str(c, "Name")?;
    let mut s = BlockState::new(&norm_loc(name));
    if let Some(props) = nbt::get(c, "Properties").and_then(nbt::compound) {
        for (k, v) in props {
            if let Some(v) = nbt::as_str(v) {
                s = s.with(k, v);
            }
        }
    }
    Some(s)
}

/// Adds every texture the listed entities may sample to the atlas: model
/// textures, NBT-picked variants, profile skins and painting art. Block-display
/// textures come with the baked block models.
pub fn register_textures(models: &EntityModels, entities: &[Entity], ab: &mut AtlasBuilder) {
    ab.add(WHITE_TEXTURE);
    ab.add("minecraft:painting/back");
    // Textures are resolved again (with existence checks) when building quads;
    // registering every candidate here is harmless (missing ones fall back).
    for e in entities {
        if let Some(def) = models.models.get(&e.id) {
            ab.add(&norm_loc(&def.texture));
            if let Some(v) = &def.texture_variants
                && let Some(name) = v.name(e)
            {
                ab.add(&norm_loc(&v.pattern.replace("{name}", name)));
            }
            if let Some(tex) = nbt::get_str(&e.nbt, "profile.texture") {
                let (ns, path) = crate::assets::source::split_loc(tex);
                ab.add(&format!("{ns}:{path}"));
                ab.add(&format!("{ns}:entity/{path}"));
            }
        }
        if e.short_id() == "painting"
            && let Some(v) = painting_variant(e)
        {
            ab.add(&v);
        }
    }
}

/// Adds the textures of the models' babies and layers and of minecart chests: the
/// layer textures of each entity's kind, the equipment layers of its body item.
pub fn register_layer_textures(
    models: &EntityModels,
    entities: &[Entity],
    store: &ResourceStore,
    ab: &mut AtlasBuilder,
) {
    for e in entities {
        let Some((def, _)) = models.of(e) else {
            continue;
        };
        ab.add(&norm_loc(&def.texture));
        for layer in &def.layers {
            for (tex, _, _) in layer_draws(layer, e, store) {
                ab.add(&tex);
            }
        }
        if def.placement == Placement::Minecart
            && let Some((state, _)) = minecart_display(e)
        {
            for t in super::block_entities::chest_textures(&state) {
                ab.add(&t);
            }
        }
    }
}

/// Half-gap, in model pixels, between the two faces of a zero-thickness cube.
const FLAT_EPSILON: f32 = 0.01;

/// Emits the 6 faces of a box-UV cube (vanilla `ModelPart.Cube`) transformed by `m`.
pub(crate) fn cube_quads(
    c: &CubeDef,
    m: &Mat4,
    sprite: &crate::assets::atlas::Sprite,
    tex_size: [f32; 2],
    out: &mut Vec<Quad>,
) {
    // A zero-thickness box (a flat plane) has two coplanar faces; they are pushed
    // apart by a hair so a ray always meets the outward one first.
    let g = |i: usize| {
        if c.size[i] == 0.0 {
            c.inflate + FLAT_EPSILON
        } else {
            c.inflate
        }
    };
    let (mut x0, y0, z0) = (c.origin[0] - g(0), c.origin[1] - g(1), c.origin[2] - g(2));
    let (mut x1, y1, z1) = (
        c.origin[0] + c.size[0] + g(0),
        c.origin[1] + c.size[1] + g(1),
        c.origin[2] + c.size[2] + g(2),
    );
    if c.mirror {
        std::mem::swap(&mut x0, &mut x1);
    }
    let v = [
        Vec3::new(x0, y0, z0),
        Vec3::new(x1, y0, z0),
        Vec3::new(x1, y1, z0),
        Vec3::new(x0, y1, z0),
        Vec3::new(x0, y0, z1),
        Vec3::new(x1, y0, z1),
        Vec3::new(x1, y1, z1),
        Vec3::new(x0, y1, z1),
    ];
    let [w, h, d] = c.size;
    let (u, vv) = (c.uv[0], c.uv[1]);
    let (f7, f8, f9, f10, f11, f12) = (
        u,
        u + d,
        u + d + w,
        u + d + w + w,
        u + d + w + d,
        u + d + w + d + w,
    );
    let (f13, f14, f15) = (vv, vv + d, vv + d + h);
    // (direction, vertices, u1, v1, u2, v2) per vanilla polygon.
    type Face<'a> = (&'a str, [usize; 4], f32, f32, f32, f32);
    let faces: [Face; 6] = [
        ("down", [5, 4, 0, 1], f8, f13, f9, f14),
        ("up", [2, 3, 7, 6], f9, f14, f10, f13),
        ("west", [0, 4, 7, 3], f7, f14, f8, f15),
        ("north", [1, 0, 3, 2], f8, f14, f9, f15),
        ("east", [5, 1, 2, 6], f9, f14, f11, f15),
        ("south", [4, 5, 6, 7], f11, f14, f12, f15),
    ];
    let center = m.transform_point3((v[0] + v[6]) * 0.5);
    for (dir, idx, u1, v1, u2, v2) in faces {
        if let Some(only) = &c.faces
            && !only.iter().any(|f| f == dir)
        {
            continue;
        }
        let p = idx.map(|i| m.transform_point3(v[i]));
        // Vanilla polygon: vertex0 = (u2, v1), vertex1 = (u1, v1), vertex2 = (u1, v2).
        let p0 = p[1];
        let eu = p[0] - p[1];
        let ev = p[2] - p[1];
        if eu.cross(ev).length_squared() < 1e-14 {
            continue;
        }
        let a = sprite.to_atlas(u1, v1, tex_size);
        let b = sprite.to_atlas(u2, v1, tex_size);
        let cc = sprite.to_atlas(u1, v2, tex_size);
        let mut q = Quad {
            p0,
            eu,
            ev,
            uv0: a,
            uvs: [b[0] - a[0], b[1] - a[1]],
            uvt: [cc[0] - a[0], cc[1] - a[1]],
            tint: [255; 4],
            alpha: Alpha::Cutout,
            water: false,
            shade: true,
            emission: 0.0,
            emittance: 0.0,
            cullface: None,
            ao: false,
        };
        orient_outward(&mut q, center);
        out.push(q);
    }
}

/// Flips a quad so its normal points away from `center` (keeps the texture mapping).
fn orient_outward(q: &mut Quad, center: Vec3) {
    let c = q.p0 + (q.eu + q.ev) * 0.5;
    if q.normal().dot(c - center) < 0.0 {
        q.p0 += q.eu;
        q.eu = -q.eu;
        q.uv0 = [q.uv0[0] + q.uvs[0], q.uv0[1] + q.uvs[1]];
        q.uvs = [-q.uvs[0], -q.uvs[1]];
    }
}

/// A part's animated pose: what vanilla's `setupAnim` writes into a `ModelPart`.
#[derive(Clone, Copy, Debug)]
pub struct PartPose {
    /// Pivot, in model pixels relative to the parent part.
    pub pivot: [f32; 3],
    /// Rotation about the pivot in radians, x, y, z.
    pub rotation: [f32; 3],
    /// Scale along x, y and z, applied after the rotation.
    pub scale: [f32; 3],
    /// Whether the part and its children are drawn.
    pub visible: bool,
}

/// Sets a part's pose by name; the identity leaves the pose of the model file.
pub type PoseFn<'a> = &'a dyn Fn(&str, &mut PartPose);

/// The pose that leaves every part as the model file has it.
pub fn rest_pose(_: &str, _: &mut PartPose) {}

/// A posed part's transform (vanilla `ModelPart.translateAndRotate`):
/// translate(pivot / 16), rotate ZYX, scale.
pub(crate) fn part_matrix(p: &PartPose, scale: [f32; 3]) -> Mat4 {
    let rot = p.rotation;
    Mat4::from_translation(Vec3::from(p.pivot) / 16.0)
        * Mat4::from_quat(Quat::from_euler(
            glam::EulerRot::ZYX,
            rot[2],
            rot[1],
            rot[0],
        ))
        * Mat4::from_scale(Vec3::from(scale))
}

pub(crate) fn part_quads(
    part: &PartDef,
    parent: &Mat4,
    sprite: &crate::assets::atlas::Sprite,
    tex_size: [f32; 2],
    pose: PoseFn,
    out: &mut Vec<Quad>,
) {
    let mut p = PartPose {
        pivot: part.pivot,
        rotation: part.rotation,
        scale: part.scale,
        visible: true,
    };
    pose(&part.name, &mut p);
    if !p.visible {
        return;
    }
    let m = *parent * part_matrix(&p, p.scale);
    let to_px = m * Mat4::from_scale(Vec3::splat(1.0 / 16.0));
    for c in &part.cubes {
        cube_quads(c, &to_px, sprite, tex_size, out);
    }
    for child in &part.children {
        part_quads(child, &m, sprite, tex_size, pose, out);
    }
}

/// Unit cube quads (0..1) with a single sprite, transformed by `m`.
fn box_quads(m: &Mat4, sprite: &crate::assets::atlas::Sprite, tint: [u8; 4], out: &mut Vec<Quad>) {
    let model = crate::assets::model::cube_all(WHITE_TEXTURE);
    let center = m.transform_point3(Vec3::splat(0.5));
    for bq in &model.quads {
        let p0 = m.transform_point3(bq.p0);
        let eu = m.transform_vector3(bq.eu);
        let ev = m.transform_vector3(bq.ev);
        let a = sprite.to_atlas(0.5, 0.5, [16.0, 16.0]);
        let mut q = Quad {
            p0,
            eu,
            ev,
            uv0: a,
            uvs: [sprite.w as f32 * 0.8, 0.0],
            uvt: [0.0, sprite.h as f32 * 0.8],
            tint,
            alpha: Alpha::Opaque,
            water: false,
            shade: true,
            emission: 0.0,
            emittance: 0.0,
            cullface: None,
            ao: false,
        };
        orient_outward(&mut q, center);
        out.push(q);
    }
}

/// A display entity's orientation (`DisplayRenderer.calculateOrientation`):
/// its own yaw and pitch, or the camera's for the axes its `billboard` frees.
fn display_orientation(e: &Entity, view: Option<[f32; 2]>) -> Mat4 {
    let [cam_yaw, cam_pitch] = view.unwrap_or([e.yaw + 180.0, -e.pitch]);
    let (yaw, pitch) = match e.str_field("billboard").unwrap_or("fixed") {
        "vertical" => (cam_yaw - 180.0, e.pitch),
        "horizontal" => (e.yaw, -cam_pitch),
        "center" => (cam_yaw - 180.0, -cam_pitch),
        _ => (e.yaw, e.pitch),
    };
    // JOML rotationYXZ(-yaw, pitch, 0).
    Mat4::from_quat(
        Quat::from_rotation_y((-yaw).to_radians()) * Quat::from_rotation_x(pitch.to_radians()),
    )
}

/// A display entity's `transformation` (a matrix, or the decomposed form).
fn display_transformation(e: &Entity) -> Mat4 {
    match nbt::get(&e.nbt, "transformation") {
        Some(fastnbt::Value::List(l)) if l.len() == 16 => {
            let f: Vec<f32> = l.iter().filter_map(nbt::as_f64).map(|v| v as f32).collect();
            if let Ok(a) = <[f32; 16]>::try_from(f.as_slice()) {
                Mat4::from_cols_array(&a).transpose()
            } else {
                Mat4::IDENTITY
            }
        }
        Some(fastnbt::Value::Compound(c)) => {
            let v3 = |k: &str, d: f32| -> Vec3 {
                nbt::get(c, k)
                    .and_then(nbt::as_f64_list)
                    .filter(|v| v.len() == 3)
                    .map(|v| Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32))
                    .unwrap_or(Vec3::splat(d))
            };
            let quat = |k: &str| -> Quat {
                match nbt::get(c, k) {
                    Some(fastnbt::Value::Compound(aa)) => {
                        // Axis-angle form {angle, axis: [x, y, z]}.
                        let angle = nbt::get_f64(aa, "angle").unwrap_or(0.0) as f32;
                        let axis = nbt::get(aa, "axis")
                            .and_then(nbt::as_f64_list)
                            .unwrap_or(vec![0.0, 1.0, 0.0]);
                        Quat::from_axis_angle(
                            Vec3::new(axis[0] as f32, axis[1] as f32, axis[2] as f32)
                                .normalize_or(Vec3::Y),
                            angle,
                        )
                    }
                    Some(v) => match nbt::as_f64_list(v) {
                        Some(q) if q.len() == 4 => {
                            Quat::from_xyzw(q[0] as f32, q[1] as f32, q[2] as f32, q[3] as f32)
                                .normalize()
                        }
                        _ => Quat::IDENTITY,
                    },
                    None => Quat::IDENTITY,
                }
            };
            Mat4::from_translation(v3("translation", 0.0))
                * Mat4::from_quat(quat("left_rotation"))
                * Mat4::from_scale(v3("scale", 1.0))
                * Mat4::from_quat(quat("right_rotation"))
        }
        _ => Mat4::IDENTITY,
    }
}

/// The camera's orientation (`CameraRenderState.orientation`), which a billboard is
/// turned by: the orientation of a display billboarded `center`.
fn camera_orientation(e: &Entity, view: Option<[f32; 2]>) -> Mat4 {
    let [cam_yaw, cam_pitch] = view.unwrap_or([e.yaw + 180.0, -e.pitch]);
    Mat4::from_quat(
        Quat::from_rotation_y((180.0 - cam_yaw).to_radians())
            * Quat::from_rotation_x((-cam_pitch).to_radians()),
    )
}

fn display_transform(e: &Entity, view: Option<[f32; 2]>) -> Mat4 {
    display_orientation(e, view) * display_transformation(e)
}

/// 3D direction from painting/item-frame NBT.
fn hanging_facing(e: &Entity) -> Vec3 {
    let three_d = e.num_field("facing").or_else(|| {
        // Item frames have always stored a 3D `Facing`; paintings used a 2D one before 1.21.
        if e.short_id().ends_with("item_frame") {
            e.num_field("Facing")
        } else {
            None
        }
    });
    if let Some(f) = three_d {
        // 1.21+: 3D data value (2 north, 3 south, 4 west, 5 east).
        return match f as i32 {
            2 => -Vec3::Z,
            3 => Vec3::Z,
            4 => -Vec3::X,
            5 => Vec3::X,
            0 => -Vec3::Y,
            _ => Vec3::Y,
        };
    }
    match e.num_field("Facing").unwrap_or(0.0) as i32 {
        0 => Vec3::Z,
        1 => -Vec3::X,
        2 => -Vec3::Z,
        _ => Vec3::X,
    }
}

fn flat_quad(p0: Vec3, eu: Vec3, ev: Vec3, sprite: &crate::assets::atlas::Sprite) -> Quad {
    Quad {
        p0,
        eu,
        ev,
        uv0: [sprite.x as f32, sprite.y as f32],
        uvs: [sprite.w as f32, 0.0],
        uvt: [0.0, sprite.h as f32],
        tint: [255; 4],
        alpha: Alpha::Cutout,
        water: false,
        shade: true,
        emission: 0.0,
        emittance: 0.0,
        cullface: None,
        ao: false,
    }
}

/// Appends the quads of every visible entity inside the volume to
/// `scene.entity_quads` (scene coordinates), with their quick-mode lighting in
/// `scene.entity_quad_light`, and records the counts in `scene.entity_stats`.
pub fn build_entity_quads(
    scene: &mut Scene,
    models: &EntityModels,
    bakery: &mut ItemBakery,
    entities: &[Entity],
    store: &ResourceStore,
    opts: &super::BuildOptions,
) {
    let size = scene.volume.size_blocks();
    let mut quads: Vec<Quad> = Vec::new();
    let mut lights: Vec<EntityLight> = Vec::new();
    let mut stats = EntityStats::default();
    let mut scratch = Vec::new();
    // Ranges of `scene.entity_quads` that emit light in HQ mode, one per body.
    let base = scene.entity_quads.len();
    let mut emitters: Vec<std::ops::Range<usize>> = Vec::new();
    for e in entities {
        let id = e.short_id().to_string();
        // Entity position relative to the scene origin (f64 first for precision).
        let rel = Vec3::new(
            (e.pos[0] - scene.origin[0] as f64) as f32,
            (e.pos[1] - scene.origin[1] as f64) as f32,
            (e.pos[2] - scene.origin[2] as f64) as f32,
        );
        if rel.x < 0.0 || rel.z < 0.0 || rel.x >= size[0] as f32 || rel.z >= size[2] as f32 {
            continue;
        }
        if is_invisible_kind(&id) {
            continue;
        }
        // An invisible body still shows what it holds and wears, as in vanilla.
        let invisible = e.flag("Invisible");

        if id == "item" {
            let drawn = match carried(e).into_iter().next() {
                Some(Carried::Item(stack, _)) => {
                    draw_dropped(bakery, scene, &mut stats, e, &stack, rel, &mut quads)
                }
                _ => false,
            };
            bump(
                if drawn {
                    &mut stats.rendered
                } else {
                    &mut stats.skipped
                },
                &id,
            );
            fill_lights(&quads, &mut lights, light_at(rel));
            continue;
        }
        if id == "item_display" {
            // A display with no item draws nothing, in the game too.
            let Some(Carried::Item(stack, ctx)) = carried(e).into_iter().next() else {
                continue;
            };
            // ItemDisplayRenderer: the display's pose, then a half turn about y.
            let m = Mat4::from_translation(rel)
                * display_transform(e, opts.view)
                * Mat4::from_rotation_y(std::f32::consts::PI);
            let drawn = draw_item(bakery, scene, &mut stats, &id, &stack, ctx, &m, &mut quads);
            bump(
                if drawn {
                    &mut stats.rendered
                } else {
                    &mut stats.skipped
                },
                &id,
            );
            let mut l = light_at(rel);
            l.fixed = stated_brightness(e);
            fill_lights(&quads, &mut lights, l);
            continue;
        }

        if id == "firework_rocket" {
            let Some(Carried::Item(stack, ctx)) = carried(e).into_iter().next() else {
                continue;
            };
            // FireworkEntityRenderer: the item in its ground context, turned to the
            // camera; one shot at an angle is turned to fly along its own heading.
            let mut m = Mat4::from_translation(rel) * camera_orientation(e, opts.view);
            if e.flag("ShotAtAngle") {
                m = m
                    * Mat4::from_rotation_z(std::f32::consts::PI)
                    * Mat4::from_rotation_y(std::f32::consts::PI)
                    * Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2);
            }
            let drawn = draw_item(bakery, scene, &mut stats, &id, &stack, ctx, &m, &mut quads);
            bump(
                if drawn {
                    &mut stats.rendered
                } else {
                    &mut stats.skipped
                },
                &id,
            );
            fill_lights(&quads, &mut lights, light_at(rel));
            continue;
        }

        if let Some((def, mut scale)) = models.of(e) {
            let tex = entity_texture(def, e, store);
            let sprite = scene.atlas.sprite(&tex);
            if id == "armor_stand" && e.flag("Small") {
                scale *= 0.5;
            }
            if id == "slime" || id == "magma_cube" {
                scale *= e.num_field("Size").unwrap_or(0.0) as f32 + 1.0;
            }
            let root = placement_root(def.placement, e, rel, scale);
            let kind_pose = kind_pose(&id, e);
            let stance = Stance::of(e);
            let stand = (id == "armor_stand").then(|| armor_stand_pose(e));
            let no_plate = e.flag("NoBasePlate");
            let show_arms = e.flag("ShowArms");
            let yaw = e.yaw.to_radians();
            // ArmorStandModel.setupAnim: the parts take the stand's `Pose`, the body
            // sticks follow the body, the arms show with `ShowArms`.
            let pose = |name: &str, p: &mut PartPose| {
                kind_pose(name, p);
                stance.pose(name, p);
                let Some(sp) = &stand else { return };
                let of = |n: &str| sp.iter().find(|(k, _)| *k == n).map(|(_, r)| *r);
                match name {
                    "base_plate" => {
                        p.rotation[1] -= yaw;
                        p.visible = !no_plate;
                    }
                    "left_body_stick" | "right_body_stick" | "shoulder_stick" => {
                        if let Some(r) = of("body") {
                            p.rotation = r;
                        }
                    }
                    _ => {
                        if let Some(r) = of(name) {
                            p.rotation = r;
                        }
                        if name.ends_with("_arm") {
                            p.visible = show_arms;
                        }
                    }
                }
            };
            let mut drew = false;
            let tall = def.hitbox[1] * scale * posture::body_scale(e);
            let mut light = light_at(eyes(rel, tall));
            light.block_light = def.block_light;
            if !invisible {
                for part in &def.parts {
                    part_quads(part, &root, &sprite, def.texture_size, &pose, &mut quads);
                }
                drew = true;
                fill_lights(&quads, &mut lights, light);
                draw_layers(scene, def, e, store, &root, &pose, &mut quads);
                // A layer drawn at full brightness lights itself.
                for q in &quads[lights.len()..] {
                    let mut l = light;
                    l.full_bright = q.emission > 0.0;
                    lights.push(l);
                }
            }
            if def.placement == Placement::Minecart {
                let frame = minecart_frame(e, rel);
                drew |= draw_minecart_contents(scene, e, &frame, &mut scratch, &mut quads);
            }
            fill_lights(&quads, &mut lights, light);
            if let Some((family, shift)) = holder_kind(e) {
                // A top-level part as posed for this frame.
                let posed = |name: &str| -> Option<(PartPose, [f32; 3])> {
                    let part = def.parts.iter().find(|p| p.name == name)?;
                    let mut pp = PartPose {
                        pivot: part.pivot,
                        rotation: part.rotation,
                        scale: part.scale,
                        visible: true,
                    };
                    pose(name, &mut pp);
                    Some((pp, pp.scale))
                };
                // The armour mesh copies the rotations of the body parts it covers.
                let armor_pose = |name: &str, p: &mut PartPose| {
                    let rest = def.parts.iter().find(|p| p.name == name);
                    if let (Some((pp, _)), Some(rest)) = (posed(name), rest) {
                        p.rotation = pp.rotation;
                        for a in 0..3 {
                            p.pivot[a] += pp.pivot[a] - rest.pivot[a];
                        }
                    }
                };
                for c in carried(e) {
                    match c {
                        Carried::Armor(stack) => {
                            let Some((slot, layers)) = bakery.armor_layers(&stack) else {
                                continue;
                            };
                            if layers.is_empty() {
                                bump(&mut stats.items_skipped, short(&stack.id));
                                log::debug!("{id}: {} has no humanoid equipment layer", stack.id);
                                continue;
                            }
                            bakery.emit_armor(
                                scene,
                                family,
                                slot,
                                &layers,
                                &root,
                                &armor_pose,
                                &mut quads,
                            );
                            bump(&mut stats.items_rendered, short(&stack.id));
                            drew = true;
                        }
                        Carried::Item(stack, ctx) if ctx == DisplayContext::Head => {
                            let Some((head, sc)) = posed("head") else {
                                continue;
                            };
                            // CustomHeadLayer.Transforms: a villager's head sits higher.
                            let (lift, skull_lift) = if id == "zombie_villager" {
                                (-0.117_187_5, -0.074_218_75)
                            } else {
                                (0.0, 0.0)
                            };
                            // A worn head goes over the body's own, a little larger.
                            if let Some(skull) = HeadItem::of(&stack, store) {
                                let m = root
                                    * part_matrix(&head, sc)
                                    * Mat4::from_translation(Vec3::new(0.0, skull_lift, 0.0))
                                    * Mat4::from_scale(Vec3::new(1.1875, -1.1875, -1.1875))
                                    * Mat4::from_translation(Vec3::new(-0.5, 0.0, -0.5));
                                skull.emit(scene, &m, &mut quads);
                                bump(&mut stats.items_rendered, short(&stack.id));
                                drew = true;
                                continue;
                            }
                            // CustomHeadLayer.translateToHead, on the posed head.
                            let m = root
                                * part_matrix(&head, sc)
                                * Mat4::from_translation(Vec3::new(0.0, -0.25 + lift, 0.0))
                                * Mat4::from_rotation_y(std::f32::consts::PI)
                                * Mat4::from_scale(Vec3::new(0.625, -0.625, -0.625));
                            drew |= draw_item(
                                bakery, scene, &mut stats, &id, &stack, ctx, &m, &mut quads,
                            );
                        }
                        Carried::Item(stack, ctx) => {
                            // ItemInHandLayer: translateToHand, then rotX(-90) rotY(180)
                            // translate(±1/16, 0.125, -0.625).
                            let right = ctx == DisplayContext::ThirdPersonRightHand;
                            let (arm, side) = if right {
                                ("right_arm", 1.0)
                            } else {
                                ("left_arm", -1.0)
                            };
                            let Some((mut pp, sc)) = posed(arm) else {
                                continue;
                            };
                            pp.pivot[0] += side * shift;
                            let m = root
                                * part_matrix(&pp, sc)
                                * Mat4::from_rotation_x((-90f32).to_radians())
                                * Mat4::from_rotation_y(std::f32::consts::PI)
                                * Mat4::from_translation(Vec3::new(side / 16.0, 0.125, -0.625));
                            let main = right != posture::left_handed(e);
                            let m = if main {
                                m * posture::stab_item(e, &stack)
                            } else {
                                m
                            };
                            drew |= draw_item(
                                bakery, scene, &mut stats, &id, &stack, ctx, &m, &mut quads,
                            );
                        }
                    }
                }
                fill_lights(&quads, &mut lights, light);
            }
            if drew {
                bump(&mut stats.rendered, &id);
            }
            continue;
        }

        if invisible && !matches!(id.as_str(), "item_frame" | "glow_item_frame") {
            continue;
        }
        let mut light_pos = rel + Vec3::new(0.0, 0.5, 0.0);
        if id == "block_display" {
            let Some(state) = nbt::get(&e.nbt, "block_state")
                .and_then(nbt::compound)
                .and_then(block_state_from_nbt)
            else {
                continue;
            };
            let m = Mat4::from_translation(rel) * display_transform(e, opts.view);
            let first = quads.len();
            push_block_model(scene, &state, &m, rel, &mut scratch, &mut quads);
            // HQ mode: a displayed block that emits shines as the placed one does.
            let emittance = crate::assets::blockinfo::emittance(&state);
            if emittance > 0.0 && quads.len() > first {
                for q in &mut quads[first..] {
                    q.emittance = emittance;
                }
                emitters.push(base + first..base + quads.len());
            }
            // DisplayRenderer: the light of the cell its own position is in, not of
            // where its transformation moves the block, or its stated brightness.
            let mut l = light_at(rel);
            l.fixed = stated_brightness(e);
            bump(&mut stats.rendered, &id);
            fill_lights(&quads, &mut lights, l);
            continue;
        } else if let Some(state) = item_frame_state(e) {
            // ItemFrameRenderer: from the entity, 0.46875 out along the facing to the
            // block centre, then turned so the frame's back (+z) is on the wall.
            let f = hanging_facing(e);
            let (xr, yr) = if f.y.abs() > 0.5 {
                (-90.0 * f.y.signum(), 180.0)
            } else {
                (0.0, 180.0 - (-f.x).atan2(f.z).to_degrees())
            };
            let frame = Mat4::from_translation(rel + f * 0.46875)
                * Mat4::from_rotation_x(f32::to_radians(xr))
                * Mat4::from_rotation_y(f32::to_radians(yr));
            light_pos = rel + f * 0.5;
            let mut drew = false;
            if !invisible {
                let m = frame * Mat4::from_translation(Vec3::splat(-0.5));
                push_block_model(scene, &state, &m, rel, &mut scratch, &mut quads);
                drew = true;
            }
            fill_lights(&quads, &mut lights, light_at(light_pos));
            if let Some(Carried::Item(stack, ctx)) = carried(e).into_iter().next() {
                // The item lies on the frame's face, turned by `ItemRotation` in
                // eighths, at half size, in the `fixed` context. A filled map's
                // picture needs the save's map data, which is not read: the map is
                // drawn as its item, as vanilla draws a map whose data is missing.
                let depth = if invisible { 0.5 } else { 0.4375 };
                let turns = e.num_field("ItemRotation").unwrap_or(0.0) as f32;
                let m = frame
                    * Mat4::from_translation(Vec3::new(0.0, 0.0, depth))
                    * Mat4::from_rotation_z((turns * 45.0).to_radians())
                    * Mat4::from_scale(Vec3::splat(0.5));
                drew |= draw_item(bakery, scene, &mut stats, &id, &stack, ctx, &m, &mut quads);
                // A glow frame's item is drawn at full brightness.
                let mut l = light_at(light_pos);
                l.full_bright = id == "glow_item_frame";
                fill_lights(&quads, &mut lights, l);
            }
            if drew {
                bump(&mut stats.rendered, &id);
            }
        } else if id == "painting" {
            let Some(var) = painting_variant(e) else {
                continue;
            };
            let sprite = scene.atlas.sprite(&var);
            let back = scene.atlas.sprite("minecraft:painting/back");
            let f = hanging_facing(e);
            let up = Vec3::Y;
            let right = (-f).cross(up).normalize();
            let (w, h) = (sprite.w as f32 / 16.0, sprite.h as f32 / 16.0);
            let c = rel;
            let front = flat_quad(
                c - right * (w / 2.0) + up * (h / 2.0) + f / 32.0,
                right * w,
                -up * h,
                &sprite,
            );
            let backq = flat_quad(
                c + right * (w / 2.0) + up * (h / 2.0) - f / 32.0,
                -right * w,
                -up * h,
                &back,
            );
            quads.push(front);
            quads.push(backq);
            light_pos = c + f * 0.5;
            bump(&mut stats.rendered, &id);
        } else if opts.unknown_entities_as_boxes {
            let [w, h] = fallback_hitbox(&id);
            let hsh = pos_hash(id.len() as i32, id.bytes().map(|b| b as i32).sum(), 7, 3);
            let tint = [
                96 + (hsh & 0x7F) as u8,
                96 + ((hsh >> 8) & 0x7F) as u8,
                96 + ((hsh >> 16) & 0x7F) as u8,
                255,
            ];
            let m = Mat4::from_translation(rel - Vec3::new(w / 2.0, 0.0, w / 2.0))
                * Mat4::from_scale(Vec3::new(w, h, w));
            box_quads(&m, &scene.atlas.sprite(WHITE_TEXTURE), tint, &mut quads);
            light_pos = rel + Vec3::new(0.0, h * 0.5, 0.0);
            bump(&mut stats.fallback_boxes, &id);
        } else {
            bump(&mut stats.skipped, &id);
        }
        fill_lights(&quads, &mut lights, light_at(light_pos));
    }
    if !stats.fallback_boxes.is_empty() {
        log::info!(
            "entities without a model (drawn as hitbox boxes): {:?}",
            stats.fallback_boxes
        );
    }
    if !stats.skipped.is_empty() {
        log::info!("entities skipped: {:?}", stats.skipped);
    }
    if !stats.items_skipped.is_empty() {
        log::info!("items not drawn: {:?}", stats.items_skipped);
    }
    log::info!(
        "entities rendered: {:?}; items rendered: {:?}",
        stats.rendered,
        stats.items_rendered
    );
    scene.entity_quads.extend(quads);
    scene.entity_quad_light.extend(lights);
    scene.entity_emitters.extend(emitters);
    scene.entity_stats = stats;
}

/// An entity's equipment: `equipment` (1.21.5+), or the older `HandItems`
/// (main, off) and `ArmorItems` (feet, legs, chest, head).
#[derive(Default, Debug, Clone)]
pub struct Equipment {
    /// Main hand.
    pub mainhand: Option<ItemStack>,
    /// Off hand.
    pub offhand: Option<ItemStack>,
    /// Head slot (helmet, or any item worn on the head).
    pub head: Option<ItemStack>,
    /// Chest slot.
    pub chest: Option<ItemStack>,
    /// Legs slot.
    pub legs: Option<ItemStack>,
    /// Feet slot.
    pub feet: Option<ItemStack>,
}

/// Reads an entity's equipment from its NBT: the `equipment` compound when present, else
/// `HandItems` and `ArmorItems`. An empty slot is `None`.
pub fn equipment(e: &Entity) -> Equipment {
    let slot = |k: &str| nbt::get(&e.nbt, &format!("equipment.{k}")).and_then(ItemStack::from_nbt);
    let list = |k: &str, i: usize| match nbt::get(&e.nbt, k) {
        Some(fastnbt::Value::List(l)) => l.get(i).and_then(ItemStack::from_nbt),
        _ => None,
    };
    Equipment {
        mainhand: slot("mainhand").or_else(|| list("HandItems", 0)),
        offhand: slot("offhand").or_else(|| list("HandItems", 1)),
        feet: slot("feet").or_else(|| list("ArmorItems", 0)),
        legs: slot("legs").or_else(|| list("ArmorItems", 1)),
        chest: slot("chest").or_else(|| list("ArmorItems", 2)),
        head: slot("head").or_else(|| list("ArmorItems", 3)),
    }
}

/// Entities whose renderer has the armour, held-item and head-item layers: the
/// armour mesh family they wear, and the x shift (pixels, outward) their
/// `translateToHand` gives an arm (`SkeletonModel` moves it by one).
///
/// A slim skin's arm is a pixel narrower, and `PlayerModel.translateToHand` moves the
/// hand half a pixel for it.
fn holder_kind(e: &Entity) -> Option<(&'static str, f32)> {
    Some(match e.short_id() {
        "mannequin" | "player" if is_slim(e) => ("humanoid_armor", 0.5),
        "armor_stand" => ("armor_stand_armor", 0.0),
        "mannequin" | "player" | "zombie" | "husk" | "drowned" | "giant" | "zombie_villager"
        | "zombified_piglin" | "piglin" | "piglin_brute" => ("humanoid_armor", 0.0),
        "skeleton" | "stray" | "wither_skeleton" | "bogged" => ("humanoid_armor", 1.0),
        _ => return None,
    })
}

/// A stack an entity carries, with how it is drawn.
#[derive(Clone, Debug)]
pub enum Carried {
    /// Drawn through its item model in a display context.
    Item(ItemStack, DisplayContext),
    /// Worn: drawn through its equipment asset on the armour mesh.
    Armor(ItemStack),
}

/// Every stack an entity draws.
pub fn carried(e: &Entity) -> Vec<Carried> {
    let id = e.short_id();
    let mut out = Vec::new();
    match id {
        "item" => {
            if let Some(s) = nbt::get(&e.nbt, "Item").and_then(ItemStack::from_nbt) {
                out.push(Carried::Item(s, DisplayContext::Ground));
            }
        }
        "item_display" => {
            if let Some(s) = nbt::get(&e.nbt, "item").and_then(ItemStack::from_nbt) {
                out.push(Carried::Item(s, item_display_context(e)));
            }
        }
        "item_frame" | "glow_item_frame" => {
            if let Some(s) = nbt::get(&e.nbt, "Item").and_then(ItemStack::from_nbt) {
                out.push(Carried::Item(s, DisplayContext::Fixed));
            }
        }
        // FireworkRocketEntity: its `FireworksItem`, a plain rocket without one.
        "firework_rocket" => {
            let s = nbt::get(&e.nbt, "FireworksItem")
                .and_then(ItemStack::from_nbt)
                .unwrap_or_else(|| ItemStack {
                    id: "minecraft:firework_rocket".into(),
                    count: 1,
                    components: Default::default(),
                    in_use: None,
                });
            out.push(Carried::Item(s, DisplayContext::Ground));
        }
        _ if holder_kind(e).is_some() => {
            let mut eq = equipment(e);
            posture::mark_in_use(e, &mut eq);
            let (right, left) = if posture::left_handed(e) {
                (eq.offhand, eq.mainhand)
            } else {
                (eq.mainhand, eq.offhand)
            };
            if let Some(s) = right {
                out.push(Carried::Item(s, DisplayContext::ThirdPersonRightHand));
            }
            if let Some(s) = left {
                out.push(Carried::Item(s, DisplayContext::ThirdPersonLeftHand));
            }
            if let Some(s) = eq.head {
                if super::items::armor_of(&s).is_some() {
                    out.push(Carried::Armor(s));
                } else {
                    out.push(Carried::Item(s, DisplayContext::Head));
                }
            }
            // Only armour is drawn from the body slots, as in vanilla.
            for s in [eq.chest, eq.legs, eq.feet].into_iter().flatten() {
                if super::items::armor_of(&s).is_some() {
                    out.push(Carried::Armor(s));
                }
            }
        }
        _ => {}
    }
    out
}

fn item_display_context(e: &Entity) -> DisplayContext {
    e.str_field("item_display")
        .and_then(DisplayContext::parse)
        .unwrap_or(DisplayContext::None)
}

/// Registers the textures of every stack the entities carry.
pub fn register_item_textures(bakery: &mut ItemBakery, entities: &[Entity], ab: &mut AtlasBuilder) {
    for e in entities {
        for c in carried(e) {
            match c {
                Carried::Item(stack, ctx) => {
                    let p = bakery.prepare(&stack, ctx);
                    bakery.register_textures(&p, ab);
                }
                Carried::Armor(stack) => {
                    if let Some((_, layers)) = bakery.armor_layers(&stack) {
                        bakery.register_armor(&layers, ab);
                    }
                }
            }
        }
    }
}

fn bump(m: &mut BTreeMap<String, usize>, k: &str) {
    *m.entry(k.to_string()).or_default() += 1;
}

fn short(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

/// Resolves and draws one stack posed by `m`; counts it either way.
#[allow(clippy::too_many_arguments)]
fn draw_item(
    bakery: &mut ItemBakery,
    scene: &Scene,
    stats: &mut EntityStats,
    holder: &str,
    stack: &ItemStack,
    ctx: DisplayContext,
    m: &Mat4,
    out: &mut Vec<Quad>,
) -> bool {
    let p = bakery.prepare(stack, ctx);
    count_item(stats, holder, stack, &p);
    if p.drawn() {
        bakery.emit(scene, &p, ctx, m, out);
    }
    p.drawn()
}

fn count_item(stats: &mut EntityStats, holder: &str, stack: &ItemStack, p: &Prepared) {
    if p.drawn() {
        bump(&mut stats.items_rendered, short(&stack.id));
        if !p.undrawn.is_empty() {
            log::debug!("{holder}: part of {} not drawn: {}", stack.id, p.reason());
        }
    } else {
        bump(&mut stats.items_skipped, short(&stack.id));
        log::debug!("{holder}: {} not drawn: {}", stack.id, p.reason());
    }
}

/// A float in [0, 1) from a hash of `seed` and `k`.
fn unit(seed: u32, k: u32) -> f32 {
    (pos_hash(seed as i32, k as i32, 0x17, 0x5EED) >> 8) as f32 / (1u32 << 24) as f32
}

fn str_hash(s: &str) -> u32 {
    s.bytes().fold(0x811C_9DC5u32, |h, b| {
        (h ^ b as u32).wrapping_mul(0x0100_0193)
    })
}

/// A dropped item (`ItemEntityRenderer`): lifted so its model's lowest point
/// floats 1/16 above the entity, bobbing and spun by its phase, and drawn as a
/// cluster of up to five copies for a large stack. The phase vanilla draws at
/// random when the entity loads comes from its UUID here, and the clock is the
/// first frame after loading (age 0), so a frame is reproducible.
#[allow(clippy::too_many_arguments)]
fn draw_dropped(
    bakery: &mut ItemBakery,
    scene: &Scene,
    stats: &mut EntityStats,
    e: &Entity,
    stack: &ItemStack,
    rel: Vec3,
    out: &mut Vec<Quad>,
) -> bool {
    let p = bakery.prepare(stack, DisplayContext::Ground);
    count_item(stats, "item", stack, &p);
    if !p.drawn() {
        return false;
    }
    let mut probe = Vec::new();
    bakery.emit(
        scene,
        &p,
        DisplayContext::Ground,
        &Mat4::IDENTITY,
        &mut probe,
    );
    let Some((lo, hi)) = bounds(&probe) else {
        return false;
    };
    let uuid = match nbt::get(&e.nbt, "UUID") {
        Some(fastnbt::Value::IntArray(a)) => a.iter().fold(0u32, |h, &x| {
            pos_hash(h as i32, x, 0x55, 0x1D) ^ h.rotate_left(7)
        }),
        _ => str_hash(&format!("{:?}", e.pos)),
    };
    let phase = unit(uuid, 0) * std::f32::consts::TAU;
    let age = 0.0f32;
    let bob = (age / 10.0 + phase).sin() * 0.1 + 0.1;
    let lift = -lo.y + 0.0625;
    let spin = age / 20.0 + phase;
    let base =
        Mat4::from_translation(rel + Vec3::new(0.0, bob + lift, 0.0)) * Mat4::from_rotation_y(spin);
    let place = |m: &Mat4, out: &mut Vec<Quad>| {
        for q in &probe {
            let mut q = *q;
            transform_quad(&mut q, m);
            out.push(q);
        }
    };
    let n = rendered_amount(stack.count);
    let seed = str_hash(&stack.id);
    let jitter = |k: u32, axis: u32| (unit(seed, k * 3 + axis) * 2.0 - 1.0) * 0.15;
    let depth = hi.z - lo.z;
    if depth > 0.0625 {
        place(&base, out);
        for k in 1..n as u32 {
            let t = Vec3::new(jitter(k, 0), jitter(k, 1), jitter(k, 2));
            place(&(base * Mat4::from_translation(t)), out);
        }
    } else {
        let step = depth * 1.5;
        let mut m =
            base * Mat4::from_translation(Vec3::new(0.0, 0.0, -(step * (n - 1) as f32 / 2.0)));
        place(&m, out);
        m *= Mat4::from_translation(Vec3::new(0.0, 0.0, step));
        for k in 1..n as u32 {
            let t = Vec3::new(jitter(k, 0) * 0.5, jitter(k, 1) * 0.5, 0.0);
            place(&(m * Mat4::from_translation(t)), out);
            m *= Mat4::from_translation(Vec3::new(0.0, 0.0, step));
        }
    }
    true
}

/// An armour stand's part rotations in radians (`ArmorStand` `Pose`, with the
/// vanilla defaults for an absent part).
fn armor_stand_pose(e: &Entity) -> [(&'static str, [f32; 3]); 6] {
    let get = |key: &str, d: [f32; 3]| -> [f32; 3] {
        let deg = nbt::get(&e.nbt, &format!("Pose.{key}"))
            .and_then(nbt::as_f64_list)
            .filter(|v| v.len() == 3)
            .map(|v| [v[0] as f32, v[1] as f32, v[2] as f32])
            .unwrap_or(d);
        deg.map(f32::to_radians)
    };
    [
        ("head", get("Head", [0.0, 0.0, 0.0])),
        ("body", get("Body", [0.0, 0.0, 0.0])),
        ("left_arm", get("LeftArm", [-10.0, 0.0, -10.0])),
        ("right_arm", get("RightArm", [-15.0, 0.0, 10.0])),
        ("left_leg", get("LeftLeg", [-1.0, 0.0, -1.0])),
        ("right_leg", get("RightLeg", [1.0, 0.0, 1.0])),
    ]
}

fn fill_lights(quads: &[Quad], lights: &mut Vec<EntityLight>, light: EntityLight) {
    let n = quads.len() - lights.len();
    lights.extend(std::iter::repeat_n(light, n));
}

/// Where a body takes its light: its eyes (`Entity.getLightProbePosition`), at
/// `EntityDimensions`' default 0.85 of its height. A seated or half-buried body
/// has its feet inside a block, where there is no light.
fn eyes(feet: Vec3, tall: f32) -> Vec3 {
    feet + Vec3::new(0.0, tall * 0.85, 0.0)
}

fn light_at(p: Vec3) -> EntityLight {
    let p = p.floor();
    EntityLight::shaded([p.x as i32, p.y as i32, p.z as i32])
}

/// Whether an entity is a baby (`Age` below zero, or `IsBaby`).
fn is_baby(e: &Entity) -> bool {
    e.num_field("Age").unwrap_or(0.0) < 0.0 || e.flag("IsBaby")
}

/// Whether an avatar's skin is worn on the slim model (`profile.model`).
fn is_slim(e: &Entity) -> bool {
    posture::is_avatar(e.short_id()) && e.str_field("profile.model") == Some("slim")
}

/// A display's `brightness`: the sky and block light it is drawn at instead of its cell's.
fn stated_brightness(e: &Entity) -> Option<[u8; 2]> {
    let b = nbt::get(&e.nbt, "brightness").and_then(nbt::compound)?;
    let of = |k: &str| nbt::get_f64(b, k).unwrap_or(0.0).clamp(0.0, 15.0) as u8;
    Some([of("sky"), of("block")])
}

/// Where an entity's renderer puts its model's origin, scaled by `scale`.
fn placement_root(p: Placement, e: &Entity, rel: Vec3, scale: f32) -> Mat4 {
    let flip = Mat4::from_scale(Vec3::new(-1.0, -1.0, 1.0));
    match p {
        // LivingEntityRenderer: translate(pos) scale(`minecraft:scale`) rotY(180 - yaw),
        // the turn of a body that is not upright, scale(-1,-1,1) scale(s)
        // translate(0,-1.501,0).
        Placement::Living => {
            Mat4::from_translation(rel)
                * Mat4::from_scale(Vec3::splat(posture::body_scale(e)))
                * Mat4::from_rotation_y((180.0 - e.yaw).to_radians())
                * posture::body_turn(e)
                * flip
                * Mat4::from_scale(Vec3::splat(scale))
                * Mat4::from_translation(Vec3::new(0.0, -1.501, 0.0))
        }
        // AbstractBoatRenderer.submit, at rest (no hurt wobble, no bubble column):
        // translate(0,0.375,0) rotY(180 - yaw) scale(-1,-1,1) rotY(90).
        Placement::Boat => {
            Mat4::from_translation(rel + Vec3::new(0.0, 0.375, 0.0))
                * Mat4::from_rotation_y((180.0 - e.yaw).to_radians())
                * flip
                * Mat4::from_rotation_y(90f32.to_radians())
                * Mat4::from_scale(Vec3::splat(scale))
        }
        // AbstractMinecartRenderer.submit: the cart's frame, then scale(-1,-1,1).
        Placement::Minecart => minecart_frame(e, rel) * flip * Mat4::from_scale(Vec3::splat(scale)),
        // SquidRenderer.setupRotations with no body pitch or roll: translate(0,0.5,0)
        // rotY(180 - yaw) translate(0,-1.2,0) (0.25 and -0.6 for a baby).
        Placement::Squid => {
            let (up, down) = if is_baby(e) {
                (0.25, -0.6)
            } else {
                (0.5, -1.2)
            };
            Mat4::from_translation(rel + Vec3::new(0.0, up, 0.0))
                * Mat4::from_rotation_y((180.0 - e.yaw).to_radians())
                * Mat4::from_translation(Vec3::new(0.0, down, 0.0))
                * flip
                * Mat4::from_scale(Vec3::splat(scale))
                * Mat4::from_translation(Vec3::new(0.0, -1.501, 0.0))
        }
    }
}

/// `AbstractMinecartRenderer.oldRender` off a rail: translate(0,0.375,0)
/// rotY(180 - yaw) rotZ(-pitch). The few-thousandths offset vanilla seeds from the
/// entity id is left out; on a rail vanilla turns the cart along the rail, which a
/// cart's stored yaw and pitch already follow.
fn minecart_frame(e: &Entity, rel: Vec3) -> Mat4 {
    Mat4::from_translation(rel + Vec3::new(0.0, 0.375, 0.0))
        * Mat4::from_rotation_y((180.0 - e.yaw).to_radians())
        * Mat4::from_rotation_z((-e.pitch).to_radians())
}

/// The block a minecart carries and how high it sits (`DisplayState` and
/// `DisplayOffset`, else the kind's `getDefaultDisplayBlockState` and
/// `getDefaultDisplayOffset`, 1.21.11).
fn minecart_display(e: &Entity) -> Option<(BlockState, f32)> {
    let p = |name: &str, kv: &[(&str, &str)]| {
        kv.iter()
            .fold(BlockState::new(name), |s, (k, v)| s.with(k, v))
    };
    let (default, offset) = match e.short_id() {
        "chest_minecart" => (
            Some(p(
                "minecraft:chest",
                &[
                    ("facing", "north"),
                    ("type", "single"),
                    ("waterlogged", "false"),
                ],
            )),
            8,
        ),
        "furnace_minecart" => {
            let lit = e.num_field("Fuel").unwrap_or(0.0) > 0.0;
            (
                Some(p(
                    "minecraft:furnace",
                    &[
                        ("facing", "north"),
                        ("lit", if lit { "true" } else { "false" }),
                    ],
                )),
                6,
            )
        }
        "hopper_minecart" => (
            Some(p(
                "minecraft:hopper",
                &[("enabled", "true"), ("facing", "down")],
            )),
            1,
        ),
        "tnt_minecart" => (Some(p("minecraft:tnt", &[("unstable", "false")])), 6),
        "spawner_minecart" => (Some(p("minecraft:spawner", &[])), 6),
        "command_block_minecart" => (
            Some(p(
                "minecraft:command_block",
                &[("conditional", "false"), ("facing", "north")],
            )),
            6,
        ),
        _ => (None, 6),
    };
    let state = nbt::get(&e.nbt, "DisplayState")
        .and_then(nbt::compound)
        .and_then(block_state_from_nbt)
        .or(default)?;
    if state.name == "minecraft:air" {
        return None;
    }
    let offset = e.num_field("DisplayOffset").map_or(offset, |v| v as i32);
    Some((state, offset as f32))
}

/// The display block of a minecart, placed in the cart's frame as
/// `AbstractMinecartRenderer.submit` places it: scale(0.75)
/// translate(-0.5, (offset - 8) / 16, 0.5) rotY(90). A chest is drawn through the
/// chest model, as vanilla's block renderer draws it.
fn draw_minecart_contents(
    scene: &mut Scene,
    e: &Entity,
    frame: &Mat4,
    scratch: &mut Vec<u32>,
    quads: &mut Vec<Quad>,
) -> bool {
    let Some((state, offset)) = minecart_display(e) else {
        return false;
    };
    let m = *frame
        * Mat4::from_scale(Vec3::splat(0.75))
        * Mat4::from_translation(Vec3::new(-0.5, (offset - 8.0) / 16.0, 0.5))
        * Mat4::from_rotation_y(90f32.to_radians());
    let before = quads.len();
    if !super::block_entities::draw_chest(scene, &state, &m, quads) {
        let rel = m.transform_point3(Vec3::splat(0.5));
        push_block_model(scene, &state, &m, rel, scratch, quads);
    }
    quads.len() > before
}

/// A pose that owns what it reads from the entity.
type KindPose = Box<dyn Fn(&str, &mut PartPose)>;

/// The goggles' pitch while a happy ghast is not ridden: vanilla's literal, not π/4.
#[allow(clippy::approx_constant)]
const GOGGLES_UP: f32 = -0.7854;

/// The pose a kind's model takes from the entity's data, as its `setupAnim` sets it.
fn kind_pose(id: &str, e: &Entity) -> KindPose {
    match id {
        // HappyGhastModel.setupAnim: the body shrinks to 0.9375 under a harness.
        // HappyGhastHarnessModel.setupAnim: the goggles are down over the eyes while it
        // is ridden, pushed up otherwise.
        "happy_ghast" => {
            let harnessed = body_item(e).is_some();
            let ridden = matches!(nbt::get(&e.nbt, "Passengers"), Some(fastnbt::Value::List(l)) if !l.is_empty());
            Box::new(move |name: &str, p: &mut PartPose| match name {
                "body" if harnessed => p.scale = [0.9375; 3],
                "goggles" if ridden => {
                    p.rotation[0] = 0.0;
                    p.pivot[1] = 14.0;
                }
                "goggles" => {
                    p.rotation[0] = GOGGLES_UP;
                    p.pivot[1] = 9.0;
                }
                _ => {}
            })
        }
        _ => Box::new(rest_pose),
    }
}

/// The stack in an entity's body slot.
fn body_item(e: &Entity) -> Option<ItemStack> {
    slot_item(e, "body")
}

/// The stack in one of an entity's equipment slots (`equipment.<slot>`, or the older
/// `body_armor_item` and `SaddleItem`).
fn slot_item(e: &Entity, slot: &str) -> Option<ItemStack> {
    let older = match slot {
        "body" => "body_armor_item",
        "saddle" => "SaddleItem",
        _ => "",
    };
    nbt::get(&e.nbt, &format!("equipment.{slot}"))
        .or_else(|| nbt::get(&e.nbt, older))
        .and_then(ItemStack::from_nbt)
}

/// The sheep's wool colour (`ColorLerper.Type.SHEEP.getColor`): white is 0xE6E6E6,
/// any other dye its texture diffuse colour times 0.75. A `jeb_` sheep is drawn at
/// the first frame of its cycle, which is white.
fn sheep_wool_color(e: &Entity) -> (u32, bool) {
    let jeb = e
        .str_field("CustomName")
        .is_some_and(|n| n == "jeb_" || n.contains("\"text\":\"jeb_\""))
        || matches!(nbt::get(&e.nbt, "CustomName"), Some(fastnbt::Value::Compound(c)) if nbt::get_str(c, "text") == Some("jeb_"));
    let id = e.num_field("Color").unwrap_or(0.0) as usize;
    let name = DYES.get(id).copied().unwrap_or("white");
    if jeb || name == "white" {
        return (0xE6E6E6, jeb);
    }
    let c = super::block_entities::dye_diffuse_color(name).unwrap_or(0xF9FFFE);
    let f = |s: u32| ((((c >> s) & 0xFF) as f32 * 0.75).floor() as u32) << s;
    (f(16) | f(8) | f(0), false)
}

/// Dye colours by their id (`DyeColor`).
const DYES: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// What a villager wears (`VillagerProfessionLayer`), innermost first: its type's
/// clothes, then, on an adult with a profession, the profession's and its level's badge.
fn villager_clothes(dir: &str, e: &Entity) -> Vec<String> {
    let field = |k: &str, d: &str| -> (String, String) {
        let v = nbt::get_str(&e.nbt, &format!("VillagerData.{k}")).unwrap_or(d);
        let (ns, path) = crate::assets::source::split_loc(v);
        (ns.to_string(), path.to_string())
    };
    let (ns, ty) = field("type", "plains");
    let mut out = vec![format!("{ns}:{dir}/type/{ty}")];
    let (ns, trade) = field("profession", "none");
    if trade != "none" && !is_baby(e) {
        out.push(format!("{ns}:{dir}/profession/{trade}"));
        if trade != "nitwit" {
            let level = e.num_field("VillagerData.level").unwrap_or(1.0) as usize;
            let badge = ["stone", "iron", "gold", "emerald", "diamond"][level.clamp(1, 5) - 1];
            out.push(format!("minecraft:{dir}/profession_level/{badge}"));
        }
    }
    out
}

/// Whether the clothes of a villager's type are drawn without their head, because the
/// profession brings a hat: the `hat` of each texture's `villager` metadata.
fn villager_hides_type_head(clothes: &[String], store: &ResourceStore) -> bool {
    let hat = |loc: &str| -> String {
        store
            .resolve("textures", loc, "png.mcmeta")
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(b).ok())
            .and_then(|v| v.pointer("/villager/hat")?.as_str().map(String::from))
            .unwrap_or_else(|| "none".into())
    };
    let Some(trade) = clothes.get(1) else {
        return false;
    };
    match hat(trade).as_str() {
        "none" => false,
        "partial" => hat(&clothes[0]) == "full",
        _ => true,
    }
}

/// What one layer draws for an entity: each texture with its tint, and whether it is
/// drawn at full brightness.
fn layer_draws(layer: &LayerDef, e: &Entity, store: &ResourceStore) -> Vec<(String, u32, bool)> {
    match layer.kind {
        LayerKind::SheepWool => {
            if e.flag("Sheared") {
                return Vec::new();
            }
            vec![(norm_loc(&layer.texture), sheep_wool_color(e).0, false)]
        }
        LayerKind::SheepUndercoat => {
            let (color, jeb) = sheep_wool_color(e);
            let white = e.num_field("Color").unwrap_or(0.0) == 0.0;
            if white && !jeb {
                return Vec::new();
            }
            vec![(norm_loc(&layer.texture), color, false)]
        }
        LayerKind::Villager => villager_clothes(&layer.texture, e)
            .into_iter()
            .map(|t| (t, 0xFFFFFF, false))
            .collect(),
        LayerKind::Overlay => vec![(norm_loc(&layer.texture), 0xFFFFFF, false)],
        LayerKind::Eyes | LayerKind::Emissive => vec![(norm_loc(&layer.texture), 0xFFFFFF, true)],
        LayerKind::Equipment => {
            let slot = layer.slot.as_deref().unwrap_or("body");
            let (Some(stack), Some(ty)) = (slot_item(e, slot), &layer.equipment) else {
                return Vec::new();
            };
            let asset = stack
                .component("equippable")
                .and_then(nbt::compound)
                .and_then(|c| nbt::get_str(c, "asset_id"))
                .map(norm_loc)
                .unwrap_or_else(|| stack.id.clone());
            super::items::equipment_layers(store, &asset, ty, &stack)
                .into_iter()
                .map(|l| (l.texture, l.dye.unwrap_or(0xFFFFFF), false))
                .collect()
        }
    }
}

/// Draws a model's layers over its body. Each layer sits a hair outside the one
/// before it, so where their faces meet it is drawn over them as vanilla's draw
/// order draws it.
fn draw_layers(
    scene: &Scene,
    def: &ModelDef,
    e: &Entity,
    store: &ResourceStore,
    root: &Mat4,
    pose: PoseFn,
    out: &mut Vec<Quad>,
) {
    let mut drawn = 0;
    for layer in &def.layers {
        let draws = layer_draws(layer, e, store);
        let headless = layer.kind == LayerKind::Villager && {
            let clothes: Vec<String> = draws.iter().map(|d| d.0.clone()).collect();
            villager_hides_type_head(&clothes, store)
        };
        for (i, (tex, tint, bright)) in draws.into_iter().enumerate() {
            drawn += 1;
            let sprite = scene.atlas.sprite(&tex);
            let size = layer.texture_size.unwrap_or(def.texture_size);
            let before = out.len();
            for part in layer.parts.as_ref().unwrap_or(&def.parts) {
                if headless && i == 0 && part.name == "head" {
                    continue;
                }
                let mut p = part.clone();
                grow(&mut p, drawn as f32 * 0.01);
                part_quads(&p, root, &sprite, size, pose, out);
            }
            for q in &mut out[before..] {
                q.tint = [(tint >> 16) as u8, (tint >> 8) as u8, tint as u8, 255];
                if bright {
                    q.emission = 1.0;
                }
                if layer.kind == LayerKind::Emissive {
                    q.alpha = Alpha::Translucent;
                }
            }
        }
    }
}

fn grow(p: &mut PartDef, by: f32) {
    for c in &mut p.cubes {
        c.inflate += by;
    }
    for ch in &mut p.children {
        grow(ch, by);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_models_parse() {
        let m = EntityModels::load_builtin();
        assert_eq!(m.format, 1);
        for id in [
            "minecraft:pig",
            "minecraft:zombie",
            "minecraft:player",
            "minecraft:mannequin",
            "minecraft:armor_stand",
        ] {
            assert!(m.models.contains_key(id), "{id}");
        }
    }

    /// Someone seated on a stair in cell 4 has a position a little under that cell,
    /// so the middle of the body is still inside the stair.
    #[test]
    fn a_seated_body_takes_its_light_at_its_eyes() {
        let feet = Vec3::new(0.5, 4.0 - 0.17, 0.5);
        assert_eq!(light_at(feet + Vec3::new(0.0, 0.9, 0.0)).pos, [0, 4, 0]);
        assert_eq!(light_at(eyes(feet, 1.8)).pos, [0, 5, 0]);
        // Standing on open floor, the eyes are in the upper cell of the two.
        assert_eq!(light_at(eyes(Vec3::new(0.5, 4.0, 0.5), 1.8)).pos, [0, 5, 0]);
    }

    #[test]
    fn a_villagers_hat_hides_the_head_of_its_type() {
        let data = |ty: &str, trade: &str, level: i32| {
            let s = |v: &str| fastnbt::Value::String(v.into());
            fastnbt::Value::Compound(
                [
                    ("type".to_string(), s(ty)),
                    ("profession".to_string(), s(trade)),
                    ("level".to_string(), fastnbt::Value::Int(level)),
                ]
                .into(),
            )
        };
        let wears = |ty: &str, trade: &str, level: i32| {
            let e = entity(
                "villager",
                0.0,
                vec![("VillagerData", data(ty, trade, level))],
            );
            villager_clothes("entity/villager", &e)
        };
        let at = |s: &str| format!("minecraft:entity/villager/{s}");
        assert_eq!(wears("plains", "none", 3), [at("type/plains")]);
        assert_eq!(
            wears("snow", "nitwit", 3),
            [at("type/snow"), at("profession/nitwit")]
        );
        assert_eq!(
            wears("snow", "farmer", 9),
            [
                at("type/snow"),
                at("profession/farmer"),
                at("profession_level/diamond")
            ]
        );
        let mut store = ResourceStore::default();
        for (name, hat) in [
            ("type/snow", "full"),
            ("profession/farmer", "full"),
            ("profession/butcher", "partial"),
        ] {
            store.insert(
                &format!("assets/minecraft/textures/entity/villager/{name}.png.mcmeta"),
                format!(r#"{{"villager":{{"hat":"{hat}"}}}}"#).into_bytes(),
            );
        }
        let hides = |ty: &str, trade: &str| villager_hides_type_head(&wears(ty, trade, 1), &store);
        assert!(hides("plains", "farmer"));
        assert!(hides("snow", "butcher"));
        assert!(!hides("plains", "butcher"));
        assert!(!hides("snow", "mason"));
        assert!(!hides("snow", "none"));
    }

    fn entity(id: &str, yaw: f32, nbt: Vec<(&str, fastnbt::Value)>) -> Entity {
        Entity {
            id: format!("minecraft:{id}"),
            pos: [0.0; 3],
            yaw,
            pitch: 0.0,
            posture: Default::default(),
            nbt: nbt.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
        }
    }

    fn sprite() -> crate::assets::atlas::Sprite {
        crate::assets::atlas::Sprite {
            x: 0,
            y: 0,
            w: 128,
            h: 128,
            transparent: false,
            translucent: false,
        }
    }

    /// The bounds of an entity's body as the entity pass places and poses it.
    fn body_bounds(e: &Entity) -> (Vec3, Vec3) {
        part_bounds(e, None)
    }

    /// The bounds of one top-level part, or of the whole body.
    fn part_bounds(e: &Entity, only: Option<&str>) -> (Vec3, Vec3) {
        let models = EntityModels::load_builtin();
        let (def, scale) = models.of(e).expect("a model");
        let root = placement_root(def.placement, e, Vec3::ZERO, scale);
        let (kind, stance) = (kind_pose(e.short_id(), e), Stance::of(e));
        let pose = |n: &str, p: &mut PartPose| {
            kind(n, p);
            stance.pose(n, p);
        };
        let mut out = Vec::new();
        for p in def
            .parts
            .iter()
            .filter(|p| only.is_none_or(|n| n == p.name))
        {
            part_quads(p, &root, &sprite(), def.texture_size, &pose, &mut out);
        }
        super::super::items::bounds(&out).expect("the body has quads")
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.02
    }

    #[test]
    fn a_slim_skin_narrows_the_arms_alone() {
        let profile = |model: &str| {
            fastnbt::Value::Compound(
                [("model".to_string(), fastnbt::Value::String(model.into()))].into(),
            )
        };
        for id in ["player", "mannequin"] {
            let wide = entity(id, 0.0, vec![("profile", profile("wide"))]);
            let slim = entity(id, 0.0, vec![("profile", profile("slim"))]);
            let span = |e: &Entity, part: &str| {
                let (lo, hi) = part_bounds(e, Some(part));
                hi.x - lo.x
            };
            // One pixel of the 0.9375-scaled model.
            for arm in ["left_arm", "right_arm"] {
                let d = span(&wide, arm) - span(&slim, arm);
                assert!((d - 0.9375 / 16.0).abs() < 1e-3, "{id} {arm}: {d}");
            }
            assert_eq!(span(&wide, "body"), span(&slim, "body"));
            assert_eq!(holder_kind(&slim).unwrap().1, 0.5);
        }
    }

    #[test]
    fn a_scaled_body_grows_from_its_feet() {
        let scale = fastnbt::Value::Compound(
            [
                ("id".to_string(), fastnbt::Value::String("scale".into())),
                ("base".to_string(), fastnbt::Value::Double(2.0)),
            ]
            .into(),
        );
        let big = entity(
            "zombie",
            0.0,
            vec![("attributes", fastnbt::Value::List(vec![scale]))],
        );
        let (_, hi) = body_bounds(&entity("zombie", 0.0, vec![]));
        let (lo2, hi2) = body_bounds(&big);
        assert!(near(lo2.y, 0.0) && near(hi2.y, hi.y * 2.0), "{lo2} {hi2}");
    }

    #[test]
    fn a_kinds_parts_can_be_named() {
        let m = EntityModels::load_builtin();
        let names = m.part_names("player").unwrap();
        assert!(names.contains(&"right_arm") && names.contains(&"right_sleeve"));
        assert_eq!(m.part_names("minecraft:player"), m.part_names("player"));
        assert!(m.part_names("no_such_kind").is_none());
    }

    #[test]
    fn the_happy_ghast_is_a_four_block_cube_and_its_ghastling_one_block() {
        // HappyGhastModel: a 16-pixel body scaled by 4 (0.95 for the ghastling,
        // BABY_TRANSFORMER's 0.2375), its top at its height; the tentacles hang below
        // its feet and lean back.
        let (lo, hi) = body_bounds(&entity("happy_ghast", 0.0, vec![]));
        assert!(near(hi.x - lo.x, 4.0) && near(hi.y, 4.0), "{lo} {hi}");
        assert!(lo.y < -1.0 && lo.z < -2.0 && near(hi.z, 2.0), "{lo} {hi}");
        let baby = entity(
            "happy_ghast",
            0.0,
            vec![("Age", fastnbt::Value::Int(-24000))],
        );
        let (lo, hi) = body_bounds(&baby);
        assert!(near(hi.x - lo.x, 0.95) && near(hi.y, 0.95), "{lo} {hi}");
        // A harness squeezes the body to 0.9375 about its centre.
        let harness = entity(
            "happy_ghast",
            0.0,
            vec![(
                "equipment",
                fastnbt::Value::Compound(
                    [(
                        "body".to_string(),
                        fastnbt::Value::Compound(
                            [(
                                "id".to_string(),
                                fastnbt::Value::String("minecraft:red_harness".into()),
                            )]
                            .into(),
                        ),
                    )]
                    .into(),
                ),
            )],
        );
        let (lo, hi) = body_bounds(&harness);
        assert!(near(hi.x - lo.x, 3.75), "{lo} {hi}");
    }

    #[test]
    fn a_boat_lies_along_its_heading_and_a_minecart_across_it() {
        for (id, along) in [
            ("oak_boat", true),
            ("bamboo_raft", true),
            ("minecart", false),
        ] {
            // The hull: the floor of a boat or a cart, without the paddles.
            let (lo, hi) = part_bounds(&entity(id, 0.0, vec![]), Some("bottom"));
            let (lo90, hi90) = part_bounds(&entity(id, 90.0, vec![]), Some("bottom"));
            // A boat faces its yaw: south (+z) at 0, west (-x) at 90. A minecart's
            // yaw is the rail's direction measured from +x (`oldRender`).
            assert_eq!(hi.z - lo.z > hi.x - lo.x, along, "{id} at 0: {lo} {hi}");
            assert_eq!(
                hi90.x - lo90.x > hi90.z - lo90.z,
                along,
                "{id} at 90: {lo90} {hi90}"
            );
            assert!(lo.y > -0.2 && lo.y < 0.3, "{id} floor at {}", lo.y);
        }
    }

    #[test]
    fn shared_parts_resolve_and_every_layer_draws_something() {
        let m = EntityModels::load_builtin();
        for (id, d) in &m.models {
            assert!(!d.parts.is_empty(), "{id} has no parts");
            for l in d
                .layers
                .iter()
                .chain(d.baby.iter().flat_map(|b| b.layers.iter()))
            {
                assert!(
                    l.parts.as_ref().is_none_or(|p| !p.is_empty()),
                    "{id}: a layer with empty parts"
                );
                assert_eq!(
                    l.kind == LayerKind::Equipment,
                    l.equipment.is_some(),
                    "{id}"
                );
                assert_eq!(l.texture.is_empty(), l.kind == LayerKind::Equipment, "{id}");
            }
        }
        assert_eq!(
            m.models["minecraft:pale_oak_chest_boat"].parts.len(),
            m.models["minecraft:oak_chest_boat"].parts.len()
        );
    }

    #[test]
    fn sheep_layers_follow_colour_and_shearing() {
        let models = EntityModels::load_builtin();
        let sheep = &models.models["minecraft:sheep"];
        let kinds: Vec<LayerKind> = sheep.layers.iter().map(|l| l.kind).collect();
        assert_eq!(kinds, [LayerKind::SheepUndercoat, LayerKind::SheepWool]);
        let store = ResourceStore::default();
        let draws = |e: &Entity| -> Vec<Vec<u32>> {
            sheep
                .layers
                .iter()
                .map(|l| layer_draws(l, e, &store).iter().map(|d| d.1).collect())
                .collect()
        };
        // White: the fleece at 0xE6E6E6 and no undercoat.
        assert_eq!(
            draws(&entity("sheep", 0.0, vec![])),
            [vec![], vec![0xE6E6E6]]
        );
        // Red (14): 0xB02E26 at three quarters, under and over.
        let red = 0x84_22_1C;
        let e = entity("sheep", 0.0, vec![("Color", fastnbt::Value::Byte(14))]);
        assert_eq!(draws(&e), [vec![red], vec![red]]);
        // Sheared: the undercoat only.
        let e = entity(
            "sheep",
            0.0,
            vec![
                ("Color", fastnbt::Value::Byte(14)),
                ("Sheared", fastnbt::Value::Byte(1)),
            ],
        );
        assert_eq!(draws(&e), [vec![red], vec![]]);
    }

    #[test]
    fn cube_faces_point_outward_and_cover_box() {
        let sprite = crate::assets::atlas::Sprite {
            x: 0,
            y: 0,
            w: 64,
            h: 64,
            transparent: false,
            translucent: false,
        };
        let c = CubeDef {
            uv: [0.0, 0.0],
            origin: [-4.0, -8.0, -4.0],
            size: [8.0, 8.0, 8.0],
            inflate: 0.0,
            mirror: false,
            faces: None,
        };
        for mirror in [false, true] {
            let mut out = Vec::new();
            cube_quads(
                &CubeDef {
                    mirror,
                    ..c.clone()
                },
                &Mat4::IDENTITY,
                &sprite,
                [64.0, 64.0],
                &mut out,
            );
            assert_eq!(out.len(), 6);
            let center = Vec3::new(0.0, -4.0, 0.0);
            for q in &out {
                let qc = q.p0 + (q.eu + q.ev) * 0.5;
                assert!(q.normal().dot(qc - center) > 0.0);
                assert!((q.eu.length() - 8.0).abs() < 1e-4 && (q.ev.length() - 8.0).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn pig_faces_south_at_yaw_zero() {
        // The pig's snout (most negative model z) must end up at +Z for yaw 0.
        let m = EntityModels::load_builtin();
        let pig = &m.models["minecraft:pig"];
        let sprite = crate::assets::atlas::Sprite {
            x: 0,
            y: 0,
            w: 64,
            h: 64,
            transparent: false,
            translucent: false,
        };
        let root = Mat4::from_rotation_y(180f32.to_radians())
            * Mat4::from_scale(Vec3::new(-1.0, -1.0, 1.0))
            * Mat4::from_translation(Vec3::new(0.0, -1.501, 0.0));
        let mut out = Vec::new();
        let head = pig.parts.iter().find(|p| p.name == "head").unwrap();
        part_quads(head, &root, &sprite, pig.texture_size, &rest_pose, &mut out);
        let max_z = out
            .iter()
            .flat_map(|q| q.corners())
            .map(|c| c.z)
            .fold(f32::MIN, f32::max);
        assert!(max_z > 0.5, "snout at {max_z}");
        // Feet on the ground: every leg reaches y ~ 0.
        let mut all = Vec::new();
        for p in &pig.parts {
            part_quads(p, &root, &sprite, pig.texture_size, &rest_pose, &mut all);
        }
        let min_y = all
            .iter()
            .flat_map(|q| q.corners())
            .map(|c| c.y)
            .fold(f32::MAX, f32::min);
        assert!(min_y.abs() < 0.01, "min y {min_y}");
    }
}
