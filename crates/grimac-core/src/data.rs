//! Core GrimAC data structs and enums ported from `ac.grim.grimac.utils.data`,
//! `utils.enums`, `utils.change`, and `utils.anticheat.update`.

use std::collections::VecDeque;

use pumpkin_data::{BlockDirection, BlockStateId};
use pumpkin_util::math::position::BlockPos;

use crate::math::{Aabb, GrimMath, Vec3d};

/// All 28 `VectorData.VectorType` variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VectorType {
    Normal,
    Swimhop,
    Climbable,
    Knockback,
    FirstBreadKnockback,
    HackyClimbable,
    Teleport,
    SkippedTicks,
    Explosion,
    FirstBreadExplosion,
    InputResult,
    StuckMultiplier,
    Spectator,
    Dead,
    Jump,
    SurfaceSwimming,
    SwimmingSpace,
    BestVelPicked,
    Firework,
    Lenience,
    TridentJump,
    Trident,
    SlimePistonBounce,
    ZeroPointZeroThree,
    AttackSlow,
    FlipSneaking,
    FlipUseItem,
    EntityPushing,
}

/// Stuck-speed multipliers matching `StuckSpeed`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StuckSpeed {
    pub name: &'static str,
    pub index: u8,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl StuckSpeed {
    pub const NONE: Self = Self {
        name: "none",
        index: 0,
        x: 1.0,
        y: 1.0,
        z: 1.0,
    };
    pub const COBWEB: Self = Self {
        name: "cobweb",
        index: 1,
        x: 0.25,
        y: 0.05_f32 as f64,
        z: 0.25,
    };
    /// Note: preserves GrimAC's literal debug name `"cobweb_waving"`.
    pub const COBWEB_WEAVING: Self = Self {
        name: "cobweb_waving",
        index: 1 << 1,
        x: 0.5,
        y: 0.25,
        z: 0.5,
    };
    pub const SWEET_BERRY_BUSH: Self = Self {
        name: "sweet_berry_bush",
        index: 1 << 2,
        x: 0.8_f32 as f64,
        y: 0.75,
        z: 0.8_f32 as f64,
    };
    pub const POWDER_SNOW: Self = Self {
        name: "powder_snow",
        index: 1 << 3,
        x: 0.9_f32 as f64,
        y: 1.5,
        z: 0.9_f32 as f64,
    };

    #[must_use]
    pub const fn all_non_none() -> [Self; 4] {
        [
            Self::COBWEB,
            Self::COBWEB_WEAVING,
            Self::SWEET_BERRY_BUSH,
            Self::POWDER_SNOW,
        ]
    }
}

/// Candidate velocity vector carrying lineage flags matching `VectorData`.
#[derive(Debug, Clone)]
pub struct VectorData {
    pub vector: Vec3d,
    pub vector_type: VectorType,
    pub input: Option<Vec3d>,
    pub pre_uncertainty: Option<Box<Self>>,
    pub stuck_speed_multiplier: StuckSpeed,
    pub is_knockback: bool,
    pub is_first_bread_kb: bool,
    pub is_explosion: bool,
    pub is_first_bread_explosion: bool,
    pub is_trident: bool,
    pub is_zero_point_zero_three: bool,
    pub is_swim_hop: bool,
    pub is_flip_sneaking: bool,
    pub is_flip_item: bool,
    pub is_jump: bool,
    pub is_attack_slow: bool,
}

impl VectorData {
    #[must_use]
    pub const fn new(vector: Vec3d, vector_type: VectorType) -> Self {
        let mut s = Self {
            vector,
            vector_type,
            input: None,
            pre_uncertainty: None,
            stuck_speed_multiplier: StuckSpeed::NONE,
            is_knockback: false,
            is_first_bread_kb: false,
            is_explosion: false,
            is_first_bread_explosion: false,
            is_trident: false,
            is_zero_point_zero_three: false,
            is_swim_hop: false,
            is_flip_sneaking: false,
            is_flip_item: false,
            is_jump: false,
            is_attack_slow: false,
        };
        s.apply_flag(vector_type);
        s
    }

