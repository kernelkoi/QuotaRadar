//! 机场套餐每日额度历史。
//!
//! 数据来源：优先直连机场面板 `/api/subscribe` 与 `/api/traffic` 拉取每日明细；
//! 失败时回退只读本机 QuotaPilot 已同步的 SQLite（`daily_traffic` + `plan_cycles`）。
//! 经用户明确授权，直连所需的面板凭据仅在内存中从 QuotaPilot 的 DPAPI 文件解密使用，
//! 不写日志、不入库、不回显。拉取结果写入本机 `quota_daily` 表，离线时仍能展示已有历史。

use crate::local_time::fmt_local_date;
use crate::storage::Store;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use time::{OffsetDateTime, UtcOffset};

const CYCLE_KEY: &str = "quota_history_cycle";
const FETCH_AT_KEY: &str = "quota_fetch_at";
const SOURCE_KEY: &str = "quota_source";
const FETCH_MIN_INTERVAL_SECS: i64 = 300;
const PANEL_BASE_DEFAULT: &str = "https://cn-panel.tianjiyun.org";
const PANEL_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const MAX_PANEL_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct QuotaCycleMeta {
    pub plan_name: String,
    pub total_bytes: i64,
    pub start_date: String,
    pub end_date: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct QuotaDailyPoint {
    pub date: String,
    pub up: i64,
    pub down: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct QuotaDailyView {
    pub available: bool,
    pub source: String,
    pub error: Option<String>,
    pub plan_name: String,
    pub cycle_start: String,
    pub cycle_end: String,
    pub today: String,
    pub total_bytes: i64,
    pub used_bytes: i64,
    pub earliest_date: Option<String>,
    pub latest_date: Option<String>,
    pub days: Vec<QuotaDailyPoint>,
    pub note: String,
}

/// 依次尝试：环境变量、可执行文件上级目录中的 QuotaPilot、当前目录旁边的 QuotaPilot。
pub fn find_quotapilot_db() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("QUOTAPILOT_DB") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    let mut starts: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        starts.extend(exe.ancestors().skip(1).map(PathBuf::from));
    }
    if let Ok(cwd) = std::env::current_dir() {
        starts.extend(cwd.ancestors().map(PathBuf::from));
    }
    for base in starts {
        for rel in ["QuotaPilot/data/quotapilot.db", "quotaPilot/data/quotapilot.db"] {
            let p = base.join(rel);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let fallback = PathBuf::from(r"E:\code_project\codex\QuotaPilot\data\quotapilot.db");
    fallback.is_file().then_some(fallback)
}

fn open_readonly(path: &PathBuf) -> Result<Connection, String> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("无法以只读方式打开 QuotaPilot 数据库：{e}"))
}

/// 经用户明确授权：只读解密 QuotaPilot 保存的机场面板凭据，仅在内存中用于请求。
/// 不写日志、不入库、不回显。
#[cfg(windows)]
mod dpapi {
    use std::ffi::c_void;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    pub fn decrypt(data: &[u8]) -> Result<Vec<u8>, String> {
        if data.is_empty() {
            return Err("凭据文件为空".into());
        }
        let input = DataBlob { cb_data: data.len() as u32, pb_data: data.as_ptr() as *mut u8 };
        let mut out = DataBlob { cb_data: 0, pb_data: std::ptr::null_mut() };
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
                &mut out,
            )
        };
        if ok == 0 {
            let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            return Err(format!("DPAPI 解密失败（错误码 {code}）"));
        }
        let result = if out.pb_data.is_null() || out.cb_data == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(out.pb_data, out.cb_data as usize) }.to_vec()
        };
        unsafe {
            LocalFree(out.pb_data as *mut c_void);
        }
        Ok(result)
    }
}

#[cfg(not(windows))]
mod dpapi {
    pub fn decrypt(_data: &[u8]) -> Result<Vec<u8>, String> {
        Err("仅支持 Windows DPAPI".into())
    }
}

fn quotapilot_data_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("QUOTAPILOT_DATA_DIR") {
        let p = PathBuf::from(dir);
        if p.join("credentials.dpapi").is_file() {
            return Some(p);
        }
    }
    find_quotapilot_db().and_then(|p| p.parent().map(PathBuf::from))
}

fn read_quotapilot_cookie() -> Result<String, String> {
    let dir = quotapilot_data_dir().ok_or_else(|| "未找到 QuotaPilot 数据目录".to_string())?;
    let path = dir.join("credentials.dpapi");
    let raw = std::fs::read(&path).map_err(|e| format!("读取 QuotaPilot 凭据文件失败：{e}"))?;
    let plain = dpapi::decrypt(&raw)?;
    let value: serde_json::Value =
        serde_json::from_slice(&plain).map_err(|e| format!("QuotaPilot 凭据格式异常：{e}"))?;
    let cookie = value.get("cookie").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if cookie.is_empty() || !cookie.contains("tj_auth=") {
        return Err("QuotaPilot 凭据中没有 tj_auth".into());
    }
    Ok(cookie)
}

