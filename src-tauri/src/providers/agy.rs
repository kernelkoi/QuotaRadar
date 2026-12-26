use crate::intelligence::tokenusage::parse_rfc3339;
use crate::models::{AgyManual, PoolSnapshot, QuotaWindow};
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

const AGY_CLI_TIMEOUT: Duration = Duration::from_secs(45);
const AGY_OUTPUT_LIMIT: u64 = 1024 * 1024;
const AGY_STDERR_LIMIT: u64 = 4096;
const AGY_ERROR_DETAIL_MAX_CHARS: usize = 240;

/// 把 agy 的 stderr 压成一行可展示的诊断信息：取最后一条非空行、限制长度，
/// 并截掉可能携带凭证的片段（Bearer / token= / authorization 等）。
fn summarize_stderr(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let lower = line.to_ascii_lowercase();
    let mut cut = line.len();
    for needle in [
        "bearer ",
        "authorization:",
        "cookie:",
        "cookie=",
        "token=",
        "token: ",
        "password=",
        "password: ",
        "passwd=",
        "secret=",
        "secret: ",
        "api_key=",
        "api_key: ",
        "apikey=",
        "api-key=",
        "access_key",
        "private_key",
    ] {
        if let Some(pos) = lower.find(needle) {
            // 从关键字起始处截断，连同关键字与后面的凭证一起隐藏
            cut = cut.min(pos);
        }
    }
    let visible = if cut < line.len() { line[..cut].trim_end() } else { line };
    if visible.is_empty() {
        return "（已隐藏可能包含凭证的诊断内容）".to_string();
    }
    let mut out: String = visible.chars().take(AGY_ERROR_DETAIL_MAX_CHARS).collect();
    if visible.chars().count() > AGY_ERROR_DETAIL_MAX_CHARS {
        out.push('…');
    }
    out
}

/// 根据退出码与 stderr 生成可操作的错误信息：网络/代理不可达时明确提示，
/// 而不是笼统让人怀疑没装或没登录 agy。
/// 网络错误判定复用 providers::is_transient_network_error，避免两处列表漂移。
fn cli_failure_message(code: Option<i32>, stderr: &[u8]) -> String {
    let code = code.map(|c| c.to_string()).unwrap_or_else(|| "未知".into());
    let detail = summarize_stderr(stderr);
    let network_like = crate::providers::is_transient_network_error(&detail);
    let hint = if network_like {
        "无法连接网络或本机代理（代理可能尚未启动，稍后会自动重试）"
    } else {
        "请确认已安装 agy ≥ 1.5.22 并已登录 Antigravity CLI"
    };
    if detail.is_empty() {
        format!("agy usage 执行失败（退出码 {code}）；{hint}")
    } else {
        format!("agy usage 执行失败（退出码 {code}）：{detail}；{hint}")
    }
}

fn label_for(minutes: i64, kind: &str) -> String {
    match (minutes, kind) {
        (_, "short") if minutes == 300 => "5 小时额度".to_string(),
        (_, "weekly") if minutes == 10080 => "周额度".to_string(),
        _ => {
            let hours = minutes as f64 / 60.0;
            if hours >= 48.0 {
                format!("{:.0} 天额度", hours / 24.0)
            } else {
                format!("{:.1} 小时额度", hours)
            }
        }
    }
}

fn make_window(kind: &str, remaining: Option<f64>, resets_at: Option<i64>, window_minutes: Option<i64>) -> Option<QuotaWindow> {
    let remaining = remaining?.clamp(0.0, 100.0);
    let minutes = window_minutes.unwrap_or(if kind == "short" { 300 } else { 10080 });
    Some(QuotaWindow {
        kind: kind.to_string(),
        label: label_for(minutes, kind),
        used_percent: 100.0 - remaining,
        remaining_percent: remaining,
        window_minutes: Some(minutes.max(1)),
        resets_at,
    })
}

