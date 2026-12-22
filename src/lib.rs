//! WIT v0.2.1 WASM plugin shell for **GrimAC-Pumpkin** (Java 26.4.1).
//!
//! Runs cleanly inside PumpkinMC's `wasmtime` host with zero Rust-ABI coupling
//! across PumpkinMC commits or `rustc` versions. All simulation & check logic
//! lives in the pure-Rust [`grimac_core`] crate; locks are never held across `.await`.

pub mod commands;

use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

use grimac_core::config::GrimConfig;
use grimac_core::flag_config::FlagConfig;
use grimac_core::{GrimRuntime, SideEffect, packets};
use pumpkin_plugin_api::{
    Context, EventHandler, EventPriority, EventRef, Plugin, PluginMetadata, Result, Server,
    TextComponent,
    common::GameMode as WitGameMode,
    events::{
        PacketReceivedEvent, PacketSentEvent, PlayerJoinEvent, PlayerLeaveEvent,
        ServerTickStartEvent,
    },
    events_wit::RawPacket,
    permission::PermissionLevel,
    player::{BanPlayerOptions, JavaKickOptions, JavaMinecraftVersion},
    register_plugin,
    server::CommandSender as ServerCommandSender,
    uuid::Uuid as WitUuid,
};
use pumpkin_util::GameMode;
use uuid::Uuid;

pub(crate) static STATE: LazyLock<Mutex<Option<GrimRuntime>>> = LazyLock::new(|| Mutex::new(None));

#[must_use]
pub(crate) const fn to_uuid(id: WitUuid) -> Uuid {
    Uuid::from_u64_pair(id.high, id.low)
}

#[must_use]
pub(crate) const fn to_wit_uuid(id: Uuid) -> WitUuid {
    let (high, low) = id.as_u64_pair();
    WitUuid { high, low }
}

#[must_use]
pub(crate) const fn from_wit_gamemode(gm: WitGameMode) -> GameMode {
    match gm {
        WitGameMode::Survival => GameMode::Survival,
        WitGameMode::Creative => GameMode::Creative,
        WitGameMode::Adventure => GameMode::Adventure,
        WitGameMode::Spectator => GameMode::Spectator,
    }
}

#[must_use]
pub(crate) const fn to_wit_gamemode(gm: GameMode) -> WitGameMode {
    match gm {
        GameMode::Survival => WitGameMode::Survival,
        GameMode::Creative => WitGameMode::Creative,
        GameMode::Adventure => WitGameMode::Adventure,
        GameMode::Spectator => WitGameMode::Spectator,
    }
}

