//! **UAC** — Pure-Rust simulation anticheat (fork of GrimAC) for **[Calcite](https://calcitemc.com/)**,
//! aligned with **[Refract](https://github.com/TrygveDev/refract)** for Minecraft Java `1.21.4`..=`26.4.1`.
//!
//! - Targets Calcite's flat `calcite_v1` ABI (`plugin.wasm` via `wasm32-unknown-unknown`, AND
//!   native `.so`/`.dll`/`.dylib` via `calcite_v1_bind` from the same Rust source).
//! - Wire packets intercepted on Calcite are always protocol `779` (`26.4.1`) because Refract
//!   translates inbound frames before UAC and outbound frames after UAC (`ViaOrder::HostTranslated`),
//!   while physics simulation runs at the player's real client version (`1.21.4`..=`26.4.1`).
//! - **Strict version gate**: Clients joining on legacy versions older than `1.21.4` (protocol
//!   `< 769`, such as `1.8`..=`1.21.3` allowed through by Refract) or unknown future protocols
//!   (`> 779`) are **automatically kicked immediately by UAC**.

pub mod calcite_abi;
pub mod commands;
pub mod nbt;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

use grimac_core::config::GrimConfig;
use grimac_core::datastore::ViolationStore;
use grimac_core::flag_config::FlagConfig;
use grimac_core::latency;
use grimac_core::math::Vec3d;
use grimac_core::packets;
use grimac_core::protocol_compat::{self, MAX_SUPPORTED_PROTOCOL, MIN_SUPPORTED_PROTOCOL};
use grimac_core::{GrimRuntime, SideEffect};
use pumpkin_data::packet::serverbound;
use pumpkin_util::GameMode;
use pumpkin_util::version::JavaMinecraftVersion;
use uuid::Uuid;

use crate::calcite_abi::{
    CALL_KIND_COMMAND, CALL_KIND_EVENT, CALL_KIND_PACKET, CAP_DATA_FOLDER, CAP_RAW_PACKETS,
    CURRENT_CONNECTION, CalciteLocation, DIRECTION_CLIENTBOUND, DIRECTION_SERVERBOUND,
    EVENT_HOT_RESTART_ADOPT, EVENT_PLAYER_JOIN, EVENT_PLAYER_LOGIN, EVENT_PLAYER_QUIT,
    EVENT_PRE_AUTH, EVENT_TICK_START, FEATURE_RAW_PACKETS, HostCtx, PLUGIN_ABI_VERSION,
    PRIORITY_EARLY, PRIORITY_NORMAL, PRIORITY_OBSERVE, PROTOCOL_STATE_PLAY, SCOPE_NET,
    STATUS_INTERNAL, STATUS_OK,
};
use crate::commands::SubKind;
use crate::nbt::decode_tag;

pub(crate) const CONFIG_FILE: &str = "config.toml";
pub(crate) const FLAGS_FILE: &str = "flags.toml";
const VIOLATIONS_FILE: &str = "violations.jsonl";
const OFFENDERS_FILE: &str = "offenders.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PacketDirection {
    Inbound,
    Outbound,
}

#[derive(Debug, Clone, Copy)]
struct PacketSub {
    direction: PacketDirection,
    packet_id: i32,
    observe_only: bool,
}

pub(crate) struct UacState {
    pub rt: GrimRuntime,
    pub has_data_folder: bool,
    pub packet_subs: HashMap<u64, PacketSub>,
    pub event_subs: HashMap<u64, u32>,
    pub cmd_subs: HashMap<u64, SubKind>,
    pub pending_server_effects: Vec<SideEffect>,
    pub player_protocols: HashMap<Uuid, i32>,
    pub player_handles: HashMap<u64, (Uuid, i32)>,
    pub spectate_worlds: HashMap<Uuid, CalciteLocation>,
}

static STATE: LazyLock<Mutex<Option<UacState>>> = LazyLock::new(|| Mutex::new(None));