/// Antigravity 手动输入快照：source=manual, is_real=false，UI 会明确标记“手动输入”。
/// 不读取本地凭证或 keyring。
pub fn manual_snapshot(m: &AgyManual, now: i64) -> Option<PoolSnapshot> {
    let mut windows = Vec::new();
    if let Some(w) = make_window("short", m.short_remaining_percent, m.short_resets_at, m.short_window_minutes) {
        windows.push(w);
    }
    if let Some(w) = make_window("weekly", m.weekly_remaining_percent, m.weekly_resets_at, m.weekly_window_minutes) {
        windows.push(w);
    }
    if windows.is_empty() {
        return None;
    }
    // 所有已填窗口的重置时间都已过去 → 标记数据过期
    let all_expired = windows.iter().filter_map(|w| w.resets_at).all(|r| r <= now)
        && windows.iter().any(|w| w.resets_at.is_some());
    Some(PoolSnapshot {
        platform: "agy".into(),
        pool_id: "agy:default".into(),
        pool_label: "Antigravity".into(),
        plan_type: None,
        account_hint: None,
        windows,
        reset_credits: None,
        captured_at: now,
        source: "manual".into(),
        is_real: false,
        status: if all_expired { "stale".into() } else { "ok".into() },
        error: if all_expired { Some("手动填写的重置时间已过，请更新数据".into()) } else { None },
        total_bytes: None,
        used_bytes: None,
    })
}

fn wave(x: f64) -> f64 {
    // 简单确定性波动
    (x.sin() + 0.5 * (x * 1.7).cos()) * 0.5
}

/// 模拟数据：仅当用户在设置中显式选择“模拟数据”时启用，source=mock, is_real=false。
/// 周期锚定在固定 epoch 上，随真实时间推进，便于体验规划与历史曲线。
pub fn mock_snapshot(now: i64) -> Option<PoolSnapshot> {
    let make = |period_secs: i64, kind: &str, base_amp: f64, wave_amp: f64| -> QuotaWindow {
        let idx = now.div_euclid(period_secs);
        let start = idx * period_secs;
        let resets = start + period_secs;
        let progress = ((now - start) as f64 / period_secs as f64).clamp(0.0, 1.0);
        let used = (progress * 100.0 * base_amp + wave_amp * wave(now as f64 / 7200.0)).clamp(2.0, 98.0);
        let minutes = (period_secs / 60) as i64;
        QuotaWindow {
            kind: kind.to_string(),
            label: label_for(minutes, kind),
            used_percent: used,
            remaining_percent: 100.0 - used,
            window_minutes: Some(minutes),
            resets_at: Some(resets),
        }
    };
    let short = make(300 * 60, "short", 0.92, 8.0);
    let weekly = make(10080 * 60, "weekly", 0.86, 6.0);
    Some(PoolSnapshot {
        platform: "agy".into(),
        pool_id: "agy:mock".into(),
        pool_label: "Antigravity".into(),
        plan_type: None,
        account_hint: None,
        windows: vec![short, weekly],
        reset_credits: None,
        captured_at: now,
        source: "mock".into(),
        is_real: false,
        status: "ok".into(),
        error: None,
        total_bytes: None,
        used_bytes: None,
    })
}

/// 同一轮采集内对瞬时网络错误（EOF、连接被重置等）的重试次数与间隔：
/// 代理/网络偶发抖动时在采集内部重试，避免单次抖动直接把界面翻成“采集失败”。
const AGY_CLI_ATTEMPTS: u32 = 3;
const AGY_CLI_RETRY_DELAY: Duration = Duration::from_millis(1500);

fn agy_timeout_msg() -> String {
    "读取 Antigravity 额度超时（agy usage 未在 45 秒内返回）".to_string()
}

