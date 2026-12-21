//! `/grim` command suite ported from `ac.grim.grimac.command.commands.*`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use pumpkin_core::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use pumpkin_core::command::argument_types::core::integer::IntegerArgumentType;
use pumpkin_core::command::argument_types::core::string::StringArgumentType;
use pumpkin_core::command::context::command_context::CommandContext;
use pumpkin_core::command::node::{CommandExecutor, CommandExecutorResult};
use pumpkin_core::plugin::api::context::Context;
use pumpkin_protocol::VarInt;
use pumpkin_protocol::java::client::play::CPlayerPosition;
use pumpkin_util::GameMode;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::text::TextComponent;

use crate::GrimState;
use crate::config::GrimConfig;
use crate::datastore::ViolationRecord;
use crate::latency::now_nanos;
use crate::punishment::AlertManager;

struct GrimSubcommand {
    state: Arc<GrimState>,
    kind: SubKind,
}

#[derive(Clone, Copy)]
enum SubKind {
    Alerts,
    Verbose,
    Brands,
    List,
    Version,
    Reload,
    Help,
    Debug,
    Spectate,
    StopSpectating,
    Profile,
    Perf,
    Log,
    HistoryPlayer,
    HistoryCopy,
    HistoryMigrate,
    Dump,
    SendAlert,
    TestWebhook,
}

fn format_records(prefix: &str, header: &str, items: &[ViolationRecord], page: usize, total: usize, per_page: usize) -> String {
    let total_pages = total.div_ceil(per_page).max(1);
    let mut lines = vec![format!("{prefix} {header} (page {page}/{total_pages}, {total} total):")];
    if items.is_empty() {
        lines.push("  (no records)".to_owned());
    } else {
        for r in items {
            lines.push(format!(
                "  [{}] {} failed {} (vl={} ping={}ms) {}",
                r.timestamp_ms, r.player_name, r.check_name, r.vl, r.ping_ms, r.verbose
            ));
        }
    }
    lines.join("\n")
}

fn resolve_data_file(state: &GrimState, raw_name: &str) -> Option<PathBuf> {
    let file_name = Path::new(raw_name).file_name()?;
    let base = state.config_path.parent().unwrap_or_else(|| Path::new("."));
    Some(base.join(file_name))
}

fn check_perm(ctx: &CommandContext, prefix: &str, node: &str) -> bool {
    if ctx.source.has_permission(node) {
        true
    } else {
        ctx.source.send_feedback(
            TextComponent::text(format!("{prefix} Missing permission: {node}")),
            false,
        );
        false
    }
}

fn find_player_entry_by_name(state: &GrimState, name: &str) -> Option<(uuid::Uuid, String)> {
    let needle = name.to_ascii_lowercase();
    state
        .players
        .iter()
        .find(|e| e.value().name.to_ascii_lowercase() == needle)
        .map(|e| (*e.key(), e.value().name.clone()))
}