thread_local! {
    /// Per-thread reusable packet read buffer avoiding heap alloc/zero-fill per packet.
    static PACKET_SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn with_state<R>(f: impl FnOnce(&mut UacState) -> R) -> Option<R> {
    let mut guard = STATE.lock().ok()?;
    let state = guard.as_mut()?;
    Some(f(state))
}

/// Format the kick message shown to clients whose protocol is outside `1.21.4`..=`26.4.1`.
#[must_use]
pub fn unsupported_version_kick_message(protocol: i32) -> String {
    let label = protocol_compat::describe_protocol(protocol);
    format!(
        "[UAC] Unsupported Minecraft client version ({label}, protocol {protocol}). UAC only supports Minecraft 1.21.4 - 26.4.1 (protocols {MIN_SUPPORTED_PROTOCOL}-{MAX_SUPPORTED_PROTOCOL}); older versions allowed by Refract are not supported yet."
    )
}

/// Validate a client protocol number reported by Calcite `connection_info`.
///
/// - `0` (unset/synthetic) defaults to native `26.4.1`.
/// - `769..=779` (`1.21.4`..=`26.4.1`) maps to the exact [`JavaMinecraftVersion`].
/// - Any protocol `< 769` (e.g. `1.8`..=`1.21.3` via Refract) or `> 779` is rejected with a
///   user-facing kick reason so UAC kicks the client immediately.
pub fn validate_client_protocol(protocol: i32) -> Result<JavaMinecraftVersion, String> {
    if protocol == 0 {
        return Ok(JavaMinecraftVersion::V_26_4_1);
    }
    protocol_compat::protocol_version_to_java_version(protocol)
        .ok_or_else(|| unsupported_version_kick_message(protocol))
}

/// Refresh `grimac-core`'s host clock from Calcite's `server_now_millis` so both native and
/// `wasm32-unknown-unknown` builds share accurate millisecond & monotonic nanosecond timestamps.
fn sync_clock(ctx: HostCtx) {
    if let Ok(ms) = ctx.server_now_millis()
        && ms > 0
    {
        latency::set_host_clock_millis(ms as u64);
    }
}

/// Flush any queued violation records / offender updates to Calcite's `data_folder`.
pub(crate) fn flush_datastore(ctx: HostCtx) {
    let Some((has_df, lines, offenders)) = with_state(|s| {
        if !s.has_data_folder {
            return (false, Vec::new(), None);
        }
        (
            true,
            s.rt.datastore.drain_pending_jsonl(),
            s.rt.datastore.take_dirty_offenders_json(),
        )
    }) else {
        return;
    };
    if !has_df {
        return;
    }
    if !lines.is_empty() {
        let mut buf = String::new();
        for line in lines {
            buf.push_str(&line);
            buf.push('\n');
        }
        let _ = ctx.data_folder_append(VIOLATIONS_FILE, buf.as_bytes());
    }
    if let Some(json) = offenders {
        let _ = ctx.data_folder_write(OFFENDERS_FILE, json.as_bytes());
    }
}

/// Load or create `config.toml`, `flags.toml`, `violations.jsonl`, and `offenders.json`
/// through Calcite's `data_folder` API (works identically on WASM and native).
fn load_runtime_from_data_folder(ctx: HostCtx, has_data_folder: bool) -> GrimRuntime {
    let cfg = if has_data_folder {
        match ctx.data_folder_read(CONFIG_FILE) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                match GrimConfig::from_toml_str(&text) {
                    Ok(c) => c,
                    Err(e) => {
                        ctx.log_warn(&format!(
                            "[UAC] Failed to parse plugins/uac/{CONFIG_FILE} ({e}); using defaults"
                        ));
                        let mut c = GrimConfig::default();
                        c.normalize();
                        c
                    }
                }
            }
            Err(_) => {
                let mut c = GrimConfig::default();
                c.normalize();
                if let Ok(serialized) = c.to_toml_string() {
                    let _ = ctx.data_folder_write(CONFIG_FILE, serialized.as_bytes());
                }
                c
            }
        }
    } else {
        let mut c = GrimConfig::default();
        c.normalize();
        c
    };

    let flag_cfg = if has_data_folder {
        match ctx.data_folder_read(FLAGS_FILE) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                match FlagConfig::from_toml_str(&text) {
                    Ok(fc) => fc,
                    Err(e) => {
                        ctx.log_warn(&format!(
                            "[UAC] Failed to parse plugins/uac/{FLAGS_FILE} ({e}); using defaults"
                        ));
                        let mut fc = FlagConfig::default();
                        fc.normalize();
                        fc
                    }
                }
            }
            Err(_) => {
                let mut fc = FlagConfig::default();
                fc.normalize();
                let _ = ctx.data_folder_write(
                    FLAGS_FILE,
                    FlagConfig::default_template_toml().as_bytes(),
                );
                fc
            }
        }
    } else {
        let mut fc = FlagConfig::default();
        fc.normalize();
        fc
    };

    let violations_text = if has_data_folder {
        ctx.data_folder_read(VIOLATIONS_FILE)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    } else {
        None
    };
    let offenders_text = if has_data_folder {
        ctx.data_folder_read(OFFENDERS_FILE)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    } else {
        None
    };

    let datastore = ViolationStore::from_host_files(
        PathBuf::from("plugins/uac/violations.jsonl"),
        violations_text.as_deref(),
        offenders_text.as_deref(),
    );

    GrimRuntime::with_store(
        PathBuf::from("plugins/uac/config.toml"),
        PathBuf::from("plugins/uac/flags.toml"),
        cfg,
        flag_cfg,
        datastore,
    )
}

