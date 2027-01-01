//! GrimAC prediction engine core: `PhysicsState`, `UncertaintyHandler`,
//! `PointThreeEstimator`, `SneakingEstimator`, `GhostBlockDetector`,
//! `ModernInputTransformer`, `PlayerBaseTick`, and `MovementCheckRunner`.

pub mod engines;
pub mod ticker;

use std::collections::VecDeque;

use pumpkin_data::fluid::Fluid;
use pumpkin_data::item::Item;
use pumpkin_data::{BlockDirection, BlockStateId};
use pumpkin_util::version::JavaMinecraftVersion;

use crate::collisions::{BlockProperties, Collisions, effect_ids, riptide_velocity};
use crate::config::GrimConfig;
use crate::data::{
    LastInstance, MainSupportingBlockData, Movement, PacketStateData, Pose, PredictionComplete,
    PositionUpdate, StuckSpeed, VectorData, VectorType, VehicleData,
};
use crate::entities::{
    CompensatedEntities, CompensatedFireworks, CompensatedInventory, EntityKind,
};
use crate::latency::now_millis;
use crate::math::{Aabb, COLLISION_EPSILON, GrimMath, TrigHandler, Vec2f, Vec3d};
use crate::world::CompensatedWorld;

/// All physics/movement state owned by a player during prediction ticks.
#[derive(Debug, Clone)]
pub struct PhysicsState {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub last_x: f64,
    pub last_y: f64,
    pub last_z: f64,
    pub yaw: f32,
    pub pitch: f32,
    pub last_yaw: f32,
    pub last_pitch: f32,
    pub bounding_box: Aabb,
    pub client_velocity: Vec3d,
    pub start_tick_client_vel: Vec3d,
    pub actual_movement: Vec3d,
    pub predicted_velocity: VectorData,
    pub stuck_speed_multiplier: StuckSpeed,
    pub last_stuck_speed_multiplier: StuckSpeed,
    pub stuck_speed_multiplier_mask: u8,
    pub min_stuck_speed_multiplier_mask: u8,
    pub should_simulate_stuck_speed: bool,
    pub filter_mojang_stupidity: Vec3d,
    pub gravity: f64,
    pub friction: f32,
    pub speed: f64,
    pub fall_distance: f64,
    pub has_gravity: bool,
    pub player_entity_has_gravity: bool,
    pub on_ground: bool,
    pub last_on_ground: bool,
    pub client_claims_last_on_ground: bool,
    pub is_sneaking: bool,
    pub was_sneaking: bool,
    pub is_sprinting: bool,
    pub last_sprinting: bool,
    pub last_sprinting_for_speed: bool,
    pub is_flying: bool,
    pub can_fly: bool,
    pub was_flying: bool,
    pub is_swimming: bool,
    pub was_swimming: bool,
    pub is_climbing: bool,
    pub last_was_climbing: f64,
    pub can_swim_hop: bool,
    pub is_gliding: bool,
    pub was_gliding: bool,
    pub is_riptide_pose: bool,
    pub riptide_spin_attack_ticks: i32,
    pub powder_snow_frozen_ticks: i32,
    pub is_slow_movement: bool,
    pub is_in_bed: bool,
    pub last_in_bed: bool,
    pub bed_position: Option<Vec3d>,
    pub is_jumping: bool,
    pub last_jumping: bool,
    pub can_float_while_ridden: bool,
    pub server_opened_inventory_this_tick: bool,
    pub intersected_with_nether_portal: bool,
    pub touched_water_while_moving: bool,
    pub was_last_prediction_complete_checked: bool,
    pub could_skip_tick: bool,
    pub skipped_tick_in_actual_movement: bool,
    pub pose: Pose,
    pub last_pose: Pose,
    pub food: i32,
    pub depth_strider_level: f32,
    pub sneaking_speed_multiplier: f32,
    pub fly_speed: f32,
    pub was_touching_water: bool,
    pub was_was_touching_water: bool,
    pub was_touching_lava: bool,
    pub was_eye_in_water: bool,
    /// Current-tick `fluidOnEyes == WATER` (separate from 1-tick-lagged `was_eye_in_water` on `<= 26.3`).
    pub eye_in_water_current: bool,
    pub fluid_height_water: f64,
    pub fluid_height_lava: f64,
    pub eye_in_lava: bool,
    pub client_version: JavaMinecraftVersion,
    pub kb_point_three: bool,
    pub exp_point_three: bool,
    pub soft_horizontal_collision: bool,
    pub horizontal_collision: bool,
    pub vertical_collision: bool,
    pub client_controlled_vertical_collision: bool,
    pub main_supporting_block: MainSupportingBlockData,
    pub base_tick_addition: Vec3d,
    pub base_tick_water_pushing: Vec3d,
    pub base_tick_applied: Vec3d,
    pub min_attack_slow: i32,
    pub max_attack_slow: i32,
    pub on_ground_uncertain: bool,
    pub last_packet_was_ground_packet: bool,
    pub last_movement_was_003: bool,
    pub last_movement_was_unknown_003_reset: bool,
    pub was_003_vertically: bool,
    pub could_have_hidden_stuck_reset: bool,
    pub movement_this_tick: Vec<Movement>,
    pub final_movements_this_tick: Vec<Movement>,
    pub trig: TrigHandler,
    pub uncertainty: UncertaintyHandler,
    pub point_three: PointThreeEstimator,
    pub sneaking_estimator: SneakingEstimator,
}

impl Default for PhysicsState {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            last_x: 0.0,
            last_y: 0.0,
            last_z: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            last_yaw: 0.0,
            last_pitch: 0.0,
            bounding_box: Aabb::from_pos_size(0.0, 0.0, 0.0, 0.6, 1.8),
            client_velocity: Vec3d::ZERO,
            start_tick_client_vel: Vec3d::ZERO,
            actual_movement: Vec3d::ZERO,
            predicted_velocity: VectorData::new(Vec3d::ZERO, VectorType::Normal),
            stuck_speed_multiplier: StuckSpeed::NONE,
            last_stuck_speed_multiplier: StuckSpeed::NONE,
            stuck_speed_multiplier_mask: 0,
            min_stuck_speed_multiplier_mask: 0,
            should_simulate_stuck_speed: false,
            filter_mojang_stupidity: Vec3d::ZERO,
            gravity: 0.08,
            friction: 0.91,
            speed: 0.1,
            fall_distance: 0.0,
            has_gravity: true,
            player_entity_has_gravity: true,
            on_ground: false,
            last_on_ground: false,
            client_claims_last_on_ground: false,
            is_sneaking: false,
            was_sneaking: false,
            is_sprinting: false,
            last_sprinting: false,
            last_sprinting_for_speed: false,
            is_flying: false,
            can_fly: false,
            was_flying: false,
            is_swimming: false,
            was_swimming: false,
            is_climbing: false,
            last_was_climbing: 0.0,
            can_swim_hop: false,
            is_gliding: false,
            was_gliding: false,
            is_riptide_pose: false,
            riptide_spin_attack_ticks: 0,
            powder_snow_frozen_ticks: 0,
            is_slow_movement: false,
            is_in_bed: false,
            last_in_bed: false,
            bed_position: None,
            is_jumping: false,
            last_jumping: false,
            can_float_while_ridden: false,
            server_opened_inventory_this_tick: false,
            intersected_with_nether_portal: false,
            touched_water_while_moving: false,
            was_last_prediction_complete_checked: false,
            could_skip_tick: false,
            skipped_tick_in_actual_movement: false,
            pose: Pose::Standing,
            last_pose: Pose::Standing,
            food: 20,
            depth_strider_level: 0.0,
            sneaking_speed_multiplier: 0.3,
            fly_speed: 0.05,
            was_touching_water: false,
            was_was_touching_water: false,
            was_touching_lava: false,
            was_eye_in_water: false,
            eye_in_water_current: false,
            fluid_height_water: 0.0,
            fluid_height_lava: 0.0,
            eye_in_lava: false,
            client_version: JavaMinecraftVersion::V_26_4_1,
            kb_point_three: false,
            exp_point_three: false,
            soft_horizontal_collision: false,
            horizontal_collision: false,
            vertical_collision: false,
            client_controlled_vertical_collision: false,
            main_supporting_block: MainSupportingBlockData::AIR_OFF_GROUND,
            base_tick_addition: Vec3d::ZERO,
            base_tick_water_pushing: Vec3d::ZERO,
            base_tick_applied: Vec3d::ZERO,
            min_attack_slow: 0,
            max_attack_slow: 0,
            on_ground_uncertain: false,
            last_packet_was_ground_packet: false,
            last_movement_was_003: false,
            last_movement_was_unknown_003_reset: false,
            was_003_vertically: false,
            could_have_hidden_stuck_reset: false,
            movement_this_tick: Vec::with_capacity(8),
            final_movements_this_tick: Vec::new(),
            trig: TrigHandler::default(),
            uncertainty: UncertaintyHandler::default(),
            point_three: PointThreeEstimator::default(),
            sneaking_estimator: SneakingEstimator::default(),
        }
    }
}

impl PhysicsState {
    /// Modern 1.18.2+ / 26.4.1 movement threshold (`0.0002`).
    #[must_use]
    pub const fn movement_threshold(&self) -> f64 {
        0.0002
    }

    /// `GrimPlayer.isPointThree()` (`false` for all `>= 1.18.2` clients).
    #[must_use]
    pub const fn is_point_three(&self) -> bool {
        false
    }

    /// `GrimPlayer.canSkipTicks()` (`false` for all `>= 1.21.2` clients that send `CLIENT_TICK_END`).
    #[must_use]
    pub const fn can_skip_ticks(&self) -> bool {
        false
    }

    /// Whether the player is wearing leather boots (on foot, not in a vehicle) for powder snow.
    #[must_use]
    pub fn wearing_leather_boots(&self, inv: &CompensatedInventory, in_vehicle: bool) -> bool {
        !in_vehicle && inv.boots().item_id == Item::LEATHER_BOOTS.id
    }

    /// Effective `(width, height)` for the player or currently ridden vehicle (`GetBoundingBox`).
    #[must_use]
    pub fn entity_dimensions(&self, entities: &CompensatedEntities) -> (f32, f32) {
        if let Some(riding) = entities.riding_entity() {
            riding.scaled_dimensions()
        } else {
            let scale = entities.self_entity.attributes.scale.get() as f32;
            (self.pose.width() * scale, self.pose.height() * scale)
        }
    }

    /// `GetBoundingBox.getCollisionBoxForPlayer`: returns the ridden vehicle's collision box
    /// when mounted, or the player's scaled pose box when on foot.
    #[must_use]
    pub fn collision_box_for_player(
        &self,
        entities: &CompensatedEntities,
        x: f64,
        y: f64,
        z: f64,
    ) -> Aabb {
        let (w, h) = self.entity_dimensions(entities);
        Aabb::from_pos_size(x, y, z, w, h)
    }

    #[must_use]
    pub fn max_up_step(&self, entities: &CompensatedEntities) -> f32 {
        if let Some(riding) = entities.riding_entity() {
            match riding.kind {
                EntityKind::Boat => 0.0,
                EntityKind::HappyGhast => (riding.attributes.step_height.get() as f32).max(1.0_f32),
                _ => riding.attributes.step_height.get() as f32,
            }
        } else {
            entities.self_entity.attributes.step_height.get() as f32
        }
    }

    #[must_use]
    pub fn eye_heights(&self, entities: &CompensatedEntities) -> [f64; 3] {
        let scale = entities.self_entity.attributes.scale.get() as f32;
        let standing = (1.62_f32 * scale) as f64;
        let crouch = (1.27_f32 * scale) as f64;
        let swim = (0.4_f32 * scale) as f64;
        match self.pose {
            Pose::FallFlying | Pose::SpinAttack | Pose::Swimming => [swim, standing, crouch],
            Pose::NineCrouching | Pose::Crouching => [crouch, standing, swim],
            _ => [standing, crouch, swim],
        }
    }

    #[must_use]
    pub fn current_eye_height(&self, entities: &CompensatedEntities) -> f64 {
        let scale = entities.self_entity.attributes.scale.get() as f32;
        (self.pose.eye_height() * scale) as f64
    }

    /// Verbatim `GrimPlayer.canGlide()` checking 1.21.2+ `GLIDER` component across armor & offhand.
    #[must_use]
    pub fn can_glide(&self, inv: &CompensatedInventory) -> bool {
        let usable_glider = |item: &crate::entities::TrackedItem, expected_slot: Option<u8>| -> bool {
            if item.is_empty() || !item.has_glider {
                return false;
            }
            if item.max_damage > 0 && item.damage >= item.max_damage - 1 {
                return false;
            }
            match expected_slot {
                None => true,
                Some(req) => item.equippable_slot.is_none_or(|s| s == req),
            }
        };
        if usable_glider(inv.chestplate(), Some(2)) {
            return true;
        }
        if usable_glider(inv.helmet(), Some(3))
            || usable_glider(inv.leggings(), Some(1))
            || usable_glider(inv.boots(), Some(0))
        {
            return true;
        }
        let off = inv.off_hand();
        !off.is_empty()
            && off.has_glider
            && off.equippable_slot == Some(4)
            && (off.max_damage == 0 || off.damage < off.max_damage - 1)
    }

    pub fn add_movement_this_tick(&mut self, mv: Movement) {
        if self.movement_this_tick.len() >= 100 && self.movement_this_tick.len() >= 2 {
            let m1 = self.movement_this_tick.remove(0);
            let m2 = self.movement_this_tick.remove(0);
            self.movement_this_tick.insert(
                0,
                Movement {
                    from: m1.from,
                    to: m2.to,
                    axis_dependent_original_movement: None,
                },
            );
        }
        self.movement_this_tick.push(mv);
    }

    pub fn reset_stuck_speed(&mut self) {
        self.last_stuck_speed_multiplier = self.stuck_speed_multiplier;
        self.stuck_speed_multiplier = StuckSpeed::NONE;
    }

    #[must_use]
    pub fn is_ticking_reliably_for(&self, ticks: i32, camera_is_self: bool, in_vehicle: bool) -> bool {
        camera_is_self
            && (!self.can_skip_ticks()
                || in_vehicle
                || !self.uncertainty.last_point_three.has_occurred_since(ticks))
            && !self.uncertainty.last_vehicle_switch.has_occurred_since(1)
    }