impl CommandExecutor for GrimSubcommand {
    #[allow(clippy::too_many_lines)]
    fn execute(&self, ctx: &CommandContext) -> CommandExecutorResult {
        let cfg = self.state.config.load();
        let prefix = cfg.messages.prefix.as_str();
        let reply = |msg: String| {
            ctx.source.send_feedback(TextComponent::text(msg), false);
        };
        match self.kind {
            SubKind::Alerts => {
                if !check_perm(ctx, prefix, "grim.alerts") {
                    return Ok(0);
                }
                if let Some(p) = ctx.source.player_or_none() {
                    let on = self.state.alerts.toggle_alerts(p.gameprofile.id);
                    let tpl = if on {
                        &cfg.messages.alerts_enabled
                    } else {
                        &cfg.messages.alerts_disabled
                    };
                    reply(tpl.replace("%prefix%", prefix));
                }
            }
            SubKind::Verbose => {
                if !check_perm(ctx, prefix, "grim.verbose") {
                    return Ok(0);
                }
                if let Some(p) = ctx.source.player_or_none() {
                    let on = self.state.alerts.toggle_verbose(p.gameprofile.id);
                    let tpl = if on {
                        &cfg.messages.verbose_enabled
                    } else {
                        &cfg.messages.verbose_disabled
                    };
                    reply(tpl.replace("%prefix%", prefix));
                }
            }
            SubKind::Brands => {
                if !check_perm(ctx, prefix, "grim.brand") {
                    return Ok(0);
                }
                if let Some(p) = ctx.source.player_or_none() {
                    let on = self.state.alerts.toggle_brands(p.gameprofile.id);
                    let tpl = if on {
                        &cfg.messages.brands_enabled
                    } else {
                        &cfg.messages.brands_disabled
                    };
                    reply(tpl.replace("%prefix%", prefix));
                }
            }
            SubKind::List => {
                if !check_perm(ctx, prefix, "grim.list") {
                    return Ok(0);
                }
                let names: Vec<String> = self
                    .state
                    .players
                    .iter()
                    .map(|e| format!("{} ({}ms)", e.value().name, e.value().tx.transaction_ping_ms()))
                    .collect();
                reply(format!("{prefix} Tracked players ({}): {}", names.len(), names.join(", ")));
            }
            SubKind::Version => {
                reply(format!("{prefix} GrimAC-Pumpkin v{} (target MC 26.4.1)", env!("CARGO_PKG_VERSION")));
            }
            SubKind::Reload => {
                if !check_perm(ctx, prefix, "grim.reload") {
                    return Ok(0);
                }
                match GrimConfig::load_or_create(&self.state.config_path) {
                    Ok(new_cfg) => {
                        let msg = new_cfg.messages.reloaded.replace("%prefix%", &new_cfg.messages.prefix);
                        for mut entry in self.state.players.iter_mut() {
                            entry.value_mut().reload(&new_cfg);
                        }
                        self.state.discord.reload(new_cfg.discord.clone());
                        self.state.config.store(Arc::new(new_cfg));
                        reply(msg);
                    }
                    Err(err) => {
                        reply(format!("{prefix} Reload failed: {err}"));
                    }
                }
            }
            SubKind::Debug => {
                if !check_perm(ctx, prefix, "grim.debug") {
                    return Ok(0);
                }
                let target_uuid = match StringArgumentType::get(ctx, "player") {
                    Ok(name) => find_player_entry_by_name(&self.state, name).map(|(u, _)| u),
                    Err(_) => ctx.source.player_or_none().map(|p| p.gameprofile.id),
                };
                if let Some(uuid) = target_uuid
                    && let Some(gp) = self.state.players.get(&uuid)
                {
                    reply(format!(
                        "{prefix} Debug {}: pos=({:.3},{:.3},{:.3}) vel=({:.3},{:.3},{:.3}) ground={} ping={}ms tx={}/{} brand={} tick={} flags_pending={} checks={}",
                        gp.name,
                        gp.physics.x,
                        gp.physics.y,
                        gp.physics.z,
                        gp.physics.client_velocity.x,
                        gp.physics.client_velocity.y,
                        gp.physics.client_velocity.z,
                        gp.physics.on_ground,
                        gp.tx.transaction_ping_ms(),
                        gp.tx.last_received_id(),
                        gp.tx.last_sent_id(),
                        gp.brand,
                        gp.current_tick,
                        gp.pending_flags.len(),
                        gp.checks.total_check_count(),
                    ));
                } else {
                    reply(format!("{prefix} Player not found or not tracked."));
                }
            }
            SubKind::Spectate => {
                if !check_perm(ctx, prefix, "grim.spectate") {
                    return Ok(0);
                }
                let Some(viewer) = ctx.source.player_or_none() else {
                    reply(format!("{prefix} Only players can spectate."));
                    return Ok(0);
                };
                let Ok(name) = StringArgumentType::get(ctx, "player") else {
                    reply(format!("{prefix} Usage: /grim spectate <player>"));
                    return Ok(0);
                };
                let Some(ref server) = ctx.source.server else {
                    reply(format!("{prefix} Server context unavailable."));
                    return Ok(0);
                };
                let Some(target) = server.get_player_by_name(name) else {
                    reply(format!("{prefix} Player '{name}' is not online."));
                    return Ok(0);
                };
                if !self.state.spectate.is_spectating(viewer.gameprofile.id) {
                    let prev_pos = viewer.living_entity.entity.pos.load();
                    self.state.spectate.enable(
                        viewer.gameprofile.id,
                        viewer.gamemode.load(),
                        prev_pos.x,
                        prev_pos.y,
                        prev_pos.z,
                    );
                }
                let _ = viewer.set_gamemode(GameMode::Spectator);
                let tpos = target.living_entity.entity.pos.load();
                let tyaw = target.living_entity.entity.yaw.load();
                let tpitch = target.living_entity.entity.pitch.load();
                let pkt = CPlayerPosition::new(
                    VarInt(0),
                    tpos,
                    Vector3::new(0.0, 0.0, 0.0),
                    tyaw,
                    tpitch,
                    Vec::new(),
                );
                viewer.send_teleport_packet(&pkt);
                reply(format!("{prefix} Now spectating {}.", target.gameprofile.name));
            }
            SubKind::StopSpectating => {
                if !check_perm(ctx, prefix, "grim.spectate") {
                    return Ok(0);
                }
                let Some(viewer) = ctx.source.player_or_none() else {
                    reply(format!("{prefix} Only players can stop spectating."));
                    return Ok(0);
                };
                if let Some((prev_gm, x, y, z)) = self.state.spectate.disable(viewer.gameprofile.id) {
                    let _ = viewer.set_gamemode(prev_gm);
                    let pkt = CPlayerPosition::new(
                        VarInt(0),
                        Vector3::new(x, y, z),
                        Vector3::new(0.0, 0.0, 0.0),
                        viewer.living_entity.entity.yaw.load(),
                        viewer.living_entity.entity.pitch.load(),
                        Vec::new(),
                    );
                    viewer.send_teleport_packet(&pkt);
                    reply(format!("{prefix} Stopped spectating; restored position and gamemode."));
                } else {
                    reply(format!("{prefix} You are not currently spectating."));
                }
            }
            SubKind::Profile => {
                if !check_perm(ctx, prefix, "grim.profile") {
                    return Ok(0);
                }
                let Ok(name) = StringArgumentType::get(ctx, "player") else {
                    reply(format!("{prefix} Usage: /grim profile <player>"));
                    return Ok(0);
                };
                let (_, total_vl) = self.state.datastore.history(name, 1, 1);
                if let Some((uuid, _)) = find_player_entry_by_name(&self.state, name)
                    && let Some(gp) = self.state.players.get(&uuid)
                {
                    reply(format!(
                        "{prefix} Profile {} ({}): brand={} ping={}ms gm={:?} pos=({:.2},{:.2},{:.2}) entity_id={} logged_vl={}",
                        gp.name,
                        gp.uuid,
                        gp.brand,
                        gp.tx.transaction_ping_ms(),
                        gp.gamemode,
                        gp.physics.x,
                        gp.physics.y,
                        gp.physics.z,
                        gp.entity_id,
                        total_vl
                    ));
                } else {
                    reply(format!("{prefix} Player '{name}' offline. Logged violations: {total_vl}"));
                }
            }
            SubKind::Perf => {
                if !check_perm(ctx, prefix, "grim.perf") {
                    return Ok(0);
                }
                let stalled = self.state.server_stall.has_stalled_since(now_nanos() - 5_000_000_000);
                reply(format!(
                    "{prefix} Perf: version={} players={} logged_violations={} stall_5s={} stall_running={}",
                    env!("CARGO_PKG_VERSION"),
                    self.state.players.len(),
                    self.state.datastore.total_count(),
                    stalled,
                    self.state.server_stall.is_running(),
                ));
            }
            SubKind::Log => {
                if !check_perm(ctx, prefix, "grim.log") {
                    return Ok(0);
                }
                let page = IntegerArgumentType::get(ctx, "page")
                    .ok()
                    .and_then(|v| usize::try_from(v.max(1)).ok())
                    .unwrap_or(1);
                let (items, total) = self.state.datastore.recent_logs(page, 10);
                reply(format_records(prefix, "Recent logs", &items, page, total, 10));
            }
            SubKind::HistoryPlayer => {
                if !check_perm(ctx, prefix, "grim.history") {
                    return Ok(0);
                }
                let Ok(name) = StringArgumentType::get(ctx, "player") else {
                    reply(format!("{prefix} Usage: /grim history <player> [page]"));
                    return Ok(0);
                };
                let page = IntegerArgumentType::get(ctx, "page")
                    .ok()
                    .and_then(|v| usize::try_from(v.max(1)).ok())
                    .unwrap_or(1);
                let (items, total) = self.state.datastore.history(name, page, 10);
                reply(format_records(prefix, &format!("History for {name}"), &items, page, total, 10));
            }
            SubKind::HistoryCopy => {
                if !check_perm(ctx, prefix, "grim.history") {
                    return Ok(0);
                }
                let Ok(file) = StringArgumentType::get(ctx, "file") else {
                    reply(format!("{prefix} Usage: /grim history copy <filename>"));
                    return Ok(0);
                };
                let Some(dest) = resolve_data_file(&self.state, file) else {
                    reply(format!("{prefix} Invalid filename."));
                    return Ok(0);
                };
                match self.state.datastore.copy_to(&dest) {
                    Ok(n) => reply(format!("{prefix} Exported {n} records to {}", dest.display())),
                    Err(err) => reply(format!("{prefix} Export failed: {err}")),
                }
            }
            SubKind::HistoryMigrate => {
                if !check_perm(ctx, prefix, "grim.history") {
                    return Ok(0);
                }
                let Ok(file) = StringArgumentType::get(ctx, "file") else {
                    reply(format!("{prefix} Usage: /grim history migrate <filename>"));
                    return Ok(0);
                };
                let Some(src) = resolve_data_file(&self.state, file) else {
                    reply(format!("{prefix} Invalid filename."));
                    return Ok(0);
                };
                match self.state.datastore.migrate_from(&src) {
                    Ok(n) => reply(format!("{prefix} Imported {n} records from {}", src.display())),
                    Err(err) => reply(format!("{prefix} Migrate failed: {err}")),
                }
            }
            SubKind::Dump => {
                if !check_perm(ctx, prefix, "grim.dump") {
                    return Ok(0);
                }
                let snapshot = serde_json::json!({
                    "plugin": "grimac-pumpkin",
                    "version": env!("CARGO_PKG_VERSION"),
                    "target_mc": "26.4.1",
                    "players": self.state.players.len(),
                    "datastore_records": self.state.datastore.total_count(),
                    "datastore_path": self.state.datastore.path().display().to_string(),
                    "experimental_checks": cfg.experimental_checks,
                    "proxy_send": cfg.alerts.proxy_send,
                    "discord_enabled": cfg.discord.enabled,
                });
                reply(format!("{prefix} Dump: {snapshot}"));
            }
            SubKind::SendAlert => {
                if !check_perm(ctx, prefix, "grim.sendalert") {
                    return Ok(0);
                }
                let Ok(raw) = StringArgumentType::get(ctx, "message") else {
                    reply(format!("{prefix} Usage: /grim sendalert <message>"));
                    return Ok(0);
                };
                let formatted = format!("{prefix} {raw}");
                if let Some(ref server) = ctx.source.server {
                    self.state.alerts.broadcast_alert(server, &formatted);
                    if cfg.alerts.proxy_send
                        && let Some(first) = server.get_all_players().first()
                    {
                        AlertManager::send_proxy_alert(first, &formatted);
                    }
                    reply(format!("{prefix} Alert dispatched."));
                } else {
                    reply(format!("{prefix} Server context unavailable."));
                }
            }
            SubKind::TestWebhook => {
                if !check_perm(ctx, prefix, "grim.testwebhook") {
                    return Ok(0);
                }
                match self.state.discord.send_test() {
                    Ok(()) => reply(format!("{prefix} Test webhook dispatched.")),
                    Err(err) => reply(format!("{prefix} Test webhook error: {err}")),
                }
            }
            SubKind::Help => {
                reply(format!(
                    "{prefix} /grim <alerts|verbose|brands|list|debug [player]|spectate <player>|stopspectating|profile <player>|perf|log [page]|history <player> [page]|history copy <file>|history migrate <file>|dump|sendalert <msg>|testwebhook|reload|version|help>"
                ));
            }
        }
        Ok(1)
    }
}

