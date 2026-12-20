//! 机场订阅额度：只读解析 Clash Verge 的 `profiles.yaml`，取当前订阅的
//! `extra.upload/download/total/expire`，不读取任何账号凭证、不修改 Clash 配置。
//!
//! 数据新鲜度：`extra` 只在 Clash Verge 刷新订阅时更新；快照的 `captured_at`
//! 记录本机实际采集时间，保证额度趋势能按采样节奏积累（订阅侧的更新时间可能长期不变）。

use crate::models::{PoolSnapshot, QuotaWindow, Settings, PLATFORM_CLASH};
use crate::providers::CollectResult;
use serde::Deserialize;
use std::path::{Path, PathBuf};

const DEFAULT_APP_DIR: &str = "io.github.clash-verge-rev.clash-verge-rev";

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
    let used = extra.upload.unwrap_or(0).max(0) + extra.download.unwrap_or(0).max(0);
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

pub fn collect(settings: &Settings, now: i64) -> CollectResult {
    if !settings.clash_quota_enabled {
        return CollectResult {
            platform: PLATFORM_CLASH.into(),
            snapshots: vec![],
            state: "disabled".into(),
            message: Some("已在设置中关闭机场额度采集".into()),
        };
    }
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
        Some(snap) => CollectResult {
            platform: PLATFORM_CLASH.into(),
            snapshots: vec![snap],
            state: "ok".into(),
            message: None,
        },
        None => CollectResult {
            platform: PLATFORM_CLASH.into(),
            snapshots: vec![],
            state: "unconfigured".into(),
            message: Some("profiles.yaml 中没有带额度信息的订阅".into()),
        },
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
    fn expire_zero_is_treated_as_none() {
        let text = SAMPLE.replace("expire: 1799023833", "expire: 0");
        let p = parse_profiles(&text).unwrap();
        let snap = snapshot_from(&p,1800000000).unwrap();
        assert_eq!(snap.windows[0].resets_at, None);
    }
}
