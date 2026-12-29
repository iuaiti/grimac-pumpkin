//! All 5 timer checks: `Timer` (`TimerA`), `NegativeTimer`, `TickTimer`,
//! `TimerLimit`, and `VehicleTimer`.

use pumpkin_util::version::JavaMinecraftVersion;

use crate::config::GrimConfig;
use crate::latency::now_nanos;
use crate::punishment::{PunishmentManager, ServerStall};

use super::{CheckMeta, CheckState, FlagEvent};

const TICK_NANOS: i64 = 50_000_000;

#[derive(Debug)]
struct TimerCore {
    balance_ns: i64,
    known_player_clock_ns: i64,
    last_movement_player_clock_ns: i64,
    drift_ns: i64,
    has_movement_after_tx: bool,
}

impl TimerCore {
    fn new(drift_ms: f64, start_ahead: bool) -> Self {
        let now = now_nanos();
        let drift_ns = (drift_ms * 1.0E6) as i64;
        Self {
            balance_ns: if start_ahead { now + drift_ns } else { 0 },
            known_player_clock_ns: now - 60_000_000_000,
            last_movement_player_clock_ns: now - 60_000_000_000,
            drift_ns,
            has_movement_after_tx: false,
        }
    }

    fn on_tx(&mut self, player_clock_at_least: i64) {
        if self.has_movement_after_tx {
            self.known_player_clock_ns = self.last_movement_player_clock_ns;
            self.last_movement_player_clock_ns = player_clock_at_least;
            self.has_movement_after_tx = false;
        }
    }
}

#[derive(Debug)]
pub struct TimerChecks {
    pub timer_a: CheckState,
    a_core: TimerCore,

    pub negative_timer: CheckState,
    neg_core: TimerCore,

    pub tick_timer: CheckState,
    tick_received_end: bool,
    tick_flying_count: u32,

    pub timer_limit: CheckState,
    limit_core: TimerCore,
    limit_abuse_over_ping_ns: i64,

    pub vehicle_timer: CheckState,
    veh_core: TimerCore,
    veh_is_dummy: bool,
}

impl TimerChecks {
    #[must_use]
    pub fn new(cfg: &GrimConfig) -> Self {
        Self {
            timer_a: CheckState::new(
                CheckMeta {
                    name: "Timer",
                    config_name: "TimerA",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.timer.timer",
                    description: "The players game is running faster than normal",
                    default_decay: 0.05,
                    default_setback_vl: 10.0,
                    experimental: false,
                },
                -1,
            ),
            a_core: TimerCore::new(cfg.timer_a.drift_ms, false),
            negative_timer: CheckState::new(
                CheckMeta {
                    name: "NegativeTimer",
                    config_name: "NegativeTimer",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.timer.negative",
                    description: "Sent movement packets slower than the expected client tick rate",
                    default_decay: 0.05,
                    default_setback_vl: -1.0,
                    experimental: true,
                },
                -1,
            ),
            neg_core: TimerCore::new(cfg.negative_timer.drift_ms, true),
            tick_timer: CheckState::new(
                CheckMeta {
                    name: "TickTimer",
                    config_name: "TickTimer",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.timer.tick",
                    description: "Did not send client tick end packet",
                    default_decay: 0.05,
                    default_setback_vl: 1.0,
                    experimental: false,
                },
                -1,
            ),
            tick_received_end: true,
            tick_flying_count: 0,
            timer_limit: CheckState::new(
                CheckMeta {
                    name: "TimerLimit",
                    config_name: "TimerLimit",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.timer.limit",
                    description: "The player has sent too many packets after high latency",
                    default_decay: 0.05,
                    default_setback_vl: 10.0,
                    experimental: false,
                },
                -1,
            ),
            limit_core: TimerCore::new(cfg.timer_limit.drift_ms, false),
            limit_abuse_over_ping_ns: if cfg.timer_limit.ping_abuse_limit_threshold_ms == -1 {
                -1
            } else {
                cfg.timer_limit.ping_abuse_limit_threshold_ms * 1_000_000
            },
            vehicle_timer: CheckState::new(
                CheckMeta {
                    name: "VehicleTimer",
                    config_name: "VehicleTimer",
                    alt_name: "UNKNOWN",
                    stable_key: "grim.timer.vehicle",
                    description: "Sent vehicle movement packets faster than the expected client tick rate",
                    default_decay: 0.05,
                    default_setback_vl: 10.0,
                    experimental: false,
                },
                -1,
            ),
            veh_core: TimerCore::new(cfg.vehicle_timer.drift_ms, false),
            veh_is_dummy: false,
        }
    }

