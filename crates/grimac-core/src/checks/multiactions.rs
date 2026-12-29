//! ALL 7 MultiActions checks (A–G) ported verbatim from `checks/impl/multiactions/*`.

use pumpkin_util::version::JavaMinecraftVersion;

use crate::config::GrimConfig;
use crate::data::{DiggingAction, Hand, PacketStateData};
use crate::entities::{CompensatedEntities, EntityKind};
use crate::prediction::PhysicsState;
use crate::punishment::PunishmentManager;

use super::{CheckMeta, CheckState, FlagEvent};

#[derive(Debug)]
pub struct MultiActionsChecks {
    pub a: CheckState, // attack while using
    pub b: CheckState, // break while using
    pub c: CheckState, // inventory click while moving
    pub d: CheckState, // inventory close while moving
    pub e: CheckState, // swing while using
    e_dropping: bool,
    pub f: CheckState, // block and entity interact same tick
    f_block: bool,
    f_entity: bool,
    pub g: CheckState, // action while rowing boat
}

fn ma_meta(name: &'static str, stable: &'static str, desc: &'static str, exp: bool, cancel_vl: i32) -> CheckState {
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

impl MultiActionsChecks {
    #[must_use]
    pub fn new() -> Self {
        Self {
            a: ma_meta("MultiActionsA", "grim.multiactions.attack_while_using", "Attacked while using an item", true, -1),
            b: ma_meta("MultiActionsB", "grim.multiactions.break_while_using", "Breaking blocks while using an item", true, -1),
            c: ma_meta("MultiActionsC", "grim.multiactions.inventory_click_while_moving", "Clicked in inventory while moving", false, -1),
            d: ma_meta("MultiActionsD", "grim.multiactions.inventory_close_while_moving", "Closed inventory while moving", false, -1),
            e: ma_meta("MultiActionsE", "grim.multiactions.swing_while_using", "Swinging while using an item", true, -1),
            e_dropping: false,
            f: ma_meta("MultiActionsF", "grim.multiactions.block_and_entity_interact", "Interacting with a block and an entity in the same tick", true, 5),
            f_block: false,
            f_entity: false,
            g: ma_meta("MultiActionsG", "grim.multiactions.action_while_rowing", "Attacking or using items while rowing a boat", true, 5),
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, p: &PunishmentManager) {
        for c in [&mut self.a, &mut self.b, &mut self.c, &mut self.d, &mut self.e, &mut self.f, &mut self.g] {
            c.reload(cfg, p);
        }
    }

    #[must_use]
    pub fn using_matching_hand(packet_state: &PacketStateData) -> bool {
        packet_state.is_slowed_by_using_item()
            && (packet_state.last_slot_selected == packet_state.slowed_by_using_item_slot()
                || packet_state.item_in_use_hand == Hand::OffHand)
    }

    #[must_use]
    pub fn moving_state(ps: &PhysicsState, packet_state: &PacketStateData) -> (bool, bool, bool) {
        let sprinting = ps.is_sprinting && (!ps.is_swimming || !ps.client_claims_last_on_ground);
        // Verbatim `MultiActionsC.java:25-33`
        let sneaking = ps.is_sneaking
            && (ps.client_version < JavaMinecraftVersion::V_1_15
                || ps.client_version >= JavaMinecraftVersion::V_1_21_9);
        let input = ps.client_version >= JavaMinecraftVersion::V_1_21_2
            && packet_state.known_input.moving();
        (sprinting, sneaking, input)
    }

    #[must_use]
    pub fn is_rowing_boat(entities: &CompensatedEntities, was_switch: bool, next_fwd: f32, next_horiz: f32) -> bool {
        !was_switch
            && entities.riding_entity().is_some_and(|r| r.kind == EntityKind::Boat)
            && (next_fwd != 0.0 || next_horiz != 0.0)
    }

    pub fn on_tick_reset(&mut self) {
        self.f_block = false;
        self.f_entity = false;
        self.e_dropping = false;
    }

    pub fn on_attack(&mut self, packet_state: &PacketStateData, rowing: bool, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool, no_mod: bool) -> bool {
        let mut cancel = false;
        if Self::using_matching_hand(packet_state)
            && self.a.flag(flags, "", disable, exp, false, true)
            && self.a.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        self.f_entity = true;
        if self.f_block
            && self.f.flag(flags, "action=entity", disable, exp, false, true)
            && self.f.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        if rowing
            && self.g.flag(flags, "action=attack", disable, exp, false, true)
            && self.g.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        cancel
    }

    pub fn on_swing(&mut self, packet_state: &PacketStateData, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool, no_mod: bool) -> bool {
        !self.e_dropping
            && Self::using_matching_hand(packet_state)
            && self.e.flag(flags, "", disable, exp, false, true)
            && self.e.should_modify_packets(disable, no_mod)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_block_break(
        &mut self,
        action: DiggingAction,
        packet_state: &PacketStateData,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        let mut cancel = false;
        if Self::using_matching_hand(packet_state)
            && self.b.flag(flags, "", disable, exp, false, true)
            && self.b.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        // Verbatim `MultiActionsF`: ignore `CancelledDigging`.
        if action != DiggingAction::CancelledDigging {
            self.f_block = true;
            if self.f_entity
                && self.f.flag(flags, "action=dig", disable, exp, false, true)
                && self.f.should_modify_packets(disable, no_mod)
            {
                cancel = true;
            }
        }
        cancel
    }

    /// `MultiActionsG` on `USE_ITEM` / non-attack `INTERACT_ENTITY` (`MultiActionsG.java:36-62`).
    pub fn on_use_or_interact_while_rowing(
        &mut self,
        action_label: &'static str,
        rowing: bool,
        client_version: JavaMinecraftVersion,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        client_version >= JavaMinecraftVersion::V_1_9
            && rowing
            && self.g.flag(flags, format!("action={action_label}"), disable, exp, false, true)
            && self.g.should_modify_packets(disable, no_mod)
    }

    pub fn on_block_place(&mut self, rowing: bool, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool, no_mod: bool) -> bool {
        let mut cancel = false;
        self.f_block = true;
        if self.f_entity
            && self.f.flag(flags, "action=place", disable, exp, false, true)
            && self.f.should_modify_packets(disable, no_mod)
            && self.f.should_cancel_place()
        {
            cancel = true;
        }
        if rowing
            && self.g.flag(flags, "action=place", disable, exp, false, true)
            && self.g.should_modify_packets(disable, no_mod)
            && self.g.should_cancel_place()
        {
            cancel = true;
        }
        cancel
    }

    pub fn on_inventory_click(&mut self, ps: &PhysicsState, packet_state: &PacketStateData, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool, no_mod: bool) -> bool {
        if ps.server_opened_inventory_this_tick {
            return false;
        }
        let (sp, sn, inp) = Self::moving_state(ps, packet_state);
        if (sp || sn || inp)
            && self.c.flag(flags, format!("sprinting={sp}, sneaking={sn}, input={inp}"), disable, exp, false, true)
            && self.c.should_modify_packets(disable, no_mod)
        {
            return true;
        }
        false
    }

    pub fn on_inventory_close(&mut self, ps: &PhysicsState, packet_state: &PacketStateData, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool) {
        if ps.server_opened_inventory_this_tick || ps.intersected_with_nether_portal {
            return;
        }
        let (sp, sn, inp) = Self::moving_state(ps, packet_state);
        if sp || sn || inp {
            let _ = self.d.flag(flags, format!("sprinting={sp}, sneaking={sn}, input={inp}"), disable, exp, false, true);
        }
    }
}

impl Default for MultiActionsChecks {
    fn default() -> Self {
        Self::new()
    }
}
