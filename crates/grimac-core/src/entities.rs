//! Latency-compensated entities (`CompensatedEntities`), attributes (`ValuedAttribute`),
//! 26.4 stepped entity interpolation, fireworks, cooldowns, dashables, camera, teams,
//! and player inventory tracking (`CompensatedInventory`).

use std::collections::{HashMap, HashSet};

use pumpkin_data::attributes::Attributes;
use rustc_hash::{FxHashMap, FxHashSet};
use uuid::Uuid;

use crate::data::CooldownData;
use crate::math::{Aabb, GrimMath, Vec3d};

/// Vanilla sprinting modifier UUID/name (stripped during attribute recalculation).
pub const SPRINTING_MODIFIER_ID: &str = "minecraft:sprinting";
pub const SPRINTING_MODIFIER_UUID: &str = "662a6b8d-da3e-4c1c-8813-96ea6097278d";
pub const SNOW_MODIFIER_ID: &str = "minecraft:powder_snow";

/// Attribute modifier operation matching vanilla `AttributeModifier.Operation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModifierOp {
    Addition = 0,
    MultiplyBase = 1,
    MultiplyTotal = 2,
}

impl ModifierOp {
    #[must_use]
    pub const fn from_i8(v: i8) -> Option<Self> {
        match v {
            0 => Some(Self::Addition),
            1 => Some(Self::MultiplyBase),
            2 => Some(Self::MultiplyTotal),
            _ => None,
        }
    }
}

/// Snapshot of an attribute modifier.
#[derive(Debug, Clone)]
pub struct AttributeModifier {
    pub id: String,
    pub amount: f64,
    pub op: ModifierOp,
}

/// Clamped valued attribute matching `ValuedAttribute`.
#[derive(Debug, Clone)]
pub struct ValuedAttribute {
    pub default_value: f64,
    pub min: f64,
    pub max: f64,
    pub base_value: f64,
    pub modifiers: Vec<AttributeModifier>,
    pub value: f64,
}

impl ValuedAttribute {
    #[must_use]
    pub const fn ranged(default_value: f64, min: f64, max: f64) -> Self {
        Self {
            default_value,
            min,
            max,
            base_value: default_value,
            modifiers: Vec::new(),
            value: default_value,
        }
    }

    pub fn reset(&mut self) {
        self.base_value = self.default_value;
        self.modifiers.clear();
        self.value = self.default_value;
    }

    pub fn recalculate(&mut self) {
        let mut add = self.base_value;
        let mut mul_base = 0.0_f64;
        let mut mul_total = 1.0_f64;
        for m in &self.modifiers {
            if m.id.eq_ignore_ascii_case(SPRINTING_MODIFIER_UUID)
                || m.id == SPRINTING_MODIFIER_ID
                || m.id == "sprinting"
            {
                continue;
            }
            match m.op {
                ModifierOp::Addition => add += m.amount,
                ModifierOp::MultiplyBase => mul_base += m.amount,
                ModifierOp::MultiplyTotal => mul_total *= 1.0 + m.amount,
            }
        }
        let mut result = add * (1.0 + mul_base) * mul_total;
        result = result.clamp(self.min, self.max);
        self.value = result;
    }

    pub fn apply_snapshot(&mut self, base: f64, modifiers: Vec<AttributeModifier>) {
        self.base_value = base;
        self.modifiers = modifiers;
        self.recalculate();
    }

    #[must_use]
    pub const fn get(&self) -> f64 {
        self.value
    }
}

/// Entity attribute set tracked per entity (`PacketEntity` & `PacketEntitySelf`).
#[derive(Debug, Clone)]
pub struct EntityAttributes {
    pub scale: ValuedAttribute,
    pub step_height: ValuedAttribute,
    pub gravity: ValuedAttribute,
    pub air_drag_modifier: ValuedAttribute,
    pub bounciness: ValuedAttribute,
    pub friction_modifier: ValuedAttribute,
    pub movement_speed: ValuedAttribute,
    pub flying_speed: ValuedAttribute,
    pub attack_damage: ValuedAttribute,
    pub attack_speed: ValuedAttribute,
    pub jump_strength: ValuedAttribute,
    pub block_break_speed: ValuedAttribute,
    pub mining_efficiency: ValuedAttribute,
    pub submerged_mining_speed: ValuedAttribute,
    pub entity_interaction_range: ValuedAttribute,
    pub block_interaction_range: ValuedAttribute,
    pub water_movement_efficiency: ValuedAttribute,
    pub movement_efficiency: ValuedAttribute,
    pub sneaking_speed: ValuedAttribute,
}