    #[must_use]
    pub fn exempt_on_ground(&self, in_vehicle: bool, self_dead: bool) -> bool {
        in_vehicle
            || self.uncertainty.max_piston_x() != 0.0
            || self.uncertainty.max_piston_y() != 0.0
            || self.uncertainty.max_piston_z() != 0.0
            || self.uncertainty.is_step_movement
            || self.is_flying
            || self_dead
            || self.is_in_bed
            || self.last_in_bed
            || self.uncertainty.last_flying_status_change.has_occurred_since(30)
            || self.uncertainty.last_hard_colliding_lerping_entity.has_occurred_since(3)
            || self.uncertainty.is_or_was_near_glitchy_block
    }

    #[must_use]
    pub fn would_collision_result_flag_ground_spoof(
        &self,
        input_y: f64,
        collision_y: f64,
        in_vehicle: bool,
        self_dead: bool,
    ) -> bool {
        if self.exempt_on_ground(in_vehicle, self_dead) {
            return false;
        }
        if input_y == -crate::math::COLLISION_EPSILON
            && collision_y > -crate::math::COLLISION_EPSILON
            && collision_y <= 0.0
        {
            return false;
        }
        (input_y != collision_y && input_y < 0.0) != self.on_ground
    }
}

/// `UncertaintyHandler`.
#[derive(Debug, Clone)]
pub struct UncertaintyHandler {
    pub last_teleport_ticks: LastInstance,
    pub last_flying_ticks: LastInstance,
    pub last_flying_status_change: LastInstance,
    pub last_underwater_flying_hack: LastInstance,
    pub last_hard_colliding_lerping_entity: LastInstance,
    pub last_vehicle_switch: LastInstance,
    pub last_point_three: LastInstance,
    pub last_thirty_million_hard_border: LastInstance,
    pub stuck_on_edge: LastInstance,
    pub last_stuck_east: LastInstance,
    pub last_stuck_west: LastInstance,
    pub last_stuck_north: LastInstance,
    pub last_stuck_south: LastInstance,
    pub last_stuck_speed_multiplier_ticks: LastInstance,
    pub colliding_entities: VecDeque<i32>,
    pub riptide_entities: VecDeque<i32>,
    pub piston_x: VecDeque<f64>,
    pub piston_y: VecDeque<f64>,
    pub piston_z: VecDeque<f64>,
    pub slime_piston_bounces: Vec<BlockDirection>,
    pub is_step_movement: bool,
    pub is_stepping_on_slime: bool,
    pub was_stepping_on_slime: bool,
    pub is_stepping_on_bouncy_block: bool,
    pub was_stepping_on_bouncy_block: bool,
    pub is_stepping_on_honey: bool,
    pub is_stepping_on_ice: bool,
    pub is_stepping_near_bubble_column: bool,
    pub is_stepping_near_scaffolding: bool,
    pub is_stepping_near_shulker: bool,
    pub is_near_glitchy_block: bool,
    pub is_or_was_near_glitchy_block: bool,
    pub this_tick_slime_block_uncertainty: f64,
    pub next_tick_slime_block_uncertainty: f64,
    pub last_horizontal_offset: f64,
    pub last_vertical_offset: f64,
    pub x_negative_uncertainty: f64,
    pub x_positive_uncertainty: f64,
    pub y_negative_uncertainty: f64,
    pub y_positive_uncertainty: f64,
    pub z_negative_uncertainty: f64,
    pub z_positive_uncertainty: f64,
    pub fishing_rod_pull_box: Option<Aabb>,
}

impl Default for UncertaintyHandler {
    fn default() -> Self {
        Self {
            last_teleport_ticks: LastInstance::default(),
            last_flying_ticks: LastInstance::default(),
            last_flying_status_change: LastInstance::default(),
            last_underwater_flying_hack: LastInstance::default(),
            last_hard_colliding_lerping_entity: LastInstance::default(),
            last_vehicle_switch: LastInstance::default(),
            last_point_three: LastInstance::default(),
            last_thirty_million_hard_border: LastInstance::default(),
            stuck_on_edge: LastInstance::default(),
            last_stuck_east: LastInstance::default(),
            last_stuck_west: LastInstance::default(),
            last_stuck_north: LastInstance::default(),
            last_stuck_south: LastInstance::default(),
            last_stuck_speed_multiplier_ticks: LastInstance::default(),
            colliding_entities: VecDeque::from([0]),
            riptide_entities: VecDeque::from([0]),
            piston_x: VecDeque::from([0.0]),
            piston_y: VecDeque::from([0.0]),
            piston_z: VecDeque::from([0.0]),
            slime_piston_bounces: Vec::new(),
            is_step_movement: false,
            is_stepping_on_slime: false,
            was_stepping_on_slime: false,
            is_stepping_on_bouncy_block: false,
            was_stepping_on_bouncy_block: false,
            is_stepping_on_honey: false,
            is_stepping_on_ice: false,
            is_stepping_near_bubble_column: false,
            is_stepping_near_scaffolding: false,
            is_stepping_near_shulker: false,
            is_near_glitchy_block: false,
            is_or_was_near_glitchy_block: false,
            this_tick_slime_block_uncertainty: 0.0,
            next_tick_slime_block_uncertainty: 0.0,
            last_horizontal_offset: 0.0,
            last_vertical_offset: 0.0,
            x_negative_uncertainty: 0.0,
            x_positive_uncertainty: 0.0,
            y_negative_uncertainty: 0.0,
            y_positive_uncertainty: 0.0,
            z_negative_uncertainty: 0.0,
            z_positive_uncertainty: 0.0,
            fishing_rod_pull_box: None,
        }
    }
}

impl UncertaintyHandler {
    /// Start-of-tick boolean rotation matching `UncertaintyHandler.tick()` (`UncertaintyHandler.java:125-143`).
    /// Does NOT tick `LastInstance` timers — those tick at end-of-prediction (`tick_last_instances`).
    pub fn tick_start_of_tick(&mut self) {
        self.was_stepping_on_slime = self.is_stepping_on_slime;
        self.was_stepping_on_bouncy_block = self.is_stepping_on_bouncy_block;
        self.is_step_movement = false;
        self.is_stepping_on_slime = false;
        self.is_stepping_on_bouncy_block = false;
        self.is_stepping_on_honey = false;
        self.is_stepping_on_ice = false;
        self.is_stepping_near_bubble_column = false;
        self.is_stepping_near_scaffolding = false;
        self.is_stepping_near_shulker = false;
        self.is_or_was_near_glitchy_block = self.is_near_glitchy_block;
        self.is_near_glitchy_block = false;
        self.slime_piston_bounces.clear();
        self.fishing_rod_pull_box = None;
    }

    /// End-of-prediction timer advance matching `LastInstanceManager.java:24-27`.
    pub fn tick_last_instances(&mut self) {
        self.last_teleport_ticks.tick();
        self.last_flying_ticks.tick();
        self.last_flying_status_change.tick();
        self.last_underwater_flying_hack.tick();
        self.last_hard_colliding_lerping_entity.tick();
        self.last_vehicle_switch.tick();
        self.last_point_three.tick();
        self.last_thirty_million_hard_border.tick();
        self.stuck_on_edge.tick();
        self.last_stuck_east.tick();
        self.last_stuck_west.tick();
        self.last_stuck_north.tick();
        self.last_stuck_south.tick();
        self.last_stuck_speed_multiplier_ticks.tick();
    }

    pub fn tick(&mut self) {
        self.tick_start_of_tick();
        self.tick_last_instances();
    }

    /// Mirrors `UncertaintyHandler.checkForHardCollision` (boats, shulkers, happy ghasts, strider-on-strider).
    pub fn check_for_hard_collision(&mut self, player_bb: Aabb, _threshold: f64, entities: &CompensatedEntities) {
        let search = player_bb.expand_uniform(1.0);
        let riding_id = entities.self_entity.riding;
        let riding_kind = entities.riding_entity().map(|r| r.kind);
        let riding_boat = riding_kind == Some(EntityKind::Boat);
        let riding_strider = riding_kind == Some(EntityKind::Strider);
        for (id, e) in &entities.entity_map {
            if Some(*id) == riding_id || e.riding == riding_id && riding_id.is_some() {
                continue;
            }
            let hard = matches!(
                e.kind,
                EntityKind::Boat | EntityKind::Shulker | EntityKind::HappyGhast
            ) || (riding_strider && e.kind == EntityKind::Strider)
                || (riding_boat && e.is_living);
            if hard && e.possible_collision_boxes().is_collided(search) {
                self.last_hard_colliding_lerping_entity.reset();
                return;
            }
        }
    }

    pub fn push_piston(&mut self, x: f64, y: f64, z: f64) {
        if self.piston_x.len() >= 5 {
            self.piston_x.pop_front();
        }
        if self.piston_y.len() >= 5 {
            self.piston_y.pop_front();
        }
        if self.piston_z.len() >= 5 {
            self.piston_z.pop_front();
        }
        self.piston_x.push_back(x);
        self.piston_y.push_back(y);
        self.piston_z.push_back(z);
    }

    #[must_use]
    pub fn max_piston_x(&self) -> f64 {
        self.piston_x.iter().copied().fold(0.0, f64::max)
    }

    #[must_use]
    pub fn max_piston_y(&self) -> f64 {
        self.piston_y.iter().copied().fold(0.0, f64::max)
    }

    #[must_use]
    pub fn max_piston_z(&self) -> f64 {
        self.piston_z.iter().copied().fold(0.0, f64::max)
    }

    #[must_use]
    pub fn max_colliding(&self) -> i32 {
        self.colliding_entities.iter().copied().max().unwrap_or(0)
    }

    #[must_use]
    pub fn max_riptide(&self) -> i32 {
        self.riptide_entities.iter().copied().max().unwrap_or(0)
    }

    #[must_use]
    pub const fn influenced_by_bouncy_block(&self) -> bool {
        self.is_stepping_on_bouncy_block
            || self.was_stepping_on_bouncy_block
            || self.is_stepping_on_slime
            || self.was_stepping_on_slime
    }

    #[must_use]
    pub const fn influenced_by_slime(&self) -> bool {
        self.is_stepping_on_slime || self.was_stepping_on_slime
    }

    #[must_use]
    pub const fn was_affected_by_stuck_speed(&self) -> bool {
        self.last_stuck_speed_multiplier_ticks.has_occurred_since(5)
    }

    /// Exact cascading override logic from `UncertaintyHandler.getOffsetHorizontal`.
    #[must_use]
    pub fn offset_horizontal(&self, data: &VectorData, ps: &PhysicsState) -> f64 {
        let t = ps.movement_threshold();
        let explicit_003 = data.is_zero_point_zero_three || ps.last_movement_was_003;
        let new_vec_003 = ps.could_skip_tick && data.is_knockback;
        let either_003 = new_vec_003 || explicit_003;

        let mut pt3 = if new_vec_003 || ps.last_movement_was_unknown_003_reset {
            t
        } else {
            0.0
        };
        if explicit_003 {
            pt3 = 0.91 * 0.6 * (2.0 * t) + t;
        }
        if either_003 && (self.influenced_by_bouncy_block() || self.is_stepping_on_honey) {
            pt3 = 0.91 * 0.8 * (2.0 * t) + t;
        }
        if either_003 && self.is_stepping_on_ice {
            pt3 = 0.91 * 0.989 * (2.0 * t) + t;
        }
        if pt3 > t {
            pt3 *= 0.91 * 0.989;
        }
        if either_003 && (ps.last_on_ground || ps.is_flying) {
            pt3 = 0.91 * (2.0 * t) + t;
        }
        if either_003 && (ps.is_gliding || ps.was_gliding) {
            pt3 = 0.99 * (2.0 * t) + t;
        }
        if explicit_003 && ps.point_three.is_certainly_stuck_horizontally(ps, data) {
            pt3 = pt3.min(t);
        }
        pt3
    }

    /// Exact `UncertaintyHandler.getVerticalOffset`.
    #[must_use]
    pub fn offset_vertical(&self, data: &VectorData, ps: &PhysicsState) -> f64 {
        let t = ps.movement_threshold();
        if self.influenced_by_bouncy_block() && (ps.was_touching_water || ps.was_touching_lava) {
            return 0.06;
        }
        if self.last_flying_ticks.has_occurred_since(5)
            && data.vector.y.abs() < (4.5 * f64::from(ps.fly_speed) - 0.25)
        {
            return 0.06;
        }
        if data.is_trident {
            return 2.0 * t;
        }
        if ps.could_skip_tick && (data.is_knockback || ps.is_climbing) && !data.is_zero_point_zero_three {
            return t;
        }
        if ps.point_three.controls_vertical_movement(ps)
            && (data.is_zero_point_zero_three || ps.last_movement_was_003)
        {
            return 2.0 * t;
        }
        if ps.was_003_vertically || ps.on_ground_uncertain || ps.last_packet_was_ground_packet {
            return t;
        }
        0.0
    }

    /// Exact `UncertaintyHandler.reduceOffset` (`UncertaintyHandler.java:272-292`).
    /// On 1.18.2+ (`!isPointThree()`), bouncy blocks ALWAYS grant `-0.03` offset reduction (on foot AND in vehicles).
    #[must_use]
    pub fn reduce_offset(&self, mut offset: f64, _in_vehicle: bool, rideable_boost_active: bool) -> f64 {
        if self.last_hard_colliding_lerping_entity.has_occurred_since(3) {
            offset -= 1.2;
        }
        if self.is_or_was_near_glitchy_block {
            offset -= 0.25;
        }
        if self.influenced_by_bouncy_block() {
            offset -= 0.03;
        }
        if rideable_boost_active {
            offset -= 0.01;
        }
        offset.max(0.0)
    }

    pub fn zero_axis_uncertainties(&mut self) {
        self.x_negative_uncertainty = 0.0;
        self.x_positive_uncertainty = 0.0;
        self.y_negative_uncertainty = 0.0;
        self.y_positive_uncertainty = 0.0;
        self.z_negative_uncertainty = 0.0;
        self.z_positive_uncertainty = 0.0;
    }
}

