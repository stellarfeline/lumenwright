//! How a body holds itself: what the 1.21.11 client's `setupAnim` writes into the parts
//! of a humanoid or four-legged model from the entity's state, and the joints a caller
//! sets by name over it.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::{Mat4, Quat, Vec3};

use super::{Equipment, PartPose, equipment};
use crate::assets::items::ItemStack;
use crate::world::Entity;
use crate::world::nbt;

/// One part's change of pose: the rotation that replaces the model's, and what is added
/// to its pivot (model pixels).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Limb {
    rot: [f32; 3],
    shift: [f32; 3],
}

/// A humanoid's six parts as `HumanoidModel.setupAnim` leaves them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Humanoid {
    head: Limb,
    body: Limb,
    right_arm: Limb,
    left_arm: Limb,
    right_leg: Limb,
    left_leg: Limb,
}

/// `HumanoidModel.ArmPose`, those that are drawn here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArmPose {
    Empty,
    Item,
    Block,
    Bow,
    ThrowTrident,
    CrossbowCharge,
    CrossbowHold,
    Spear,
}

impl ArmPose {
    fn two_handed(self) -> bool {
        matches!(
            self,
            ArmPose::Bow | ArmPose::CrossbowCharge | ArmPose::CrossbowHold
        )
    }
    fn affects_offhand(self) -> bool {
        self.two_handed() || matches!(self, ArmPose::ThrowTrident | ArmPose::Spear)
    }
}

/// `Mth.inverseLerp` clamped to 0..1.
fn progress(v: f32, from: f32, to: f32) -> f32 {
    ((v - from) / (to - from)).clamp(0.0, 1.0)
}
/// `Ease.inQuad`.
fn in_quad(t: f32) -> f32 {
    t * t
}
/// `Ease.outQuart`.
fn out_quart(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(4)
}
/// `Ease.inOutSine`.
fn in_out_sine(t: f32) -> f32 {
    -((PI * t).cos() - 1.0) / 2.0
}
/// `Ease.inOutExpo`.
fn in_out_expo(t: f32) -> f32 {
    if t <= 0.0 {
        0.0
    } else if t >= 1.0 {
        1.0
    } else if t < 0.5 {
        2f32.powf(20.0 * t - 10.0) / 2.0
    } else {
        (2.0 - 2f32.powf(-20.0 * t + 10.0)) / 2.0
    }
}

/// Whether the body is drawn as an avatar (`AvatarRenderer`): a player or a mannequin.
pub(super) fn is_avatar(id: &str) -> bool {
    matches!(id, "player" | "mannequin")
}

/// Whether the kind's model is a `HumanoidModel` posed here.
fn is_humanoid(id: &str) -> bool {
    is_avatar(id) || is_zombie(id) || is_skeleton(id)
}

/// Kinds whose model holds its arms out (`AnimationUtils.animateZombieArms`).
fn is_zombie(id: &str) -> bool {
    matches!(
        id,
        "zombie" | "husk" | "drowned" | "giant" | "zombie_villager"
    )
}

fn is_skeleton(id: &str) -> bool {
    matches!(id, "skeleton" | "stray" | "wither_skeleton" | "bogged")
}

/// Kinds whose `setupAnim` turns the top-level `head` by the look (read class by class
/// in the 1.21.11 client).
fn turns_head(id: &str) -> bool {
    walks_on_four(id)
        || matches!(
            id,
            "cat"
                | "ocelot"
                | "llama"
                | "trader_llama"
                | "rabbit"
                | "chicken"
                | "creeper"
                | "spider"
                | "cave_spider"
                | "iron_golem"
                | "snow_golem"
                | "villager"
                | "wandering_trader"
                | "witch"
                | "vindicator"
                | "evoker"
                | "illusioner"
                | "pillager"
        )
}

/// Kinds that walk as `QuadrupedModel.setupAnim` does.
fn walks_on_four(id: &str) -> bool {
    matches!(
        id,
        "pig" | "cow" | "mooshroom" | "sheep" | "goat" | "polar_bear" | "panda"
    )
}

/// The body's stated pose (a mannequin's `pose`), `standing` when absent.
fn stated_pose(e: &Entity) -> &str {
    e.str_field("pose").unwrap_or("standing")
}