fn shanghai_date(ts: i64) -> String {
    let dt = OffsetDateTime::from_unix_timestamp(ts).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let offset = UtcOffset::from_hms(8, 0, 0).expect("UTC+8 是合法偏移");
    let dt = dt.to_offset(offset);
    format!("{:04}-{:02}-{:02}", dt.year(), u8::from(dt.month()), dt.day())
}

fn panel_base_url() -> String {
    std::env::var("QUOTAPILOT_PROVIDER_BASE_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| PANEL_BASE_DEFAULT.to_string())
}

#[derive(Deserialize)]
struct TrafficItem {
    at: i64,
    #[serde(rename = "uploadBytes", default)]
    upload_bytes: i64,
    #[serde(rename = "downloadBytes", default)]
    download_bytes: i64,
}

#[derive(Deserialize, Default)]
struct SubscribeData {
    #[serde(rename = "planName", default)]
    plan_name: String,
    #[serde(rename = "totalBytes", default)]
    total_bytes: i64,
    #[serde(rename = "nextResetAt", default)]
    next_reset_at: Option<i64>,
    #[serde(rename = "expiredAt", default)]
    expired_at: Option<i64>,
}

fn panel_client(proxy: Option<&str>) -> Result<reqwest::Client, String> {
    let mut b = reqwest::Client::builder().timeout(Duration::from_secs(15));
    b = match proxy {
        Some(p) => b.proxy(reqwest::Proxy::all(p).map_err(|e| format!("代理配置失败：{e}"))?),
        None => b.no_proxy(),
    };
    b.build().map_err(|e| format!("HTTP 客户端初始化失败：{e}"))
}

async fn panel_get_json(
    client: &reqwest::Client,
    base: &str,
    path: &str,
    cookie: &str,
) -> Result<serde_json::Value, String> {
    let resp = client
        .get(format!("{base}{path}"))
        .header(reqwest::header::ACCEPT, "application/json, text/plain, */*")
        .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9")
        .header(reqwest::header::USER_AGENT, PANEL_UA)
        .header(reqwest::header::REFERER, format!("{base}/"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .map_err(|e| format!("请求机场面板失败：{e}"))?;
    let status = resp.status();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err(format!("机场面板认证失败（HTTP {}）", status.as_u16()));
    }
    if status.as_u16() == 429 {
        return Err("机场面板请求被限流（HTTP 429）".into());
    }
    if !status.is_success() {
        return Err(format!("机场面板返回 HTTP {}", status.as_u16()));
    }
    if resp.content_length().is_some_and(|n| n as usize > MAX_PANEL_BYTES) {
        return Err("机场面板响应过大，已拒绝解析".into());
    }
    let body = resp.bytes().await.map_err(|e| format!("读取机场面板响应失败：{e}"))?;
    if body.len() > MAX_PANEL_BYTES {
        return Err("机场面板响应过大，已拒绝解析".into());
    }
    let value: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("机场面板响应不是合法 JSON：{e}"))?;
    let st = value.get("status").and_then(|v| v.as_str()).unwrap_or("");
    if st != "success" {
        let msg = value.get("message").and_then(|v| v.as_str()).unwrap_or("未知错误");
        return Err(format!("机场面板返回失败：{msg}"));
    }
    Ok(value)
}

async fn panel_get_with_fallback(path: &str, cookie: &str) -> Result<serde_json::Value, String> {
    let base = panel_base_url();
    let direct = panel_client(None)?;
    match panel_get_json(&direct, &base, path, cookie).await {
        Ok(v) => Ok(v),
        Err(direct_err) => {
            let proxy = panel_client(Some("http://127.0.0.1:7897"))?;
            match panel_get_json(&proxy, &base, path, cookie).await {
                Ok(v) => Ok(v),
                Err(proxy_err) => Err(format!("直连失败（{direct_err}），经 7897 失败（{proxy_err}）")),
            }
        }
    }
}

async fn fetch_from_panel(store: &Store) -> Result<usize, String> {
    let cookie = read_quotapilot_cookie()?;
    let sub_value = panel_get_with_fallback("/api/subscribe", &cookie).await?;
    let sub: SubscribeData = serde_json::from_value(
        sub_value.get("data").cloned().unwrap_or(serde_json::Value::Null),
    )
    .map_err(|e| format!("套餐接口字段异常：{e}"))?;
    if sub.total_bytes <= 0 {
        return Err("套餐接口没有返回有效的总额度".into());
    }

    let traffic_value = panel_get_with_fallback("/api/traffic", &cookie).await?;
    let items: Vec<TrafficItem> = serde_json::from_value(
        traffic_value.get("data").cloned().unwrap_or(serde_json::Value::Null),
    )
    .map_err(|e| format!("流量接口字段异常：{e}"))?;
    let mut merged: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for item in items {
        let date = shanghai_date(item.at);
        let e = merged.entry(date).or_insert((0, 0));
        e.0 += item.upload_bytes.max(0);
        e.1 += item.download_bytes.max(0);
    }
    let rows: Vec<(String, i64, i64)> = merged.into_iter().map(|(d, (u, dn))| (d, u, dn)).collect();
    if rows.is_empty() {
        return Err("流量接口没有返回每日明细".into());
    }

    let end_date = sub
        .expired_at
        .or(sub.next_reset_at)
        .filter(|ts| *ts > 0)
        .map(shanghai_date)
        .unwrap_or_else(|| rows.last().map(|r| r.0.clone()).unwrap_or_default());
    let meta = QuotaCycleMeta {
        plan_name: sub.plan_name,
        total_bytes: sub.total_bytes,
        start_date: rows[0].0.clone(),
        end_date,
    };
    if let Ok(json) = serde_json::to_string(&meta) {
        store.set_kv(CYCLE_KEY, &json);
    }
    store.set_kv(SOURCE_KEY, "机场面板每日明细（直连）");
    let n = store.upsert_quota_daily(&rows, "panel", crate::engine::now_ts());
    if n == 0 {
        return Err("每日明细写入本机数据库失败".into());
    }
    Ok(n)
}

/// 拉取机场面板每日明细：优先直连面板，失败时回退读取 QuotaPilot 已同步的本地数据库。
/// 成功或回退后 5 分钟内不重复请求面板。
pub async fn sync_quota_history(store: &Store) -> Result<usize, String> {
    let now = crate::engine::now_ts();
    if let Some(last) = store.get_kv(FETCH_AT_KEY).and_then(|s| s.parse::<i64>().ok()) {
        if (0..FETCH_MIN_INTERVAL_SECS).contains(&(now - last)) && !store.quota_daily_all().is_empty() {
            return Ok(0);
        }
    }
    match fetch_from_panel(store).await {
        Ok(n) => {
            store.set_kv(FETCH_AT_KEY, &now.to_string());
            Ok(n)
        }
        Err(e) => match sync_from_quotapilot(store) {
            Ok(_) => {
                store.set_kv(FETCH_AT_KEY, &now.to_string());
                store.set_kv(SOURCE_KEY, "机场面板每日明细（QuotaPilot 只读回退）");
                crate::log::warning!("机场面板直连失败，已回退读取 QuotaPilot 数据库：{e}");
                Err(format!("机场面板直连失败，已使用 QuotaPilot 本地数据：{e}"))
            }
            Err(_) => Err(e),
        },
    }
}

/// 从 QuotaPilot 数据库导入每日明细与当前套餐周期；返回导入的每日行数。
pub fn sync_from_quotapilot(store: &Store) -> Result<usize, String> {
    let path = find_quotapilot_db().ok_or_else(|| "未找到 QuotaPilot 数据库（daily_traffic）".to_string())?;
    let conn = open_readonly(&path)?;

    let rows: Vec<(String, i64, i64)>;
    {
        let mut stmt = conn
            .prepare("SELECT stat_date, upload_bytes, download_bytes FROM daily_traffic ORDER BY stat_date ASC")
            .map_err(|e| format!("读取 daily_traffic 失败：{e}"))?;
        let mapped = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))
            .map_err(|e| format!("读取 daily_traffic 失败：{e}"))?;
        rows = mapped.flatten().collect();
    }
    if rows.is_empty() {
        return Err("QuotaPilot 中还没有每日明细".into());
    }

    let cycle = conn
        .query_row(
            "SELECT plan_name, total_bytes, reserved_bytes, started_at, ends_at
             FROM plan_cycles WHERE is_active=1 ORDER BY id DESC LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                ))
            },
        )
        .optional()
        .map_err(|e| format!("读取 plan_cycles 失败：{e}"))?;

    if let Some((plan_name, total, _reserved, started_at, ends_at)) = cycle {
        let meta = QuotaCycleMeta {
            plan_name,
            total_bytes: total,
            start_date: fmt_local_date(started_at),
            end_date: ends_at
                .map(fmt_local_date)
                .unwrap_or_else(|| rows.last().map(|r| r.0.clone()).unwrap_or_default()),
        };
        if let Ok(json) = serde_json::to_string(&meta) {
            store.set_kv(CYCLE_KEY, &json);
        }
    }

    let n = store.upsert_quota_daily(&rows, "quotapilot", crate::engine::now_ts());
    if n == 0 {
        return Err("每日明细写入本机数据库失败".into());
    }
    Ok(n)
}