/// 通过官方 Antigravity CLI 的只读命令 `agy usage --json` 采集真实额度。
/// 使用 agy 自己的登录态，不读取/刷新凭证文件，不发模型推理请求。
pub async fn collect_cli(now: i64) -> Result<Vec<PoolSnapshot>, String> {
    let deadline = tokio::time::Instant::now() + AGY_CLI_TIMEOUT;
    let mut attempt: u32 = 1;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(agy_timeout_msg());
        }
        let raw = match run_usage_json(deadline).await {
            Ok(raw) => raw,
            Err(msg) => {
                let transient = crate::providers::is_transient_network_error(&msg);
                let delay = AGY_CLI_RETRY_DELAY * attempt;
                if transient
                    && attempt < AGY_CLI_ATTEMPTS
                    && tokio::time::Instant::now() + delay < deadline
                {
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                    continue;
                }
                return Err(msg);
            }
        };
        return parse_usage_json(&raw, now);
    }
}

fn cli_candidates() -> (Vec<String>, bool) {
    if let Ok(p) = std::env::var("ANTIGRAVITY_CLI_PATH") {
        let p = p.trim().to_string();
        if !p.is_empty() {
            return (vec![p], true);
        }
    }
    let mut list = vec!["agy".to_string()];
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let fallback = std::path::Path::new(&local).join("magpie-agy-cli").join("agy.exe");
            if fallback.exists() {
                list.push(fallback.to_string_lossy().to_string());
            }
        }
    }
    (list, false)
}

/// 结束子进程并清理整棵进程树（Windows 下 agy 可能再拉起子进程）。
async fn cleanup_child(child: &mut tokio::process::Child, pid: Option<u32>) {
    #[cfg(windows)]
    if let Some(pid) = pid {
        // 只在仍在运行时 taskkill，避免 PID 被复用时误杀无关进程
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
}

async fn run_usage_json(deadline: tokio::time::Instant) -> Result<String, String> {
    let (candidates, explicit) = cli_candidates();
    let mut last_err: Option<String> = None;
    for exe in &candidates {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(agy_timeout_msg());
        }
        let mut cmd = Command::new(exe);
        cmd.args(["usage", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            .current_dir(std::env::temp_dir())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                last_err = Some(format!("未找到 agy CLI（{exe}）"));
                if explicit {
                    break;
                }
                continue;
            }
            Err(e) => return Err(format!("无法启动 agy usage：{e}")),
        };
        let pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        // 超时放在子进程作用域内：超时后 future 被丢弃但 child 仍由本函数持有，
        // 可以立即清理整棵进程树，而不是只依赖 kill_on_drop 杀直接子进程。
        let work = async {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let read_stdout = async {
                if let Some(stdout) = stdout {
                    let mut limited = stdout.take(AGY_OUTPUT_LIMIT + 1);
                    let _ = limited.read_to_end(&mut out).await;
                }
            };
            let read_stderr = async {
                if let Some(mut stderr) = stderr {
                    // 持续读到 EOF 以排空管道，避免子进程因 stderr 写满而阻塞；只保留前 4 KiB。
                    let mut buf = [0u8; 1024];
                    loop {
                        match stderr.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                let room = AGY_STDERR_LIMIT as usize - err.len();
                                if room > 0 {
                                    err.extend_from_slice(&buf[..n.min(room)]);
                                }
                            }
                        }
                    }
                }
            };
            tokio::join!(read_stdout, read_stderr);
            if out.len() as u64 > AGY_OUTPUT_LIMIT {
                return Err("agy usage 输出超过 1 MiB 限制".into());
            }
            let status = child.wait().await.map_err(|e| format!("等待 agy usage 退出失败：{e}"))?;
            if !status.success() {
                return Err(cli_failure_message(status.code(), &err));
            }
            String::from_utf8(out).map_err(|_| "agy usage 输出不是有效 UTF-8".to_string())
        };
        let result = match tokio::time::timeout(remaining, work).await {
            Ok(r) => r,
            Err(_) => Err(agy_timeout_msg()),
        };
        // 正常退出时 try_wait 已有结果，不会 taskkill；超时 / 输出超限 / 提前返回时清理整棵进程树
        cleanup_child(&mut child, pid).await;
        return result;
    }
    Err(format!(
        "{}；请安装 Antigravity CLI ≥ 1.5.22 并登录，或设置环境变量 ANTIGRAVITY_CLI_PATH",
        last_err.unwrap_or_else(|| "未找到 agy CLI".into())
    ))
}

