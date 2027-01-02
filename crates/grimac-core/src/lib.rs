//! Pure Rust core engine for **GrimAC-Pumpkin** (Java 26.4.1).
//!
//! Zero dependency on `pumpkin-core`, `tokio`, `reqwest`, `rustls`, or `dashmap`:
//! compiles cleanly both on native hosts (for unit tests) and on `wasm32-wasip3`
//! inside the WIT v0.2.1 PumpkinMC WASM plugin shell.

pub mod block_place;
pub mod checks;
pub mod collisions;
pub mod config;
pub mod data;
pub mod datastore;
pub mod discord;
pub mod entities;
pub mod flag_config;
pub mod latency;
pub mod math;
pub mod outbound;
pub mod packets;
pub mod player;
pub mod prediction;
pub mod protocol_compat;
pub mod protocol_tables;
pub mod punishment;
pub mod setback;
pub mod world;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use pumpkin_util::GameMode;
use uuid::Uuid;

use crate::config::GrimConfig;
use crate::datastore::ViolationStore;
use crate::discord::DiscordWebhook;
use crate::flag_config::FlagConfig;
use crate::player::GrimPlayer;
use crate::punishment::{AlertManager, ServerStall, SpectateManager};

/// Side effect emitted by pure packet/tick handlers for the host shell (WASM WIT) to execute.
/// Keeps all player/server locks out of host calls and eliminates re-entrancy deadlocks.
#[derive(Debug, Clone)]
pub enum SideEffect {
    SendRawPacket {
        uuid: Uuid,
        packet_id: i32,
        payload: Vec<u8>,
    },
    WarnPlayer {
        uuid: Uuid,
        message: String,
    },
    Kick {
        uuid: Uuid,
        reason: String,
    },
    Ban {
        uuid: Uuid,
        name: String,
        reason: String,
    },
    BroadcastAlert {
        targets: Vec<Uuid>,
        log_console: bool,
        message: String,
    },
    BroadcastVerbose {
        targets: Vec<Uuid>,
        log_console: bool,
        message: String,
    },
    BroadcastBrand {
        targets: Vec<Uuid>,
        log_console: bool,
        message: String,
    },
    PunishmentCommand {
        player_name: String,
        command: String,
    },
}

/// Output of processing an inbound Java play packet.
#[derive(Debug, Default)]
pub struct InboundResult {
    pub cancelled: bool,
    pub effects: Vec<SideEffect>,
}

/// Shared anticheat runtime state owned by the plugin shell behind a synchronous mutex.
pub struct GrimRuntime {
    pub config_path: PathBuf,
    pub flags_path: PathBuf,
    pub config: GrimConfig,
    pub flag_config: FlagConfig,
    pub players: HashMap<Uuid, GrimPlayer>,
    pub known_ops: HashSet<Uuid>,
    pub alerts: AlertManager,
    pub datastore: ViolationStore,
    pub discord: DiscordWebhook,
    pub spectate: SpectateManager,
    pub server_stall: ServerStall,
}

impl GrimRuntime {
    #[must_use]
    pub fn new(config_path: PathBuf, cfg: GrimConfig) -> Self {
        let data_dir = config_path
            .parent()
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        let flags_path = data_dir.join("flags.toml");
        let flag_config = FlagConfig::load_or_create(&flags_path).unwrap_or_default();
        Self::with_flag_config(config_path, flags_path, cfg, flag_config)
    }

    #[must_use]
    pub fn with_flag_config(
        config_path: PathBuf,
        flags_path: PathBuf,
        cfg: GrimConfig,
        flag_config: FlagConfig,
    ) -> Self {
        let data_dir = config_path
            .parent()
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        let datastore = ViolationStore::open(data_dir.join("violations.jsonl"));
        Self::with_store(config_path, flags_path, cfg, flag_config, datastore)
    }

    /// Construct a runtime with an explicit [`ViolationStore`] (e.g. host-managed `data_folder`
    /// storage on Calcite, avoiding `std::fs` on `wasm32-unknown-unknown`).
    #[must_use]
    pub fn with_store(
        config_path: PathBuf,
        flags_path: PathBuf,
        cfg: GrimConfig,
        flag_config: FlagConfig,
        datastore: ViolationStore,
    ) -> Self {
        let discord = DiscordWebhook::new(cfg.discord.clone());
        let alerts = AlertManager::new(cfg.alerts.print_to_console, cfg.verbose.print_to_console);
        Self {
            config_path,
            flags_path,
            config: cfg,
            flag_config,
            players: HashMap::new(),
            known_ops: HashSet::new(),
            alerts,
            datastore,
            discord,
            spectate: SpectateManager::default(),
            server_stall: ServerStall::default(),
        }
    }

