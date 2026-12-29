//! ALL 10 breaking checks: `AirLiquidBreak`, `FarBreak`, `FastBreak`, `InvalidBreak`,
//! `MultiBreak`, `NoSwingBreak`, `PositionBreakA`, `PositionBreakB`, `RotationBreak`, `WrongBreak`.

use pumpkin_data::{BlockDirection, BlockStateId};
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::version::JavaMinecraftVersion;

use crate::collisions::{BlockBreakSpeed, Collisions, effect_ids};
use crate::config::GrimConfig;
use crate::data::{BlockBreakContext, DiggingAction};
use crate::entities::CompensatedEntities;
use crate::latency::now_millis;
use crate::math::{Aabb, Ray, ReachUtils, TrigHandler, Vec3d};
use crate::punishment::PunishmentManager;
use crate::world::CompensatedWorld;

use super::{CheckMeta, CheckState, FlagEvent};

#[derive(Debug, Clone)]
struct FastBreakTarget {
    pos: BlockPos,
    state_id: u16,
}

#[derive(Debug)]
pub struct BreakingChecks {
    pub air_liquid_break: CheckState,
    pub far_break: CheckState,
    pub fast_break: CheckState,
    fb_break_threshold: f64,
    fb_delay_threshold: f64,
    fb_target: Option<FastBreakTarget>,
    fb_awaiting_swing: bool,
    fb_max_damage: f64,
    fb_last_finish_ms: u64,
    fb_start_ms: u64,
    fb_break_balance: f64,
    fb_delay_balance: f64,
    pub invalid_break: CheckState,
    pub multi_break: CheckState,
    mb_has_broken: bool,
    mb_last_face: Option<BlockDirection>,
    mb_last_pos: Option<BlockPos>,
    pub no_swing_break: CheckState,
    ns_sent_anim: bool,
    ns_sent_break: bool,
    pub position_break_a: CheckState,
    pub position_break_b: CheckState,
    pb_last_face: Option<BlockDirection>,
    pub rotation_break: CheckState,
    rb_buffer: f64,
    rb_ignore_post: bool,
    pub wrong_break: CheckState,
    wb_last_block: Option<BlockPos>,
    wb_last_cancelled: Option<BlockPos>,
    wb_remembered: Option<BlockPos>,
    wb_last_instant: bool,
}

fn br_meta(name: &'static str, stable: &'static str, desc: &'static str, exp: bool) -> CheckState {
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
        -1,
    )
}

