//! 7897 代理端口流量：只读访问本机 Clash Verge（mihomo）的 external-controller。
//!
//! - `/traffic`：核心启动以来的累计上下行，两次采样差值即本区间总流量（短连接也算）。
//! - `/connections`：当前活动连接，按域名 / 规则 / 节点归属；两次采样差值累加到对应域名。
//!
//! 只读，绝不调用任何写接口（删连接、切节点、改配置）。external-controller 的 secret
//! 每次从 Clash Verge 本地配置读取，不落库、不打日志。

use crate::engine::{now_ts, AppState};
use crate::models::Settings;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const DEFAULT_APP_DIR: &str = "io.github.clash-verge-rev.clash-verge-rev";
const DEFAULT_CONTROLLER: &str = "127.0.0.1:9097";
const HTTP_TIMEOUT: Duration = Duration::from_secs(6);
/// 流量采样间隔（秒）：固定 2 秒，尽量在短连接关闭前记录到域名归属。
pub const TRAFFIC_POLL_SECS: u64 = 2;

#[derive(Clone, Debug, Default)]
pub struct ConnSnapshot {
    pub up: i64,
    pub down: i64,
}

/// 缓存的 external-controller 地址与 secret（仅内存，不落库、不打日志）。
#[derive(Clone)]
struct CachedController {
    base: String,
    secret: String,
    read_at: i64,
}

/// 采样器的运行时状态（不持久化）。
#[derive(Default)]
pub struct TrafficRuntime {
    pub last_up_total: Option<i64>,
    pub last_down_total: Option<i64>,
    pub conns: BTreeMap<String, ConnSnapshot>,
    pub last_poll_at: Option<i64>,
    pub last_ok_at: Option<i64>,
    pub error: Option<String>,
    pub rate_up: i64,
    pub rate_down: i64,
    /// 缓存的 controller / secret，避免每 2 秒重读并解析 Clash 配置
    controller: Option<CachedController>,
    /// 上次清理历史表的时间（每小时一次即可，不必每次采样都 DELETE）
    last_prune_at: Option<i64>,
}

/// controller / secret 缓存时长（秒）；请求失败时立即失效，下次采样重读配置。
const CONTROLLER_CACHE_SECS: i64 = 300;
/// 历史表清理间隔（秒）。
const PRUNE_INTERVAL_SECS: i64 = 3600;

#[derive(Serialize)]
pub struct TrafficPoint {
    pub ts: i64,
    pub up: i64,
    pub down: i64,
}

#[derive(Serialize)]
pub struct TrafficHost {
    pub host: String,
    pub up: i64,
    pub down: i64,
}

#[derive(Serialize)]
pub struct TrafficOverview {
    pub enabled: bool,
    pub now: i64,
    pub last_poll_at: Option<i64>,
    pub last_ok_at: Option<i64>,
    pub error: Option<String>,
    pub today_up: i64,
    pub today_down: i64,
    pub week_up: i64,
    pub week_down: i64,
    /// 今日 / 近 7 天中已归属到具体域名的字节数（短连接可能未归属）
    pub attributed_today_up: i64,
    pub attributed_today_down: i64,
    pub attributed_week_up: i64,
    pub attributed_week_down: i64,
    /// 实际采样间隔（秒），界面据此显示刷新节奏
    pub poll_seconds: u32,
    pub rate_up: i64,
    pub rate_down: i64,
    /// 近 24 小时每分钟总量
    pub minutes: Vec<TrafficPoint>,
    pub hosts_today: Vec<TrafficHost>,
    pub hosts_week: Vec<TrafficHost>,
}

#[derive(Deserialize, Default)]
struct TrafficPayload {
    #[serde(default)]
    up: i64,
    #[serde(default)]
    down: i64,
    #[serde(default, rename = "upTotal")]
    up_total: i64,
    #[serde(default, rename = "downTotal")]
    down_total: i64,
}

#[derive(Deserialize, Default)]
struct ConnectionsPayload {
    #[serde(default)]
    connections: Vec<ConnRaw>,
}