/// Apply [`SideEffect`]s in `SCOPE_NET` (immediate raw packets, kicks, console logs) while
/// deferring `SCOPE_SERVER`-only effects (chat alerts, bans, console commands) to `tick_start`.
fn apply_effects_in_net(ctx: HostCtx, active_uuid: Uuid, effects: Vec<SideEffect>) {
    let mut deferred = Vec::new();
    for effect in effects {
        match effect {
            SideEffect::SendRawPacket {
                uuid,
                packet_id,
                payload,
            } => {
                if uuid == active_uuid {
                    // Calcite routes `packet_send` through Refract automatically when translating.
                    let _ = ctx.packet_send(
                        CURRENT_CONNECTION,
                        PROTOCOL_STATE_PLAY,
                        packet_id as u32,
                        &payload,
                    );
                } else {
                    deferred.push(SideEffect::SendRawPacket {
                        uuid,
                        packet_id,
                        payload,
                    });
                }
            }
            SideEffect::Kick { uuid, reason } => {
                if uuid == active_uuid {
                    if ctx.connection_disconnect_text(CURRENT_CONNECTION, &reason).is_err()
                        && let Ok(player) = ctx.connection_player(CURRENT_CONNECTION)
                    {
                        let _ = ctx.player_kick_text(player, &reason);
                    }
                } else {
                    deferred.push(SideEffect::Kick { uuid, reason });
                }
            }
            SideEffect::BroadcastAlert {
                targets,
                log_console,
                message,
            } => {
                if log_console {
                    ctx.log_info(&message);
                }
                if !targets.is_empty() {
                    deferred.push(SideEffect::BroadcastAlert {
                        targets,
                        log_console: false,
                        message,
                    });
                }
            }
            SideEffect::BroadcastVerbose {
                targets,
                log_console,
                message,
            } => {
                if log_console {
                    ctx.log_info(&message);
                }
                if !targets.is_empty() {
                    deferred.push(SideEffect::BroadcastVerbose {
                        targets,
                        log_console: false,
                        message,
                    });
                }
            }
            SideEffect::BroadcastBrand {
                targets,
                log_console,
                message,
            } => {
                if log_console {
                    ctx.log_info(&message);
                }
                if !targets.is_empty() {
                    deferred.push(SideEffect::BroadcastBrand {
                        targets,
                        log_console: false,
                        message,
                    });
                }
            }
            other @ (SideEffect::WarnPlayer { .. }
            | SideEffect::Ban { .. }
            | SideEffect::PunishmentCommand { .. }) => {
                deferred.push(other);
            }
        }
    }
    if !deferred.is_empty() {
        let _ = with_state(|s| s.pending_server_effects.extend(deferred));
    }
}

/// Check whether an online player currently holds OP (>= level 2) AND the given `uac.*` permission.
pub(crate) fn is_staff_op(ctx: HostCtx, uuid: Uuid, player: u64, perm: &str) -> bool {
    ctx.player_op_level(uuid) >= 2 && ctx.permission_check(player, perm)
}

/// Deliver a staff alert/verbose/brand message only to online players who still have OP (>= 2)
/// and `perm`; immediately revoke subscriptions for any deopped or non-OP player.
pub(crate) fn deliver_staff_broadcast(
    ctx: HostCtx,
    targets: Vec<Uuid>,
    log_console: bool,
    message: &str,
    perm: &str,
) {
    if log_console {
        ctx.log_info(message);
    }
    let mut revoked = Vec::new();
    for uuid in targets {
        if let Ok(player) = ctx.player_by_uuid(uuid)
            && ctx.player_online(player)
        {
            if is_staff_op(ctx, uuid, player, perm) {
                let _ = ctx.player_send_text(player, message, false);
            } else {
                revoked.push(uuid);
            }
        }
    }
    if !revoked.is_empty() {
        let _ = with_state(|s| {
            for uuid in revoked {
                s.rt.alerts.revoke_all(uuid);
                s.rt.known_ops.remove(&uuid);
            }
        });
    }
}

