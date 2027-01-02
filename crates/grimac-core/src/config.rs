//! Configuration structures mirroring GrimAC `resources/*/en.yml` and
//! `BaseConfigManager` / `PunishmentManager` / `DiscordManager` defaults.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// Top-level GrimAC-Pumpkin configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GrimConfig {
    pub alerts: AlertSettings,
    pub verbose: VerboseSettings,
    pub client_brand: ClientBrandSettings,
    pub spectators: SpectatorSettings,
    pub simulation: SimulationSettings,
    pub phase: PhaseSettings,
    pub no_slow: NoSlowSettings,
    pub knockback: KnockbackSettings,
    pub explosion: ExplosionSettings,
    pub timer_a: TimerSettings,
    pub timer_limit: TimerLimitSettings,
    pub negative_timer: NegativeTimerSettings,
    pub vehicle_timer: VehicleTimerSettings,
    pub fast_break: FastBreakSettings,
    pub reach: ReachSettings,
    pub exploit: ExploitSettings,
    pub packet_order_i: PacketOrderISettings,
    pub chat_c: ChatCSettings,
    pub place_cancel_vl: PlaceCancelVlSettings,
    pub checks: HashMap<String, CheckOverride>,
    pub punishments: Vec<PunishmentGroupConfig>,
    pub messages: MessagesConfig,
    pub discord: DiscordConfig,
    pub enforcement: EnforcementConfig,

    // General runtime options
    pub max_transaction_time: i32,
    pub disable_pong_cancelling: bool,
    pub disable_default_resync_handler: bool,
    pub cancel_duplicate_packet: bool,
    pub ignore_duplicate_packet_rotation: bool,
    pub experimental_checks: bool,
    pub exempt_elytra: bool,
    pub force_stuck_speed: bool,
    pub force_slow_movement: bool,
    pub reset_item_usage_on_item_update: bool,
    pub reset_item_usage_on_attack: bool,
    pub reset_item_usage_on_slot_change: bool,
    pub reset_item_usage_on_item_use: bool,
    pub packet_spam_threshold: i32,
    pub debug_packet_cancel: bool,
    pub max_ping_out_of_flying: i64,
    pub max_ping_firework_boost: i64,
    pub update_permission_ticks: i32,
    pub test_mode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertSettings {
    pub print_to_console: bool,
    pub proxy_send: bool,
    pub proxy_receive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VerboseSettings {
    pub print_to_console: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ClientBrandSettings {
    pub ignored_clients: Vec<String>,
    pub disconnect_blacklisted_forge_versions: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SpectatorSettings {
    pub hide_regardless: bool,
    pub allowed_worlds: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SimulationSettings {
    pub setback_decay_multiplier: f64,
    pub threshold: f64,
    pub immediate_setback_threshold: f64,
    pub max_advantage: f64,
    pub max_ceiling: f64,
    pub setback_violation_threshold: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PhaseSettings {
    pub setback_vl: f64,
    pub decay: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NoSlowSettings {
    pub threshold: f64,
    pub setback_vl: f64,
    pub decay: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KnockbackSettings {
    pub setback_decay_multiplier: f64,
    pub threshold: f64,
    pub immediate_setback_threshold: f64,
    pub max_advantage: f64,
    pub max_ceiling: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ExplosionSettings {
    pub threshold: f64,
    pub setback_vl: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TimerSettings {
    pub setback_vl: f64,
    pub drift_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TimerLimitSettings {
    pub ping_abuse_limit_threshold_ms: i64,
    pub drift_ms: f64,
    pub setback_vl: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NegativeTimerSettings {
    pub drift_ms: f64,
    pub setback_vl: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VehicleTimerSettings {
    pub setback_vl: f64,
    pub drift_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FastBreakSettings {
    pub break_threshold_ms: f64,
    pub delay_threshold_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ReachSettings {
    pub threshold: f64,
    pub block_impossible_hits: bool,
    pub enable_post_packet: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ExploitSettings {
    pub allow_sprint_jumping_when_using_elytra: bool,
    pub allow_building_on_ghostblocks: bool,
    pub distance_to_check_for_ghostblocks: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PacketOrderISettings {
    pub exempt_placing_while_digging: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatCSettings {
    pub exempt_regex: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaceCancelVlSettings {
    pub air_liquid_place: i32,
    pub fabricated_place: i32,
    pub far_place: i32,
    pub position_place: i32,
    pub rotation_place: i32,
    pub default_cancel_vl: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CheckOverride {
    pub decay: Option<f64>,
    pub setback_vl: Option<f64>,
    pub cancel_vl: Option<i32>,
    pub display_name: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PunishmentGroupConfig {
    pub name: String,
    pub checks: Vec<String>,
    pub commands: Vec<String>,
    pub remove_violations_after_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MessagesConfig {
    pub prefix: String,
    pub alerts_format: String,
    pub alerts_format_proxy: String,
    pub alerts_enabled: String,
    pub alerts_disabled: String,
    pub verbose_enabled: String,
    pub verbose_disabled: String,
    pub brands_enabled: String,
    pub brands_disabled: String,
    pub client_brand_format: String,
    pub experimental_symbol: String,
    pub disconnect_timeout: String,
    pub disconnect_closed: String,
    pub disconnect_error: String,
    pub reloaded: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordConfig {
    pub enabled: bool,
    pub webhook: String,
    pub disable_webhook_validation: bool,
    pub embed_title: String,
    pub embed_color: String,
    pub include_timestamp: bool,
    pub include_verbose: bool,
    pub backtick_replacement_char: String,
    pub violation_content: Vec<String>,
}

/// OP alert visibility, instant rubberband setback on logged flags, and kick -> repeat-ban rules.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EnforcementConfig {
    pub op_auto_alerts: bool,
    pub join_grace_ms: u64,
    pub setback_on_log: bool,
    pub setback_cooldown_ms: u64,
    pub kick_vl_threshold: usize,
    pub repeat_ban_vl_threshold: usize,
    pub kick_message: String,
    pub ban_message: String,
}

impl Default for EnforcementConfig {
    fn default() -> Self {
        Self {
            op_auto_alerts: true,
            join_grace_ms: 6_000,
            setback_on_log: false,
            setback_cooldown_ms: 600,
            kick_vl_threshold: 35,
            repeat_ban_vl_threshold: 15,
            kick_message: "[Grim] You have been kicked for excessive violations (%check% x%vl%). Repeat offenses will result in a ban!".to_owned(),
            ban_message: "[Grim] You have been banned for repeat cheating offenses (%check% x%vl%).".to_owned(),
        }
    }
}

impl Default for AlertSettings {
    fn default() -> Self {
        Self {
            print_to_console: true,
            proxy_send: false,
            proxy_receive: false,
        }
    }
}

impl Default for VerboseSettings {
    fn default() -> Self {
        Self {
            print_to_console: false,
        }
    }
}

impl Default for ClientBrandSettings {
    fn default() -> Self {
        Self {
            ignored_clients: vec![
                "^vanilla$".to_owned(),
                "^fabric$".to_owned(),
                "^quilt$".to_owned(),
                "^lunarclient:v\\d+\\.\\d+\\.\\d+-\\d{4},(?:fabric|forge)$".to_owned(),
                "^Feather Fabric$".to_owned(),
                "^labymod$".to_owned(),
            ],
            disconnect_blacklisted_forge_versions: true,
        }
    }
}

impl Default for SpectatorSettings {
    fn default() -> Self {
        Self {
            hide_regardless: false,
            allowed_worlds: vec![String::new()],
        }
    }
}

impl Default for SimulationSettings {
    fn default() -> Self {
        Self {
            setback_decay_multiplier: 0.999,
            threshold: 0.001,
            immediate_setback_threshold: 0.1,
            max_advantage: 1.0,
            max_ceiling: 4.0,
            setback_violation_threshold: 1.0,
        }
    }
}

impl Default for PhaseSettings {
    fn default() -> Self {
        Self {
            setback_vl: 1.0,
            decay: 0.005,
        }
    }
}

impl Default for NoSlowSettings {
    fn default() -> Self {
        Self {
            threshold: 0.001,
            setback_vl: 5.0,
            decay: 0.05,
        }
    }
}

impl Default for KnockbackSettings {
    fn default() -> Self {
        Self {
            setback_decay_multiplier: 0.999,
            threshold: 0.001,
            immediate_setback_threshold: 0.1,
            max_advantage: 1.0,
            max_ceiling: 4.0,
        }
    }
}

impl Default for ExplosionSettings {
    fn default() -> Self {
        Self {
            threshold: 0.001,
            setback_vl: 3.0,
        }
    }
}

impl Default for TimerSettings {
    fn default() -> Self {
        Self {
            setback_vl: 10.0,
            drift_ms: 120.0,
        }
    }
}

impl Default for TimerLimitSettings {
    fn default() -> Self {
        Self {
            ping_abuse_limit_threshold_ms: 1000,
            drift_ms: 120.0,
            setback_vl: 10.0,
        }
    }
}

impl Default for NegativeTimerSettings {
    fn default() -> Self {
        Self {
            drift_ms: 1200.0,
            setback_vl: -1.0,
        }
    }
}

impl Default for VehicleTimerSettings {
    fn default() -> Self {
        Self {
            setback_vl: 10.0,
            drift_ms: 120.0,
        }
    }
}

impl Default for FastBreakSettings {
    fn default() -> Self {
        Self {
            break_threshold_ms: 1000.0,
            delay_threshold_ms: 1000.0,
        }
    }
}

impl Default for ReachSettings {
    fn default() -> Self {
        Self {
            threshold: 0.0005,
            block_impossible_hits: true,
            enable_post_packet: false,
        }
    }
}

impl Default for ExploitSettings {
    fn default() -> Self {
        Self {
            allow_sprint_jumping_when_using_elytra: true,
            allow_building_on_ghostblocks: true,
            distance_to_check_for_ghostblocks: 2,
        }
    }
}

impl Default for PacketOrderISettings {
    fn default() -> Self {
        Self {
            exempt_placing_while_digging: false,
        }
    }
}

impl Default for ChatCSettings {
    fn default() -> Self {
        Self { exempt_regex: None }
    }
}

impl Default for PlaceCancelVlSettings {
    fn default() -> Self {
        Self {
            air_liquid_place: 0,
            fabricated_place: 5,
            far_place: 5,
            position_place: 5,
            rotation_place: 5,
            default_cancel_vl: 5,
        }
    }
}

impl Default for MessagesConfig {
    fn default() -> Self {
        Self {
            prefix: "&bGrim &8\u{00BB}".to_owned(),
            alerts_format: "%prefix% &f%player% &bfailed <hover:show_text:\"&b%check_name%%experimental%\n&8Description: &f%description%\">&f%check_name%%experimental%</hover> &f(x&c%vl%&f) &7%verbose%".to_owned(),
            alerts_format_proxy: "%prefix% &f[&cproxy&f] &f%player% &bfailed &f%check_name%%experimental% &f(x&c%vl%&f) &7%verbose%".to_owned(),
            alerts_enabled: "%prefix% &fAlerts enabled".to_owned(),
            alerts_disabled: "%prefix% &fAlerts disabled".to_owned(),
            verbose_enabled: "%prefix% &fVerbose enabled".to_owned(),
            verbose_disabled: "%prefix% &fVerbose disabled".to_owned(),
            brands_enabled: "%prefix% &fBrands enabled".to_owned(),
            brands_disabled: "%prefix% &fBrands disabled".to_owned(),
            client_brand_format: "%prefix% &f%player% joined using %brand%".to_owned(),
            experimental_symbol: "*".to_owned(),
            disconnect_timeout: "<lang:disconnect.timeout>".to_owned(),
            disconnect_closed: "<lang:disconnect.closed>".to_owned(),
            disconnect_error: "<red>An error occurred whilst processing packets. Please contact the administrators.".to_owned(),
            reloaded: "%prefix% &fConfig has been reloaded.".to_owned(),
        }
    }
}

impl Default for DiscordConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            webhook: String::new(),
            disable_webhook_validation: false,
            embed_title: "**Grim Alert**".to_owned(),
            embed_color: "#00FFFF".to_owned(),
            include_timestamp: true,
            include_verbose: true,
            backtick_replacement_char: "\u{02CB}".to_owned(),
            violation_content: vec![
                "**Player**: `%player%`".to_owned(),
                "**Check**: %check%".to_owned(),
                "**Violations**: %violations%".to_owned(),
                "**Client Version**: %version%".to_owned(),
                "**Brand**: `%brand%`".to_owned(),
                "**Ping**: %ping%".to_owned(),
                "**TPS**: %tps%".to_owned(),
            ],
        }
    }
}

impl Default for GrimConfig {
    fn default() -> Self {
        Self {
            alerts: AlertSettings::default(),
            verbose: VerboseSettings::default(),
            client_brand: ClientBrandSettings::default(),
            spectators: SpectatorSettings::default(),
            simulation: SimulationSettings::default(),
            phase: PhaseSettings::default(),
            no_slow: NoSlowSettings::default(),
            knockback: KnockbackSettings::default(),
            explosion: ExplosionSettings::default(),
            timer_a: TimerSettings::default(),
            timer_limit: TimerLimitSettings::default(),
            negative_timer: NegativeTimerSettings::default(),
            vehicle_timer: VehicleTimerSettings::default(),
            fast_break: FastBreakSettings::default(),
            reach: ReachSettings::default(),
            exploit: ExploitSettings::default(),
            packet_order_i: PacketOrderISettings::default(),
            chat_c: ChatCSettings::default(),
            place_cancel_vl: PlaceCancelVlSettings::default(),
            checks: HashMap::new(),
            punishments: default_punishments(),
            messages: MessagesConfig::default(),
            discord: DiscordConfig::default(),
            enforcement: EnforcementConfig::default(),
            max_transaction_time: 60,
            disable_pong_cancelling: false,
            disable_default_resync_handler: false,
            cancel_duplicate_packet: true,
            ignore_duplicate_packet_rotation: false,
            experimental_checks: false,
            exempt_elytra: false,
            force_stuck_speed: true,
            force_slow_movement: true,
            reset_item_usage_on_item_update: true,
            reset_item_usage_on_attack: true,
            reset_item_usage_on_slot_change: true,
            reset_item_usage_on_item_use: true,
            packet_spam_threshold: 100,
            debug_packet_cancel: false,
            max_ping_out_of_flying: 1000,
            max_ping_firework_boost: 1000,
            update_permission_ticks: -1,
            test_mode: false,
        }
    }
}

/// Default punishment groups matching GrimAC `resources/punishments/en.yml`.
#[must_use]
pub fn default_punishments() -> Vec<PunishmentGroupConfig> {
    let g = |name: &str, checks: &[&str], commands: &[&str]| PunishmentGroupConfig {
        name: name.to_owned(),
        checks: checks.iter().map(|s| (*s).to_owned()).collect(),
        commands: commands.iter().map(|s| (*s).to_owned()).collect(),
        remove_violations_after_secs: 300,
    };
    vec![
        g(
            "Simulation",
            &["Simulation", "GroundSpoof", "Timer", "TimerLimit", "NoFall"],
            &["100:40 [alert]", "1:1 [log]", "100:100 [webhook]", "100:100 [proxy]"],
        ),
        g(
            "Knockback",
            &["Knockback", "Explosion"],
            &["5:5 [alert]", "1:1 [log]", "20:20 [webhook]", "20:20 [proxy]"],
        ),
        g(
            "Post",
            &["Post"],
            &["20:20 [alert]", "1:1 [log]", "40:40 [webhook]", "40:40 [proxy]"],
        ),
        g(
            "BadPackets",
            &["BadPackets", "PacketOrder", "Crash"],
            &["20:20 [alert]", "1:1 [log]", "40:40 [webhook]", "40:40 [proxy]"],
        ),
        g(
            "Reach",
            &["Reach"],
            &["1:1 [alert]", "1:1 [log]", "1:1 [webhook]", "1:1 [proxy]"],
        ),
        g(
            "Hitboxes",
            &["Hitboxes"],
            &["5:3 [alert]", "1:1 [log]", "5:3 [webhook]", "5:3 [proxy]"],
        ),
        g(
            "Misc",
            &[
                "Vehicle",
                "NoSlow",
                "Sprint",
                "MultiActions",
                "Place",
                "Baritone",
                "Break",
                "TransactionOrder",
                "Elytra",
                "Chat",
                "Exploit",
            ],
            &["10:5 [alert]", "1:1 [log]", "20:10 [webhook]", "20:10 [proxy]"],
        ),
        g(
            "Combat",
            &["Interact", "Aim", "FastStab"],
            &["20:40 [alert]", "1:1 [log]"],
        ),
        g("Autoclicker", &["Autoclicker"], &["20:40 [alert]", "1:1 [log]"]),
    ]
}

impl GrimConfig {
    /// Parse and normalize configuration from a TOML string (used by host-managed storage such as Calcite `data_folder`).
    pub fn from_toml_str(text: &str) -> Result<Self, String> {
        let mut cfg: Self =
            toml::from_str(text).map_err(|e| format!("failed to parse config: {e}"))?;
        cfg.normalize();
        Ok(cfg)
    }

    /// Serialize this configuration to pretty TOML.
    pub fn to_toml_string(&self) -> Result<String, String> {
        toml::to_string_pretty(self).map_err(|e| format!("failed to serialize config: {e}"))
    }

    /// Load configuration from `path`, creating a default TOML file if missing.
    pub fn load_or_create(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            let mut cfg = Self::default();
            cfg.normalize();
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(serialized) = toml::to_string_pretty(&cfg) {
                let _ = fs::write(path, serialized);
            }
            return Ok(cfg);
        }
        let text = fs::read_to_string(path).map_err(|e| format!("failed to read config: {e}"))?;
        Self::from_toml_str(&text)
    }

    /// Apply GrimAC bounds normalization matching `BaseConfigManager` and check `onReload`.
    pub fn normalize(&mut self) {
        self.max_transaction_time = self.max_transaction_time.clamp(1, 180);
        if self.update_permission_ticks <= 0 {
            self.update_permission_ticks = -1;
        }
        if !(2..=4).contains(&self.exploit.distance_to_check_for_ghostblocks) {
            self.exploit.distance_to_check_for_ghostblocks = 2;
        }
        if self.simulation.immediate_setback_threshold == -1.0 {
            self.simulation.immediate_setback_threshold = f64::MAX;
        }
        if self.simulation.max_advantage == -1.0 {
            self.simulation.max_advantage = f64::MAX;
        }
        if self.knockback.immediate_setback_threshold < 0.0 {
            self.knockback.immediate_setback_threshold = f64::MAX;
        }
        if self.knockback.max_advantage < 0.0 {
            self.knockback.max_advantage = f64::MAX;
        }
    }
}
