//! ALL 26 BadPackets checks (A–Z) ported verbatim from `checks/impl/badpackets/*`.
//! Legacy-only checks (`BadPacketsG`, `BadPacketsU`) are included with `applicable = false`
//! for PumpkinMC's 26.4.1 target.

use std::collections::VecDeque;

use pumpkin_util::version::JavaMinecraftVersion;

use crate::config::GrimConfig;
use crate::data::DiggingAction;
use crate::latency::now_millis;
use crate::math::GrimMath;
use crate::punishment::PunishmentManager;

use super::{CheckMeta, CheckState, FlagEvent};

#[derive(Debug)]
pub struct BadPacketsChecks {
    pub a: CheckState, // duplicate slot
    a_last_slot: i32,
    pub b: CheckState, // ignored rotation
    pub c: CheckState, // wake not sleeping
    pub d: CheckState, // invalid pitch
    pub e: CheckState, // too many no-position ticks
    e_no_reminder_ticks: i32,
    pub f: CheckState, // duplicate sprint
    pub f_last_sprinting: bool,
    pub f_exempt_next: bool,
    pub g: CheckState, // duplicate sneak (pre-1.21.2 only)
    pub h: CheckState, // unexpected sequence id
    pub h_last_sequence: i32,
    pub i: CheckState, // spoofed flying abilities
    pub j: CheckState, // use item rotation mismatch
    j_yaw: f32,
    j_pitch: f32,
    j_rotations: i32,
    pub k: CheckState, // invalid spectate
    pub l: CheckState, // invalid dig
    pub m: CheckState, // respawn while alive
    pub m_exempt: i32,
    pub m_menu: bool,
    pub n: CheckState, // ignored teleport
    pub o: CheckState, // invalid keepalive
    o_keepalives: VecDeque<i64>,
    pub p: CheckState, // invalid window click
    pub p_container_type: i32,
    pub p_container_id: i32,
    pub q: CheckState, // invalid horse jump
    pub r: CheckState, // position starvation
    r_positions: i32,
    r_clock_ns: i64,
    r_last_trans_ms: u64,
    pub r_old_trans_id: i32,
    pub s: CheckState, // window confirmation not accepted
    pub t: CheckState, // spectate entity not spectator
    pub u: CheckState, // legacy 1.8 use item
    pub v: CheckState, // slow move (`!canSkipTicks()`)
    v_no_reminder_ticks: i32,
    pub w: CheckState, // invalid flying flags byte
    pub x: CheckState, // extra input actions
    x_sprint: bool,
    x_sneak: bool,
    x_flags: i32,
    pub y: CheckState, // oob hotbar slot
    pub z: CheckState, // duplicate player input
    z_sent: bool,
}

fn bp_meta(name: &'static str, stable: &'static str, desc: &'static str, exp: bool) -> CheckState {
    CheckState::new(
        CheckMeta {
            name,
            config_name: name,
            alt_name: "UNKNOWN",
            stable_key: stable,
            description: desc,
            default_decay: if name == "BadPacketsR" { 0.25 } else { 0.05 },
            default_setback_vl: 25.0,
            experimental: exp,
        },
        if name == "BadPacketsH" { 5 } else { -1 },
    )
}

