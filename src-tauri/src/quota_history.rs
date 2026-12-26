//! 机场套餐每日额度历史。
//!
//! 数据来源：优先直连机场面板 `/api/subscribe` 与 `/api/traffic` 拉取每日明细；
//! 失败时回退只读本机 QuotaPilot 已同步的 SQLite（`daily_traffic` + `plan_cycles`）。
//! 经用户明确授权，直连所需的面板凭据仅在内存中从 QuotaPilot 的 DPAPI 文件解密使用，
//! 不写日志、不入库、不回显。拉取结果写入本机 `quota_daily` 表，离线时仍能展示已有历史。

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
const ERROR_KEY: &str = "quota_fetch_error";
const FETCH_MIN_INTERVAL_SECS: i64 = 300;
const PRIMARY: &str = "https://panel.tianjiyun.org";
const BACKUP: &str = "https://cn-panel.tianjiyun.org";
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

/// 依次尝试：环境变量 QUOTAPILOT_DB、可执行文件上级目录中的 QuotaPilot、当前目录旁边的 QuotaPilot。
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
    None
}

fn open_readonly(path: &PathBuf) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("无法以只读方式打开 QuotaPilot 数据库：{e}"))?;
    // QuotaPilot 正在写库 / 切换 WAL 时等待锁释放，而不是立即 SQLITE_BUSY 失败
    let _ = conn.busy_timeout(Duration::from_millis(2000));
    Ok(conn)
}

/// 只读读取 QuotaPilot 当前生效套餐周期的开始时间（秒级时间戳）。
/// 仅用于推算机场额度的周期时长，供额度规划页计算周期进度与每日预算；不读取任何凭证。
/// 仅当该周期的结束时间与当前重置时间一致（±120 秒）时才采用，避免把旧周期数据套到新周期上。
pub fn active_cycle_start(resets_at: i64) -> Option<i64> {
    let path = find_quotapilot_db()?;
    let conn = open_readonly(&path).ok()?;
    conn.query_row(
        "SELECT started_at FROM plan_cycles WHERE is_active=1 AND ABS(ends_at - ?1) <= 120 ORDER BY id DESC LIMIT 1",
        [resets_at],
        |r| r.get::<_, i64>(0),
    )
    .optional()
    .ok()
    .flatten()
    .filter(|t| *t > 0)
}

/// 仅当每日明细记录的周期结束日期与当前重置时间同属一天（北京时间）时，返回周期起始时间戳；
/// 避免周期切换后把上一周期的起点套到新周期上，推算出一倍多的错误周期时长。
pub fn stored_cycle_start_ts_for(store: &Store, resets_at: i64) -> Option<i64> {
    let raw = store.get_kv(CYCLE_KEY)?;
    let meta: QuotaCycleMeta = serde_json::from_str(&raw).ok()?;
    if meta.end_date.is_empty() || meta.end_date != shanghai_date(resets_at) {
        return None;
    }
    parse_shanghai_date_ts(&meta.start_date)
}

fn parse_shanghai_date_ts(date: &str) -> Option<i64> {
    let mut parts = date.split('-');
    let y: i32 = parts.next()?.parse().ok()?;
    let m: u8 = parts.next()?.parse().ok()?;
    let d: u8 = parts.next()?.parse().ok()?;
    let date = time::Date::from_calendar_date(y, time::Month::try_from(m).ok()?, d).ok()?;
    Some(date.midnight().assume_utc().unix_timestamp() - 8 * 3600)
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
    value.get("cookie").and_then(|v| v.as_str()).and_then(auth_cookie)
        .map(str::to_owned).ok_or_else(|| "QuotaPilot 凭据缺少有效 tj_auth".into())
}

fn auth_cookie(raw: &str) -> Option<&str> {
    raw.split(';').map(str::trim).find(|part| {
        part.strip_prefix("tj_auth=").is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_graphic()))
    })
}

fn shanghai_date(ts: i64) -> String {
    let dt = OffsetDateTime::from_unix_timestamp(ts).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let offset = UtcOffset::from_hms(8, 0, 0).expect("UTC+8 是合法偏移");
    let dt = dt.to_offset(offset);
    format!("{:04}-{:02}-{:02}", dt.year(), u8::from(dt.month()), dt.day())
}

