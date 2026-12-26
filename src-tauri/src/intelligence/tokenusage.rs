use super::SourceResult;
use crate::models::IntelItem;
use serde::Deserialize;
use serde_json::Value;

pub const API_CODEX: &str = "https://tokenusage.dev/api/resets";
pub const API_AGY: &str = "https://tokenusage.dev/api/antigravity-resets";
pub const CREDIT_CODEX: &str = "https://tokenusage.dev/resets";
pub const CREDIT_AGY: &str = "https://tokenusage.dev/antigravity-reset";
pub const USER_AGENT: &str = concat!("QuotaRadar/", env!("CARGO_PKG_VERSION"), " (local desktop quota monitor)");

/// 解析 RFC3339 时间戳为 Unix 秒。支持 Z 与 ±HH:MM 时区。
/// 全程按字节解析，避免对非 ASCII 输入做字符串切片时 panic。
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 20 {
        return None;
    }
    if b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    fn digits(b: &[u8], start: usize, len: usize) -> Option<i64> {
        let slice = b.get(start..start + len)?;
        let mut n = 0i64;
        for &c in slice {
            if !c.is_ascii_digit() {
                return None;
            }
            n = n * 10 + (c - b'0') as i64;
        }
        Some(n)
    }
    let y: i64 = digits(b, 0, 4)?;
    let m: u32 = digits(b, 5, 2)? as u32;
    let d: u32 = digits(b, 8, 2)? as u32;
    let hh: i64 = digits(b, 11, 2)?;
    let mm: i64 = digits(b, 14, 2)?;
    let ss: i64 = digits(b, 17, 2)?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let mut i = 19usize;
    if b.get(i) == Some(&b'.') {
        i += 1;
        while b.get(i).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
        }
    }
    let rest = &b[i..];
    let offset = match rest {
        [] | [b'Z'] | [b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let sign = if *sign == b'-' { -1 } else { 1 };
            let oh = digits(rest, 1, 2)?;
            let om = digits(rest, 4, 2)?;
            if oh > 23 || om > 59 {
                return None;
            }
            sign * (oh * 3600 + om * 60)
        }
        _ => return None,
    };
    let days = days_from_civil(y, m, d);
    Some(days * 86400 + hh * 3600 + mm * 60 + ss - offset)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as i64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// 响应体上限：情报列表正常只有几十 KB，超限直接拒绝，避免异常响应占满内存。
const MAX_FEED_BYTES: usize = 2 * 1024 * 1024;

/// 宽松解析单条记录：字段类型异常（如 null / 数字）时只丢弃该字段或该条，不让整份列表解析失败。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawReset {
    #[serde(default)]
    post_id: Option<Value>,
    #[serde(default)]
    url: Option<Value>,
    #[serde(default)]
    posted_at: Option<Value>,
    #[serde(default)]
    reset_type: Option<Value>,
}