/// Whether the main hand is the left one: a mob's `LeftHanded`, a mannequin's `main_hand`.
pub(super) fn left_handed(e: &Entity) -> bool {
    e.flag("LeftHanded") || e.str_field("main_hand") == Some("left")
}

fn is_spear(s: &ItemStack) -> bool {
    s.id.ends_with("_spear")
}

/// The crossbow's `charged_projectiles` hold something.
fn charged(s: &ItemStack) -> bool {
    matches!(s.component("charged_projectiles"), Some(fastnbt::Value::List(l)) if !l.is_empty())
}

/// `AvatarRenderer.getArmPose` for one hand.
fn avatar_arm(e: &Entity, stack: Option<&ItemStack>, offhand: bool) -> ArmPose {
    let Some(s) = stack else {
        return ArmPose::Empty;
    };
    let id = s.id.strip_prefix("minecraft:").unwrap_or(&s.id);
    if e.posture.attack <= 0.0 && id == "crossbow" && charged(s) {
        return ArmPose::CrossbowHold;
    }
    if e.posture.using.is_some_and(|u| u.offhand == offhand) {
        match id {
            "shield" => return ArmPose::Block,
            "bow" => return ArmPose::Bow,
            "trident" => return ArmPose::ThrowTrident,
            "crossbow" => return ArmPose::CrossbowCharge,
            _ => {}
        }
    }
    if is_spear(s) {
        ArmPose::Spear
    } else {
        ArmPose::Item
    }
}

/// The arm poses of the main and the off hand.
fn arm_poses(id: &str, e: &Entity) -> (ArmPose, ArmPose) {
    let eq = equipment(e);
    let (main, off) = (eq.mainhand.as_ref(), eq.offhand.as_ref());
    if is_avatar(id) {
        let m = avatar_arm(e, main, false);
        let mut o = avatar_arm(e, off, true);
        if m.two_handed() {
            o = if off.is_none() {
                ArmPose::Empty
            } else {
                ArmPose::Item
            };
        }
        return (m, o);
    }
    // HumanoidMobRenderer.getArmPose, with the drowned's and the skeletons' own cases.
    let of = |s: Option<&ItemStack>| match s {
        Some(s) if is_spear(s) => ArmPose::Spear,
        _ => ArmPose::Empty,
    };
    let holds = |n: &str| main.is_some_and(|s| s.id == n);
    let m = if e.posture.aggressive && id == "drowned" && holds("minecraft:trident") {
        ArmPose::ThrowTrident
    } else if e.posture.aggressive && is_skeleton(id) && holds("minecraft:bow") {
        ArmPose::Bow
    } else {
        of(main)
    };
    (m, of(off))
}

/// Tells the stack in use how long it has been: an avatar's `using`, a drowned's raised
/// trident and a skeleton's drawn bow (their attack goals start the use; a bow is let go
/// at 20 ticks).
pub(super) fn mark_in_use(e: &Entity, eq: &mut Equipment) {
    if let Some(u) = e.posture.using {
        let hand = if u.offhand {
            &mut eq.offhand
        } else {
            &mut eq.mainhand
        };
        if let Some(s) = hand {
            s.in_use = Some(u.ticks);
        }
    } else if !is_avatar(e.short_id())
        && matches!(
            arm_poses(e.short_id(), e).0,
            ArmPose::ThrowTrident | ArmPose::Bow
        )
        && let Some(s) = &mut eq.mainhand
    {
        s.in_use = Some(20.0);
    }
}

/// The head's yaw against the body and its pitch, in radians.
fn look(e: &Entity) -> (f32, f32) {
    let yaw = e
        .posture
        .head_yaw
        .map_or(0.0, |h| (h - e.yaw + 180.0).rem_euclid(360.0) - 180.0);
    (yaw.to_radians(), e.pitch.to_radians())
}

impl Humanoid {
    fn arms(&mut self, right: bool) -> (&mut Limb, &mut Limb) {
        if right {
            (&mut self.right_arm, &mut self.left_arm)
        } else {
            (&mut self.left_arm, &mut self.right_arm)
        }
    }