#[derive(Deserialize, Default)]
struct ConnRaw {
    #[serde(default)]
    id: String,
    #[serde(default)]
    upload: i64,
    #[serde(default)]
    download: i64,
    #[serde(default)]
    metadata: ConnMeta,
}

#[derive(Deserialize, Default)]
struct ConnMeta {
    #[serde(default)]
    host: String,
    #[serde(default, rename = "destinationIP")]
    destination_ip: String,
}

#[derive(Deserialize, Default)]
struct ClashConfig {
    #[serde(default, rename = "external-controller")]
    controller: Option<String>,
    #[serde(default)]
    secret: Option<String>,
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

/// 从 Clash Verge 配置读取 external-controller 与 secret（不落库、不打印）。
fn read_controller(settings: &Settings) -> Result<(String, String), String> {
    let dir = config_dir(settings).ok_or("未找到 APPDATA，无法定位 Clash Verge 配置")?;
    let mut controller: Option<String> = None;
    let mut secret: Option<String> = None;
    for file in ["config.yaml", "clash-verge.yaml"] {
        let path = dir.join(file);
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(cfg) = serde_yaml_ng::from_str::<ClashConfig>(&text) else { continue };
        if controller.is_none() {
            controller = cfg.controller.filter(|c| !c.trim().is_empty());
        }
        if secret.is_none() {
            secret = cfg.secret.filter(|s| !s.trim().is_empty());
        }
        // config.yaml 通常已包含两项，避免每次都去解析 400KB+ 的 clash-verge.yaml
        if controller.is_some() && secret.is_some() {
            break;
        }
    }
    let mut controller = controller.unwrap_or_else(|| DEFAULT_CONTROLLER.to_string());
    if !controller.starts_with("http") {
        controller = format!("http://{controller}");
    }
    let secret = secret.ok_or("未在 Clash Verge 配置中找到 external-controller 的 secret")?;
    Ok((controller, secret))
}

async fn get_json<T: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    base: &str,
    path: &str,
    secret: &str,
) -> Result<T, String> {
    let url = format!("{base}{path}");
    let resp = client
        .get(&url)
        .bearer_auth(secret)
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("请求 mihomo {path} 失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("mihomo {path} 返回 HTTP {}", resp.status()));
    }
    resp.json::<T>().await.map_err(|e| format!("解析 mihomo {path} 响应失败：{e}"))
}

/// `/traffic` 是每行一条 JSON 的流式接口（chunked，永不结束），只读第一行后断开。
async fn get_traffic_sample(
    client: &reqwest::Client,
    base: &str,
    secret: &str,
) -> Result<TrafficPayload, String> {
    let url = format!("{base}/traffic");
    let mut resp = client
        .get(&url)
        .bearer_auth(secret)
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("请求 mihomo /traffic 失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("mihomo /traffic 返回 HTTP {}", resp.status()));
    }
    let mut buf: Vec<u8> = Vec::with_capacity(256);
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                buf.extend_from_slice(&chunk);
                if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                    buf.truncate(pos);
                    break;
                }
                if buf.len() > 64 * 1024 {
                    return Err("mihomo /traffic 单行响应过长".to_string());
                }
            }
            Ok(None) => {
                if buf.is_empty() {
                    return Err("mihomo /traffic 未返回数据".to_string());
                }
                break;
            }
            Err(e) => return Err(format!("读取 mihomo /traffic 失败：{e}")),
        }
    }
    serde_json::from_slice::<TrafficPayload>(&buf)
        .map_err(|e| format!("解析 mihomo /traffic 响应失败：{e}"))
}

