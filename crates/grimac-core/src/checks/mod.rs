//! Check framework (`CheckMeta`, `CheckState`, `FlagEvent`) and container
//! (`CheckSuite`) registering every GrimAC check with exact `@CheckData` metadata.

pub mod aim;
pub mod badpackets;
pub mod breaking;
pub mod chat_exploit_misc;
pub mod combat;
pub mod crash;
pub mod elytra;
pub mod multiactions;
pub mod packetorder;
pub mod prediction;
pub mod scaffolding;
pub mod sprint;
pub mod timer;
pub mod vehicle;
pub mod velocity;

use crate::config::GrimConfig;
use crate::flag_config::FlagConfig;
use crate::punishment::PunishmentManager;

/// Static metadata matching GrimAC `@CheckData`.
#[derive(Debug, Clone, Copy)]
pub struct CheckMeta {
    pub name: &'static str,
    pub config_name: &'static str,
    pub alt_name: &'static str,
    pub stable_key: &'static str,
    pub description: &'static str,
    pub default_decay: f64,
    pub default_setback_vl: f64,
    pub experimental: bool,
}

/// Action requested by a check when it flags or cancels a packet.
#[derive(Debug, Clone)]
pub struct FlagEvent {
    pub check_name: &'static str,
    pub config_name: &'static str,
    pub alt_name: &'static str,
    pub display_name: String,
    pub experimental: bool,
    pub verbose: String,
    pub request_setback: bool,
}

/// Mutable per-player state for one check (`Check.java`).
#[derive(Debug, Clone)]
pub struct CheckState {
    pub meta: CheckMeta,
    pub violations: f64,
    pub last_violation_ms: u64,
    pub display_name: String,
    pub decay: f64,
    pub setback_vl: f64,
    pub cancel_vl: i32,
    pub is_enabled: bool,
    pub exempt_perm: bool,
    pub no_setback_perm: bool,
    pub no_modify_perm: bool,
}

impl CheckState {
    #[must_use]
    pub fn new(meta: CheckMeta, default_cancel_vl: i32) -> Self {
        Self {
            display_name: meta.name.to_owned(),
            decay: meta.default_decay,
            setback_vl: meta.default_setback_vl,
            cancel_vl: default_cancel_vl,
            is_enabled: true,
            exempt_perm: false,
            no_setback_perm: false,
            no_modify_perm: false,
            violations: 0.0,
            last_violation_ms: 0,
            meta,
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, punishments: &PunishmentManager) {
        self.reload_with_flags(cfg, &FlagConfig::default(), punishments);
    }

    pub fn reload_with_flags(
        &mut self,
        cfg: &GrimConfig,
        flag_cfg: &FlagConfig,
        punishments: &PunishmentManager,
    ) {
        let (_, rule) = flag_cfg.resolve_rule(self.meta.name, self.meta.config_name, self.meta.alt_name);
        self.is_enabled = rule.enabled && punishments.is_check_enabled(self.meta.name, self.meta.alt_name);
        if rule.setback && rule.setback_vl > 0 {
            self.setback_vl = rule.setback_vl as f64;
        } else if !rule.setback {
            self.setback_vl = f64::MAX;
        }
        if let Some(ov) = cfg.checks.get(self.meta.config_name) {
            if let Some(d) = ov.decay {
                self.decay = d;
            }
            if let Some(sb) = ov.setback_vl {
                self.setback_vl = if sb == -1.0 { f64::MAX } else { sb };
            }
            if let Some(cv) = ov.cancel_vl {
                self.cancel_vl = cv;
            }
            if let Some(ref dn) = ov.display_name {
                self.display_name.clone_from(dn);
            }
        }
    }

    #[must_use]
    pub const fn should_modify_packets(&self, disable_grim: bool, global_no_modify: bool) -> bool {
        self.is_enabled
            && !disable_grim
            && !global_no_modify
            && !self.no_modify_perm
            && !self.exempt_perm
    }

    #[must_use]
    pub fn should_setback(&self, global_no_setback: bool) -> bool {
        self.is_enabled
            && !global_no_setback
            && !self.no_setback_perm
            && self.setback_vl < f64::MAX
            && self.violations >= self.setback_vl
    }

    #[must_use]
    pub fn should_cancel_place(&self) -> bool {
        self.cancel_vl >= 0 && self.violations >= f64::from(self.cancel_vl)
    }

    /// Mirrors `Check.recordFlag`: enforces `is_enabled` and `setback_vl` before requesting setback.
    pub fn flag(
        &mut self,
        flags: &mut Vec<FlagEvent>,
        verbose: impl Into<String>,
        disable_grim: bool,
        experimental_enabled: bool,
        with_setback: bool,
        global_no_setback: bool,
    ) -> bool {
        if !self.is_enabled
            || disable_grim
            || (self.meta.experimental && !experimental_enabled)
            || self.exempt_perm
        {
            return false;
        }
        self.last_violation_ms = crate::latency::now_millis();
        self.violations += 1.0;
        let verbose = verbose.into();
        let request_setback = with_setback && self.should_setback(global_no_setback);
        flags.push(FlagEvent {
            check_name: self.meta.name,
            config_name: self.meta.config_name,
            alt_name: self.meta.alt_name,
            display_name: self.display_name.clone(),
            experimental: self.meta.experimental,
            verbose,
            request_setback,
        });
        true
    }

    pub fn reward(&mut self) {
        self.violations = (self.violations - self.decay).max(0.0);
    }
}

/// Complete suite of all GrimAC checks owned by a single `GrimPlayer`.
#[derive(Debug)]
pub struct CheckSuite {
    pub prediction: prediction::PredictionChecks,
    pub velocity: velocity::VelocityChecks,
    pub timer: timer::TimerChecks,
    pub combat: combat::CombatChecks,
    pub aim: aim::AimChecks,
    pub badpackets: badpackets::BadPacketsChecks,
    pub packetorder: packetorder::PacketOrderChecks,
    pub breaking: breaking::BreakingChecks,
    pub scaffolding: scaffolding::ScaffoldingChecks,
    pub elytra: elytra::ElytraChecks,
    pub sprint: sprint::SprintChecks,
    pub multiactions: multiactions::MultiActionsChecks,
    pub vehicle: vehicle::VehicleChecks,
    pub crash: crash::CrashChecks,
    pub misc: chat_exploit_misc::MiscChecks,
}

impl CheckSuite {
    #[must_use]
    pub fn new(cfg: &GrimConfig, punishments: &PunishmentManager) -> Self {
        Self::new_with_flags(cfg, &FlagConfig::default(), punishments)
    }