/// Apply [`SideEffect`]s in `SCOPE_SERVER` / `SCOPE_GLOBAL` (full access to players, bans,
/// console commands, and queued raw packets).
fn apply_effects_in_server(ctx: HostCtx, effects: Vec<SideEffect>) {
    for effect in effects {
        match effect {
            SideEffect::SendRawPacket {
                uuid,
                packet_id,
                payload,
            } => {
                if let Ok(player) = ctx.player_by_uuid(uuid)
                    && ctx.player_online(player)
                    && let Ok(conn) = ctx.player_connection(player)
                {
                    let _ = ctx.packet_send(conn, PROTOCOL_STATE_PLAY, packet_id as u32, &payload);
                }
            }
            SideEffect::WarnPlayer { uuid, message } => {
                if let Ok(player) = ctx.player_by_uuid(uuid)
                    && ctx.player_online(player)
                {
                    let _ = ctx.player_send_text(player, &message, false);
                }
            }
            SideEffect::Kick { uuid, reason } => {
                if let Ok(player) = ctx.player_by_uuid(uuid)
                    && ctx.player_online(player)
                {
                    let _ = ctx.player_kick_text(player, &reason);
                }
            }
            SideEffect::Ban { uuid, name, reason } => {
                if let Err(code) = ctx.player_ban_create(uuid, &name, 0, &reason) {
                    ctx.log_warn(&format!(
                        "[UAC] player_ban_create failed for {name} (status={code}); falling back to console ban"
                    ));
                    let _ = ctx.command_run_console(&format!("ban {name} {reason}"));
                }
            }
            SideEffect::BroadcastAlert {
                targets,
                log_console,
                message,
            } => {
                deliver_staff_broadcast(ctx, targets, log_console, &message, "uac.alerts");
            }
            SideEffect::BroadcastVerbose {
                targets,
                log_console,
                message,
            } => {
                deliver_staff_broadcast(ctx, targets, log_console, &message, "uac.verbose");
            }
            SideEffect::BroadcastBrand {
                targets,
                log_console,
                message,
            } => {
                deliver_staff_broadcast(ctx, targets, log_console, &message, "uac.brand");
            }
            SideEffect::PunishmentCommand {
                player_name,
                command,
            } => {
                let trimmed = command.trim().trim_start_matches('/');
                if !trimmed.is_empty() {
                    ctx.log_info(&format!(
                        "[UAC] Executing punishment command for {player_name}: /{trimmed}"
                    ));
                    let _ = ctx.command_run_console(trimmed);
                }
            }
        }
    }
}

/// Read client protocol for `connection` and enforce UAC's `1.21.4`..=`26.4.1` policy on
/// `EVENT_PRE_AUTH` / `EVENT_PLAYER_LOGIN` (cancelling the event with an explicit kick message).
fn handle_login_gate(ctx: HostCtx, event_name: &str, raw_input: &[u8]) {
    let tag = decode_tag(raw_input);
    let conn = tag
        .as_ref()
        .and_then(|t| t.get_u64_handle("connection"))
        .filter(|&h| h != 0)
        .unwrap_or(CURRENT_CONNECTION);
    let info = match ctx.connection_info(conn) {
        Ok(i) => i,
        Err(_) => match ctx.connection_info(CURRENT_CONNECTION) {
            Ok(i) => i,
            Err(_) => return,
        },
    };

    if let Err(reason) = validate_client_protocol(info.protocol) {
        let who = tag
            .as_ref()
            .and_then(|t| t.get_str("name"))
            .map(str::to_owned)
            .or_else(|| {
                tag.as_ref()
                    .and_then(|t| t.get_u64_handle("player"))
                    .and_then(|p| ctx.player_name(p).ok())
            })
            .unwrap_or_else(|| info.peer_ip.clone());
        ctx.log_warn(&format!(
            "[UAC] Auto-kicking unsupported client '{who}' at {event_name} (protocol={}, version={})",
            info.protocol,
            protocol_compat::describe_protocol(info.protocol)
        ));
        let reason_nbt = ctx.plain_text_component(&reason);
        let _ = ctx.event_set_field("reason", &reason_nbt);
        let _ = ctx.event_cancel(true);
        return;
    }

    // Cache validated protocol for `player_login` (where `player` handle is already available).
    if let Some(player) = tag.as_ref().and_then(|t| t.get_u64_handle("player"))
        && let Ok(uuid) = ctx.player_uuid(player)
    {
        let _ = with_state(|s| {
            s.player_protocols.insert(uuid, info.protocol);
        });
    }
}