    pub fn reload(&mut self, cfg: &GrimConfig, punishments: &PunishmentManager) {
        self.timer_a.reload(cfg, punishments);
        self.a_core.drift_ns = (cfg.timer_a.drift_ms * 1.0E6) as i64;
        self.timer_a.setback_vl = cfg.timer_a.setback_vl;

        self.negative_timer.reload(cfg, punishments);
        self.neg_core.drift_ns = (cfg.negative_timer.drift_ms * 1.0E6) as i64;
        self.negative_timer.setback_vl = if cfg.negative_timer.setback_vl == -1.0 {
            f64::MAX
        } else {
            cfg.negative_timer.setback_vl
        };

        self.tick_timer.reload(cfg, punishments);

        self.timer_limit.reload(cfg, punishments);
        self.limit_core.drift_ns = (cfg.timer_limit.drift_ms * 1.0E6) as i64;
        self.timer_limit.setback_vl = cfg.timer_limit.setback_vl;
        self.limit_abuse_over_ping_ns = if cfg.timer_limit.ping_abuse_limit_threshold_ms == -1 {
            -1
        } else {
            cfg.timer_limit.ping_abuse_limit_threshold_ms * 1_000_000
        };

        self.vehicle_timer.reload(cfg, punishments);
        self.veh_core.drift_ns = (cfg.vehicle_timer.drift_ms * 1.0E6) as i64;
        self.vehicle_timer.setback_vl = cfg.vehicle_timer.setback_vl;
    }

    pub fn on_transaction(&mut self, player_clock_at_least: i64) {
        self.a_core.on_tx(player_clock_at_least);
        self.neg_core.on_tx(player_clock_at_least);
        self.limit_core.on_tx(player_clock_at_least);
        self.veh_core.on_tx(player_clock_at_least);
    }

    /// Re-anchor timer state after a teleport/setback or join/respawn so catch-up packets never false-flag.
    pub fn reset_for_teleport(&mut self) {
        let now = now_nanos();
        self.tick_received_end = true;
        self.tick_flying_count = 0;
        self.a_core.balance_ns = self.a_core.balance_ns.min(now - self.a_core.drift_ns);
        self.limit_core.balance_ns = self.limit_core.balance_ns.min(now - self.limit_core.drift_ns);
        self.veh_core.balance_ns = self.veh_core.balance_ns.min(now - self.veh_core.drift_ns);
        self.neg_core.balance_ns = now + self.neg_core.drift_ns;
    }

    /// Smoothly damp balance after a network lag spike burst.
    pub fn on_lag_spike_recover(&mut self) {
        let now = now_nanos();
        self.tick_received_end = true;
        self.tick_flying_count = 0;
        self.a_core.balance_ns = self.a_core.balance_ns.min(now - TICK_NANOS * 2);
        self.limit_core.balance_ns = self.limit_core.balance_ns.min(now - TICK_NANOS * 2);
        self.veh_core.balance_ns = self.veh_core.balance_ns.min(now - TICK_NANOS * 2);
    }