impl Default for EntityAttributes {
    fn default() -> Self {
        Self {
            scale: ValuedAttribute::ranged(1.0, 0.0625, 16.0),
            step_height: ValuedAttribute::ranged(0.6, 0.0, 10.0),
            gravity: ValuedAttribute::ranged(0.08, -1.0, 1.0),
            air_drag_modifier: ValuedAttribute::ranged(1.0, 0.0, 2048.0),
            bounciness: ValuedAttribute::ranged(0.0, 0.0, 1.0),
            friction_modifier: ValuedAttribute::ranged(1.0, 0.0, 2048.0),
            movement_speed: ValuedAttribute::ranged(0.1, 0.0, 1024.0),
            flying_speed: ValuedAttribute::ranged(0.05, 0.0, 1024.0),
            attack_damage: ValuedAttribute::ranged(2.0, 0.0, 2048.0),
            attack_speed: ValuedAttribute::ranged(4.0, 0.0, 1024.0),
            jump_strength: ValuedAttribute::ranged(0.42, 0.0, 32.0),
            block_break_speed: ValuedAttribute::ranged(1.0, 0.0, 1024.0),
            mining_efficiency: ValuedAttribute::ranged(0.0, 0.0, 1024.0),
            submerged_mining_speed: ValuedAttribute::ranged(0.2, 0.0, 20.0),
            entity_interaction_range: ValuedAttribute::ranged(3.0, 0.0, 64.0),
            block_interaction_range: ValuedAttribute::ranged(4.5, 0.0, 64.0),
            water_movement_efficiency: ValuedAttribute::ranged(0.0, 0.0, 1.0),
            movement_efficiency: ValuedAttribute::ranged(0.0, 0.0, 1.0),
            sneaking_speed: ValuedAttribute::ranged(0.3, 0.0, 1.0),
        }
    }
}

impl EntityAttributes {
    pub fn apply_by_id(&mut self, attr_id: i32, base: f64, mods: Vec<AttributeModifier>) {
        let target = match attr_id as u8 {
            id if id == Attributes::SCALE.id => &mut self.scale,
            id if id == Attributes::STEP_HEIGHT.id => &mut self.step_height,
            id if id == Attributes::GRAVITY.id => &mut self.gravity,
            id if id == Attributes::AIR_DRAG_MODIFIER.id => &mut self.air_drag_modifier,
            id if id == Attributes::BOUNCINESS.id => &mut self.bounciness,
            id if id == Attributes::FRICTION_MODIFIER.id => &mut self.friction_modifier,
            id if id == Attributes::MOVEMENT_SPEED.id => &mut self.movement_speed,
            id if id == Attributes::FLYING_SPEED.id => &mut self.flying_speed,
            id if id == Attributes::ATTACK_DAMAGE.id => &mut self.attack_damage,
            id if id == Attributes::ATTACK_SPEED.id => &mut self.attack_speed,
            id if id == Attributes::JUMP_STRENGTH.id => &mut self.jump_strength,
            id if id == Attributes::BLOCK_BREAK_SPEED.id => &mut self.block_break_speed,
            id if id == Attributes::MINING_EFFICIENCY.id => &mut self.mining_efficiency,
            id if id == Attributes::SUBMERGED_MINING_SPEED.id => &mut self.submerged_mining_speed,
            id if id == Attributes::ENTITY_INTERACTION_RANGE.id => &mut self.entity_interaction_range,
            id if id == Attributes::BLOCK_INTERACTION_RANGE.id => &mut self.block_interaction_range,
            id if id == Attributes::WATER_MOVEMENT_EFFICIENCY.id => &mut self.water_movement_efficiency,
            id if id == Attributes::MOVEMENT_EFFICIENCY.id => &mut self.movement_efficiency,
            id if id == Attributes::SNEAKING_SPEED.id => &mut self.sneaking_speed,
            _ => return,
        };
        target.apply_snapshot(base, mods);
    }

    pub fn reset_all(&mut self) {
        *self = Self::default();
    }
}

/// Server-side tracked entity position (`TrackerData`).
#[derive(Debug, Clone)]
pub struct TrackerData {
    pub pos: Vec3d,
    pub yaw: f32,
    pub pitch: f32,
    pub entity_type_id: i32,
    pub last_transaction_hung: i32,
}

/// Entity category flags matching `TypedPacketEntity` & subclasses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EntityKind {
    #[default]
    Generic,
    Player,
    Boat,
    Minecart,
    ArmorStand,
    Shulker,
    Horse,
    Camel,
    Pig,
    Strider,
    HappyGhast,
    Nautilus,
    EndCrystal,
    FishingBobber,
    EnderDragon,
    FireworkRocket,
    UnHittable,
    SlimeLike,
}

/// 26.4 stepped entity interpolation (`stepped/v26_4/SteppedEntityInterpolation`).
#[derive(Debug, Clone)]
pub struct SteppedInterpolation {
    pub current: Aabb,
    pub target: Vec3d,
    pub prev_target: Vec3d,
    pub steps_remaining: i32,
    pub pending_confirm_tx: i32,
    pub update_interval: i32,
    pub interpolation_ticks: i32,
    pub snap_distance_sq: f64,
    pub yaw: f32,
    pub pitch: f32,
    pub target_yaw: f32,
    pub yaw_steps: i32,
}

