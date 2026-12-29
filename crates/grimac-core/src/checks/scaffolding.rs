//! ALL 9 scaffolding/block-place checks: `AirLiquidPlace`, `DuplicateRotPlace`,
//! `FabricatedPlace`, `FarPlace`, `InvalidPlaceCursor`, `InvalidPlaceFace`,
//! `MultiPlace`, `PositionPlace`, `RotationPlace`.

use pumpkin_data::BlockDirection;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::version::JavaMinecraftVersion;

use crate::collisions::Collisions;
use crate::config::GrimConfig;
use crate::data::{BlockModCause, BlockPlaceContext, PlayerBlockHistory, RotationUpdate};
use crate::math::{Aabb, Ray, ReachUtils, TrigHandler, Vec3d};
use crate::punishment::PunishmentManager;
use crate::world::CompensatedWorld;

use super::{CheckMeta, CheckState, FlagEvent};

const MAX_DOUBLE_ERROR: f64 = 7.450_580_596_923_828E-9; // ulp(30_000_000.0) * 2.0
const FLOAT_STEP_AT_ONE: f64 = f32::EPSILON as f64;

#[derive(Debug)]
pub struct ScaffoldingChecks {
    pub air_liquid_place: CheckState,
    pub duplicate_rot_place: CheckState,
    dr_delta_x: f64,
    dr_delta_y: f64,
    dr_delta_dots_x: f64,
    dr_last_placed_dx: f64,
    dr_rotated: bool,
    pub fabricated_place: CheckState,
    pub far_place: CheckState,
    pub invalid_place_cursor: CheckState,
    pub invalid_place_face: CheckState,
    pub multi_place: CheckState,
    mp_has_placed: bool,
    mp_last_face: Option<BlockDirection>,
    mp_last_cursor: Vec3d,
    mp_last_pos: Option<BlockPos>,
    pub position_place: CheckState,
    pub rotation_place: CheckState,
    rp_buffer: f64,
    rp_ignore_post: bool,
}

fn sc_meta(name: &'static str, stable: &'static str, desc: &'static str, exp: bool, cancel_vl: i32) -> CheckState {
    CheckState::new(
        CheckMeta {
            name,
            config_name: name,
            alt_name: "UNKNOWN",
            stable_key: stable,
            description: desc,
            default_decay: 0.05,
            default_setback_vl: 25.0,
            experimental: exp,
        },
        cancel_vl,
    )
}

