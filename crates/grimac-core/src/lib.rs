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

use std::collections::{HashMap, HashSet};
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
    pub config: GrimConfig,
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
        let datastore = ViolationStore::open(data_dir.join("violations.jsonl"));
        let discord = DiscordWebhook::new(cfg.discord.clone());
        let alerts = AlertManager::new(cfg.alerts.print_to_console, cfg.verbose.print_to_console);
        Self {
            config_path,
            config: cfg,
            players: HashMap::new(),
            known_ops: HashSet::new(),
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
        pos: crate::math::Vec3d,
        is_op: bool,
    ) -> Vec<SideEffect> {
        let mut gp = GrimPlayer::new(uuid, name, entity_id, gamemode, &self.config);
        gp.physics.x = pos.x;
        gp.physics.y = pos.y;
        gp.physics.z = pos.z;
        gp.physics.last_x = pos.x;
        gp.physics.last_y = pos.y;
        gp.physics.last_z = pos.z;
        gp.setback.last_known_good_position = Some(crate::setback::SetbackPosWithVector {
            pos,
            vector: crate::math::Vec3d::ZERO,
        });
        let mut effects = Vec::new();
        if let Some((packet_id, payload)) = gp.build_ping_packet() {
            effects.push(SideEffect::SendRawPacket {
                uuid,
                packet_id,
                payload,
            });
        }
        self.players.insert(uuid, gp);
        effects.extend(self.sync_op_status(uuid, is_op));
        effects
    }

    /// Auto-enable alerts once whenever a player gains OP (while keeping them fully checked/flagged).
    pub fn sync_op_status(&mut self, uuid: Uuid, is_op: bool) -> Vec<SideEffect> {
        let mut effects = Vec::new();
        if is_op {
            let newly_op = self.known_ops.insert(uuid);
            if newly_op && self.config.enforcement.op_auto_alerts {
                let _ = self.alerts.set_alerts(uuid, true);
                let msg = format!(
                    "{} Alerts auto-enabled (OP). Note: OPs are still checked & flagged.",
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