impl SteppedInterpolation {
    pub const SNAP_DISTANCE_SQUARED: f64 = 4096.0;

    #[must_use]
    pub fn new(pos: Vec3d, update_interval: i32, interpolation_ticks: i32) -> Self {
        let box_ = Aabb::new(pos.x, pos.y, pos.z, pos.x, pos.y, pos.z);
        Self {
            current: box_,
            target: pos,
            prev_target: pos,
            steps_remaining: 0,
            pending_confirm_tx: i32::MIN,
            update_interval,
            interpolation_ticks,
            snap_distance_sq: Self::SNAP_DISTANCE_SQUARED,
            yaw: 0.0,
            pitch: 0.0,
            target_yaw: 0.0,
            yaw_steps: 0,
        }
    }

    pub fn begin(&mut self, new_target: Vec3d, yaw: Option<f32>, pitch: Option<f32>, steps: i32) {
        self.begin_with_confirm(new_target, yaw, pitch, steps, i32::MIN);
    }

    pub fn begin_with_confirm(
        &mut self,
        new_target: Vec3d,
        yaw: Option<f32>,
        pitch: Option<f32>,
        steps: i32,
        confirm_tx: i32,
    ) {
        if new_target.distance_sq(self.target) > self.snap_distance_sq {
            self.current = Aabb::new(
                new_target.x,
                new_target.y,
                new_target.z,
                new_target.x,
                new_target.y,
                new_target.z,
            );
            self.prev_target = new_target;
            self.target = new_target;
            self.steps_remaining = 0;
            self.pending_confirm_tx = i32::MIN;
        } else {
            self.prev_target = self.current.center();
            self.target = new_target;
            self.steps_remaining = steps.max(1);
            // Expand bounding box to cover possible interpolation envelope across both
            // old (pre-move) and new (post-move) client views until `confirm_tx` is ACKed.
            let target_box = Aabb::new(
                new_target.x,
                new_target.y,
                new_target.z,
                new_target.x,
                new_target.y,
                new_target.z,
            );
            self.current = self.current.encompass(target_box);
            self.pending_confirm_tx = self.pending_confirm_tx.max(confirm_tx);
        }
        if let Some(y) = yaw {
            self.target_yaw = y;
            self.yaw_steps = steps.max(1);
        }
        if let Some(p) = pitch {
            self.pitch = p;
        }
    }

    pub fn tick(&mut self, reliable: bool, last_tx_received: i32) {
        if last_tx_received < self.pending_confirm_tx {
            // Client has not yet confirmed the post-move transaction; keep encompassing
            // both the pre-move and post-move positions without burning interpolation steps.
            let target_box = Aabb::new(
                self.target.x,
                self.target.y,
                self.target.z,
                self.target.x,
                self.target.y,
                self.target.z,
            );
            self.current = self.current.encompass(target_box);
            if self.yaw_steps > 0 {
                self.yaw += (self.target_yaw - self.yaw) / (self.yaw_steps as f32);
                self.yaw_steps -= 1;
            }
            return;
        }
        if self.steps_remaining > 0 {
            let t = 1.0 / f64::from(self.steps_remaining);
            let center = self.current.center();
            let next = Vec3d::new(
                GrimMath::lerp(t, center.x, self.target.x),
                GrimMath::lerp(t, center.y, self.target.y),
                GrimMath::lerp(t, center.z, self.target.z),
            );
            self.steps_remaining -= 1;
            if reliable && self.steps_remaining == 0 {
                self.current = Aabb::new(
                    self.target.x,
                    self.target.y,
                    self.target.z,
                    self.target.x,
                    self.target.y,
                    self.target.z,
                );
            } else {
                let target_box = Aabb::new(
                    self.target.x,
                    self.target.y,
                    self.target.z,
                    self.target.x,
                    self.target.y,
                    self.target.z,
                );
                let next_box = Aabb::new(next.x, next.y, next.z, next.x, next.y, next.z);
                self.current = next_box.encompass(target_box);
            }
        }
        if self.yaw_steps > 0 {
            self.yaw += (self.target_yaw - self.yaw) / (self.yaw_steps as f32);
            self.yaw_steps -= 1;
        }
    }

    pub fn set_raw(&mut self, box_: Aabb) {
        self.current = box_;
        self.target = box_.center();
        self.prev_target = self.target;
        self.steps_remaining = 0;
        self.pending_confirm_tx = i32::MIN;
    }
}