    /// Ensure a player is tracked under `ViaOrder::HostTranslated` (Calcite + Refract, where wire
    /// packets are always protocol `779` / `26.4.1` while physics run at `client_version`).
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_player_host_translated(
        &mut self,
        uuid: Uuid,
        name: String,
        entity_id: i32,
        gamemode: GameMode,
        pos: crate::math::Vec3d,
        is_op: bool,
        client_version: pumpkin_util::version::JavaMinecraftVersion,
    ) {
        self.ensure_player(uuid, name, entity_id, gamemode, pos, is_op, client_version);
        if let Some(gp) = self.players.get_mut(&uuid) {
            gp.via_order = if crate::protocol_compat::is_native_host_version(client_version) {
                crate::protocol_compat::ViaOrder::Native
            } else {
                crate::protocol_compat::ViaOrder::HostTranslated
            };
        }
    }

    /// Handle player join under `ViaOrder::HostTranslated` (Calcite + Refract).
    #[allow(clippy::too_many_arguments)]
    pub fn on_join_host_translated(
        &mut self,
        uuid: Uuid,
        name: String,
        entity_id: i32,
        gamemode: GameMode,
        pos: crate::math::Vec3d,
        is_op: bool,
        client_version: pumpkin_util::version::JavaMinecraftVersion,
    ) -> Vec<SideEffect> {
        let effects =
            self.on_join_with_version(uuid, name, entity_id, gamemode, pos, is_op, client_version);
        if let Some(gp) = self.players.get_mut(&uuid) {
            gp.via_order = if crate::protocol_compat::is_native_host_version(client_version) {
                crate::protocol_compat::ViaOrder::Native
            } else {
                crate::protocol_compat::ViaOrder::HostTranslated
            };
        }
        effects
    }

    /// Ensure a `GrimPlayer` exists before `PlayerJoinEvent` fires (PumpkinMC sends `CLogin`,
    /// spawn `CPlayerPosition`, `CPlayerAbilities`, and initial chunks during `spawn_java_player`
    /// BEFORE firing `PlayerJoinEvent`). Preserves existing state if already tracked.
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_player(
        &mut self,
        uuid: Uuid,
        name: String,
        entity_id: i32,
        gamemode: GameMode,
        pos: crate::math::Vec3d,
        is_op: bool,
        client_version: pumpkin_util::version::JavaMinecraftVersion,
    ) {
        if let Some(gp) = self.players.get_mut(&uuid) {
            if gp.client_version != client_version {
                gp.client_version = client_version;
                if crate::protocol_compat::is_native_host_version(client_version) {
                    gp.via_order = crate::protocol_compat::ViaOrder::Native;
                }
            }
            return;
        }
        let mut gp = GrimPlayer::new(
            uuid,
            name,
            entity_id,
            gamemode,
            &self.config,
            &self.flag_config,
        );
        gp.client_version = client_version;
        gp.via_order = if crate::protocol_compat::is_native_host_version(client_version) {
            crate::protocol_compat::ViaOrder::Native
        } else {
            crate::protocol_compat::ViaOrder::Unknown
        };
        gp.physics.x = pos.x;
        gp.physics.y = pos.y;
        gp.physics.z = pos.z;
        gp.physics.last_x = pos.x;
        gp.physics.last_y = pos.y;
        gp.physics.last_z = pos.z;
        let init_bb = crate::math::Aabb::from_pos_size(
            pos.x,
            pos.y,
            pos.z,
            gp.physics.pose.width(),
            gp.physics.pose.height(),
        );
        gp.physics.bounding_box = init_bb;
        gp.checks.prediction.phase_old_bb = init_bb;
        gp.disable_grim = is_op && !self.flag_config.global.check_ops;
        gp.setback.last_known_good_position = Some(crate::setback::SetbackPosWithVector {
            pos,
            vector: crate::math::Vec3d::ZERO,
        });
        self.players.insert(uuid, gp);
    }

