//! ALL 6 vehicle checks (A–F) ported verbatim from `checks/impl/vehicle/*`.

use pumpkin_util::version::JavaMinecraftVersion;

use crate::config::GrimConfig;
use crate::data::KnownInput;
use crate::entities::{CompensatedEntities, EntityKind};
use crate::punishment::PunishmentManager;

use super::{CheckMeta, CheckState, FlagEvent};

#[derive(Debug)]
pub struct VehicleChecks {
    pub a: CheckState, // impossible steer input
    pub b: CheckState, // steer while not in vehicle
    pub c: CheckState, // pig/strider control item missing
    pub d: CheckState, // jump in non-jumpable vehicle
    pub e: CheckState, // boat paddle while not in boat
    pub f: CheckState, // incorrect boat paddle state
    pub last_tick_vehicle_id: Option<i32>,
}

fn vh_meta(name: &'static str, stable: &'static str, desc: &'static str, exp: bool) -> CheckState {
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

impl VehicleChecks {
    #[must_use]
    pub fn new() -> Self {
        Self {
            a: vh_meta("VehicleA", "grim.vehicle.impossible_input", "Impossible input values", false),
            b: vh_meta("VehicleB", "grim.vehicle.spoofed_vehicle", "Claimed to be in a vehicle while not in a vehicle", false),
            c: vh_meta("VehicleC", "grim.vehicle.vehicle_control", "Moved a vehicle in a way that did not match predicted vehicle control", false),
            d: vh_meta("VehicleD", "grim.vehicle.spoofed_jump", "Jumped in a vehicle that cannot jump", true),
            e: vh_meta("VehicleE", "grim.vehicle.spoofed_boat", "Sent boat paddle states while not in a boat", true),
            f: vh_meta("VehicleF", "grim.vehicle.boat_input_mismatch", "Sent incorrect boat paddle states", true),
            last_tick_vehicle_id: None,
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, p: &PunishmentManager) {
        for c in [&mut self.a, &mut self.b, &mut self.c, &mut self.d, &mut self.e, &mut self.f] {
            c.reload(cfg, p);
        }
    }

    /// `VehicleA` & `VehicleB` for legacy `< 1.21.2` `STEER_VEHICLE` packets (`VehicleA.java`, `VehicleB.java`).
    #[allow(clippy::too_many_arguments)]
    pub fn on_steer_vehicle(
        &mut self,
        forward: f32,
        sideways: f32,
        in_vehicle: bool,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        let mut cancel = false;
        if (!forward.is_finite() || !sideways.is_finite() || forward.abs() > 0.98_f32 || sideways.abs() > 0.98_f32)
            && self.a.flag(
                flags,
                format!("forwards={forward}, sideways={sideways}"),
                disable,
                exp,
                false,
                true,
            )
            && self.a.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        if !in_vehicle
            && self.b.flag(flags, "", disable, exp, false, true)
            && self.b.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        cancel
    }

    pub fn on_vehicle_c(&mut self, has_control_item: bool, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool) {
        if has_control_item {
            self.c.reward();
        } else {
            let _ = self.c.flag(flags, "", disable, exp, false, true);
        }
    }

    pub fn on_horse_jump(&mut self, entities: &CompensatedEntities, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool, no_mod: bool) -> bool {
        let valid = entities
            .riding_entity()
            .is_some_and(|r| matches!(r.kind, EntityKind::Horse | EntityKind::Camel | EntityKind::Nautilus));
        !valid
            && self.d.flag(flags, "invalid mount", disable, exp, false, true)
            && self.d.should_modify_packets(disable, no_mod)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_paddle_boat(
        &mut self,
        left: bool,
        right: bool,
        input: KnownInput,
        next_vehicle_forward: f32,
        next_vehicle_horizontal: f32,
        client_version: JavaMinecraftVersion,
        entities: &CompensatedEntities,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        if client_version < JavaMinecraftVersion::V_1_9 {
            return false;
        }
        let riding_boat = entities.riding_entity().is_some_and(|r| r.kind == EntityKind::Boat);
        if !riding_boat {
            return self.e.flag(flags, "", disable, exp, false, true)
                && self.e.should_modify_packets(disable, no_mod);
        }
        if self.last_tick_vehicle_id != entities.self_entity.riding {
            return false;
        }
        let (expected_left, expected_right) = if client_version >= JavaMinecraftVersion::V_1_21_2 {
            (
                input.forward || (!input.left && input.right),
                input.forward || (input.left && !input.right),
            )
        } else {
            if next_vehicle_forward == 0.0 && left && right {
                return false;
            }
            (
                next_vehicle_forward > 0.0 || next_vehicle_horizontal < 0.0,
                next_vehicle_forward > 0.0 || next_vehicle_horizontal > 0.0,
            )
        };
        if left != expected_left || right != expected_right {
            let _ = self.f.flag(
                flags,
                format!("sent=({left},{right}), expected=({expected_left},{expected_right})"),
                disable,
                exp,
                false,
                true,
            );
        }
        false
    }
}

impl Default for VehicleChecks {
    fn default() -> Self {
        Self::new()
    }
}