    const fn apply_flag(&mut self, t: VectorType) {
        match t {
            VectorType::Knockback => self.is_knockback = true,
            VectorType::FirstBreadKnockback => {
                self.is_knockback = true;
                self.is_first_bread_kb = true;
            }
            VectorType::Explosion => self.is_explosion = true,
            VectorType::FirstBreadExplosion => {
                self.is_explosion = true;
                self.is_first_bread_explosion = true;
            }
            VectorType::Trident => self.is_trident = true,
            VectorType::ZeroPointZeroThree => self.is_zero_point_zero_three = true,
            VectorType::Swimhop => self.is_swim_hop = true,
            VectorType::FlipSneaking => self.is_flip_sneaking = true,
            VectorType::FlipUseItem => self.is_flip_item = true,
            VectorType::Jump => self.is_jump = true,
            VectorType::AttackSlow => self.is_attack_slow = true,
            _ => {}
        }
    }

    #[must_use]
    pub fn return_new_modified(&self, new_vec: Vec3d, vector_type: VectorType) -> Self {
        let mut next = self.clone();
        next.vector = new_vec;
        next.vector_type = vector_type;
        next.apply_flag(vector_type);
        next
    }

    pub fn add_vector_type(&mut self, vector_type: VectorType) {
        self.apply_flag(vector_type);
    }
}

/// Player movement pose enum matching GrimAC `Pose`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Pose {
    #[default]
    Standing,
    FallFlying,
    Sleeping,
    Swimming,
    SpinAttack,
    Crouching,
    Dying,
    NineCrouching,
    LongJumping,
}

impl Pose {
    #[must_use]
    pub const fn width(self) -> f32 {
        match self {
            Self::Sleeping | Self::Dying => 0.2,
            _ => 0.6,
        }
    }

    #[must_use]
    pub const fn height(self) -> f32 {
        match self {
            Self::FallFlying | Self::Swimming | Self::SpinAttack => 0.6,
            Self::Sleeping | Self::Dying => 0.2,
            Self::Crouching => 1.5,
            Self::NineCrouching => 1.65,
            Self::Standing | Self::LongJumping => 1.8,
        }
    }

    #[must_use]
    pub const fn eye_height(self) -> f32 {
        match self {
            Self::FallFlying | Self::Swimming | Self::SpinAttack => 0.4,
            Self::Sleeping | Self::Dying => 0.2,
            Self::Crouching => 1.27,
            Self::NineCrouching | Self::LongJumping => 1.54,
            Self::Standing => 1.62,
        }
    }
}

/// `BoatEntityStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BoatEntityStatus {
    #[default]
    Unknown,
    InWater,
    UnderWater,
    UnderFlowingWater,
    OnLand,
    InAir,
}

/// `SprintingState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SprintingState {
    Started,
    Stopping,
    #[default]
    Stopped,
}

/// Active hand enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hand {
    #[default]
    MainHand,
    OffHand,
}

/// `KnownInput` (1.21.2+ / 26.4.1 `SPlayerInput`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KnownInput {
    pub forward: bool,
    pub backward: bool,
    pub left: bool,
    pub right: bool,
    pub jump: bool,
    pub shift: bool,
    pub sprint: bool,
}

impl KnownInput {
    pub const DEFAULT: Self = Self {
        forward: false,
        backward: false,
        left: false,
        right: false,
        jump: false,
        shift: false,
        sprint: false,
    };

    #[must_use]
    pub const fn from_bits(bits: i8) -> Self {
        Self {
            forward: (bits & 0x01) != 0,
            backward: (bits & 0x02) != 0,
            left: (bits & 0x04) != 0,
            right: (bits & 0x08) != 0,
            jump: (bits & 0x10) != 0,
            shift: (bits & 0x20) != 0,
            sprint: (bits & 0x40) != 0,
        }
    }

    #[must_use]
    pub const fn moving(self) -> bool {
        self.forward || self.backward || self.left || self.right || self.jump
    }
}

/// `MainSupportingBlockData`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MainSupportingBlockData {
    pub block_pos: Option<BlockPos>,
    pub on_ground: bool,
}