fn json_str<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v.get(*k).and_then(|x| x.as_str()))
}

/// 解析 `agy usage --json` 的输出（支持 command.data.groups 封装或直接 groups）。
pub fn parse_usage_json(raw: &str, now: i64) -> Result<Vec<PoolSnapshot>, String> {
    let v: Value = serde_json::from_str(raw).map_err(|_| "agy usage 输出不是有效 JSON".to_string())?;
    if let Some(st) = v.get("status").and_then(|x| x.as_str()) {
        if !st.eq_ignore_ascii_case("SUCCESS") {
            return Err(format!("agy usage 返回状态 {st}；请确认 Antigravity CLI 已登录"));
        }
    }
    if let Some(cmd) = v.get("command") {
        if let Some(name) = cmd.get("name").and_then(|x| x.as_str()) {
            if name != "usage" {
                return Err(format!("agy 返回了意外的命令结果：{name}"));
            }
        }
    }
    let groups = v
        .get("command")
        .and_then(|c| c.get("data"))
        .and_then(|d| d.get("groups"))
        .or_else(|| v.get("groups"))
        .and_then(|g| g.as_array())
        .ok_or_else(|| "agy usage 输出中没有额度分组".to_string())?;

    let mut snapshots: Vec<PoolSnapshot> = Vec::new();
    let mut used_ids: Vec<String> = Vec::new();
    let multi = groups.len() > 1;
    for (gi, g) in groups.iter().enumerate() {
        let name = json_str(g, &["name"]).unwrap_or("Antigravity").trim().to_string();
        let Some(buckets) = g.get("buckets").and_then(|b| b.as_array()) else { continue };
        let mut windows: Vec<QuotaWindow> = Vec::new();
        let mut prefix: Option<String> = None;
        for b in buckets {
            let id = json_str(b, &["id"]).unwrap_or("");
            let window = json_str(b, &["window"]).unwrap_or("");
            let kind = if window == "5h" || id.ends_with("-5h") {
                "short"
            } else if window == "weekly" || id.ends_with("-weekly") {
                "weekly"
            } else {
                continue;
            };
            let frac = b
                .get("remaining_fraction")
                .or_else(|| b.get("remainingFraction"))
                .and_then(|x| x.as_f64());
            let Some(frac) = frac else { continue };
            let remaining = ((frac * 100.0) * 10.0).round() / 10.0;
            let remaining = remaining.clamp(0.0, 100.0);
            let reset_raw = json_str(b, &["reset_time", "resetTime"]);
            let resets_at = reset_raw.and_then(parse_rfc3339);
            let minutes = if kind == "short" { 300 } else { 10080 };
            if prefix.is_none() {
                if let Some(p) = id.split('-').next() {
                    if !p.is_empty() {
                        prefix = Some(p.to_string());
                    }
                }
            }
            windows.push(QuotaWindow {
                kind: kind.to_string(),
                label: label_for(minutes, kind),
                used_percent: (100.0 - remaining).clamp(0.0, 100.0),
                remaining_percent: remaining,
                window_minutes: Some(minutes),
                resets_at,
            });
        }
        if windows.is_empty() {
            continue;
        }
        windows.sort_by_key(|w| w.window_minutes.unwrap_or(0));
        let mut slug = prefix.unwrap_or_else(|| format!("g{}", gi + 1));
        if used_ids.contains(&slug) {
            slug = format!("{slug}{}", gi + 1);
        }
        used_ids.push(slug.clone());
        snapshots.push(PoolSnapshot {
            platform: "agy".into(),
            pool_id: format!("agy:cli:{slug}"),
            pool_label: if multi { format!("Antigravity · {name}") } else { "Antigravity".into() },
            plan_type: None,
            account_hint: None,
            windows,
            reset_credits: None,
            captured_at: now,
            source: "agy-cli".into(),
            is_real: true,
            status: "ok".into(),
            error: None,
            total_bytes: None,
            used_bytes: None,
        });
    }
    if snapshots.is_empty() {
        return Err("agy usage 未返回任何额度窗口".into());
    }
    snapshots.sort_by(|a, b| a.pool_id.cmp(&b.pool_id));
    Ok(snapshots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_failure_surfaces_proxy_error_as_transient() {
        let stderr = b"Error: retrieving quota summary: failed to get load code assist response: Post \"https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist\": proxyconnect tcp: dial tcp 127.0.0.1:7897: connectex: No connection could be made because the target machine actively refused it.\n";
        let msg = cli_failure_message(Some(1), stderr);
        assert!(msg.contains("退出码 1"));
        assert!(msg.contains("proxyconnect"));
        assert!(msg.contains("代理可能尚未启动"), "{msg}");
        assert!(!msg.contains("1.5.22"), "网络错误不应误导为未安装/未登录：{msg}");
        assert!(crate::providers::is_transient_network_error(&msg));
    }

    #[test]
    fn cli_failure_surfaces_eof_as_transient() {
        let stderr = b"Error: Eligibility check failed: Post \"https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist\": EOF\n";
        let msg = cli_failure_message(Some(1), stderr);
        assert!(msg.contains("EOF"), "{msg}");
        assert!(msg.contains("代理可能尚未启动"), "{msg}");
        assert!(!msg.contains("1.5.22"), "网络错误不应误导为未安装/未登录：{msg}");
        assert!(crate::providers::is_transient_network_error(&msg));
    }

    #[test]
    fn cli_failure_without_stderr_keeps_login_hint() {
        let msg = cli_failure_message(Some(1), b"");
        assert!(msg.contains("退出码 1"));
        assert!(msg.contains("1.5.22"));
        assert!(!crate::providers::is_transient_network_error(&msg));
    }

    #[test]
    fn cli_failure_stderr_is_redacted_and_single_line() {
        let stderr = b"debug line\nError: request failed Authorization: Bearer abcdef123456\n";
        let msg = cli_failure_message(Some(2), stderr);
        assert!(msg.contains("request failed"), "{msg}");
        assert!(!msg.contains("Authorization:"), "{msg}");
        assert!(!msg.contains("abcdef123456"), "{msg}");
        assert!(!msg.contains("debug line"), "只保留最后一条非空行：{msg}");
        // 整行都是凭证时不能只剩关键字，要给出占位文本
        let only_secret = cli_failure_message(Some(2), b"Bearer abcdef123456");
        assert!(!only_secret.contains("abcdef123456"), "{only_secret}");
        assert!(only_secret.contains("已隐藏"), "{only_secret}");
    }

    #[test]
    fn manual_empty_is_none() {
        let m = AgyManual::default();
        assert!(manual_snapshot(&m, 1_000).is_none());
    }

    #[test]
    fn manual_partial_windows() {
        let m = AgyManual {
            short_remaining_percent: Some(70.0),
            short_resets_at: Some(2_000),
            short_window_minutes: Some(300),
            weekly_remaining_percent: Some(40.0),
            weekly_resets_at: None,
            weekly_window_minutes: Some(10080),
        };
        let s = manual_snapshot(&m, 1_000).unwrap();
        assert_eq!(s.source, "manual");
        assert!(!s.is_real);
        assert_eq!(s.windows.len(), 2);
        assert_eq!(s.windows[0].used_percent, 30.0);
        assert_eq!(s.windows[0].resets_at, Some(2_000));
        assert_eq!(s.windows[1].remaining_percent, 40.0);
        assert_eq!(s.status, "ok");
        // 重置时间过期后标记 stale
        let s2 = manual_snapshot(&m, 5_000).unwrap();
        assert_eq!(s2.status, "stale");
    }

    const SAMPLE_USAGE: &str = r#"{
      "conversation_id":"","status":"SUCCESS",
      "response":"Gemini Models\tWeekly Limit Remaining\t73%\t2026-12-21T07:25:45Z\n",
      "usage":{"input_tokens":0,"output_tokens":0,"total_tokens":0},
      "command":{"name":"usage","data":{"groups":[
        {"name":"Gemini Models","buckets":[
          {"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.7285692095756531,"reset_time":"2026-12-21T07:25:45Z"},
          {"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.894316554069519,"reset_time":"2026-12-17T06:27:22Z"}
        ]},
        {"name":"Claude and GPT models","buckets":[
          {"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.5,"reset_time":"2026-12-23T15:24:24Z"},
          {"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1}
        ]}
      ]}}}"#;

    #[test]
    fn parses_real_agy_usage_shape() {
        let now = 1_797_470_000;
        let pools = parse_usage_json(SAMPLE_USAGE, now).unwrap();
        assert_eq!(pools.len(), 2);
        let gemini = pools.iter().find(|p| p.pool_id == "agy:cli:gemini").unwrap();
        assert_eq!(gemini.source, "agy-cli");
        assert!(gemini.is_real);
        assert_eq!(gemini.pool_label, "Antigravity · Gemini Models");
        assert_eq!(gemini.windows.len(), 2);
        assert_eq!(gemini.windows[0].kind, "short");
        assert_eq!(gemini.windows[0].remaining_percent, 89.4);
        assert_eq!(gemini.windows[0].window_minutes, Some(300));
        assert_eq!(gemini.windows[0].resets_at, parse_rfc3339("2026-12-17T06:27:22Z"));
        assert_eq!(gemini.windows[1].kind, "weekly");
        assert_eq!(gemini.windows[1].remaining_percent, 72.9);
        let gpt = pools.iter().find(|p| p.pool_id == "agy:cli:3p").unwrap();
        assert_eq!(gpt.pool_label, "Antigravity · Claude and GPT models");
        assert_eq!(gpt.windows[0].remaining_percent, 100.0);
        assert_eq!(gpt.windows[0].resets_at, None, "full bucket has no reset_time");
        assert_eq!(gpt.windows[1].remaining_percent, 50.0);
        assert_eq!(gpt.windows[1].resets_at, parse_rfc3339("2026-12-23T15:24:24Z"));
    }

    #[test]
    fn agy_usage_errors_and_camel_case() {
        assert!(parse_usage_json(r#"{"status":"FAILED"}"#, 1).is_err());
        assert!(parse_usage_json("not json", 1).is_err());
        assert!(parse_usage_json(r#"{"status":"SUCCESS","groups":[]}"#, 1).is_err());
        let camel = r#"{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-5h","window":"5h","remainingFraction":0.25,"resetTime":"2026-12-17T06:27:22Z"}]}]}"#;
        let pools = parse_usage_json(camel, 1).unwrap();
        assert_eq!(pools.len(), 1);
        assert_eq!(pools[0].pool_label, "Antigravity");
        assert_eq!(pools[0].windows[0].remaining_percent, 25.0);
        assert!(pools[0].windows[0].resets_at.is_some());
    }

    #[test]
    fn mock_is_deterministic_and_flagged() {
        let a = mock_snapshot(1_797_400_000).unwrap();
        let b = mock_snapshot(1_797_400_000).unwrap();
        assert_eq!(a.windows.len(), 2);
        assert_eq!(a.windows[0].used_percent, b.windows[0].used_percent);
        assert_eq!(a.source, "mock");
        assert!(!a.is_real);
        // 周期内推进：已用比例不应下降（除非在边界附近）
        let c = mock_snapshot(1_797_400_000 + 600).unwrap();
        assert!(c.windows[0].used_percent >= a.windows[0].used_percent - 15.0);
    }
}