/// `PointThreeEstimator` tracking nearby block-change uncertainty.
#[derive(Debug, Clone)]
pub struct PointThreeEstimator {
    pub is_near_fluid: bool,
    pub is_near_climbable: bool,
    pub is_near_horiz_flow: bool,
    pub is_near_vert_flow: bool,
    pub is_near_bubble: bool,
    pub is_gliding: bool,
    pub is_pushing: bool,
    pub head_hitter: bool,
    pub gravity_changed: bool,
    pub was_always_certain: bool,
    pub max_positive_levitation: i32,
    pub min_negative_levitation: i32,
    pub stuck_horizontally: bool,
    pub stuck_vertically: bool,
}

impl Default for PointThreeEstimator {
    fn default() -> Self {
        Self {
            is_near_fluid: false,
            is_near_climbable: false,
            is_near_horiz_flow: false,
            is_near_vert_flow: false,
            is_near_bubble: false,
            is_gliding: false,
            is_pushing: false,
            head_hitter: false,
            gravity_changed: false,
            was_always_certain: true,
            max_positive_levitation: i32::MIN,
            min_negative_levitation: i32::MAX,
            stuck_horizontally: false,
            stuck_vertically: false,
        }
    }
}

impl PointThreeEstimator {
    #[must_use]
    pub const fn can_predict_next_vertical_movement(&self) -> bool {
        !self.gravity_changed
            && self.max_positive_levitation == i32::MIN
            && self.min_negative_levitation == i32::MAX
    }

    #[must_use]
    pub fn controls_vertical_movement(&self, ps: &PhysicsState) -> bool {
        self.is_near_fluid
            || self.is_near_climbable
            || self.is_near_horiz_flow
            || self.is_near_vert_flow
            || self.is_near_bubble
            || self.is_gliding
            || ps.kb_point_three
            || ps.exp_point_three
            || ps.uncertainty.influenced_by_bouncy_block()
    }

    #[must_use]
    pub const fn is_certainly_stuck_horizontally(&self, ps: &PhysicsState, data: &VectorData) -> bool {
        self.stuck_horizontally
            || (ps.min_stuck_speed_multiplier_mask != 0 && data.stuck_speed_multiplier.x < 1.0)
    }

    #[must_use]
    pub fn is_certainly_stuck_vertically(&self, ps: &PhysicsState, data: &VectorData) -> bool {
        (self.stuck_vertically
            || (ps.min_stuck_speed_multiplier_mask != 0 && data.stuck_speed_multiplier.y < 1.0))
            && !self.controls_vertical_movement(ps)
            && self.can_predict_next_vertical_movement()
    }

    #[must_use]
    pub fn horizontal_fluid_uncertainty(&self, data: &VectorData) -> f64 {
        if self.is_near_horiz_flow && data.is_zero_point_zero_three {
            0.028
        } else {
            0.0
        }
    }

    #[must_use]
    pub fn vertical_fluid_uncertainty(&self, data: &VectorData) -> f64 {
        if (self.is_near_bubble || self.is_near_vert_flow) && data.is_zero_point_zero_three {
            0.028
        } else {
            0.0
        }
    }

    #[must_use]
    pub fn vertical_bubble_uncertainty(&self, data: &VectorData) -> f64 {
        if self.is_near_bubble && data.is_zero_point_zero_three {
            0.35
        } else {
            0.0
        }
    }

    /// Preserves GrimAC's levitation formula verbatim (`0.05 * (amp + 1) - y * 0.2`).
    #[must_use]
    pub fn positive_levitation(&self, y: f64) -> f64 {
        if self.max_positive_levitation == i32::MIN {
            y
        } else {
            0.05 * f64::from(self.max_positive_levitation + 1) - y * 0.2
        }
    }

    #[must_use]
    pub fn negative_levitation(&self, y: f64) -> f64 {
        if self.min_negative_levitation == i32::MAX {
            y
        } else {
            0.05 * f64::from(self.min_negative_levitation + 1) - y * 0.2
        }
    }

    #[must_use]
    pub fn additional_vertical_uncertainty(
        &mut self,
        data: &VectorData,
        ps: &PhysicsState,
        entities: &CompensatedEntities,
    ) -> f64 {
        let in_vehicle = entities.self_entity.riding.is_some();
        if in_vehicle {
            return 0.0;
        }
        let fluid_addition = if data.is_zero_point_zero_three { 0.014 } else { 0.0 };
        if self.head_hitter {
            self.was_always_certain = false;
            return -data.vector.y.max(0.0) - 0.1 - fluid_addition;
        }
        if !data.is_zero_point_zero_three {
            return 0.0;
        }

        let stuck = self.is_certainly_stuck_vertically(ps, data);
        let stuck_y = if stuck { data.stuck_speed_multiplier.y } else { 1.0 };
        let min_movement = 0.003_f64;
        let threshold = ps.movement_threshold();
        let levitation = entities.self_entity.potion_amplifier(effect_ids::LEVITATION);
        let has_slow_falling = entities.self_entity.has_potion(effect_ids::SLOW_FALLING);
        let base_gravity = entities.self_entity.attributes.gravity.get();
        let air_drag = f64::from(BlockProperties::modified_air_drag(
            0.98_f32,
            entities.self_entity.attributes.air_drag_modifier.get() as f32,
        ));

        let mut y_vel = data.vector.y;
        let mut max_y_traveled = 0.0_f64;
        let mut first = true;
        for _ in 0..32 {
            if y_vel.abs() < min_movement {
                y_vel = 0.0;
            }
            if !first {
                max_y_traveled += y_vel * stuck_y;
            }
            if !first && y_vel == 0.0 {
                break;
            }
            first = false;

            let mut next_y = if stuck { 0.0 } else { y_vel };
            if let Some(amp) = levitation {
                next_y += (0.05 * f64::from(amp + 1) - next_y) * 0.2;
            } else if ps.has_gravity {
                let g = BlockProperties::effective_gravity(next_y, base_gravity, has_slow_falling);
                next_y -= g;
            }
            y_vel = next_y * air_drag;
            if y_vel == 0.0 {
                break;
            }
            if (max_y_traveled + data.vector.y).abs() >= threshold {
                break;
            }
        }
        if max_y_traveled != 0.0 {
            self.was_always_certain = false;
        }
        max_y_traveled
    }

    /// Port of `PointThreeEstimator.determineCanSkipTick` (`PointThreeEstimator.java:348-412`).
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn determine_can_skip_tick(
        &self,
        ps: &mut PhysicsState,
        speed: f32,
        init: &[VectorData],
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        inv: &CompensatedInventory,
        did_last_movement_include_position: bool,
        config: &GrimConfig,
    ) -> bool {
        if !ps.can_skip_ticks()
            && did_last_movement_include_position
            && !ps.uncertainty.is_stepping_on_slime
        {
            return false;
        }
        if entities.self_entity.riding.is_some() {
            return false;
        }
        if self.is_near_climbable || self.is_pushing {
            return true;
        }

        let threshold = ps.movement_threshold();
        let wearing_boots = ps.wearing_leather_boots(inv, false);
        let mut stuck_mults = Vec::with_capacity(5);
        stuck_mults.push(ps.stuck_speed_multiplier);
        if !config.force_stuck_speed
            || (ps.should_simulate_stuck_speed && ps.min_stuck_speed_multiplier_mask == 0)
        {
            if ps.stuck_speed_multiplier.index != StuckSpeed::NONE.index {
                stuck_mults.push(StuckSpeed::NONE);
            }
        }
        if ps.should_simulate_stuck_speed {
            for mult in StuckSpeed::all_non_none() {
                if (ps.stuck_speed_multiplier_mask & mult.index) != 0
                    && mult.index != ps.stuck_speed_multiplier.index
                {
                    stuck_mults.push(mult);
                }
            }
        }

        let controls_vert = self.controls_vertical_movement(ps);
        let step_h = ps.max_up_step(entities);
        let mut minimum = f64::MAX;
        for data in init {
            let to_zero = engines::PredictionEngine::handle_starting_velocity_uncertainty(
                ps,
                data,
                Vec3d::ZERO,
                world,
                entities,
                wearing_boots,
                config.force_stuck_speed,
            );
            for mult in &stuck_mults {
                let movement = to_zero.mul_components(mult.x, mult.y, mult.z);
                let mut dummy_step = false;
                let (coll, _) = Collisions::collide_ex(
                    world,
                    ps.bounding_box,
                    Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                    movement,
                    movement,
                    f64::NEG_INFINITY,
                    step_h,
                    ps.last_on_ground,
                    false,
                    ps.is_sneaking,
                    wearing_boots,
                    ps.fall_distance,
                    false,
                    false,
                    ps.client_version,
                    &mut dummy_step,
                    |_, _, _| false,
                );
                let min_horiz = (coll.x.hypot(coll.z)
                    - f64::from(speed) * mult.x.max(mult.z))
                .max(0.0);
                let forced_no_003 = data.is_explosion || data.is_knockback;
                let y_comp = if (!forced_no_003 && ps.last_on_ground) || controls_vert {
                    0.0
                } else {
                    coll.y.abs()
                };
                let len = y_comp.hypot(min_horiz);
                minimum = minimum.min(len);
                if minimum < threshold {
                    return true;
                }
            }
        }
        minimum < threshold
    }

    /// Mirrors `PointThreeEstimator.handleChangeBlock` (`PointThreeEstimator.java:136-199`)
    /// when a block near the player updates. Returns `true` if a solid block changed inside the
    /// player's 0.03 envelope so callers can mark `last_point_three` / `could_skip_tick`.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_change_block(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        state_id: BlockStateId,
        ps: &PhysicsState,
        world: &CompensatedWorld,
        inv: &CompensatedInventory,
        entities: &CompensatedEntities,
    ) -> bool {
        let in_vehicle = entities.self_entity.riding.is_some();
        let t = ps.movement_threshold();
        let scale = entities.self_entity.attributes.scale.get() as f32;
        let normal_box = Aabb::from_pos_size(ps.x, ps.y, ps.z, 0.6 * scale, 1.8 * scale);
        let block_unit = Aabb::unit_at(x, y, z);
        let col_t = (t * 2.0) as f32;
        let pt3_box = Aabb::from_pos_size(
            ps.x,
            ps.y - t,
            ps.z,
            0.6 * scale + col_t,
            1.8 * scale + col_t,
        );
        if !pt3_box.is_intersected(block_unit)
            && !normal_box.expand(t, t, t).is_intersected(block_unit)
        {
            return false;
        }

        let st = state_id.to_state();
        let b = state_id.to_block();
        let pos = pumpkin_util::math::position::BlockPos::new(x, y, z);
        let mut has_collision = false;
        let slightly_expanded = normal_box.expand(t, 0.0, t);
        let shifted_up = slightly_expanded.offset(0.0, t, 0.0);
        if !st.is_air() {
            for shape in st.get_block_collision_shapes_at(&pos) {
                has_collision = true;
                let bb = Aabb::from_pumpkin(shape).offset(f64::from(x), f64::from(y), f64::from(z));
                if !slightly_expanded.is_intersected(bb) && shifted_up.is_intersected(bb) {
                    self.head_hitter = true;
                }
            }
        }

        if st.is_liquid() || st.is_waterlogged() {
            self.is_near_fluid = true;
            let flow = world.get_fluid_flow_versioned(x, y, z, ps.client_version);
            if flow.x != 0.0 || flow.z != 0.0 {
                self.is_near_horiz_flow = true;
            }
            if flow.y != 0.0 {
                self.is_near_vert_flow = true;
            }
        }
        if b.name == "bubble_column" {
            self.is_near_bubble = true;
        }
        let wearing_boots = ps.wearing_leather_boots(inv, in_vehicle);
        if !in_vehicle
            && (Collisions::is_climbable_block(b.name)
                || (wearing_boots && b.name == "powder_snow")
                || Collisions::trapdoor_usable_as_ladder(world, x, y, z, b, state_id))
            && pt3_box.is_intersected(block_unit)
        {
            self.is_near_climbable = true;
        }
        has_collision && pt3_box.is_intersected(block_unit)
    }

    pub fn end_of_tick(
        &mut self,
        ps: &PhysicsState,
        world: &CompensatedWorld,
        inv: &CompensatedInventory,
        entities: &CompensatedEntities,
    ) {
        let t = ps.movement_threshold();
        let in_vehicle = entities.self_entity.riding.is_some();
        let scale = entities.self_entity.attributes.scale.get() as f32;
        let wearing_boots = ps.wearing_leather_boots(inv, in_vehicle);

        // Head-hitter detection matching `PointThreeEstimator.endOfTickTick`.
        self.head_hitter = false;
        let heights: &[f32] = if ps.skipped_tick_in_actual_movement {
            &[0.6_f32, 1.5_f32, 1.8_f32]
        } else {
            &[ps.pose.height()]
        };
        for &h in heights {
            let head_bb = Aabb::from_pos_size(
                ps.x,
                ps.y + f64::from(h * scale - 0.01_f32),
                ps.z,
                0.6_f32 * scale,
                0.01_f32,
            );
            let mut dummy_step = false;
            let (res, _) = Collisions::collide_ex(
                world,
                head_bb,
                Vec3d::new(ps.x, ps.y, ps.z),
                Vec3d::new(0.0, t, 0.0),
                Vec3d::new(0.0, t, 0.0),
                0.0,
                0.0,
                false,
                false,
                ps.is_sneaking,
                wearing_boots,
                ps.fall_distance,
                in_vehicle,
                true,
                ps.client_version,
                &mut dummy_step,
                |_, _, _| false,
            );
            if res.y != t {
                self.head_hitter = true;
                break;
            }
        }

        let probe = Aabb::from_pos_size(
            ps.x,
            ps.y - t,
            ps.z,
            0.6_f32 * scale + 2.0 * t as f32,
            1.8_f32 * scale + 2.0 * t as f32,
        );
        self.is_near_fluid = false;
        self.is_near_horiz_flow = false;
        self.is_near_vert_flow = false;
        self.is_near_bubble = false;
        let mut near_climb = false;
        for bp in probe.between_closed() {
            let sid = world.get_block_state_id(bp.0.x, bp.0.y, bp.0.z);
            let st = sid.to_state();
            if st.is_air() {
                continue;
            }
            let b = sid.to_block();
            if st.is_liquid() || st.is_waterlogged() {
                self.is_near_fluid = true;
                let flow = world.get_fluid_flow_versioned(bp.0.x, bp.0.y, bp.0.z, ps.client_version);
                if flow.x != 0.0 || flow.z != 0.0 {
                    self.is_near_horiz_flow = true;
                }
                if flow.y != 0.0 {
                    self.is_near_vert_flow = true;
                }
            }
            if b.name == "bubble_column" {
                self.is_near_bubble = true;
            }
            if !near_climb
                && (Collisions::is_climbable_block(b.name)
                    || (wearing_boots && b.name == "powder_snow")
                    || Collisions::trapdoor_usable_as_ladder(world, bp.0.x, bp.0.y, bp.0.z, b, sid))
            {
                near_climb = true;
            }
        }
        self.is_near_climbable = near_climb;
        self.gravity_changed = false;
        self.max_positive_levitation = i32::MIN;
        self.min_negative_levitation = i32::MAX;
        self.was_always_certain = true;
        self.is_pushing = false;
        self.is_gliding = ps.is_gliding;
    }
}