impl MainSupportingBlockData {
    pub const AIR_OFF_GROUND: Self = Self {
        block_pos: None,
        on_ground: false,
    };
    pub const AIR_ON_GROUND: Self = Self {
        block_pos: None,
        on_ground: true,
    };

    #[must_use]
    pub const fn last_on_ground_and_no_block(self) -> bool {
        self.block_pos.is_none() && self.on_ground
    }
}

/// Simple tick-distance counter matching `LastInstance`.
#[derive(Debug, Clone, Copy)]
pub struct LastInstance {
    ticks_since: i32,
}

impl Default for LastInstance {
    fn default() -> Self {
        Self { ticks_since: 100 }
    }
}

impl LastInstance {
    #[must_use]
    pub const fn has_occurred_since(self, ticks: i32) -> bool {
        self.ticks_since <= ticks
    }

    pub const fn reset(&mut self) {
        self.ticks_since = 0;
    }

    pub const fn tick(&mut self) {
        if self.ticks_since < 100 {
            self.ticks_since += 1;
        }
    }
}

/// Per-hand use-item history matching `LastUseItem<I>`.
#[derive(Debug, Clone)]
pub struct LastUseItem {
    pub main_hand_ticks: i32,
    pub off_hand_ticks: i32,
    pub started_with_main: Option<u16>,
    pub started_with_off: Option<u16>,
    pub from_server: Vec<u16>,
    pub server_started_main_hand: bool,
}

impl Default for LastUseItem {
    fn default() -> Self {
        Self {
            main_hand_ticks: i32::MAX,
            off_hand_ticks: i32::MAX,
            started_with_main: None,
            started_with_off: None,
            from_server: Vec::new(),
            server_started_main_hand: false,
        }
    }
}

impl LastUseItem {
    pub fn on_use_item(&mut self, main_hand: bool, item_id: u16) {
        if main_hand {
            self.main_hand_ticks = 0;
            self.started_with_main = Some(item_id);
        } else {
            self.off_hand_ticks = 0;
            self.started_with_off = Some(item_id);
        }
    }

    pub fn on_server_started_use(&mut self, main_hand: bool, item_id: u16) {
        self.server_started_main_hand = main_hand;
        self.from_server.push(item_id);
    }

    pub fn on_tick(&mut self, held_in_main: u16) {
        if self.main_hand_ticks < i32::MAX {
            self.main_hand_ticks += 1;
            if self.started_with_main != Some(held_in_main) {
                self.main_hand_ticks = i32::MAX;
            }
        }
        if self.off_hand_ticks < i32::MAX {
            self.off_hand_ticks += 1;
        }
    }

    pub fn on_release(&mut self, held_in_main: u16) {
        if self.started_with_main == Some(held_in_main) {
            self.main_hand_ticks = i32::MAX;
        }
    }

    #[must_use]
    pub fn client_started(&self, main_hand: bool, item_id: u16, for_ticks: i32) -> bool {
        if main_hand {
            self.started_with_main == Some(item_id) && self.main_hand_ticks >= for_ticks && self.main_hand_ticks < i32::MAX
        } else {
            self.started_with_off == Some(item_id) && self.off_hand_ticks >= for_ticks && self.off_hand_ticks < i32::MAX
        }
    }

    #[must_use]
    pub fn server_may_have_started(&self, main_hand: bool, item_id: u16, _for_ticks: i32) -> bool {
        self.server_started_main_hand == main_hand && self.from_server.contains(&item_id)
    }
}