    #[must_use]
    pub fn new_with_flags(
        cfg: &GrimConfig,
        flag_cfg: &FlagConfig,
        punishments: &PunishmentManager,
    ) -> Self {
        let mut s = Self {
            prediction: prediction::PredictionChecks::new(cfg),
            velocity: velocity::VelocityChecks::new(cfg),
            timer: timer::TimerChecks::new(cfg),
            combat: combat::CombatChecks::new(cfg),
            aim: aim::AimChecks::new(),
            badpackets: badpackets::BadPacketsChecks::new(),
            packetorder: packetorder::PacketOrderChecks::new(cfg),
            breaking: breaking::BreakingChecks::new(cfg),
            scaffolding: scaffolding::ScaffoldingChecks::new(cfg),
            elytra: elytra::ElytraChecks::new(),
            sprint: sprint::SprintChecks::new(),
            multiactions: multiactions::MultiActionsChecks::new(),
            vehicle: vehicle::VehicleChecks::new(),
            crash: crash::CrashChecks::new(),
            misc: chat_exploit_misc::MiscChecks::new(cfg),
        };
        s.reload_with_flags(cfg, flag_cfg, punishments);
        s
    }

    pub fn reload(&mut self, cfg: &GrimConfig, punishments: &PunishmentManager) {
        self.reload_with_flags(cfg, &FlagConfig::default(), punishments);
    }

    pub fn reload_with_flags(
        &mut self,
        cfg: &GrimConfig,
        flag_cfg: &FlagConfig,
        punishments: &PunishmentManager,
    ) {
        self.prediction.reload(cfg, punishments);
        self.velocity.reload(cfg, punishments);
        self.timer.reload(cfg, punishments);
        self.combat.reload(cfg, punishments);
        self.aim.reload(cfg, punishments);
        self.badpackets.reload(cfg, punishments);
        self.packetorder.reload(cfg, punishments);
        self.breaking.reload(cfg, punishments);
        self.scaffolding.reload(cfg, punishments);
        self.elytra.reload(cfg, punishments);
        self.sprint.reload(cfg, punishments);
        self.multiactions.reload(cfg, punishments);
        self.vehicle.reload(cfg, punishments);
        self.crash.reload(cfg, punishments);
        self.misc.reload(cfg, punishments);
        self.apply_flag_config(cfg, flag_cfg, punishments);
    }

