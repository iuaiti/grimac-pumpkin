//! GrimAC prediction engine core: `PhysicsState`, `UncertaintyHandler`,
//! `PointThreeEstimator`, `SneakingEstimator`, `GhostBlockDetector`,
//! `ModernInputTransformer`, `PlayerBaseTick`, and `MovementCheckRunner`.

pub mod engines;
pub mod ticker;

use std::collections::VecDeque;

use pumpkin_data::fluid::Fluid;
use pumpkin_data::BlockDirection;

use crate::collisions::{BlockProperties, Collisions, effect_ids, riptide_velocity};
use crate::config::GrimConfig;
use crate::data::{
    LastInstance, MainSupportingBlockData, Movement, PacketStateData, Pose, PredictionComplete,
    PositionUpdate, StuckSpeed, VectorData, VectorType, VehicleData,
};
use crate::entities::{CompensatedEntities, CompensatedFireworks, EntityKind};
use crate::latency::now_millis;
use crate::math::{Aabb, GrimMath, TrigHandler, Vec2f, Vec3d};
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
    pub fluid_height_water: f64,
    pub fluid_height_lava: f64,
    pub eye_in_lava: bool,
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
            fluid_height_water: 0.0,
            fluid_height_lava: 0.0,
            eye_in_lava: false,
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
    /// Modern 26.4.1 threshold (`0.0002`).
    #[must_use]
    pub const fn movement_threshold(&self) -> f64 {
        0.0002
    }

    #[must_use]
    pub fn max_up_step(&self, entities: &CompensatedEntities) -> f32 {
        if let Some(riding) = entities.riding_entity() {
            match riding.kind {
                EntityKind::Boat => 0.0,
                EntityKind::HappyGhast => (riding.attributes.step_height.get() as f32).max(1.0),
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

    #[must_use]
    pub fn can_glide(&self, inv: &crate::entities::CompensatedInventory) -> bool {
        let chest = inv.chestplate();
        if !chest.is_empty() && chest.has_glider && (chest.max_damage == 0 || chest.damage < chest.max_damage - 1) {
            return true;
        }
        false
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
            && (in_vehicle || !self.uncertainty.last_point_three.has_occurred_since(ticks))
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
    pub colliding_entities: VecDeque<i32>,
    pub riptide_entities: VecDeque<i32>,
    pub piston_x: VecDeque<f64>,
    pub piston_y: VecDeque<f64>,
    pub piston_z: VecDeque<f64>,
    pub slime_piston_bounces: Vec<BlockDirection>,
    pub is_step_movement: bool,
    pub is_stepping_on_slime: bool,
    pub is_stepping_on_bouncy_block: bool,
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
            colliding_entities: VecDeque::from([0]),
            riptide_entities: VecDeque::from([0]),
            piston_x: VecDeque::from([0.0]),
            piston_y: VecDeque::from([0.0]),
            piston_z: VecDeque::from([0.0]),
            slime_piston_bounces: Vec::new(),
            is_step_movement: false,
            is_stepping_on_slime: false,
            is_stepping_on_bouncy_block: false,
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
    pub fn tick(&mut self) {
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
        self.is_step_movement = false;
        self.is_stepping_on_slime = false;
        self.is_stepping_on_bouncy_block = false;
        self.is_stepping_on_honey = false;
        self.is_stepping_on_ice = false;
        self.is_stepping_near_bubble_column = false;
        self.is_stepping_near_scaffolding = false;
        self.is_stepping_near_shulker = false;
        self.slime_piston_bounces.clear();
        self.fishing_rod_pull_box = None;
    }

    pub fn push_piston(&mut self, x: f64, y: f64, z: f64) {
        if self.piston_x.len() >= 2 {
            self.piston_x.pop_front();
        }
        if self.piston_y.len() >= 2 {
            self.piston_y.pop_front();
        }
        if self.piston_z.len() >= 2 {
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
        self.is_stepping_on_bouncy_block || self.is_stepping_on_slime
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
        if explicit_003 && ps.point_three.is_certainly_stuck_horizontally() {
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

    /// Exact `UncertaintyHandler.reduceOffset`.
    #[must_use]
    pub fn reduce_offset(&self, mut offset: f64, in_vehicle: bool, rideable_boost_active: bool) -> f64 {
        if self.last_hard_colliding_lerping_entity.has_occurred_since(3) {
            offset -= 1.2;
        }
        if self.is_or_was_near_glitchy_block {
            offset -= 0.25;
        }
        if self.influenced_by_bouncy_block() && in_vehicle {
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
            || ps.uncertainty.influenced_by_bouncy_block()
    }

    #[must_use]
    pub const fn is_certainly_stuck_horizontally(&self) -> bool {
        self.stuck_horizontally
    }

    #[must_use]
    pub const fn is_certainly_stuck_vertically(&self) -> bool {
        self.stuck_vertically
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

        let stuck = self.is_certainly_stuck_vertically();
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

    #[must_use]
    fn check_for_ground(
        ps: &PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        y: f64,
    ) -> bool {
        let threshold = ps.movement_threshold();
        let probe_bb = ps
            .bounding_box
            .expand(threshold, 0.0, threshold)
            .offset(0.0, threshold, 0.0);
        let search_dist = -0.2 + y.min(0.0);
        let (res, _) = Collisions::collide(
            world,
            probe_bb,
            Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
            Vec3d::new(0.0, search_dist, 0.0),
            Vec3d::new(0.0, search_dist, 0.0),
            ps.client_velocity.y,
            0.0,
            ps.last_on_ground,
            false,
            ps.is_sneaking,
            false,
            ps.fall_distance,
            entities.self_entity.riding.is_some(),
            true,
        );
        res.y != search_dist
    }

    /// Port of `PointThreeEstimator.determineCanSkipTick` for 1.21.4+ clients that
    /// omit position packets whenever movement stays within the `0.0002` threshold.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn determine_can_skip_tick(
        &self,
        ps: &mut PhysicsState,
        speed: f32,
        init: &[VectorData],
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        config: &GrimConfig,
    ) -> bool {
        if entities.self_entity.riding.is_some() {
            return false;
        }
        if self.is_near_climbable || self.is_pushing {
            return true;
        }

        let threshold = ps.movement_threshold();
        let could_step = Self::check_for_ground(ps, world, entities, ps.client_velocity.y);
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
                entities,
            );
            for mult in &stuck_mults {
                let movement = to_zero.mul_components(mult.x, mult.y, mult.z);
                let (coll, _) = Collisions::collide(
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
                    false,
                    ps.fall_distance,
                    false,
                    false,
                );
                let likely_step_skip =
                    data.vector.y > -0.08 && data.vector.y < 0.06 && could_step;
                let min_horiz = (coll.x.hypot(coll.z)
                    - f64::from(speed) * mult.x.max(mult.z))
                .max(0.0);
                let forced_no_003 = data.is_explosion || data.is_knockback;
                let y_comp = if (!forced_no_003 && ps.last_on_ground)
                    || likely_step_skip
                    || controls_vert
                {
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

    pub fn end_of_tick(
        &mut self,
        ps: &PhysicsState,
        world: &CompensatedWorld,
        inv: &crate::entities::CompensatedInventory,
        entities: &CompensatedEntities,
    ) {
        let t = ps.movement_threshold();
        let in_vehicle = entities.self_entity.riding.is_some();
        let scale = entities.self_entity.attributes.scale.get() as f32;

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
            let (res, _) = Collisions::collide(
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
                false,
                ps.fall_distance,
                in_vehicle,
                true,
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
            0.6 + 2.0 * t as f32,
            1.8 + 2.0 * t as f32,
        );
        self.is_near_fluid = world.contains_liquid(probe);
        self.is_near_bubble = world.has_material(probe, |b, _| b.name == "bubble_column");

        let wearing_leather_boots =
            !in_vehicle && inv.boots().item_id == pumpkin_data::item::Item::LEATHER_BOOTS.id;
        let mut near_climb = false;
        for bp in probe.between_closed() {
            let sid = world.get_block_state_id(bp.0.x, bp.0.y, bp.0.z);
            let b = sid.to_block();
            if Collisions::is_climbable_block(b.name)
                || (wearing_leather_boots && b.name == "powder_snow")
                || Collisions::trapdoor_usable_as_ladder(world, bp.0.x, bp.0.y, bp.0.z, b, sid)
            {
                near_climb = true;
                break;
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

/// `SneakingEstimator`.
#[derive(Debug, Clone, Default)]
pub struct SneakingEstimator {
    pub hidden_min_x: f64,
    pub hidden_max_x: f64,
    pub hidden_min_z: f64,
    pub hidden_max_z: f64,
}

impl SneakingEstimator {
    pub fn update(&mut self, ps: &PhysicsState) {
        let true_friction = if ps.was_touching_lava {
            0.5_f64
        } else if ps.was_touching_water {
            0.96_f64
        } else if ps.is_gliding {
            1.0_f64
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

/// `ModernInputTransformer` (1.21.5+ / 26.4.1).
pub struct ModernInputTransformer;

impl ModernInputTransformer {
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
        let mut v = Vec2f::new(sideways, forward).normalized();
        if v.length_sq() != 0.0_f32 {
            v = v.scale(0.98_f32);
            if is_slowed_by_item && !in_vehicle {
                v = v.scale(0.2_f32);
            }
            if is_slow_movement {
                v = v.scale(sneaking_speed_multiplier);
            }
            // modifyInputSpeedForSquareMovement
            let len = v.length();
            if len > 0.0_f32 {
                let ux = v.x / len;
                let uz = v.y / len;
                let min_a = ux.abs().min(uz.abs());
                let max_a = ux.abs().max(uz.abs());
                if max_a > 0.0_f32 {
                    let ratio = min_a / max_a;
                    let d = (1.0_f32 + ratio * ratio).sqrt();
                    let clamped = (len * d).min(1.0_f32);
                    v = Vec2f::new(ux * clamped, uz * clamped);
                }
            }
        }
        Vec3d::new(f64::from(v.x), f64::from(vertical), f64::from(v.y))
    }

    #[must_use]
    pub fn movement_result_from_input(
        input: Vec3d,
        speed: f32,
        yaw: f32,
        trig: &TrigHandler,
    ) -> Vec3d {
        let yaw_rad = GrimMath::radians(yaw);
        let sin = f64::from(trig.sin(yaw_rad));
        let cos = f64::from(trig.cos(yaw_rad));
        let s = input.x * f64::from(speed);
        let f = input.z * f64::from(speed);
        Vec3d::new(s * cos - f * sin, input.y * f64::from(speed), f * cos + s * sin)
    }
}

/// `PlayerBaseTick` (26.4.1 fluid interaction, swimming, slow movement, pose update).
pub struct PlayerBaseTick;

impl PlayerBaseTick {
    pub fn do_base_tick(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        packet_state: &mut PacketStateData,
    ) {
        packet_state.tick_ends_since_base_tick = 0;
        ps.base_tick_addition = Vec3d::ZERO;
        ps.base_tick_water_pushing = Vec3d::ZERO;
        ps.base_tick_applied = Vec3d::ZERO;

        if ps.is_flying && ps.is_sneaking && entities.self_entity.riding.is_none() {
            let add_y = f64::from(ps.fly_speed * -3.0_f32);
            ps.client_velocity.y += add_y;
            ps.base_tick_addition.y += add_y;
            ps.base_tick_applied.y += add_y;
        }

        ps.was_was_touching_water = ps.was_touching_water;
        Self::update_fluid_interaction(ps, world, entities);
        Self::update_swimming(ps, entities);

        if ps.was_touching_water && ps.is_sneaking && !ps.is_flying && entities.self_entity.riding.is_none() {
            let add_y = -0.04_f32 as f64;
            ps.client_velocity.y += add_y;
            ps.base_tick_addition.y += add_y;
            ps.base_tick_applied.y += add_y;
        }

        let in_vehicle = entities.self_entity.riding.is_some();
        ps.is_slow_movement = if in_vehicle {
            false
        } else {
            (!ps.was_flying
                && !ps.is_swimming
                && Self::can_enter_pose(ps, world, entities, Pose::Crouching)
                && (ps.was_sneaking
                    || (!ps.is_in_bed && !Self::can_enter_pose(ps, world, entities, Pose::Standing))))
                || ((ps.pose == Pose::Swimming || (!ps.is_gliding && ps.pose == Pose::FallFlying))
                    && !ps.was_touching_water)
        };
    }

    pub fn update_fluid_interaction(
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

        let mut water_h = 0.0_f64;
        let mut lava_h = 0.0_f64;
        let mut water_flow = Vec3d::ZERO;
        let mut water_count = 0_usize;
        let mut lava_flow = Vec3d::ZERO;
        let mut lava_count = 0_usize;

        let in_vehicle = entities.self_entity.riding.is_some();
        let is_pushed_by_fluid = if in_vehicle {
            entities
                .riding_entity()
                .is_none_or(|r| r.kind != EntityKind::Nautilus)
        } else {
            !ps.is_flying
        };

        for x in min_x..=max_x {
            for y in min_y..=max_y {
                for z in min_z..=max_z {
                    let wh = world.get_water_fluid_level_at(x, y, z);
                    if wh > 0.0_f32 {
                        let top = f64::from(y) + f64::from(wh);
                        if top >= aabb.min_y {
                            water_h = water_h.max(top - aabb.min_y);
                            if is_pushed_by_fluid {
                                let mut flow = world.get_fluid_flow(x, y, z);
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
                            lava_h = lava_h.max(top - aabb.min_y);
                            if is_pushed_by_fluid {
                                let mut flow = world.get_fluid_flow(x, y, z);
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

        ps.fluid_height_water = water_h;
        ps.fluid_height_lava = lava_h;
        ps.was_touching_water = water_h > 0.0;
        ps.was_touching_lava = lava_h > 0.0;

        // Eye fluid check
        let eye_y = ps.last_y + ps.current_eye_height(entities);
        let ex = GrimMath::floor(ps.last_x);
        let ey = GrimMath::floor(eye_y);
        let ez = GrimMath::floor(ps.last_z);
        let ef_id = world.get_block_state_id(ex, ey, ez);
        let ef = Fluid::of_block_state(ef_id);
        ps.was_eye_in_water = ef.id == Fluid::WATER.id
            && eye_y <= f64::from(ey) + f64::from(world.get_water_fluid_level_at(ex, ey, ez));
        ps.eye_in_lava = ef.id == Fluid::LAVA.id
            && eye_y <= f64::from(ey) + f64::from(world.get_lava_fluid_level_at(ex, ey, ez));

        // Combine fluid impulses (V26_4 sums all fluid impulses before min-push bump).
        let mut total_impulse = Vec3d::ZERO;
        if water_count > 0 && water_flow.length_sq() >= f64::from(GrimMath::square_f32(1.0E-5_f32))
        {
            let dir = if in_vehicle {
                water_flow.normalize_vanilla()
            } else {
                water_flow * (1.0 / water_count as f64)
            };
            total_impulse += dir * 0.014;
        }
        if lava_count > 0 && lava_flow.length_sq() >= f64::from(GrimMath::square_f32(1.0E-5_f32)) {
            let dir = if in_vehicle {
                lava_flow.normalize_vanilla()
            } else {
                lava_flow * (1.0 / lava_count as f64)
            };
            total_impulse += dir * 0.002_333_333_333_333_333_5;
        }
        if !total_impulse.is_zero() {
            let next_hx = ps.client_velocity.x + total_impulse.x;
            let next_hz = ps.client_velocity.z + total_impulse.z;
            let len = total_impulse.length();
            if next_hx * next_hx + next_hz * next_hz < 9.0E-6
                && len > 1.0E-5_f32 as f64
                && len < 0.004_500_000_000_000_000_5
            {
                total_impulse =
                    total_impulse.normalize_vanilla() * 0.004_500_000_000_000_000_5;
            }
            ps.client_velocity += total_impulse;
            ps.base_tick_water_pushing += total_impulse;
            ps.base_tick_applied += total_impulse;
        }
    }

    pub fn update_swimming(ps: &mut PhysicsState, entities: &CompensatedEntities) {
        if ps.is_flying || entities.self_entity.riding.is_some() {
            ps.is_swimming = false;
            return;
        }
        if ps.is_swimming {
            ps.is_swimming = ps.last_sprinting && ps.was_touching_water;
        } else {
            ps.is_swimming = ps.last_sprinting && ps.was_eye_in_water && ps.was_touching_water;
        }
    }

    #[must_use]
    pub fn can_enter_pose(
        ps: &PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
        pose: Pose,
    ) -> bool {
        let scale = entities.self_entity.attributes.scale.get() as f32;
        let bb = Aabb::from_pos_size(ps.x, ps.y, ps.z, pose.width() * scale, pose.height() * scale)
            .expand_uniform(-(1.0E-7));
        let leather_boots = false;
        Collisions::is_empty(
            world,
            bb,
            ps.last_x,
            ps.last_y,
            ps.last_z,
            ps.is_sneaking,
            leather_boots,
            ps.fall_distance,
            entities.self_entity.riding.is_some(),
        )
    }

    pub fn update_player_pose(
        ps: &mut PhysicsState,
        world: &CompensatedWorld,
        entities: &CompensatedEntities,
    ) {
        ps.last_pose = ps.pose;
        if !Self::can_enter_pose(ps, world, entities, Pose::Swimming) {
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
        let final_pose = if entities.self_entity.riding.is_none()
            && !Self::can_enter_pose(ps, world, entities, target)
        {
            if Self::can_enter_pose(ps, world, entities, Pose::Crouching) {
                Pose::Crouching
            } else {
                Pose::Swimming
            }
        } else {
            target
        };
        ps.pose = final_pose;
    }
}

/// Top-level `MovementCheckRunner` matching all 27 steps of `MovementCheckRunner.check`.
pub struct MovementCheckRunner;

pub struct CheckOutcome {
    pub complete: PredictionComplete,
    pub trigger_force_resync: bool,
    pub trigger_non_sim_setback: bool,
    pub run_vehicle_c: bool,
}

impl MovementCheckRunner {
    #[allow(clippy::too_many_arguments)]
    pub fn check(
        ps: &mut PhysicsState,
        world: &mut CompensatedWorld,
        entities: &mut CompensatedEntities,
        packet_state: &mut PacketStateData,
        vehicle_data: &mut VehicleData,
        fireworks: &mut CompensatedFireworks,
        inv: &crate::entities::CompensatedInventory,
        config: &GrimConfig,
        update: &mut PositionUpdate,
        disable_grim: bool,
        is_spectator: bool,
        last_tx_received: i32,
        likely_kb: Option<&crate::data::VelocityData>,
        first_bread_kb: Option<&crate::data::VelocityData>,
        likely_exp: Option<&crate::data::VelocityData>,
        first_bread_exp: Option<&crate::data::VelocityData>,
        has_required_setback_tick1: bool,
        required_setback_vel: Option<Vec3d>,
        on_kb_analysis: &mut impl FnMut(f64, bool),
        on_exp_analysis: &mut impl FnMut(f64, bool),
        on_noslow_analysis: &mut impl FnMut(f64),
    ) -> CheckOutcome {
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
        };

        let in_vehicle = entities.self_entity.riding.is_some();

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
            let scale = entities.self_entity.attributes.scale.get() as f32;
            ps.bounding_box =
                Aabb::from_pos_size(ps.x, ps.y, ps.z, ps.pose.width() * scale, ps.pose.height() * scale);
            ps.uncertainty.last_horizontal_offset = 0.0;
            ps.uncertainty.last_vertical_offset = 0.0;
            outcome.complete.data = update.clone();
            return outcome;
        }

        // 2. Initialize tick flags
        ps.intersected_with_nether_portal = false;
        ps.on_ground = update.on_ground;

        // 3. Sneak-edge anti-abuse probe
        if !ps.is_flying && ps.is_sneaking && Collisions::is_above_ground(
            world,
            ps.bounding_box,
            Vec3d::new(ps.last_x, ps.last_y, ps.last_z),
            ps.last_on_ground,
            ps.fall_distance,
            ps.max_up_step(entities),
        ) {
            let moved_x = (ps.x - ps.last_x).clamp(-16.0, 16.0);
            let moved_z = (ps.z - ps.last_z).clamp(-16.0, 16.0);
            let pos_x = (moved_x + 0.05).max(0.05);
            let pos_z = (moved_z + 0.05).max(0.05);
            let neg_x = (moved_x - 0.05).min(-0.05);
            let neg_z = (moved_z - 0.05).min(-0.05);
            let step = ps.max_up_step(entities);
            let lp = Vec3d::new(ps.last_x, ps.last_y, ps.last_z);
            let (nex, nez) = Collisions::maybe_back_off_from_edge(world, ps.bounding_box, lp, pos_x, neg_z, step, ps.last_on_ground, ps.fall_distance);
            let (nwx, nwz) = Collisions::maybe_back_off_from_edge(world, ps.bounding_box, lp, neg_x, neg_z, step, ps.last_on_ground, ps.fall_distance);
            let (sex, sez) = Collisions::maybe_back_off_from_edge(world, ps.bounding_box, lp, pos_x, pos_z, step, ps.last_on_ground, ps.fall_distance);
            let (swx, swz) = Collisions::maybe_back_off_from_edge(world, ps.bounding_box, lp, neg_x, pos_z, step, ps.last_on_ground, ps.fall_distance);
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
        ps.uncertainty.tick();
        ps.uncertainty.push_piston(px, py, pz);
        ps.uncertainty.slime_piston_bounces = bounces;
        let reliable = ps.is_ticking_reliably_for(3, true, in_vehicle);
        entities.tick_interpolations(reliable, last_tx_received);

        // 5. Vehicle switch / dummy transition
        if vehicle_data.was_vehicle_switch || vehicle_data.last_dummy {
            ps.uncertainty.last_vehicle_switch.reset();
            if vehicle_data.last_dummy {
                ps.client_velocity *= 0.98;
            }
            update.is_teleport = true;
            vehicle_data.last_dummy = false;
            vehicle_data.was_vehicle_switch = false;
            if !in_vehicle && Vec3d::new(ps.x, ps.y, ps.z).distance(Vec3d::new(ps.last_x, ps.last_y, ps.last_z)) > 3.0 {
                outcome.trigger_force_resync = true;
            }
            if !in_vehicle && Collisions::on_climbable(world, ps.x, ps.y, ps.z, ps.is_gliding) {
                let mut ladder = ps.client_velocity.with_y(0.2);
                let has_lev = entities.self_entity.potion_amplifier(effect_ids::LEVITATION);
                let has_sf = entities.self_entity.has_potion(effect_ids::SLOW_FALLING);
                let air_mod = entities.self_entity.attributes.air_drag_modifier.get() as f32;
                let pre_y = ps.client_velocity.y;
                engines::PredictionEngine::static_normal_end_of_tick(ps, &mut ladder, pre_y, has_lev, has_sf, air_mod);
                ps.last_was_climbing = ladder.y;
            }
            outcome.complete.data = update.clone();
            return outcome;
        }

        // 6. Bed handling
        if ps.is_in_bed != ps.last_in_bed {
            update.is_teleport = true;
        }
        ps.last_in_bed = ps.is_in_bed;
        if ps.is_in_bed {
            return outcome;
        }

        // 7. Speed & gravity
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
        ps.is_climbing = Collisions::on_climbable(world, ps.last_x, ps.last_y, ps.last_z, ps.is_gliding);
        ps.client_controlled_vertical_collision = (ps.y % (1.0 / 64.0)).abs() < 0.000_01;
        ps.actual_movement = Vec3d::new(ps.x - ps.last_x, ps.y - ps.last_y, ps.z - ps.last_z);
        if ps.is_sprinting != ps.last_sprinting {
            entities.has_sprinting_attribute_enabled = ps.is_sprinting;
        }
        ps.last_jumping = ps.is_jumping;
        ps.is_jumping = packet_state.known_input.jump;

        let old_flying = ps.is_flying;
        let old_gliding = ps.is_gliding;
        let old_sprinting = ps.is_sprinting;
        let old_sneaking = ps.is_sneaking;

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

        // 19. Stepping-on block scan (modern: offset Y by -0.2)
        let threshold = ps.movement_threshold();
        let step_bb = ps.bounding_box.expand_uniform(threshold).offset(0.0, -0.2, 0.0);
        for bp in step_bb.between_closed() {
            let b = world.get_block_pos(bp);
            match b.name {
                "slime_block" if (f64::from(bp.0.y) + 1.0 - ps.last_y).abs() <= threshold => {
                    ps.uncertainty.is_stepping_on_slime = true;
                    ps.uncertainty.is_stepping_on_bouncy_block = true;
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
                "shelf_mushroom" => {
                    ps.uncertainty.is_stepping_on_bouncy_block = true;
                }
                n if n.ends_with("_bed") && (f64::from(bp.0.y) + 0.5625 - ps.last_y).abs() <= threshold => {
                    ps.uncertainty.is_stepping_on_bouncy_block = true;
                }
                "ice" | "packed_ice" | "blue_ice" | "frosted_ice" | "brittle_ice" => {
                    ps.uncertainty.is_stepping_on_ice = true;
                }
                _ => {}
            }
        }
        ps.uncertainty.this_tick_slime_block_uncertainty = ps.uncertainty.next_tick_slime_block_uncertainty;
        ps.uncertainty.next_tick_slime_block_uncertainty = 0.0;

        // 22. Status change timers
        if ps.is_flying != ps.was_flying {
            ps.uncertainty.last_flying_status_change.reset();
        }
        if !in_vehicle && (ps.x.abs() == 2.999_999_9E7 || ps.z.abs() == 2.999_999_9E7) {
            ps.uncertainty.last_thirty_million_hard_border.reset();
        }

        // 23. Stuck speed masks
        let has_weaving = entities.self_entity.has_potion(effect_ids::WEAVING);
        let max_stuck = Collisions::check_stuck_speed(world, ps.bounding_box, Vec3d::new(ps.x, ps.y, ps.z), threshold, true, has_weaving);
        let min_stuck = Collisions::check_stuck_speed(world, ps.bounding_box, Vec3d::new(ps.x, ps.y, ps.z), -threshold, true, has_weaving);
        ps.stuck_speed_multiplier_mask = max_stuck;
        ps.min_stuck_speed_multiplier_mask = min_stuck;
        let stuck_prev = ps.last_stuck_speed_multiplier;
        ps.should_simulate_stuck_speed = max_stuck != min_stuck
            || max_stuck.count_ones() > 1
            || ((min_stuck & stuck_prev.index) == 0 && stuck_prev.index != 0);
        if max_stuck != 0 {
            ps.last_stuck_speed_multiplier = StuckSpeed::NONE;
        }

        ps.start_tick_client_vel = ps.client_velocity;
        let mut was_checked = false;

        // 25. Main simulation dispatch
        if entities.self_entity.is_dead || entities.riding_entity().is_some_and(|r| r.is_dead) {
            ps.predicted_velocity = VectorData::new(Vec3d::ZERO, VectorType::Dead);
            ps.client_velocity = Vec3d::ZERO;
        } else if disable_grim || is_spectator || ps.is_flying || (config.exempt_elytra && ps.is_gliding) {
            ps.predicted_velocity = VectorData::new(ps.actual_movement, VectorType::Spectator);
            ps.client_velocity = ps.actual_movement;
            ps.gravity = 0.0;
            let air_mod = entities.self_entity.attributes.air_drag_modifier.get() as f32;
            ps.friction = BlockProperties::modified_air_drag(0.91_f32, air_mod);
            ps.client_velocity.x *= f64::from(ps.friction);
            ps.client_velocity.y *= f64::from(BlockProperties::modified_air_drag(0.98_f32, air_mod));
            ps.client_velocity.z *= f64::from(ps.friction);
        } else if !in_vehicle {
            was_checked = true;
            ps.depth_strider_level = entities.self_entity.attributes.water_movement_efficiency.get() as f32;
            ps.sneaking_speed_multiplier = entities.self_entity.attributes.sneaking_speed.get() as f32;
            ps.vertical_collision = false;

            // Ground riptide pre-push
            if ps.last_on_ground && packet_state.trying_to_riptide {
                let rip_level = inv.held_item().riptide_level.max(inv.off_hand().riptide_level);
                let rip_vec = riptide_velocity(rip_level, ps.yaw, ps.pitch, ps.vertical_collision, &ps.trig);
                let (push, _) = Collisions::collide(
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
                    false,
                    ps.fall_distance,
                    false,
                    false,
                );
                ps.vertical_collision = push.y != (1.199_999_9_f32 as f64);
                let base_y = ps.client_velocity.y + rip_vec.y;
                if (ps.actual_movement.y - base_y - push.y).abs() < (ps.actual_movement.y - base_y).abs() {
                    let unc = rip_vec.y.abs() + ps.client_velocity.y.max(0.0);
                    ps.uncertainty.this_tick_slime_block_uncertainty = unc;
                    ps.uncertainty.next_tick_slime_block_uncertainty = unc;
                    ps.last_on_ground = false;
                    ps.last_y += push.y;
                    PlayerBaseTick::update_player_pose(ps, world, entities);
                    let scale = entities.self_entity.attributes.scale.get() as f32;
                    ps.bounding_box = Aabb::from_pos_size(ps.last_x, ps.last_y, ps.last_z, ps.pose.width() * scale, ps.pose.height() * scale);
                    ps.actual_movement = Vec3d::new(ps.x - ps.last_x, ps.y - ps.last_y, ps.z - ps.last_z);
                    ps.could_skip_tick = true;
                }
            }

            PlayerBaseTick::do_base_tick(ps, world, entities, packet_state);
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
                has_required_setback_tick1,
                on_kb_analysis,
                on_exp_analysis,
                on_noslow_analysis,
            );
            PlayerBaseTick::update_player_pose(ps, world, entities);
        } else {
            was_checked = true;
            ps.depth_strider_level = 0.0;
            PlayerBaseTick::do_base_tick(ps, world, entities, packet_state);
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
                has_required_setback_tick1,
                on_kb_analysis,
                on_exp_analysis,
                on_noslow_analysis,
            );
        }

        // 26. Offset & post-check
        let raw_offset = ps.predicted_velocity.vector.distance(ps.actual_movement);
        let boost_active = entities
            .riding_entity()
            .is_some_and(|r| r.current_boost_time < r.boost_time_max + 20 && r.boost_time_max > 0);
        let offset = ps.uncertainty.reduce_offset(raw_offset, in_vehicle, boost_active);

        if packet_state.trying_to_riptide != client_claims_riptide {
            outcome.trigger_force_resync = true;
        }
        if has_required_setback_tick1 {
            if ps.predicted_velocity.is_jump
                && !ps.was_touching_lava
                && !ps.was_touching_water
                && (required_setback_vel.is_some_and(|v| v.y >= 0.0)
                    || !Collisions::slow_could_point_three_hit_ground(world, ps.last_x, ps.last_y, ps.last_z, threshold))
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

        if ps.skipped_tick_in_actual_movement || !was_checked || (was_checked && ps.could_skip_tick && ps.predicted_velocity.is_knockback) {
            ps.uncertainty.last_point_three.reset();
        }

        outcome.complete = PredictionComplete {
            offset,
            data: update.clone(),
            checked: was_checked,
            identifier: 0,
        };
        ps.was_last_prediction_complete_checked = was_checked;

        // 27. End-of-check state rotation
        ps.last_on_ground = ps.on_ground;
        ps.last_sprinting = ps.is_sprinting;
        ps.last_sprinting_for_speed = ps.is_sprinting;
        ps.was_flying = ps.is_flying;
        ps.was_gliding = ps.is_gliding;
        ps.was_swimming = ps.is_swimming;
        ps.was_sneaking = ps.is_sneaking;
        packet_state.trying_to_riptide = false;
        if in_vehicle {
            ps.is_flying = old_flying;
            ps.is_gliding = old_gliding;
            ps.is_sprinting = old_sprinting;
            ps.is_sneaking = old_sneaking;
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
            && ps.stuck_speed_multiplier_mask != ps.predicted_velocity.stuck_speed_multiplier.index;
        ps.last_packet_was_ground_packet = ps.on_ground_uncertain;
        ps.on_ground_uncertain = false;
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
        sneak.update(ps);
        ps.sneaking_estimator = sneak;

        outcome
    }
}
