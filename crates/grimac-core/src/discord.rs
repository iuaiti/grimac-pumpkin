//! Discord webhook payload builder & validator matching `ac.grim.grimac.manager.DiscordManager`.
//!
//! HTTP transport is deferred on `wasm32-wasip3` (kept pure Rust here without `reqwest`/`rustls`/`tokio`).

use std::sync::RwLock;

use serde_json::json;

use crate::config::DiscordConfig;
use crate::latency::now_millis;

/// Thread-safe Discord webhook configuration & embed builder.
pub struct DiscordWebhook {
    cfg: RwLock<DiscordConfig>,
}

impl DiscordWebhook {
    #[must_use]
    pub fn new(cfg: DiscordConfig) -> Self {
        Self {
            cfg: RwLock::new(cfg),
        }
    }

    pub fn reload(&self, cfg: DiscordConfig) {
        if let Ok(mut g) = self.cfg.write() {
            *g = cfg;
        }
    }

    /// Matches `DiscordManager.java` `WEBHOOK_REGEX` and `HTTPS_URL_REGEX`.
    #[must_use]
    pub fn is_valid_webhook_url(url: &str, disable_validation: bool) -> bool {
        if url.is_empty() {
            return false;
        }
        if disable_validation {
            // `^https://[^/\s]+/\S+$`
            let Some(rest) = url.strip_prefix("https://") else {
                return false;
            };
            let Some((host, path)) = rest.split_once('/') else {
                return false;
            };
            return !host.is_empty()
                && !path.is_empty()
                && !host.chars().any(char::is_whitespace)
                && !path.chars().any(char::is_whitespace);
        }
        // `^https://(?:canary\.)?discord\.com/api(?:/v\d+)?/webhooks/\d+/[\w-]+(\?thread_id=\d+)?$`
        let rest = url
            .strip_prefix("https://discord.com/api/")
            .or_else(|| url.strip_prefix("https://canary.discord.com/api/"));
        let Some(mut rest) = rest else {
            return false;
        };
        if let Some(after_v) = rest.strip_prefix('v')
            && let Some((ver_digits, after_slash)) = after_v.split_once('/')
            && !ver_digits.is_empty()
            && ver_digits.bytes().all(|b| b.is_ascii_digit())
        {
            rest = after_slash;
        }
        let Some(rest) = rest.strip_prefix("webhooks/") else {
            return false;
        };
        let Some((id_part, token_and_query)) = rest.split_once('/') else {
            return false;
        };
        if id_part.is_empty() || !id_part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        let (token, query) = match token_and_query.split_once('?') {
            Some((t, q)) => (t, Some(q)),
            None => (token_and_query, None),
        };
        if token.is_empty()
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return false;
        }
        if let Some(q) = query {
            let Some(tid) = q.strip_prefix("thread_id=") else {
                return false;
            };
            return !tid.is_empty() && tid.bytes().all(|b| b.is_ascii_digit());
        }
        true
    }

    #[must_use]
    pub fn parse_hex_color(raw: &str) -> u32 {
        let trimmed = raw.trim().trim_start_matches('#');
        u32::from_str_radix(trimmed, 16).unwrap_or(0x00FF_FFFF)
    }

    /// Build Discord webhook JSON embed body matching GrimAC placeholders.
    #[must_use]
    pub fn build_payload(
        cfg: &DiscordConfig,
        player: &str,
        check_name: &str,
        vl: usize,
        verbose: &str,
        ping_ms: i64,
        brand: &str,
    ) -> serde_json::Value {
        let safe_player = player.replace('`', &cfg.backtick_replacement_char);
        let safe_brand = brand.replace('`', &cfg.backtick_replacement_char);
        let safe_verbose = verbose.replace('`', &cfg.backtick_replacement_char);

        let mut lines: Vec<String> = cfg
            .violation_content
            .iter()
            .map(|l| {
                l.replace("%player%", &safe_player)
                    .replace("%check%", check_name)
                    .replace("%violations%", &vl.to_string())
                    .replace("%version%", "26.4.1")
                    .replace("%brand%", &safe_brand)
                    .replace("%ping%", &ping_ms.to_string())
                    .replace("%tps%", "20.0")
            })
            .collect();
        if cfg.include_verbose && !safe_verbose.is_empty() {
            lines.push(format!("**Verbose**: `{safe_verbose}`"));
        }

        let mut embed = json!({
            "title": cfg.embed_title,
            "color": Self::parse_hex_color(&cfg.embed_color),
            "description": lines.join("\n"),
        });
        if cfg.include_timestamp
            && let Some(obj) = embed.as_object_mut()
        {
            let secs = now_millis() / 1000;
            obj.insert(
                "footer".to_owned(),
                json!({ "text": format!("epoch:{secs}") }),
            );
        }
        json!({ "embeds": [embed] })
    }

    /// Format a violation webhook payload when enabled and URL validates.
    /// Logs payload readiness; direct HTTP POST is not yet wired in the WASM build.
    pub fn send_violation(
        &self,
        player: String,
        check_name: String,
        vl: usize,
        verbose: String,
        ping_ms: i64,
        brand: String,
    ) {
        let cfg = self
            .cfg
            .read()
            .map_or_else(|e| e.into_inner().clone(), |g| g.clone());
        if !cfg.enabled || !Self::is_valid_webhook_url(&cfg.webhook, cfg.disable_webhook_validation) {
            return;
        }
        let body = Self::build_payload(&cfg, &player, &check_name, vl, &verbose, ping_ms, &brand);
        tracing::info!(
            webhook = %cfg.webhook,
            payload = %body,
            "Discord webhook queued (HTTP transport not enabled in WASM build)"
        );
    }

    /// Validate webhook settings and build a test payload for `/grim testwebhook`.
    pub fn send_test(&self) -> Result<String, String> {
        let cfg = self
            .cfg
            .read()
            .map_err(|_| "discord config lock poisoned".to_owned())?
            .clone();
        if !cfg.enabled {
            return Err("Discord webhooks are disabled in config.toml".to_owned());
        }
        if !Self::is_valid_webhook_url(&cfg.webhook, cfg.disable_webhook_validation) {
            return Err("Invalid Discord webhook URL".to_owned());
        }
        let body = Self::build_payload(
            &cfg,
            "TestPlayer",
            "Simulation",
            1,
            "webhook test from GrimAC-Pumpkin",
            42,
            "vanilla",
        );
        tracing::info!(
            webhook = %cfg.webhook,
            payload = %body,
            "Discord test webhook built (HTTP transport not enabled in WASM build)"
        );
        Ok(format!(
            "Webhook payload validated (HTTP POST not yet enabled in WASM build): {body}"
        ))
    }
}