fn load_cycle(store: &Store) -> Option<QuotaCycleMeta> {
    store
        .get_kv(CYCLE_KEY)
        .and_then(|s| serde_json::from_str::<QuotaCycleMeta>(&s).ok())
        .filter(|m| !m.start_date.is_empty())
}

/// 组装给前端的每日额度视图（只返回已采集到的日期，缺失日期由前端断点呈现）。
pub fn build_quota_daily(store: &Store, error: Option<String>) -> QuotaDailyView {
    let now = crate::engine::now_ts();
    let cycle = load_cycle(store);
    let all = store.quota_daily_all();

    let mut days: Vec<QuotaDailyPoint> = Vec::new();
    let mut used: i64 = 0;
    if let Some(c) = &cycle {
        for (date, up, down) in all {
            if date.as_str() >= c.start_date.as_str() && date.as_str() <= c.end_date.as_str() {
                used += up + down;
                days.push(QuotaDailyPoint { date, up, down });
            }
        }
    } else {
        for (date, up, down) in all {
            used += up + down;
            days.push(QuotaDailyPoint { date, up, down });
        }
    }

    let earliest_date = days.first().map(|d| d.date.clone());
    let latest_date = days.last().map(|d| d.date.clone());
    let (cycle_start, cycle_end, plan_name, total_bytes) = match &cycle {
        Some(c) => (c.start_date.clone(), c.end_date.clone(), c.plan_name.clone(), c.total_bytes),
        None => (
            earliest_date.clone().unwrap_or_default(),
            latest_date.clone().unwrap_or_default(),
            String::new(),
            0,
        ),
    };
    let available = !days.is_empty() && total_bytes > 0 && !cycle_start.is_empty();
    let source = store
        .get_kv(SOURCE_KEY)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "机场面板每日明细（QuotaPilot 只读同步）".into());
    QuotaDailyView {
        available,
        source,
        error,
        plan_name,
        cycle_start,
        cycle_end,
        today: fmt_local_date(now),
        total_bytes,
        used_bytes: used,
        earliest_date,
        latest_date,
        days,
        note: "每日明细按服务商统计日归集；缺失日期显示为断点，不补零。".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_without_cache_is_unavailable_and_explains() {
        let store = Store::open_memory().unwrap();
        let v = build_quota_daily(&store, Some("未找到".into()));
        assert!(!v.available);
        assert!(v.days.is_empty());
        assert_eq!(v.error.as_deref(), Some("未找到"));
    }

    #[test]
    fn shanghai_date_uses_utc_plus_8() {
        // 2026-11-30 16:30 UTC = 2026-12-01 00:30 北京时间
        assert_eq!(shanghai_date(1_796_056_200), "2026-12-01");
        // 2026-11-30 15:30 UTC = 2026-11-30 23:30 北京时间
        assert_eq!(shanghai_date(1_796_052_600), "2026-11-30");
    }

    #[test]
    fn traffic_items_group_by_shanghai_day() {
        let items: Vec<TrafficItem> = serde_json::from_str(
            r#"[{"at":1796065800,"uploadBytes":10,"downloadBytes":100},
                {"at":1796069400,"uploadBytes":5,"downloadBytes":50}]"#,
        )
        .unwrap();
        let mut merged: BTreeMap<String, (i64, i64)> = BTreeMap::new();
        for item in items {
            let e = merged.entry(shanghai_date(item.at)).or_insert((0, 0));
            e.0 += item.upload_bytes;
            e.1 += item.download_bytes;
        }
        assert_eq!(merged.get("2026-12-01"), Some(&(15, 150)));
    }

    #[test]
    fn view_sums_days_inside_cycle_only() {
        let store = Store::open_memory().unwrap();
        store.upsert_quota_daily(
            &[
                ("2026-11-30".into(), 10, 20),
                ("2026-12-01".into(), 100, 900),
                ("2026-12-02".into(), 50, 450),
                ("2027-01-05".into(), 1, 1),
            ],
            "quotapilot",
            0,
        );
        store.set_kv(
            CYCLE_KEY,
            r#"{"plan_name":"测试套餐","total_bytes":10000,"start_date":"2026-12-01","end_date":"2027-01-04"}"#,
        );
        let v = build_quota_daily(&store, None);
        assert!(v.available);
        assert_eq!(v.days.len(), 2);
        assert_eq!(v.used_bytes, 1500);
        assert_eq!(v.cycle_start, "2026-12-01");
        assert_eq!(v.cycle_end, "2027-01-04");
    }
}