/// Handle `EVENT_PLAYER_JOIN` and `EVENT_HOT_RESTART_ADOPT` (runs in `SCOPE_SERVER`).
fn handle_player_join(ctx: HostCtx, raw_input: &[u8]) {
    let Some(tag) = decode_tag(raw_input) else {
        return;
    };
    let Some(player) = tag.get_u64_handle("player") else {
        return;
    };
    let Ok(uuid) = ctx.player_uuid(player) else {
        return;
    };
    let name = ctx
        .player_name(player)
        .unwrap_or_else(|_| uuid.to_string());

    // Defense-in-depth protocol verification in case a connection bypassed `pre_auth`/`player_login`.
    let protocol = ctx
        .player_connection(player)
        .ok()
        .and_then(|c| ctx.connection_info(c).ok())
        .map(|i| i.protocol)
        .or_else(|| with_state(|s| s.player_protocols.get(&uuid).copied()).flatten())
        .unwrap_or(MAX_SUPPORTED_PROTOCOL);

    let core_ver = match validate_client_protocol(protocol) {
        Ok(ver) => ver,
        Err(reason) => {
            ctx.log_warn(&format!(
                "[UAC] Auto-kicking unsupported player '{name}' at join (protocol={protocol})"
            ));
            let _ = ctx.player_kick_text(player, &reason);
            return;
        }
    };

    let loc = ctx.player_location(player).unwrap_or_default();
    let gm = ctx.player_game_mode(player).unwrap_or(GameMode::Survival);
    let entity_id = ctx
        .player_entity(player)
        .ok()
        .map_or(0_i32, |h| (h & 0xFFFF_FFFF) as i32);
    let is_op = ctx.player_op_level(uuid) >= 2;

    let Some(effects) = with_state(|s| {
        s.player_protocols.insert(uuid, protocol);
        s.player_handles.insert(player, (uuid, protocol));
        s.rt.on_join_host_translated(
            uuid,
            name,
            entity_id,
            gm,
            Vec3d::new(loc.x, loc.y, loc.z),
            is_op,
            core_ver,
        )
    }) else {
        return;
    };
    apply_effects_in_server(ctx, effects);
}

/// Handle `EVENT_PLAYER_QUIT` (runs in `SCOPE_SERVER`).
fn handle_player_quit(ctx: HostCtx, raw_input: &[u8]) {
    let Some(tag) = decode_tag(raw_input) else {
        return;
    };
    let Some(player) = tag.get_u64_handle("player") else {
        return;
    };
    let Ok(uuid) = ctx.player_uuid(player) else {
        return;
    };
    let _ = with_state(|s| {
        s.rt.on_leave(uuid);
        s.player_protocols.remove(&uuid);
        s.player_handles.remove(&player);
        s.player_handles.retain(|_, (u, _)| *u != uuid);
        s.spectate_worlds.remove(&uuid);
    });
}

/// Handle `EVENT_TICK_START` (runs in `SCOPE_SERVER` via `whole_world`).
fn handle_tick_start(ctx: HostCtx, raw_input: &[u8]) {
    let tick = decode_tag(raw_input)
        .and_then(|t| t.get_i64("tick"))
        .or_else(|| ctx.server_tick().ok())
        .unwrap_or(0) as i32;

    let Some(mut effects) = with_state(|s| {
        let mut fx = std::mem::take(&mut s.pending_server_effects);
        fx.extend(s.rt.on_tick_start(tick));
        fx
    }) else {
        return;
    };

    // Sync OP status every second (20 ticks) so `/op` & `/deop` reflect immediately.
    if tick % 20 == 0
        && let Ok(online) = ctx.server_players()
    {
        let op_states: Vec<(Uuid, bool)> = online
            .iter()
            .map(|info| {
                let uid = info.uuid();
                (uid, ctx.player_op_level(uid) >= 2)
            })
            .collect();
        if let Some(op_fx) = with_state(|s| {
            let mut out = Vec::new();
            for (uid, is_op) in op_states {
                out.extend(s.rt.sync_op_status(uid, is_op));
            }
            out
        }) {
            effects.extend(op_fx);
        }
    }

    if !effects.is_empty() {
        apply_effects_in_server(ctx, effects);
    }
    flush_datastore(ctx);
}

enum PacketOutcome {
    Inbound {
        cancelled: bool,
        effects: Vec<SideEffect>,
    },
    Outbound {
        extras: Vec<(i32, Vec<u8>)>,
    },
    None,
}