pub fn register_all(context: &Context, state: &Arc<GrimState>) {
    let exec = |kind: SubKind| GrimSubcommand {
        state: Arc::clone(state),
        kind,
    };
    let sub = |name: &'static str, kind: SubKind| literal(name).executes(exec(kind));

    let root = command("grim", "GrimAC anticheat administration")
        .then(sub("alerts", SubKind::Alerts))
        .then(sub("verbose", SubKind::Verbose))
        .then(sub("brands", SubKind::Brands))
        .then(sub("list", SubKind::List))
        .then(sub("version", SubKind::Version))
        .then(sub("reload", SubKind::Reload))
        .then(sub("help", SubKind::Help))
        .then(sub("perf", SubKind::Perf))
        .then(sub("dump", SubKind::Dump))
        .then(sub("stopspectating", SubKind::StopSpectating))
        .then(sub("testwebhook", SubKind::TestWebhook))
        .then(
            literal("debug")
                .then(argument("player", StringArgumentType::SingleWord).executes(exec(SubKind::Debug)))
                .executes(exec(SubKind::Debug)),
        )
        .then(
            literal("spectate").then(
                argument("player", StringArgumentType::SingleWord).executes(exec(SubKind::Spectate)),
            ),
        )
        .then(
            literal("profile").then(
                argument("player", StringArgumentType::SingleWord).executes(exec(SubKind::Profile)),
            ),
        )
        .then(
            literal("log")
                .then(argument("page", IntegerArgumentType::with_min(1)).executes(exec(SubKind::Log)))
                .executes(exec(SubKind::Log)),
        )
        .then(
            literal("history")
                .then(
                    literal("copy").then(
                        argument("file", StringArgumentType::SingleWord)
                            .executes(exec(SubKind::HistoryCopy)),
                    ),
                )
                .then(
                    literal("migrate").then(
                        argument("file", StringArgumentType::SingleWord)
                            .executes(exec(SubKind::HistoryMigrate)),
                    ),
                )
                .then(
                    argument("player", StringArgumentType::SingleWord)
                        .then(
                            argument("page", IntegerArgumentType::with_min(1))
                                .executes(exec(SubKind::HistoryPlayer)),
                        )
                        .executes(exec(SubKind::HistoryPlayer)),
                ),
        )
        .then(
            literal("sendalert").then(
                argument("message", StringArgumentType::GreedyPhrase)
                    .executes(exec(SubKind::SendAlert)),
            ),
        )
        .executes(exec(SubKind::Help));

    context.register_command_with_aliases(root, &["grimac".to_owned()], "grim.help");
}
