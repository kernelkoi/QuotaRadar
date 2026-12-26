//! 机场套餐额度：优先直连机场面板 `/api/subscribe`（只读，凭据仅在内存中从 QuotaPilot
//! DPAPI 文件解密，不落日志/数据库）；失败时回退只读解析 Clash Verge 的 `profiles.yaml`
//! 当前订阅 `extra.upload/download/total/expire`，不修改 Clash 配置。
//!
//! 数据新鲜度：`captured_at` 记录本机实际采集时间，保证额度趋势能按采样节奏积累。

use crate::models::{PoolSnapshot, QuotaWindow, Settings, PLATFORM_CLASH};
use crate::providers::CollectResult;
use crate::quota_history::PanelSubscribe;
use crate::storage::Store;
use serde::Deserialize;
use std::path::{Path, PathBuf};

const DEFAULT_APP_DIR: &str = "io.github.clash-verge-rev.clash-verge-rev";
/// 最近一次从 profiles.yaml 读到的订阅 uid：profiles.yaml 暂时读不到时沿用，
/// 避免 pool_id 在 `clash:{uid}` 与 `clash:panel-{plan_id}` 之间跳变导致历史曲线断档。
const PROFILE_UID_KEY: &str = "clash_profile_uid";

#[derive(Debug, Default, Deserialize)]
struct ProfilesFile {
    #[serde(default)]
    current: Option<String>,
    #[serde(default)]
    items: Vec<ProfileItem>,
}

#[derive(Debug, Default, Deserialize)]
struct ProfileItem {
    #[serde(default)]
    uid: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    updated: Option<i64>,
    #[serde(default)]
    extra: Option<ProfileExtra>,
}

#[derive(Debug, Default, Deserialize, Clone, Copy)]
struct ProfileExtra {
    #[serde(default)]
    upload: Option<i64>,
    #[serde(default)]
    download: Option<i64>,
    #[serde(default)]
    total: Option<i64>,
    #[serde(default)]
    expire: Option<i64>,
}

fn config_dir(settings: &Settings) -> Option<PathBuf> {
    let raw = settings.clash_config_dir.trim();
    if !raw.is_empty() {
        return Some(PathBuf::from(raw));
    }
    std::env::var("APPDATA")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|appdata| Path::new(&appdata).join(DEFAULT_APP_DIR))
}

fn parse_profiles(text: &str) -> Result<ProfilesFile, String> {
    serde_yaml_ng::from_str::<ProfilesFile>(text).map_err(|e| format!("profiles.yaml 解析失败：{e}"))
}

/// 选择一个带有效额度（total > 0）的订阅：优先 `current` 指向的项，
/// 否则取最近更新过的可用 remote。
fn pick_item<'a>(profiles: &'a ProfilesFile) -> Option<&'a ProfileItem> {
    let usable = |it: &ProfileItem| {
        it.extra
            .as_ref()
            .map(|e| e.total.unwrap_or(0) > 0)
            .unwrap_or(false)
            && it.kind.as_deref().map(|k| k == "remote").unwrap_or(true)
    };
    if let Some(cur) = profiles.current.as_deref() {
        if let Some(it) = profiles.items.iter().find(|it| it.uid == cur && usable(it)) {
            return Some(it);
        }
    }
    profiles
        .items
        .iter()
        .filter(|it| usable(it))
        .max_by_key(|it| it.updated.unwrap_or(0))
}

