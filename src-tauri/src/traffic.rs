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

/// 当前采样数据来源：Clash 内核接口，或 Clash 不可用时的系统物理网卡兜底。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TrafficSource {
    #[default]
    None,
    Clash,
    Nic,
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
    /// 最近一次成功采样的来源；用于在 Clash / 网卡之间切换时重置基线，避免重复或负差
    pub source: TrafficSource,
    /// 网卡兜底的累计值基线与上次采样时间（与 Clash 的基线分开，互不干扰）
    last_nic_up: Option<i64>,
    last_nic_down: Option<i64>,
    last_nic_at: Option<i64>,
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
    /// 当前来源：clash（mihomo 接口）/ nic（系统网卡兜底）/ none
    pub source: TrafficSource,
    /// 来源为 nic 时保留 Clash 失败原因，便于界面说明为何回退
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

/// 读取系统物理网卡的累计（上行, 下行）字节，供 Clash 不可用时兜底。
///
/// 只统计 `HardwareInterface` 且 `OperStatus=Up` 的物理网卡，排除回环（24）与隧道（131），
/// 避免把 WSL / VMware / Hyper-V 虚拟网卡或 TUN 重复计入。免管理员，只读。
#[cfg(windows)]
fn read_nic_totals() -> Result<(i64, i64), String> {
    use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

    let mut ptr: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    let code = unsafe { GetIfTable2(&mut ptr) };
    if code.0 != 0 || ptr.is_null() {
        return Err(format!("读取系统网卡失败（GetIfTable2 错误码 {}）", code.0));
    }

    let mut up: u64 = 0;
    let mut down: u64 = 0;
    let mut count = 0usize;
    unsafe {
        let table = &*ptr;
        let rows = std::slice::from_raw_parts(table.Table.as_ptr(), table.NumEntries as usize);
        for row in rows {
            // InterfaceAndOperStatusFlags 位域：bit0 = HardwareInterface
            let hardware = row.InterfaceAndOperStatusFlags._bitfield & 0x01 != 0;
            if !hardware || row.OperStatus != IfOperStatusUp {
                continue;
            }
            if row.Type == 24 || row.Type == 131 {
                continue;
            }
            up = up.saturating_add(row.OutOctets);
            down = down.saturating_add(row.InOctets);
            count += 1;
        }
        FreeMibTable(ptr as *const core::ffi::c_void);
    }

    if count == 0 {
        return Err("没有处于连接状态的物理网卡".to_string());
    }
    Ok((
        up.min(i64::MAX as u64) as i64,
        down.min(i64::MAX as u64) as i64,
    ))
}

#[cfg(not(windows))]
fn read_nic_totals() -> Result<(i64, i64), String> {
    Err("系统网卡兜底仅支持 Windows".to_string())
}