/// Handle `CALL_KIND_PACKET` (runs in `SCOPE_NET` with wire protocol `779` / `26.4.1`).
fn handle_packet(ctx: HostCtx, sub_handle: u64, input_len: usize) {
    let Ok(player) = ctx.connection_player(CURRENT_CONNECTION) else {
        return;
    };

    // Fast lookup of (sub, cached (uuid, protocol)) under a single lock.
    let lookup = with_state(|s| {
        let sub = s.packet_subs.get(&sub_handle).copied()?;
        let cached = s.player_handles.get(&player).copied();
        Some((sub, cached))
    })
    .flatten();
    let Some((sub, cached)) = lookup else {
        return;
    };

    let (uuid, protocol) = if let Some(pair) = cached {
        pair
    } else {
        let Ok(uuid) = ctx.player_uuid(player) else {
            return;
        };
        let cached_proto = with_state(|s| s.player_protocols.get(&uuid).copied()).flatten();
        let protocol = match cached_proto {
            Some(p) => p,
            None => match ctx.connection_info(CURRENT_CONNECTION) {
                Ok(info) => info.protocol,
                Err(_) => MAX_SUPPORTED_PROTOCOL,
            },
        };
        let _ = with_state(|s| {
            s.player_protocols.insert(uuid, protocol);
            s.player_handles.insert(player, (uuid, protocol));
        });
        (uuid, protocol)
    };

    let core_ver = match validate_client_protocol(protocol) {
        Ok(v) => v,
        Err(reason) => {
            ctx.log_warn(&format!(
                "[UAC] Disconnecting unsupported client during play (uuid={uuid}, protocol={protocol})"
            ));
            let _ = ctx.connection_disconnect_text(CURRENT_CONNECTION, &reason);
            return;
        }
    };

    let outcome = PACKET_SCRATCH.with(|cell| {
        let Ok(mut scratch) = cell.try_borrow_mut() else {
            return PacketOutcome::None;
        };
        if ctx.packet_read_into(&mut scratch, input_len).is_err() {
            return PacketOutcome::None;
        }
        let payload = scratch.as_slice();
        let name_for_fallback = || {
            ctx.player_name(player)
                .unwrap_or_else(|_| uuid.to_string())
        };

        let res = match sub.direction {
            PacketDirection::Inbound => with_state(|s| {
                if !s.rt.players.contains_key(&uuid) {
                    s.rt.ensure_player_host_translated(
                        uuid,
                        name_for_fallback(),
                        0,
                        GameMode::Survival,
                        Vec3d::ZERO,
                        false,
                        core_ver,
                    );
                }
                let r = packets::handle_inbound_for_version(
                    &mut s.rt,
                    uuid,
                    sub.packet_id,
                    payload,
                    core_ver,
                );
                PacketOutcome::Inbound {
                    cancelled: r.cancelled,
                    effects: r.effects,
                }
            })
            .unwrap_or(PacketOutcome::None),
            PacketDirection::Outbound => with_state(|s| {
                if !s.rt.players.contains_key(&uuid) {
                    s.rt.ensure_player_host_translated(
                        uuid,
                        name_for_fallback(),
                        0,
                        GameMode::Survival,
                        Vec3d::ZERO,
                        false,
                        core_ver,
                    );
                }
                let extras = packets::handle_outbound_for_version(
                    &mut s.rt,
                    uuid,
                    sub.packet_id,
                    payload,
                    core_ver,
                    true,
                );
                PacketOutcome::Outbound { extras }
            })
            .unwrap_or(PacketOutcome::None),
        };

        if scratch.capacity() > 262_144 {
            scratch.clear();
            scratch.shrink_to(262_144);
        }
        res
    });

    match outcome {
        PacketOutcome::Inbound { cancelled, effects } => {
            if cancelled && !sub.observe_only {
                let _ = ctx.packet_cancel();
            }
            if !effects.is_empty() {
                apply_effects_in_net(ctx, uuid, effects);
            }
        }
        PacketOutcome::Outbound { extras } => {
            for (extra_pid, extra_payload) in extras {
                let _ = ctx.packet_send(
                    CURRENT_CONNECTION,
                    PROTOCOL_STATE_PLAY,
                    extra_pid as u32,
                    &extra_payload,
                );
            }
        }
        PacketOutcome::None => {}
    }
}

fn is_observe_only_serverbound(packet_id: i32) -> bool {
    packet_id == serverbound::play::PONG.0
        || packet_id == serverbound::play::KEEP_ALIVE.0
        || packet_id == serverbound::play::PING_REQUEST.0
}