fn snapshot_from(profiles: &ProfilesFile, now: i64) -> Option<PoolSnapshot> {
    let item = pick_item(profiles)?;
    let extra = item.extra?;
    let total = extra.total.filter(|t| *t > 0)?;
    let used = extra
        .upload
        .unwrap_or(0)
        .max(0)
        .saturating_add(extra.download.unwrap_or(0).max(0));
    let used_percent = ((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0);
    let remaining_percent = (100.0 - used_percent).clamp(0.0, 100.0);
    let expire = extra.expire.filter(|e| *e > 0);
    let name = item.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "机场订阅".into());
    Some(PoolSnapshot {
        platform: PLATFORM_CLASH.into(),
        pool_id: format!("clash:{}", if item.uid.is_empty() { name.clone() } else { item.uid.clone() }),
        pool_label: format!("{name} · 机场额度"),
        plan_type: Some("订阅套餐".into()),
        account_hint: None,
        windows: vec![QuotaWindow {
            kind: "billing".into(),
            label: "本周期流量额度".into(),
            used_percent,
            remaining_percent,
            window_minutes: None,
            resets_at: expire,
        }],
        reset_credits: None,
        // 采集时间用当前时间：订阅 extra 可能长期不刷新，采样时间必须按采集节奏记录
        captured_at: now,
        source: "clash-profile".into(),
        is_real: true,
        status: "ok".into(),
        error: None,
        total_bytes: Some(total),
        used_bytes: Some(used),
        // 额外字段：已用/总额（字节），供前端显示 GB，不参与百分比规划
    })
    .map(|mut snap| {
        snap.account_hint = Some(format!("{} / {} GB", bytes_gb(used), bytes_gb(total)));
        snap
    })
}

fn bytes_gb(bytes: i64) -> String {
    format!("{:.2}", bytes as f64 / 1024.0 / 1024.0 / 1024.0)
}

/// 从 profiles.yaml 中取当前订阅项的 uid（沿用为 pool_id，保证从 profiles.yaml 切到面板直连后历史采样不断档）。
fn profiles_uid(profiles: &ProfilesFile) -> Option<String> {
    let item = pick_item(profiles).or_else(|| {
        let cur = profiles.current.as_deref()?;
        profiles.items.iter().find(|it| it.uid == cur)
    })?;
    let uid = item.uid.trim();
    (!uid.is_empty()).then(|| uid.to_string())
}

fn profile_uid(settings: &Settings) -> Option<String> {
    let dir = config_dir(settings)?;
    let text = std::fs::read_to_string(dir.join("profiles.yaml")).ok()?;
    let profiles = parse_profiles(&text).ok()?;
    profiles_uid(&profiles)
}

fn remember_uid(store: &Store, uid: &str) {
    let uid = uid.trim();
    if !uid.is_empty() && store.get_kv(PROFILE_UID_KEY).as_deref() != Some(uid) {
        store.set_kv(PROFILE_UID_KEY, uid);
    }
}