/// Network-synced packet state matching `PacketStateData`.
#[derive(Debug, Clone)]
pub struct PacketStateData {
    pub packet_player_on_ground: bool,
    pub last_packet_was_teleport: bool,
    pub cancel_duplicate_packet: bool,
    pub last_packet_was_1_17_duplicate: bool,
    pub last_transaction_packet_was_valid: bool,
    pub last_slot_selected: i32,
    pub item_in_use_hand: Hand,
    pub last_riptide_ms: u64,
    pub trying_to_riptide: bool,
    pub last_use_item: LastUseItem,
    pub riptide_use_unproven: bool,
    pub tick_ends_since_base_tick: i32,
    pub slowed_by_using_item_transaction: i32,
    pub gliding_change_transaction: i32,
    slowed_by_using_item_slot: i32,
    pub received_steer_vehicle: bool,
    pub did_last_last_movement_include_position: bool,
    pub did_last_movement_include_position: bool,
    pub did_send_movement_before_tick_end: bool,
    pub known_input: KnownInput,
    pub had_jump_input: bool,
    pub last_claimed_position: Vec3d,
    pub last_health: f32,
    pub last_saturation: f32,
    pub last_food: i32,
    pub last_server_trans_was_valid: bool,
    pub sending_bundle_packet: bool,
    pub shows_death_screen: bool,
    pub horse_interact_caused_forced_rotation: bool,
}

impl Default for PacketStateData {
    fn default() -> Self {
        Self {
            packet_player_on_ground: false,
            last_packet_was_teleport: false,
            cancel_duplicate_packet: false,
            last_packet_was_1_17_duplicate: false,
            last_transaction_packet_was_valid: false,
            last_slot_selected: 0,
            item_in_use_hand: Hand::MainHand,
            last_riptide_ms: 0,
            trying_to_riptide: false,
            last_use_item: LastUseItem::default(),
            riptide_use_unproven: false,
            tick_ends_since_base_tick: 2,
            slowed_by_using_item_transaction: i32::MIN,
            gliding_change_transaction: i32::MIN,
            slowed_by_using_item_slot: i32::MIN,
            received_steer_vehicle: false,
            did_last_last_movement_include_position: false,
            did_last_movement_include_position: false,
            did_send_movement_before_tick_end: false,
            known_input: KnownInput::DEFAULT,
            had_jump_input: false,
            last_claimed_position: Vec3d::ZERO,
            last_health: 20.0,
            last_saturation: 5.0,
            last_food: 20,
            last_server_trans_was_valid: false,
            sending_bundle_packet: false,
            shows_death_screen: true,
            horse_interact_caused_forced_rotation: false,
        }
    }
}

impl PacketStateData {
    pub const fn set_slowed_by_using_item(&mut self, slowed: bool) {
        self.slowed_by_using_item_slot = if slowed {
            self.last_slot_selected
        } else {
            i32::MIN
        };
    }

    #[must_use]
    pub const fn is_slowed_by_using_item(&self) -> bool {
        self.slowed_by_using_item_slot != i32::MIN
    }

    #[must_use]
    pub const fn slowed_by_using_item_slot(&self) -> i32 {
        self.slowed_by_using_item_slot
    }
}

/// Bitmask for relative teleport flags matching `PositionFlag`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelativeFlags(pub u16);

impl RelativeFlags {
    pub const X: Self = Self(1 << 0);
    pub const Y: Self = Self(1 << 1);
    pub const Z: Self = Self(1 << 2);
    pub const YAW: Self = Self(1 << 3);
    pub const PITCH: Self = Self(1 << 4);
    pub const DELTA_X: Self = Self(1 << 5);
    pub const DELTA_Y: Self = Self(1 << 6);
    pub const DELTA_Z: Self = Self(1 << 7);
    pub const ROTATE_DELTA: Self = Self(1 << 8);

    #[must_use]
    pub const fn has(self, flag: Self) -> bool {
        (self.0 & flag.0) != 0
    }

    #[must_use]
    pub const fn or(self, flag: Self) -> Self {
        Self(self.0 | flag.0)
    }

    #[must_use]
    pub const fn is_relative_pos(self) -> bool {
        self.has(Self::X) || self.has(Self::Y) || self.has(Self::Z)
    }
}

/// `RotationData` for `BadPacketsB`.
#[derive(Debug, Clone, Copy)]
pub struct RotationData {
    pub yaw: f32,
    pub pitch: f32,
    pub relative_yaw: bool,
    pub relative_pitch: bool,
    pub transaction: i32,
}

