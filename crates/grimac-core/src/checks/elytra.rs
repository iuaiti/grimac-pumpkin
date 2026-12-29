//! ALL 9 elytra start-gliding checks ported verbatim from `checks/impl/elytra/*`.

use pumpkin_util::version::JavaMinecraftVersion;

use crate::collisions::effect_ids;
use crate::config::GrimConfig;
use crate::entities::CompensatedEntities;
use crate::prediction::PhysicsState;
use crate::punishment::PunishmentManager;

use super::{CheckMeta, CheckState, FlagEvent};

#[derive(Debug)]
pub struct ElytraChecks {
    pub already_gliding: CheckState,
    pub frequency: CheckState,
    freq_this_tick: bool,
    freq_last_tick: bool,
    pub freq_exempt: bool,
    pub input: CheckState,
    input_pending_glide: bool,
    pub flying: CheckState,
    pub ground: CheckState,
    pub levitation: CheckState,
    pub missing: CheckState,
    pub vehicle: CheckState,
    pub water: CheckState,
    pending_setback: bool,
}

fn el_meta(name: &'static str, stable: &'static str, desc: &'static str, exp: bool) -> CheckState {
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

impl ElytraChecks {
    #[must_use]
    pub fn new() -> Self {
        Self {
            already_gliding: el_meta("ElytraAlreadyGliding", "grim.elytra.already_gliding", "Started gliding while already gliding", false),
            frequency: el_meta("ElytraFrequency", "grim.elytra.too_frequent", "Started gliding too frequently", false),
            freq_this_tick: false,
            freq_last_tick: false,
            freq_exempt: false,
            input: el_meta("ElytraInput", "grim.elytra.no_jump", "Started gliding without jumping", false),
            input_pending_glide: false,
            flying: el_meta("FlyingElytra", "grim.elytra.flying", "Started gliding while flying", true),
            ground: el_meta("GroundElytra", "grim.elytra.grounded", "Started gliding while on ground", false),
            levitation: el_meta("LevitationElytra", "grim.elytra.levitation", "Started gliding with levitation", true),
            missing: el_meta("MissingElytra", "grim.elytra.no_elytra", "Started gliding without an elytra", true),
            vehicle: el_meta("VehicleElytra", "grim.elytra.vehicle", "Started gliding in vehicle", true),
            water: el_meta("WaterElytra", "grim.elytra.water", "Started gliding in water", true),
            pending_setback: false,
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, p: &PunishmentManager) {
        for c in [
            &mut self.already_gliding, &mut self.frequency, &mut self.input, &mut self.flying,
            &mut self.ground, &mut self.levitation, &mut self.missing, &mut self.vehicle, &mut self.water,
        ] {
            c.reload(cfg, p);
        }
    }

    /// Run all 9 checks when `START_FLYING_ELYTRA` arrives. Returns `true` if packet should be cancelled.
    #[allow(clippy::too_many_arguments)]
    pub fn on_start_gliding(
        &mut self,
        ps: &PhysicsState,
        entities: &CompensatedEntities,
        jump_pressed: bool,
        can_glide: bool,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_setback: bool,
        no_mod: bool,
    ) -> bool {
        let ver = ps.client_version;
        if ver < JavaMinecraftVersion::V_1_9 {
            return false;
        }
        let mut cancel = false;
        let mut check_one = |st: &mut CheckState, cond: bool, verbose: &str| {
            if cond && st.flag(flags, verbose, disable, exp, false, no_setback) {
                if st.should_setback(no_setback) {
                    self.pending_setback = true;
                }
                if st.should_modify_packets(disable, no_mod) {
                    cancel = true;
                }
            }
        };

        // `PacketEntityAction.java`: `ElytraAlreadyGliding` runs only when `!onGround && !lastOnGround`.
        if !ps.on_ground && !ps.last_on_ground {
            check_one(&mut self.already_gliding, ps.is_gliding, "");
        }
        if !self.freq_exempt {
            check_one(&mut self.frequency, self.freq_this_tick || self.freq_last_tick, "");
            self.freq_this_tick = true;
        }
        if ver >= JavaMinecraftVersion::V_1_21_2 {
            if jump_pressed {
                check_one(&mut self.input, true, "no release");
            } else {
                self.input_pending_glide = true;
            }
        }
        check_one(&mut self.flying, ps.is_flying, "");
        check_one(&mut self.ground, ps.client_claims_last_on_ground, "");
        if ver >= JavaMinecraftVersion::V_1_16 {
            check_one(&mut self.levitation, entities.self_entity.has_potion(effect_ids::LEVITATION), "");
        }
        check_one(&mut self.missing, !can_glide, "");
        check_one(&mut self.vehicle, entities.self_entity.riding.is_some(), "");
        if ver >= JavaMinecraftVersion::V_1_15 {
            check_one(&mut self.water, ps.was_touching_water, "");
        }
        cancel
    }

    pub fn on_update_input(
        &mut self,
        jump_pressed: bool,
        client_version: JavaMinecraftVersion,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_setback: bool,
    ) {
        if client_version >= JavaMinecraftVersion::V_1_21_2
            && self.input_pending_glide
            && !jump_pressed
            && self.input.flag(flags, "no jump", disable, exp, false, no_setback)
            && self.input.should_setback(no_setback)
        {
            self.pending_setback = true;
        }
        self.input_pending_glide = false;
    }

    /// Mirrors `ElytraInput.java:46-52`: on update packet, flag `"no jump"` if `!knownInput.jump()`.
    pub fn on_non_input_tick(
        &mut self,
        jump_pressed: bool,
        client_version: JavaMinecraftVersion,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_setback: bool,
    ) {
        if self.input_pending_glide {
            self.input_pending_glide = false;
            if client_version >= JavaMinecraftVersion::V_1_21_2
                && !jump_pressed
                && self.input.flag(flags, "no jump", disable, exp, false, no_setback)
                && self.input.should_setback(no_setback)
            {
                self.pending_setback = true;
            }
        }
    }

    pub fn on_tick_reset(&mut self, camera_is_self: bool, is_teleport: bool) {
        if is_teleport {
            return;
        }
        if !camera_is_self {
            self.freq_this_tick = false;
            self.freq_last_tick = false;
            return;
        }
        self.freq_last_tick = self.freq_this_tick;
        self.freq_this_tick = false;
        self.freq_exempt = false;
    }

    pub fn take_pending_setback(&mut self) -> bool {
        let sb = self.pending_setback;
        self.pending_setback = false;
        sb
    }
}

impl Default for ElytraChecks {
    fn default() -> Self {
        Self::new()
    }
}