/// Client-compensated entity state (`PacketEntity`).
#[derive(Debug, Clone)]
pub struct PacketEntity {
    pub entity_id: i32,
    pub uuid: Option<Uuid>,
    pub entity_type_id: i32,
    pub kind: EntityKind,
    pub is_living: bool,
    pub is_dead: bool,
    pub is_baby: bool,
    pub is_marker: bool,
    pub has_gravity: bool,
    pub width: f32,
    pub height: f32,
    pub size: i32,
    pub riding: Option<i32>,
    pub passengers: Vec<i32>,
    pub attributes: EntityAttributes,
    /// Map `effect_id -> amplifier`.
    pub potions: FxHashMap<i32, i32>,
    pub interpolation: SteppedInterpolation,
    pub op_level: i32,
    // Rideable / dashable / jumpable fields
    pub has_saddle: bool,
    pub is_jumping: bool,
    pub jump_power: f32,
    pub is_dashing: bool,
    pub dash_cooldown: i32,
    pub boost_time_max: i32,
    pub current_boost_time: i32,
    pub is_shaking: bool,
    pub hook_owner: i32,
    pub hook_attached: i32,
}

impl PacketEntity {
    #[must_use]
    pub fn new(
        entity_id: i32,
        uuid: Option<Uuid>,
        entity_type_id: i32,
        kind: EntityKind,
        pos: Vec3d,
        width: f32,
        height: f32,
    ) -> Self {
        let interval = if kind == EntityKind::Player { 2 } else { 3 };
        let interp_ticks = if kind == EntityKind::Player { 3 } else { interval };
        let is_living = !matches!(
            kind,
            EntityKind::Boat
                | EntityKind::Minecart
                | EntityKind::EndCrystal
                | EntityKind::FishingBobber
                | EntityKind::FireworkRocket
                | EntityKind::UnHittable
        );
        let mut attributes = EntityAttributes::default();
        if kind == EntityKind::HappyGhast {
            attributes.flying_speed = ValuedAttribute::ranged(0.05, 0.0, 1024.0);
            attributes.movement_speed = ValuedAttribute::ranged(0.05, 0.0, 1024.0);
        }
        Self {
            entity_id,
            uuid,
            entity_type_id,
            kind,
            is_living,
            is_dead: false,
            is_baby: false,
            is_marker: false,
            has_gravity: true,
            width,
            height,
            size: 1,
            riding: None,
            passengers: Vec::new(),
            attributes,
            potions: FxHashMap::default(),
            interpolation: SteppedInterpolation::new(pos, interval, interp_ticks),
            op_level: 0,
            has_saddle: false,
            is_jumping: false,
            jump_power: 0.0,
            is_dashing: false,
            dash_cooldown: 0,
            boost_time_max: 0,
            current_boost_time: 0,
            is_shaking: false,
            hook_owner: -1,
            hook_attached: -1,
        }
    }

    #[must_use]
    pub fn is_pushable(&self) -> bool {
        if self.kind == EntityKind::ArmorStand {
            return false;
        }
        self.is_living || matches!(self.kind, EntityKind::Boat | EntityKind::Minecart)
    }

    #[must_use]
    pub fn can_hit(&self) -> bool {
        match self.kind {
            EntityKind::UnHittable | EntityKind::FishingBobber | EntityKind::FireworkRocket => {
                false
            }
            EntityKind::ArmorStand => !self.is_marker,
            _ => !self.is_dead,
        }
    }

    #[must_use]
    pub fn possible_location_boxes(&self) -> Aabb {
        self.interpolation.current
    }

    /// Effective entity scale clamped per entity type (`PacketEntityHappyGhast.clampScale`).
    #[must_use]
    pub fn effective_scale(&self) -> f32 {
        let raw = self.attributes.scale.get();
        let clamped = if self.kind == EntityKind::HappyGhast {
            raw.min(1.0)
        } else {
            raw
        };
        clamped as f32
    }

    /// Scaled `(width, height)` for bounding-box calculations (`BoundingBoxSize`).
    #[must_use]
    pub fn scaled_dimensions(&self) -> (f32, f32) {
        let size_mult = if self.kind == EntityKind::SlimeLike {
            self.size.max(1) as f32
        } else {
            1.0_f32
        };
        let scale = self.effective_scale() * size_mult;
        (self.width * scale, self.height * scale)
    }

    #[must_use]
    pub fn possible_collision_boxes(&self) -> Aabb {
        let (w, h) = self.scaled_dimensions();
        let hw = f64::from(w) / 2.0;
        let loc = self.interpolation.current;
        Aabb::new(
            loc.min_x - hw,
            loc.min_y,
            loc.min_z - hw,
            loc.max_x + hw,
            loc.max_y + f64::from(h),
            loc.max_z + hw,
        )
    }

    #[must_use]
    pub fn has_potion(&self, effect_id: i32) -> bool {
        self.potions.contains_key(&effect_id)
    }

    #[must_use]
    pub fn potion_amplifier(&self, effect_id: i32) -> Option<i32> {
        self.potions.get(&effect_id).copied()
    }
}