    /// `HumanoidModel.poseRightArm` and `poseLeftArm`.
    fn pose_arm(&mut self, right: bool, pose: ArmPose, e: &Entity) {
        let [hx, hy, _] = self.head.rot;
        let side = if right { 1.0 } else { -1.0 };
        let gliding = matches!(stated_pose(e), "swimming" | "fall_flying");
        let (arm, other) = self.arms(right);
        match pose {
            ArmPose::Empty => arm.rot[1] = 0.0,
            ArmPose::Item => {
                arm.rot[0] = arm.rot[0] * 0.5 - PI / 10.0;
                arm.rot[1] = 0.0;
            }
            ArmPose::Block => {
                arm.rot[0] = arm.rot[0] * 0.5 - 0.942_477_9 + hx.clamp(-1.396_263_4, 0.436_332_32);
                arm.rot[1] = -30f32.to_radians() * side + hy.clamp(-PI / 6.0, PI / 6.0);
            }
            ArmPose::ThrowTrident => {
                arm.rot[0] = arm.rot[0] * 0.5 - PI;
                arm.rot[1] = 0.0;
            }
            ArmPose::Bow => {
                arm.rot[1] = -0.1 * side + hy;
                other.rot[1] = 0.1 * side + hy + 0.4 * side;
                arm.rot[0] = -FRAC_PI_2 + hx;
                other.rot[0] = -FRAC_PI_2 + hx;
            }
            // AnimationUtils.animateCrossbowHold.
            ArmPose::CrossbowHold => {
                arm.rot[1] = -0.3 * side + hy;
                other.rot[1] = 0.6 * side + hy;
                arm.rot[0] = -FRAC_PI_2 + hx + 0.1;
                other.rot[0] = -1.5 + hx;
            }
            // AnimationUtils.animateCrossbowCharge, 25 ticks to load.
            ArmPose::CrossbowCharge => {
                let t = e.posture.using.map_or(0.0, |u| u.ticks).clamp(0.0, 25.0) / 25.0;
                arm.rot[1] = -0.8 * side;
                arm.rot[0] = -0.970_796_35;
                other.rot[1] = (0.4 + (0.85 - 0.4) * t) * side;
                other.rot[0] = arm.rot[0] + (-FRAC_PI_2 - arm.rot[0]) * t;
            }
            // SpearAnimations.thirdPersonHandUse, carried.
            ArmPose::Spear => {
                let mut x = -FRAC_PI_2 + hx + 0.8;
                if gliding {
                    x -= 0.959_931_1;
                }
                arm.rot[1] = (-0.1 * side + hy).clamp(-PI / 3.0, PI / 3.0);
                arm.rot[0] = x.clamp(-120f32.to_radians(), 30f32.to_radians());
            }
        }
    }

    /// `HumanoidModel.setupAttackAnimation`: a whack, or the stab of a spear.
    fn attack(&mut self, a: f32, right: bool, stab: bool) {
        if a <= 0.0 {
            return;
        }
        let mut turn = (a.sqrt() * TAU).sin() * 0.2;
        if !right {
            turn = -turn;
        }
        self.body.rot[1] = turn;
        // The shoulders follow the body: the arms' pivots are 5 px out from its axis.
        self.right_arm.shift[2] = turn.sin() * 5.0;
        self.right_arm.shift[0] = 5.0 - turn.cos() * 5.0;
        self.left_arm.shift[2] = -turn.sin() * 5.0;
        self.left_arm.shift[0] = turn.cos() * 5.0 - 5.0;
        let hx = self.head.rot[0];
        if stab {
            // SpearAnimations.thirdPersonAttackHand takes the body's turn back.
            let (arm, _) = self.arms(right);
            let raise = in_out_sine(progress(a, 0.0, 0.05));
            let thrust = in_quad(progress(a, 0.05, 0.2));
            let back = in_out_expo(progress(a, 0.4, 1.0));
            arm.rot[0] += (90.0 * raise - 120.0 * thrust + 30.0 * back).to_radians();
            return;
        }
        self.right_arm.rot[1] += turn;
        self.left_arm.rot[1] += turn;
        self.left_arm.rot[0] += turn;
        let (arm, _) = self.arms(right);
        let down = (out_quart(a) * PI).sin();
        let aim = (a * PI).sin() * -(hx - 0.7) * 0.75;
        arm.rot[0] -= down * 1.2 + aim;
        arm.rot[1] += turn * 2.0;
        arm.rot[2] += (a * PI).sin() * -0.4;
    }