/// 面板直连时使用的 pool_id 后缀：优先本轮读到的 profiles.yaml uid，读不到时沿用上次记录的 uid。
fn resolve_pool_uid(settings: &Settings, store: &Store) -> Option<String> {
    if let Some(uid) = profile_uid(settings) {
        remember_uid(store, &uid);
        return Some(uid);
    }
    store
        .get_kv(PROFILE_UID_KEY)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 用面板 `/api/subscribe` 的已用/总额构造机场额度池快照。
fn snapshot_from_panel(sub: &PanelSubscribe, uid: Option<&str>, now: i64) -> Option<PoolSnapshot> {
    let total = sub.total_bytes;
    if total <= 0 {
        return None;
    }
    let used = sub.used_bytes.max(0);
    let used_percent = ((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0);
    let remaining_percent = (100.0 - used_percent).clamp(0.0, 100.0);
    let expire = sub
        .next_reset_at
        .filter(|e| *e > 0)
        .or(sub.expired_at.filter(|e| *e > 0));
    let name = sub.plan_name.trim();
    let name = if name.is_empty() { "机场订阅" } else { name };
    let suffix = match uid.map(str::trim).filter(|u| !u.is_empty()) {
        Some(u) => u.to_string(),
        None => match sub.plan_id {
            Some(id) => format!("panel-{id}"),
            None => "panel".to_string(),
        },
    };
    Some(PoolSnapshot {
        platform: PLATFORM_CLASH.into(),
        pool_id: format!("clash:{suffix}"),
        pool_label: format!("{name} · 机场额度"),
        plan_type: Some("订阅套餐".into()),
        account_hint: Some(format!("{} / {} GB", bytes_gb(used), bytes_gb(total))),
        windows: vec![QuotaWindow {
            kind: "billing".into(),
            label: "本周期流量额度".into(),
            used_percent,
            remaining_percent,
            window_minutes: None,
            resets_at: expire,
        }],
        reset_credits: None,
        captured_at: now,
        source: "clash-panel".into(),
        is_real: true,
        status: "ok".into(),
        error: None,
        total_bytes: Some(total),
        used_bytes: Some(used),
    })
}

/// 回退路径：只读解析 Clash Verge profiles.yaml 当前订阅的额度信息。
fn collect_from_profile(settings: &Settings, store: &Store, now: i64) -> CollectResult {
    let Some(dir) = config_dir(settings) else {
        return CollectResult {
            platform: PLATFORM_CLASH.into(),
            snapshots: vec![],
            state: "unconfigured".into(),
            message: Some("未找到 APPDATA，无法定位 Clash Verge 配置目录".into()),
        };
    };
    let path = dir.join("profiles.yaml");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            return CollectResult {
                platform: PLATFORM_CLASH.into(),
                snapshots: vec![],
                state: "unconfigured".into(),
                message: Some(format!("未找到 Clash Verge 配置 {}（{e}）", path.display())),
            }
        }
    };
    let profiles = match parse_profiles(&text) {
        Ok(p) => p,
        Err(e) => {
            return CollectResult {
                platform: PLATFORM_CLASH.into(),
                snapshots: vec![],
                state: "error".into(),
                message: Some(e),
            }
        }
    };
    match snapshot_from(&profiles, now) {
        Some(snap) => {
            if let Some(uid) = profiles_uid(&profiles) {
                remember_uid(store, &uid);
            }
            CollectResult {
                platform: PLATFORM_CLASH.into(),
                snapshots: vec![snap],
                state: "ok".into(),
                message: None,
            }
        }
        None => CollectResult {
            platform: PLATFORM_CLASH.into(),
            snapshots: vec![],
            state: "unconfigured".into(),
            message: Some("profiles.yaml 中没有带额度信息的订阅".into()),
        },
    }
}

