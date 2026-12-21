//! ALL 7 sprint checks ported verbatim from `checks/impl/sprint/*`.

use crate::collisions::effect_ids;
use crate::config::GrimConfig;
use crate::data::PredictionComplete;
use crate::entities::{CompensatedEntities, EntityKind};
use crate::prediction::PhysicsState;
use crate::punishment::PunishmentManager;

use super::{CheckMeta, CheckState, FlagEvent};

#[derive(Debug)]
pub struct SprintChecks {
    pub blind: CheckState,
    pub started_sprinting_before_blind: bool,
    pub gliding: CheckState, // V_1_21_4-only quirk in GrimAC
    pub hunger: CheckState,
    pub item_use: CheckState, // legacy/1.21.4 MC-152728
    pub sneak: CheckState,    // legacy/1.21.4 MC-152728
    pub wall: CheckState,
    wall_started_sprinting: bool,
    wall_was_hard_horizontal: bool,
    pub water: CheckState,
}

fn sp_meta(name: &'static str, stable: &'static str, desc: &'static str, setback: f64, exp: bool) -> CheckState {
    CheckState::new(
        CheckMeta {
            name,
            config_name: name,
            alt_name: "UNKNOWN",
            stable_key: stable,
            description: desc,
            default_decay: 0.05,
            default_setback_vl: setback,
            experimental: exp,
        },
        -1,
    )
}

impl SprintChecks {
    #[must_use]
    pub fn new() -> Self {
        Self {
            blind: sp_meta("BlindSprint", "grim.sprint.blindness", "Started sprinting while having blindness", 5.0, true),
            started_sprinting_before_blind: false,
            gliding: sp_meta("GlidingSprint", "grim.sprint.gliding", "Sprinting while gliding", 25.0, true),
            hunger: sp_meta("HungerSprint", "grim.sprint.hunger", "Sprinting with too low hunger", 0.0, false),
            item_use: sp_meta("ItemUseSprint", "grim.sprint.using_item", "Sprinting while using an item", 5.0, true),
            sneak: sp_meta("SneakSprint", "grim.sprint.sneaking", "Sprinting while sneaking or crawling", 5.0, true),
            wall: sp_meta("WallSprint", "grim.sprint.wall", "Sprinting while colliding with a wall", 5.0, true),
            wall_started_sprinting: false,
            wall_was_hard_horizontal: false,
            water: sp_meta("WaterSprint", "grim.sprint.water", "Sprinting while in water", 25.0, true),
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, p: &PunishmentManager) {
        for c in [
            &mut self.blind, &mut self.gliding, &mut self.hunger,
            &mut self.item_use, &mut self.sneak, &mut self.wall, &mut self.water,
        ] {
            c.reload(cfg, p);
        }
    }

    pub const fn on_start_sprinting(&mut self) {
        self.started_sprinting_before_blind = false;
        self.wall_started_sprinting = true;
    }

    pub fn on_prediction_complete(
        &mut self,
        complete: &PredictionComplete,
        ps: &PhysicsState,
        entities: &CompensatedEntities,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_setback: bool,
    ) {
        let on_camel = entities.riding_entity().is_some_and(|r| r.kind == EntityKind::Camel);

        // BlindSprint
        if entities.self_entity.has_potion(effect_ids::BLINDNESS) && !self.started_sprinting_before_blind {
            if ps.is_sprinting {
                let _ = self.blind.flag(flags, "", disable, exp, true, no_setback);
            } else {
                self.blind.reward();
            }
        }

        // HungerSprint
        if complete.checked && !ps.can_fly && !on_camel && ps.food <= 6 {
            if ps.is_sprinting {
                let _ = self.hunger.flag(flags, format!("hunger={}", ps.food), disable, exp, true, no_setback);
            } else {
                self.hunger.reward();
            }
        }

        // WallSprint
        if complete.checked {
            let in_vehicle = entities.self_entity.riding.is_some();
            if self.wall_was_hard_horizontal
                && !self.wall_started_sprinting
                && !ps.uncertainty.is_near_glitchy_block
                && !in_vehicle
                && !ps.uncertainty.last_vehicle_switch.has_occurred_since(0)
                && !ps.was_touching_water
                && ps.was_last_prediction_complete_checked
            {
                if ps.is_sprinting {
                    let _ = self.wall.flag(flags, "", disable, exp, true, no_setback);
                } else {
                    self.wall.reward();
                }
            }
            self.wall_was_hard_horizontal = ps.horizontal_collision
                && !ps.soft_horizontal_collision
                && ps.was_last_prediction_complete_checked;
            self.wall_started_sprinting = false;
        }

        // WaterSprint
        if ps.was_touching_water
            && ps.was_was_touching_water
            && !ps.was_eye_in_water
            && ps.was_last_prediction_complete_checked
            && complete.checked
            && !on_camel
            && !ps.is_swimming
        {
            if ps.is_sprinting {
                let _ = self.water.flag(flags, "", disable, exp, true, no_setback);
            } else {
                self.water.reward();
            }
        }
    }
}

impl Default for SprintChecks {
    fn default() -> Self {
        Self::new()
    }
}
