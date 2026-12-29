//! `PacketOrderProcessor` (all 20 flags), `Post`, `TransactionOrder`, and ALL
//! `PacketOrderA`–`PacketOrderP` checks ported from `checks/impl/packetorder/*` & `misc/*`.

use std::collections::VecDeque;

use pumpkin_util::version::JavaMinecraftVersion;

use crate::config::GrimConfig;
use crate::data::DiggingAction;
use crate::punishment::PunishmentManager;

use super::{CheckMeta, CheckState, FlagEvent};

/// All 20 boolean flags tracked by `PacketOrderProcessor`.
#[derive(Debug, Default, Clone)]
pub struct PacketOrderProcessor {
    pub opening_inventory: bool,
    pub swapping: bool,
    pub dropping: bool,
    pub interacting: bool,
    pub attacking: bool,
    pub releasing: bool,
    pub digging: bool,
    pub sprinting: bool,
    pub sneaking: bool,
    pub placing: bool,
    pub using: bool,
    pub picking: bool,
    pub clicking_in_inventory: bool,
    pub closing_inventory: bool,
    pub quick_move_clicking: bool,
    pub pick_up_clicking: bool,
    pub leaving_bed: bool,
    pub starting_to_glide: bool,
    pub jumping_with_mount: bool,
    pub stabbing: bool,
}

impl PacketOrderProcessor {
    #[must_use]
    pub const fn is_right_clicking(&self) -> bool {
        self.placing || self.using || self.interacting
    }

    #[must_use]
    pub const fn is_attacking_or_stabbing(&self) -> bool {
        self.attacking || self.stabbing
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug)]
struct PendingKeepAlive {
    id: i64,
    sent_after_tx: i32,
    late: bool,
}

#[derive(Debug)]
pub struct PacketOrderChecks {
    pub processor: PacketOrderProcessor,
    pub exempt_placing_while_digging: bool,

    // Misc
    pub post: CheckState,
    post_queue: VecDeque<String>,
    post_sent_flying: bool,
    pub post_exempt_swing_tx: i32,
    pub transaction_order: CheckState,

    // PacketOrder A..P
    pub a: CheckState,
    pub b: CheckState,
    b_sent_attack: bool,
    b_sent_animation: bool,
    b_sent_anim_since_attack: bool,
    pub c: CheckState,
    pub d: CheckState,
    d_sent_mainhand: bool,
    d_req_entity: i32,
    d_req_sneaking: bool,
    pub e: CheckState,
    pub f: CheckState,
    pub g: CheckState,
    pub h: CheckState,
    pub i: CheckState,
    i_cancelled_digging: bool,
    i_digging: bool,
    pub j: CheckState,
    pub k: CheckState,
    pub l: CheckState,
    pub m: CheckState,
    m_using_without_interact: bool,
    m_interacting: bool,
    pub n: CheckState,
    n_using_without_place: bool,
    n_placing: bool,
    pub o: CheckState,
    o_flying: bool,
    pub p: CheckState,
    p_pending: Vec<PendingKeepAlive>,
}

fn po_meta(name: &'static str, stable: &'static str, desc: &'static str, exp: bool) -> CheckState {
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
        if name == "PacketOrderN" { 5 } else { -1 },
    )
}

