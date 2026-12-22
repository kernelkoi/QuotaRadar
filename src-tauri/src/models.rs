use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PLATFORM_CODEX: &str = "codex";
pub const PLATFORM_AGY: &str = "agy";
/// 机场订阅额度（优先直连机场面板只读接口，失败回退读取 Clash Verge profiles.yaml）
pub const PLATFORM_CLASH: &str = "clash";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuotaWindow {
    /// "short" | "weekly" | "other"
    pub kind: String,
    pub label: String,
    pub used_percent: f64,
    pub remaining_percent: f64,
    pub window_minutes: Option<i64>,
    pub resets_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResetCredit {
    pub id: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub status: String,
    pub granted_at: Option<i64>,
    pub expires_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResetCredits {
    pub available_count: i64,
    #[serde(default)]
    pub credits: Vec<ResetCredit>,
}

/// 一个额度池（平台内按 limitId / 手动池 / 模拟池区分）的一次采集结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PoolSnapshot {
    pub platform: String,
    pub pool_id: String,
    pub pool_label: String,
    pub plan_type: Option<String>,
    /// 仅展示脱敏后的账户提示，不保存任何凭证。
    pub account_hint: Option<String>,
    pub windows: Vec<QuotaWindow>,
    pub reset_credits: Option<ResetCredits>,
    pub captured_at: i64,
    /// codex-app-server | agy-cli | manual | mock
    pub source: String,
    /// 只有来自官方本地接口的数据才为 true；手动输入与模拟数据均为 false。
    pub is_real: bool,
    /// ok | stale | error | unconfigured
    pub status: String,
    pub error: Option<String>,
    /// 机场套餐总额度（字节）；仅机场额度池填写，其他平台为 None
    #[serde(default)]
    pub total_bytes: Option<i64>,
    /// 机场套餐已用额度（字节）；仅机场额度池填写，其他平台为 None
    #[serde(default)]
    pub used_bytes: Option<i64>,
}

// 设置相关的结构体统一使用结构体级 serde(default)：以后新增字段时，旧库里缺少该字段的
// JSON 仍能解析并取默认值，而不是整份设置解析失败后被回退为默认值。

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Phase {
    pub key: String,
    pub label: String,
    pub days: f64,
    pub share_percent: f64,
}

/// `Default` 即默认策略（见 `planner::default_plan`）。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanConfig {
    /// front_loaded | uniform
    pub mode: String,
    pub phases: Vec<Phase>,
    pub deviation_threshold_percent: f64,
    /// 用户手动启用的临时加速消耗策略（仅在收到官方重置公告后由用户确认启用）。
    pub temp_boost: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    pub enabled: bool,
    /// 发现新的重置情报（tokenusage.dev 新条目）时提醒
    pub intel_new: bool,
    /// 疑似提前重置 / 额度恢复等异常（二次采样确认后）时提醒
    pub anomaly: bool,
    /// 额度池进入新的重置周期（含 5 小时短周期与周额度）时提醒
    pub reset: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self { enabled: true, intel_new: true, anomaly: true, reset: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AgyManual {
    /// 短周期剩余百分比（0-100），None 表示未填写
    pub short_remaining_percent: Option<f64>,
    pub short_resets_at: Option<i64>,
    pub short_window_minutes: Option<i64>,
    pub weekly_remaining_percent: Option<f64>,
    pub weekly_resets_at: Option<i64>,
    pub weekly_window_minutes: Option<i64>,
}

impl Default for AgyManual {
    fn default() -> Self {
        Self {
            short_remaining_percent: None,
            short_resets_at: None,
            short_window_minutes: Some(300),
            weekly_remaining_percent: None,
            weekly_resets_at: None,
            weekly_window_minutes: Some(10080),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub refresh_provider_minutes: u32,
    pub refresh_intel_minutes: u32,
    pub notifications: NotificationSettings,
    /// light | dark
    pub theme: String,
    pub codex_enabled: bool,
    /// cli | manual | mock | off
    pub agy_mode: String,
    pub agy_manual: AgyManual,
    pub tokenusage_enabled: bool,
    /// 登录 Windows 后在后台启动（驻留托盘）并开始采集
    pub autostart: bool,
    /// 是否采集机场订阅额度（优先直连机场面板，失败回退 Clash Verge profiles.yaml，只读）
    pub clash_quota_enabled: bool,
    /// Clash Verge 配置目录；空字符串表示自动探测 %APPDATA% 下的默认目录
    pub clash_config_dir: String,
    /// 是否采集本机代理端口流量（读 mihomo external-controller，只读）
    pub traffic_enabled: bool,
    /// 流量历史保留天数
    pub traffic_retention_days: u32,
    pub plans: BTreeMap<String, PlanConfig>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            refresh_provider_minutes: 5,
            refresh_intel_minutes: 5,
            notifications: NotificationSettings::default(),
            theme: "light".into(),
            codex_enabled: true,
            agy_mode: "cli".into(),
            agy_manual: AgyManual::default(),
            tokenusage_enabled: true,
            autostart: false,
            clash_quota_enabled: true,
            clash_config_dir: String::new(),
            traffic_enabled: true,
            traffic_retention_days: 30,
            plans: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ProviderRuntime {
    pub platform: String,
    pub state: String, // ok | error | unconfigured | disabled
    pub message: Option<String>,
    pub last_attempt_at: Option<i64>,
    pub last_success_at: Option<i64>,
    /// 连续采集失败后的下次自动重试时间；为 None 表示不在退避期。手动刷新不受退避限制。
    #[serde(default)]
    pub next_retry_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IntelItem {
    pub uid: String,
    pub source: String,
    pub platform: String,
    pub post_id: String,
    pub url: String,
    pub event_type: String,
    pub reset_type: Option<String>,
    pub title: String,
    pub summary: String,
    pub posted_at: i64,
    pub discovered_at: i64,
    pub credibility: String,
    pub is_read: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventItem {
    pub id: i64,
    pub platform: String,
    pub pool_id: String,
    pub kind: String,
    pub window_kind: Option<String>,
    pub detected_at: i64,
    pub title: String,
    pub detail: String,
}
