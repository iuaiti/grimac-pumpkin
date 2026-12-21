//! Discord webhook dispatcher matching `ac.grim.grimac.manager.DiscordManager`.

use std::sync::RwLock;

use serde_json::json;

use crate::config::DiscordConfig;
use crate::latency::now_millis;

/// Thread-safe Discord webhook client backed by `reqwest` + `rustls` (AWS-LC).
pub struct DiscordWebhook {
    client: reqwest::Client,
    cfg: RwLock<DiscordConfig>,
}

impl DiscordWebhook {
    #[must_use]
    pub fn new(cfg: DiscordConfig) -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let client = reqwest::Client::builder().build().unwrap_or_default();
        Self {
            client,
            cfg: RwLock::new(cfg),
        }
    }

    pub fn reload(&self, cfg: DiscordConfig) {
        if let Ok(mut g) = self.cfg.write() {
            *g = cfg;
        }
    }

    #[must_use]
    pub fn is_valid_webhook_url(url: &str, disable_validation: bool) -> bool {
        if url.is_empty() {
            return false;
        }
        if disable_validation {
            return url.starts_with("https://") || url.starts_with("http://");
        }
        url.starts_with("https://discord.com/api/webhooks/")
            || url.starts_with("https://discordapp.com/api/webhooks/")
            || url.starts_with("https://canary.discord.com/api/webhooks/")
            || url.starts_with("https://ptb.discord.com/api/webhooks/")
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
            obj.insert("footer".to_owned(), json!({ "text": format!("epoch:{secs}") }));
        }
        json!({ "embeds": [embed] })
    }

    /// Spawn a non-blocking webhook HTTP POST if enabled and URL validates.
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
        let client = self.client.clone();
        let url = cfg.webhook;
        let _ = tokio::spawn(async move {
            let _ = client.post(url).json(&body).send().await;
        });
    }

    /// Dispatch a test webhook synchronously inside an async task for `/grim testwebhook`.
    pub fn send_test(&self) -> Result<(), String> {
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
        let client = self.client.clone();
        let url = cfg.webhook;
        tokio::spawn(async move {
            match client.post(url).json(&body).send().await {
                Ok(resp) => tracing::info!("GrimAC test webhook HTTP {}", resp.status()),
                Err(err) => tracing::warn!("GrimAC test webhook failed: {err}"),
            }
        });
        Ok(())
    }
}
