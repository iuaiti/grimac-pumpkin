//! `/grim` command suite ported from `ac.grim.grimac.command.commands.*`.

use std::sync::Arc;

use pumpkin_core::command::CommandSender;
use pumpkin_core::command::argument_builder::{ArgumentBuilder, command};
use pumpkin_core::command::context::command_context::CommandContext;
use pumpkin_core::command::node::{CommandExecutor, CommandExecutorResult};
use pumpkin_core::plugin::api::context::Context;
use pumpkin_util::text::TextComponent;

use crate::GrimState;
use crate::config::GrimConfig;

struct SimpleSubcommand {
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
}

impl CommandExecutor for SimpleSubcommand {
    fn execute(&self, ctx: &CommandContext) -> CommandExecutorResult {
        let cfg = self.state.config.load();
        let reply = |msg: String| {
            ctx.source.send_feedback(TextComponent::text(msg), false);
        };
        match self.kind {
            SubKind::Alerts => {
                if let CommandSender::Player(p) = &ctx.source {
                    let on = self.state.alerts.toggle_alerts(p.gameprofile.id);
                    let tpl = if on {
                        &cfg.messages.alerts_enabled
                    } else {
                        &cfg.messages.alerts_disabled
                    };
                    reply(tpl.replace("%prefix%", &cfg.messages.prefix));
                }
            }
            SubKind::Verbose => {
                if let CommandSender::Player(p) = &ctx.source {
                    let on = self.state.alerts.toggle_verbose(p.gameprofile.id);
                    let tpl = if on {
                        &cfg.messages.verbose_enabled
                    } else {
                        &cfg.messages.verbose_disabled
                    };
                    reply(tpl.replace("%prefix%", &cfg.messages.prefix));
                }
            }
            SubKind::Brands => {
                if let CommandSender::Player(p) = &ctx.source {
                    let on = self.state.alerts.toggle_brands(p.gameprofile.id);
                    let tpl = if on {
                        &cfg.messages.brands_enabled
                    } else {
                        &cfg.messages.brands_disabled
                    };
                    reply(tpl.replace("%prefix%", &cfg.messages.prefix));
                }
            }
            SubKind::List => {
                let names: Vec<String> = self
                    .state
                    .players
                    .iter()
                    .map(|e| format!("{} ({}ms)", e.value().name, e.value().tx.transaction_ping_ms()))
                    .collect();
                reply(format!("{} Tracked players ({}): {}", cfg.messages.prefix, names.len(), names.join(", ")));
            }
            SubKind::Version => {
                reply(format!("{} GrimAC-Pumpkin v{} (target MC 26.4.1)", cfg.messages.prefix, env!("CARGO_PKG_VERSION")));
            }
            SubKind::Reload => {
                match GrimConfig::load_or_create(&self.state.config_path) {
                    Ok(new_cfg) => {
                        let msg = new_cfg.messages.reloaded.replace("%prefix%", &new_cfg.messages.prefix);
                        for mut entry in self.state.players.iter_mut() {
                            entry.value_mut().reload(&new_cfg);
                        }
                        self.state.config.store(Arc::new(new_cfg));
                        reply(msg);
                    }
                    Err(err) => {
                        reply(format!("{} Reload failed: {err}", cfg.messages.prefix));
                    }
                }
            }
            SubKind::Help => {
                reply(format!(
                    "{} /grim <alerts|verbose|brands|list|reload|version|help>",
                    cfg.messages.prefix
                ));
            }
        }
        Ok(1)
    }
}

pub fn register_all(context: &Context, state: &Arc<GrimState>) {
    let sub = |name: &'static str, kind: SubKind| {
        command(name, "GrimAC subcommand").executes(SimpleSubcommand {
            state: Arc::clone(state),
            kind,
        })
    };

    let root = command("grim", "GrimAC anticheat administration")
        .then(sub("alerts", SubKind::Alerts))
        .then(sub("verbose", SubKind::Verbose))
        .then(sub("brands", SubKind::Brands))
        .then(sub("list", SubKind::List))
        .then(sub("version", SubKind::Version))
        .then(sub("reload", SubKind::Reload))
        .then(sub("help", SubKind::Help))
        .executes(SimpleSubcommand {
            state: Arc::clone(state),
            kind: SubKind::Help,
        });

    context.register_command_with_aliases(root, &["grimac".to_owned()], "grim.help");
}