/// 从顶层 JSON 取 resets 数组：缺失 / null / 非数组都视为空列表；单条结构异常则跳过该条。
fn parse_resets(body: &Value) -> Vec<RawReset> {
    body.get("resets")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| serde_json::from_value::<RawReset>(item.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// 拉取全部平台情报，按平台逐个返回结果；部分平台失败时仍返回成功平台的条目。
pub async fn fetch(client: &reqwest::Client, now: i64) -> Vec<SourceResult> {
    // 两个数据源并行请求，缩短刷新等待时间
    let (codex, agy) = tokio::join!(
        fetch_one(client, "codex", API_CODEX, now),
        fetch_one(client, "agy", API_AGY, now)
    );
    vec![codex, agy]
}

async fn fetch_one(client: &reqwest::Client, platform: &str, url: &str, now: i64) -> SourceResult {
    let fetched: Result<Vec<IntelItem>, String> = async {
        let resp = client
            .get(url)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/json")
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| format!("请求 {url} 失败：{e}"))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!("{url} 返回 HTTP {}", status.as_u16()));
        }
        if resp.content_length().is_some_and(|n| n as usize > MAX_FEED_BYTES) {
            return Err(format!("{url} 响应过大，已拒绝解析"));
        }
        let mut resp = resp;
        let mut body: Vec<u8> = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("读取 {url} 返回失败：{e}"))?
        {
            if body.len() + chunk.len() > MAX_FEED_BYTES {
                return Err(format!("{url} 响应过大，已拒绝解析"));
            }
            body.extend_from_slice(&chunk);
        }
        let value: Value = serde_json::from_slice(&body)
            .map_err(|e| format!("解析 {url} 返回失败：{e}"))?;
        Ok(parse_resets(&value)
            .iter()
            .filter_map(|r| normalize(platform, r, now))
            .collect())
    }
    .await;
    let (items, error) = match fetched {
        Ok(items) => (items, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    SourceResult { platform: platform.to_string(), items, error }
}

fn normalize(platform: &str, r: &RawReset, now: i64) -> Option<IntelItem> {
    let post_id = match r.post_id.as_ref() {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return None,
    };
    let posted_at = r.posted_at.as_ref().and_then(|v| v.as_str()).and_then(parse_rfc3339)?;
    let url = r
        .url
        .as_ref()
        .and_then(|v| v.as_str())
        .filter(|s| s.starts_with("https://"))
        .map(str::to_string)
        .unwrap_or_else(|| format!("https://x.com/i/status/{post_id}"));
    let reset_type = r
        .reset_type
        .as_ref()
        .and_then(|v| v.as_str())
        .and_then(|s| match s {
            "automatic" | "banked" | "both" => Some(s.to_string()),
            _ => None,
        });
    let (platform_label, credit_url) = if platform == "codex" {
        ("Codex", CREDIT_CODEX)
    } else {
        ("Antigravity", CREDIT_AGY)
    };
    let (event_type, title) = match reset_type.as_deref() {
        Some("automatic") => ("official_reset", format!("{platform_label} 官方宣布自动重置")),
        Some("banked") => ("banked_reset_grant", format!("{platform_label} 官方发放重置卡")),
        Some("both") => ("official_reset_and_bank", format!("{platform_label} 官方宣布自动重置并发放重置卡")),
        _ => ("official_announcement", format!("{platform_label} 官方发布额度相关公告")),
    };
    let mut summary = match reset_type.as_deref() {
        Some("automatic") => format!("第三方监测从 {platform_label} 官方账号的公开帖中记录到“自动重置额度”公告。"),
        Some("banked") => format!("第三方监测从 {platform_label} 官方账号的公开帖中记录到“发放重置卡”公告；发放重置卡本身不会立即恢复额度。"),
        Some("both") => format!("第三方监测从 {platform_label} 官方账号的公开帖中记录到同时包含“自动重置”和“发放重置卡”的公告。"),
        _ => format!("第三方监测从 {platform_label} 官方账号的公开帖中记录到额度相关公告（类型未分类）。"),
    }
    .to_string();
    summary.push_str(&format!("公告不代表已覆盖你的账户，请打开原帖核实适用条件；数据来源：{credit_url}"));
    Some(IntelItem {
        uid: format!("tokenusage:{platform}:{post_id}"),
        source: "tokenusage.dev".into(),
        platform: platform.into(),
        post_id,
        url,
        event_type: event_type.into(),
        reset_type,
        title,
        summary,
        posted_at,
        discovered_at: now,
        credibility: "official_relayed".into(),
        is_read: false,
    })
}

/// 供单元测试与解析验证使用：解析 API 原始 JSON。
#[cfg(test)]
pub fn parse_feed_json(platform: &str, body: &Value, now: i64) -> Vec<IntelItem> {
    parse_resets(body)
        .iter()
        .filter_map(|r| normalize(platform, r, now))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_reset_types() {
        let body = json!({
            "source": "https://tokenusage.dev/resets",
            "generatedAt": "2026-12-17T01:06:42.777Z",
            "resets": [
                { "postId": "111", "url": "https://x.com/i/status/111", "postedAt": "2026-12-11T21:00:18.000Z", "detectedAt": "2026-12-11T21:01:11.653Z", "resetType": "automatic" },
                { "postId": "222", "url": "https://x.com/i/status/222", "postedAt": "2026-12-03T07:47:17.000Z", "detectedAt": "2026-12-03T07:48:25.335Z", "resetType": "banked" },
                { "postId": "333", "url": "https://x.com/i/status/333", "postedAt": "2026-12-01T00:00:00.000Z", "detectedAt": "2026-12-01T00:00:00.000Z", "resetType": "both" },
                { "postId": "444", "url": "https://x.com/i/status/444", "postedAt": "2026-11-01T00:00:00.000Z", "detectedAt": "2026-11-01T00:00:00.000Z", "resetType": null }
            ]
        });
        let items = parse_feed_json("codex", &body, 1_797_469_700);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].uid, "tokenusage:codex:111");
        assert_eq!(items[0].event_type, "official_reset");
        assert_eq!(items[0].reset_type.as_deref(), Some("automatic"));
        assert_eq!(items[1].event_type, "banked_reset_grant");
        assert_eq!(items[2].event_type, "official_reset_and_bank");
        assert_eq!(items[3].event_type, "official_announcement");
        assert!(items[3].reset_type.is_none());
        assert_eq!(items[0].credibility, "official_relayed");
        assert!(!items[0].is_read);
        assert!(items[0].summary.contains("tokenusage.dev/resets"));
    }

    #[test]
    fn agy_platform_and_missing_fields() {
        let body = json!({
            "resets": [
                { "postId": 555, "postedAt": "2026-12-05T22:05:13.000Z", "resetType": "automatic" },
                { "postedAt": "2026-12-05T22:05:13.000Z", "resetType": "automatic" },
                { "postId": "556", "postedAt": "not-a-date", "resetType": "automatic" }
            ]
        });
        let items = parse_feed_json("agy", &body, 100);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].platform, "agy");
        assert_eq!(items[0].url, "https://x.com/i/status/555");
        assert!(items[0].title.contains("Antigravity"));
        assert!(items[0].summary.contains("antigravity-reset"));
    }

    #[test]
    fn malformed_and_null_entries_do_not_break_the_feed() {
        let body = json!({
            "resets": [
                null,
                "garbage",
                { "postId": "777", "postedAt": "2026-12-05T22:05:13.000Z", "resetType": 123, "url": 456 },
                { "postId": "888", "postedAt": "2026-12-06T22:05:13.000Z", "resetType": "automatic" }
            ]
        });
        let items = parse_feed_json("codex", &body, 100);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].uid, "tokenusage:codex:777");
        assert!(items[0].reset_type.is_none());
        assert_eq!(items[0].url, "https://x.com/i/status/777");
        assert_eq!(items[1].reset_type.as_deref(), Some("automatic"));
        // resets 为 null / 缺失 / 非数组时返回空列表而不是解析失败
        assert!(parse_feed_json("codex", &json!({ "resets": null }), 100).is_empty());
        assert!(parse_feed_json("codex", &json!({}), 100).is_empty());
        assert!(parse_feed_json("codex", &json!({ "resets": {} }), 100).is_empty());
    }
}