impl PacketOrderChecks {
    #[must_use]
    pub fn new(cfg: &GrimConfig) -> Self {
        Self {
            processor: PacketOrderProcessor::default(),
            exempt_placing_while_digging: cfg.packet_order_i.exempt_placing_while_digging,
            post: po_meta("Post", "grim.post.invalid_order", "Sent packets out of the expected movement tick order", false),
            post_queue: VecDeque::new(),
            post_sent_flying: false,
            post_exempt_swing_tx: i32::MIN,
            transaction_order: po_meta("TransactionOrder", "grim.ping.invalid_transaction_order", "Sent transaction or ping responses in an invalid order", false),
            a: po_meta("PacketOrderA", "grim.packetorder.window_click_order", "Sent pickup and quick-move inventory clicks in an invalid order", true),
            b: po_meta("PacketOrderB", "grim.packetorder.noswing", "Did not swing for attack", false),
            b_sent_attack: false,
            b_sent_animation: false,
            b_sent_anim_since_attack: true,
            c: po_meta("PacketOrderC", "grim.packetorder.interact_order", "Sent INTERACT and INTERACT_AT entity packets in the wrong order", false),
            d: po_meta("PacketOrderD", "grim.packetorder.interact_hand_order", "Sent offhand entity interaction before the matching mainhand interaction", true),
            d_sent_mainhand: false,
            d_req_entity: 0,
            d_req_sneaking: false,
            e: po_meta("PacketOrderE", "grim.packetorder.slot_order", "Changed held item slot during another conflicting action", true),
            f: po_meta("PacketOrderF", "grim.packetorder.input_tick_to_sneak_sprint_order", "Sent action packets after sneak or sprint input in an invalid order", true),
            g: po_meta("PacketOrderG", "grim.packetorder.hotbar_inventory_manage_order", "Managed hotbar or inventory while performing another conflicting action", true),
            h: po_meta("PacketOrderH", "grim.packetorder.sneak_sprint_order", "Sent sprinting and sneaking state changes in an invalid packet order", true),
            i: po_meta("PacketOrderI", "grim.packetorder.input_tick_order", "Sent combat, use, release, or digging packets in an invalid tick order", true),
            i_cancelled_digging: false,
            i_digging: false,
            j: po_meta("PacketOrderJ", "grim.packetorder.attack_interact_use_order", "Sent use item after attacking without the expected interaction packet", true),
            k: po_meta("PacketOrderK", "grim.packetorder.inventory_open_order", "Opened, clicked, or closed inventory in the wrong packet order", true),
            l: po_meta("PacketOrderL", "grim.packetorder.drop_item_order", "Sent drop, inventory open, or offhand swap packets in an invalid order", true),
            m: po_meta("PacketOrderM", "grim.packetorder.interact_use_order", "Sent use item and entity interaction packets in an invalid order", true),
            m_using_without_interact: false,
            m_interacting: false,
            n: po_meta("PacketOrderN", "grim.packetorder.place_use_order", "Sent use item and block place packets in an invalid order", true),
            n_using_without_place: false,
            n_placing: false,
            o: po_meta("PacketOrderO", "grim.packetorder.tick_end_order", "Sent packets after movement before the expected client tick end", true),
            o_flying: false,
            p: po_meta("PacketOrderP", "grim.packetorder.transaction_keepalive_order", "Sent keepalive and transaction packets out of order", true),
            p_pending: Vec::new(),
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, p: &PunishmentManager) {
        self.exempt_placing_while_digging = cfg.packet_order_i.exempt_placing_while_digging;
        for c in [
            &mut self.post, &mut self.transaction_order, &mut self.a, &mut self.b, &mut self.c,
            &mut self.d, &mut self.e, &mut self.f, &mut self.g, &mut self.h, &mut self.i,
            &mut self.j, &mut self.k, &mut self.l, &mut self.m, &mut self.n, &mut self.o,
            &mut self.p,
        ] {
            c.reload(cfg, p);
        }
    }

    pub fn on_tick_packet(&mut self, is_flying: bool, is_tick_end: bool, last_was_tp: bool, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool) {
        if is_flying && !last_was_tp {
            self.o_flying = true;
            self.post_queue.clear();
            self.post_sent_flying = true;
        }
        if is_tick_end {
            self.o_flying = false;
        }
        self.d_sent_mainhand = false;
        self.i_cancelled_digging = false;
        self.i_digging = false;
        self.m_using_without_interact = false;
        self.m_interacting = false;
        self.n_using_without_place = false;
        self.n_placing = false;
        // PacketOrderP: emit late keepalives on next tick packet.
        let mut idx = self.p_pending.len();
        while idx > 0 {
            idx -= 1;
            if self.p_pending[idx].late {
                self.p_pending.remove(idx);
                let _ = self.p.flag(flags, "", disable, exp, false, true);
            }
        }
        self.processor.reset();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_post_check(
        &mut self,
        packet_name: &str,
        entity_action_name: Option<&str>,
        is_async: bool,
        is_vehicle_move: bool,
        in_vehicle: bool,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
    ) {
        let exempt_vehicle_sprint = in_vehicle
            && packet_name == "player_command"
            && matches!(entity_action_name, Some("start_sprinting" | "stop_sprinting"));
        if self.o_flying && !is_async && !is_vehicle_move && !exempt_vehicle_sprint {
            let _ = self.o.flag(flags, format!("type={packet_name}"), disable, exp, false, true);
        }
        if self.post_sent_flying && matches!(
            packet_name,
            "player_abilities" | "set_held_item" | "interact" | "use_item_on" | "attack"
                | "spectate_entity" | "punch" | "use_item" | "player_action" | "player_command"
        ) {
            self.post_queue.push_back(packet_name.to_owned());
        }
    }

    pub fn on_transaction_received(
        &mut self,
        valid: bool,
        tx_received: i32,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
    ) {
        if valid {
            if self.post_sent_flying && let Some(first) = self.post_queue.pop_front() {
                let _ = self.post.flag(flags, first, disable, exp, false, true);
            }
            self.post_queue.clear();
            self.post_sent_flying = false;
            // Verbatim `PacketOrderP.java:81`: only mark late once a VALID transaction strictly
            // newer than the keepalive's `sent_after_tx` arrives (`addRealTimeTaskNext`).
            for ka in &mut self.p_pending {
                if tx_received > ka.sent_after_tx {
                    ka.late = true;
                }
            }
        }
    }

    pub fn on_server_keepalive(&mut self, id: i64, sent_after_tx: i32) {
        self.p_pending.push(PendingKeepAlive {
            id,
            sent_after_tx,
            late: false,
        });
    }

    pub fn on_client_keepalive(&mut self, id: i64) {
        if let Some(pos) = self.p_pending.iter().position(|k| k.id == id) {
            self.p_pending.remove(pos);
        }
    }

    /// `PacketOrderB` swing/attack ordering.
    pub fn on_swing(&mut self, main_hand: bool) {
        if main_hand {
            self.b_sent_anim_since_attack = true;
            self.b_sent_animation = true;
        }
        self.b_sent_attack = false;
    }

    pub fn on_attack(&mut self, is_spectator: bool, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool, no_mod: bool) -> bool {
        let mut cancel = false;
        if !is_spectator {
            self.b_sent_attack = true;
            if !self.b_sent_anim_since_attack
                && self.b.flag(flags, "pre-attack", disable, exp, false, true)
                && self.b.should_modify_packets(disable, no_mod)
            {
                cancel = true;
                self.b_sent_attack = false;
            }
            self.b_sent_anim_since_attack = false;
            self.b_sent_animation = false;
        }
        if (self.processor.is_right_clicking() || self.processor.picking || self.processor.releasing || self.processor.digging)
            && self.i.flag(flags, "type=attack", disable, exp, false, true)
            && self.i.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        if (self.processor.sprinting || self.processor.sneaking)
            && self.f.flag(flags, "action=attack", disable, exp, false, true)
            && self.f.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        self.processor.attacking = true;
        cancel
    }

    pub fn on_other_packet_for_b(&mut self, is_async: bool, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool) {
        if !is_async {
            if self.b_sent_attack {
                let _ = self.b.flag(flags, "post-attack", disable, exp, false, true);
            }
            self.b_sent_attack = false;
            self.b_sent_animation = false;
        }
    }

    /// `PacketOrderD` offhand before mainhand entity interact (`PacketOrderD.java:46-75`).
    #[allow(clippy::too_many_arguments)]
    pub fn on_interact_hand(
        &mut self,
        entity_id: i32,
        is_offhand: bool,
        is_interact_at: bool,
        sneaking: bool,
        client_version: JavaMinecraftVersion,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        let mut cancel = false;
        if is_offhand {
            if !is_interact_at || client_version >= JavaMinecraftVersion::V_26_1 {
                if !self.d_sent_mainhand
                    && self.d.flag(flags, "Skipped Mainhand", disable, exp, false, true)
                    && self.d.should_modify_packets(disable, no_mod)
                {
                    cancel = true;
                }
                self.d_sent_mainhand = false;
            }
            if is_interact_at && (entity_id != self.d_req_entity || sneaking != self.d_req_sneaking)
                && self.d.flag(flags, format!("req={}/ent={entity_id}", self.d_req_entity), disable, exp, false, true)
                && self.d.should_modify_packets(disable, no_mod)
            {
                cancel = true;
            }
        } else {
            self.d_req_entity = entity_id;
            self.d_req_sneaking = sneaking;
            self.d_sent_mainhand = true;
        }
        self.m_interacting = true;
        if self.m_using_without_interact
            && self.m.flag(flags, "", disable, exp, false, true)
            && self.m.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        self.processor.interacting = true;
        cancel
    }

    /// `PacketOrderE` held slot switch during conflicting actions.
    pub fn on_slot_change(&mut self, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool, no_setback: bool) {
        let p = &self.processor;
        let conflict = p.is_attacking_or_stabbing()
            || p.is_right_clicking()
            || p.opening_inventory
            || p.releasing
            || p.sneaking
            || p.sprinting
            || p.leaving_bed
            || p.starting_to_glide
            || p.jumping_with_mount;
        if conflict {
            let _ = self.e.flag(flags, "slot conflict", disable, exp, p.using, no_setback);
        }
    }

    /// `PacketOrderG` / `PacketOrderL` on swap or drop digging actions.
    #[allow(clippy::too_many_arguments)]
    pub fn on_digging_action(
        &mut self,
        action: DiggingAction,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_setback: bool,
        no_mod: bool,
    ) -> bool {
        let mut cancel = false;
        match action {
            DiggingAction::SwapItem | DiggingAction::DropItem | DiggingAction::DropItemStack => {
                let p = &self.processor;
                if (p.is_attacking_or_stabbing() || p.releasing || p.is_right_clicking() || p.picking || p.digging)
                    && self.g.flag(flags, format!("action={action:?}"), disable, exp, false, true)
                    && self.g.should_modify_packets(disable, no_mod)
                    && action.can_cancel_modern()
                {
                    cancel = true;
                }
                if action == DiggingAction::SwapItem && p.dropping
                    && self.l.flag(flags, "swap", disable, exp, false, true)
                    && self.l.should_modify_packets(disable, no_mod)
                {
                    cancel = true;
                }
                if action == DiggingAction::SwapItem {
                    self.processor.swapping = true;
                } else {
                    self.processor.dropping = true;
                }
            }
            DiggingAction::ReleaseItemInUse => {
                let p = &self.processor;
                if p.is_attacking_or_stabbing() || p.is_right_clicking() || p.picking || p.digging {
                    let _ = self.i.flag(flags, "type=release", disable, exp, true, no_setback);
                }
                self.processor.releasing = true;
            }
            DiggingAction::StartedDigging => {
                if !self.exempt_placing_while_digging {
                    self.i_cancelled_digging = false;
                }
                self.processor.digging = true;
            }
            DiggingAction::CancelledDigging => {
                self.i_cancelled_digging = !self.exempt_placing_while_digging;
                self.processor.digging = true;
            }
            DiggingAction::FinishedDigging => {
                self.i_digging = !self.exempt_placing_while_digging;
                self.processor.digging = true;
            }
            DiggingAction::SpearJab => {
                self.processor.stabbing = true;
            }
            _ => {}
        }
        cancel
    }

    /// `PacketOrderI`, `PacketOrderJ`, `PacketOrderM`, `PacketOrderN` on use/place.
    pub fn on_use_or_place(&mut self, is_place: bool, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool, no_mod: bool) -> bool {
        let mut cancel = false;
        let digging = self.i_digging || self.i_cancelled_digging;
        if (self.processor.releasing || digging)
            && self.i.flag(flags, "type=place/use", disable, exp, false, true)
            && self.i.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        if self.processor.attacking && !self.processor.interacting
            && self.j.flag(flags, "", disable, exp, false, true)
            && self.j.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        if is_place {
            self.n_placing = true;
            if self.n_using_without_place
                && self.n.flag(flags, "", disable, exp, false, true)
                && self.n.should_modify_packets(disable, no_mod)
                && self.n.should_cancel_place()
            {
                cancel = true;
            }
            self.processor.placing = true;
        } else {
            if !self.m_interacting {
                self.m_using_without_interact = true;
            }
            self.m_interacting = false;
            if !self.n_placing {
                self.n_using_without_place = true;
            }
            self.n_placing = false;
            self.processor.using = true;
        }
        cancel
    }
}