/// Active firework boost tracker (`CompensatedFireworks`).
#[derive(Debug, Default)]
pub struct CompensatedFireworks {
    pub active: FxHashSet<i32>,
    pub possible_velocities: Vec<Vec3d>,
    pub last_tick_yaw: f32,
}

impl CompensatedFireworks {
    #[must_use]
    pub fn boost(velocity: Vec3d, look: Vec3d) -> Vec3d {
        Vec3d::new(
            velocity.x + look.x * 0.1 + (look.x * 1.5 - velocity.x) * 0.5,
            velocity.y + look.y * 0.1 + (look.y * 1.5 - velocity.y) * 0.5,
            velocity.z + look.z * 0.1 + (look.z * 1.5 - velocity.z) * 0.5,
        )
    }

    /// Verbatim port of `CompensatedFireworks.onPredictionComplete`.
    pub fn on_prediction_complete(
        &mut self,
        is_gliding: bool,
        yaw: f32,
        pitch: f32,
        client_velocity: &mut Vec3d,
        trig: &mut crate::math::TrigHandler,
    ) {
        self.possible_velocities.clear();
        self.last_tick_yaw = yaw;
        if !is_gliding || self.active.is_empty() {
            return;
        }
        let unboosted = *client_velocity;
        self.possible_velocities.push(unboosted);
        let count = self.active.len().min(8);
        for fast_math in 0..=1 {
            let look = crate::math::ReachUtils::get_look(yaw, pitch, trig);
            let mut vel = unboosted;
            for _ in 0..count {
                vel = Self::boost(vel, look);
                self.possible_velocities.push(vel);
            }
            if fast_math == 0 {
                *client_velocity = vel;
            }
            trig.toggle_fast_math();
        }
    }

    #[must_use]
    pub fn has_firework(&self, entity_id: i32) -> bool {
        self.active.contains(&entity_id)
    }

    #[must_use]
    pub fn max_fireworks_applied_possible(&self) -> usize {
        self.active.len()
    }

    pub fn add(&mut self, entity_id: i32) {
        self.active.insert(entity_id);
    }

    pub fn remove(&mut self, entity_id: i32) {
        self.active.remove(&entity_id);
    }
}

/// Item cooldown tracker (`CompensatedCooldown`).
#[derive(Debug, Default)]
pub struct CompensatedCooldown {
    pub map: HashMap<String, CooldownData>,
}

impl CompensatedCooldown {
    pub fn tick(&mut self, last_tx_received: i32) {
        self.map.retain(|_, data| {
            if data.transaction < last_tx_received {
                data.ticks_remaining -= 1;
                data.ticks_remaining > 0
            } else {
                true
            }
        });
    }

    pub fn add(&mut self, group: String, ticks: i32, tx: i32) {
        if ticks <= 0 {
            self.map.remove(&group);
        } else {
            self.map.insert(
                group,
                CooldownData {
                    ticks_remaining: ticks,
                    transaction: tx,
                },
            );
        }
    }

    pub fn remove(&mut self, group: &str) {
        self.map.remove(group);
    }

    #[must_use]
    pub fn has_group(&self, group: &str) -> bool {
        self.map.contains_key(group)
    }
}

/// Camera entity tracker (`CompensatedCameraEntity`).
#[derive(Debug, Clone)]
pub struct CompensatedCameraEntity {
    pub self_id: i32,
    pub camera_id: i32,
    pub split_camera_id: Option<i32>,
}

impl CompensatedCameraEntity {
    #[must_use]
    pub const fn new(self_id: i32) -> Self {
        Self {
            self_id,
            camera_id: self_id,
            split_camera_id: None,
        }
    }

    #[must_use]
    pub const fn is_self(&self) -> bool {
        self.camera_id == self.self_id
            && match self.split_camera_id {
                None => true,
                Some(id) => id == self.self_id,
            }
    }

    pub const fn reset(&mut self) {
        self.camera_id = self.self_id;
        self.split_camera_id = None;
    }
}

/// Simple lag-compensated item stack snapshot for inventory checks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackedItem {
    pub item_id: u16,
    pub count: u8,
    pub damage: i32,
    pub max_damage: i32,
    pub riptide_level: i32,
    pub knockback_level: i32,
    pub efficiency_level: i32,
    pub depth_strider_level: i32,
    pub swift_sneak_level: i32,
    pub has_aqua_affinity: bool,
    pub has_soul_speed: bool,
    pub has_glider: bool,
    /// Equippable armor slot (`0=Feet, 1=Legs, 2=Chest, 3=Head, 4=Body`).
    pub equippable_slot: Option<u8>,
    pub attack_range: Option<(i32, i32)>, // scaled fixed-point (max_range * 1000, margin * 1000)
    pub min_attack_charge: Option<i32>,  // scaled * 1000
    pub is_consumable: bool,
    pub is_always_usable: bool,
    /// minecraft:use_effects component speed_multiplier (1.21.11+).
    pub use_effects_speed_multiplier: Option<f32>,
}