/// 本机时区的当天零点（秒）。取不到本地时区时退回 UTC 当天零点。
/// 注：机场面板每日明细固定按北京时间（UTC+8）统计日（见 `quota_history::shanghai_date`），
/// 本机不在 UTC+8 时两者的「今日」边界会相差几个小时。
fn local_day_start(now: i64) -> i64 {
    use time::{Date, OffsetDateTime, UtcOffset};
    let offset = UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC);
    let local = match OffsetDateTime::from_unix_timestamp(now) {
        Ok(t) => t.to_offset(offset),
        Err(_) => return now - now.rem_euclid(86400),
    };
    let d: Date = local.date();
    match d.with_hms(0, 0, 0) {
        Ok(pdt) => pdt.assume_offset(offset).unix_timestamp(),
        Err(_) => now - now.rem_euclid(86400),
    }
}

impl AppState {
    /// 取 external-controller 地址与 secret：优先用内存缓存，过期或失败后重读 Clash 配置。
    fn controller(&self, settings: &Settings) -> Result<(String, String), String> {
        let now = now_ts();
        {
            let rt = self.traffic.lock().unwrap();
            if let Some(c) = &rt.controller {
                if now - c.read_at < CONTROLLER_CACHE_SECS {
                    return Ok((c.base.clone(), c.secret.clone()));
                }
            }
        }
        let (base, secret) = read_controller(settings)?;
        let mut rt = self.traffic.lock().unwrap();
        rt.controller = Some(CachedController {
            base: base.clone(),
            secret: secret.clone(),
            read_at: now,
        });
        Ok((base, secret))
    }

    fn invalidate_controller(&self) {
        self.traffic.lock().unwrap().controller = None;
    }

    /// 一次采样：先取 /traffic 累计值算区间总量，再取 /connections 算各域名增量。
    pub async fn sample_traffic(&self) -> Result<(), String> {
        let settings = self.settings();
        if !settings.traffic_enabled {
            return Ok(());
        }
        let result = self.sample_traffic_inner(&settings).await;
        let mut rt = self.traffic.lock().unwrap();
        match &result {
            Ok(()) => {
                let now = now_ts();
                rt.last_ok_at = Some(now);
                rt.error = None;
            }
            Err(e) => rt.error = Some(e.clone()),
        }
        result
    }

    async fn sample_traffic_inner(&self, settings: &Settings) -> Result<(), String> {
        let (base, secret) = self.controller(settings)?;
        let fetched = async {
            let traffic: TrafficPayload = get_traffic_sample(&self.local, &base, &secret).await?;
            let conns: ConnectionsPayload = get_json(&self.local, &base, "/connections", &secret).await?;
            Ok::<_, String>((traffic, conns))
        }
        .await;
        let (traffic, conns) = match fetched {
            Ok(v) => v,
            Err(e) => {
                // 可能是 secret / 端口变了：清掉缓存，下次采样重读配置
                self.invalidate_controller();
                return Err(e);
            }
        };
        let now = now_ts();
        let minute = now - now.rem_euclid(60);

        let mut rt = self.traffic.lock().unwrap();
        let first = rt.last_up_total.is_none();
        // 累计值回退（核心重启）时跳过负差，仅重置基线
        let (delta_up, delta_down) = match (rt.last_up_total, rt.last_down_total) {
            (Some(pu), Some(pd)) if traffic.up_total >= pu && traffic.down_total >= pd => {
                (traffic.up_total - pu, traffic.down_total - pd)
            }
            _ => (0, 0),
        };
        rt.last_up_total = Some(traffic.up_total);
        rt.last_down_total = Some(traffic.down_total);
        rt.rate_up = traffic.up;
        rt.rate_down = traffic.down;
        rt.last_poll_at = Some(now);

        let mut new_map: BTreeMap<String, ConnSnapshot> = BTreeMap::new();
        let mut host_deltas: BTreeMap<String, (i64, i64)> = BTreeMap::new();
        for c in conns.connections {
            let host = if !c.metadata.host.is_empty() {
                c.metadata.host.clone()
            } else if !c.metadata.destination_ip.is_empty() {
                c.metadata.destination_ip.clone()
            } else {
                "unknown".to_string()
            };
            let (prev_up, prev_down) = rt
                .conns
                .get(&c.id)
                .map(|p| (p.up, p.down))
                .unwrap_or((0, 0));
            let du = (c.upload - prev_up).max(0);
            let dd = (c.download - prev_down).max(0);
            if !first && (du > 0 || dd > 0) {
                let e = host_deltas.entry(host.clone()).or_default();
                e.0 += du;
                e.1 += dd;
            }
            new_map.insert(c.id, ConnSnapshot { up: c.upload, down: c.download });
        }
        rt.conns = new_map;
        let due_prune = rt
            .last_prune_at
            .map(|t| now - t >= PRUNE_INTERVAL_SECS)
            .unwrap_or(true);
        if due_prune {
            rt.last_prune_at = Some(now);
        }
        drop(rt);

        let hosts: Vec<(String, i64, i64)> =
            host_deltas.into_iter().map(|(h, (u, d))| (h, u, d)).collect();
        let (up, down) = if first { (0, 0) } else { (delta_up, delta_down) };
        self.store.add_traffic_batch(minute, up, down, &hosts);
        if due_prune {
            let retain_days = settings.traffic_retention_days.max(1) as i64;
            self.store.prune_traffic(now - retain_days * 86400 - 60);
        }
        Ok(())
    }