// 主站优先走本机代理。仅允许两个固定的 HTTPS 目的地。
async fn routes<T, F>(mut request: impl FnMut(&'static str, bool) -> F) -> Result<T, String>
where
    F: std::future::Future<Output = Result<T, String>>,
{
    let mut errors = Vec::new();
    for (base, proxy) in [(PRIMARY, true), (PRIMARY, false), (BACKUP, false), (BACKUP, true)] {
        match request(base, proxy).await {
            Ok(value) => return Ok(value),
            Err(err) => {
                let route = if proxy { "代理" } else { "直连" };
                errors.push(format!("{base} {route}：{err}"));
            }
        }
    }
    Err(errors.join("；"))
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
    #[serde(rename = "planId", default)]
    plan_id: Option<i64>,
    #[serde(rename = "planName", default)]
    plan_name: String,
    #[serde(rename = "totalBytes", default)]
    total_bytes: i64,
    #[serde(rename = "usedBytes", default)]
    used_bytes: i64,
    #[serde(rename = "uploadBytes", default)]
    upload_bytes: i64,
    #[serde(rename = "downloadBytes", default)]
    download_bytes: i64,
    #[serde(rename = "nextResetAt", default)]
    next_reset_at: Option<i64>,
    #[serde(rename = "expiredAt", default)]
    expired_at: Option<i64>,
}

/// `/api/subscribe` 解析结果：额度快照（providers/clash_quota.rs）与每日明细同步共用。
#[derive(Clone, Debug, Default)]
pub struct PanelSubscribe {
    pub plan_id: Option<i64>,
    pub plan_name: String,
    pub total_bytes: i64,
    pub used_bytes: i64,
    pub next_reset_at: Option<i64>,
    pub expired_at: Option<i64>,
}

fn parse_subscribe(value: &serde_json::Value) -> Result<PanelSubscribe, String> {
    let d: SubscribeData = serde_json::from_value(
        value.get("data").cloned().unwrap_or(serde_json::Value::Null),
    )
    .map_err(|e| format!("套餐接口字段异常：{e}"))?;
    let used = if d.used_bytes > 0 {
        d.used_bytes
    } else {
        d.upload_bytes.max(0).saturating_add(d.download_bytes.max(0))
    };
    Ok(PanelSubscribe {
        plan_id: d.plan_id,
        plan_name: d.plan_name,
        total_bytes: d.total_bytes,
        used_bytes: used,
        next_reset_at: d.next_reset_at,
        expired_at: d.expired_at,
    })
}

/// 面板订阅响应的短时缓存：额度快照采集与每日明细同步几乎同时触发，避免重复请求同一接口。
const SUBSCRIBE_CACHE_SECS: i64 = 60;
static SUBSCRIBE_CACHE: tokio::sync::Mutex<Option<(i64, PanelSubscribe)>> =
    tokio::sync::Mutex::const_new(None);

/// 直连机场面板读取当前套餐订阅信息（只读、短时缓存）。凭据仅在内存中使用，不落日志/数据库。
pub async fn fetch_panel_subscribe() -> Result<PanelSubscribe, String> {
    let mut cache = SUBSCRIBE_CACHE.lock().await;
    let now = crate::engine::now_ts();
    if let Some((at, sub)) = cache.as_ref() {
        if (0..SUBSCRIBE_CACHE_SECS).contains(&(now - *at)) {
            return Ok(sub.clone());
        }
    }
    let cookie = read_quotapilot_cookie()?;
    let value = panel_get_with_fallback("/api/subscribe", &cookie).await?;
    let sub = parse_subscribe(&value)?;
    if sub.total_bytes <= 0 {
        return Err("套餐接口没有返回有效的总额度".into());
    }
    *cache = Some((crate::engine::now_ts(), sub.clone()));
    Ok(sub)
}

/// 直连面板超时（秒）：较短，失败后尽快改走本机代理。
const PANEL_DIRECT_TIMEOUT_SECS: u64 = 6;
const PANEL_PROXY_TIMEOUT_SECS: u64 = 15;

fn panel_proxy_url() -> String {
    std::env::var("QUOTAPILOT_PANEL_PROXY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "http://127.0.0.1:7897".to_string())
}

fn build_panel_client(proxy: Option<&str>, timeout_secs: u64) -> Result<reqwest::Client, String> {
    let mut b = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(timeout_secs));
    b = match proxy {
        Some(p) => b.proxy(reqwest::Proxy::all(p).map_err(|e| format!("代理配置失败：{e}"))?),
        None => b.no_proxy(),
    };
    b.build().map_err(|e| format!("HTTP 客户端初始化失败：{e}"))
}

/// 复用的面板 HTTP 客户端：直连与经本机代理各一个（Client 内部维护连接池）。
fn panel_direct_client() -> Result<reqwest::Client, String> {
    static C: std::sync::OnceLock<Result<reqwest::Client, String>> = std::sync::OnceLock::new();
    C.get_or_init(|| build_panel_client(None, PANEL_DIRECT_TIMEOUT_SECS)).clone()
}

fn panel_proxy_client() -> Result<reqwest::Client, String> {
    static C: std::sync::OnceLock<Result<reqwest::Client, String>> = std::sync::OnceLock::new();
    C.get_or_init(|| build_panel_client(Some(&panel_proxy_url()), PANEL_PROXY_TIMEOUT_SECS)).clone()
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
    let mut resp = resp;
    let mut body: Vec<u8> = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("读取机场面板响应失败：{e}"))?
    {
        if body.len() + chunk.len() > MAX_PANEL_BYTES {
            return Err("机场面板响应过大，已拒绝解析".into());
        }
        body.extend_from_slice(&chunk);
    }
    let value: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("机场面板响应不是合法 JSON：{e}"))?;
    let st = value.get("status").and_then(|v| v.as_str()).unwrap_or("");
    if st != "success" {
        return Err("机场面板返回失败".into());
    }
    Ok(value)
}