fn on_load_impl(ctx: HostCtx) -> i32 {
    sync_clock(ctx);

    let has_raw_feat = ctx.has_feature(FEATURE_RAW_PACKETS);
    let has_raw_cap = ctx.has_capability(CAP_RAW_PACKETS);
    if !has_raw_feat || !has_raw_cap {
        ctx.log_error(&format!(
            "[UAC] Missing `raw_packets` (has_feature={has_raw_feat}, has_capability={has_raw_cap}). Drop the packed `uac.calcite` bundle into `plugins/` (or place `<name>.toml` beside a loose `<name>.wasm`/`.so`), ensure `protocol = [779]`, and grant `raw_packets` in `plugins/capabilities.toml` if `require-trusted-plugins=true`.",
        ));
        return crate::calcite_abi::STATUS_MISSING_CAPABILITY;
    }

    let has_data_folder = ctx.has_capability(CAP_DATA_FOLDER);
    let rt = load_runtime_from_data_folder(ctx, has_data_folder);

    // Subscribe to lifecycle events.
    let mut event_subs = HashMap::new();
    let event_specs: &[(u32, u32, &str)] = &[
        (EVENT_PRE_AUTH, PRIORITY_EARLY, "pre_auth"),
        (EVENT_PLAYER_LOGIN, PRIORITY_EARLY, "player_login"),
        (EVENT_PLAYER_JOIN, PRIORITY_EARLY, "player_join"),
        (EVENT_HOT_RESTART_ADOPT, PRIORITY_EARLY, "hot_restart_adopt"),
        (EVENT_PLAYER_QUIT, PRIORITY_NORMAL, "player_quit"),
        (EVENT_TICK_START, PRIORITY_NORMAL, "tick_start"),
    ];
    for &(ev_id, prio, name) in event_specs {
        match ctx.event_subscribe(ev_id, prio) {
            Ok(handle) => {
                event_subs.insert(handle, ev_id);
            }
            Err(code) => {
                ctx.log_error(&format!(
                    "[UAC] Failed to subscribe to event `{name}` (status={code}: {})",
                    ctx.last_error()
                ));
                return code;
            }
        }
    }

    // Intercept watched Play packets (protocol 779 / 26.4.1; Refract translates before/after us).
    let mut packet_subs = HashMap::new();
    for &pid in packets::WATCHED_INBOUND_PLAY_PACKETS {
        let observe_only = is_observe_only_serverbound(pid);
        let prio = if observe_only {
            PRIORITY_OBSERVE
        } else {
            PRIORITY_NORMAL
        };
        match ctx.packet_intercept(PROTOCOL_STATE_PLAY, DIRECTION_SERVERBOUND, pid as u32, prio) {
            Ok(handle) => {
                packet_subs.insert(
                    handle,
                    PacketSub {
                        direction: PacketDirection::Inbound,
                        packet_id: pid,
                        observe_only,
                    },
                );
            }
            Err(code) => {
                ctx.log_error(&format!(
                    "[UAC] Failed to intercept inbound play packet {pid} (status={code}: {})",
                    ctx.last_error()
                ));
                return code;
            }
        }
    }

    // Outbound interceptions use `PRIORITY_OBSERVE` (required for Calcite-owned state packets;
    // Calcite still delivers all `packet_send` calls emitted by `PRIORITY_OBSERVE` hooks!).
    for &pid in packets::WATCHED_OUTBOUND_PLAY_PACKETS {
        match ctx.packet_intercept(
            PROTOCOL_STATE_PLAY,
            DIRECTION_CLIENTBOUND,
            pid as u32,
            PRIORITY_OBSERVE,
        ) {
            Ok(handle) => {
                packet_subs.insert(
                    handle,
                    PacketSub {
                        direction: PacketDirection::Outbound,
                        packet_id: pid,
                        observe_only: true,
                    },
                );
            }
            Err(code) => {
                ctx.log_error(&format!(
                    "[UAC] Failed to intercept outbound play packet {pid} (status={code}: {})",
                    ctx.last_error()
                ));
                return code;
            }
        }
    }

    // Register permissions and `/uac` + `/grim` commands.
    commands::register_permissions(ctx);
    let cmd_subs = commands::register_all(ctx);

    let in_count = packets::WATCHED_INBOUND_PLAY_PACKETS.len();
    let out_count = packets::WATCHED_OUTBOUND_PLAY_PACKETS.len();
    let cmd_count = cmd_subs.len();

    if let Ok(mut guard) = STATE.lock() {
        *guard = Some(UacState {
            rt,
            has_data_folder,
            packet_subs,
            event_subs,
            cmd_subs,
            pending_server_effects: Vec::new(),
            player_protocols: HashMap::new(),
            player_handles: HashMap::new(),
            spectate_worlds: HashMap::new(),
        });
    } else {
        return STATUS_INTERNAL;
    }

    let runtime_kind = if cfg!(target_arch = "wasm32") {
        "wasm32"
    } else {
        "native-rust"
    };
    ctx.log_info(&format!(
        "[UAC] Loaded v{} ({runtime_kind}, Calcite ABI 1.{}, {in_count} inbound + {out_count} outbound play hooks, {cmd_count} commands) — Refract 1.21.4..=26.4.1 ONLY (<1.21.4 auto-kicked)",
        env!("CARGO_PKG_VERSION"),
        crate::calcite_abi::ABI_MINOR
    ));
    STATUS_OK
}