/// 网卡累计值差分：首次采样、来源切换或累计值回退（重连/重启）时只重置基线，返回 0 增量。
/// 返回 (上行增量, 下行增量, 间隔秒数)。
fn nic_delta(
    prev: Option<(i64, i64, i64)>,
    cur_up: i64,
    cur_down: i64,
    now: i64,
    same_source: bool,
) -> (i64, i64, i64) {
    match prev {
        Some((pu, pd, pat)) if same_source && cur_up >= pu && cur_down >= pd => {
            (cur_up - pu, cur_down - pd, (now - pat).max(1))
        }
        _ => (0, 0, 1),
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

    /// 一次采样：优先读 Clash（/traffic 累计值 + /connections 域名归属）；
    /// Clash 不可用时回退读系统物理网卡总收发（只有总量，无域名归属）。
    pub async fn sample_traffic(&self) -> Result<(), String> {
        let settings = self.settings();
        if !settings.traffic_enabled {
            return Ok(());
        }
        let _guard = self.traffic_sample_lock.lock().await;
        let result = self.sample_traffic_inner(&settings).await;
        let mut rt = self.traffic.lock().unwrap();
        match result {
            Ok((source, notice)) => {
                let now = now_ts();
                let switched_to_nic = source == TrafficSource::Nic && rt.source != TrafficSource::Nic;
                rt.last_ok_at = Some(now);
                rt.source = source;
                // 回退到网卡时保留 Clash 失败原因，界面据此提示；切回 Clash 后清空
                rt.error = notice.clone();
                if switched_to_nic {
                    if let Some(e) = &notice {
                        crate::log::warning!("流量采样回退系统网卡：{e}");
                    }
                }
                Ok(())
            }
            Err(e) => {
                rt.source = TrafficSource::None;
                rt.error = Some(e.clone());
                rt.rate_up = 0;
                rt.rate_down = 0;
                Err(e)
            }
        }
    }

    async fn sample_traffic_inner(
        &self,
        settings: &Settings,
    ) -> Result<(TrafficSource, Option<String>), String> {
        match self.try_clash_sample(settings).await {
            Ok(()) => Ok((TrafficSource::Clash, None)),
            Err(clash_err) => match self.try_nic_sample(settings) {
                Ok(()) => Ok((TrafficSource::Nic, Some(clash_err))),
                Err(nic_err) => Err(format!("{clash_err}；系统网卡兜底失败：{nic_err}")),
            },
        }
    }

    /// Clash（mihomo external-controller）采样：/traffic 算区间总量，/connections 算域名增量。
    async fn try_clash_sample(&self, settings: &Settings) -> Result<(), String> {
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
        let switched = rt.source != TrafficSource::Clash;
        // 核心重启时 /traffic 累计值会回退；连接快照 id 也可能复用，必须一并作废
        let restarted = rt.last_up_total.zip(rt.last_down_total).is_some_and(|(pu, pd)| {
            traffic.up_total < pu || traffic.down_total < pd
        });
        if switched || restarted {
            rt.conns.clear();
        }
        let first = rt.last_up_total.is_none() || switched || restarted;
        // 累计值回退（核心重启）时跳过负差，仅重置基线
        let (delta_up, delta_down) = match (rt.last_up_total, rt.last_down_total) {
            (Some(pu), Some(pd)) if !first && traffic.up_total >= pu && traffic.down_total >= pd => {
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

    /// 系统物理网卡兜底采样：只有总收发，没有域名归属。
    fn try_nic_sample(&self, settings: &Settings) -> Result<(), String> {
        let (up_total, down_total) = read_nic_totals()?;
        let now = now_ts();
        let minute = now - now.rem_euclid(60);
        let mut rt = self.traffic.lock().unwrap();
        let same_source = rt.source == TrafficSource::Nic;
        let prev = match (rt.last_nic_up, rt.last_nic_down, rt.last_nic_at) {
            (Some(u), Some(d), Some(t)) => Some((u, d, t)),
            _ => None,
        };
        let (delta_up, delta_down, elapsed) =
            nic_delta(prev, up_total, down_total, now, same_source);
        rt.last_nic_up = Some(up_total);
        rt.last_nic_down = Some(down_total);
        rt.last_nic_at = Some(now);
        rt.rate_up = delta_up / elapsed;
        rt.rate_down = delta_down / elapsed;
        rt.last_poll_at = Some(now);
        let due_prune = rt
            .last_prune_at
            .map(|t| now - t >= PRUNE_INTERVAL_SECS)
            .unwrap_or(true);
        if due_prune {
            rt.last_prune_at = Some(now);
        }
        drop(rt);

        // 首次 / 切换来源时 nic_delta 已返回 0，这里不会把之前累计的字节算进来
        self.store.add_traffic_batch(minute, delta_up, delta_down, &[]);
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
        let (last_poll_at, last_ok_at, source, error, rate_up, rate_down) = {
            let rt = self.traffic.lock().unwrap();
            (rt.last_poll_at, rt.last_ok_at, rt.source, rt.error.clone(), rt.rate_up, rt.rate_down)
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
            source,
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

    #[test]
    fn nic_delta_first_sample_and_switch_reset_baseline() {
        // 首次采样（无基线）：只建立基线，不记流量
        assert_eq!(nic_delta(None, 1000, 2000, 100, false), (0, 0, 1));
        // 来源切换：即使有旧基线也返回 0，避免跨来源重复计算
        assert_eq!(nic_delta(Some((1000, 2000, 98)), 1500, 3000, 100, false), (0, 0, 1));
    }

    #[test]
    fn nic_delta_accumulates_and_handles_rollback() {
        // 同一来源正常递增：差值 + 实际间隔
        assert_eq!(nic_delta(Some((1000, 2000, 98)), 1500, 2600, 100, true), (500, 600, 2));
        // 累计值回退（网卡重置/重连）：跳过负差，只重置基线
        assert_eq!(nic_delta(Some((1000, 2000, 98)), 400, 900, 100, true), (0, 0, 1));
    }

    #[test]
    fn traffic_source_serializes_lowercase() {
        assert_eq!(serde_json::to_string(&TrafficSource::Clash).unwrap(), "\"clash\"");
        assert_eq!(serde_json::to_string(&TrafficSource::Nic).unwrap(), "\"nic\"");
        assert_eq!(serde_json::to_string(&TrafficSource::None).unwrap(), "\"none\"");
    }

    #[cfg(windows)]
    #[test]
    fn nic_totals_call_does_not_panic() {
        // 真实读取物理网卡累计字节；无活动网卡时返回 Err 也算正常
        if let Ok((up, down)) = read_nic_totals() {
            assert!(up >= 0 && down >= 0);
        }
    }
}
