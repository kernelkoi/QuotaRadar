use crate::models::{PoolSnapshot, QuotaWindow, ResetCredit, ResetCredits};
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

const READ_TIMEOUT: Duration = Duration::from_secs(25);
const WINDOW_SHORT: i64 = 300;
const WINDOW_WEEKLY: i64 = 10080;

/// 通过官方 `codex app-server` 的只读接口 `account/rateLimits/read` 读取额度。
/// 不读取凭证文件、不发送推理请求、不兑换重置卡。
pub async fn collect() -> Result<Vec<PoolSnapshot>, String> {
    let now = crate::engine::now_ts();
    let raw = read_via_app_server().await?;
    parse_rate_limits(&raw, now)
}

/// 拉起 app-server 并完成一次只读请求。超时与任何提前返回都由本函数统一收尾，
/// 保证 `taskkill /T /F` 清理整棵子进程树一定执行（若在调用方用 timeout 包住整个 future，
/// 超时 drop 时会跳过清理，只留下 cmd.exe 被杀、codex 子进程残留）。
async fn read_via_app_server() -> Result<Value, String> {
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", "codex", "app-server"]);
        // 隐藏子进程控制台窗口，避免每次采集时闪出黑色终端
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new("codex");
        c.arg("app-server");
        c
    };
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // 切到临时目录执行，避免当前工作目录里的同名可执行文件被 cmd /C 优先命中
        .current_dir(std::env::temp_dir())
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动 codex app-server：{e}。请确认已安装 Codex CLI 并在 PATH 中"))?;
    let pid = child.id();
    let outcome = tokio::time::timeout(READ_TIMEOUT, session(&mut child)).await;

    // 主动结束子进程（Windows 下连同 cmd 子进程树一起结束）：
    // 必须先 taskkill /T 再直接 kill——先杀 cmd.exe 后 taskkill 找不到 codex 子进程，会留下孤儿进程。
    // 只在子进程仍在运行时执行，避免 PID 已被复用时误杀无关进程。
    #[cfg(windows)]
    if let Some(pid) = pid {
        if matches!(child.try_wait(), Ok(None)) {
            let _ = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
                .status()
                .await;
        }
    }
    #[cfg(not(windows))]
    let _ = pid;
    let _ = child.start_kill();
    let _ = child.wait().await;

    match outcome {
        Err(_) => Err("读取 Codex 额度超时（app-server 未在 25 秒内返回）".into()),
        Ok(res) => res,
    }
}