impl RotationData {
    #[must_use]
    pub fn from_server(
        yaw: f32,
        pitch: f32,
        relative_yaw: bool,
        relative_pitch: bool,
        transaction: i32,
    ) -> Self {
        let clamped_pitch = if relative_pitch {
            pitch
        } else {
            GrimMath::normalize_pitch(pitch)
        };
        Self {
            yaw,
            pitch: clamped_pitch,
            relative_yaw,
            relative_pitch,
            transaction,
        }
    }

    #[must_use]
    pub fn allow_rotation(self, rx_yaw: f32, rx_pitch: f32) -> bool {
        (self.relative_yaw || self.yaw == rx_yaw) && (self.relative_pitch || self.pitch == rx_pitch)
    }
}

/// `TeleportData`.
#[derive(Debug, Clone)]
pub struct TeleportData {
    pub location: Vec3d,
    pub yaw: f32,
    pub pitch: f32,
    pub velocity: Option<Vec3d>,
    pub flags: RelativeFlags,
    pub transaction: i32,
    pub teleport_id: i32,
    pub sent_ms: u64,
}

impl TeleportData {
    #[must_use]
    pub fn is_valid_rotation(&self, rx_yaw: f32, rx_pitch: f32) -> bool {
        let yaw_ok = self.flags.has(RelativeFlags::YAW)
            || ((self.yaw % 360.0) - (rx_yaw % 360.0)).abs() < 0.05
            || (self.yaw - rx_yaw).abs() < 0.05;
        let pitch_ok = self.flags.has(RelativeFlags::PITCH)
            || (GrimMath::normalize_pitch(self.pitch) - GrimMath::normalize_pitch(rx_pitch)).abs()
                < 0.05;
        yaw_ok && pitch_ok
    }

    pub fn modify_vector(&self, velocity: &mut Vec3d, last_was_climbing: &mut f64, can_swim_hop: &mut bool) {
        if let Some(delta) = self.velocity {
            if self.flags.has(RelativeFlags::DELTA_X) {
                velocity.x += delta.x;
            } else {
                velocity.x = delta.x;
            }
            if self.flags.has(RelativeFlags::DELTA_Y) {
                velocity.y += delta.y;
            } else {
                velocity.y = delta.y;
                *last_was_climbing = 0.0;
                *can_swim_hop = false;
            }
            if self.flags.has(RelativeFlags::DELTA_Z) {
                velocity.z += delta.z;
            } else {
                velocity.z = delta.z;
            }
        }
    }
}

/// `SetBackData`.
#[derive(Debug, Clone)]
pub struct SetBackData {
    pub teleport_data: TeleportData,
    pub yaw: f32,
    pub pitch: f32,
    pub velocity: Option<Vec3d>,
    pub vehicle: bool,
    pub on_ground: bool,
    pub is_complete: bool,
    pub is_plugin: bool,
    pub ticks_complete: i32,
}

impl SetBackData {
    pub const fn tick(&mut self) {
        if self.is_complete {
            self.ticks_complete += 1;
        }
    }
}

/// `TeleportAcceptData`.
#[derive(Debug, Clone, Default)]
pub struct TeleportAcceptData {
    pub is_teleport: bool,
    pub setback: Option<SetBackData>,
    pub teleport_data: Option<TeleportData>,
}

/// `VelocityData` for KB / Explosion sandwich compensation.
#[derive(Debug, Clone)]
pub struct VelocityData {
    pub entity_id: i32,
    pub transaction: i32,
    pub is_setback: bool,
    pub vector: Vec3d,
    pub offset: f64,
}

impl VelocityData {
    #[must_use]
    pub const fn new(entity_id: i32, transaction: i32, is_setback: bool, vector: Vec3d) -> Self {
        Self {
            entity_id,
            transaction,
            is_setback,
            vector,
            offset: i32::MAX as f64,
        }
    }
}