    /// Returns `(cancel_packet, trigger_non_sim_setback)`.
    /// Incorporates adaptive ping/jitter compensation, server-stall immunity, and clean-tick decay
    /// so both low-ping and high-ping players never suffer lag-burst rubberbanding.
    #[allow(clippy::too_many_arguments)]
    pub fn on_tick_packet(
        &mut self,
        is_flying: bool,
        is_tick_end: bool,
        is_standalone_tick_end: bool,
        is_vehicle_move: bool,
        last_was_teleport: bool,
        client_version: JavaMinecraftVersion,
        smoothed_ping_ms: i64,
        ping_jitter_ms: i64,
        high_ping_threshold_ms: i64,
        max_ping_comp_ms: i64,
        in_grace_or_spike: bool,
        server_stall: &ServerStall,
        flags: &mut Vec<FlagEvent>,
        disable_grim: bool,
        exp_enabled: bool,
        global_no_setback: bool,
        global_no_modify: bool,
    ) -> (bool, bool) {
        let now = now_nanos();
        let mut cancel = false;
        let mut setback = false;

        // Extra drift allowance for high ping & network jitter (capped by config).
        let extra_drift_ms = if smoothed_ping_ms > high_ping_threshold_ms || ping_jitter_ms > 35 {
            let needed = smoothed_ping_ms
                .saturating_sub(high_ping_threshold_ms / 2)
                .max(0)
                .saturating_add(ping_jitter_ms.max(0).saturating_mul(2));
            needed.min(max_ping_comp_ms.max(0))
        } else {
            (ping_jitter_ms.max(0).saturating_mul(2)).min(80)
        };
        let extra_drift_ns = extra_drift_ms.saturating_mul(1_000_000);
        let stalled = server_stall.has_stalled_since(now - 2_000_000_000);

        // TickTimer (`supportsEndTick()` -> `>= 1.21.2`, verbatim `TickTimer.java`)
        if client_version >= JavaMinecraftVersion::V_1_21_2 {
            if is_flying && !last_was_teleport {
                if !self.tick_received_end
                    && !in_grace_or_spike
                    && !stalled
                    && self.tick_timer.flag(
                        flags,
                        format!("type=flying, packets={}", self.tick_flying_count),
                        disable_grim,
                        exp_enabled,
                        true,
                        global_no_setback,
                    )
                    && self.tick_timer.should_setback(global_no_setback)
                {
                    setback = true;
                }
                self.tick_received_end = false;
                self.tick_flying_count += 1;
            } else if is_tick_end {
                self.tick_received_end = true;
                if self.tick_flying_count > 1
                    && !in_grace_or_spike
                    && !stalled
                    && self.tick_timer.flag(
                        flags,
                        format!("type=end, packets={}", self.tick_flying_count),
                        disable_grim,
                        exp_enabled,
                        true,
                        global_no_setback,
                    )
                    && self.tick_timer.should_setback(global_no_setback)
                {
                    setback = true;
                }
                self.tick_flying_count = 0;
            }
        }

        // VehicleTimer (`VehicleTimer.java` / `Timer.java`: cancel on `shouldModifyPackets`, setback on `shouldSetback`, no `reward()`)
        if is_vehicle_move && !last_was_teleport {
            self.veh_is_dummy = false;
            self.veh_core.has_movement_after_tx = true;
            self.veh_core.balance_ns += TICK_NANOS;
            let veh_drift = self.veh_core.drift_ns.saturating_add(extra_drift_ns);
            if self.veh_core.balance_ns > now + extra_drift_ns {
                if !in_grace_or_spike && !stalled
                    && self.vehicle_timer.flag(flags, "", disable_grim, exp_enabled, false, global_no_setback)
                {
                    if self.vehicle_timer.should_modify_packets(disable_grim, global_no_modify) {
                        cancel = true;
                    }
                    if self.vehicle_timer.should_setback(global_no_setback) {
                        setback = true;
                    }
                }
                self.veh_core.balance_ns -= TICK_NANOS;
            }
            self.veh_core.balance_ns = self
                .veh_core
                .balance_ns
                .max(self.veh_core.last_movement_player_clock_ns - veh_drift);
        }

        let count_for_timer =
            (is_flying && !last_was_teleport) || (is_tick_end && is_standalone_tick_end && !last_was_teleport);
        if !count_for_timer {
            return (cancel, setback);
        }

        // TimerA (`Timer.java`: cancel on `shouldModifyPackets`, setback on `shouldSetback`, no `reward()`)
        self.a_core.has_movement_after_tx = true;
        self.a_core.balance_ns += TICK_NANOS;
        let a_drift = self.a_core.drift_ns.saturating_add(extra_drift_ns);
        if self.a_core.balance_ns > now + extra_drift_ns {
            if !in_grace_or_spike && !stalled
                && self.timer_a.flag(flags, format!("ping={smoothed_ping_ms}ms"), disable_grim, exp_enabled, false, global_no_setback)
            {
                if self.timer_a.should_modify_packets(disable_grim, global_no_modify) {
                    cancel = true;
                }
                if self.timer_a.should_setback(global_no_setback) {
                    setback = true;
                }
            }
            self.a_core.balance_ns -= TICK_NANOS;
        }
        self.a_core.balance_ns = self
            .a_core
            .balance_ns
            .max(self.a_core.last_movement_player_clock_ns - a_drift);

        // TimerLimit (`TimerLimit.java`: no `reward()`)
        self.limit_core.has_movement_after_tx = true;
        self.limit_core.balance_ns += TICK_NANOS;
        let limit_drift = self.limit_core.drift_ns.saturating_add(extra_drift_ns);
        if self.limit_core.balance_ns > now + extra_drift_ns {
            if !cancel
                && !in_grace_or_spike
                && !stalled
                && self.timer_limit.flag(flags, format!("ping={smoothed_ping_ms}ms"), disable_grim, exp_enabled, false, global_no_setback)
                && self.timer_limit.should_setback(global_no_setback)
            {
                setback = true;
            }
            self.limit_core.balance_ns -= TICK_NANOS;
        }
        let mut limit_clock = self.limit_core.last_movement_player_clock_ns;
        let abuse_limit = if self.limit_abuse_over_ping_ns == -1 {
            -1
        } else {
            self.limit_abuse_over_ping_ns.saturating_add(extra_drift_ns)
        };
        if abuse_limit != -1
            && now - limit_clock > abuse_limit
            && !server_stall.has_stalled_since(limit_clock)
        {
            limit_clock = now - abuse_limit;
        }
        self.limit_core.balance_ns = self
            .limit_core
            .balance_ns
            .max(limit_clock - limit_drift);

        // NegativeTimer balance tick (check happens in on_prediction_complete)
        self.neg_core.has_movement_after_tx = true;
        self.neg_core.balance_ns += TICK_NANOS;

        (cancel, setback)
    }

    pub fn on_prediction_complete(
        &mut self,
        checked: bool,
        last_pt3_within_2: bool,
        flags: &mut Vec<FlagEvent>,
        disable_grim: bool,
        exp_enabled: bool,
        global_no_setback: bool,
    ) {
        let now = now_nanos();
        if last_pt3_within_2 || !checked {
            self.neg_core.balance_ns = now + self.neg_core.drift_ns;
        }
        if self.neg_core.balance_ns < self.neg_core.last_movement_player_clock_ns - self.neg_core.drift_ns {
            let lost_ms = (now - self.neg_core.balance_ns) / 1_000_000;
            let _ = self.negative_timer.flag(
                flags,
                format!("-{lost_ms}ms"),
                disable_grim,
                exp_enabled,
                true,
                global_no_setback,
            );
            self.neg_core.balance_ns += TICK_NANOS;
        }
    }
}
