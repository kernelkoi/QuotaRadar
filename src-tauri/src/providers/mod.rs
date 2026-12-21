use crate::models::{PoolSnapshot, Settings};

pub mod agy;
pub mod clash_quota;
pub mod codex;

#[derive(Clone, Debug)]
pub struct CollectResult {
    pub platform: String,
    /// 成功时返回本次采集到的池快照（可能为空，例如未配置手动数据）
    pub snapshots: Vec<PoolSnapshot>,
    /// 供 UI 展示的状态：ok | error | unconfigured | disabled
    pub state: String,
    pub message: Option<String>,
}

pub async fn collect_codex(enabled: bool) -> CollectResult {
    if !enabled {
        return CollectResult {
            platform: "codex".into(),
            snapshots: vec![],
            state: "disabled".into(),
            message: Some("已在设置中关闭 Codex 采集".into()),
        };
    }
    match codex::collect().await {
        Ok(snaps) if snaps.is_empty() => CollectResult {
            platform: "codex".into(),
            snapshots: vec![],
            state: "error".into(),
            message: Some("Codex 未返回任何额度窗口".into()),
        },
        Ok(snaps) => CollectResult {
            platform: "codex".into(),
            snapshots: snaps,
            state: "ok".into(),
            message: None,
        },
        Err(e) => CollectResult {
            platform: "codex".into(),
            snapshots: vec![],
            state: "error".into(),
            message: Some(e),
        },
    }
}

/// 机场订阅额度：优先直连机场面板只读接口，失败时回退解析 Clash Verge profiles.yaml。
pub async fn collect_clash(settings: &Settings, now: i64) -> CollectResult {
    clash_quota::collect(settings, now).await
}

pub async fn collect_agy(settings: &Settings, now: i64) -> CollectResult {
    match settings.agy_mode.as_str() {
        "off" => CollectResult {
            platform: "agy".into(),
            snapshots: vec![],
            state: "disabled".into(),
            message: Some("已在设置中关闭 Antigravity 采集".into()),
        },
        "mock" => match agy::mock_snapshot(now) {
            Some(s) => CollectResult {
                platform: "agy".into(),
                snapshots: vec![s],
                state: "ok".into(),
                message: Some("当前为模拟数据，仅用于体验规划功能".into()),
            },
            None => CollectResult {
                platform: "agy".into(),
                snapshots: vec![],
                state: "unconfigured".into(),
                message: Some("无法生成模拟数据".into()),
            },
        },
        "cli" => match agy::collect_cli(now).await {
            Ok(snaps) if !snaps.is_empty() => CollectResult {
                platform: "agy".into(),
                snapshots: snaps,
                state: "ok".into(),
                message: None,
            },
            Ok(_) => CollectResult {
                platform: "agy".into(),
                snapshots: vec![],
                state: "error".into(),
                message: Some("agy usage 未返回任何额度窗口".into()),
            },
            Err(e) => CollectResult {
                platform: "agy".into(),
                snapshots: vec![],
                state: "error".into(),
                message: Some(e),
            },
        },
        _ => match agy::manual_snapshot(&settings.agy_manual, now) {
            Some(s) => {
                let stale = s.status == "stale";
                let msg = s.error.clone();
                CollectResult {
                    platform: "agy".into(),
                    snapshots: vec![s],
                    state: "ok".into(),
                    message: if stale { msg } else { Some("手动输入的数据，不会自动更新".into()) },
                }
            }
            None => CollectResult {
                platform: "agy".into(),
                snapshots: vec![],
                state: "unconfigured".into(),
                message: Some("尚未填写 Antigravity 手动额度数据".into()),
            },
        },
    }
}