/// `VehicleData`.
#[derive(Debug, Clone, Default)]
pub struct VehicleData {
    pub boat_underwater: bool,
    pub last_yd: f64,
    pub mid_tick_y: f64,
    pub land_friction: f32,
    pub status: BoatEntityStatus,
    pub old_status: BoatEntityStatus,
    pub water_level: f64,
    pub delta_rotation: f32,
    pub next_vehicle_horizontal: f32,
    pub next_vehicle_forward: f32,
    pub vehicle_horizontal: f32,
    pub vehicle_forward: f32,
    pub last_dummy: bool,
    pub was_vehicle_switch: bool,
    pub player_pitch: f32,
    pub player_yaw: f32,
    pub pending_jumps: VecDeque<(i32, i32)>, // (jump_boost, vehicle_entity_id)
    pub vehicle_teleports: VecDeque<(i32, Vec3d)>,
    pub camel_sprinting_state: SprintingState,
}

/// `PistonData`.
#[derive(Debug, Clone)]
pub struct PistonData {
    pub is_push: bool,
    pub has_slime_block: bool,
    pub has_honey_block: bool,
    pub direction: BlockDirection,
    pub last_transaction_sent: i32,
    pub ticks_alive: i32,
    pub boxes: Vec<Aabb>,
}

impl PistonData {
    pub const fn tick_if_guaranteed_finished(&mut self) -> bool {
        self.ticks_alive += 1;
        self.ticks_alive >= 10
    }
}

/// `ShulkerData`.
#[derive(Debug, Clone)]
pub struct ShulkerData {
    pub last_transaction_sent: i32,
    pub is_closing: bool,
    pub entity_id: Option<i32>,
    pub block_pos: Option<BlockPos>,
    pub ticks_opening_closing: i32,
}

impl ShulkerData {
    pub const fn tick_if_guaranteed_finished(&mut self) -> bool {
        if self.is_closing {
            self.ticks_opening_closing += 1;
            self.ticks_opening_closing >= 25
        } else {
            false
        }
    }
}

/// `CooldownData`.
#[derive(Debug, Clone, Copy)]
pub struct CooldownData {
    pub ticks_remaining: i32,
    pub transaction: i32,
}

/// `BlockModification.Cause`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockModCause {
    StartDigging,
    ApplyBlockChanges,
    HandleNettySyncTransaction,
    Other,
}

/// `BlockModification`.
#[derive(Debug, Clone, Copy)]
pub struct BlockModification {
    pub old_state: BlockStateId,
    pub new_state: BlockStateId,
    pub location: BlockPos,
    pub tick: i32,
    pub cause: BlockModCause,
}

/// `PlayerBlockHistory`.
#[derive(Debug, Default)]
pub struct PlayerBlockHistory {
    entries: VecDeque<BlockModification>,
}

impl PlayerBlockHistory {
    pub fn add(&mut self, m: BlockModification) {
        self.entries.push_back(m);
    }