async fn panel_get_with_fallback(path: &str, cookie: &str) -> Result<serde_json::Value, String> {
    routes(|base, proxy| async move {
        let client = if proxy { panel_proxy_client()? } else { panel_direct_client()? };
        panel_get_json(&client, base, path, cookie).await
    }).await
}

/// 解析面板每日明细对应的本周期起始日期（北京时间 YYYY-MM-DD）。优先级：
/// 1. QuotaPilot 当前生效周期的 started_at（ends_at 与 nextResetAt 一致）；
/// 2. 本机已保存的周期元数据：结束日期与本次一致时沿用其起始日期（重复同步不漂移）；
/// 3. 已保存的上一周期实际时长推算新周期起点（面板接口没有周期长度字段）；
/// 4. 兜底取本次明细最早的一天（空明细时取结束日期）。
fn resolve_start_date(
    store: &Store,
    active_start: Option<i64>,
    end_ts: Option<i64>,
    end_date: &str,
    rows: &[(String, i64, i64)],
) -> String {
    if let Some(ts) = active_start {
        return shanghai_date(ts);
    }
    if let Some(meta) = load_cycle(store) {
        if meta.end_date == end_date && !meta.start_date.is_empty() {
            return meta.start_date;
        }
        if let (Some(prev_start), Some(prev_end), Some(end_ts)) = (
            parse_shanghai_date_ts(&meta.start_date),
            parse_shanghai_date_ts(&meta.end_date),
            end_ts,
        ) {
            let duration = prev_end - prev_start;
            if duration > 0 && meta.end_date != end_date {
                let candidate = shanghai_date(end_ts - duration);
                if candidate.as_str() < end_date {
                    return candidate;
                }
            }
        }
    }
    rows.first()
        .map(|r| r.0.clone())
        .unwrap_or_else(|| end_date.to_string())
}