async fn session(child: &mut tokio::process::Child) -> Result<Value, String> {
    let mut stdin = child.stdin.take().ok_or("无法打开 app-server 输入流")?;
    let stdout = child.stdout.take().ok_or("无法打开 app-server 输出流")?;
    let mut lines = BufReader::new(stdout).lines();

    async fn send(stdin: &mut tokio::process::ChildStdin, v: Value) -> Result<(), String> {
        let mut s = v.to_string();
        s.push('\n');
        stdin.write_all(s.as_bytes()).await.map_err(|e| format!("写入 app-server 失败：{e}"))
    }

    send(
        &mut stdin,
        serde_json::json!({
            "id": 1,
            "method": "initialize",
            "params": {
                "clientInfo": { "name": "quotaradar", "title": "QuotaRadar", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": null
            }
        }),
    )
    .await?;

    let mut got_init = false;
    let mut result: Option<Result<Value, String>> = None;
    loop {
        let line = match lines.next_line().await {
            Ok(Some(l)) => l,
            Ok(None) => {
                if result.is_none() {
                    result = Some(Err("Codex app-server 提前退出，请检查本机 Codex 登录状态".into()));
                }
                break;
            }
            Err(e) => {
                result = Some(Err(format!("读取 app-server 输出失败：{e}")));
                break;
            }
        };
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let id = msg.get("id").and_then(|v| v.as_i64());
        match id {
            Some(1) if !got_init => {
                if let Some(err) = error_field(&msg) {
                    result = Some(Err(format!("Codex app-server 初始化失败：{}", short_json(err))));
                    break;
                }
                got_init = true;
                send(&mut stdin, serde_json::json!({ "method": "initialized" })).await?;
                send(
                    &mut stdin,
                    serde_json::json!({
                        "id": 2,
                        "method": "account/rateLimits/read",
                        "params": { "excludeResetCreditDetails": false }
                    }),
                )
                .await?;
            }
            Some(2) => {
                if let Some(err) = error_field(&msg) {
                    result = Some(Err(format!("读取 Codex 额度被拒绝：{}", short_json(err))));
                } else {
                    result = Some(Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
                }
                break;
            }
            _ => {} // 通知（如 account/rateLimits/updated、remoteControl 状态）忽略
        }
    }

    let _ = stdin.shutdown().await;
    match result {
        Some(r) => r,
        None => Err("Codex app-server 未返回额度数据".into()),
    }
}

/// JSON-RPC 响应里的 `error` 字段在成功时可能显式为 null，只有非 null 才算错误。
fn error_field(msg: &Value) -> Option<&Value> {
    msg.get("error").filter(|v| !v.is_null())
}

fn short_json(v: &Value) -> String {
    let s = v.to_string();
    s.chars().take(200).collect()
}

/// 解析 `account/rateLimits/read` 的返回结果。
pub fn parse_rate_limits(raw: &Value, now: i64) -> Result<Vec<PoolSnapshot>, String> {
    let account_hint = raw
        .get("accountId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| {
            let tail: String = s.chars().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect();
            format!("…{tail}")
        });

    let credits = parse_reset_credits(raw.get("rateLimitResetCredits"));

    let mut buckets: Vec<(String, &Value)> = Vec::new();
    if let Some(map) = raw.get("rateLimitsByLimitId").and_then(|v| v.as_object()) {
        for (k, v) in map {
            if v.is_object() {
                buckets.push((k.clone(), v));
            }
        }
    }
    if buckets.is_empty() {
        if let Some(rl) = raw.get("rateLimits").filter(|v| v.is_object()) {
            let id = rl.get("limitId").and_then(|v| v.as_str()).unwrap_or("codex").to_string();
            buckets.push((id, rl));
        }
    }
    buckets.sort_by(|a, b| a.0.cmp(&b.0));

    let multi = buckets.len() > 1;
    let mut out = Vec::new();
    for (limit_id, b) in buckets {
        let mut windows: Vec<QuotaWindow> = Vec::new();
        for key in ["primary", "secondary"] {
            if let Some(w) = b.get(key).filter(|v| v.is_object()) {
                if let Some(qw) = parse_window(w) {
                    windows.push(qw);
                }
            }
        }
        if windows.is_empty() {
            continue;
        }
        windows.sort_by_key(|w| w.window_minutes.unwrap_or(i64::MAX));
        let limit_name = b.get("limitName").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
        let pool_label = match (limit_name, multi) {
            (Some(n), _) => format!("Codex · {n}"),
            (None, true) => format!("Codex · {limit_id}"),
            (None, false) => "Codex".to_string(),
        };
        out.push(PoolSnapshot {
            platform: "codex".into(),
            pool_id: format!("codex:{limit_id}"),
            pool_label,
            plan_type: b.get("planType").and_then(|v| v.as_str()).map(|s| s.to_string()),
            account_hint: account_hint.clone(),
            windows,
            reset_credits: credits.clone(),
            captured_at: now,
            source: "codex-app-server".into(),
            is_real: true,
            status: "ok".into(),
            error: None,
            total_bytes: None,
            used_bytes: None,
        });
    }
    if out.is_empty() {
        return Err("Codex 未返回可用的额度窗口".into());
    }
    Ok(out)
}

fn parse_window(w: &Value) -> Option<QuotaWindow> {
    let used = w.get("usedPercent").and_then(|v| v.as_f64())?;
    let used = used.clamp(0.0, 100.0);
    let mins = w.get("windowDurationMins").and_then(|v| v.as_i64()).filter(|m| *m > 0);
    let resets_at = w.get("resetsAt").and_then(|v| v.as_i64());
    // 官方返回的 kind 字段优先消歧；只有 kind 缺失时才按窗口时长推断，
    // 中间时长（1441–10079 分钟）标 middle，不默认 weekly。
    let (kind, label) = match w.get("kind").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        Some("short") => ("short".to_string(), "5 小时额度".to_string()),
        Some("weekly") => ("weekly".to_string(), "周额度".to_string()),
        Some(k) => (k.to_string(), window_label(mins)),
        None => infer_window_kind(mins),
    };
    Some(QuotaWindow {
        kind,
        label,
        used_percent: used,
        remaining_percent: 100.0 - used,
        window_minutes: mins,
        resets_at,
    })
}