    /// The front crawl of `HumanoidModel.setupAnim` at swim amount 1.
    fn swim(&mut self, walk: f32, hold: [bool; 2]) {
        let quadratic = |f: f32| -65.0 * f + f * f;
        let p = walk.rem_euclid(26.0);
        let (x, spread) = if p < 14.0 {
            (0.0, 1.870_796_4 * quadratic(p) / quadratic(14.0))
        } else if p < 22.0 {
            let t = (p - 14.0) / 8.0;
            (FRAC_PI_2 * t, 1.870_796_4 * (1.0 - t))
        } else {
            (FRAC_PI_2 * (1.0 - (p - 22.0) / 4.0), 0.0)
        };
        if !hold[0] {
            self.right_arm.rot = [x, PI, PI - spread];
        }
        if !hold[1] {
            self.left_arm.rot = [x, PI, PI + spread];
        }
        self.left_leg.rot[0] = 0.3 * (walk / 3.0 + PI).cos();
        self.right_leg.rot[0] = 0.3 * (walk / 3.0).cos();
    }

    /// `HumanoidModel.setupAnim`, and the arms of `AbstractZombieModel` and `DrownedModel`
    /// after it. The idle sway stands at the middle of its swing.
    fn of(id: &str, e: &Entity) -> Humanoid {
        let mut h = Humanoid::default();
        let p = &e.posture;
        let pose = stated_pose(e);
        let swimming = pose == "swimming";
        let (yaw, pitch) = look(e);
        h.head.rot = [pitch, yaw, 0.0];
        if swimming || pose == "fall_flying" {
            h.head.rot[0] = -PI / 4.0;
        }
        let (stride, speed) = if p.riding {
            (0.0, 0.0)
        } else {
            (p.walk_position, p.walk_speed)
        };
        let swing = |phase: f32| (stride * 0.6662 + phase).cos() * speed;
        h.right_arm.rot[0] = swing(PI);
        h.left_arm.rot[0] = swing(0.0);
        h.right_leg.rot = [swing(0.0) * 1.4, 0.005, 0.005];
        h.left_leg.rot = [swing(PI) * 1.4, -0.005, -0.005];
        if p.riding {
            h.right_arm.rot[0] -= PI / 5.0;
            h.left_arm.rot[0] -= PI / 5.0;
            h.right_leg.rot = [-1.413_716_7, PI / 10.0, 0.078_539_82];
            h.left_leg.rot = [-1.413_716_7, -PI / 10.0, -0.078_539_82];
        }
        let right_main = !left_handed(e);
        let (main, off) = arm_poses(id, e);
        let off_first = match p.using {
            Some(u) => u.offhand,
            None => off.two_handed(),
        };
        let mut hands = [(right_main, main), (!right_main, off)];
        if off_first {
            hands.swap(0, 1);
        }
        h.pose_arm(hands[0].0, hands[0].1, e);
        if !hands[0].1.affects_offhand() {
            h.pose_arm(hands[1].0, hands[1].1, e);
        }
        let stab = main == ArmPose::Spear;
        h.attack(p.attack, right_main, stab);
        if pose == "crouching" {
            h.body.rot[0] = 0.5;
            h.body.shift[1] += 3.2;
            h.head.shift[1] += 4.2;
            for arm in [&mut h.right_arm, &mut h.left_arm] {
                arm.rot[0] += 0.4;
                arm.shift[1] += 3.2;
            }
            for leg in [&mut h.right_leg, &mut h.left_leg] {
                leg.shift[2] += 4.0;
            }
        }
        if is_zombie(id) {
            if !stab {
                // AnimationUtils.animateZombieArms.
                let base = -PI / if p.aggressive { 1.5 } else { 2.25 };
                let f = (p.attack * PI).sin();
                let g = ((1.0 - (1.0 - p.attack) * (1.0 - p.attack)) * PI).sin();
                let x = base + f * 1.2 - g * 0.4;
                let y = 0.1 - f * 0.6;
                h.right_arm.rot = [x, -y, 0.0];
                h.left_arm.rot = [x, y, 0.0];
            }
            if main == ArmPose::ThrowTrident {
                let (arm, _) = h.arms(right_main);
                arm.rot[0] = arm.rot[0] * 0.5 - PI;
                arm.rot[1] = 0.0;
            }
        }
        // AnimationUtils.bobArms.
        h.right_arm.rot[2] += 0.05;
        h.left_arm.rot[2] -= 0.05;
        if swimming {
            let keep = |right: bool| {
                let pose = if right == right_main { main } else { off };
                pose == ArmPose::Spear || (p.attack > 0.0 && right == right_main)
            };
            h.swim(p.walk_position, [keep(true), keep(false)]);
        }
        h
    }