impl TrackedItem {
    pub const EMPTY: Self = Self {
        item_id: 0,
        count: 0,
        damage: 0,
        max_damage: 0,
        riptide_level: 0,
        knockback_level: 0,
        efficiency_level: 0,
        depth_strider_level: 0,
        swift_sneak_level: 0,
        has_aqua_affinity: false,
        has_soul_speed: false,
        has_glider: false,
        equippable_slot: None,
        attack_range: None,
        min_attack_charge: None,
        is_consumable: false,
        is_always_usable: false,
        use_effects_speed_multiplier: None,
    };

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.item_id == 0 || self.count == 0
    }

    /// Infer vanilla equippable armor slot (`0=Feet, 1=Legs, 2=Chest, 3=Head`) from item registry key.
    #[must_use]
    pub fn infer_equippable_slot(name: &str) -> Option<u8> {
        if name.ends_with("_boots") {
            Some(0)
        } else if name.ends_with("_leggings") {
            Some(1)
        } else if name == "elytra" || name.ends_with("_chestplate") {
            Some(2)
        } else if name.ends_with("_helmet")
            || name == "turtle_helmet"
            || name == "carved_pumpkin"
            || name.ends_with("_head")
            || name.ends_with("_skull")
        {
            Some(3)
        } else {
            None
        }
    }
}

/// Minimal lag-compensated player inventory (`CompensatedInventory`).
#[derive(Debug, Clone)]
pub struct CompensatedInventory {
    pub slots: Vec<TrackedItem>,
    pub cursor: TrackedItem,
    pub selected_slot: usize,
    pub open_window_id: i32,
    pub state_id: i32,
    pub is_active: bool,
    pub start_of_tick_stack: TrackedItem,
}

impl Default for CompensatedInventory {
    fn default() -> Self {
        Self {
            slots: vec![TrackedItem::EMPTY; 46],
            cursor: TrackedItem::EMPTY,
            selected_slot: 0,
            open_window_id: 0,
            state_id: 0,
            is_active: true,
            start_of_tick_stack: TrackedItem::EMPTY,
        }
    }
}

impl CompensatedInventory {
    pub const HOTBAR_OFFSET: usize = 36;
    pub const SLOT_HELMET: usize = 5;
    pub const SLOT_CHESTPLATE: usize = 6;
    pub const SLOT_LEGGINGS: usize = 7;
    pub const SLOT_BOOTS: usize = 8;
    pub const SLOT_OFFHAND: usize = 45;

    #[must_use]
    pub fn held_item(&self) -> &TrackedItem {
        self.slots
            .get(Self::HOTBAR_OFFSET + self.selected_slot.min(8))
            .unwrap_or(&TrackedItem::EMPTY)
    }

    #[must_use]
    pub fn off_hand(&self) -> &TrackedItem {
        self.slots
            .get(Self::SLOT_OFFHAND)
            .unwrap_or(&TrackedItem::EMPTY)
    }

    #[must_use]
    pub fn helmet(&self) -> &TrackedItem {
        self.slots
            .get(Self::SLOT_HELMET)
            .unwrap_or(&TrackedItem::EMPTY)
    }

    #[must_use]
    pub fn chestplate(&self) -> &TrackedItem {
        self.slots
            .get(Self::SLOT_CHESTPLATE)
            .unwrap_or(&TrackedItem::EMPTY)
    }

    #[must_use]
    pub fn leggings(&self) -> &TrackedItem {
        self.slots
            .get(Self::SLOT_LEGGINGS)
            .unwrap_or(&TrackedItem::EMPTY)
    }

    #[must_use]
    pub fn boots(&self) -> &TrackedItem {
        self.slots
            .get(Self::SLOT_BOOTS)
            .unwrap_or(&TrackedItem::EMPTY)
    }

    /// Map 1.21.2+ `SET_PLAYER_INVENTORY` direct slot index to container slot index.
    /// PumpkinMC/Vanilla: `0..=8` hotbar -> `36..=44`, `9..=35` main -> `9..=35`,
    /// `36=FEET -> 8`, `37=LEGS -> 7`, `38=CHEST -> 6`, `39=HEAD -> 5` (`44 - slot`), `40=OFFHAND -> 45`.
    #[must_use]
    pub const fn map_direct_slot(slot: i32) -> Option<usize> {
        match slot {
            0..=8 => Some((slot + 36) as usize),
            9..=35 => Some(slot as usize),
            36..=39 => Some((44 - slot) as usize),
            40 => Some(45),
            _ => None,
        }
    }

