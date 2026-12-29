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
            setback_vl: if meta.default_setback_vl == -1.0 {
                f64::MAX
            } else {
                meta.default_setback_vl
            },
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
        _flag_cfg: &FlagConfig,
        punishments: &PunishmentManager,
    ) {
        // `Check.setEnabled` is driven solely by `PunishmentManager.reload` (punishment groups).
        self.is_enabled = punishments.is_check_enabled(self.meta.name, self.meta.alt_name);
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
        // `Check.shouldSetback`: `!noSetbackPermission && violations > setbackVL` (strictly greater).
        !global_no_setback && !self.no_setback_perm && self.violations > self.setback_vl
    }

    #[must_use]
    pub fn should_cancel_place(&self) -> bool {
        self.cancel_vl >= 0 && self.violations >= f64::from(self.cancel_vl)
    }

    /// Mirrors `Check.recordFlag`: `recordFlag` does not consult `isEnabled`; that only gates
    /// packet modification (`shouldModifyPackets`).
    pub fn flag(
        &mut self,
        flags: &mut Vec<FlagEvent>,
        verbose: impl Into<String>,
        disable_grim: bool,
        experimental_enabled: bool,
        with_setback: bool,
        global_no_setback: bool,
    ) -> bool {
        if disable_grim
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

macro_rules! check_states {
    ($s:expr $(, $mut:tt)?) => {
        vec![
            & $($mut)? $s.prediction.simulation,
            & $($mut)? $s.prediction.ground_spoof,
            & $($mut)? $s.prediction.phase,
            & $($mut)? $s.prediction.no_fall,
            & $($mut)? $s.prediction.no_slow,
            & $($mut)? $s.velocity.knockback,
            & $($mut)? $s.velocity.explosion,
            & $($mut)? $s.timer.timer_a,
            & $($mut)? $s.timer.negative_timer,
            & $($mut)? $s.timer.tick_timer,
            & $($mut)? $s.timer.timer_limit,
            & $($mut)? $s.timer.vehicle_timer,
            & $($mut)? $s.combat.reach,
            & $($mut)? $s.combat.hitboxes,
            & $($mut)? $s.combat.fast_stab,
            & $($mut)? $s.combat.invalid_interact_cursor,
            & $($mut)? $s.combat.invalid_interact_target,
            & $($mut)? $s.combat.multi_interact_cursor,
            & $($mut)? $s.combat.multi_interact_target,
            & $($mut)? $s.combat.self_interact,
            & $($mut)? $s.aim.duplicate_look,
            & $($mut)? $s.aim.modulo_360,
            & $($mut)? $s.badpackets.a,
            & $($mut)? $s.badpackets.b,
            & $($mut)? $s.badpackets.c,
            & $($mut)? $s.badpackets.d,
            & $($mut)? $s.badpackets.e,
            & $($mut)? $s.badpackets.f,
            & $($mut)? $s.badpackets.g,
            & $($mut)? $s.badpackets.h,
            & $($mut)? $s.badpackets.i,
            & $($mut)? $s.badpackets.j,
            & $($mut)? $s.badpackets.k,
            & $($mut)? $s.badpackets.l,
            & $($mut)? $s.badpackets.m,
            & $($mut)? $s.badpackets.n,
            & $($mut)? $s.badpackets.o,
            & $($mut)? $s.badpackets.p,
            & $($mut)? $s.badpackets.q,
            & $($mut)? $s.badpackets.r,
            & $($mut)? $s.badpackets.s,
            & $($mut)? $s.badpackets.t,
            & $($mut)? $s.badpackets.u,
            & $($mut)? $s.badpackets.v,
            & $($mut)? $s.badpackets.w,
            & $($mut)? $s.badpackets.x,
            & $($mut)? $s.badpackets.y,
            & $($mut)? $s.badpackets.z,
            & $($mut)? $s.packetorder.post,
            & $($mut)? $s.packetorder.transaction_order,
            & $($mut)? $s.packetorder.a,
            & $($mut)? $s.packetorder.b,
            & $($mut)? $s.packetorder.c,
            & $($mut)? $s.packetorder.d,
            & $($mut)? $s.packetorder.e,
            & $($mut)? $s.packetorder.f,
            & $($mut)? $s.packetorder.g,
            & $($mut)? $s.packetorder.h,
            & $($mut)? $s.packetorder.i,
            & $($mut)? $s.packetorder.j,
            & $($mut)? $s.packetorder.k,
            & $($mut)? $s.packetorder.l,
            & $($mut)? $s.packetorder.m,
            & $($mut)? $s.packetorder.n,
            & $($mut)? $s.packetorder.o,
            & $($mut)? $s.packetorder.p,
            & $($mut)? $s.breaking.air_liquid_break,
            & $($mut)? $s.breaking.far_break,
            & $($mut)? $s.breaking.fast_break,
            & $($mut)? $s.breaking.invalid_break,
            & $($mut)? $s.breaking.multi_break,
            & $($mut)? $s.breaking.no_swing_break,
            & $($mut)? $s.breaking.position_break_a,
            & $($mut)? $s.breaking.position_break_b,
            & $($mut)? $s.breaking.rotation_break,
            & $($mut)? $s.breaking.wrong_break,
            & $($mut)? $s.scaffolding.air_liquid_place,
            & $($mut)? $s.scaffolding.duplicate_rot_place,
            & $($mut)? $s.scaffolding.fabricated_place,
            & $($mut)? $s.scaffolding.far_place,
            & $($mut)? $s.scaffolding.invalid_place_cursor,
            & $($mut)? $s.scaffolding.invalid_place_face,
            & $($mut)? $s.scaffolding.multi_place,
            & $($mut)? $s.scaffolding.position_place,
            & $($mut)? $s.scaffolding.rotation_place,
            & $($mut)? $s.elytra.already_gliding,
            & $($mut)? $s.elytra.frequency,
            & $($mut)? $s.elytra.input,
            & $($mut)? $s.elytra.flying,
            & $($mut)? $s.elytra.ground,
            & $($mut)? $s.elytra.levitation,
            & $($mut)? $s.elytra.missing,
            & $($mut)? $s.elytra.vehicle,
            & $($mut)? $s.elytra.water,
            & $($mut)? $s.sprint.blind,
            & $($mut)? $s.sprint.gliding,
            & $($mut)? $s.sprint.hunger,
            & $($mut)? $s.sprint.item_use,
            & $($mut)? $s.sprint.sneak,
            & $($mut)? $s.sprint.wall,
            & $($mut)? $s.sprint.water,
            & $($mut)? $s.multiactions.a,
            & $($mut)? $s.multiactions.b,
            & $($mut)? $s.multiactions.c,
            & $($mut)? $s.multiactions.d,
            & $($mut)? $s.multiactions.e,
            & $($mut)? $s.multiactions.f,
            & $($mut)? $s.multiactions.g,
            & $($mut)? $s.vehicle.a,
            & $($mut)? $s.vehicle.b,
            & $($mut)? $s.vehicle.c,
            & $($mut)? $s.vehicle.d,
            & $($mut)? $s.vehicle.e,
            & $($mut)? $s.vehicle.f,
            & $($mut)? $s.crash.a,
            & $($mut)? $s.crash.b,
            & $($mut)? $s.crash.c,
            & $($mut)? $s.crash.d,
            & $($mut)? $s.crash.e,
            & $($mut)? $s.crash.f,
            & $($mut)? $s.crash.g,
            & $($mut)? $s.crash.h,
            & $($mut)? $s.crash.i,
            & $($mut)? $s.misc.chat_a,
            & $($mut)? $s.misc.chat_b,
            & $($mut)? $s.misc.chat_c,
            & $($mut)? $s.misc.chat_d,
            & $($mut)? $s.misc.exploit_a,
            & $($mut)? $s.misc.exploit_b,
        ]
    };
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
        for c in self.all_states_mut() {
            c.reload_with_flags(cfg, flag_cfg, punishments);
        }
    }

    /// Every registered check in `CheckManager` registration order (129 checks).
    #[must_use]
    pub fn all_states(&self) -> Vec<&CheckState> {
        check_states!(self)
    }

    #[must_use]
    pub fn all_states_mut(&mut self) -> Vec<&mut CheckState> {
        check_states!(self, mut)
    }

    #[must_use]
    pub fn total_check_count(&self) -> usize {
        // Explicit sum of registered checks (processors excluded): 129 total.
        // Grim registers every @CheckData check except the disabled, unregistered Baritone.
        5 + 2 + 5 + 8 + 3 + 26 + 18 + 10 + 9 + 9 + 7 + 7 + 6 + 9 + 6
    }
}