impl ScaffoldingChecks {
    #[must_use]
    pub fn new(cfg: &GrimConfig) -> Self {
        let cv = &cfg.place_cancel_vl;
        Self {
            air_liquid_place: sc_meta("AirLiquidPlace", "grim.scaffolding.air_liquid_place", "Placed a block against an invalid support", false, cv.air_liquid_place),
            duplicate_rot_place: sc_meta("DuplicateRotPlace", "grim.scaffolding.duplicate_rot_place", "Repeated the same rotation delta while placing blocks", true, cv.default_cancel_vl),
            dr_delta_x: 0.0,
            dr_delta_y: 0.0,
            dr_delta_dots_x: 0.0,
            dr_last_placed_dx: 0.0,
            dr_rotated: false,
            fabricated_place: sc_meta("FabricatedPlace", "grim.scaffolding.fabricated_place", "Sent out of bounds cursor position", false, cv.fabricated_place),
            far_place: sc_meta("FarPlace", "grim.scaffolding.far_place", "Placing blocks from too far away", false, cv.far_place),
            invalid_place_cursor: sc_meta("InvalidPlaceCursor", "grim.scaffolding.invalid_place_a", "Sent invalid cursor position", false, cv.default_cancel_vl),
            invalid_place_face: sc_meta("InvalidPlaceFace", "grim.scaffolding.invalid_place_b", "Sent impossible block face id", false, cv.default_cancel_vl),
            multi_place: sc_meta("MultiPlace", "grim.scaffolding.multi_place", "Placed multiple blocks in a tick", true, cv.default_cancel_vl),
            mp_has_placed: false,
            mp_last_face: None,
            mp_last_cursor: Vec3d::ZERO,
            mp_last_pos: None,
            position_place: sc_meta("PositionPlace", "grim.scaffolding.position_place", "Placed a block against a hidden face", false, cv.position_place),
            rotation_place: sc_meta("RotationPlace", "grim.scaffolding.rotation_place", "Placed a block while not looking at it", false, cv.rotation_place),
            rp_buffer: 0.0,
            rp_ignore_post: false,
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, p: &PunishmentManager) {
        let cv = &cfg.place_cancel_vl;
        for c in [
            &mut self.air_liquid_place, &mut self.duplicate_rot_place, &mut self.fabricated_place,
            &mut self.far_place, &mut self.invalid_place_cursor, &mut self.invalid_place_face,
            &mut self.multi_place, &mut self.position_place, &mut self.rotation_place,
        ] {
            c.reload(cfg, p);
        }
        self.air_liquid_place.cancel_vl = cv.air_liquid_place;
        self.fabricated_place.cancel_vl = cv.fabricated_place;
        self.far_place.cancel_vl = cv.far_place;
        self.position_place.cancel_vl = cv.position_place;
        self.rotation_place.cancel_vl = cv.rotation_place;
    }

    pub fn on_rotation(&mut self, update: RotationUpdate, delta_dots_yaw: f64) {
        self.dr_delta_x = f64::from(update.delta_yaw_abs());
        self.dr_delta_y = f64::from(update.delta_pitch_abs());
        self.dr_delta_dots_x = delta_dots_yaw;
        self.dr_rotated = true;
    }

    pub fn on_tick_reset(&mut self) {
        self.mp_has_placed = false;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_block_place(
        &mut self,
        ctx: &mut BlockPlaceContext,
        world: &CompensatedWorld,
        history: &PlayerBlockHistory,
        current_tick: i32,
        player_pos: Vec3d,
        last_y: f64,
        yaw: f32,
        pitch: f32,
        last_yaw: f32,
        last_pitch: f32,
        eye_heights: &[f64],
        block_reach: f64,
        movement_threshold: f64,
        give_movement_threshold: bool,
        is_sneaking: bool,
        wearing_boots: bool,
        fall_distance: f64,
        client_version: JavaMinecraftVersion,
        is_creative: bool,
        in_vehicle: bool,
        camera_is_self: bool,
        trig: &TrigHandler,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) {
        // InvalidPlaceFace
        if !(0..=5).contains(&ctx.face_id)
            && self.invalid_place_face.flag(flags, format!("direction={}", ctx.face_id), disable, exp, false, true)
            && self.invalid_place_face.should_modify_packets(disable, no_mod)
            && self.invalid_place_face.should_cancel_place()
        {
            ctx.cancelled = true;
        }

        // InvalidPlaceCursor
        if !ctx.cursor.is_finite()
            && self.invalid_place_cursor.flag(flags, "", disable, exp, false, true)
            && self.invalid_place_cursor.should_modify_packets(disable, no_mod)
            && self.invalid_place_cursor.should_cancel_place()
        {
            ctx.cancelled = true;
        }

        // FabricatedPlace
        if ctx.cursor.is_finite() {
            let against_name = ctx.against_state_id.to_block().name;
            let extended = against_name == "lectern"
                || against_name.ends_with("_fence")
                || against_name.ends_with("_wall")
                || against_name.ends_with("_fence_gate");
            let max_bound = if extended { 1.5 } else { 1.0 };
            let min_bound = 1.0 - max_bound;
            let too_low = ctx.cursor.x < min_bound - MAX_DOUBLE_ERROR
                || ctx.cursor.y < min_bound - MAX_DOUBLE_ERROR
                || ctx.cursor.z < min_bound - MAX_DOUBLE_ERROR;
            let too_high = ctx.cursor.x > max_bound + FLOAT_STEP_AT_ONE
                || ctx.cursor.y > max_bound + FLOAT_STEP_AT_ONE
                || ctx.cursor.z > max_bound + FLOAT_STEP_AT_ONE;
            if (too_low || too_high)
                && self.fabricated_place.flag(
                    flags,
                    format!("cursor={:.4},{:.4},{:.4}", ctx.cursor.x, ctx.cursor.y, ctx.cursor.z),
                    disable,
                    exp,
                    false,
                    true,
                )
                && self.fabricated_place.should_modify_packets(disable, no_mod)
                && self.fabricated_place.should_cancel_place()
            {
                ctx.cancelled = true;
            }
        }

        // AirLiquidPlace
        if !is_creative {
            let st = world.get_block_state_pos(ctx.position);
            let b = st.id.to_block();
            let invalid_support = st.is_air() || matches!(b.name, "water" | "lava");
            if invalid_support {
                let recently_solid = history.any_recent(|m| {
                    current_tick - m.tick < 2
                        && m.location == ctx.position
                        && matches!(m.cause, BlockModCause::StartDigging | BlockModCause::HandleNettySyncTransaction)
                        && !m.old_state.to_state().is_air()
                        && !matches!(m.old_state.to_block().name, "water" | "lava")
                });
                if !recently_solid
                    && self.air_liquid_place.flag(flags, "", disable, exp, false, true)
                    && self.air_liquid_place.should_modify_packets(disable, no_mod)
                    && self.air_liquid_place.should_cancel_place()
                {
                    ctx.cancelled = true;
                }
            }
        }

        let is_scaffolding_item = ctx.item_id == pumpkin_data::item::Item::SCAFFOLDING.id;

        // FarPlace (`FarPlace.java:27` exempts scaffolding)
        if camera_is_self && !in_vehicle && !is_scaffolding_item {
            let target_box = Aabb::unit_at(ctx.position.0.x, ctx.position.0.y, ctx.position.0.z);
            let max_reach = block_reach + 0.0002_f64.hypot(0.0002);
            let dist = ReachUtils::min_reach_to_box(player_pos.x, player_pos.y, player_pos.z, eye_heights, target_box);
            if dist > max_reach
                && self.far_place.flag(flags, format!("d={dist:.2}"), disable, exp, false, true)
                && self.far_place.should_modify_packets(disable, no_mod)
                && self.far_place.should_cancel_place()
            {
                ctx.cancelled = true;
            }
        }

        // MultiPlace
        if self.mp_has_placed
            && (ctx.face != self.mp_last_face || ctx.cursor != self.mp_last_cursor || Some(ctx.position) != self.mp_last_pos)
            && self.multi_place.flag(flags, "", disable, exp, false, true)
            && self.multi_place.should_modify_packets(disable, no_mod)
            && self.multi_place.should_cancel_place()
        {
            ctx.cancelled = true;
        }
        self.mp_last_face = ctx.face;
        self.mp_last_cursor = ctx.cursor;
        self.mp_last_pos = Some(ctx.position);
        self.mp_has_placed = true;

        // PositionPlace (`PositionPlace.java:20` exempts scaffolding; `BlockPlaceCheck.getCombinedBox` handles weird/buggy boxes)
        if !in_vehicle && !is_scaffolding_item && let Some(face) = ctx.face {
            let against_name = ctx.against_state_id.to_block().name;
            let is_weird_or_buggy = against_name.ends_with("_fence")
                || against_name.ends_with("_wall")
                || against_name.ends_with("_door")
                || against_name.ends_with("_stairs")
                || matches!(
                    against_name,
                    "lectern"
                        | "chest"
                        | "trapped_chest"
                        | "chorus_plant"
                        | "kelp"
                        | "kelp_plant"
                        | "twisting_vines"
                        | "twisting_vines_plant"
                        | "weeping_vines"
                        | "weeping_vines_plant"
                        | "redstone_wire"
                );
            let combined = if is_weird_or_buggy {
                // Verbatim `BlockPlaceCheck.java:74-75`: inverted box gives lenience for weird/buggy blocks.
                Aabb::new(
                    f64::from(ctx.position.0.x + 1),
                    f64::from(ctx.position.0.y + 1),
                    f64::from(ctx.position.0.z + 1),
                    f64::from(ctx.position.0.x),
                    f64::from(ctx.position.0.y),
                    f64::from(ctx.position.0.z),
                )
            } else {
                let unit = Aabb::unit_at(ctx.position.0.x, ctx.position.0.y, ctx.position.0.z);
                let mut shapes = Vec::new();
                let _ = Collisions::get_single_block_collision_boxes(
                    world,
                    ctx.position.0.x,
                    ctx.position.0.y,
                    ctx.position.0.z,
                    unit,
                    last_y,
                    is_sneaking,
                    wearing_boots,
                    fall_distance,
                    in_vehicle,
                    client_version,
                    false,
                    &mut shapes,
                );
                let mut comb = unit;
                for s in shapes {
                    comb = Aabb::new(
                        s.min_x.max(comb.min_x),
                        s.min_y.max(comb.min_y),
                        s.min_z.max(comb.min_z),
                        s.max_x.min(comb.max_x),
                        s.max_y.min(comb.max_y),
                        s.max_z.min(comb.max_z),
                    );
                }
                comb
            };
            let min_e = eye_heights.iter().copied().fold(f64::MAX, f64::min);
            let max_e = eye_heights.iter().copied().fold(f64::MIN, f64::max);
            let thr = if give_movement_threshold { movement_threshold } else { 0.0 };
            let eye_box = Aabb::new(
                player_pos.x,
                player_pos.y + min_e,
                player_pos.z,
                player_pos.x,
                player_pos.y + max_e,
                player_pos.z,
            )
            .expand_uniform(thr);
            if !eye_box.is_intersected(combined) {
                let bad = match face {
                    BlockDirection::North => eye_box.min_z > combined.min_z,
                    BlockDirection::South => eye_box.max_z < combined.max_z,
                    BlockDirection::East => eye_box.max_x < combined.max_x,
                    BlockDirection::West => eye_box.min_x > combined.min_x,
                    BlockDirection::Up => eye_box.max_y < combined.max_y,
                    BlockDirection::Down => eye_box.min_y > combined.min_y,
                };
                if bad
                    && self.position_place.flag(flags, "", disable, exp, false, true)
                    && self.position_place.should_modify_packets(disable, no_mod)
                    && self.position_place.should_cancel_place()
                {
                    ctx.cancelled = true;
                }
            }
        }

        // RotationPlace (pre-flying, `RotationPlace.java:39` exempts scaffolding)
        if camera_is_self
            && !in_vehicle
            && !is_scaffolding_item
            && self.rp_buffer > 0.0
            && !Self::ray_hits(
                ctx.position,
                player_pos,
                eye_heights,
                movement_threshold,
                yaw,
                pitch,
                last_yaw,
                last_pitch,
                block_reach,
                client_version,
                trig,
            )
        {
            self.rp_ignore_post = true;
            if self.rotation_place.flag(flags, "pre-flying", disable, exp, false, true)
                && self.rotation_place.should_modify_packets(disable, no_mod)
                && self.rotation_place.should_cancel_place()
            {
                ctx.cancelled = true;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_post_flying_place(
        &mut self,
        ctx: &BlockPlaceContext,
        player_pos: Vec3d,
        yaw: f32,
        pitch: f32,
        last_yaw: f32,
        last_pitch: f32,
        eye_heights: &[f64],
        block_reach: f64,
        movement_threshold: f64,
        camera_is_self: bool,
        in_vehicle: bool,
        client_version: JavaMinecraftVersion,
        trig: &TrigHandler,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
    ) {
        // DuplicateRotPlace
        if self.dr_rotated && !in_vehicle {
            if self.dr_delta_x > 2.0 && (self.dr_delta_x - self.dr_last_placed_dx).abs() < 0.0001 {
                let _ = self.duplicate_rot_place.flag(
                    flags,
                    format!("x={:.4} xdots={:.2} y={:.4}", self.dr_delta_x, self.dr_delta_dots_x, self.dr_delta_y),
                    disable,
                    exp,
                    false,
                    true,
                );
            } else {
                self.duplicate_rot_place.reward();
            }
            self.dr_last_placed_dx = self.dr_delta_x;
            self.dr_rotated = false;
        }
        // RotationPlace (post-flying, `RotationPlace.java:55-64`)
        if ctx.item_id == pumpkin_data::item::Item::SCAFFOLDING.id || !camera_is_self || in_vehicle {
            return;
        }
        if self.rp_ignore_post {
            self.rp_ignore_post = false;
            return;
        }
        if Self::ray_hits(
            ctx.position,
            player_pos,
            eye_heights,
            movement_threshold,
            yaw,
            pitch,
            last_yaw,
            last_pitch,
            block_reach,
            client_version,
            trig,
        ) {
            self.rp_buffer = (self.rp_buffer - 0.1).max(0.0);
        } else {
            self.rp_buffer = 1.0;
            let _ = self.rotation_place.flag(flags, "post-flying", disable, exp, false, true);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn ray_hits(
        pos: BlockPos,
        player_pos: Vec3d,
        eye_heights: &[f64],
        movement_threshold: f64,
        yaw: f32,
        pitch: f32,
        last_yaw: f32,
        last_pitch: f32,
        reach: f64,
        client_version: JavaMinecraftVersion,
        trig: &TrigHandler,
    ) -> bool {
        let box_ = Aabb::unit_at(pos.0.x, pos.0.y, pos.0.z);
        // Verbatim `RotationPlace.java:93-107`: check if expanded eye box intersects target block.
        let min_e = eye_heights.iter().copied().fold(f64::MAX, f64::min);
        let max_e = eye_heights.iter().copied().fold(f64::MIN, f64::max);
        let eye_box = Aabb::new(
            player_pos.x,
            player_pos.y + min_e,
            player_pos.z,
            player_pos.x,
            player_pos.y + max_e,
            player_pos.z,
        )
        .expand_uniform(movement_threshold);
        if eye_box.is_intersected(box_) {
            return true;
        }
        // Verbatim `RotationPlace.java:86-116` versioned look directions.
        let looks_buf = [(yaw, pitch), (last_yaw, pitch), (last_yaw, last_pitch)];
        let looks: &[(f32, f32)] = if client_version < JavaMinecraftVersion::V_1_8 {
            &looks_buf[..1]
        } else if client_version < JavaMinecraftVersion::V_1_9 {
            &looks_buf[..2]
        } else {
            &looks_buf[..3]
        };
        for &eye in eye_heights {
            let origin = Vec3d::new(player_pos.x, player_pos.y + eye, player_pos.z);
            for &(ly, lp) in looks {
                let ray = Ray::from_look(origin, ly, lp, trig);
                if ReachUtils::calculate_intercept(box_, origin, ray.point_at(reach)).is_some() {
                    return true;
                }
            }
        }
        false
    }
}