impl BreakingChecks {
    #[must_use]
    pub fn new(cfg: &GrimConfig) -> Self {
        Self {
            air_liquid_break: br_meta("AirLiquidBreak", "grim.breaking.air_liquid_break", "Breaking a block that cannot be broken", false),
            far_break: br_meta("FarBreak", "grim.breaking.far_break", "Breaking blocks too far away", true),
            fast_break: br_meta("FastBreak", "grim.breaking.fast_break", "Breaking blocks too quickly", false),
            fb_break_threshold: cfg.fast_break.break_threshold_ms,
            fb_delay_threshold: cfg.fast_break.delay_threshold_ms,
            fb_target: None,
            fb_awaiting_swing: false,
            fb_max_damage: 0.0,
            fb_last_finish_ms: 0,
            fb_start_ms: 0,
            fb_break_balance: 0.0,
            fb_delay_balance: 0.0,
            invalid_break: br_meta("InvalidBreak", "grim.breaking.invalid_break", "Sent impossible block face id", false),
            multi_break: br_meta("MultiBreak", "grim.breaking.multi_break", "Tried to break multiple different blocks in the same movement tick", true),
            mb_has_broken: false,
            mb_last_face: None,
            mb_last_pos: None,
            no_swing_break: br_meta("NoSwingBreak", "grim.breaking.no_swing_break", "Did not swing while breaking block", true),
            ns_sent_anim: false,
            ns_sent_break: false,
            position_break_a: br_meta("PositionBreakA", "grim.breaking.position_break_a", "Tried to break a block face from an impossible eye position", false),
            position_break_b: br_meta("PositionBreakB", "grim.breaking.position_break_b", "Cancelled block breaking with an invalid block face", false),
            pb_last_face: None,
            rotation_break: br_meta("RotationBreak", "grim.breaking.rotation_break", "Tried to break a block without looking at it", true),
            rb_buffer: 0.0,
            rb_ignore_post: false,
            wrong_break: br_meta("WrongBreak", "grim.breaking.wrong_break", "Sent block break progress for a different block than the one being mined", false),
            wb_last_block: None,
            wb_last_cancelled: None,
            wb_remembered: Some(BlockPos::new(-1, -1, -1)),
            wb_last_instant: false,
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, p: &PunishmentManager) {
        self.fb_break_threshold = cfg.fast_break.break_threshold_ms;
        self.fb_delay_threshold = cfg.fast_break.delay_threshold_ms;
        for c in [
            &mut self.air_liquid_break, &mut self.far_break, &mut self.fast_break,
            &mut self.invalid_break, &mut self.multi_break, &mut self.no_swing_break,
            &mut self.position_break_a, &mut self.position_break_b,
            &mut self.rotation_break, &mut self.wrong_break,
        ] {
            c.reload(cfg, p);
        }
    }

    pub fn on_animation(&mut self) {
        self.ns_sent_anim = true;
        if self.fb_awaiting_swing && self.fb_target.is_some() {
            self.fb_start_ms = now_millis().saturating_sub(50);
            self.fb_awaiting_swing = false;
        }
    }

    /// Update `FastBreak`'s tracked max break damage mid-mine (on animation/flying ticks).
    #[allow(clippy::too_many_arguments)]
    pub fn on_update_fast_break_damage(
        &mut self,
        entities: &CompensatedEntities,
        is_creative: bool,
        held_item_name: &str,
        eye_in_water: bool,
        on_ground: bool,
        client_version: JavaMinecraftVersion,
    ) {
        let Some(ref target) = self.fb_target else {
            return;
        };
        let block = BlockStateId::new_or_air(target.state_id).to_block();
        let haste_or_conduit = match (
            entities.self_entity.potion_amplifier(effect_ids::HASTE),
            entities.self_entity.potion_amplifier(effect_ids::CONDUIT_POWER),
        ) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        let fatigue = entities.self_entity.potion_amplifier(effect_ids::MINING_FATIGUE);
        let dmg = BlockBreakSpeed::get_block_damage_versioned(
            block,
            is_creative,
            held_item_name,
            entities.self_entity.attributes.mining_efficiency.get(),
            entities.self_entity.attributes.block_break_speed.get(),
            entities.self_entity.attributes.submerged_mining_speed.get(),
            haste_or_conduit,
            fatigue,
            eye_in_water,
            on_ground,
            client_version,
        );
        self.fb_max_damage = self.fb_max_damage.max(f64::from(dmg));
    }

    pub fn on_tick_reset(&mut self, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool) {
        if self.ns_sent_break && !self.ns_sent_anim {
            let _ = self.no_swing_break.flag(flags, "", disable, exp, false, true);
        }
        self.ns_sent_anim = false;
        self.ns_sent_break = false;
        self.mb_has_broken = false;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_block_break(
        &mut self,
        ctx: &mut BlockBreakContext,
        world: &CompensatedWorld,
        player_pos: Vec3d,
        last_y: f64,
        yaw: f32,
        pitch: f32,
        last_yaw: f32,
        last_pitch: f32,
        eye_heights: &[f64],
        entities: &CompensatedEntities,
        held_item_name: &str,
        eye_in_water: bool,
        on_ground: bool,
        is_sneaking: bool,
        wearing_boots: bool,
        fall_distance: f64,
        client_version: JavaMinecraftVersion,
        is_creative: bool,
        in_vehicle: bool,
        camera_is_self: bool,
        ping_ms: i64,
        trig: &TrigHandler,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) {
        // InvalidBreak
        if ctx.face_id > 5
            && self.invalid_break.flag(flags, format!("face={}", ctx.face_id), disable, exp, false, true)
            && self.invalid_break.should_modify_packets(disable, no_mod)
        {
            ctx.cancelled = true;
        }

        // PositionBreakB
        if ctx.action == DiggingAction::StartedDigging && ctx.face == self.pb_last_face {
            self.pb_last_face = None;
        }
        if let Some(lf) = self.pb_last_face {
            let _ = self.position_break_b.flag(flags, format!("lastFace={lf:?}"), disable, exp, false, true);
        }
        if ctx.action == DiggingAction::CancelledDigging {
            self.pb_last_face = if ctx.face_id == 0 { None } else { ctx.face };
        }

        if ctx.action != DiggingAction::CancelledDigging {
            self.ns_sent_break = true;

            // AirLiquidBreak
            let state = ctx.state_id.to_state();
            let block = state.id.to_block();
            let invalid_target = state.is_air()
                || matches!(block.name, "water" | "lava" | "bubble_column" | "moving_piston")
                || (block.hardness == -1.0 && ctx.action == DiggingAction::FinishedDigging);
            if invalid_target
                && self.air_liquid_break.flag(flags, format!("block={}", block.name), disable, exp, false, true)
                && self.air_liquid_break.should_modify_packets(disable, no_mod)
            {
                ctx.cancelled = true;
            }

            // FarBreak
            if camera_is_self && !in_vehicle {
                let target_box = Aabb::unit_at(ctx.position.0.x, ctx.position.0.y, ctx.position.0.z);
                let max_reach = entities.self_entity.attributes.block_interaction_range.get() + (0.0002_f64.hypot(0.0002));
                let dist = ReachUtils::min_reach_to_box(player_pos.x, player_pos.y, player_pos.z, eye_heights, target_box);
                if dist > max_reach
                    && self.far_break.flag(flags, format!("distance={dist:.2}"), disable, exp, false, true)
                    && self.far_break.should_modify_packets(disable, no_mod)
                {
                    ctx.cancelled = true;
                }
            }

            // MultiBreak
            if self.mb_has_broken && (ctx.face != self.mb_last_face || Some(ctx.position) != self.mb_last_pos)
                && self.multi_break.flag(flags, "", disable, exp, false, true)
                && self.multi_break.should_modify_packets(disable, no_mod)
            {
                ctx.cancelled = true;
            }
            self.mb_last_face = ctx.face;
            self.mb_last_pos = Some(ctx.position);
            self.mb_has_broken = true;

            // PositionBreakA (intersect actual single-block collision shapes, matching `PositionBreakA.java`)
            if !in_vehicle && block.name != "redstone_wire" && let Some(face) = ctx.face {
                let mut shapes = Vec::new();
                let unit = Aabb::unit_at(ctx.position.0.x, ctx.position.0.y, ctx.position.0.z);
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
                let mut combined = unit;
                for s in shapes {
                    combined = Aabb::new(
                        s.min_x.max(combined.min_x),
                        s.min_y.max(combined.min_y),
                        s.min_z.max(combined.min_z),
                        s.max_x.min(combined.max_x),
                        s.max_y.min(combined.max_y),
                        s.max_z.min(combined.max_z),
                    );
                }
                let min_e = eye_heights.iter().copied().fold(f64::MAX, f64::min);
                let max_e = eye_heights.iter().copied().fold(f64::MIN, f64::max);
                let eye_box = Aabb::new(player_pos.x, player_pos.y + min_e, player_pos.z, player_pos.x, player_pos.y + max_e, player_pos.z).expand_uniform(0.0002);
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
                        && self.position_break_a.flag(flags, format!("face={face:?}"), disable, exp, false, true)
                        && self.position_break_a.should_modify_packets(disable, no_mod)
                    {
                        ctx.cancelled = true;
                    }
                }
            }

            // RotationBreak (pre-flying)
            if camera_is_self && !in_vehicle && self.rb_buffer > 0.0 && !Self::ray_hits_block(ctx.position, player_pos, eye_heights, [(yaw, pitch), (last_yaw, pitch), (last_yaw, last_pitch)], entities.self_entity.attributes.block_interaction_range.get(), trig) {
                self.rb_ignore_post = true;
                if self.rotation_break.flag(flags, "pre-flying", disable, exp, false, true)
                    && self.rotation_break.should_modify_packets(disable, no_mod)
                {
                    ctx.cancelled = true;
                }
            }
        }

        // FastBreak & WrongBreak
        let block = ctx.state_id.to_block();
        let haste_or_conduit = match (
            entities.self_entity.potion_amplifier(effect_ids::HASTE),
            entities.self_entity.potion_amplifier(effect_ids::CONDUIT_POWER),
        ) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        let fatigue = entities.self_entity.potion_amplifier(effect_ids::MINING_FATIGUE);
        let dmg = ctx.mining_start_damage.unwrap_or_else(|| {
            BlockBreakSpeed::get_block_damage_versioned(
                block,
                is_creative,
                held_item_name,
                entities.self_entity.attributes.mining_efficiency.get(),
                entities.self_entity.attributes.block_break_speed.get(),
                entities.self_entity.attributes.submerged_mining_speed.get(),
                haste_or_conduit,
                fatigue,
                eye_in_water,
                on_ground,
                client_version,
            )
        });
        ctx.mining_start_damage = Some(dmg);
        let now = now_millis();

        match ctx.action {
            DiggingAction::StartedDigging => {
                if !ctx.cancelled {
                    let instant = dmg >= 1.0;
                    self.wb_last_instant = instant;
                    if !instant {
                        self.wb_remembered = if block.default_state.is_air() { None } else { Some(ctx.position) };
                    }
                    self.wb_last_cancelled = None;
                    self.wb_last_block = Some(ctx.position);

                    if !block.default_state.is_air() {
                        let delay = now.saturating_sub(self.fb_last_finish_ms) as f64;
                        if delay >= 275.0 {
                            self.fb_delay_balance *= 0.9;
                        } else {
                            self.fb_delay_balance += 300.0 - delay;
                        }
                        if self.fb_delay_balance > self.fb_delay_threshold
                            && self.fast_break.flag(flags, format!("delay={delay:.0}ms"), disable, exp, false, true)
                            && self.fast_break.should_modify_packets(disable, no_mod)
                        {
                            ctx.cancelled = true;
                        }
                        let cap = self.fb_delay_threshold.max(ping_ms as f64);
                        self.fb_delay_balance = self.fb_delay_balance.clamp(-cap, cap);
                        if !instant && !ctx.cancelled {
                            self.fb_start_ms = now.saturating_sub(if self.fb_target.is_none() { 50 } else { 0 });
                            self.fb_target = Some(FastBreakTarget {
                                pos: ctx.position,
                                state_id: ctx.state_id.as_u16(),
                            });
                            self.fb_awaiting_swing = false;
                            self.fb_max_damage = f64::from(dmg);
                        }
                    }
                }
            }
            DiggingAction::CancelledDigging => {
                if Some(ctx.position) != self.wb_last_block
                    && !self.wb_last_instant
                    && Some(ctx.position) == self.wb_last_cancelled
                    && self.wrong_break.flag(flags, "cancel mismatch", disable, exp, false, true)
                    && self.wrong_break.should_modify_packets(disable, no_mod)
                {
                    ctx.cancelled = true;
                }
                self.wb_last_cancelled = Some(ctx.position);
                self.wb_last_block = None;
                self.fb_awaiting_swing = true;
                self.fb_start_ms = now;
                self.fb_max_damage = 0.0;
            }
            DiggingAction::FinishedDigging => {
                let expected = Some(ctx.position) == self.wb_last_block || Some(ctx.position) == self.wb_remembered;
                if expected {
                    self.wb_last_block = Some(ctx.position);
                } else if self.wrong_break.flag(flags, "finish mismatch", disable, exp, false, true)
                    && self.wrong_break.should_modify_packets(disable, no_mod)
                {
                    ctx.cancelled = true;
                }
                if self.fb_target.as_ref().is_some_and(|t| t.pos == ctx.position && t.state_id == ctx.state_id.as_u16()) {
                    self.fb_max_damage = self.fb_max_damage.max(f64::from(dmg));
                    if self.fb_max_damage > 0.0 {
                        let predicted_ms = (1.0 / self.fb_max_damage).ceil() * 50.0;
                        let real_ms = now.saturating_sub(self.fb_start_ms) as f64;
                        let diff = predicted_ms - real_ms;
                        let cap = self.fb_break_threshold.max(ping_ms as f64);
                        self.fb_break_balance = self.fb_break_balance.clamp(-cap, cap);
                        if diff < 25.0 {
                            self.fb_break_balance *= 0.9;
                        } else {
                            self.fb_break_balance += diff;
                        }
                        if self.fb_break_balance > self.fb_break_threshold
                            && self.fast_break.flag(
                                flags,
                                format!("diff={diff:.1}ms, bal={:.1}ms", self.fb_break_balance),
                                disable,
                                exp,
                                false,
                                true,
                            )
                            && self.fast_break.should_modify_packets(disable, no_mod)
                        {
                            ctx.cancelled = true;
                        }
                    }
                }
                self.fb_last_finish_ms = now;
                self.fb_start_ms = now;
                self.fb_awaiting_swing = false;
                self.fb_max_damage = 0.0;
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_post_flying_break(
        &mut self,
        ctx: &BlockBreakContext,
        player_pos: Vec3d,
        yaw: f32,
        pitch: f32,
        last_yaw: f32,
        last_pitch: f32,
        eye_heights: &[f64],
        reach: f64,
        camera_is_self: bool,
        in_vehicle: bool,
        trig: &TrigHandler,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
    ) {
        if ctx.action == DiggingAction::CancelledDigging || !camera_is_self || in_vehicle {
            self.rb_ignore_post = false;
            return;
        }
        if Self::ray_hits_block(ctx.position, player_pos, eye_heights, [(yaw, pitch), (last_yaw, pitch), (last_yaw, last_pitch)], reach, trig) {
            self.rb_buffer = (self.rb_buffer - 0.1).max(0.0);
        } else {
            self.rb_buffer = 1.0;
            if !self.rb_ignore_post {
                let _ = self.rotation_break.flag(flags, "post-flying", disable, exp, false, true);
            }
        }
        self.rb_ignore_post = false;
    }

    fn ray_hits_block(
        pos: BlockPos,
        player_pos: Vec3d,
        eye_heights: &[f64],
        looks: [(f32, f32); 3],
        distance: f64,
        trig: &TrigHandler,
    ) -> bool {
        let box_ = Aabb::unit_at(pos.0.x, pos.0.y, pos.0.z);
        let min_e = eye_heights.iter().copied().fold(f64::MAX, f64::min);
        let max_e = eye_heights.iter().copied().fold(f64::MIN, f64::max);
        let eye_box = Aabb::new(player_pos.x, player_pos.y + min_e, player_pos.z, player_pos.x, player_pos.y + max_e, player_pos.z).expand_uniform(0.0002);
        if eye_box.is_intersected(box_) {
            return true;
        }
        for &(ly, lp) in &looks {
            for &eye in eye_heights {
                let origin = Vec3d::new(player_pos.x, player_pos.y + eye, player_pos.z);
                let ray = Ray::from_look(origin, ly, lp, trig);
                if ReachUtils::calculate_intercept(box_, origin, ray.point_at(distance)).is_some() {
                    return true;
                }
            }
        }
        false
    }
}