    pub fn cleanup(&mut self, max_tick: i32) {
        while let Some(front) = self.entries.front() {
            if max_tick - front.tick > 0 {
                self.entries.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn any_recent(&self, mut pred: impl FnMut(&BlockModification) -> bool) -> bool {
        self.entries.iter().any(&mut pred)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// `Movement` segment for 1.21.5+ / 26.4 `BlockEffectsResolver`.
#[derive(Debug, Clone, Copy)]
pub struct Movement {
    pub from: Vec3d,
    pub to: Vec3d,
    pub axis_dependent_original_movement: Option<Vec3d>,
}

/// `PositionUpdate`.
#[derive(Debug, Clone)]
pub struct PositionUpdate {
    pub from: Vec3d,
    pub to: Vec3d,
    pub on_ground: bool,
    pub setback: Option<SetBackData>,
    pub teleport_data: Option<TeleportData>,
    pub is_teleport: bool,
}

/// `RotationUpdate`.
#[derive(Debug, Clone, Copy)]
pub struct RotationUpdate {
    pub old_yaw: f32,
    pub old_pitch: f32,
    pub new_yaw: f32,
    pub new_pitch: f32,
}

impl RotationUpdate {
    #[must_use]
    pub fn delta_yaw(self) -> f32 {
        self.new_yaw - self.old_yaw
    }

    #[must_use]
    pub fn delta_pitch(self) -> f32 {
        self.new_pitch - self.old_pitch
    }

    #[must_use]
    pub fn delta_yaw_abs(self) -> f32 {
        self.delta_yaw().abs()
    }

    #[must_use]
    pub fn delta_pitch_abs(self) -> f32 {
        self.delta_pitch().abs()
    }
}

/// `VehiclePositionUpdate`.
#[derive(Debug, Clone, Copy)]
pub struct VehiclePositionUpdate {
    pub from: Vec3d,
    pub to: Vec3d,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    pub is_teleport: bool,
}

/// `PredictionComplete`.
#[derive(Debug, Clone)]
pub struct PredictionComplete {
    pub offset: f64,
    pub data: PositionUpdate,
    pub checked: bool,
    pub identifier: i32,
}

/// Digging action matching `SPlayerAction::Status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiggingAction {
    StartedDigging,
    CancelledDigging,
    FinishedDigging,
    DropItemStack,
    DropItem,
    ReleaseItemInUse,
    SwapItem,
    SpearJab,
    ChangeDestroyDirection,
    CancelUseItem,
}

impl DiggingAction {
    #[must_use]
    pub const fn from_i32(v: i32) -> Option<Self> {
        match v {
            0 => Some(Self::StartedDigging),
            1 => Some(Self::CancelledDigging),
            2 => Some(Self::FinishedDigging),
            3 => Some(Self::DropItemStack),
            4 => Some(Self::DropItem),
            5 => Some(Self::ReleaseItemInUse),
            6 => Some(Self::SwapItem),
            7 => Some(Self::SpearJab),
            8 => Some(Self::ChangeDestroyDirection),
            9 => Some(Self::CancelUseItem),
            _ => None,
        }
    }

    #[must_use]
    pub const fn can_cancel_modern(self) -> bool {
        !matches!(
            self,
            Self::ReleaseItemInUse
                | Self::CancelUseItem
                | Self::DropItem
                | Self::DropItemStack
        )
    }
}

/// `BlockBreak` context.
#[derive(Debug, Clone)]
pub struct BlockBreakContext {
    pub position: BlockPos,
    pub face_id: u8,
    pub face: Option<BlockDirection>,
    pub action: DiggingAction,
    pub sequence: i32,
    pub state_id: BlockStateId,
    pub cancelled: bool,
    pub mining_start_damage: Option<f32>,
}

/// `BlockPlace` context.
#[derive(Debug, Clone)]
pub struct BlockPlaceContext {
    pub position: BlockPos,
    pub face_id: i32,
    pub face: Option<BlockDirection>,
    pub hand: Hand,
    pub cursor: Vec3d,
    pub inside_block: bool,
    pub sequence: i32,
    pub against_state_id: BlockStateId,
    pub item_id: u16,
    pub is_block: bool,
    pub cancelled: bool,
    pub replace_clicked: bool,
}

/// `PendingPredictionFlags<T>`.
#[derive(Debug)]
pub struct PendingPredictionFlags<T> {
    pending: Vec<T>,
    processing: Vec<T>,
}

impl<T> Default for PendingPredictionFlags<T> {
    fn default() -> Self {
        Self {
            pending: Vec::new(),
            processing: Vec::new(),
        }
    }
}

impl<T> PendingPredictionFlags<T> {
    pub fn add(&mut self, item: T) {
        self.pending.push(item);
    }

    pub fn drain(&mut self, reliable: bool, mut emit: impl FnMut(T)) {
        if self.pending.is_empty() || !self.processing.is_empty() {
            return;
        }
        if !reliable {
            self.pending.clear();
            return;
        }
        std::mem::swap(&mut self.pending, &mut self.processing);
        for item in self.processing.drain(..) {
            emit(item);
        }
    }
}

/// `GrimProcessor` packet-type helpers for 26.4.1.
#[inline]
#[must_use]
pub const fn is_async_packet(packet_id: i32, keep_alive_id: i32, chunk_batch_id: i32, rp_id: i32) -> bool {
    packet_id == keep_alive_id || packet_id == chunk_batch_id || packet_id == rp_id
}