    pub fn traffic_overview(&self) -> TrafficOverview {
        let now = now_ts();
        let settings = self.settings();
        // 只在锁内拷贝运行时字段，DB 聚合放到锁外，避免和 2 秒采样抢锁
        let (last_poll_at, last_ok_at, error, rate_up, rate_down) = {
            let rt = self.traffic.lock().unwrap();
            (rt.last_poll_at, rt.last_ok_at, rt.error.clone(), rt.rate_up, rt.rate_down)
        };
        let day_start = local_day_start(now);
        let week_start = now - 7 * 86400;
        let (today_up, today_down) = self.store.traffic_sums(day_start);
        let (week_up, week_down) = self.store.traffic_sums(week_start);
        let (attributed_today_up, attributed_today_down) = self.store.traffic_host_totals(day_start);
        let (attributed_week_up, attributed_week_down) = self.store.traffic_host_totals(week_start);
        let minutes = self
            .store
            .traffic_minutes(now - 24 * 3600)
            .into_iter()
            .map(|(ts, up, down)| TrafficPoint { ts, up, down })
            .collect();
        let hosts_today = self
            .store
            .traffic_host_sums(day_start, 12)
            .into_iter()
            .map(|(host, up, down)| TrafficHost { host, up, down })
            .collect();
        let hosts_week = self
            .store
            .traffic_host_sums(week_start, 12)
            .into_iter()
            .map(|(host, up, down)| TrafficHost { host, up, down })
            .collect();
        TrafficOverview {
            enabled: settings.traffic_enabled,
            now,
            last_poll_at,
            last_ok_at,
            error,
            today_up,
            today_down,
            week_up,
            week_down,
            attributed_today_up,
            attributed_today_down,
            attributed_week_up,
            attributed_week_down,
            poll_seconds: TRAFFIC_POLL_SECS as u32,
            rate_up,
            rate_down,
            minutes,
            hosts_today,
            hosts_week,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_traffic_payload() {
        let p: TrafficPayload =
            serde_json::from_str(r#"{"up":39,"down":39,"upTotal":126822177,"downTotal":1173274932}"#).unwrap();
        assert_eq!(p.up_total, 126822177);
        assert_eq!(p.down_total, 1173274932);
        assert_eq!(p.up, 39);
    }

    #[test]
    fn parses_connections_payload() {
        let p: ConnectionsPayload = serde_json::from_str(
            r#"{"connections":[{"id":"abc","upload":10,"download":20,"rule":"DomainSuffix:anthropic.com","chains":["US"],"metadata":{"host":"api.anthropic.com","network":"tcp","destinationIP":"1.2.3.4"}}]}"#,
        )
        .unwrap();
        assert_eq!(p.connections.len(), 1);
        assert_eq!(p.connections[0].metadata.host, "api.anthropic.com");
        assert_eq!(p.connections[0].upload, 10);
        assert_eq!(p.connections[0].download, 20);
    }
}
