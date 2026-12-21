//! Native PumpkinMC plugin entrypoint for **GrimAC-Pumpkin** (Java 26.4.1).
//!
//! Exports the exact symbols required by `pumpkin_core::plugin::loader::native::NativePluginLoader`:
//! - `PUMPKIN_API_VERSION: u32`
//! - `METADATA: LazyLock<PluginMetadata>`
//! - `plugin() -> Box<dyn Plugin>`

pub mod block_place;
pub mod checks;
pub mod collisions;
pub mod commands;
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

use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use dashmap::DashMap;
use pumpkin_core::plugin::api::context::Context;
use pumpkin_core::plugin::api::events::EventPriority;
use pumpkin_core::plugin::api::events::player::player_join::PlayerJoinEvent;
use pumpkin_core::plugin::api::events::player::player_leave::PlayerLeaveEvent;
use pumpkin_core::plugin::api::events::server::packet::{PacketReceivedEvent, PacketSentEvent};
use pumpkin_core::plugin::api::events::server::server_tick_start::ServerTickStartEvent;
use pumpkin_core::plugin::{
    BoxFuture, EventRoHandler, EventRwHandler, PLUGIN_API_VERSION, Plugin, PluginFuture,
    PluginMetadata,
};
use pumpkin_core::server::Server;
use uuid::Uuid;

use crate::config::GrimConfig;
use crate::datastore::ViolationStore;
use crate::discord::DiscordWebhook;
use crate::player::GrimPlayer;
use crate::punishment::{AlertManager, ServerStall, SpectateManager};

/// Shared anticheat state across event handlers and commands.
pub struct GrimState {
    pub config_path: PathBuf,
    pub config: arc_swap_compat::ArcSwap<GrimConfig>,
    pub players: DashMap<Uuid, GrimPlayer>,
    pub alerts: AlertManager,
    pub datastore: ViolationStore,
    pub discord: DiscordWebhook,
    pub spectate: SpectateManager,
    pub server_stall: ServerStall,
}

/// Minimal lock-free-read wrapper avoiding extra direct crate dep beyond `std`.
pub mod arc_swap_compat {
    use std::sync::{Arc, RwLock};

    pub struct ArcSwap<T> {
        inner: RwLock<Arc<T>>,
    }

    impl<T> ArcSwap<T> {
        #[must_use]
        pub fn new(value: Arc<T>) -> Self {
            Self {
                inner: RwLock::new(value),
            }
        }

        #[must_use]
        pub fn load(&self) -> Arc<T> {
            self.inner
                .read()
                .map_or_else(|e| Arc::clone(&e.into_inner()), |g| Arc::clone(&g))
        }

        pub fn store(&self, value: Arc<T>) {
            if let Ok(mut g) = self.inner.write() {
                *g = value;
            }
        }
    }
}

impl GrimState {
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
            config: arc_swap_compat::ArcSwap::new(Arc::new(cfg)),
            players: DashMap::new(),
            alerts,
            datastore,
            discord,
            spectate: SpectateManager::default(),
            server_stall: ServerStall::default(),
        }
    }
}

struct InboundPacketHandler(Arc<GrimState>);
impl EventRwHandler<PacketReceivedEvent> for InboundPacketHandler {
    fn handle<'a>(&'a self, server: &'a Arc<Server>, event: &'a mut PacketReceivedEvent) -> BoxFuture<'a, ()> {
        let state = Arc::clone(&self.0);
        Box::pin(async move {
            packets::handle_inbound(&state, server, event);
        })
    }
}

struct OutboundPacketHandler(Arc<GrimState>);
impl EventRwHandler<PacketSentEvent> for OutboundPacketHandler {
    fn handle<'a>(&'a self, _server: &'a Arc<Server>, event: &'a mut PacketSentEvent) -> BoxFuture<'a, ()> {
        let state = Arc::clone(&self.0);
        Box::pin(async move {
            packets::handle_outbound(&state, event);
        })
    }
}

struct JoinHandler(Arc<GrimState>);
impl EventRoHandler<PlayerJoinEvent> for JoinHandler {
    fn handle<'a>(&'a self, _server: &'a Arc<Server>, event: &'a PlayerJoinEvent) -> BoxFuture<'a, ()> {
        let state = Arc::clone(&self.0);
        Box::pin(async move {
            let uuid = event.player.gameprofile.id;
            let name = event.player.gameprofile.name.clone();
            let entity_id = event.player.living_entity.entity.entity_id;
            let gm = event.player.gamemode.load();
            let cfg = state.config.load();
            let gp = GrimPlayer::new(uuid, name, entity_id, gm, &cfg);
            gp.send_transaction(&event.player);
            state.players.insert(uuid, gp);
        })
    }
}