/// `SneakingEstimator` (`SneakingEstimator.java:40-107`).
#[derive(Debug, Clone, Default)]
pub struct SneakingEstimator {
    pub hidden_min_x: f64,
    pub hidden_max_x: f64,
    pub hidden_min_z: f64,
    pub hidden_max_z: f64,
    pub possible: Vec<(Vec3d, bool, bool, bool)>,
}

impl SneakingEstimator {
    pub fn store_possible_velocities(&mut self, candidates: &[VectorData]) {
        self.possible.clear();
        self.possible.reserve(candidates.len());
        for d in candidates {
            self.possible.push((d.vector, d.is_jump, d.is_knockback, d.is_explosion));
        }
    }

    pub fn update(&mut self, ps: &PhysicsState, checked: bool) {
        if !checked {
            return;
        }
        // Exact `SneakingEstimator.java:53-57`: `gliding > water > lava > friction`
        let true_friction = if ps.is_gliding {
            1.0_f64
        } else if ps.was_touching_water {
            0.96_f64
        } else if ps.was_touching_lava {
            0.5_f64
        } else {
            f64::from(ps.friction)
        };
        if !ps.uncertainty.stuck_on_edge.has_occurred_since(0) {
            self.hidden_min_x = 0.0;
            self.hidden_max_x = 0.0;
            self.hidden_min_z = 0.0;
            self.hidden_max_z = 0.0;
            return;
        }
        let pred = &ps.predicted_velocity;
        let stuck_wn = ps.uncertainty.last_stuck_west.has_occurred_since(0)
            || ps.uncertainty.last_stuck_north.has_occurred_since(0);
        let stuck_es = ps.uncertainty.last_stuck_east.has_occurred_since(0)
            || ps.uncertainty.last_stuck_south.has_occurred_since(0);
        for &(vec, is_jump, is_kb, is_exp) in &self.possible {
            if is_jump == pred.is_jump && is_kb == pred.is_knockback && is_exp == pred.is_explosion {
                if stuck_wn {
                    self.hidden_min_x = self.hidden_min_x.min(vec.x);
                    self.hidden_min_z = self.hidden_min_z.min(vec.z);
                }
                if stuck_es {
                    self.hidden_max_x = self.hidden_max_x.max(vec.x);
                    self.hidden_max_z = self.hidden_max_z.max(vec.z);
                }
            }
        }
        self.hidden_min_x = (self.hidden_min_x * true_friction).min(-0.15);
        self.hidden_max_x = (self.hidden_max_x * true_friction).max(0.15);
        self.hidden_min_z = (self.hidden_min_z * true_friction).min(-0.15);
        self.hidden_max_z = (self.hidden_max_z * true_friction).max(0.15);
        if !ps.uncertainty.last_stuck_west.has_occurred_since(0) {
            self.hidden_min_x = 0.0;
        }
        if !ps.uncertainty.last_stuck_east.has_occurred_since(0) {
            self.hidden_max_x = 0.0;
        }
        if !ps.uncertainty.last_stuck_north.has_occurred_since(0) {
            self.hidden_min_z = 0.0;
        }
        if !ps.uncertainty.last_stuck_south.has_occurred_since(0) {
            self.hidden_max_z = 0.0;
        }
    }
}

/// Input transformer dispatch matching InputTransformer.getTransformer:
/// 1.7..=1.13.2 -> FloatInputTransformer, 1.14..=1.21.4 -> DoubleInputTransformer,
/// 1.21.5+ -> ModernInputTransformer.
pub struct ModernInputTransformer;

impl ModernInputTransformer {
    /// GrimMath.sqrt(float) = (float) Math.sqrt((double) value).
    #[must_use]
    fn grim_sqrt(value: f32) -> f32 {
        (f64::from(value).sqrt()) as f32
    }

    /// `ModernInputTransformer.getItemUseSpeedMultiplier` (1.21.11+ `USE_EFFECTS` component).
    #[must_use]
    pub fn item_use_speed_multiplier(
        client_version: JavaMinecraftVersion,
        inv: &CompensatedInventory,
        hand: crate::data::Hand,
    ) -> f32 {
        if client_version < JavaMinecraftVersion::V_1_21_11 {
            return 0.2_f32;
        }
        let item = match hand {
            crate::data::Hand::MainHand => inv.held_item(),
            crate::data::Hand::OffHand => inv.off_hand(),
        };
        item.use_effects_speed_multiplier.unwrap_or(0.2_f32)
    }

    /// `ModernInputTransformer.modifyInput` (1.21.5+), also used by `PacketPlayerSteer`.
    #[must_use]
    pub fn modify_input(
        move_vector: Vec2f,
        is_slow_movement: bool,
        sneaking_speed_multiplier: f32,
        is_slowed_by_item: bool,
        in_vehicle: bool,
        item_use_speed_multiplier: f32,
    ) -> Vec2f {
        let mut v = move_vector;
        if v.length_sq() != 0.0_f32 {
            v = v.scale(0.98_f32);
            if is_slowed_by_item && !in_vehicle {
                v = v.scale(item_use_speed_multiplier);
            }
            if is_slow_movement {
                v = v.scale(sneaking_speed_multiplier);
            }
            // modifyInputSpeedForSquareMovement
            let length = v.length();
            if length > 0.0_f32 {
                let multiplied = v.scale(1.0_f32 / length);
                let x = multiplied.x.abs();
                let z = multiplied.y.abs();
                let additional = if z > x { x / z } else { z / x };
                let distance = Self::grim_sqrt(1.0_f32 + additional * additional);
                let min = (length * distance).min(1.0_f32);
                v = multiplied.scale(min);
            }
        }
        v
    }

