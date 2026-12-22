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
pub mod latency;
pub mod math;
pub mod outbound;
pub mod packets;
pub mod player;
pub mod prediction;
pub mod punishment;
pub mod setback;
pub mod world;

use std::collections::HashMap;
use std::path::PathBuf;

use pumpkin_util::GameMode;
use uuid::Uuid;

use crate::config::GrimConfig;
use crate::datastore::ViolationStore;
use crate::discord::DiscordWebhook;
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
    Kick {
        uuid: Uuid,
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
    pub config: GrimConfig,
    pub players: HashMap<Uuid, GrimPlayer>,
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
        let datastore = ViolationStore::open(data_dir.join("violations.jsonl"));
        let discord = DiscordWebhook::new(cfg.discord.clone());
        let alerts = AlertManager::new(cfg.alerts.print_to_console, cfg.verbose.print_to_console);
        Self {
            config_path,
            config: cfg,
            players: HashMap::new(),
            alerts,
            datastore,
            discord,
            spectate: SpectateManager::default(),
            server_stall: ServerStall::default(),
        }
    }

    pub fn on_join(
        &mut self,
        uuid: Uuid,
        name: String,
        entity_id: i32,
        gamemode: GameMode,
    ) -> Vec<SideEffect> {
        let gp = GrimPlayer::new(uuid, name, entity_id, gamemode, &self.config);
        let mut effects = Vec::new();
        if let Some((packet_id, payload)) = gp.build_ping_packet() {
            effects.push(SideEffect::SendRawPacket {
                uuid,
                packet_id,
                payload,
            });
        }
        self.players.insert(uuid, gp);
        effects
    }

    pub fn on_leave(&mut self, uuid: Uuid) {
        self.players.remove(&uuid);
        self.alerts.handle_quit(uuid);
        self.spectate.on_quit(uuid);
    }

    pub fn on_tick_start(&mut self, tick: i32) -> Vec<SideEffect> {
        self.server_stall.beat();
        let timeout_msg = self.config.messages.disconnect_timeout.clone();
        let mut effects = Vec::new();
        for (&uuid, gp) in &mut self.players {
            gp.current_tick = tick;
            gp.block_history.cleanup(tick - 2);
            gp.poll_data(uuid, &timeout_msg, &mut effects);
            if tick % 20 == 0 {
                gp.cancelled_packets
                    .store(0, std::sync::atomic::Ordering::Relaxed);
            }
        }
        effects
    }

    pub fn reload(&mut self) -> Result<String, String> {
        let new_cfg = GrimConfig::load_or_create(&self.config_path)?;
        let msg = new_cfg
            .messages
            .reloaded
            .replace("%prefix%", &new_cfg.messages.prefix);
        for gp in self.players.values_mut() {
            gp.reload(&new_cfg);
        }
        self.discord.reload(new_cfg.discord.clone());
        self.config = new_cfg;
        Ok(msg)
    }

    #[must_use]
    pub fn find_player_by_name(&self, name: &str) -> Option<&GrimPlayer> {
        let needle = name.to_ascii_lowercase();
        self.players
            .values()
            .find(|gp| gp.name.to_ascii_lowercase() == needle)
    }
}