    fn limb(&self, part: &str) -> Option<&Limb> {
        Some(match part {
            "head" => &self.head,
            "body" => &self.body,
            "right_arm" => &self.right_arm,
            "left_arm" => &self.left_arm,
            "right_leg" => &self.right_leg,
            "left_leg" => &self.left_leg,
            _ => return None,
        })
    }
}

/// Everything the entity's state does to its model's parts.
pub(super) struct Stance {
    humanoid: Option<Humanoid>,
    /// The look a model that is not posed as a humanoid turns its head by.
    head: Option<[f32; 2]>,
    /// The four legs' swing: walk position and speed.
    legs: Option<[f32; 2]>,
    hidden: Vec<String>,
    joints: std::collections::BTreeMap<String, crate::world::Joint>,
}

impl Stance {
    pub(super) fn of(e: &Entity) -> Stance {
        let id = e.short_id();
        let humanoid = is_humanoid(id).then(|| Humanoid::of(id, e));
        let (yaw, pitch) = look(e);
        let hidden = match nbt::get(&e.nbt, "hidden_layers") {
            Some(fastnbt::Value::List(l)) if is_avatar(id) => l
                .iter()
                .filter_map(nbt::as_str)
                .map(|s| s.strip_suffix("_leg").unwrap_or(s).to_string())
                .collect(),
            _ => Vec::new(),
        };
        Stance {
            humanoid,
            head: turns_head(id).then_some([pitch, yaw]),
            legs: walks_on_four(id)
                .then_some([e.posture.walk_position, e.posture.walk_speed])
                .filter(|w| w[1] != 0.0),
            hidden,
            joints: e.posture.joints.clone(),
        }
    }

    /// Poses one part by name.
    pub(super) fn pose(&self, name: &str, p: &mut PartPose) {
        if let Some(l) = self.humanoid.as_ref().and_then(|h| h.limb(name)) {
            p.rotation = l.rot;
            for a in 0..3 {
                p.pivot[a] += l.shift[a];
            }
        }
        if let (Some([x, y]), "head") = (self.head, name) {
            p.rotation[0] += x;
            p.rotation[1] += y;
        }
        if let Some([pos, speed]) = self.legs {
            let phase = match name {
                "right_hind_leg" | "left_front_leg" => Some(0.0),
                "left_hind_leg" | "right_front_leg" => Some(PI),
                _ => None,
            };
            if let Some(ph) = phase {
                p.rotation[0] += (pos * 0.6662 + ph).cos() * 1.4 * speed;
            }
        }
        if self.hidden.iter().any(|h| h == name) {
            p.visible = false;
        }
        if let Some(j) = self.joints.get(name) {
            if let Some(r) = j.rotation {
                p.rotation = r.map(f32::to_radians);
            }
            for a in 0..3 {
                p.pivot[a] += j.offset[a];
            }
            p.visible &= !j.hidden;
        }
    }
}

/// The turn of the whole body `LivingEntityRenderer.setupRotations` applies after the
/// yaw: falling over dead, lying asleep, swimming flat, sinking into a crouch. `scale` is
/// the body's (`minecraft:scale`), in blocks before it.
pub(super) fn body_turn(e: &Entity) -> Mat4 {
    let turn =
        |axis: Vec3, deg: f32| Mat4::from_quat(Quat::from_axis_angle(axis, deg.to_radians()));
    let dying = e.posture.dying;
    if dying > 0.0 {
        let t = ((dying - 1.0).max(0.0) / 20.0 * 1.6).sqrt().min(1.0);
        return turn(Vec3::Z, t * 90.0);
    }
    match stated_pose(e) {
        // With no bed the renderer turns by the body's yaw itself, not 180 less it.
        "sleeping" => {
            turn(Vec3::Y, 2.0 * e.yaw - 180.0) * turn(Vec3::Z, 90.0) * turn(Vec3::Y, 270.0)
        }
        "swimming" if is_avatar(e.short_id()) => {
            turn(Vec3::X, -90.0) * Mat4::from_translation(Vec3::new(0.0, -1.0, 0.3))
        }
        "crouching" if is_avatar(e.short_id()) => {
            Mat4::from_translation(Vec3::new(0.0, -0.125, 0.0))
        }
        _ => Mat4::IDENTITY,
    }
}