/// 按时长生成展示文案（300 分钟 = 5 小时额度、10080 分钟 = 周额度的专属文案由调用方给出）。
fn window_label(mins: Option<i64>) -> String {
    let Some(m) = mins else { return "额度窗口".to_string() };
    let hours = m as f64 / 60.0;
    if hours >= 48.0 {
        format!("{:.0} 天额度", hours / 24.0)
    } else if (hours.fract()).abs() < 1e-6 {
        format!("{:.0} 小时额度", hours)
    } else {
        format!("{:.1} 小时额度", hours)
    }
}

/// 官方未返回 kind 时按时长推断：300 分钟为 5 小时额度、10080 分钟为周额度；
/// 不超过一天（1440 分钟）的窗口归 short；超过一天但不足一周的中间时长标 middle，
/// 不默认 weekly，避免 1441–10079 分钟被误标为周额度。
fn infer_window_kind(mins: Option<i64>) -> (String, String) {
    match mins {
        Some(m) if m == WINDOW_SHORT => ("short".to_string(), "5 小时额度".to_string()),
        Some(m) if m == WINDOW_WEEKLY => ("weekly".to_string(), "周额度".to_string()),
        Some(m) if m <= 1440 => ("short".to_string(), window_label(Some(m))),
        Some(m) => ("middle".to_string(), window_label(Some(m))),
        None => ("other".to_string(), "额度窗口".to_string()),
    }
}