/// Remap a `26.4.1` host clientbound play packet ID (`PING`, `PLAYER_POSITION`, `CUSTOM_PAYLOAD`)
/// to the connected client's Java version so raw/extra packets stay valid alongside `pumpkinvia.wasm`.
/// Returns `None` for unsupported versions to avoid corrupting the client packet stream.
#[must_use]
pub(crate) const fn remap_cb_packet_id(
    version: JavaMinecraftVersion,
    host_id: i32,
) -> Option<i32> {
    match host_id {
        // clientbound/minecraft:ping (CPlayPing, 4-byte BE i32 across 1.21.4-26.4.1)
        63 => match version {
            JavaMinecraftVersion::V1214 => Some(55),
            JavaMinecraftVersion::V1215
            | JavaMinecraftVersion::V1216
            | JavaMinecraftVersion::V1217 => Some(54),
            JavaMinecraftVersion::V1219 | JavaMinecraftVersion::V12111 => Some(59),
            JavaMinecraftVersion::V261 | JavaMinecraftVersion::V262 => Some(61),
            JavaMinecraftVersion::V263 => Some(62),
            JavaMinecraftVersion::V264 | JavaMinecraftVersion::V2641 => Some(63),
            _ => None,
        },
        // clientbound/minecraft:player_position (CPlayerPosition, unchanged layout across 1.21.4-26.4.1)
        74 => match version {
            JavaMinecraftVersion::V1214 => Some(66),
            JavaMinecraftVersion::V1215
            | JavaMinecraftVersion::V1216
            | JavaMinecraftVersion::V1217 => Some(65),
            JavaMinecraftVersion::V1219 | JavaMinecraftVersion::V12111 => Some(70),
            JavaMinecraftVersion::V261 | JavaMinecraftVersion::V262 => Some(72),
            JavaMinecraftVersion::V263 => Some(73),
            JavaMinecraftVersion::V264 | JavaMinecraftVersion::V2641 => Some(74),
            _ => None,
        },
        // clientbound/minecraft:custom_payload (CCustomPayload, bungeecord:main)
        25 => match version {
            JavaMinecraftVersion::V1214 => Some(25),
            JavaMinecraftVersion::V1215
            | JavaMinecraftVersion::V1216
            | JavaMinecraftVersion::V1217
            | JavaMinecraftVersion::V1219
            | JavaMinecraftVersion::V12111
            | JavaMinecraftVersion::V261
            | JavaMinecraftVersion::V262
            | JavaMinecraftVersion::V263 => Some(24),
            JavaMinecraftVersion::V264 | JavaMinecraftVersion::V2641 => Some(25),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn with_state<R>(f: impl FnOnce(&mut GrimRuntime) -> R) -> Option<R> {
    let mut guard = STATE.lock().ok()?;
    let rt = guard.as_mut()?;
    Some(f(rt))
}

/// Execute deferred side effects strictly after releasing the `STATE` mutex.
pub(crate) async fn apply_effects(server: &Server, effects: Vec<SideEffect>) {
    for effect in effects {
        match effect {
            SideEffect::SendRawPacket {
                uuid,
                packet_id,
                payload,
            } => {
                if let Some(player) = server.get_player_by_uuid(to_wit_uuid(uuid))
                    && let Some(java) = player.as_java()
                    && let Some(mapped_id) = remap_cb_packet_id(java.get_version(), packet_id)
                {
                    java.send_raw_packet(mapped_id, &payload);
                }
            }
            SideEffect::WarnPlayer { uuid, message } => {
                if let Some(player) = server.get_player_by_uuid(to_wit_uuid(uuid)) {
                    player.send_system_message(TextComponent::text(&message), false);
                }
            }
            SideEffect::Kick { uuid, reason } => {
                if let Some(player) = server.get_player_by_uuid(to_wit_uuid(uuid))
                    && let Some(java) = player.as_java()
                {
                    let opts = JavaKickOptions::new(TextComponent::text(&reason));
                    java.kick(opts).await;
                }
            }
            SideEffect::Ban { uuid, name, reason } => {
                let opts = BanPlayerOptions::new(Some(TextComponent::text(&reason)));
                server
                    .get_ban_manager()
                    .ban_player(name, to_wit_uuid(uuid), opts)
                    .await;
            }
            SideEffect::BroadcastAlert {
                targets,
                log_console,
                message,
            }
            | SideEffect::BroadcastVerbose {
                targets,
                log_console,
                message,
            }
            | SideEffect::BroadcastBrand {
                targets,
                log_console,
                message,
            } => {
                if log_console {
                    tracing::info!("{message}");
                }
                for uuid in targets {
                    if let Some(player) = server.get_player_by_uuid(to_wit_uuid(uuid)) {
                        player.send_system_message(TextComponent::text(&message), false);
                    }
                }
            }
            SideEffect::PunishmentCommand {
                player_name,
                command,
            } => {
                let trimmed = command.trim().trim_start_matches('/').to_owned();
                if !trimmed.is_empty() {
                    tracing::info!(
                        player = %player_name,
                        command = %trimmed,
                        "executing grim punishment command"
                    );
                    server
                        .execute_command(trimmed, ServerCommandSender::Console)
                        .await;
                }
            }
        }
    }
}

struct InboundPacketHandler;
impl EventHandler<PacketReceivedEvent> for InboundPacketHandler {
    async fn handle(&self, server: Server, event: EventRef<'_, PacketReceivedEvent>) {
        let Ok(mut ev) = event.get() else {
            return;
        };
        if ev.cancelled || !packets::is_watched_inbound_packet(ev.packet_id) {
            return;
        }
        if ev.player.as_java().is_none() {
            return;
        }
        let uuid = to_uuid(ev.player.get_id());
        let Some(res) = with_state(|rt| packets::handle_inbound(rt, uuid, ev.packet_id, &ev.raw_payload))
        else {
            return;
        };
        if res.cancelled {
            ev.cancelled = true;
            let _ = event.set(ev);
        }
        apply_effects(&server, res.effects).await;
    }
}

struct OutboundPacketHandler;
impl EventHandler<PacketSentEvent> for OutboundPacketHandler {
    async fn handle(&self, _server: Server, event: EventRef<'_, PacketSentEvent>) {
        let Ok(mut ev) = event.get() else {
            return;
        };
        if ev.cancelled || !packets::is_watched_outbound_packet(ev.packet_id) {
            return;
        }
        let Some(java) = ev.player.as_java() else {
            return;
        };
        let client_ver = java.get_version();
        let client_supports_ping = remap_cb_packet_id(client_ver, 63).is_some();
        let uuid = to_uuid(ev.player.get_id());
        let Some(extras) = with_state(|rt| {
            packets::handle_outbound_with_opts(
                rt,
                uuid,
                ev.packet_id,
                &ev.raw_payload,
                client_supports_ping,
            )
        }) else {
            return;
        };
        let mapped: Vec<RawPacket> = extras
            .into_iter()
            .filter_map(|(packet_id, payload)| {
                remap_cb_packet_id(client_ver, packet_id).map(|mapped_id| RawPacket {
                    packet_id: mapped_id,
                    payload,
                })
            })
            .collect();
        if !mapped.is_empty() {
            ev.extra_packets.extend(mapped);
            let _ = event.set(ev);
        }
    }
}

struct JoinHandler;
impl EventHandler<PlayerJoinEvent> for JoinHandler {
    async fn handle(&self, server: Server, event: EventRef<'_, PlayerJoinEvent>) {
        let Ok(ev) = event.get() else {
            return;
        };
        let wit_uuid = ev.player.get_id();
        let uuid = to_uuid(wit_uuid);
        let name = ev.player.get_name();
        let entity_id = ev.player.as_entity().get_id() as i32;
        let gm = from_wit_gamemode(ev.player.get_gamemode());
        let (x, y, z) = ev.player.get_position();
        let is_op = server.get_op_manager().is_op(wit_uuid)
            || !matches!(ev.player.get_permission_level(), PermissionLevel::Zero);
        let Some(effects) = with_state(|rt| {
            rt.on_join(
                uuid,
                name,
                entity_id,
                gm,
                grimac_core::math::Vec3d::new(x, y, z),
                is_op,
            )
        }) else {
            return;
        };
        apply_effects(&server, effects).await;
    }
}

struct LeaveHandler;
impl EventHandler<PlayerLeaveEvent> for LeaveHandler {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerLeaveEvent>) {
        let Ok(ev) = event.get() else {
            return;
        };
        let uuid = to_uuid(ev.player.get_id());
        let _ = with_state(|rt| rt.on_leave(uuid));
    }
}

struct TickStartHandler;
impl EventHandler<ServerTickStartEvent> for TickStartHandler {
    async fn handle(&self, server: Server, event: EventRef<'_, ServerTickStartEvent>) {
        let Ok(ev) = event.get() else {
            return;
        };
        let Some(mut effects) = with_state(|rt| rt.on_tick_start(ev.tick)) else {
            return;
        };
        if ev.tick % 20 == 0 {
            let op_mgr = server.get_op_manager();
            let op_states: Vec<(Uuid, bool)> = server
                .get_all_players()
                .into_iter()
                .map(|p| {
                    let wid = p.get_id();
                    let op = op_mgr.is_op(wid)
                        || !matches!(p.get_permission_level(), PermissionLevel::Zero);
                    (to_uuid(wid), op)
                })
                .collect();
            if let Some(op_effects) = with_state(|rt| {
                let mut out = Vec::new();
                for (uid, is_op) in op_states {
                    out.extend(rt.sync_op_status(uid, is_op));
                }
                out
            }) {
                effects.extend(op_effects);
            }
        }
        apply_effects(&server, effects).await;
    }
}

pub struct GrimWasmPlugin;

impl Plugin for GrimWasmPlugin {
    fn new() -> Self {
        Self
    }

    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            name: "grimac-pumpkin".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            authors: vec!["GrimAC-Pumpkin Port".to_owned()],
            description:
                "WASM port of GrimAC simulation anticheat engine for PumpkinMC (Java 26.4.1)"
                    .to_owned(),
            dependencies: Vec::new(),
            permissions: vec!["fs.write.data".to_owned()],
        }
    }

    async fn on_load(&self, context: Context) -> Result<()> {
        let data_dir = PathBuf::from(context.get_data_folder());
        let config_path = data_dir.join("config.toml");
        let flags_path = data_dir.join("flags.toml");
        let cfg = match GrimConfig::load_or_create(&config_path) {
            Ok(c) => c,
            Err(err) => {
                tracing::warn!(
                    "Could not read/create {} ({err}); using default config in memory",
                    config_path.display()
                );
                GrimConfig::default()
            }
        };
        let flag_cfg = match FlagConfig::load_or_create(&flags_path) {
            Ok(fc) => fc,
            Err(err) => {
                tracing::warn!(
                    "Could not read/create {} ({err}); using default flags config in memory",
                    flags_path.display()
                );
                FlagConfig::default()
            }
        };
        if let Ok(mut slot) = STATE.lock() {
            *slot = Some(GrimRuntime::with_flag_config(
                config_path,
                flags_path,
                cfg,
                flag_cfg,
            ));
        }

        context.register_event_handler::<PacketReceivedEvent, _>(
            InboundPacketHandler,
            EventPriority::Low,
            true,
        );
        context.register_event_handler::<PacketSentEvent, _>(
            OutboundPacketHandler,
            EventPriority::Low,
            true,
        );
        // Blocking Highest priority ensures GrimPlayer exists BEFORE CLogin, CPlayerPosition,
        // CPlayerAbilities, and initial LEVEL_CHUNK_WITH_LIGHT packets are dispatched!
        context.register_event_handler::<PlayerJoinEvent, _>(
            JoinHandler,
            EventPriority::Highest,
            true,
        );
        context.register_event_handler::<PlayerLeaveEvent, _>(
            LeaveHandler,
            EventPriority::Normal,
            false,
        );
        context.register_event_handler::<ServerTickStartEvent, _>(
            TickStartHandler,
            EventPriority::Normal,
            false,
        );

        commands::register_all(&context).await;
        tracing::info!("GrimAC-Pumpkin WASM loaded (WIT 0.2.1, target MC 26.4.1)");
        Ok(())
    }

    async fn on_unload(&self, _context: Context) -> Result<()> {
        if let Ok(mut slot) = STATE.lock()
            && let Some(mut rt) = slot.take()
        {
            rt.server_stall.stop();
            rt.players.clear();
        }
        tracing::info!("GrimAC-Pumpkin WASM unloaded");
        Ok(())
    }
}

register_plugin!(GrimWasmPlugin);
