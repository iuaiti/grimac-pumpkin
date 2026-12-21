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
        !global_no_setback && !self.no_setback_perm && self.violations > self.setback_vl
    }

    #[must_use]
    pub fn should_cancel_place(&self) -> bool {
        self.cancel_vl >= 0 && self.violations >= f64::from(self.cancel_vl)
    }

    /// Mirrors `Check.recordFlag`: increments `violations` after recording flag event.
    pub fn flag(
        &mut self,
        flags: &mut Vec<FlagEvent>,
        verbose: impl Into<String>,
        disable_grim: bool,
        experimental_enabled: bool,
        with_setback: bool,
        global_no_setback: bool,
    ) -> bool {
        if disable_grim || (self.meta.experimental && !experimental_enabled) || self.exempt_perm {
            return false;
        }
        let verbose = verbose.into();
        let request_setback = with_setback && !global_no_setback && !self.no_setback_perm;
        flags.push(FlagEvent {
            check_name: self.meta.name,
            config_name: self.meta.config_name,
            alt_name: self.meta.alt_name,
            display_name: self.display_name.clone(),
            experimental: self.meta.experimental,
            verbose,
            request_setback,
        });
        self.last_violation_ms = crate::latency::now_millis();
        self.violations += 1.0;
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
        s.reload(cfg, punishments);
        s
    }

    pub fn reload(&mut self, cfg: &GrimConfig, punishments: &PunishmentManager) {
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
    }

    #[must_use]
    pub fn total_check_count(&self) -> usize {
        // Explicit sum of registered checks (processors excluded): 131 total.
        6 + 2 + 5 + 8 + 3 + 26 + 18 + 10 + 9 + 9 + 7 + 7 + 6 + 9 + 6
    }
}