    #[must_use]
    pub const fn armor_container_slot(equippable_slot: u8) -> Option<usize> {
        match equippable_slot {
            0 => Some(Self::SLOT_BOOTS),
            1 => Some(Self::SLOT_LEGGINGS),
            2 => Some(Self::SLOT_CHESTPLATE),
            3 => Some(Self::SLOT_HELMET),
            _ => None,
        }
    }

    pub fn set_slot(&mut self, slot: usize, item: TrackedItem) {
        if let Some(s) = self.slots.get_mut(slot) {
            *s = item;
        }
    }

    /// Client-side prediction for right-clicking equippable armor / Elytra (`CompensatedInventory.onUseItem`).
    pub fn predict_use_item_equip(&mut self, is_offhand: bool) {
        let hand_slot = if is_offhand {
            Self::SLOT_OFFHAND
        } else {
            Self::HOTBAR_OFFSET + self.selected_slot.min(8)
        };
        let Some(hand_item) = self.slots.get(hand_slot).cloned() else {
            return;
        };
        if hand_item.is_empty() {
            return;
        }
        let eq_slot = hand_item.equippable_slot.or_else(|| {
            if hand_item.has_glider {
                Some(2)
            } else {
                None
            }
        });
        if let Some(eq) = eq_slot
            && let Some(target_slot) = Self::armor_container_slot(eq)
            && target_slot < self.slots.len()
        {
            self.slots.swap(hand_slot, target_slot);
        }
    }

    /// Client-side prediction for `SET_CREATIVE_MODE_SLOT` (`1..=45`).
    pub fn predict_creative_slot(&mut self, slot: i16, item: TrackedItem) {
        if (1..=45).contains(&slot) {
            self.set_slot(slot as usize, item);
        }
    }

    /// Client-side prediction for `CONTAINER_CLICK` on player inventory (`window_id == 0`)
    /// so equipping Elytra / Leather Boots via inventory clicks stays in sync even when the
    /// server skips echoing matching `CONTAINER_SET_SLOT` packets (`is_in_sync`).
    pub fn predict_container_click(&mut self, window_id: i32, slot: i16, button: i8, mode: i32) {
        if window_id != 0 {
            return;
        }
        let idx = usize::try_from(slot).ok();
        match mode {
            // PICKUP (left/right click)
            0 => {
                if let Some(i) = idx
                    && i < self.slots.len()
                {
                    if button == 0 {
                        std::mem::swap(&mut self.slots[i], &mut self.cursor);
                    } else if button == 1 {
                        if self.cursor.is_empty() && !self.slots[i].is_empty() {
                            let take = self.slots[i].count.div_ceil(2);
                            let mut picked = self.slots[i].clone();
                            picked.count = take;
                            self.slots[i].count = self.slots[i].count.saturating_sub(take);
                            if self.slots[i].count == 0 {
                                self.slots[i] = TrackedItem::EMPTY;
                            }
                            self.cursor = picked;
                        } else if !self.cursor.is_empty() {
                            if self.slots[i].is_empty() {
                                let mut placed = self.cursor.clone();
                                placed.count = 1;
                                self.slots[i] = placed;
                                self.cursor.count = self.cursor.count.saturating_sub(1);
                                if self.cursor.count == 0 {
                                    self.cursor = TrackedItem::EMPTY;
                                }
                            } else if self.slots[i].item_id == self.cursor.item_id {
                                self.slots[i].count = self.slots[i].count.saturating_add(1);
                                self.cursor.count = self.cursor.count.saturating_sub(1);
                                if self.cursor.count == 0 {
                                    self.cursor = TrackedItem::EMPTY;
                                }
                            } else {
                                std::mem::swap(&mut self.slots[i], &mut self.cursor);
                            }
                        }
                    }
                }
            }
            // QUICK_MOVE (shift-click)
            1 => {
                if let Some(i) = idx
                    && i < self.slots.len()
                    && !self.slots[i].is_empty()
                {
                    if (Self::SLOT_HELMET..=Self::SLOT_BOOTS).contains(&i) {
                        // Unequip armor to first empty slot in 9..=44
                        if let Some(empty) = (9..=44).find(|&s| self.slots[s].is_empty()) {
                            self.slots.swap(i, empty);
                        }
                    } else if (9..=45).contains(&i) {
                        // Equip armor/elytra if target armor slot is empty
                        let eq = self.slots[i].equippable_slot.or_else(|| {
                            if self.slots[i].has_glider {
                                Some(2)
                            } else {
                                None
                            }
                        });
                        if let Some(eq_slot) = eq
                            && let Some(target) = Self::armor_container_slot(eq_slot)
                            && self.slots[target].is_empty()
                        {
                            self.slots.swap(i, target);
                        } else if i >= 36 && i <= 44 {
                            if let Some(empty) = (9..=35).find(|&s| self.slots[s].is_empty()) {
                                self.slots.swap(i, empty);
                            }
                        } else if (9..=35).contains(&i)
                            && let Some(empty) = (36..=44).find(|&s| self.slots[s].is_empty())
                        {
                            self.slots.swap(i, empty);
                        }
                    }
                }
            }
            // SWAP (hotbar keys 0..=8 or offhand 40)
            2 => {
                if let Some(i) = idx
                    && i < self.slots.len()
                {
                    let other = if (0..=8).contains(&button) {
                        Some(Self::HOTBAR_OFFSET + button as usize)
                    } else if button == 40 {
                        Some(Self::SLOT_OFFHAND)
                    } else {
                        None
                    };
                    if let Some(o) = other
                        && o < self.slots.len()
                    {
                        self.slots.swap(i, o);
                    }
                }
            }
            // THROW (Q / Ctrl+Q)
            4 => {
                if let Some(i) = idx
                    && i < self.slots.len()
                    && !self.slots[i].is_empty()
                {
                    if button == 1 || self.slots[i].count <= 1 {
                        self.slots[i] = TrackedItem::EMPTY;
                    } else {
                        self.slots[i].count -= 1;
                    }
                }
            }
            _ => {}
        }
    }
}