async fn fetch_from_panel(store: &Store) -> Result<usize, String> {
    let cookie = read_quotapilot_cookie()?;
    let sub = fetch_panel_subscribe().await?;

    let traffic_value = panel_get_with_fallback("/api/traffic", &cookie).await?;
    let items: Vec<TrafficItem> = serde_json::from_value(
        traffic_value.get("data").cloned().unwrap_or(serde_json::Value::Null),
    )
    .map_err(|e| format!("流量接口字段异常：{e}"))?;
    let mut merged: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for item in items {
        let date = shanghai_date(item.at);
        let e = merged.entry(date).or_insert((0, 0));
        e.0 = e.0.saturating_add(item.upload_bytes.max(0));
        e.1 = e.1.saturating_add(item.download_bytes.max(0));
    }
    let rows: Vec<(String, i64, i64)> = merged.into_iter().map(|(d, (u, dn))| (d, u, dn)).collect();
    if rows.is_empty() {
        return Err("流量接口没有返回每日明细".into());
    }

    // 本周期结束时间优先取 nextResetAt（下次周期重置）；expiredAt 是订阅整体到期时间，
    // 自动续费套餐里两者可能相差很远（与 QuotaPilot 的 plan_cycles.ends_at 口径一致）。
    let end_ts = sub
        .next_reset_at
        .filter(|ts| *ts > 0)
        .or(sub.expired_at.filter(|ts| *ts > 0));
    let end_date = end_ts
        .map(shanghai_date)
        .unwrap_or_else(|| rows.last().map(|r| r.0.clone()).unwrap_or_default());
    // 周期开始日期：优先用 QuotaPilot 当前生效周期（与回退路径口径一致），
    // 其次沿用本机已记录的周期起点/上一周期时长推算，避免面板返回跨周期历史明细时
    // 把上一周期流量算进本周期。详见 resolve_start_date。
    let start_date = resolve_start_date(
        store,
        end_ts.and_then(active_cycle_start),
        end_ts,
        &end_date,
        &rows,
    );
    let n = store.upsert_quota_daily(&rows, "panel", crate::engine::now_ts());
    if n == 0 {
        return Err("每日明细写入本机数据库失败".into());
    }
    // 明细写入成功后再更新周期元数据与来源，避免写库失败时元数据已换新而明细仍是旧数据
    let meta = QuotaCycleMeta {
        plan_name: sub.plan_name,
        total_bytes: sub.total_bytes,
        start_date,
        end_date,
    };
    if let Ok(json) = serde_json::to_string(&meta) {
        store.set_kv(CYCLE_KEY, &json);
    }
    store.set_kv(SOURCE_KEY, "机场面板每日明细（直连）");
    Ok(n)
}

/// 拉取机场面板每日明细：优先直连面板，失败时回退读取 QuotaPilot 已同步的本地数据库。
/// 无论成功失败，5 分钟内不重复请求面板（失败原因缓存在 kv，期间界面直接读缓存）。
fn fetch_due(store: &Store, now: i64) -> bool {
    match store.get_kv(FETCH_AT_KEY).and_then(|s| s.parse::<i64>().ok()) {
        // 时钟回拨（now < last）时允许立即同步一次，sync_inner 会把 FETCH_AT_KEY 写回 now 自愈
        Some(last) => now < last || now - last >= FETCH_MIN_INTERVAL_SECS,
        None => true,
    }
}

static SYNC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn sync_inner(store: &Store, now: i64) -> Result<usize, String> {
    match fetch_from_panel(store).await {
        Ok(n) => {
            store.set_kv(FETCH_AT_KEY, &now.to_string());
            store.delete_kv(ERROR_KEY);
            Ok(n)
        }
        Err(e) => match sync_from_quotapilot(store) {
            Ok(_) => {
                store.set_kv(FETCH_AT_KEY, &now.to_string());
                store.set_kv(SOURCE_KEY, "机场面板每日明细（QuotaPilot 只读回退）");
                crate::log::warning!("机场面板直连失败，已回退读取 QuotaPilot 数据库：{e}");
                let msg = format!("机场面板直连失败，已使用 QuotaPilot 本地数据：{e}");
                store.set_kv(ERROR_KEY, &msg);
                Err(msg)
            }
            Err(_) => {
                store.set_kv(FETCH_AT_KEY, &now.to_string());
                store.set_kv(ERROR_KEY, &e);
                Err(e)
            }
        },
    }
}

/// 供后台调度与手动刷新调用：到期才同步。返回是否真的尝试了拉取（调用方据此通知界面重读数据库）。
pub async fn sync_quota_history_if_due(store: &Store) -> bool {
    if !fetch_due(store, crate::engine::now_ts()) {
        return false;
    }
    let _guard = SYNC_LOCK.lock().await;
    let now = crate::engine::now_ts();
    if !fetch_due(store, now) {
        return false;
    }
    let _ = sync_inner(store, now).await;
    true
}