struct LeaveHandler(Arc<GrimState>);
impl EventRoHandler<PlayerLeaveEvent> for LeaveHandler {
    fn handle<'a>(&'a self, _server: &'a Arc<Server>, event: &'a PlayerLeaveEvent) -> BoxFuture<'a, ()> {
        let state = Arc::clone(&self.0);
        Box::pin(async move {
            let uuid = event.player.gameprofile.id;
            state.players.remove(&uuid);
            state.alerts.handle_quit(uuid);
            state.spectate.on_quit(uuid);
        })
    }
}

struct TickStartHandler(Arc<GrimState>);
impl EventRoHandler<ServerTickStartEvent> for TickStartHandler {
    fn handle<'a>(&'a self, server: &'a Arc<Server>, event: &'a ServerTickStartEvent) -> BoxFuture<'a, ()> {
        let state = Arc::clone(&self.0);
        Box::pin(async move {
            state.server_stall.beat();
            let cfg = state.config.load();
            for mut entry in state.players.iter_mut() {
                let uuid = *entry.key();
                let gp = entry.value_mut();
                gp.current_tick = event.tick;
                gp.block_history.cleanup(event.tick - 2);
                if let Some(p) = server.get_player_by_uuid(uuid) {
                    gp.poll_data(&p, &cfg.messages.disconnect_timeout);
                    if event.tick % 20 == 0 {
                        gp.cancelled_packets.store(0, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
        })
    }
}

/// Main native plugin struct loaded by PumpkinMC.
pub struct GrimPumpkinPlugin {
    state: std::sync::Mutex<Option<Arc<GrimState>>>,
}

impl GrimPumpkinPlugin {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(None),
        }
    }
}

impl Default for GrimPumpkinPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for GrimPumpkinPlugin {
    fn on_load(&self, context: Arc<Context>) -> PluginFuture<'_, Result<(), String>> {
        Box::pin(async move {
            context.init_log();
            let config_path = context.get_data_folder().join("config.toml");
            let cfg = GrimConfig::load_or_create(&config_path)?;
            let state = Arc::new(GrimState::new(config_path, cfg));
            if let Ok(mut slot) = self.state.lock() {
                *slot = Some(Arc::clone(&state));
            }
            context.register_event_blocking(Arc::new(InboundPacketHandler(Arc::clone(&state))), EventPriority::Low);
            context.register_event_blocking(Arc::new(OutboundPacketHandler(Arc::clone(&state))), EventPriority::Low);
            context.register_event_nonblocking(Arc::new(JoinHandler(Arc::clone(&state))), EventPriority::Normal);
            context.register_event_nonblocking(Arc::new(LeaveHandler(Arc::clone(&state))), EventPriority::Normal);
            context.register_event_nonblocking(Arc::new(TickStartHandler(Arc::clone(&state))), EventPriority::Normal);
            commands::register_all(&context, &state);
            tracing::info!("GrimAC-Pumpkin loaded (native plugin, target MC 26.4.1)");
            Ok(())
        })
    }

    fn on_unload(&self, _context: Arc<Context>) -> PluginFuture<'_, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut slot) = self.state.lock()
                && let Some(state) = slot.take()
            {
                state.server_stall.stop();
                state.players.clear();
            }
            tracing::info!("GrimAC-Pumpkin unloaded");
            Ok(())
        })
    }
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub static PUMPKIN_API_VERSION: u32 = PLUGIN_API_VERSION;

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub static METADATA: LazyLock<PluginMetadata> = LazyLock::new(|| PluginMetadata {
    name: "grimac-pumpkin".to_owned(),
    version: env!("CARGO_PKG_VERSION").to_owned(),
    authors: vec!["GrimAC-Pumpkin Port".to_owned()],
    description: "Port of GrimAC simulation anticheat engine to PumpkinMC (Java 26.4.1)".to_owned(),
    dependencies: Vec::new(),
    permissions: vec![
        "grim.alerts".to_owned(),
        "grim.verbose".to_owned(),
        "grim.brand".to_owned(),
        "grim.help".to_owned(),
        "grim.list".to_owned(),
        "grim.reload".to_owned(),
        "grim.exempt".to_owned(),
        "grim.nosetback".to_owned(),
        "grim.nomodifypacket".to_owned(),
        "grim.debug".to_owned(),
        "grim.spectate".to_owned(),
        "grim.profile".to_owned(),
        "grim.perf".to_owned(),
        "grim.log".to_owned(),
        "grim.history".to_owned(),
        "grim.dump".to_owned(),
        "grim.sendalert".to_owned(),
        "grim.testwebhook".to_owned(),
    ],
});

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub fn plugin() -> Box<dyn Plugin> {
    Box::new(GrimPumpkinPlugin::new())
}