    pub fn on_join(
        &mut self,
        uuid: Uuid,
        name: String,
        entity_id: i32,
        gamemode: GameMode,
        pos: crate::math::Vec3d,
        is_op: bool,
    ) -> Vec<SideEffect> {
        self.on_join_with_version(
            uuid,
            name,
            entity_id,
            gamemode,
            pos,
            is_op,
            pumpkin_util::version::JavaMinecraftVersion::V_26_4_1,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_join_with_version(
        &mut self,
        uuid: Uuid,
        name: String,
        entity_id: i32,
        gamemode: GameMode,
        pos: crate::math::Vec3d,
        is_op: bool,
        client_version: pumpkin_util::version::JavaMinecraftVersion,
    ) -> Vec<SideEffect> {
        self.ensure_player(uuid, name.clone(), entity_id, gamemode, pos, is_op, client_version);
        let mut effects = Vec::new();
        if let Some(gp) = self.players.get_mut(&uuid) {
            gp.name = name;
            gp.entity_id = entity_id;
            gp.entities.self_entity.entity_id = entity_id;
            gp.camera.self_id = entity_id;
            gp.gamemode = gamemode;
            gp.disable_grim = is_op && !self.flag_config.global.check_ops;
            if gp.setback.last_known_good_position.is_none() {
                gp.setback.last_known_good_position = Some(crate::setback::SetbackPosWithVector {
                    pos,
                    vector: crate::math::Vec3d::ZERO,
                });
            }
            if gp.tx.last_sent_id() == 0
                && let Some((packet_id, payload)) = gp.build_raw_ping_packet()
            {
                effects.push(SideEffect::SendRawPacket {
                    uuid,
                    packet_id,
                    payload,
                });
            }
        }
        effects.extend(self.sync_op_status(uuid, is_op));
        effects
    }

    /// Auto-enable alerts once whenever a player gains OP (while honoring `flags.toml` `check_ops`).
    pub fn sync_op_status(&mut self, uuid: Uuid, is_op: bool) -> Vec<SideEffect> {
        let mut effects = Vec::new();
        if let Some(gp) = self.players.get_mut(&uuid) {
            gp.disable_grim = is_op && !self.flag_config.global.check_ops;
        }
        if is_op {
            let newly_op = self.known_ops.insert(uuid);
            if newly_op
                && (self.flag_config.global.op_auto_alerts || self.config.enforcement.op_auto_alerts)
            {
                let _ = self.alerts.set_alerts(uuid, true);
                let note = if self.flag_config.global.check_ops {
                    "OPs are still checked & flagged."
                } else {
                    "OPs are exempt (check_ops=false in flags.toml)."
                };
                let msg = format!(
                    "{} Alerts auto-enabled (OP). Note: {note}",
                    self.config.messages.prefix
                );
                effects.push(SideEffect::BroadcastAlert {
                    targets: vec![uuid],
                    log_console: false,
                    message: msg,
                });
            }
        } else {
            self.known_ops.remove(&uuid);
            self.alerts.revoke_all(uuid);
        }
        effects
    }

    pub fn on_leave(&mut self, uuid: Uuid) {
        self.players.remove(&uuid);
        self.known_ops.remove(&uuid);
        self.alerts.handle_quit(uuid);
        self.spectate.on_quit(uuid);
    }

    pub fn on_tick_start(&mut self, tick: i32) -> Vec<SideEffect> {
        self.server_stall.beat();
        let timeout_msg = self.config.messages.disconnect_timeout.clone();
        let heartbeat_ms = self.flag_config.ping_optimization.ping_heartbeat_ms;
        let mut effects = Vec::new();
        for (&uuid, gp) in &mut self.players {
            gp.current_tick = tick;
            gp.block_history.cleanup(tick - 2);
            gp.poll_data(uuid, &timeout_msg, heartbeat_ms, &mut effects);
            if tick % 20 == 0 {
                gp.cancelled_packets
                    .store(0, std::sync::atomic::Ordering::Relaxed);
            }
        }
        effects
    }

    pub fn reload(&mut self) -> Result<String, String> {
        let new_cfg = GrimConfig::load_or_create(&self.config_path)?;
        let new_flags = FlagConfig::load_or_create(&self.flags_path)?;
        Ok(self.reload_from_configs(new_cfg, new_flags))
    }

    /// Apply freshly parsed configs (used by host-managed storage such as Calcite `data_folder`).
    pub fn reload_from_configs(&mut self, new_cfg: GrimConfig, new_flags: FlagConfig) -> String {
        let msg = new_cfg
            .messages
            .reloaded
            .replace("%prefix%", &new_cfg.messages.prefix);
        for (&uuid, gp) in &mut self.players {
            gp.reload(&new_cfg, &new_flags);
            let is_op = self.known_ops.contains(&uuid);
            gp.disable_grim = is_op && !new_flags.global.check_ops;
            if !is_op {
                self.alerts.revoke_all(uuid);
            }
        }
        self.discord.reload(new_cfg.discord.clone());
        self.config = new_cfg;
        self.flag_config = new_flags;
        msg
    }

    #[must_use]
    pub fn find_player_by_name(&self, name: &str) -> Option<&GrimPlayer> {
        let needle = name.to_ascii_lowercase();
        self.players
            .values()
            .find(|gp| gp.name.to_ascii_lowercase() == needle)
    }
}