/// 最近一次后台同步失败的原因（成功时已清除）。
pub fn last_error(store: &Store) -> Option<String> {
    store.get_kv(ERROR_KEY).filter(|s| !s.trim().is_empty())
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
        rows = mapped
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| format!("读取 daily_traffic 失败：{e}"))?;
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

    let n = store.upsert_quota_daily(&rows, "quotapilot", crate::engine::now_ts());
    if n == 0 {
        return Err("每日明细写入本机数据库失败".into());
    }
    // 没有生效周期时（套餐到期 / 周期尚未开始）不能沿用旧周期元数据：旧日期范围会把新同步的
    // 明细全部过滤掉。此时取最近一条周期记录（缺失则沿用旧元数据）的套餐名与总量，
    // 日期范围按本次明细重建。
    let latest_plan: Option<(String, i64)> = if cycle.is_none() {
        conn.query_row(
            "SELECT plan_name, total_bytes FROM plan_cycles ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(|e| format!("读取 plan_cycles 失败：{e}"))?
    } else {
        None
    };

    let n = store.upsert_quota_daily(&rows, "quotapilot", crate::engine::now_ts());
    if n == 0 {
        return Err("每日明细写入本机数据库失败".into());
    }
    // 明细写入成功后再更新周期元数据；日期统一按北京时间（与面板路径和 stored_cycle_start_ts 口径一致）
    let meta = match cycle {
        Some((plan_name, total, _reserved, started_at, ends_at)) => QuotaCycleMeta {
            plan_name,
            total_bytes: total,
            start_date: shanghai_date(started_at),
            end_date: ends_at
                .map(shanghai_date)
                .unwrap_or_else(|| rows.last().map(|r| r.0.clone()).unwrap_or_default()),
        },
        None => fallback_cycle_meta(load_cycle(store), latest_plan, &rows),
    };
    if let Ok(json) = serde_json::to_string(&meta) {
        store.set_kv(CYCLE_KEY, &json);
    }
    Ok(n)
}

/// 没有生效周期时的周期元数据：日期范围取本次明细的最早/最晚一天，
/// 套餐名与总量取最近一条周期记录，缺失时沿用旧元数据（再缺失则为空/0）。
fn fallback_cycle_meta(
    prev: Option<QuotaCycleMeta>,
    latest_plan: Option<(String, i64)>,
    rows: &[(String, i64, i64)],
) -> QuotaCycleMeta {
    let plan_name = latest_plan
        .as_ref()
        .map(|(name, _)| name.clone())
        .or_else(|| prev.as_ref().map(|m| m.plan_name.clone()))
        .unwrap_or_default();
    let total_bytes = latest_plan
        .map(|(_, total)| total)
        .or_else(|| prev.as_ref().map(|m| m.total_bytes))
        .unwrap_or(0);
    QuotaCycleMeta {
        plan_name,
        total_bytes,
        start_date: rows.first().map(|r| r.0.clone()).unwrap_or_default(),
        end_date: rows.last().map(|r| r.0.clone()).unwrap_or_default(),
    }
}

/// 机场套餐今日已用流量及其所属的北京时间日期。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TodayUsage {
    /// `YYYY-MM-DD`（北京时间），与每日明细的统计日一致
    pub date: String,
    /// 已用流量（字节）；没有这一天的每日明细时为 None（与真实的 0 字节记录区分）
    pub used_bytes: Option<i64>,
}