pub async fn collect(settings: &Settings, store: &Store, now: i64) -> CollectResult {
    if !settings.clash_quota_enabled {
        return CollectResult {
            platform: PLATFORM_CLASH.into(),
            snapshots: vec![],
            state: "disabled".into(),
            message: Some("已在设置中关闭机场额度采集".into()),
        };
    }
    // 主路径：直连机场面板官方只读接口（与每日明细同源，不再依赖 Clash 刷新订阅的缓存）
    let panel_err = match crate::quota_history::fetch_panel_subscribe().await {
        Ok(sub) => match snapshot_from_panel(&sub, resolve_pool_uid(settings, store).as_deref(), now) {
            Some(snap) => {
                return CollectResult {
                    platform: PLATFORM_CLASH.into(),
                    snapshots: vec![snap],
                    state: "ok".into(),
                    message: None,
                }
            }
            None => "机场面板没有返回有效的总额度".to_string(),
        },
        Err(e) => e,
    };
    let fallback = collect_from_profile(settings, store, now);
    if fallback.state == "ok" {
        crate::log::warning!("机场面板采集失败，已回退读取 Clash Verge 订阅：{panel_err}");
        return fallback;
    }
    let fallback_msg = fallback.message.unwrap_or(fallback.state);
    CollectResult {
        platform: PLATFORM_CLASH.into(),
        snapshots: vec![],
        state: "error".into(),
        message: Some(format!("机场面板采集失败（{panel_err}）；Clash 订阅回退失败（{fallback_msg}）")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
current: uid-2
items:
  - uid: uid-1
    type: merge
    updated: 1700000000
  - uid: uid-2
    type: remote
    name: 天玑云
    updated: 1797748105
    url: https://example.invalid/sub
    extra:
      upload: 18126133379
      download: 94673438160
      total: 214748364800
      expire: 1799023833
  - uid: uid-3
    type: remote
    name: 无额度
    updated: 1
"#;

    fn settings() -> Settings {
        Settings::default()
    }


    #[test]
    fn picks_current_profile_and_maps_percent() {
        let p = parse_profiles(SAMPLE).unwrap();
        let snap = snapshot_from(&p,1800000000).unwrap();
        assert_eq!(snap.platform, PLATFORM_CLASH);
        assert!(snap.pool_label.contains("天玑云"));
        let w = &snap.windows[0];
        // 105.05 / 200 GB ≈ 52.5%
        assert!((w.used_percent - 52.53).abs() < 0.1, "used={}", w.used_percent);
        assert_eq!(w.resets_at, Some(1799023833));
        assert_eq!(snap.captured_at, 1800000000);
        assert!(snap.total_bytes.unwrap() > 0);
        assert!(snap.used_bytes.unwrap() > 0);
    }

    #[test]
    fn falls_back_to_first_usable_when_current_missing() {
        let mut p = parse_profiles(SAMPLE).unwrap();
        p.current = Some("nope".into());
        let snap = snapshot_from(&p,1800000000).unwrap();
        assert_eq!(snap.pool_id, "clash:uid-2");
    }

    #[test]
    fn no_usable_profile_returns_none() {
        let p = parse_profiles("current: x\nitems:\n  - uid: x\n    type: remote\n").unwrap();
        assert!(snapshot_from(&p,1).is_none());
    }

    #[test]
    fn panel_subscribe_builds_snapshot_and_keeps_uid_pool_id() {
        let sub = PanelSubscribe {
            plan_id: Some(7),
            plan_name: "AI 住宅原生 IP".into(),
            total_bytes: 200 * 1024 * 1024 * 1024,
            used_bytes: 100 * 1024 * 1024 * 1024,
            next_reset_at: Some(1800000000),
            ..Default::default()
        };
        let snap = snapshot_from_panel(&sub, Some("uid-2"), 1800000000).unwrap();
        assert_eq!(snap.pool_id, "clash:uid-2");
        assert_eq!(snap.source, "clash-panel");
        assert_eq!(snap.pool_label, "AI 住宅原生 IP · 机场额度");
        assert_eq!(snap.account_hint.as_deref(), Some("100.00 / 200.00 GB"));
        assert!((snap.windows[0].used_percent - 50.0).abs() < 0.01);
        assert_eq!(snap.windows[0].resets_at, Some(1800000000));
        // 结构化字节数供总览卡片计算当天平均可用额度
        assert_eq!(snap.total_bytes, Some(200 * 1024 * 1024 * 1024));
        assert_eq!(snap.used_bytes, Some(100 * 1024 * 1024 * 1024));
    }

    #[test]
    fn panel_subscribe_without_uid_uses_plan_id() {
        let sub = PanelSubscribe {
            plan_id: Some(9),
            plan_name: "测试".into(),
            total_bytes: 100,
            used_bytes: 10,
            ..Default::default()
        };
        let snap = snapshot_from_panel(&sub, None, 1).unwrap();
        assert_eq!(snap.pool_id, "clash:panel-9");
        assert!((snap.windows[0].used_percent - 10.0).abs() < 0.01);
    }

    #[test]
    fn panel_pool_id_keeps_last_profile_uid_when_profiles_unreadable() {
        let store = Store::open_memory().unwrap();
        let mut s = settings();
        // 指向不存在的目录：本轮读不到 profiles.yaml
        s.clash_config_dir = std::env::temp_dir()
            .join("qr-clash-missing-dir-for-test")
            .to_string_lossy()
            .into_owned();
        assert_eq!(resolve_pool_uid(&s, &store), None);
        // 之前记录过 uid：沿用，pool_id 不会退回 clash:panel-{plan_id}
        remember_uid(&store, "uid-2");
        assert_eq!(resolve_pool_uid(&s, &store).as_deref(), Some("uid-2"));
        // 空白 uid 不写入，不覆盖已有记录
        remember_uid(&store, "  ");
        assert_eq!(store.get_kv(PROFILE_UID_KEY).as_deref(), Some("uid-2"));
    }

    #[test]
    fn expire_zero_is_treated_as_none() {
        let text = SAMPLE.replace("expire: 1799023833", "expire: 0");
        let p = parse_profiles(&text).unwrap();
        let snap = snapshot_from(&p,1800000000).unwrap();
        assert_eq!(snap.windows[0].resets_at, None);
    }
}