    /// ModernInputTransformer.transformInputsToVector (1.21.5+).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    fn modern_transform(
        sideways: f32,
        _vertical: f32,
        forward: f32,
        is_slow_movement: bool,
        sneaking_speed_multiplier: f32,
        is_slowed_by_item: bool,
        in_vehicle: bool,
        item_use_speed_multiplier: f32,
    ) -> Vec3d {
        let move_vector = Vec2f::new(sideways, forward).normalized();
        let v = Self::modify_input(
            move_vector,
            is_slow_movement,
            sneaking_speed_multiplier,
            is_slowed_by_item,
            in_vehicle,
            item_use_speed_multiplier,
        );
        Vec3d::new(f64::from(v.x), 0.0, f64::from(v.y))
    }

    /// DoubleInputTransformer.transformInputsToVector (1.14 - 1.21.4).
    #[must_use]
    fn double_transform(
        sideways: f32,
        _vertical: f32,
        forward: f32,
        is_slow_movement: bool,
        sneaking_speed_multiplier: f32,
        is_slowed_by_item: bool,
        client_version: JavaMinecraftVersion,
    ) -> Vec3d {
        let mut best_x = if is_slow_movement {
            sideways * sneaking_speed_multiplier
        } else {
            sideways.clamp(-1.0_f32, 1.0_f32)
        };
        let mut best_z = if is_slow_movement {
            forward * sneaking_speed_multiplier
        } else {
            forward.clamp(-1.0_f32, 1.0_f32)
        };
        if is_slowed_by_item {
            best_x *= 0.2_f32;
            best_z *= 0.2_f32;
        }
        let mut x = f64::from(best_x) * f64::from(0.98_f32);
        let mut z = f64::from(best_z) * f64::from(0.98_f32);
        // Simulate float rounding imprecision
        x = f64::from(x as f32);
        z = f64::from(z as f32);
        let length_squared = x * x + z * z;
        if length_squared > 1.0 {
            let d0 = if client_version < JavaMinecraftVersion::V_1_17 {
                f64::from((length_squared.sqrt()) as f32)
            } else {
                length_squared.sqrt()
            };
            x /= d0;
            z /= d0;
        }
        Vec3d::new(x, 0.0, z)
    }

    /// FloatInputTransformer.transformInputsToVector (1.7 - 1.13.2).
    #[must_use]
    fn float_transform(
        sideways: f32,
        _vertical: f32,
        forward: f32,
        is_slow_movement: bool,
        sneaking_speed_multiplier: f32,
        is_slowed_by_item: bool,
    ) -> Vec3d {
        let mut best_x = if is_slow_movement {
            sideways * sneaking_speed_multiplier
        } else {
            sideways.clamp(-1.0_f32, 1.0_f32)
        };
        let mut best_z = if is_slow_movement {
            forward * sneaking_speed_multiplier
        } else {
            forward.clamp(-1.0_f32, 1.0_f32)
        };
        if is_slowed_by_item {
            best_x *= 0.2_f32;
            best_z *= 0.2_f32;
        }
        best_x *= 0.98_f32;
        best_z *= 0.98_f32;
        Vec3d::new(f64::from(best_x), 0.0, f64::from(best_z))
    }

    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn transform_inputs_to_vector_versioned(
        sideways: f32,
        vertical: f32,
        forward: f32,
        is_slow_movement: bool,
        sneaking_speed_multiplier: f32,
        is_slowed_by_item: bool,
        in_vehicle: bool,
        client_version: JavaMinecraftVersion,
        item_use_speed_multiplier: f32,
    ) -> Vec3d {
        if client_version <= JavaMinecraftVersion::V_1_13_2 {
            Self::float_transform(
                sideways,
                vertical,
                forward,
                is_slow_movement,
                sneaking_speed_multiplier,
                is_slowed_by_item,
            )
        } else if client_version <= JavaMinecraftVersion::V_1_21_4 {
            Self::double_transform(
                sideways,
                vertical,
                forward,
                is_slow_movement,
                sneaking_speed_multiplier,
                is_slowed_by_item,
                client_version,
            )
        } else {
            Self::modern_transform(
                sideways,
                vertical,
                forward,
                is_slow_movement,
                sneaking_speed_multiplier,
                is_slowed_by_item,
                in_vehicle,
                item_use_speed_multiplier,
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn transform_inputs_to_vector(
        sideways: f32,
        vertical: f32,
        forward: f32,
        is_slow_movement: bool,
        sneaking_speed_multiplier: f32,
        is_slowed_by_item: bool,
        in_vehicle: bool,
    ) -> Vec3d {
        Self::transform_inputs_to_vector_versioned(
            sideways,
            vertical,
            forward,
            is_slow_movement,
            sneaking_speed_multiplier,
            is_slowed_by_item,
            in_vehicle,
            JavaMinecraftVersion::V_26_4_1,
            0.2_f32,
        )
    }

    #[must_use]
    pub fn movement_result_from_input_versioned(
        input: Vec3d,
        speed: f32,
        yaw: f32,
        trig: &TrigHandler,
        client_version: JavaMinecraftVersion,
    ) -> Vec3d {
        if client_version <= JavaMinecraftVersion::V_1_13_2 {
            let mut sideways = input.x as f32;
            let mut vertical = input.y as f32;
            let mut forward = input.z as f32;
            let mut length_squared = sideways * sideways + vertical * vertical + forward * forward;
            if length_squared >= 1.0E-4_f32 {
                length_squared = Self::grim_sqrt(length_squared);
                if length_squared < 1.0_f32 {
                    length_squared = 1.0_f32;
                }
                length_squared = speed / length_squared;
                sideways *= length_squared;
                vertical *= length_squared;
                forward *= length_squared;
                let yaw_radians = GrimMath::movement_input_yaw_radians(yaw, client_version);
                let sin = trig.sin(yaw_radians);
                let cos = trig.cos(yaw_radians);
                Vec3d::new(
                    f64::from(sideways * cos - forward * sin),
                    f64::from(vertical),
                    f64::from(forward * cos + sideways * sin),
                )
            } else {
                Vec3d::ZERO
            }
        } else {
            let yaw_rad = GrimMath::radians(yaw);
            let sin = f64::from(trig.sin(yaw_rad));
            let cos = f64::from(trig.cos(yaw_rad));
            let s = input.x * f64::from(speed);
            let f = input.z * f64::from(speed);
            Vec3d::new(s * cos - f * sin, input.y * f64::from(speed), f * cos + s * sin)
        }
    }

    #[must_use]
    pub fn movement_result_from_input(
        input: Vec3d,
        speed: f32,
        yaw: f32,
        trig: &TrigHandler,
    ) -> Vec3d {
        Self::movement_result_from_input_versioned(
            input,
            speed,
            yaw,
            trig,
            JavaMinecraftVersion::V_26_4_1,
        )
    }
}

/// `PlayerBaseTick` (`1.21.4..=26.4.1` fluid interaction, swimming, slow movement, corner push, pose update).
pub struct PlayerBaseTick;

impl PlayerBaseTick {
    pub fn do_base_tick(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        inv: &CompensatedInventory,
        packet_state: &mut PacketStateData,
    ) {
        packet_state.tick_ends_since_base_tick = 0;
        ps.base_tick_addition = Vec3d::ZERO;
        ps.base_tick_water_pushing = Vec3d::ZERO;
        ps.base_tick_applied = Vec3d::ZERO;
        // Keep `bounding_box` synchronized to `(last_x, last_y, last_z)` before fluid/corner/collision checks
        // even immediately after exempt ticks (flying, spectator, bed, or unsupported vehicles).
        ps.bounding_box = ps.collision_box_for_player(entities, ps.last_x, ps.last_y, ps.last_z);

        if ps.is_flying && ps.is_sneaking && entities.self_entity.riding.is_none() {
            let add_y = f64::from(ps.fly_speed * -3.0_f32);
            ps.client_velocity.y += add_y;
            ps.base_tick_addition.y += add_y;
            ps.base_tick_applied.y += add_y;
        }

        ps.was_was_touching_water = ps.was_touching_water;
        Self::update_fluid_interaction(ps, world, entities);
        Self::update_swimming(ps, world, entities);

        if ps.was_touching_lava && ps.client_version < JavaMinecraftVersion::V_26_4 {
            ps.fall_distance *= 0.5;
        }

        if ps.was_touching_water && ps.is_sneaking && !ps.is_flying && entities.self_entity.riding.is_none() {
            let add_y = -0.04_f32 as f64;
            ps.client_velocity.y += add_y;
            ps.base_tick_addition.y += add_y;
            ps.base_tick_applied.y += add_y;
        }

        ps.last_pose = ps.pose;

        let in_vehicle = entities.self_entity.riding.is_some();
        let wearing_boots = ps.wearing_leather_boots(inv, in_vehicle);
        ps.is_slow_movement = if in_vehicle {
            false
        } else {
            (!ps.was_flying
                && !ps.is_swimming
                && Self::can_enter_pose_at(
                    ps,
                    world,
                    entities,
                    wearing_boots,
                    Pose::Crouching,
                    ps.last_x,
                    ps.last_y,
                    ps.last_z,
                )
                && (ps.was_sneaking
                    || (!ps.is_in_bed
                        && !Self::can_enter_pose_at(
                            ps,
                            world,
                            entities,
                            wearing_boots,
                            Pose::Standing,
                            ps.last_x,
                            ps.last_y,
                            ps.last_z,
                        ))))
                || ((ps.pose == Pose::Swimming || (!ps.is_gliding && ps.pose == Pose::FallFlying))
                    && !ps.was_touching_water)
        };

        // Corner suffocation push-out (`PlayerBaseTick.moveTowardsClosestSpace`, `PlayerBaseTick.java:97-103`)
        if !in_vehicle {
            let bw = ps.bounding_box.max_x - ps.bounding_box.min_x;
            let bd = ps.bounding_box.max_z - ps.bounding_box.min_z;
            let lx = ps.last_x;
            let lz = ps.last_z;
            Self::move_towards_closest_space(ps, world, entities, wearing_boots, lx - bw * 0.35, lz + bd * 0.35);
            Self::move_towards_closest_space(ps, world, entities, wearing_boots, lx - bw * 0.35, lz - bd * 0.35);
            Self::move_towards_closest_space(ps, world, entities, wearing_boots, lx + bw * 0.35, lz - bd * 0.35);
            Self::move_towards_closest_space(ps, world, entities, wearing_boots, lx + bw * 0.35, lz + bd * 0.35);
        }
    }

    fn move_towards_closest_space(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        wearing_boots: bool,
        x_pos: f64,
        z_pos: f64,
    ) {
        let t = ps.movement_threshold();
        let expanded = ps.bounding_box.expand(t, 0.0, t);
        let in_vehicle = entities.self_entity.riding.is_some();
        let suffocates = |bx: i32, bz: i32| -> bool {
            let col_bb = Aabb::new(
                f64::from(bx),
                expanded.min_y,
                f64::from(bz),
                f64::from(bx) + 1.0,
                expanded.max_y,
                f64::from(bz) + 1.0,
            )
            .expand_uniform(-COLLISION_EPSILON);
            Collisions::suffocates_at(
                world,
                col_bb,
                ps.last_x,
                ps.last_y,
                ps.last_z,
                ps.is_sneaking,
                wearing_boots,
                ps.fall_distance,
                in_vehicle,
                ps.client_version,
            )
        };
        let block_x = GrimMath::floor(x_pos);
        let block_z = GrimMath::floor(z_pos);
        if !suffocates(block_x, block_z) {
            return;
        }
        let rel_x = x_pos - f64::from(block_x);
        let rel_z = z_pos - f64::from(block_z);
        let mut best_dir: Option<BlockDirection> = None;
        let mut lowest = f64::MAX;
        for dir in [
            BlockDirection::West,
            BlockDirection::East,
            BlockDirection::North,
            BlockDirection::South,
        ] {
            let d7 = if matches!(dir, BlockDirection::West | BlockDirection::East) {
                rel_x
            } else {
                rel_z
            };
            let d6 = if matches!(dir, BlockDirection::East | BlockDirection::South) {
                1.0 - d7
            } else {
                d7
            };
            let off = dir.to_offset();
            if d6 < lowest && !suffocates(block_x + off.x, block_z + off.z) {
                lowest = d6;
                best_dir = Some(dir);
            }
        }
        if let Some(dir) = best_dir {
            if matches!(dir, BlockDirection::West | BlockDirection::East) {
                ps.uncertainty.x_positive_uncertainty += 0.15;
                ps.uncertainty.x_negative_uncertainty -= 0.15;
            } else {
                ps.uncertainty.z_positive_uncertainty += 0.15;
                ps.uncertainty.z_negative_uncertainty -= 0.15;
            }
            ps.point_three.is_pushing = true;
        }
    }

    /// `PlayerBaseTick.updatePowderSnow` for `<= 1.21.4` clients (1.21.5+ uses server frost modifier).
    pub fn update_powder_snow(
        ps: &PhysicsState,
        world: &CompensatedWorld,
        entities: &mut CompensatedEntities,
    ) {
        if ps.client_version >= JavaMinecraftVersion::V_1_21_5 {
            return;
        }
        let attr = &mut entities.self_entity.attributes.movement_speed;
        attr.modifiers.retain(|m| {
            m.id != "powder_snow" && !m.id.eq_ignore_ascii_case("1eaf83ff-7207-4596-b37a-d7a07b3ec4ce")
        });
        let on_pos = BlockProperties::get_on_pos(
            Vec3d::new(ps.x, ps.y, ps.z),
            ps.main_supporting_block,
            world,
            0.2_f32,
        );
        if !world.get_block_state_pos(on_pos).is_air() && ps.powder_snow_frozen_ticks > 0 {
            let percent = (ps.powder_snow_frozen_ticks.min(140) as f32) / 140.0_f32;
            let reduction = f64::from(-0.05_f32 * percent);
            attr.modifiers.push(crate::entities::AttributeModifier {
                id: "powder_snow".to_owned(),
                amount: reduction,
                op: crate::entities::ModifierOp::Addition,
            });
        }
        attr.recalculate();
    }

    pub fn update_fluid_interaction_ex(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        rotate_was_eye_in_water: bool,
    ) {
        let aabb = ps.bounding_box.expand_uniform(-0.001);
        // Exact `EntityFluidInteraction.java:70`: `>= 26.1` compares fluid height against un-shrunk `bounding_box.min_y`.
        let is_26_1_plus = ps.client_version >= JavaMinecraftVersion::V_26_1;
        let height_base_min_y = if is_26_1_plus {
            ps.bounding_box.min_y
        } else {
            aabb.min_y
        };
        let min_x = GrimMath::floor(aabb.min_x);
        let min_y = GrimMath::floor(aabb.min_y);
        let min_z = GrimMath::floor(aabb.min_z);
        let max_x = GrimMath::ceil(aabb.max_x) - 1;
        let max_y = GrimMath::ceil(aabb.max_y) - 1;
        let max_z = GrimMath::ceil(aabb.max_z) - 1;

        let mut water_h = 0.0_f64;
        let mut lava_h = 0.0_f64;
        let mut touched_water = false;
        let mut touched_lava = false;
        let mut water_flow = Vec3d::ZERO;
        let mut water_count = 0_usize;
        let mut lava_flow = Vec3d::ZERO;
        let mut lava_count = 0_usize;

        let in_vehicle = entities.self_entity.riding.is_some();
        let is_boat = entities.riding_entity().is_some_and(|r| r.kind == EntityKind::Boat);
        let is_pushed_by_fluid = if in_vehicle {
            entities
                .riding_entity()
                .is_none_or(|r| r.kind != EntityKind::Nautilus)
        } else {
            !ps.is_flying
        };

        let unloaded = if is_26_1_plus {
            world.are_chunks_unloaded_at(min_x - 1, min_y, min_z - 1, max_x + 1, max_y, max_z + 1)
        } else {
            world.are_chunks_unloaded_at(min_x, min_y, min_z, max_x, max_y, max_z)
        };
        if !unloaded {
            for x in min_x..=max_x {
                for y in min_y..=max_y {
                    for z in min_z..=max_z {
                        let wh = world.get_water_fluid_level_at(x, y, z);
                        if wh > 0.0_f32 {
                            let top = f64::from(y) + f64::from(wh);
                            if top >= aabb.min_y {
                                touched_water = true;
                                water_h = water_h.max(top - height_base_min_y);
                                if is_pushed_by_fluid {
                                    let mut flow = world.get_fluid_flow_versioned(x, y, z, ps.client_version);
                                    if water_h < 0.4 {
                                        flow *= water_h;
                                    }
                                    water_flow += flow;
                                    water_count += 1;
                                }
                            }
                        }
                        let lh = world.get_lava_fluid_level_at(x, y, z);
                        if lh > 0.0_f32 {
                            let top = f64::from(y) + f64::from(lh);
                            if top >= aabb.min_y {
                                touched_lava = true;
                                lava_h = lava_h.max(top - height_base_min_y);
                                if is_pushed_by_fluid {
                                    let mut flow = world.get_fluid_flow_versioned(x, y, z, ps.client_version);
                                    if lava_h < 0.4 {
                                        flow *= lava_h;
                                    }
                                    lava_flow += flow;
                                    lava_count += 1;
                                }
                            }
                        }
                    }
                }
            }
        }

        ps.fluid_height_water = water_h;
        ps.fluid_height_lava = lava_h;
        ps.was_touching_water = if is_26_1_plus {
            touched_water
        } else {
            touched_water && !is_boat
        };
        ps.was_touching_lava = touched_lava;
        if ps.was_touching_water && ps.client_version < JavaMinecraftVersion::V_26_4 {
            ps.fall_distance = 0.0;
        }

        // Rotate `was_eye_in_water` ONLY during `do_base_tick` (NOT on mid-move fluid update!).
        if rotate_was_eye_in_water {
            ps.was_eye_in_water = ps.eye_in_water_current;
        }
        let eye_y = ps.last_y + ps.current_eye_height(entities);
        let ex = GrimMath::floor(ps.last_x);
        let ey = GrimMath::floor(eye_y);
        let ez = GrimMath::floor(ps.last_z);
        let ef_id = world.get_block_state_id(ex, ey, ez);
        let ef = Fluid::of_block_state(ef_id);
        let water_top_for_eye = |x: i32, y: i32, z: i32| -> f64 {
            let wl = world.get_water_fluid_level_at(x, y, z);
            if wl <= 0.0_f32 {
                return f64::NEG_INFINITY;
            }
            if ps.client_version >= JavaMinecraftVersion::V_26_3
                && world.is_water_source_block(x, y, z)
                && world.get_block_state(x, y + 1, z).is_side_solid(BlockDirection::Down)
            {
                f64::from(y) + 1.0
            } else {
                f64::from(y) + f64::from(wl)
            }
        };
        let eye_water_top = water_top_for_eye(ex, ey, ez);
        ps.eye_in_water_current = ef.id == Fluid::WATER.id
            && if is_26_1_plus {
                eye_y <= eye_water_top
            } else {
                eye_y < eye_water_top
            };
        ps.eye_in_lava = ef.id == Fluid::LAVA.id
            && eye_y < f64::from(ey) + f64::from(world.get_lava_fluid_level_at(ex, ey, ez));

        let lava_mult = if world.fast_lava {
            0.007_f64
        } else {
            0.002_333_333_333_333_333_5_f64
        };

        if ps.client_version < JavaMinecraftVersion::V_26_4 {
            // `<= 26.3` (`PlayerBaseTick.java:436-464` & `EntityFluidInteraction.java:256-267`):
            let apply_single = |ps: &mut PhysicsState, flow: Vec3d, count: usize, mult: f64| {
                let len_ok = if is_26_1_plus {
                    flow.length_sq() >= f64::from(1.0E-5_f32)
                } else {
                    flow.length_sq() > 0.0
                };
                if count > 0 && len_ok {
                    let mut v = if in_vehicle && is_26_1_plus {
                        flow.normalize_vanilla_versioned(ps.client_version)
                    } else if in_vehicle {
                        (flow * (1.0 / count as f64)).normalize_vanilla_versioned(ps.client_version)
                    } else {
                        flow * (1.0 / count as f64)
                    };
                    v *= mult;
                    ps.base_tick_water_pushing += v;
                    if ps.client_velocity.x.abs() < 0.003
                        && ps.client_velocity.z.abs() < 0.003
                        && v.length() < 0.004_500_000_000_000_000_5
                    {
                        v = v.normalize_vanilla_versioned(ps.client_version) * 0.004_500_000_000_000_000_5;
                    }
                    ps.client_velocity += v;
                    ps.base_tick_applied += v;
                }
            };
            apply_single(ps, water_flow, water_count, 0.014);
            apply_single(ps, lava_flow, lava_count, lava_mult);
        } else {
            // `>= 26.4` (`EntityFluidInteractionV26_4.java:40-46`): sum all fluid impulses,
            // store `base_tick_water_pushing` BEFORE the `0.0045` bump!
            let mut total_impulse = Vec3d::ZERO;
            if water_count > 0 && water_flow.length_sq() >= f64::from(1.0E-5_f32) {
                let dir = if in_vehicle {
                    water_flow.normalize_vanilla_versioned(ps.client_version)
                } else {
                    water_flow * (1.0 / water_count as f64)
                };
                total_impulse += dir * 0.014;
            }
            if lava_count > 0 && lava_flow.length_sq() >= f64::from(1.0E-5_f32) {
                let dir = if in_vehicle {
                    lava_flow.normalize_vanilla_versioned(ps.client_version)
                } else {
                    lava_flow * (1.0 / lava_count as f64)
                };
                total_impulse += dir * lava_mult;
            }
            if !total_impulse.is_zero() {
                ps.base_tick_water_pushing += total_impulse;
                let next_hx = ps.client_velocity.x + total_impulse.x;
                let next_hz = ps.client_velocity.z + total_impulse.z;
                let len = total_impulse.length();
                if next_hx * next_hx + next_hz * next_hz < 9.0E-6
                    && len > 1.0E-5_f32 as f64
                    && len < 0.004_500_000_000_000_000_5
                {
                    total_impulse =
                        total_impulse.normalize_vanilla_versioned(ps.client_version) * 0.004_500_000_000_000_000_5;
                }
                ps.client_velocity += total_impulse;
                ps.base_tick_applied += total_impulse;
            }
        }
    }

    pub fn update_fluid_interaction(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
    ) {
        Self::update_fluid_interaction_ex(ps, world, entities, true);
    }

    /// `PlayerBaseTick.updateInWaterStateAndDoWaterCurrentPushing` called mid-move on
    /// `1.21.5..=1.21.11` (`MovementTicker.java:203-214`).
    pub fn update_water_only_mid_move(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
    ) {
        let aabb = ps.bounding_box.expand_uniform(-0.001);
        let min_x = GrimMath::floor(aabb.min_x);
        let min_y = GrimMath::floor(aabb.min_y);
        let min_z = GrimMath::floor(aabb.min_z);
        let max_x = GrimMath::ceil(aabb.max_x) - 1;
        let max_y = GrimMath::ceil(aabb.max_y) - 1;
        let max_z = GrimMath::ceil(aabb.max_z) - 1;

        let in_vehicle = entities.self_entity.riding.is_some();
        let is_boat = entities.riding_entity().is_some_and(|r| r.kind == EntityKind::Boat);
        let is_pushed_by_fluid = if in_vehicle {
            entities
                .riding_entity()
                .is_none_or(|r| r.kind != EntityKind::Nautilus)
        } else {
            !ps.is_flying
        };

        let mut water_h = 0.0_f64;
        let mut water_flow = Vec3d::ZERO;
        let mut water_count = 0_usize;

        if !world.are_chunks_unloaded_at(min_x, min_y, min_z, max_x, max_y, max_z) {
            for x in min_x..=max_x {
                for y in min_y..=max_y {
                    for z in min_z..=max_z {
                        let wh = world.get_water_fluid_level_at(x, y, z);
                        if wh > 0.0_f32 {
                            let top = f64::from(y) + f64::from(wh);
                            if top >= aabb.min_y {
                                water_h = water_h.max(top - aabb.min_y);
                                if is_pushed_by_fluid {
                                    let mut flow =
                                        world.get_fluid_flow_versioned(x, y, z, ps.client_version);
                                    if water_h < 0.4 {
                                        flow *= water_h;
                                    }
                                    water_flow += flow;
                                    water_count += 1;
                                }
                            }
                        }
                    }
                }
            }
        }

        ps.was_was_touching_water = ps.was_touching_water;
        ps.fluid_height_water = water_h;
        ps.was_touching_water = water_h > 0.0 && !is_boat;
        if ps.was_touching_water {
            ps.fall_distance = 0.0;
        }
        if water_count > 0 && water_flow.length_sq() > 0.0 {
            let mut v = water_flow * (1.0 / water_count as f64);
            if in_vehicle {
                v = v.normalize_vanilla_versioned(ps.client_version);
            }
            v *= 0.014;
            ps.base_tick_water_pushing += v;
            if ps.client_velocity.x.abs() < 0.003
                && ps.client_velocity.z.abs() < 0.003
                && v.length() < 0.004_500_000_000_000_000_5
            {
                v = v.normalize_vanilla_versioned(ps.client_version) * 0.004_500_000_000_000_000_5;
            }
            ps.client_velocity += v;
            ps.base_tick_applied += v;
        }
    }

    pub fn update_swimming(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
    ) {
        if ps.is_flying || entities.self_entity.riding.is_some() {
            ps.is_swimming = false;
            return;
        }
        if ps.is_swimming {
            ps.is_swimming = ps.last_sprinting && ps.was_touching_water;
        } else {
            // 1.17+ `feetInSwimmable` (`PlayerBaseTick.java:240-247`)
            let feet_id = world.get_block_state_id(
                GrimMath::floor(ps.last_x),
                GrimMath::floor(ps.last_y),
                GrimMath::floor(ps.last_z),
            );
            let feet_in_swimmable = Fluid::of_block_state(feet_id).id == Fluid::WATER.id;
            let under_swimmable = if ps.client_version >= JavaMinecraftVersion::V_26_4 {
                ps.eye_in_water_current
            } else {
                ps.was_eye_in_water && ps.was_touching_water
            };
            ps.is_swimming = ps.last_sprinting && under_swimmable && feet_in_swimmable;
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn can_enter_pose_at(
        ps: &PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        wearing_leather_boots: bool,
        pose: Pose,
        x: f64,
        y: f64,
        z: f64,
    ) -> bool {
        let scale = entities.self_entity.attributes.scale.get() as f32;
        let bb = Aabb::from_pos_size(x, y, z, pose.width() * scale, pose.height() * scale)
            .expand_uniform(-COLLISION_EPSILON);
        Collisions::is_empty_versioned(
            world,
            bb,
            ps.last_x,
            ps.last_y,
            ps.last_z,
            ps.is_sneaking,
            wearing_leather_boots,
            ps.fall_distance,
            entities.self_entity.riding.is_some(),
            ps.client_version,
        )
    }

    pub fn update_player_pose(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        inv: &CompensatedInventory,
    ) {
        let in_vehicle = entities.self_entity.riding.is_some();
        let wearing_boots = ps.wearing_leather_boots(inv, in_vehicle);
        if !Self::can_enter_pose_at(
            ps,
            world,
            entities,
            wearing_boots,
            Pose::Swimming,
            ps.x,
            ps.y,
            ps.z,
        ) {
            return;
        }
        let target = if ps.is_gliding {
            Pose::FallFlying
        } else if ps.is_in_bed {
            Pose::Sleeping
        } else if ps.is_swimming {
            Pose::Swimming
        } else if ps.is_riptide_pose {
            Pose::SpinAttack
        } else if ps.is_sneaking && !ps.is_flying {
            Pose::Crouching
        } else {
            Pose::Standing
        };
        let final_pose = if !in_vehicle
            && !Self::can_enter_pose_at(ps, world, entities, wearing_boots, target, ps.x, ps.y, ps.z)
        {
            if Self::can_enter_pose_at(
                ps,
                world,
                entities,
                wearing_boots,
                Pose::Crouching,
                ps.x,
                ps.y,
                ps.z,
            ) {
                Pose::Crouching
            } else {
                Pose::Swimming
            }
        } else {
            target
        };
        ps.pose = final_pose;
        // Verbatim `PlayerBaseTick.java:212-213`: ALWAYS update `ps.bounding_box` right after `ps.pose`!
        let scale = entities.self_entity.attributes.scale.get() as f32;
        ps.bounding_box = Aabb::from_pos_size(
            ps.x,
            ps.y,
            ps.z,
            ps.pose.width() * scale,
            ps.pose.height() * scale,
        );
    }
}

/// Top-level `MovementCheckRunner` matching all 27 steps of `MovementCheckRunner.check`.
pub struct MovementCheckRunner;

pub struct CheckOutcome {
    pub complete: PredictionComplete,
    pub trigger_force_resync: bool,
    pub trigger_non_sim_setback: bool,
    pub run_vehicle_c: bool,
    pub needs_rotation: bool,
    pub in_vehicle: bool,
    pub old_flying: bool,
    pub old_gliding: bool,
    pub old_sprinting: bool,
    pub old_sneaking: bool,
    pub fell_before_gliding: bool,
    pub glided_after_stop: bool,
    pub stuck_prev_index: u8,
}

impl MovementCheckRunner {
    /// Mirrors `MovementCheckRunner.movedLikeAGlide` (`MovementCheckRunner.java:108-120`):
    /// checks whether this tick's actual movement matches one more glide step from `client_velocity`
    /// rather than a plain fall, without mutating `is_step_movement`.
    fn moved_like_a_glide(
        ps: &PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        wearing_boots: bool,
    ) -> bool {
        let start = ps.client_velocity;
        let look = crate::math::ReachUtils::get_look(ps.yaw, ps.pitch, &ps.trig);
        let base_g = entities.self_entity.attributes.gravity.get();
        let slow_falling = entities.self_entity.has_potion(effect_ids::SLOW_FALLING);
        let stuck = ps.stuck_speed_multiplier;
        let step = engines::PredictionEngine::get_elytra_movement_versioned(
            start,
            look,
            ps.pitch,
            base_g,
            slow_falling,
            &ps.trig,
            ps.client_version,
        )
        .mul_components(stuck.x, stuck.y, stuck.z)
        .mul_components(0.99_f32 as f64, 0.98_f32 as f64, 0.99_f32 as f64);
        let bb = ps.collision_box_for_player(entities, ps.last_x, ps.last_y, ps.last_z);
        let last_pos = Vec3d::new(ps.last_x, ps.last_y, ps.last_z);
        let step_h = ps.max_up_step(entities);
        let mut dummy_step1 = false;
        let (glided, _) = Collisions::collide_ex(
            world,
            bb,
            last_pos,
            ps.actual_movement,
            step,
            step.y,
            step_h,
            ps.last_on_ground,
            false,
            ps.is_sneaking,
            wearing_boots,
            ps.fall_distance,
            false,
            false,
            ps.client_version,
            &mut dummy_step1,
            |_, _, _| false,
        );
        let mut dummy_step2 = false;
        let (plain, _) = Collisions::collide_ex(
            world,
            bb,
            last_pos,
            ps.actual_movement,
            start,
            start.y,
            step_h,
            ps.last_on_ground,
            false,
            ps.is_sneaking,
            wearing_boots,
            ps.fall_distance,
            false,
            false,
            ps.client_version,
            &mut dummy_step2,
            |_, _, _| false,
        );
        glided.distance_sq(ps.actual_movement) < 1.0e-8
            && plain.distance_sq(ps.actual_movement) > 1.0e-8
    }
    #[allow(clippy::too_many_arguments)]
    pub fn check(
        ps: &mut PhysicsState,
        world: &mut CompensatedWorld,
        entities: &mut CompensatedEntities,
        packet_state: &mut PacketStateData,
        vehicle_data: &mut VehicleData,
        fireworks: &mut CompensatedFireworks,
        inv: &CompensatedInventory,
        config: &GrimConfig,
        update: &mut PositionUpdate,
        disable_grim: bool,
        is_spectator: bool,
        last_tx_received: i32,
        likely_kb: Option<&crate::data::VelocityData>,
        first_bread_kb: Option<&crate::data::VelocityData>,
        likely_exp: Option<&crate::data::VelocityData>,
        first_bread_exp: Option<&crate::data::VelocityData>,
        kb_offset_to_flag: f64,
        exp_offset_to_flag: f64,
        has_required_setback_tick1: bool,
        required_setback_vel: Option<Vec3d>,
        on_kb_analysis: &mut impl FnMut(f64, bool),
        on_exp_analysis: &mut impl FnMut(f64, bool),
        on_noslow_analysis: &mut impl FnMut(f64),
    ) -> CheckOutcome {
        let in_vehicle = entities.self_entity.riding.is_some();
        let wearing_boots = ps.wearing_leather_boots(inv, in_vehicle);
        let mut outcome = CheckOutcome {
            complete: PredictionComplete {
                offset: 0.0,
                data: update.clone(),
                checked: false,
                identifier: 0,
            },
            trigger_force_resync: false,
            trigger_non_sim_setback: false,
            run_vehicle_c: false,
            needs_rotation: false,
            in_vehicle,
            old_flying: ps.is_flying,
            old_gliding: ps.is_gliding,
            old_sprinting: ps.is_sprinting,
            old_sneaking: ps.is_sneaking,
            fell_before_gliding: false,
            glided_after_stop: false,
            stuck_prev_index: ps.last_stuck_speed_multiplier.index,
        };

        // 1. Teleport shortcut
        if update.is_teleport {
            ps.last_x = ps.x;
            ps.last_y = ps.y;
            ps.last_z = ps.z;
            if !in_vehicle {
                if let Some(ref td) = update.teleport_data {
                    if let Some(sb_vel) = update.setback.as_ref().and_then(|s| s.velocity) {
                        ps.client_velocity = sb_vel;
                    } else {
                        let mut vel = ps.client_velocity;
                        td.modify_vector(&mut vel, &mut ps.last_was_climbing, &mut ps.can_swim_hop);
                        ps.client_velocity = vel;
                    }
                } else {
                    ps.client_velocity = Vec3d::ZERO;
                    ps.last_was_climbing = 0.0;
                    ps.can_swim_hop = false;
                }
            }
            ps.uncertainty.last_teleport_ticks.reset();
            fireworks.possible_velocities.clear();
            ps.bounding_box = ps.collision_box_for_player(entities, ps.x, ps.y, ps.z);
            ps.uncertainty.last_horizontal_offset = 0.0;
            ps.uncertainty.last_vertical_offset = 0.0;
            outcome.complete.data = update.clone();
            return outcome;
        }

        // 2. Initialize tick flags
        ps.intersected_with_nether_portal = false;
        ps.on_ground = update.on_ground;
        ps.kb_point_three = false;
        ps.exp_point_three = false;

        // 3. Sneak-edge anti-abuse probe (runs BEFORE `tick_start_of_tick`; `LastInstance` timers tick AFTER prediction!)
        if !ps.is_flying
            && ps.is_sneaking
            && Collisions::is_above_ground_ex(
                world,
                ps.bounding_box,
                Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                ps.last_on_ground,
                ps.fall_distance,
                ps.max_up_step(entities),
                ps.is_sneaking,
                wearing_boots,
                ps.client_version,
            )
        {
            let moved_x = (ps.x - ps.last_x).clamp(-16.0, 16.0);
            let moved_z = (ps.z - ps.last_z).clamp(-16.0, 16.0);
            let pos_x = (moved_x + 0.05).max(0.05);
            let pos_z = (moved_z + 0.05).max(0.05);
            let neg_x = (moved_x - 0.05).min(-0.05);
            let neg_z = (moved_z - 0.05).min(-0.05);
            let step = ps.max_up_step(entities);
            let lp = Vec3d::new(ps.last_x, ps.last_y, ps.last_z);
            let (nex, nez) = Collisions::maybe_back_off_from_edge_ex(world, ps.bounding_box, lp, pos_x, neg_z, step, ps.last_on_ground, ps.fall_distance, ps.is_sneaking, wearing_boots, ps.client_version);
            let (nwx, nwz) = Collisions::maybe_back_off_from_edge_ex(world, ps.bounding_box, lp, neg_x, neg_z, step, ps.last_on_ground, ps.fall_distance, ps.is_sneaking, wearing_boots, ps.client_version);
            let (sex, sez) = Collisions::maybe_back_off_from_edge_ex(world, ps.bounding_box, lp, pos_x, pos_z, step, ps.last_on_ground, ps.fall_distance, ps.is_sneaking, wearing_boots, ps.client_version);
            let (swx, swz) = Collisions::maybe_back_off_from_edge_ex(world, ps.bounding_box, lp, neg_x, pos_z, step, ps.last_on_ground, ps.fall_distance, ps.is_sneaking, wearing_boots, ps.client_version);
            let is_east = nex != pos_x || sex != pos_x;
            let is_west = nwx != neg_x || swx != neg_x;
            let is_north = nez != neg_z || nwz != neg_z;
            let is_south = sez != pos_z || swz != pos_z;
            if is_east { ps.uncertainty.last_stuck_east.reset(); }
            if is_west { ps.uncertainty.last_stuck_west.reset(); }
            if is_north { ps.uncertainty.last_stuck_north.reset(); }
            if is_south { ps.uncertainty.last_stuck_south.reset(); }
            if is_east || is_west || is_north || is_south {
                ps.uncertainty.stuck_on_edge.reset();
            }
        }

        // 4. Tick pistons / shulkers / entity interpolations
        let (px, py, pz, bounces) = world.tick_pistons_and_shulkers(ps.bounding_box);
        ps.uncertainty.tick_start_of_tick();
        ps.uncertainty.push_piston(px, py, pz);
        ps.uncertainty.slime_piston_bounces = bounces;
        let threshold = ps.movement_threshold();
        let reliable = ps.is_ticking_reliably_for(3, true, in_vehicle);
        entities.tick_interpolations(reliable, last_tx_received);

        // 5. Vehicle switch / dummy transition (`MovementCheckRunner.java:214-262`)
        if vehicle_data.was_vehicle_switch || vehicle_data.last_dummy {
            ps.uncertainty.last_vehicle_switch.reset();
            if vehicle_data.last_dummy {
                ps.client_velocity *= 0.98;
            }
            update.is_teleport = true;
            vehicle_data.last_dummy = false;
            vehicle_data.was_vehicle_switch = false;
            vehicle_data.status = crate::data::BoatEntityStatus::Unknown;
            vehicle_data.old_status = crate::data::BoatEntityStatus::Unknown;
            if let Some(riding) = entities.riding_entity() {
                let cut_to = riding
                    .possible_location_boxes()
                    .cut_vector(Vec3d::new(ps.x, ps.y, ps.z));
                ps.last_x = cut_to.x;
                ps.last_y = cut_to.y;
                ps.last_z = cut_to.z;
                ps.bounding_box = ps.collision_box_for_player(entities, ps.last_x, ps.last_y, ps.last_z);
                // Fall through into vehicle simulation so velocity, status, and bbox stay synced!
            } else {
                if Vec3d::new(ps.x, ps.y, ps.z).distance(Vec3d::new(ps.last_x, ps.last_y, ps.last_z)) > 3.0 {
                    outcome.trigger_force_resync = true;
                }
                ps.last_x = ps.x;
                ps.last_y = ps.y;
                ps.last_z = ps.z;
                ps.client_velocity = Vec3d::ZERO;
                ps.last_was_climbing = 0.0;
                ps.can_swim_hop = false;
                ps.uncertainty.last_teleport_ticks.reset();
                fireworks.possible_velocities.clear();
                ps.bounding_box = ps.collision_box_for_player(entities, ps.x, ps.y, ps.z);
                ps.uncertainty.last_horizontal_offset = 0.0;
                ps.uncertainty.last_vertical_offset = 0.0;
                if Collisions::on_climbable_versioned(world, ps.x, ps.y, ps.z, ps.is_gliding, ps.client_version) {
                    let mut ladder = ps.client_velocity.with_y(0.2);
                    let has_lev = entities.self_entity.potion_amplifier(effect_ids::LEVITATION);
                    let has_sf = entities.self_entity.has_potion(effect_ids::SLOW_FALLING);
                    let air_mod = entities.self_entity.attributes.air_drag_modifier.get() as f32;
                    let base_g = entities.self_entity.attributes.gravity.get();
                    let pre_y = ps.client_velocity.y;
                    engines::PredictionEngine::static_normal_end_of_tick(ps, &mut ladder, pre_y, base_g, has_lev, has_sf, air_mod);
                    ps.last_was_climbing = ladder.y;
                }
                outcome.complete.data = update.clone();
                return outcome;
            }
        }

        // 6. Bed handling
        if ps.is_in_bed != ps.last_in_bed {
            update.is_teleport = true;
        }
        ps.last_in_bed = ps.is_in_bed;
        if ps.is_in_bed {
            ps.bounding_box = ps.collision_box_for_player(entities, ps.x, ps.y, ps.z);
            return outcome;
        }

        // 7. Speed & gravity (powder snow runs AFTER movement per `MovementCheckRunner.java:564`)
        if !in_vehicle {
            ps.speed = entities.self_entity.attributes.movement_speed.get();
            if ps.has_gravity != ps.player_entity_has_gravity {
                ps.point_three.gravity_changed = true;
            }
            ps.has_gravity = ps.player_entity_has_gravity;
        } else if let Some(vid) = entities.self_entity.riding
            && let Some(riding) = entities.entity_map.get_mut(&vid)
        {
            riding.interpolation.set_raw(Aabb::new(ps.x, ps.y, ps.z, ps.x, ps.y, ps.z));
            if ps.has_gravity != riding.has_gravity {
                ps.point_three.gravity_changed = true;
            }
            ps.has_gravity = riding.has_gravity;
            if matches!(riding.kind, EntityKind::Pig | EntityKind::Strider) {
                outcome.run_vehicle_c = true;
            }
        }

        // 8-14. Flying, climbing, vertical collision, actual movement, sprint attribute
        if ps.is_flying {
            ps.fall_distance = 0.0;
            ps.uncertainty.last_flying_ticks.reset();
        }
        ps.is_climbing = Collisions::on_climbable_versioned(world, ps.last_x, ps.last_y, ps.last_z, ps.is_gliding, ps.client_version);
        ps.client_controlled_vertical_collision = (ps.y % (1.0 / 64.0)).abs() < 0.000_01;
        ps.actual_movement = Vec3d::new(ps.x - ps.last_x, ps.y - ps.last_y, ps.z - ps.last_z);
        if ps.is_sprinting != ps.last_sprinting {
            entities.has_sprinting_attribute_enabled = ps.is_sprinting;
        }
        ps.last_jumping = ps.is_jumping;
        ps.is_jumping = packet_state.known_input.jump;

        outcome.old_flying = ps.is_flying;
        outcome.old_gliding = ps.is_gliding;
        outcome.old_sprinting = ps.is_sprinting;
        outcome.old_sneaking = ps.is_sneaking;

        // Verbatim `MovementCheckRunner.java:365-380`: handle 1-RTT glide start/stop transition window.
        let gliding_change_pending =
            !in_vehicle && last_tx_received == packet_state.gliding_change_transaction;
        let fell_before_gliding = gliding_change_pending
            && ps.is_gliding
            && !ps.was_gliding
            && ps.client_version < JavaMinecraftVersion::V_1_15
            && !ps.was_touching_water
            && !ps.was_touching_lava
            && (ps.actual_movement.y - ps.client_velocity.y).abs() < 1.0e-9;
        let glided_after_stop = gliding_change_pending
            && !ps.is_gliding
            && ps.was_gliding
            && Self::moved_like_a_glide(ps, world, entities, wearing_boots);
        if fell_before_gliding {
            ps.is_gliding = false;
        }
        if glided_after_stop {
            ps.is_gliding = true;
        }
        outcome.fell_before_gliding = fell_before_gliding;
        outcome.glided_after_stop = glided_after_stop;

        if in_vehicle {
            ps.is_flying = false;
            ps.is_gliding = false;
            let is_camel = entities.riding_entity().is_some_and(|r| r.kind == EntityKind::Camel);
            ps.is_sprinting &= is_camel;
            ps.is_sneaking = false;
            let pig_or_strider = entities
                .riding_entity()
                .is_some_and(|r| matches!(r.kind, EntityKind::Pig | EntityKind::Strider));
            if !pig_or_strider {
                ps.is_climbing = false;
            }
        } else {
            let mut ms = ps.speed;
            if entities.has_sprinting_attribute_enabled {
                ms += ms * (0.3_f32 as f64);
            }
            ps.speed = f64::from(ms as f32);
        }

        // 18. Riptide gate (450ms cooldown)
        let client_claims_riptide = packet_state.trying_to_riptide;
        if packet_state.trying_to_riptide {
            let now_ms = now_millis();
            let in_water_or_rain = world.is_raining || ps.was_touching_water;
            if now_ms.saturating_sub(packet_state.last_riptide_ms) < 450
                || !in_water_or_rain
                || packet_state.riptide_use_unproven
            {
                packet_state.trying_to_riptide = false;
            }
            packet_state.riptide_use_unproven = false;
            packet_state.last_riptide_ms = now_ms;
        }

        // 19. Stepping-on block scan matching `MovementCheckRunner.java:430-467`
        let step_y_off = if ps.client_version < JavaMinecraftVersion::V_1_15 {
            -1.0
        } else {
            -0.2
        };
        let step_bb = ps
            .collision_box_for_player(entities, ps.last_x, ps.last_y, ps.last_z)
            .expand_uniform(threshold)
            .offset(0.0, step_y_off, 0.0);
        for bp in step_bb.between_closed() {
            let b = world.get_block_pos(bp);
            match b.name {
                "slime_block" => {
                    let above_st = world.get_block_state(bp.0.x, bp.0.y + 1, bp.0.z);
                    let above_pos = pumpkin_util::math::position::BlockPos::new(bp.0.x, bp.0.y + 1, bp.0.z);
                    let above_h = above_st
                        .get_block_collision_shapes_at(&above_pos)
                        .map(|s| s.max.y)
                        .fold(0.0_f64, f64::max);
                    // Exact `MovementCheckRunner.java:436-440`: full block above slime does NOT trigger slime!
                    let eff_h = if above_h > 0.0 && above_h < 1.0 {
                        1.0 + above_h
                    } else if above_h >= 1.0 {
                        -1.0
                    } else {
                        1.0
                    };
                    if eff_h > 0.0 && (f64::from(bp.0.y) + eff_h - ps.last_y).abs() <= threshold {
                        ps.uncertainty.is_stepping_on_slime = true;
                        ps.uncertainty.is_stepping_on_bouncy_block = true;
                    }
                }
                "honey_block" => {
                    ps.uncertainty.is_stepping_on_honey = true;
                }
                "bubble_column" => {
                    ps.uncertainty.is_stepping_near_bubble_column = true;
                }
                "scaffolding" => {
                    ps.uncertainty.is_stepping_near_scaffolding = true;
                }
                "shelf_mushroom" if ps.client_version >= JavaMinecraftVersion::V_26_3 => {
                    if [0.6875_f64, 0.5625_f64, 0.5_f64]
                        .iter()
                        .any(|&h| (f64::from(bp.0.y) + h - ps.last_y).abs() <= threshold)
                    {
                        ps.uncertainty.is_stepping_on_bouncy_block = true;
                    }
                }
                "straw_bed" => {
                    if ps.client_version < JavaMinecraftVersion::V_26_3
                        && (f64::from(bp.0.y) + 0.5625 - ps.last_y).abs() <= threshold
                    {
                        ps.uncertainty.is_stepping_on_bouncy_block = true;
                    }
                }
                n if n.ends_with("_bed")
                    && (f64::from(bp.0.y) + 0.5625 - ps.last_y).abs() <= threshold =>
                {
                    ps.uncertainty.is_stepping_on_bouncy_block = true;
                }
                "ice" | "packed_ice" | "blue_ice" | "frosted_ice" | "brittle_ice" => {
                    ps.uncertainty.is_stepping_on_ice = true;
                }
                "packed_ice_bricks" | "chiseled_packed_ice"
                    if ps.client_version < JavaMinecraftVersion::V_26_4 =>
                {
                    ps.uncertainty.is_stepping_on_ice = true;
                }
                _ => {}
            }
        }
        // Check hard collisions AFTER vehicle switch updated `ps.bounding_box` (`MovementCheckRunner.java:483`)
        ps.uncertainty.check_for_hard_collision(ps.bounding_box, threshold, entities);
        ps.uncertainty.this_tick_slime_block_uncertainty = ps.uncertainty.next_tick_slime_block_uncertainty;
        ps.uncertainty.next_tick_slime_block_uncertainty = 0.0;

        // 22. Status change timers
        if ps.is_flying != ps.was_flying {
            ps.uncertainty.last_flying_status_change.reset();
        }
        if !in_vehicle && (ps.x.abs() == 2.999_999_9E7 || ps.z.abs() == 2.999_999_9E7) {
            ps.uncertainty.last_thirty_million_hard_border.reset();
        }

        // 23. Stuck speed masks computed at NEW position `(ps.x, ps.y, ps.z)` (`StuckSpeed.java:30`)
        let is_living = entities.riding_entity().is_none_or(|r| r.is_living);
        let has_weaving = entities.self_entity.has_potion(effect_ids::WEAVING);
        let new_pos_bb = ps.collision_box_for_player(entities, ps.x, ps.y, ps.z);
        let max_stuck = Collisions::check_stuck_speed(world, new_pos_bb, Vec3d::new(ps.x, ps.y, ps.z), threshold, is_living, has_weaving);
        let min_stuck = Collisions::check_stuck_speed(world, new_pos_bb, Vec3d::new(ps.x, ps.y, ps.z), -threshold, is_living, has_weaving);
        ps.stuck_speed_multiplier_mask = max_stuck;
        ps.min_stuck_speed_multiplier_mask = min_stuck;
        let stuck_prev = ps.last_stuck_speed_multiplier;
        outcome.stuck_prev_index = stuck_prev.index;
        ps.should_simulate_stuck_speed = max_stuck != min_stuck
            || max_stuck.count_ones() > 1
            || ((min_stuck & stuck_prev.index) == 0 && stuck_prev.index != 0);
        // Verbatim `MovementCheckRunner.java:499-501`: reset `LastInstance` timer, NEVER wipe `last_stuck_speed_multiplier`!
        if max_stuck != 0 {
            ps.uncertainty.last_stuck_speed_multiplier_ticks.reset();
        }

        ps.start_tick_client_vel = ps.client_velocity;
        let mut was_checked = false;

        // 25. Main simulation dispatch
        if entities.self_entity.is_dead || entities.riding_entity().is_some_and(|r| r.is_dead) {
            ps.predicted_velocity = VectorData::new(Vec3d::ZERO, VectorType::Dead);
            ps.client_velocity = Vec3d::ZERO;
            ps.bounding_box = ps.collision_box_for_player(entities, ps.x, ps.y, ps.z);
        } else if disable_grim || is_spectator || ps.is_flying || (config.exempt_elytra && ps.is_gliding) {
            ps.predicted_velocity = VectorData::new(ps.actual_movement, VectorType::Spectator);
            ps.client_velocity = ps.actual_movement;
            ps.gravity = 0.0;
            let air_mod = entities.self_entity.attributes.air_drag_modifier.get() as f32;
            ps.friction = BlockProperties::modified_air_drag_versioned(
                0.91_f32,
                air_mod,
                ps.client_version,
            );
            ps.client_velocity.x *= f64::from(ps.friction);
            // Vanilla `Player.travel` flying vertical drag is `0.6`, whereas gliding/air uses `0.98`.
            let y_drag = if ps.is_flying && !ps.is_gliding {
                0.6_f64
            } else {
                f64::from(BlockProperties::modified_air_drag_versioned(
                    0.98_f32,
                    air_mod,
                    ps.client_version,
                ))
            };
            ps.client_velocity.y *= y_drag;
            ps.client_velocity.z *= f64::from(ps.friction);
            // Keep `bounding_box` (and `pose` for non-spectators) synced while flying/exempt
            // so the first non-flying tick (drop/touchdown) and `Phase` never collide against a stale box!
            ps.bounding_box = ps.collision_box_for_player(entities, ps.x, ps.y, ps.z);
            if !in_vehicle && !is_spectator {
                PlayerBaseTick::update_player_pose(ps, world, entities, inv);
            }
        } else if !in_vehicle {
            was_checked = true;
            ps.depth_strider_level = entities.self_entity.attributes.water_movement_efficiency.get() as f32;
            ps.sneaking_speed_multiplier = entities.self_entity.attributes.sneaking_speed.get() as f32;
            ps.vertical_collision = false;

            // Ground riptide pre-push (`MovementCheckRunner.java:540-546, 738-747`)
            if ps.last_on_ground && packet_state.trying_to_riptide {
                let rip_level = inv.held_item().riptide_level.max(inv.off_hand().riptide_level);
                let mut dummy_step = false;
                let (push, _) = Collisions::collide_ex(
                    world,
                    ps.bounding_box,
                    Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
                    ps.actual_movement,
                    Vec3d::new(0.0, 1.199_999_9_f32 as f64, 0.0),
                    ps.client_velocity.y,
                    ps.max_up_step(entities),
                    ps.last_on_ground,
                    false,
                    ps.is_sneaking,
                    wearing_boots,
                    ps.fall_distance,
                    false,
                    false,
                    ps.client_version,
                    &mut dummy_step,
                    |_, _, _| false,
                );
                ps.vertical_collision = push.y != (1.199_999_9_f32 as f64);
                let rip_vec = riptide_velocity(rip_level, ps.yaw, ps.pitch, ps.vertical_collision, &ps.trig);
                let base_y = rip_vec.y;
                if (ps.actual_movement.y - base_y - push.y).abs() < (ps.actual_movement.y - base_y).abs() {
                    let unc = rip_vec.y.abs() + ps.client_velocity.y.max(0.0);
                    ps.uncertainty.this_tick_slime_block_uncertainty = unc;
                    ps.uncertainty.next_tick_slime_block_uncertainty = unc;
                    ps.last_on_ground = false;
                    ps.last_y += push.y;
                    PlayerBaseTick::update_player_pose(ps, world, entities, inv);
                    let sc = entities.self_entity.attributes.scale.get() as f32;
                    ps.bounding_box = Aabb::from_pos_size(ps.last_x, ps.last_y, ps.last_z, ps.pose.width() * sc, ps.pose.height() * sc);
                    ps.actual_movement = Vec3d::new(ps.x - ps.last_x, ps.y - ps.last_y, ps.z - ps.last_z);
                    ps.could_skip_tick = true;
                }
            }

            PlayerBaseTick::do_base_tick(ps, world, entities, inv, packet_state);
            ticker::MovementTicker::run_player_tick(
                ps,
                world,
                entities,
                packet_state,
                vehicle_data,
                fireworks,
                inv,
                config,
                likely_kb,
                first_bread_kb,
                likely_exp,
                first_bread_exp,
                kb_offset_to_flag,
                exp_offset_to_flag,
                has_required_setback_tick1,
                on_kb_analysis,
                on_exp_analysis,
                on_noslow_analysis,
            );
            PlayerBaseTick::update_powder_snow(ps, world, entities);
            PlayerBaseTick::update_player_pose(ps, world, entities, inv);
        } else {
            // `MovementCheckRunner.java:566-596`: only check supported controllable vehicles;
            // Minecarts / Llamas / unknown entities are exempt (`was_checked = false`).
            let supported_vehicle = entities.riding_entity().is_some_and(|r| {
                matches!(
                    r.kind,
                    EntityKind::Boat
                        | EntityKind::Nautilus
                        | EntityKind::Camel
                        | EntityKind::HappyGhast
                        | EntityKind::Horse
                        | EntityKind::Pig
                        | EntityKind::Strider
                )
            });
            if supported_vehicle {
                was_checked = true;
                ps.depth_strider_level = 0.0;
                PlayerBaseTick::do_base_tick(ps, world, entities, inv, packet_state);
                ticker::MovementTicker::run_vehicle_tick(
                    ps,
                    world,
                    entities,
                    packet_state,
                    vehicle_data,
                    fireworks,
                    inv,
                    config,
                    likely_kb,
                    first_bread_kb,
                    likely_exp,
                    first_bread_exp,
                    kb_offset_to_flag,
                    exp_offset_to_flag,
                    has_required_setback_tick1,
                    on_kb_analysis,
                    on_exp_analysis,
                    on_noslow_analysis,
                );
            } else {
                ps.bounding_box = ps.collision_box_for_player(entities, ps.x, ps.y, ps.z);
            }
        }

        // 26. Offset & post-check (BEFORE end-of-tick state rotation!)
        let raw_offset = ps.predicted_velocity.vector.distance(ps.actual_movement);
        let boost_active = entities
            .riding_entity()
            .is_some_and(|r| r.current_boost_time < r.boost_time_max + 20);
        let offset = ps.uncertainty.reduce_offset(raw_offset, in_vehicle, boost_active);

        if packet_state.trying_to_riptide != client_claims_riptide {
            outcome.trigger_force_resync = true;
        }
        if has_required_setback_tick1 {
            if ps.predicted_velocity.is_jump
                && !ps.was_touching_lava
                && !ps.was_touching_water
                && (required_setback_vel.is_some_and(|v| v.y >= 0.0)
                    || !Collisions::slow_could_point_three_hit_ground_ex(
                        world,
                        ps.last_x,
                        ps.last_y,
                        ps.last_z,
                        threshold,
                        ps.is_sneaking,
                        wearing_boots,
                        ps.client_version,
                    ))
            {
                outcome.trigger_force_resync = true;
            }
            let lava_bug_fix = ps.was_touching_lava
                && ps.predicted_velocity.is_jump
                && ps.predicted_velocity.vector.y < 0.06
                && ps.predicted_velocity.vector.y > -0.02;
            if !ps.predicted_velocity.is_knockback
                && !lava_bug_fix
                && required_setback_vel.is_some_and(|v| v.length_sq() > 0.0)
            {
                outcome.trigger_force_resync = true;
            }
        }
        if !config.exploit.allow_sprint_jumping_when_using_elytra
            && ps.is_gliding
            && ps.predicted_velocity.is_jump
            && ps.is_sprinting
        {
            outcome.trigger_non_sim_setback = true;
        }

        if ps.skipped_tick_in_actual_movement
            || !was_checked
            || (was_checked && ps.could_skip_tick && ps.predicted_velocity.is_knockback)
        {
            ps.uncertainty.last_point_three.reset();
        }

        outcome.complete = PredictionComplete {
            offset,
            data: update.clone(),
            checked: was_checked,
            identifier: 0,
        };
        outcome.needs_rotation = true;
        outcome
    }

    /// Step 27: End-of-check state rotation matching `MovementCheckRunner.java:662-720`.
    /// MUST be called AFTER all post-prediction checks (`OffsetHandler`, `GroundSpoof`, `Phase`,
    /// `NoSlow`, `Velocity`, `Sprint`, `Timer`, `CompensatedFireworks`)!
    #[allow(clippy::too_many_arguments)]
    pub fn finish_tick_rotation(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &mut CompensatedEntities,
        packet_state: &mut PacketStateData,
        vehicle_data: &mut VehicleData,
        inv: &CompensatedInventory,
        outcome: &CheckOutcome,
    ) {
        if !outcome.needs_rotation {
            return;
        }
        let in_vehicle = outcome.in_vehicle;
        let was_checked = outcome.complete.checked;
        let offset = outcome.complete.offset;

        ps.was_last_prediction_complete_checked = was_checked;
        ps.last_on_ground = ps.on_ground;
        ps.last_sprinting = ps.is_sprinting;
        ps.last_sprinting_for_speed = ps.is_sprinting;
        ps.was_flying = ps.is_flying;
        ps.was_gliding = ps.is_gliding;
        if outcome.fell_before_gliding {
            ps.is_gliding = true;
        }
        if outcome.glided_after_stop {
            ps.is_gliding = false;
        }
        ps.was_swimming = ps.is_swimming;
        ps.was_sneaking = ps.is_sneaking;
        packet_state.trying_to_riptide = false;
        if in_vehicle {
            ps.is_flying = outcome.old_flying;
            ps.is_gliding = outcome.old_gliding;
            ps.is_sprinting = outcome.old_sprinting;
            ps.is_sneaking = outcome.old_sneaking;
        }
        ps.riptide_spin_attack_ticks = ps.riptide_spin_attack_ticks.saturating_sub(1);
        if ps.predicted_velocity.is_trident {
            ps.riptide_spin_attack_ticks = 20;
        }
        ps.last_movement_was_003 = !in_vehicle && ps.skipped_tick_in_actual_movement;
        ps.last_movement_was_unknown_003_reset = !in_vehicle && ps.could_skip_tick && ps.predicted_velocity.is_knockback;
        ps.could_skip_tick = false;
        ps.was_003_vertically = !in_vehicle
            && ((ps.last_movement_was_003 && ps.point_three.controls_vertical_movement(ps))
                || !ps.point_three.can_predict_next_vertical_movement()
                || !ps.point_three.was_always_certain);
        ps.could_have_hidden_stuck_reset = !in_vehicle
            && ps.last_movement_was_003
            && outcome.stuck_prev_index != ps.predicted_velocity.stuck_speed_multiplier.index;
        ps.last_packet_was_ground_packet = ps.on_ground_uncertain;
        ps.on_ground_uncertain = false;
        // Verbatim `PredictionEngineRideableUtils.applyPendingJumps` (`MovementCheckRunner.java:727`).
        while let Some((jump_boost, vid)) = vehicle_data.pending_jumps.pop_front() {
            if let Some(riding) = entities.entity_map.get_mut(&vid) {
                let can_jump = match riding.kind {
                    EntityKind::Horse => riding.has_saddle,
                    EntityKind::Camel => riding.has_saddle && riding.dash_cooldown <= 0 && ps.on_ground,
                    EntityKind::Nautilus => riding.has_saddle && riding.dash_cooldown <= 0,
                    _ => false,
                };
                if can_jump {
                    let jb = jump_boost.max(0);
                    riding.jump_power = if jb >= 90 {
                        1.0_f32
                    } else {
                        0.4_f32 + 0.4_f32 * jb as f32 / 90.0_f32
                    };
                }
            }
        }
        vehicle_data.vehicle_forward = vehicle_data.next_vehicle_forward.clamp(-0.98, 0.98);
        vehicle_data.vehicle_horizontal = vehicle_data.next_vehicle_horizontal.clamp(-0.98, 0.98);
        entities.tick_dashables();
        ps.min_attack_slow = 0;
        ps.max_attack_slow = 0;
        ps.trig.set_offset(offset, ps.actual_movement, ps.start_tick_client_vel, ps.yaw);
        let mut pt3 = ps.point_three.clone();
        pt3.end_of_tick(ps, world, inv, entities);
        ps.point_three = pt3;
        let mut sneak = ps.sneaking_estimator.clone();
        sneak.update(ps, was_checked);
        ps.sneaking_estimator = sneak;
        // Verbatim `LastInstanceManager.java:24-27`: tick `LastInstance` timers LAST!
        ps.uncertainty.tick_last_instances();
    }
}