    fn apply_flag_config(
        &mut self,
        cfg: &GrimConfig,
        flag_cfg: &FlagConfig,
        punishments: &PunishmentManager,
    ) {
        for c in [
            &mut self.prediction.simulation,
            &mut self.prediction.ground_spoof,
            &mut self.prediction.phase,
            &mut self.prediction.no_fall,
            &mut self.prediction.no_slow,
            &mut self.prediction.flight_a,
            &mut self.velocity.knockback,
            &mut self.velocity.explosion,
            &mut self.timer.timer_a,
            &mut self.timer.negative_timer,
            &mut self.timer.tick_timer,
            &mut self.timer.timer_limit,
            &mut self.timer.vehicle_timer,
            &mut self.combat.reach,
            &mut self.combat.hitboxes,
            &mut self.combat.fast_stab,
            &mut self.combat.invalid_interact_cursor,
            &mut self.combat.invalid_interact_target,
            &mut self.combat.multi_interact_cursor,
            &mut self.combat.multi_interact_target,
            &mut self.combat.self_interact,
            &mut self.aim.duplicate_look,
            &mut self.aim.modulo_360,
            &mut self.aim.baritone,
            &mut self.badpackets.a, &mut self.badpackets.b, &mut self.badpackets.c,
            &mut self.badpackets.d, &mut self.badpackets.e, &mut self.badpackets.f,
            &mut self.badpackets.g, &mut self.badpackets.h, &mut self.badpackets.i,
            &mut self.badpackets.j, &mut self.badpackets.k, &mut self.badpackets.l,
            &mut self.badpackets.m, &mut self.badpackets.n, &mut self.badpackets.o,
            &mut self.badpackets.p, &mut self.badpackets.q, &mut self.badpackets.r,
            &mut self.badpackets.s, &mut self.badpackets.t, &mut self.badpackets.u,
            &mut self.badpackets.v, &mut self.badpackets.w, &mut self.badpackets.x,
            &mut self.badpackets.y, &mut self.badpackets.z,
            &mut self.packetorder.post, &mut self.packetorder.transaction_order,
            &mut self.packetorder.a, &mut self.packetorder.b, &mut self.packetorder.c,
            &mut self.packetorder.d, &mut self.packetorder.e, &mut self.packetorder.f,
            &mut self.packetorder.g, &mut self.packetorder.h, &mut self.packetorder.i,
            &mut self.packetorder.j, &mut self.packetorder.k, &mut self.packetorder.l,
            &mut self.packetorder.m, &mut self.packetorder.n, &mut self.packetorder.o,
            &mut self.packetorder.p,
            &mut self.breaking.air_liquid_break, &mut self.breaking.far_break,
            &mut self.breaking.fast_break, &mut self.breaking.invalid_break,
            &mut self.breaking.multi_break, &mut self.breaking.no_swing_break,
            &mut self.breaking.position_break_a, &mut self.breaking.position_break_b,
            &mut self.breaking.rotation_break, &mut self.breaking.wrong_break,
            &mut self.scaffolding.air_liquid_place, &mut self.scaffolding.duplicate_rot_place,
            &mut self.scaffolding.fabricated_place, &mut self.scaffolding.far_place,
            &mut self.scaffolding.invalid_place_cursor, &mut self.scaffolding.invalid_place_face,
            &mut self.scaffolding.multi_place, &mut self.scaffolding.position_place,
            &mut self.scaffolding.rotation_place,
            &mut self.elytra.already_gliding, &mut self.elytra.frequency,
            &mut self.elytra.input, &mut self.elytra.flying, &mut self.elytra.ground,
            &mut self.elytra.levitation, &mut self.elytra.missing, &mut self.elytra.vehicle,
            &mut self.elytra.water,
            &mut self.sprint.blind, &mut self.sprint.gliding, &mut self.sprint.hunger,
            &mut self.sprint.item_use, &mut self.sprint.sneak, &mut self.sprint.wall,
            &mut self.sprint.water,
            &mut self.multiactions.a, &mut self.multiactions.b, &mut self.multiactions.c,
            &mut self.multiactions.d, &mut self.multiactions.e, &mut self.multiactions.f,
            &mut self.multiactions.g,
            &mut self.vehicle.a, &mut self.vehicle.b, &mut self.vehicle.c,
            &mut self.vehicle.d, &mut self.vehicle.e, &mut self.vehicle.f,
            &mut self.crash.a, &mut self.crash.b, &mut self.crash.c,
            &mut self.crash.d, &mut self.crash.e, &mut self.crash.f,
            &mut self.crash.g, &mut self.crash.h, &mut self.crash.i,
            &mut self.misc.chat_a, &mut self.misc.chat_b, &mut self.misc.chat_c,
            &mut self.misc.chat_d, &mut self.misc.exploit_a, &mut self.misc.exploit_b,
        ] {
            c.reload_with_flags(cfg, flag_cfg, punishments);
        }
        // Sync Simulation setback threshold with flags.toml when configured.
        let (_, sim_rule) = flag_cfg.resolve_rule("Simulation", "Simulation", "UNKNOWN");
        if sim_rule.setback && sim_rule.setback_vl > 0 {
            self.prediction.sim_setback_vl_threshold = sim_rule.setback_vl as f64;
        } else if !sim_rule.setback {
            self.prediction.sim_setback_vl_threshold = f64::MAX;
        }
    }

    #[must_use]
    pub fn total_check_count(&self) -> usize {
        // Explicit sum of registered checks (processors excluded): 131 total.
        6 + 2 + 5 + 8 + 3 + 26 + 18 + 10 + 9 + 9 + 7 + 7 + 6 + 9 + 6
    }
}