fn on_unload_impl(ctx: HostCtx) -> i32 {
    flush_datastore(ctx);
    if let Ok(mut guard) = STATE.lock()
        && let Some(mut state) = guard.take()
    {
        state.rt.server_stall.stop();
        state.rt.players.clear();
    }
    ctx.log_info("[UAC] Unloaded cleanly.");
    STATUS_OK
}

fn on_call_impl(ctx: HostCtx, kind: u32, target: u64, input_len: u32) -> i32 {
    sync_clock(ctx);

    match kind {
        CALL_KIND_PACKET => {
            handle_packet(ctx, target, input_len as usize);
        }
        CALL_KIND_EVENT => {
            let ev_id = with_state(|s| s.event_subs.get(&target).copied())
                .flatten()
                .unwrap_or_else(|| target as u32);
            let input = ctx.invocation_input(input_len as usize).unwrap_or_default();
            match ev_id {
                EVENT_PRE_AUTH => handle_login_gate(ctx, "pre_auth", &input),
                EVENT_PLAYER_LOGIN => handle_login_gate(ctx, "player_login", &input),
                EVENT_PLAYER_JOIN | EVENT_HOT_RESTART_ADOPT => handle_player_join(ctx, &input),
                EVENT_PLAYER_QUIT => handle_player_quit(ctx, &input),
                EVENT_TICK_START => handle_tick_start(ctx, &input),
                _ => {}
            }
        }
        CALL_KIND_COMMAND => {
            let Some(sub_kind) = with_state(|s| s.cmd_subs.get(&target).copied()).flatten() else {
                return STATUS_OK;
            };
            let input = ctx.invocation_input(input_len as usize).unwrap_or_default();
            commands::handle_command(ctx, sub_kind, &input);
        }
        _ => {}
    }

    // Drain scope-appropriate side effects if a net callback ended with a player handle available.
    if ctx.scope() != SCOPE_NET {
        flush_datastore(ctx);
    }

    STATUS_OK
}

// ============================================================================
// Required `calcite_v1` C / WASM Exports
// ============================================================================

/// Report the `calcite_v1` ABI version this plugin was built against (`major << 16 | minor`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn calcite_v1_plugin_abi() -> u32 {
    PLUGIN_ABI_VERSION
}

/// Bind Calcite's native host function table (native `.so`/`.dll`/`.dylib` builds only).
#[cfg(not(target_arch = "wasm32"))]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn calcite_v1_bind(host: *const calcite_abi::CalciteHostV1Header) -> u32 {
    calcite_abi::bind_host_table(host)
}

/// Initialize UAC on Calcite (`SCOPE_GLOBAL`, load phase).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn calcite_v1_on_load(ctx: u64) -> i32 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::panic::catch_unwind(|| on_load_impl(HostCtx(ctx))).unwrap_or(STATUS_INTERNAL)
    }
    #[cfg(target_arch = "wasm32")]
    {
        on_load_impl(HostCtx(ctx))
    }
}

/// Clean up UAC before reload, hot-restart handoff, or shutdown.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn calcite_v1_on_unload(ctx: u64) -> i32 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::panic::catch_unwind(|| on_unload_impl(HostCtx(ctx))).unwrap_or(STATUS_INTERNAL)
    }
    #[cfg(target_arch = "wasm32")]
    {
        on_unload_impl(HostCtx(ctx))
    }
}

/// Dispatch Calcite events, commands, and intercepted raw packets.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn calcite_v1_on_call(ctx: u64, kind: u32, target: u64, input_len: u32) -> i32 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::panic::catch_unwind(|| on_call_impl(HostCtx(ctx), kind, target, input_len))
            .unwrap_or(STATUS_INTERNAL)
    }
    #[cfg(target_arch = "wasm32")]
    {
        on_call_impl(HostCtx(ctx), kind, target, input_len)
    }
}