fn parse_reset_credits(v: Option<&Value>) -> Option<ResetCredits> {
    let v = v?;
    if !v.is_object() {
        return None;
    }
    let available_count = v.get("availableCount").and_then(|x| x.as_i64()).unwrap_or(0);
    let mut credits = Vec::new();
    if let Some(arr) = v.get("credits").and_then(|x| x.as_array()) {
        for c in arr {
            let status = c.get("status").and_then(|x| x.as_str()).unwrap_or("unknown").to_string();
            if status != "available" {
                continue;
            }
            credits.push(ResetCredit {
                id: c.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                title: c.get("title").and_then(|x| x.as_str()).map(|s| s.to_string()),
                description: c.get("description").and_then(|x| x.as_str()).map(|s| s.to_string()),
                status,
                granted_at: c.get("grantedAt").and_then(|x| x.as_i64()),
                expires_at: c.get("expiresAt").and_then(|x| x.as_i64()),
            });
        }
    }
    credits.sort_by_key(|c| c.expires_at.unwrap_or(i64::MAX));
    Some(ResetCredits { available_count, credits })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "ordinaryUsageAllowed": true,
            "rateLimits": {
                "limitId": "codex", "limitName": null, "normalModelSlug": null,
                "primary": { "usedPercent": 12, "windowDurationMins": 300, "resetsAt": 1797487769i64 },
                "secondary": { "usedPercent": 16, "windowDurationMins": 10080, "resetsAt": 1797988311i64 },
                "credits": { "hasCredits": false, "unlimited": false, "balance": "0" },
                "individualLimit": null, "spendControlReached": false, "planType": "plus", "rateLimitReachedType": null
            },
            "rateLimitsByLimitId": {
                "codex": {
                    "limitId": "codex", "limitName": null, "normalModelSlug": null,
                    "primary": { "usedPercent": 12, "windowDurationMins": 300, "resetsAt": 1797487769i64 },
                    "secondary": { "usedPercent": 16, "windowDurationMins": 10080, "resetsAt": 1797988311i64 },
                    "credits": { "hasCredits": false, "unlimited": false, "balance": "0" },
                    "individualLimit": null, "spendControlReached": false, "planType": "plus", "rateLimitReachedType": null
                }
            },
            "rateLimitResetCredits": {
                "availableCount": 1,
                "credits": [
                    { "id": "RateLimitResetCredit_x", "resetType": "codexRateLimits", "status": "available",
                      "grantedAt": 1795674404i64, "expiresAt": 1798266404i64,
                      "title": "Full reset (Weekly + 5 hr)", "description": "d" },
                    { "id": "RateLimitResetCredit_y", "resetType": "codexRateLimits", "status": "redeemed",
                      "grantedAt": 1, "expiresAt": 2 }
                ]
            },
            "accountId": "2609f424-0900-4b20-a89a-813a076605b0",
            "rateLimitUpsell": null
        })
    }

    #[test]
    fn parses_real_shape() {
        let pools = parse_rate_limits(&sample(), 1_797_400_000).unwrap();
        assert_eq!(pools.len(), 1);
        let p = &pools[0];
        assert_eq!(p.pool_id, "codex:codex");
        assert_eq!(p.plan_type.as_deref(), Some("plus"));
        assert_eq!(p.account_hint.as_deref(), Some("…6605b0"));
        assert!(p.is_real);
        assert_eq!(p.windows.len(), 2);
        // 按窗口时长升序：短周期在前
        assert_eq!(p.windows[0].kind, "short");
        assert_eq!(p.windows[0].label, "5 小时额度");
        assert_eq!(p.windows[0].remaining_percent, 88.0);
        assert_eq!(p.windows[0].window_minutes, Some(300));
        assert_eq!(p.windows[1].kind, "weekly");
        assert_eq!(p.windows[1].label, "周额度");
        assert_eq!(p.windows[1].remaining_percent, 84.0);
        let credits = p.reset_credits.as_ref().unwrap();
        assert_eq!(credits.available_count, 1);
        assert_eq!(credits.credits.len(), 1); // redeemed 的不展示
        assert_eq!(credits.credits[0].expires_at, Some(1798266404));
        assert_eq!(credits.credits[0].title.as_deref(), Some("Full reset (Weekly + 5 hr)"));
    }

    #[test]
    fn parses_multiple_buckets_and_odd_windows() {
        let raw = json!({
            "rateLimitsByLimitId": {
                "codex": { "primary": { "usedPercent": 10, "windowDurationMins": 300, "resetsAt": 100 } },
                "codex_other": { "limitName": "Other", "primary": { "usedPercent": 110, "windowDurationMins": 1440, "resetsAt": 200 } }
            }
        });
        let pools = parse_rate_limits(&raw, 50).unwrap();
        assert_eq!(pools.len(), 2);
        assert_eq!(pools[0].pool_label, "Codex · codex");
        assert_eq!(pools[1].pool_label, "Codex · Other");
        // usedPercent 超过 100 截断到 100
        assert_eq!(pools[1].windows[0].remaining_percent, 0.0);
        assert_eq!(pools[1].windows[0].kind, "short");
        assert!(pools[0].reset_credits.is_none());
    }

    #[test]
    fn official_kind_field_wins_over_duration() {
        // 官方 kind 优先于时长推断：时长是中间窗口但 kind=weekly 时按 weekly
        let raw = json!({
            "rateLimitsByLimitId": {
                "codex": { "primary": { "usedPercent": 10, "windowDurationMins": 4320, "kind": "weekly", "resetsAt": 100 } }
            }
        });
        let pools = parse_rate_limits(&raw, 50).unwrap();
        assert_eq!(pools[0].windows[0].kind, "weekly");
        // 官方 kind=short 优先于 10080 分钟的时长
        let raw = json!({
            "rateLimitsByLimitId": {
                "codex": { "primary": { "usedPercent": 10, "windowDurationMins": 10080, "kind": "short", "resetsAt": 100 } }
            }
        });
        let pools = parse_rate_limits(&raw, 50).unwrap();
        assert_eq!(pools[0].windows[0].kind, "short");
    }

    #[test]
    fn middle_duration_without_kind_is_middle() {
        // 1441–10079 分钟且没有 kind：标 middle，不默认 weekly
        let raw = json!({
            "rateLimitsByLimitId": {
                "codex": { "primary": { "usedPercent": 10, "windowDurationMins": 4320, "resetsAt": 100 } }
            }
        });
        let pools = parse_rate_limits(&raw, 50).unwrap();
        assert_eq!(pools[0].windows[0].kind, "middle");
        assert_eq!(pools[0].windows[0].label, "3 天额度");
        // 恰好 10080 分钟仍是 weekly
        let raw = json!({
            "rateLimitsByLimitId": {
                "codex": { "primary": { "usedPercent": 10, "windowDurationMins": 10080, "resetsAt": 100 } }
            }
        });
        let pools = parse_rate_limits(&raw, 50).unwrap();
        assert_eq!(pools[0].windows[0].kind, "weekly");
    }

    #[test]
    fn empty_result_is_error() {
        let raw = json!({ "rateLimits": null });
        assert!(parse_rate_limits(&raw, 0).is_err());
    }

    #[test]
    fn null_error_field_is_not_an_error() {
        // 成功响应可能显式带 "error": null，不能当作失败
        assert!(error_field(&json!({ "id": 2, "error": null, "result": {} })).is_none());
        assert!(error_field(&json!({ "id": 2, "result": {} })).is_none());
        assert!(error_field(&json!({ "id": 2, "error": { "code": -1, "message": "x" } })).is_some());
    }
}
