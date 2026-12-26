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

/// 是否为网络/本机代理暂不可达这类可自行恢复的瞬时错误（如开机时代理尚未启动）。
/// 这类错误由调度层缩短重试间隔，代理就绪后尽快恢复，不必等完整退避周期。
pub fn is_transient_network_error(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    [
        "error sending request",
        "proxyconnect",
        "connection refused",
        "actively refused",
        "connectex",
        "no such host",
        "i/o timeout",
        "network is unreachable",
        "connection reset",
        "tls handshake timeout",
        "unexpected eof",
        ": eof",
        "connection closed",
        "connection aborted",
        "broken pipe",
        "forcibly closed",
        "无法连接网络或本机代理",
    ]
    .iter()
    .any(|n| m.contains(n))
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
pub async fn collect_clash(settings: &Settings, store: &crate::storage::Store, now: i64) -> CollectResult {
    clash_quota::collect(settings, store, now).await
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

#[cfg(test)]
mod tests {
    use super::is_transient_network_error;

    #[test]
    fn classifies_transient_network_errors() {
        assert!(is_transient_network_error(
            "读取 Codex 额度被拒绝：{\"code\":-32603,\"message\":\"failed to fetch codex rate limits: error sending request for url (https://chatgpt.com/backend-api/wham/usage)\"}"
        ));
        assert!(is_transient_network_error(
            "agy usage 执行失败（退出码 1）：proxyconnect tcp: dial tcp 127.0.0.1:7897: connectex: No connection could be made"
        ));
        assert!(is_transient_network_error("无法连接网络或本机代理（代理可能尚未启动，稍后会自动重试）"));
        assert!(!is_transient_network_error(
            "agy usage 执行失败（退出码 1）；请确认已安装 agy ≥ 1.5.22 并已登录 Antigravity CLI"
        ));
        assert!(!is_transient_network_error("agy usage 输出不是有效 JSON"));
        assert!(!is_transient_network_error("读取 Codex 额度超时（app-server 未在 25 秒内返回）"));
        // 代理节点切换 / 刚启动时连接在握手阶段被关闭，Go 侧报 EOF
        assert!(is_transient_network_error(
            "agy usage 执行失败（退出码 1）：Error: Eligibility check failed: Post \"https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist\": EOF；请确认已安装 agy ≥ 1.5.22 并已登录 Antigravity CLI"
        ));
        assert!(is_transient_network_error("Post \"https://example.com\": EOF"));
        assert!(is_transient_network_error("Get \"https://example.com\": unexpected EOF"));
        assert!(!is_transient_network_error("agy usage 执行失败（退出码 1）：invalid credentials"));
    }
}