/// 机场套餐今天（北京时间，与每日明细统计日一致）的已用流量，来自已同步的每日明细缓存。
/// 一并返回所属日期：前端缓存的 dashboard 跨过零点后，据此丢弃仍属于昨天的数据，不把它当成今天的用量。
pub fn today_used(store: &Store, now: i64) -> TodayUsage {
    let date = shanghai_date(now);
    let used_bytes = store
        .quota_daily_all()
        .into_iter()
        .find(|(d, _, _)| *d == date)
        .map(|(_, up, down)| up.max(0).saturating_add(down.max(0)));
    TodayUsage { date, used_bytes }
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
                used = used.saturating_add(up.saturating_add(down));
                days.push(QuotaDailyPoint { date, up, down });
            }
        }
    } else {
        for (date, up, down) in all {
            used = used.saturating_add(up.saturating_add(down));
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
        today: shanghai_date(now),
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

    #[tokio::test]
    async fn panel_failover() {
        for n in 0..=4 {
            let mut calls = Vec::new();
            let result = routes(|host, proxy| {
                calls.push((host, proxy));
                std::future::ready(if calls.len() > n { Ok(()) } else { Err("offline".into()) })
            }).await;
            assert_eq!(result.is_ok(), n < 4);
            let expected = [(PRIMARY, true), (PRIMARY, false), (BACKUP, false), (BACKUP, true)];
            assert_eq!(calls, expected[..(n + 1).min(4)]);
        }
    }

    #[test]
    fn cookie_scope() {
        assert_eq!(auth_cookie("a=x; tj_auth=test==; b=y"), Some("tj_auth=test=="));
        assert_eq!(auth_cookie("not_tj_auth=x; tj_auth="), None);
    }

    #[test]
    fn view_without_cache_is_unavailable_and_explains() {
        let store = Store::open_memory().unwrap();
        let v = build_quota_daily(&store, Some("未找到".into()));
        assert!(!v.available);
        assert!(v.days.is_empty());
        assert_eq!(v.error.as_deref(), Some("未找到"));
    }

    #[test]
    fn parses_subscribe_payload_and_prefers_used_bytes() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"status":"success","data":{"planId":7,"planName":"AI 住宅原生 IP","totalBytes":2000,"usedBytes":1200,"uploadBytes":10,"downloadBytes":20,"nextResetAt":1800000000,"expiredAt":1900000000}}"#,
        )
        .unwrap();
        let sub = parse_subscribe(&v).unwrap();
        assert_eq!(sub.plan_id, Some(7));
        assert_eq!(sub.plan_name, "AI 住宅原生 IP");
        assert_eq!(sub.total_bytes, 2000);
        assert_eq!(sub.used_bytes, 1200);
        assert_eq!(sub.next_reset_at, Some(1_800_000_000));
        assert_eq!(sub.expired_at, Some(1_900_000_000));
    }

    #[test]
    fn subscribe_falls_back_to_upload_plus_download_when_used_missing() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"status":"success","data":{"totalBytes":2000,"uploadBytes":10,"downloadBytes":20}}"#,
        )
        .unwrap();
        let sub = parse_subscribe(&v).unwrap();
        assert_eq!(sub.used_bytes, 30);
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

    #[test]
    fn today_used_reads_todays_daily_row_and_reports_its_date() {
        let store = Store::open_memory().unwrap();
        let now = crate::engine::now_ts();
        // 没有今天的明细：日期仍是今天，用量为 None（不是 0）
        let empty = today_used(&store, now);
        assert_eq!(empty.date, shanghai_date(now));
        assert_eq!(empty.used_bytes, None);
        let today = empty.date.clone();
        store
            .upsert_quota_daily(&[(today.clone(), 100, 250), ("2000-01-01".into(), 9, 9)], "panel", now);
        let used = today_used(&store, now);
        assert_eq!(used.date, today);
        assert_eq!(used.used_bytes, Some(350));
        // 真实的 0 字节记录返回 Some(0)
        store.upsert_quota_daily(&[(today.clone(), 0, 0)], "panel", now);
        assert_eq!(today_used(&store, now).used_bytes, Some(0));
        // 到了下一个北京时间自然日，昨天的记录不会被当成今天的用量
        let next_day = today_used(&store, now + 86400);
        assert_ne!(next_day.date, today);
        assert_eq!(next_day.used_bytes, None);
    }

    #[test]
    fn stored_cycle_start_parses_shanghai_midnight_and_checks_cycle_end() {
        let store = Store::open_memory().unwrap();
        store.set_kv(
            CYCLE_KEY,
            r#"{"plan_name":"测试套餐","total_bytes":10000,"start_date":"2026-12-01","end_date":"2027-01-04"}"#,
        );
        // 2026-12-01 00:00 北京时间 = 2026-11-30 16:00 UTC
        let end_day = parse_shanghai_date_ts("2027-01-04").unwrap();
        assert_eq!(stored_cycle_start_ts_for(&store, end_day + 3600), Some(1_796_054_400));
        // 重置时间不在 end_date 当天（周期已切换）时不再沿用旧起点
        assert_eq!(stored_cycle_start_ts_for(&store, end_day - 3600), None);
        assert_eq!(stored_cycle_start_ts_for(&store, end_day + 86400 + 3600), None);
        store.set_kv(CYCLE_KEY, r#"{"plan_name":"测试套餐","start_date":"bad","end_date":""}"#);
        assert_eq!(stored_cycle_start_ts_for(&store, end_day), None);
        assert_eq!(stored_cycle_start_ts_for(&Store::open_memory().unwrap(), end_day), None);
    }

    #[test]
    fn resolve_start_date_prefers_active_then_stored_then_previous_duration() {
        let rows: Vec<(String, i64, i64)> = vec![
            ("2026-11-20".into(), 1, 1),
            ("2026-12-01".into(), 2, 2),
            ("2026-12-10".into(), 3, 3),
        ];
        // 1. QuotaPilot 生效周期的 started_at 优先
        let store = Store::open_memory().unwrap();
        store.set_kv(
            CYCLE_KEY,
            r#"{"plan_name":"测试套餐","total_bytes":10000,"start_date":"2026-11-01","end_date":"2026-12-31"}"#,
        );
        let active_ts = parse_shanghai_date_ts("2026-12-01").unwrap();
        assert_eq!(
            resolve_start_date(&store, Some(active_ts), Some(active_ts + 86400), "2026-12-02", &rows),
            "2026-12-01"
        );

        // 2. 结束日期一致的已保存周期沿用其起始日期（重复同步不漂移）
        assert_eq!(
            resolve_start_date(&store, None, Some(active_ts), "2026-12-31", &rows),
            "2026-11-01"
        );

        // 3. 结束日期对不上的旧周期不沿用起点，按上一周期实际时长（60 天）推算新起点
        let new_end = parse_shanghai_date_ts("2027-01-31").unwrap() + 3600;
        assert_eq!(
            resolve_start_date(&store, None, Some(new_end), "2027-01-31", &rows),
            "2026-12-02"
        );

        // 4. 没有可用元数据时兜底取明细最早一天；空明细取结束日期
        let empty = Store::open_memory().unwrap();
        assert_eq!(
            resolve_start_date(&empty, None, Some(new_end), "2027-01-31", &rows),
            "2026-11-20"
        );
        assert_eq!(
            resolve_start_date(&empty, None, Some(new_end), "2027-01-31", &[]),
            "2027-01-31"
        );
        // 没有 end_ts 且元数据无效时也走兜底
        store.set_kv(CYCLE_KEY, r#"{"plan_name":"x","total_bytes":0,"start_date":"bad","end_date":"bad"}"#);
        assert_eq!(resolve_start_date(&store, None, None, "2027-01-31", &rows), "2026-11-20");
    }

    #[test]
    fn fallback_cycle_meta_rebuilds_dates_and_keeps_known_plan() {
        let rows: Vec<(String, i64, i64)> = vec![
            ("2026-12-01".into(), 1, 1),
            ("2026-12-02".into(), 2, 2),
        ];
        let prev = QuotaCycleMeta {
            plan_name: "旧套餐".into(),
            total_bytes: 500,
            start_date: "2026-11-01".into(),
            end_date: "2026-11-30".into(),
        };
        // 最近一条周期记录优先于旧元数据
        let meta = fallback_cycle_meta(Some(prev.clone()), Some(("新套餐".into(), 900)), &rows);
        assert_eq!(meta.plan_name, "新套餐");
        assert_eq!(meta.total_bytes, 900);
        assert_eq!(meta.start_date, "2026-12-01");
        assert_eq!(meta.end_date, "2026-12-02");
        // 没有周期记录时沿用旧元数据的套餐名与总量
        let meta = fallback_cycle_meta(Some(prev), None, &rows);
        assert_eq!(meta.plan_name, "旧套餐");
        assert_eq!(meta.total_bytes, 500);
        // 两者都没有时为空/0
        let meta = fallback_cycle_meta(None, None, &rows);
        assert!(meta.plan_name.is_empty());
        assert_eq!(meta.total_bytes, 0);
        assert_eq!(meta.start_date, "2026-12-01");
    }

    #[test]
    fn fetch_due_respects_interval_and_recovers_from_clock_rollback() {
        let store = Store::open_memory().unwrap();
        assert!(fetch_due(&store, 1000));
        store.set_kv(FETCH_AT_KEY, "1000");
        assert!(!fetch_due(&store, 1000 + FETCH_MIN_INTERVAL_SECS - 1));
        assert!(fetch_due(&store, 1000 + FETCH_MIN_INTERVAL_SECS));
        // 时钟回拨（now < last）时允许立即同步一次，写回 now 后恢复节流
        assert!(fetch_due(&store, 500));
        store.set_kv(FETCH_AT_KEY, "500");
        assert!(!fetch_due(&store, 501));
    }
}