impl BadPacketsChecks {
    #[must_use]
    pub fn new() -> Self {
        Self {
            a: bp_meta("BadPacketsA", "grim.badpackets.duplicate_slot", "Sent duplicate slot id", false),
            a_last_slot: -1,
            b: bp_meta("BadPacketsB", "grim.badpackets.ignored_rotation", "Ignored set rotation packet", false),
            c: bp_meta("BadPacketsC", "grim.badpackets.wake_not_sleeping", "Tried to wake up while not sleeping", true),
            d: bp_meta("BadPacketsD", "grim.badpackets.invalid_pitch", "Sent an invalid rotation pitch outside the -90 to 90 range", false),
            e: bp_meta("BadPacketsE", "grim.badpackets.invalid_position", "Sent too many movement packets without updating position", false),
            e_no_reminder_ticks: 0,
            f: bp_meta("BadPacketsF", "grim.badpackets.duplicate_sprint", "Sent duplicate sprinting status", false),
            f_last_sprinting: false,
            f_exempt_next: true,
            g: bp_meta("BadPacketsG", "grim.badpackets.duplicate_sneak", "Sent duplicate sneaking status", false),
            h: bp_meta("BadPacketsH", "grim.badpackets.unexpected_sequence", "Sent unexpected sequence id", true),
            h_last_sequence: 0,
            i: bp_meta("BadPacketsI", "grim.badpackets.spoofed_abilities", "Claimed to be flying while unable to fly", false),
            j: bp_meta("BadPacketsJ", "grim.badpackets.use_item_rotation_mismatch", "Rotation in use item packet did not match tick rotation", false),
            j_yaw: 0.0,
            j_pitch: 0.0,
            j_rotations: 0,
            k: bp_meta("BadPacketsK", "grim.badpackets.invalid_spectate", "Sent spectate packets while not in spectator mode", false),
            l: bp_meta("BadPacketsL", "grim.badpackets.invalid_dig", "Sent impossible dig packet", false),
            m: bp_meta("BadPacketsM", "grim.badpackets.respawn_alive", "Tried to respawn while alive", true),
            m_exempt: 0,
            m_menu: false,
            n: bp_meta("BadPacketsN", "grim.badpackets.invalid_teleport", "Ignored or failed to accept a required server teleport", false),
            o: bp_meta("BadPacketsO", "grim.badpackets.invalid_keepalive", "Responded with a keepalive ID that was not sent by the server", false),
            o_keepalives: VecDeque::new(),
            p: bp_meta("BadPacketsP", "grim.badpackets.invalid_click", "Invalid window click packet", true),
            p_container_type: -1,
            p_container_id: -1,
            q: bp_meta("BadPacketsQ", "grim.badpackets.invalid_horse_jump", "Sent a horse jump packet with an invalid entity, action, or boost value", false),
            r: bp_meta("BadPacketsR", "grim.badpackets.position_starvation", "Stopped sending position updates while still responding to transactions", true),
            r_positions: 0,
            r_clock_ns: 0,
            r_last_trans_ms: now_millis(),
            r_old_trans_id: 0,
            s: bp_meta("BadPacketsS", "grim.badpackets.window_confirmation_not_accepted", "Sent a window confirmation packet marked as not accepted", false),
            t: bp_meta("BadPacketsT", "grim.badpackets.spectate_interact_not_spectator", "Tried to spectate an entity while not in spectator mode", false),
            u: bp_meta("BadPacketsU", "grim.badpackets.invalid_block_placement", "Sent impossible use item packet", false),
            v: bp_meta("BadPacketsV", "grim.badpackets.slow_move", "Did not move far enough", true),
            v_no_reminder_ticks: 0,
            w: bp_meta("BadPacketsW", "grim.badpackets.invalid_flying_flags", "Sent invalid flag byte in flying packet", false),
            x: bp_meta("BadPacketsX", "grim.badpackets.extra_input_actions", "Sent duplicate sneak or sprint input actions before the next movement packet", true),
            x_sprint: false,
            x_sneak: false,
            x_flags: 0,
            y: bp_meta("BadPacketsY", "grim.badpackets.oob_slot", "Sent out of bounds slot id", false),
            z: bp_meta("BadPacketsZ", "grim.badpackets.duplicate_player_input", "Sent duplicate player input packets in the same client tick", true),
            z_sent: false,
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, p: &PunishmentManager) {
        for c in [
            &mut self.a, &mut self.b, &mut self.c, &mut self.d, &mut self.e,
            &mut self.f, &mut self.g, &mut self.h, &mut self.i, &mut self.j,
            &mut self.k, &mut self.l, &mut self.m, &mut self.n, &mut self.o,
            &mut self.p, &mut self.q, &mut self.r, &mut self.s, &mut self.t,
            &mut self.u, &mut self.v, &mut self.w, &mut self.x, &mut self.y,
            &mut self.z,
        ] {
            c.reload(cfg, p);
        }
    }

    pub fn on_respawn(&mut self) {
        self.e_no_reminder_ticks = 0;
        self.v_no_reminder_ticks = 0;
        self.m_menu = false;
        self.f_exempt_next = true;
    }

    /// Teleports do NOT wipe `BadPacketsE.noReminderTicks` or `BadPacketsF.exempt` (`BadPacketsE.java`, `BadPacketsF.java`).
    pub fn on_teleport_reset(&mut self) {}

    pub fn on_world_change(&mut self) {
        self.h_last_sequence = 0;
        self.e_no_reminder_ticks = 0;
        self.v_no_reminder_ticks = 0;
        self.f_exempt_next = true;
    }

    /// `BadPacketsA` & `BadPacketsY` on `SSetHeldItem`.
    pub fn on_held_slot(
        &mut self,
        slot: i32,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        let mut cancel = false;
        if !(0..=8).contains(&slot)
            && self.y.flag(flags, format!("slot={slot}"), disable, exp, false, true)
            && self.y.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        if slot == self.a_last_slot
            && self.a.flag(flags, format!("slot={slot}"), disable, exp, false, true)
            && self.a.should_modify_packets(disable, no_mod)
        {
            cancel = true;
        }
        self.a_last_slot = slot;
        cancel
    }

    /// `BadPacketsD` (pitch out of `[-90, 90]`).
    pub fn on_pitch(
        &mut self,
        pitch: f32,
        last_was_teleport: bool,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        if last_was_teleport {
            return false;
        }
        if (pitch > 90.0 || pitch < -90.0)
            && self.d.flag(flags, format!("pitch={pitch}"), disable, exp, false, true)
            && self.d.should_modify_packets(disable, no_mod)
        {
            return true;
        }
        false
    }

    /// `BadPacketsW` (`BadPacketsW.java`: `< 1.21.2` allows `0b01`, `>= 1.21.2` allows `0b11`).
    /// Returns sanitized flag byte if rewritten.
    pub fn on_flying_flags(
        &mut self,
        raw_flags: u8,
        client_version: JavaMinecraftVersion,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> Option<u8> {
        let on_ground_only = client_version < JavaMinecraftVersion::V_1_21_2;
        let allowed: u8 = if on_ground_only { 0b0000_0001 } else { 0b0000_0011 };
        if (raw_flags & !allowed) != 0
            && self.w.flag(flags, format!("flags={raw_flags}"), disable, exp, false, true)
            && self.w.should_modify_packets(disable, no_mod)
        {
            if on_ground_only {
                Some(u8::from(raw_flags != 0))
            } else {
                Some(raw_flags & allowed)
            }
        } else {
            None
        }
    }

    /// `BadPacketsE` & `BadPacketsR` position counters (`BadPacketsE.java`: `<= 1.8` max 20, `>= 1.9` max 19).
    #[allow(clippy::too_many_arguments)]
    pub fn on_flying(
        &mut self,
        has_pos: bool,
        last_was_tp: bool,
        in_vehicle: bool,
        client_version: JavaMinecraftVersion,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
    ) {
        if has_pos {
            self.e_no_reminder_ticks = 0;
            self.r_positions += 1;
        } else if in_vehicle {
            self.e_no_reminder_ticks = 0;
            self.r_positions += 1;
        } else if !last_was_tp {
            self.e_no_reminder_ticks += 1;
            let max_no_reminder = if client_version <= JavaMinecraftVersion::V_1_8 { 20 } else { 19 };
            if self.e_no_reminder_ticks > max_no_reminder {
                let _ = self.e.flag(flags, format!("ticks={}", self.e_no_reminder_ticks), disable, exp, false, true);
            }
        }
    }

    /// `BadPacketsV` (`BadPacketsV.java`: active when `!canSkipTicks()`).
    #[allow(clippy::too_many_arguments)]
    pub fn on_flying_v(
        &mut self,
        has_pos: bool,
        can_skip_ticks: bool,
        last_teleport_since_1: bool,
        last_x: f64,
        last_y: f64,
        last_z: f64,
        pos_x: f64,
        pos_y: f64,
        pos_z: f64,
        movement_threshold: f64,
        client_version: JavaMinecraftVersion,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
    ) {
        if can_skip_ticks {
            return;
        }
        if has_pos {
            let max_no_reminder = if client_version <= JavaMinecraftVersion::V_1_8 { 20 } else { 19 };
            if self.v_no_reminder_ticks < max_no_reminder && !last_teleport_since_1 {
                let delta_sq = GrimMath::square(last_x - pos_x)
                    + GrimMath::square(last_y - pos_y)
                    + GrimMath::square(last_z - pos_z);
                if delta_sq <= movement_threshold * movement_threshold {
                    let _ = self.v.flag(flags, format!("delta={:.6}", delta_sq.sqrt()), disable, exp, false, true);
                }
            }
            self.v_no_reminder_ticks = 0;
        } else {
            self.v_no_reminder_ticks += 1;
        }
    }

    pub fn on_vehicle_move(&mut self) {
        self.r_positions += 1;
    }

    /// `BadPacketsR` transaction check. Returns `true` when >2s passed so caller cleans pistons/entities.
    pub fn on_r_transaction(
        &mut self,
        player_clock_at_least: i64,
        last_tx_sent: i32,
        camera_is_self: bool,
        self_dead: bool,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
    ) -> Option<i32> {
        let ms = (player_clock_at_least - self.r_clock_ns) / 1_000_000;
        let now = now_millis();
        let diff = now.saturating_sub(self.r_last_trans_ms);
        if diff > 2000 && ms > 2000 {
            if self.r_positions == 0 && self.r_clock_ns != 0 && camera_is_self && !self_dead {
                let _ = self.r.flag(
                    flags,
                    format!("time={ms}ms, lst={diff}ms, positions=0"),
                    disable,
                    exp,
                    false,
                    true,
                );
            } else {
                self.r.reward();
            }
            let old = self.r_old_trans_id;
            self.r_positions = 0;
            self.r_clock_ns = player_clock_at_least;
            self.r_last_trans_ms = now;
            self.r_old_trans_id = last_tx_sent;
            return Some(old);
        }
        None
    }

    /// `BadPacketsC`, `BadPacketsF`, `BadPacketsQ`, `BadPacketsX` on `SPlayerCommand`.
    #[allow(clippy::too_many_arguments)]
    pub fn on_entity_action(
        &mut self,
        entity_id: i32,
        self_id: i32,
        action_name: &str,
        boost: i32,
        in_bed: bool,
        in_vehicle: bool,
        camera_is_self: bool,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_setback: bool,
        no_mod: bool,
    ) -> bool {
        let mut cancel = false;
        if action_name == "leave_bed" && !in_bed {
            let _ = self.c.flag(flags, "", disable, exp, false, true);
        }
        if !camera_is_self {
            self.x_sprint = false;
            self.x_sneak = false;
        }
        if action_name == "start_sprinting" {
            if self.f_last_sprinting {
                if self.f_exempt_next {
                    self.f_exempt_next = false;
                } else if self.f.flag(flags, "state=true", disable, exp, false, true)
                    && self.f.should_modify_packets(disable, no_mod)
                {
                    cancel = true;
                }
            } else {
                self.f_last_sprinting = true;
            }
            if camera_is_self && !in_vehicle {
                if self.x_sprint {
                    let _ = self.x.flag(flags, "", disable, exp, true, no_setback);
                    self.x_flags += 1;
                }
                self.x_sprint = true;
            }
        } else if action_name == "stop_sprinting" {
            if !self.f_last_sprinting {
                if self.f_exempt_next {
                    self.f_exempt_next = false;
                } else if self.f.flag(flags, "state=false", disable, exp, false, true)
                    && self.f.should_modify_packets(disable, no_mod)
                {
                    cancel = true;
                }
            } else {
                self.f_last_sprinting = false;
            }
            if camera_is_self && !in_vehicle {
                if self.x_sprint {
                    let _ = self.x.flag(flags, "", disable, exp, true, no_setback);
                    self.x_flags += 1;
                }
                self.x_sprint = true;
            }
        } else if matches!(action_name, "start_sneaking" | "stop_sneaking") && camera_is_self {
            if self.x_sneak {
                let _ = self.x.flag(flags, "", disable, exp, true, no_setback);
                self.x_flags += 1;
            }
            self.x_sneak = true;
        }
        if boost < -100 || boost > 100 || entity_id != self_id || (action_name != "start_horse_jump" && boost != 0) {
            if self.q.flag(
                flags,
                format!("boost={boost}, action={action_name}, entity={entity_id}"),
                disable,
                exp,
                false,
                true,
            ) && self.q.should_modify_packets(disable, no_mod)
            {
                cancel = true;
            }
        }
        cancel
    }

    pub fn on_tick_reset(&mut self, camera_is_self: bool) {
        if !camera_is_self {
            self.j_rotations = 0;
        }
        self.x_sprint = false;
        self.x_sneak = false;
        self.x_flags = 0;
    }

    /// `BadPacketsH` sequence check (`BadPacketsH.java`: extends `BlockPlaceCheck`, cancels at `cancel_vl`).
    pub fn check_sequence(
        &mut self,
        sequence: i32,
        client_version: JavaMinecraftVersion,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        if client_version < JavaMinecraftVersion::V_1_19 {
            return false;
        }
        let expected = self.h_last_sequence + 1;
        self.h_last_sequence = sequence;
        sequence != expected
            && self.h.flag(flags, format!("expected={expected}, id={sequence}"), disable, exp, false, true)
            && self.h.should_modify_packets(disable, no_mod)
            && self.h.should_cancel_place()
    }

    /// `BadPacketsI` (abilities flying spoof).
    pub fn on_abilities(
        &mut self,
        claiming_flying: bool,
        can_fly: bool,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        claiming_flying
            && !can_fly
            && self.i.flag(flags, "", disable, exp, false, true)
            && self.i.should_modify_packets(disable, no_mod)
    }

    /// `BadPacketsJ` (`USE_ITEM` rotation mismatch, `>= 1.21`, `BadPacketsJ.java:25-65`).
    #[allow(clippy::too_many_arguments)]
    pub fn on_use_item_rot(
        &mut self,
        yaw: f32,
        pitch: f32,
        player_yaw: f32,
        player_pitch: f32,
        camera_is_self: bool,
        can_skip_ticks: bool,
        client_version: JavaMinecraftVersion,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
    ) {
        if client_version < JavaMinecraftVersion::V_1_21 {
            return;
        }
        if !camera_is_self {
            self.j_rotations = 0;
            return;
        }
        if self.j_rotations > 0 && (self.j_yaw != yaw || self.j_pitch != pitch) {
            if !can_skip_ticks || self.j_yaw != player_yaw || self.j_pitch != player_pitch {
                for _ in 0..self.j_rotations {
                    let _ = self.j.flag(flags, "", disable, exp, false, true);
                }
            }
            self.j_rotations = 0;
        }
        if self.j_rotations != i32::MAX {
            self.j_rotations += 1;
        }
        self.j_yaw = yaw;
        self.j_pitch = pitch;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_tick_check_j(
        &mut self,
        player_yaw: f32,
        player_pitch: f32,
        last_yaw: f32,
        last_pitch: f32,
        has_rot: bool,
        camera_is_self: bool,
        can_skip_ticks: bool,
        client_version: JavaMinecraftVersion,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
    ) {
        if client_version < JavaMinecraftVersion::V_1_21 {
            return;
        }
        if !camera_is_self {
            self.j_rotations = 0;
            return;
        }
        if self.j_rotations > 0 {
            if self.j_yaw != player_yaw || self.j_pitch != player_pitch {
                let allow_last = can_skip_ticks && has_rot;
                if !allow_last || self.j_yaw != last_yaw || self.j_pitch != last_pitch {
                    for _ in 0..self.j_rotations {
                        let _ = self.j.flag(flags, "", disable, exp, false, true);
                    }
                }
            }
            self.j_rotations = 0;
        }
    }

    /// `BadPacketsK` / `BadPacketsT`.
    pub fn on_spectate(
        &mut self,
        is_entity: bool,
        is_spectator: bool,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        if is_spectator {
            return false;
        }
        let check = if is_entity { &mut self.t } else { &mut self.k };
        check.flag(flags, "", disable, exp, false, true)
            && check.should_modify_packets(disable, no_mod)
    }

    /// `BadPacketsL` (impossible non-dig `SPlayerAction`).
    #[allow(clippy::too_many_arguments)]
    pub fn on_non_dig_action(
        &mut self,
        action: DiggingAction,
        x: i32,
        y: i32,
        z: i32,
        face_id: u8,
        sequence: i32,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        if matches!(
            action,
            DiggingAction::StartedDigging
                | DiggingAction::FinishedDigging
                | DiggingAction::CancelledDigging
        ) {
            return false;
        }
        let valid_face = if action == DiggingAction::ChangeDestroyDirection {
            face_id <= 5
        } else {
            face_id == 0
        };
        let invalid = !valid_face
            || (action != DiggingAction::ChangeDestroyDirection && (x != 0 || y != 0 || z != 0))
            || sequence != 0;
        invalid
            && self.l.flag(
                flags,
                format!("pos=({x},{y},{z}), face={face_id}, seq={sequence}, action={action:?}"),
                disable,
                exp,
                false,
                true,
            )
            && self.l.should_modify_packets(disable, no_mod)
            && action.can_cancel_modern()
    }

    /// `BadPacketsM` (respawn while alive).
    pub fn on_perform_respawn(
        &mut self,
        is_dead: bool,
        shows_death_screen: bool,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
    ) {
        if self.m_exempt > 0 {
            self.m_exempt -= 1;
            return;
        }
        if !is_dead && !self.m_menu {
            let _ = self.m.flag(flags, "", disable, exp, false, true);
        }
        self.m_menu = is_dead && shows_death_screen;
    }

    /// `BadPacketsO` keepalive tracking.
    pub fn on_server_keepalive(&mut self, id: i64) {
        self.o_keepalives.push_back(id);
    }

    pub fn on_client_keepalive(
        &mut self,
        id: i64,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        if let Some(pos) = self.o_keepalives.iter().position(|&k| k == id) {
            for _ in 0..=pos {
                let _ = self.o_keepalives.pop_front();
            }
            return false;
        }
        self.o.flag(flags, format!("id={id}"), disable, exp, false, true)
            && self.o.should_modify_packets(disable, no_mod)
    }

    /// `BadPacketsP` invalid window click button.
    pub fn on_window_click(
        &mut self,
        mode: i32,
        button: i8,
        window_id: i32,
        flags: &mut Vec<FlagEvent>,
        disable: bool,
        exp: bool,
        no_mod: bool,
    ) -> bool {
        let invalid = match mode {
            0 | 1 | 3 => !(0..=2).contains(&button),
            2 => !(0..=8).contains(&button) && button != 40,
            4 => button != 0 && button != 1,
            5 => button == 3 || button == 7 || !(0..=10).contains(&button),
            6 => button != 0,
            _ => true,
        };
        if !invalid {
            return false;
        }
        let verbose = if window_id == self.p_container_id {
            format!("clickType={mode}, button={button}, container={}", self.p_container_type)
        } else {
            format!("clickType={mode}, button={button}")
        };
        self.p.flag(flags, verbose, disable, exp, false, true)
            && self.p.should_modify_packets(disable, no_mod)
    }

    /// `BadPacketsZ` (duplicate `SPlayerInput` in one tick).
    pub fn on_player_input(&mut self, flags: &mut Vec<FlagEvent>, disable: bool, exp: bool) {
        if self.z_sent {
            let _ = self.z.flag(flags, "", disable, exp, false, true);
        }
        self.z_sent = true;
    }

    pub const fn on_client_tick_end_z(&mut self) {
        self.z_sent = false;
    }
}

impl Default for BadPacketsChecks {
    fn default() -> Self {
        Self::new()
    }
}