/// `SpearAnimations.thirdPersonAttackItem`: the spear's own turn and reach in a stab.
pub(super) fn stab_item(e: &Entity, stack: &ItemStack) -> Mat4 {
    let a = e.posture.attack;
    if a <= 0.0 || !is_spear(stack) {
        return Mat4::IDENTITY;
    }
    let reach = stack
        .component("kinetic_weapon")
        .and_then(nbt::compound)
        .and_then(|c| nbt::get_f64(c, "forward_movement"))
        .unwrap_or(0.38) as f32;
    let out = in_quad(progress(a, 0.05, 0.2)) - in_out_expo(progress(a, 0.4, 1.0));
    let at = Vec3::new(0.0, -0.125, 0.125);
    Mat4::from_translation(at)
        * Mat4::from_rotation_x((-70.0 * out).to_radians())
        * Mat4::from_translation(-at)
        * Mat4::from_translation(Vec3::new(0.0, reach * out, 0.0))
}

/// The body's size: its `minecraft:scale` attribute, held to the attribute's range.
pub(super) fn body_scale(e: &Entity) -> f32 {
    let Some(fastnbt::Value::List(l)) = nbt::get(&e.nbt, "attributes") else {
        return 1.0;
    };
    l.iter()
        .filter_map(nbt::compound)
        .find(|c| {
            nbt::get_str(c, "id")
                .is_some_and(|i| i.strip_prefix("minecraft:").unwrap_or(i) == "scale")
        })
        .and_then(|c| nbt::get_f64(c, "base"))
        .map_or(1.0, |v| v.clamp(0.0625, 16.0) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{Joint, Using};
    use fastnbt::Value;

    fn body(id: &str, nbt: Vec<(&str, Value)>) -> Entity {
        Entity {
            id: format!("minecraft:{id}"),
            pos: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            nbt: nbt.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            posture: Default::default(),
        }
    }

    fn compound(kv: Vec<(&str, Value)>) -> Value {
        Value::Compound(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    fn holding(id: &str, item: &str) -> Entity {
        let stack = compound(vec![("id", Value::String(format!("minecraft:{item}")))]);
        body(id, vec![("equipment", compound(vec![("mainhand", stack)]))])
    }

    fn pose_of(e: &Entity, part: &str) -> PartPose {
        let mut p = PartPose {
            pivot: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            visible: true,
        };
        Stance::of(e).pose(part, &mut p);
        p
    }

    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-4, "{a} is not {b}");
    }

    #[test]
    fn an_avatar_bends_the_arm_that_holds_something() {
        near(
            pose_of(&body("mannequin", vec![]), "right_arm").rotation[0],
            0.0,
        );
        let e = holding("mannequin", "iron_axe");
        near(pose_of(&e, "right_arm").rotation[0], -PI / 10.0);
        near(pose_of(&e, "left_arm").rotation[0], 0.0);
        let mut left = e.clone();
        left.nbt
            .insert("main_hand".into(), Value::String("left".into()));
        near(pose_of(&left, "left_arm").rotation[0], -PI / 10.0);
        // A spear is carried levelled: -90° and 0.8 rad up again.
        near(
            pose_of(&holding("player", "iron_spear"), "right_arm").rotation[0],
            -FRAC_PI_2 + 0.8,
        );
        // A zombie's arms are its own, whatever it holds.
        near(
            pose_of(&holding("zombie", "iron_axe"), "right_arm").rotation[0],
            -PI / 2.25,
        );
    }

    #[test]
    fn a_passenger_sits_and_a_walker_does_not() {
        let mut e = body("mannequin", vec![]);
        e.posture.walk_speed = 1.0;
        near(pose_of(&e, "right_leg").rotation[0], 1.4);
        near(pose_of(&e, "left_leg").rotation[0], -1.4);
        near(pose_of(&e, "right_arm").rotation[0], -1.0);
        e.posture.riding = true;
        near(pose_of(&e, "right_leg").rotation[0], -1.413_716_7);
        near(pose_of(&e, "right_arm").rotation[0], -PI / 5.0);
    }

    #[test]
    fn a_whack_swings_the_main_arm_and_ends_where_it_began() {
        let mut e = body("player", vec![]);
        let rest = pose_of(&e, "right_arm");
        e.posture.attack = 0.25;
        let mid = pose_of(&e, "right_arm");
        assert!(mid.rotation[0] < rest.rotation[0] - 0.5, "{mid:?}");
        // The body turns out and back: sin(2π √a), widest at a sixteenth of the swing.
        near(pose_of(&e, "body").rotation[1], 0.0);
        e.posture.attack = 1.0 / 16.0;
        near(pose_of(&e, "body").rotation[1], 0.2);
        e.posture.attack = 1.0;
        let end = pose_of(&e, "right_arm");
        for (a, b) in end.rotation.into_iter().zip(rest.rotation) {
            near(a, b);
        }
    }

    #[test]
    fn a_shield_is_raised_and_a_bow_takes_both_arms() {
        let mut e = holding("player", "shield");
        let down = pose_of(&e, "right_arm").rotation[0];
        e.posture.using = Some(Using::default());
        assert!(pose_of(&e, "right_arm").rotation[0] < down - 0.5);
        let mut e = holding("player", "bow");
        e.posture.using = Some(Using::default());
        near(pose_of(&e, "right_arm").rotation[0], -FRAC_PI_2);
        near(pose_of(&e, "left_arm").rotation[0], -FRAC_PI_2);
        let mut e = holding("skeleton", "bow");
        near(pose_of(&e, "left_arm").rotation[0], 0.0);
        e.posture.aggressive = true;
        near(pose_of(&e, "left_arm").rotation[0], -FRAC_PI_2);
        let mut eq = equipment(&e);
        mark_in_use(&e, &mut eq);
        assert_eq!(eq.mainhand.unwrap().in_use, Some(20.0));
    }

    #[test]
    fn the_head_looks_where_it_is_told_the_short_way_round() {
        let mut e = body("villager", vec![]);
        e.yaw = 170.0;
        e.pitch = 30.0;
        e.posture.head_yaw = Some(-170.0);
        let head = pose_of(&e, "head").rotation;
        near(head[0], 30f32.to_radians());
        near(head[1], 20f32.to_radians());
        // A kind whose model does not turn its head keeps it.
        e.id = "minecraft:ghast".into();
        near(pose_of(&e, "head").rotation[1], 0.0);
    }

    #[test]
    fn a_joint_wins_over_the_pose_and_a_hidden_layer_is_left_out() {
        let mut e = holding("mannequin", "iron_axe");
        e.posture.joints.insert(
            "right_arm".into(),
            Joint {
                rotation: Some([-180.0, 0.0, 0.0]),
                offset: [0.0, 1.0, 0.0],
                hidden: false,
            },
        );
        let arm = pose_of(&e, "right_arm");
        near(arm.rotation[0], -PI);
        near(arm.pivot[1], 1.0);
        e.nbt.insert(
            "hidden_layers".into(),
            Value::List(vec![
                Value::String("hat".into()),
                Value::String("left_pants_leg".into()),
            ]),
        );
        assert!(!pose_of(&e, "hat").visible && !pose_of(&e, "left_pants").visible);
        assert!(pose_of(&e, "jacket").visible);
    }

    #[test]
    fn the_scale_attribute_is_held_to_its_range() {
        let scaled = |v: f64| {
            let a = compound(vec![
                ("id", Value::String("minecraft:scale".into())),
                ("base", Value::Double(v)),
            ]);
            body_scale(&body("zombie", vec![("attributes", Value::List(vec![a]))]))
        };
        near(body_scale(&body("zombie", vec![])), 1.0);
        near(scaled(3.5), 3.5);
        near(scaled(99.0), 16.0);
    }

    #[test]
    fn a_crouch_lowers_and_a_death_lays_down() {
        let e = body("player", vec![("pose", Value::String("crouching".into()))]);
        near(pose_of(&e, "body").rotation[0], 0.5);
        near(pose_of(&e, "head").pivot[1], 4.2);
        let mut e = body("cow", vec![]);
        e.posture.dying = 20.0;
        let up = body_turn(&e).transform_vector3(Vec3::Y);
        assert!(up.y.abs() < 1e-4, "{up}");
    }
}