/// Complete per-player entity tracker (`CompensatedEntities`).
#[derive(Debug)]
pub struct CompensatedEntities {
    pub self_entity: PacketEntity,
    pub entity_map: FxHashMap<i32, PacketEntity>,
    pub server_positions: FxHashMap<i32, TrackerData>,
    pub entities_removed_this_tick: HashSet<i32>,
    pub server_player_vehicle: Option<i32>,
    pub has_sprinting_attribute_enabled: bool,
    pub self_tracked: TrackerData,
}

impl CompensatedEntities {
    #[must_use]
    pub fn new(self_id: i32, uuid: Uuid) -> Self {
        Self {
            self_entity: PacketEntity::new(
                self_id,
                Some(uuid),
                0,
                EntityKind::Player,
                Vec3d::ZERO,
                0.6,
                1.8,
            ),
            entity_map: FxHashMap::default(),
            server_positions: FxHashMap::default(),
            entities_removed_this_tick: HashSet::new(),
            server_player_vehicle: None,
            has_sprinting_attribute_enabled: false,
            self_tracked: TrackerData {
                pos: Vec3d::ZERO,
                yaw: 0.0,
                pitch: 0.0,
                entity_type_id: 0,
                last_transaction_hung: 0,
            },
        }
    }

    #[must_use]
    pub fn get_entity(&self, id: i32) -> Option<&PacketEntity> {
        if id == self.self_entity.entity_id {
            Some(&self.self_entity)
        } else {
            self.entity_map.get(&id)
        }
    }

    #[must_use]
    pub fn get_entity_mut(&mut self, id: i32) -> Option<&mut PacketEntity> {
        if id == self.self_entity.entity_id {
            Some(&mut self.self_entity)
        } else {
            self.entity_map.get_mut(&id)
        }
    }

    #[must_use]
    pub fn entity_in_control(&self) -> &PacketEntity {
        if let Some(vid) = self.self_entity.riding
            && let Some(v) = self.entity_map.get(&vid)
        {
            return v;
        }
        &self.self_entity
    }

    #[must_use]
    pub fn riding_entity(&self) -> Option<&PacketEntity> {
        self.self_entity
            .riding
            .and_then(|id| self.entity_map.get(&id))
    }

    pub fn tick_dashables(&mut self) {
        for e in self.entity_map.values_mut() {
            if e.dash_cooldown > 0 {
                e.dash_cooldown -= 1;
                if e.dash_cooldown == 0 {
                    e.is_dashing = false;
                }
            }
        }
    }

    pub fn tick_interpolations(&mut self, reliable: bool, last_tx_received: i32) {
        self.entities_removed_this_tick.clear();
        for e in self.entity_map.values_mut() {
            e.interpolation.tick(reliable, last_tx_received);
        }
    }

    pub fn remove_entity(&mut self, id: i32) {
        if let Some(removed) = self.entity_map.remove(&id) {
            for pid in removed.passengers {
                if let Some(p) = self.get_entity_mut(pid) {
                    p.riding = None;
                }
            }
        }
        self.entities_removed_this_tick.insert(id);
    }

    pub fn reset_for_respawn(&mut self, self_id: i32, uuid: Uuid, keep_attributes: bool) {
        let old_attrs = self.self_entity.attributes.clone();
        let old_op = self.self_entity.op_level;
        self.self_entity = PacketEntity::new(
            self_id,
            Some(uuid),
            0,
            EntityKind::Player,
            Vec3d::ZERO,
            0.6,
            1.8,
        );
        self.self_entity.op_level = old_op;
        if keep_attributes {
            self.self_entity.attributes = old_attrs;
        } else {
            self.has_sprinting_attribute_enabled = false;
        }
        self.server_player_vehicle = None;
    }
}
