use crate::events::{self, NewEvent};
use crate::intelligence::{self, tokenusage, SourceResult};
use crate::models::*;
use crate::planner::{self, DayBudget, Pace, PlanEval, RatioEstimate, SamplePoint};
use crate::providers;
use crate::storage::{SampleRow, Store};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

pub fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn source_label(source: &str) -> &'static str {
    match source {
        "codex-app-server" => "真实采集 · Codex App Server",
        "agy-cli" => "真实采集 · agy usage --json",
        "clash-panel" => "真实采集 · 机场面板 API",
        "clash-profile" => "真实采集 · Clash Verge 订阅",
        "manual" => "手动输入",
        "mock" => "模拟数据",
        _ => "未知来源",
    }
}

/// 某平台连续采集失败后的退避状态。
#[derive(Clone, Debug, Default)]
pub struct Backoff {
    /// 连续失败次数（成功、关闭或未配置时清零）
    pub streak: u32,
    /// 下次允许自动采集的时间；手动刷新与保存设置触发的采集不受此限制
    pub retry_at: i64,
}

#[derive(Clone, Debug, Default)]
pub struct RuntimeState {
    pub providers: BTreeMap<String, ProviderRuntime>,
    pub intel_last_poll_at: Option<i64>,
    pub intel_last_success_at: Option<i64>,
    pub intel_error: Option<String>,
    pub last_provider_cycle_at: Option<i64>,
    pub last_intel_cycle_at: Option<i64>,
    pub recheck_at: Option<i64>,
    pub backoff: BTreeMap<String, Backoff>,
    /// 保存设置后请求调度器立即执行一轮（由 run_*_cycle_if_due 消费，见 commands::save_settings）
    pub force_provider_cycle: bool,
    pub force_intel_cycle: bool,
    /// 最近一次数据库完整性检查未通过时的问题描述；None 表示通过或尚未检查
    pub db_integrity_error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Notice {
    pub title: String,
    pub body: String,
    pub kind: String,
}

pub struct AppState {
    pub store: Store,
    pub client: reqwest::Client,
    /// 访问本机服务（mihomo external-controller）专用：禁用系统代理，
    /// 避免发往 127.0.0.1 的请求又被 7897 代理绕回自身。
    pub local: reqwest::Client,
    /// 7897 流量采样器的运行时状态（不持久化）。
    pub traffic: Mutex<crate::traffic::TrafficRuntime>,
    settings: RwLock<Settings>,
    pub runtime: Mutex<RuntimeState>,
    pub cycle_lock: tokio::sync::Mutex<()>,
    /// 流量采样互斥：调度器与手动刷新可能同时触发，避免重复计算 /traffic 差值
    pub traffic_sample_lock: tokio::sync::Mutex<()>,
    /// 启动时 settings 是否成功从数据库读出：读库失败时为 false，此时不能用默认值覆盖库里的设置
    pub settings_readable: bool,
    pub wake: tokio::sync::Notify,
}

impl AppState {
    pub fn new(store: Store) -> Arc<Self> {
        // 旧版本用单个 intel_first_sync_done 标记整体首次同步（仅当两个平台都成功时写入）；
        // 迁移为按平台标记，避免迁移后被再次当作首次同步而漏掉新情报提醒。
        if store.get_kv("intel_first_sync_done").is_some() {
            for platform in [PLATFORM_CODEX, PLATFORM_AGY] {
                store.set_kv(&first_sync_key(platform), "1");
            }
            store.delete_kv("intel_first_sync_done");
        }
        let (mut settings, settings_readable): (Settings, bool) =
            match store.get_kv_checked("settings") {
                Err(e) => {
                    crate::log::warning!("读取设置失败，暂用默认值且不覆盖库内设置：{e}");
                    (Settings::default(), false)
                }
                Ok(Some(raw)) => match serde_json::from_str::<Settings>(&raw) {
                    // 字段缺失由 serde(default) 兜底；走到这里说明 JSON 本身无法解析，只能回退默认值
                    Ok(s) => (s, true),
                    Err(e) => {
                        crate::log::warning!("设置解析失败，已回退默认值：{e}");
                        (Settings::default(), true)
                    }
                },
                Ok(None) => (Settings::default(), true),
            };
        // 与保存时共用同一套校验：旧版本的 system 主题在此迁移为浅色，手改过的非法值也不会进入运行时
        sanitize_settings(&mut settings);
        let client = reqwest::Client::builder()
            .user_agent(tokenusage::USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let local = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Arc::new(Self {
            store,
            client,
            local,
            traffic: Mutex::new(crate::traffic::TrafficRuntime::default()),
            settings: RwLock::new(settings),
            runtime: Mutex::new(RuntimeState::default()),
            cycle_lock: tokio::sync::Mutex::new(()),
            traffic_sample_lock: tokio::sync::Mutex::new(()),
            settings_readable,
            wake: tokio::sync::Notify::new(),
        })
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    pub fn plan_for(&self, settings: &Settings, pool_id: &str) -> PlanConfig {
        settings.plans.get(pool_id).cloned().unwrap_or_else(planner::default_plan)
    }

    /// 在写锁内读取当前设置并就地修改：保证「读-改-写」原子，
    /// 仅切换主题与保存整份设置并发时不会互相覆盖。修改后会统一规范化并在锁内持久化，
    /// 避免并发保存时旧快照在锁外后写覆盖新值。
    pub fn patch_settings(&self, patch: impl FnOnce(&mut Settings)) -> Settings {
        let mut guard = self.settings.write().unwrap();
        patch(&mut guard);
        sanitize_settings(&mut guard);
        if self.settings_readable {
            if let Ok(js) = serde_json::to_string(&*guard) {
                self.store.set_kv("settings", &js);
            }
        }
        guard.clone()
    }

    /// 记录最近一次数据库完整性检查的结论。
    /// 返回界面可见的状态是否变化（新发现问题、问题消失或描述改变），调用方据此决定是否提示。
    pub fn set_db_integrity(&self, verdict: Result<(), String>) -> bool {
        let mut rt = self.runtime.lock().unwrap();
        let err = verdict.err();
        let changed = rt.db_integrity_error != err;
        rt.db_integrity_error = err;
        changed
    }

    /// 手动刷新：用户主动触发，不受失败退避限制。
    /// 依次执行额度采集与情报采集（与调度周期共用同一把锁）。
    /// 返回 (异常通知, 新情报)，由调用方统一派发通知。
    pub async fn refresh_now(&self) -> (Vec<Notice>, Vec<IntelItem>) {
        let _guard = self.cycle_lock.lock().await;
        let notices = self.run_provider_cycle_inner(true).await;
        let new_items = self.run_intel_cycle_inner().await;
        // 手动刷新顺带采一次流量（失败不影响额度/情报结果）
        let _ = self.sample_traffic().await;
        (notices, new_items)
    }

    #[cfg(test)]
    pub async fn run_provider_cycle(&self) -> Vec<Notice> {
        let _guard = self.cycle_lock.lock().await;
        self.run_provider_cycle_inner(true).await
    }

    /// 从托盘 / 单实例唤起窗口时的刷新：不受采集间隔限制，但遵守失败退避，
    /// 避免持续失败的平台（如未安装的 agy）每次唤起都被强制重试并阻塞窗口。
    pub async fn refresh_provider_on_show(&self) -> Option<Vec<Notice>> {
        let _guard = self.cycle_lock.lock().await;
        let due = {
            let rt = self.runtime.lock().unwrap();
            rt.last_provider_cycle_at.map(|t| now_ts() - t >= 15).unwrap_or(true)
        };
        if !due {
            return None;
        }
        Some(self.run_provider_cycle_inner(false).await)
    }

    /// 仅当额度采集到期（或有待确认的二次采样、或保存设置后请求立即采集）时才执行。
    /// 拿到锁后重新检查到期时间，避免与手动刷新重复执行。
    pub async fn run_provider_cycle_if_due(&self) -> Option<Vec<Notice>> {
        let _guard = self.cycle_lock.lock().await;
        let now = now_ts();
        let settings = self.settings();
        // 读取与清零强制标记在同一把锁内完成，避免与 save_settings 并发时丢掉新的强制采集请求
        let (last, recheck, forced, retry_due) = {
            let mut rt = self.runtime.lock().unwrap();
            let forced = rt.force_provider_cycle;
            if forced {
                rt.force_provider_cycle = false;
            }
            let retry_due = rt.backoff.values().any(|b| now >= b.retry_at);
            (rt.last_provider_cycle_at, rt.recheck_at, forced, retry_due)
        };
        let due = forced
            || retry_due
            || last
                .map(|t| now - t >= settings.refresh_provider_minutes as i64 * 60)
                .unwrap_or(true)
            || recheck.map(|t| now >= t).unwrap_or(false);
        if !due {
            return None;
        }
        // 强制标记只消费一次：本轮即是对保存设置的响应，且按“保存设置触发的采集不受退避限制”执行
        Some(self.run_provider_cycle_inner(forced).await)
    }

    /// `force=false` 为调度器的自动周期：处于失败退避期的平台跳过采集。
    async fn run_provider_cycle_inner(&self, force: bool) -> Vec<Notice> {
        let now = now_ts();
        let settings = self.settings();
        let prev_snaps = self.store.load_pool_snapshots();
        let mut notices: Vec<Notice> = Vec::new();
        let mut needs_recheck = false;

        let retry_at = |platform: &str| -> Option<i64> {
            if force {
                return None;
            }
            self.runtime
                .lock()
                .unwrap()
                .backoff
                .get(platform)
                .filter(|b| now < b.retry_at)
                .map(|b| b.retry_at)
        };
        let codex_retry = retry_at(PLATFORM_CODEX);
        let agy_retry = retry_at(PLATFORM_AGY);
        let clash_retry = retry_at(PLATFORM_CLASH);

        // Codex（最长 25s）、AGY（最长 45s）与机场额度（直连面板，失败回退本地文件）并行采集
        let (codex_res, agy_res, clash_res) = tokio::join!(
            collect_unless(codex_retry, providers::collect_codex(settings.codex_enabled)),
            collect_unless(agy_retry, providers::collect_agy(&settings, now)),
            collect_unless(clash_retry, providers::collect_clash(&settings, &self.store, now))
        );

        // 本轮采集成功但落库失败的（平台, 错误）：运行时统一标记为失败，前端不再显示 ok
        let mut save_failures: Vec<(String, String)> = Vec::new();
        for (platform, retry_at, res) in [
            (PLATFORM_CODEX, codex_retry, codex_res),
            (PLATFORM_AGY, agy_retry, agy_res),
            (PLATFORM_CLASH, clash_retry, clash_res),
        ] {
            let Some(mut res) = res else {
                // 退避中：沿用上次的失败状态与错误信息，只更新下次自动重试时间
                let mut rt = self.runtime.lock().unwrap();
                if let Some(entry) = rt.providers.get_mut(platform) {
                    entry.next_retry_at = retry_at;
                }
                continue;
            };
            let platform = res.platform.clone();
            let prev_rt = self.runtime.lock().unwrap().providers.get(&platform).cloned();
            let success_state = res.state == "ok" || res.state == "unconfigured";

            if res.state == "disabled" || res.state == "unconfigured" {
                // 关闭/未配置时只清理缓存快照与待确认状态；保留采样历史，
                // 避免用户临时关闭平台或切换来源后丢失历史曲线与速度估算（采样按 pool_id 隔离）。
                self.store.delete_pool_state(&platform, None);
                self.store.delete_kv_prefix(&format!("pending:{platform}:"));
                self.store.delete_kv_prefix(&format!("missing:{platform}:"));
            }
            if success_state && !res.snapshots.is_empty() {
                let ids: Vec<String> = res.snapshots.iter().map(|s| s.pool_id.clone()).collect();
                track_missing_pools(&self.store, &platform, &ids);
                for snap in &mut res.snapshots {
                    let prev_snap = prev_snaps
                        .iter()
                        .find(|p| p.platform == snap.platform && p.pool_id == snap.pool_id);
                    if snap.source == "manual" {
                        // 手动数据不会自动更新：内容未变时沿用上次采集时间，避免界面显示“刚刚采集”。
                        if let Some(prev) = prev_snap.filter(|p| p.source == "manual") {
                            if same_window_values(&prev.windows, &snap.windows) {
                                snap.captured_at = prev.captured_at;
                            }
                        }
                    }
                    let prev_hint = prev_snap.and_then(|p| p.account_hint.clone());
                    let analysis = events::analyze_snapshot(&self.store, snap, prev_hint.as_deref(), now);
                    if let Err(e) = self.store.save_pool_snapshot(snap) {
                        // 采集成功但落库失败：不能让运行时保持 ok 静默继续，记录后统一标记失败
                        save_failures.push((platform.clone(), e));
                    }
                    for ev in analysis.events {
                        // 外部额度突变：先更新计划重锚点，再记事件与通知。
                        if let Some(kind) = ev.window_kind.as_deref() {
                            match ev.kind.as_str() {
                                "normal_reset" => {
                                    clear_plan_anchor(&self.store, &snap.platform, &snap.pool_id, kind);
                                }
                                "early_reset" | "partial_recovery" | "reset_time_changed" | "quota_rule_change" | "quota_drop" => {
                                    if let Some(w) = snap.windows.iter().find(|w| w.kind == kind) {
                                        if let Some(r) = w.resets_at {
                                            let anchor = planner::PlanAnchor {
                                                at: now,
                                                remaining: w.remaining_percent.clamp(0.0, 100.0),
                                                deadline: r,
                                                cycle_resets_at: r,
                                                reason: ev.kind.clone(),
                                            };
                                            save_plan_anchor(&self.store, &snap.platform, &snap.pool_id, kind, &anchor);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        // 临时加速只服务于“重置前把额度用掉”的场景：确认真实重置后自动关闭，
                        // 避免布尔开关永久生效、继续加速新周期。
                        if matches!(ev.kind.as_str(), "normal_reset" | "early_reset") {
                            let pool_id = snap.pool_id.clone();
                            self.patch_settings(|s| {
                                if let Some(p) = s.plans.get_mut(&pool_id) {
                                    p.temp_boost = false;
                                }
                            });
                        }
                        self.record_event(&ev);
                        if ev.notify {
                            let win_label = ev
                                .window_kind
                                .as_ref()
                                .and_then(|k| snap.windows.iter().find(|w| &w.kind == k))
                                .map(|w| w.label.clone());
                            let (title, body, kind) = if ev.kind == "normal_reset" {
                                let label = win_label.unwrap_or_else(|| "额度".into());
                                (
                                    format!("QuotaRadar · {} · {}已重置", snap.pool_label, label),
                                    ev.detail.clone(),
                                    "reset",
                                )
                            } else {
                                let body = match win_label {
                                    Some(l) => format!("{l}：{}", ev.detail),
                                    None => ev.detail.clone(),
                                };
                                (format!("QuotaRadar · {} · {}", snap.pool_label, ev.title), body, "anomaly")
                            };
                            notices.push(Notice { title, body, kind: kind.into() });
                        }
                    }
                    // 清理已过期或已不适用于当前窗口的锚点；重置卡被兑换 / 替换 / 过期后
                    // 自动恢复普通截止时间，避免继续按旧卡规划。
                    for w in &snap.windows {
                        let Some(r) = w.resets_at else { continue };
                        let Some(a) = load_plan_anchor(&self.store, &snap.platform, &snap.pool_id, &w.kind) else { continue };
                        let card_stale = a.reason == "reset_card"
                            && !earliest_card_deadline(snap, r, now)
                                .map(|e| (e - a.deadline).abs() <= 120)
                                .unwrap_or(false);
                        if !planner::anchor_is_active(&a, r, now) || card_stale {
                            clear_plan_anchor(&self.store, &snap.platform, &snap.pool_id, &w.kind);
                        }
                    }
                    if analysis.needs_recheck {
                        needs_recheck = true;
                    }
                }
            }

            // 失败退避：连续失败次数 +1 并顺延下次自动采集时间；成功 / 关闭 / 未配置则清零
            let next_retry_at = if res.state == "error" {
                let mut rt = self.runtime.lock().unwrap();
                let b = rt.backoff.entry(platform.clone()).or_default();
                b.streak += 1;
                let transient = res
                    .message
                    .as_deref()
                    .map(providers::is_transient_network_error)
                    .unwrap_or(false);
                b.retry_at = now + retry_delay_secs(b.streak, settings.refresh_provider_minutes, transient);
                let (streak, retry_at) = (b.streak, b.retry_at);
                drop(rt);
                crate::log::warning!(
                    "{platform} 采集失败（连续第 {streak} 次，{} 起自动重试）：{}",
                    crate::local_time::fmt_local_minute(retry_at),
                    res.message.as_deref().unwrap_or("未知原因")
                );
                Some(retry_at)
            } else {
                self.runtime.lock().unwrap().backoff.remove(&platform);
                None
            };

            let rt = ProviderRuntime {
                platform: platform.clone(),
                state: res.state.clone(),
                message: res.message.clone(),
                last_attempt_at: Some(now),
                last_success_at: if res.state == "ok" {
                    Some(now)
                } else {
                    prev_rt.as_ref().and_then(|p| p.last_success_at)
                },
                next_retry_at,
            };
            self.runtime.lock().unwrap().providers.insert(platform.clone(), rt);
            // 采集成功但落库失败的平台：运行时标记为失败，前端按「上一次成功的数据」展示并提示原因
            for (failed, msg) in &save_failures {
                if *failed == platform {
                    if let Some(entry) = self.runtime.lock().unwrap().providers.get_mut(failed) {
                        entry.state = "error".into();
                        entry.message = Some(format!("采集成功，但写入本地数据库失败：{msg}"));
                    }
                }
            }
        }

        {
            let mut rt = self.runtime.lock().unwrap();
            rt.last_provider_cycle_at = Some(now);
            rt.recheck_at = if needs_recheck { Some(now + 15) } else { None };
        }
        // 清理 60 天前的采样与一年前的事件记录
        self.store.prune_samples(now - 60 * 86400);
        self.store.prune_events(now - 365 * 86400);
        notices
    }

    fn record_event(&self, ev: &NewEvent) {
        self.store.add_event(
            &ev.platform,
            &ev.pool_id,
            &ev.kind,
            ev.window_kind.as_deref(),
            now_ts(),
            &ev.title,
            &ev.detail,
            "",
        );
    }

    /// 仅当情报检查到期（或保存设置后请求立即检查）时才执行；拿到锁后重新检查，避免重复请求数据源。
    pub async fn run_intel_cycle_if_due(&self) -> Option<Vec<IntelItem>> {
        let _guard = self.cycle_lock.lock().await;
        let now = now_ts();
        let settings = self.settings();
        let (last, forced) = {
            let mut rt = self.runtime.lock().unwrap();
            let forced = rt.force_intel_cycle;
            if forced {
                rt.force_intel_cycle = false;
            }
            (rt.last_intel_cycle_at, forced)
        };
        let due = forced
            || last
                .map(|t| now - t >= settings.refresh_intel_minutes as i64 * 60)
                .unwrap_or(true);
        if !due {
            return None;
        }
        // 强制标记只消费一次：本轮即是对保存设置的响应
        Some(self.run_intel_cycle_inner().await)
    }

    async fn run_intel_cycle_inner(&self) -> Vec<IntelItem> {
        let now = now_ts();
        let settings = self.settings();
        if !settings.tokenusage_enabled {
            let mut rt = self.runtime.lock().unwrap();
            rt.last_intel_cycle_at = Some(now);
            // 用户在设置中主动关闭情报源不是错误，不应显示为红色失败状态
            rt.intel_error = None;
            return vec![];
        }
        let results = intelligence::fetch_all(&self.client, true, now).await;
        let (new_items, errors) = ingest_intel(&self.store, results);
        let mut rt = self.runtime.lock().unwrap();
        rt.last_intel_cycle_at = Some(now);
        rt.intel_last_poll_at = Some(now);
        if errors.is_empty() {
            rt.intel_last_success_at = Some(now);
            rt.intel_error = None;
        } else {
            rt.intel_error = Some(errors.join("；"));
        }
        new_items
    }
}

fn first_sync_key(platform: &str) -> String {
    format!("intel_first_sync_done:{platform}")
}

/// 连续采集失败后的退避时长：首次失败按常规间隔重试，之后每次翻倍（2 / 4 / 8 倍采集间隔）。
/// 上限取 30 分钟与一个采集间隔中的较大者：短间隔时避免 CLI 持续挂起或未安装时频繁拉起子进程；
/// 长间隔（> 30 分钟）时退避不超过一个正常采集间隔，保证每个调度周期都会重试。
/// 由于退避从失败时刻起算且不超过一个间隔，调度器按 `last_provider_cycle_at + interval` 唤醒时
/// 必然已过 `retry_at`，无需单独为退避设置唤醒点。
pub fn backoff_secs(streak: u32, interval_minutes: u32) -> i64 {
    const CAP_SECS: i64 = 30 * 60;
    let base = (interval_minutes as i64 * 60).max(1);
    let factor = 1i64 << streak.saturating_sub(1).min(3);
    (base * factor).min(CAP_SECS.max(base))
}

/// 网络/本机代理未就绪（如刚开机、代理尚未启动）时的快速重试间隔与次数上限。
/// 前几次失败每 30 秒重试一次，代理起来后能很快恢复；仍持续失败则回到正常退避。
const TRANSIENT_RETRY_SECS: i64 = 30;
const TRANSIENT_RETRY_MAX_STREAK: u32 = 8;

/// 本次失败的退避时长：瞬时网络错误在前期使用较短的固定间隔，其余沿用指数退避。
pub fn retry_delay_secs(streak: u32, interval_minutes: u32, transient: bool) -> i64 {
    let normal = backoff_secs(streak, interval_minutes);
    if transient && streak <= TRANSIENT_RETRY_MAX_STREAK {
        normal.min(TRANSIENT_RETRY_SECS)
    } else {
        normal
    }
}

/// 平台处于失败退避期（retry_at 有值）时跳过采集，否则执行采集。
async fn collect_unless<F: std::future::Future<Output = providers::CollectResult>>(
    retry_at: Option<i64>,
    collect: F,
) -> Option<providers::CollectResult> {
    if retry_at.is_some() {
        None
    } else {
        Some(collect.await)
    }
}

/// 将一次抓取结果落库，返回 (新情报, 错误)。
/// 首次同步按平台记录：某平台第一次成功抓取时，其历史条目全部标记已读、不产生通知；
/// 失败的平台不推进自己的首次同步状态，也不影响其他平台的新情报提醒。
fn ingest_intel(store: &Store, results: Vec<SourceResult>) -> (Vec<IntelItem>, Vec<String>) {
    let mut new_items = Vec::new();
    let mut errors = Vec::new();
    for r in results {
        if let Some(e) = r.error {
            errors.push(e);
            continue;
        }
        let key = first_sync_key(&r.platform);
        let first_sync = store.get_kv(&key).is_none();
        let had_items = !r.items.is_empty();
        for mut item in r.items {
            if first_sync {
                item.is_read = true; // 历史消息全部标记已读，不弹通知
                store.upsert_intel(&item);
            } else if store.upsert_intel(&item) {
                new_items.push(item);
            }
        }
        // 首次同步拿到空结果（上游空响应或字段变化被过滤）时不写完成标记，
        // 否则之后恢复返回的历史条目会被全部当作新情报并触发大量通知
        if first_sync && had_items {
            store.set_kv(&key, "1");
        }
    }
    (new_items, errors)
}

fn same_window_values(a: &[QuotaWindow], b: &[QuotaWindow]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.kind == y.kind
                && (x.remaining_percent - y.remaining_percent).abs() < 1e-9
                && x.resets_at == y.resets_at
                && x.window_minutes == y.window_minutes
        })
}

/// 手动窗口时长上限（30 天），与前端输入框 max 保持一致。
pub const MAX_MANUAL_WINDOW_MINUTES: i64 = 30 * 1440;

/// 规范化设置：加载旧库与保存新设置共用同一套校验，保证运行时设置始终合法。
pub fn sanitize_settings(s: &mut Settings) {
    s.refresh_provider_minutes = s.refresh_provider_minutes.clamp(1, 240);
    s.refresh_intel_minutes = s.refresh_intel_minutes.clamp(5, 240);
    s.traffic_retention_days = s.traffic_retention_days.clamp(1, 365);
    if !matches!(s.theme.as_str(), "light" | "dark") {
        s.theme = "light".into();
    }
    if !matches!(s.agy_mode.as_str(), "cli" | "manual" | "mock" | "off") {
        s.agy_mode = "cli".into();
    }
    // 手动窗口时长限制在 1 分钟 ~ 30 天：过大的值会让每日预算表行数随分钟数线性膨胀
    for v in [&mut s.agy_manual.short_window_minutes, &mut s.agy_manual.weekly_window_minutes] {
        if let Some(m) = v.as_mut() {
            *m = (*m).clamp(1, MAX_MANUAL_WINDOW_MINUTES);
        }
    }
    for plan in s.plans.values_mut() {
        sanitize_plan(plan);
    }
}

pub fn sanitize_plan(plan: &mut PlanConfig) {
    if !matches!(plan.mode.as_str(), "front_loaded" | "uniform") {
        plan.mode = "front_loaded".into();
    }
    if plan.phases.is_empty() {
        plan.phases = planner::default_plan().phases;
    }
    for ph in plan.phases.iter_mut() {
        ph.days = ph.days.clamp(0.1, 60.0);
        ph.share_percent = ph.share_percent.clamp(0.0, 100.0);
    }
    let share_sum: f64 = plan.phases.iter().map(|p| p.share_percent).sum();
    if share_sum <= 0.0 {
        plan.phases = planner::default_plan().phases;
    } else if (share_sum - 100.0).abs() > 0.01 {
        // 归一化到 100%
        for ph in plan.phases.iter_mut() {
            ph.share_percent = ph.share_percent / share_sum * 100.0;
        }
    }
    plan.deviation_threshold_percent = plan.deviation_threshold_percent.clamp(0.0, 50.0);
}

// ============================ 视图模型 ============================

#[derive(Clone, Debug, Serialize)]
pub struct WindowView {
    pub window: QuotaWindow,
    pub eval: Option<PlanEval>,
    pub pace: Pace,
    pub plan: PlanConfig,
    /// 当前窗口的重锚点（外部额度突变或重置卡临期规划）。
    pub anchor: Option<planner::PlanAnchor>,
    /// 可用重置卡中最早、且早于本窗口重置时间的过期时间。
    pub card_deadline: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PoolView {
    pub snapshot: PoolSnapshot,
    pub source_label: String,
    /// live | stale | error_stale | manual | stale_manual | mock
    pub data_status: String,
    pub data_status_text: String,
    pub windows: Vec<WindowView>,
    pub intel_alert: Option<IntelItem>,
    /// 5 小时额度 ↔ 周额度的换算估算（仅真实采集、两个窗口都存在且样本足够时给出）
    pub ratio_estimate: Option<RatioEstimate>,
    /// 机场套餐今天已用的流量（字节）；仅机场额度池有值，没有今天的每日明细时为 None
    pub today_used_bytes: Option<i64>,
    /// `today_used_bytes` 所属的北京时间日期（YYYY-MM-DD）；仅机场额度池有值。
    /// 前端缓存的 dashboard 跨过零点后据此丢弃仍属于昨天的数据。
    pub today_used_date: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RuntimeView {
    pub providers: Vec<ProviderRuntime>,
    pub intel_last_poll_at: Option<i64>,
    pub intel_last_success_at: Option<i64>,
    pub intel_error: Option<String>,
    pub last_provider_cycle_at: Option<i64>,
    pub last_intel_cycle_at: Option<i64>,
    pub recheck_pending: bool,
    /// 数据库完整性检查未通过时的问题描述，界面据此显示提示；null 表示通过或尚未检查
    pub db_integrity_error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CreditLink {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Dashboard {
    pub settings: Settings,
    pub runtime: RuntimeView,
    pub pools: Vec<PoolView>,
    pub unread_count: i64,
    pub events: Vec<EventItem>,
    pub credits: Vec<CreditLink>,
}

fn stale_after_secs(settings: &Settings) -> i64 {
    ((settings.refresh_provider_minutes as i64) * 60 * 2).max(600)
}

/// 平台成功返回但某池暂时缺失（如双模型组偶发只返回一组）时保留旧快照并等后续轮次确认；
/// 连续 3 轮缺失才删除该池的缓存快照与 pending（切换来源后旧池也会在几轮内被清理）。
/// 只删除缺失的那个池，同平台其他正常池不动；采样按 pool_id 隔离，保留历史。
fn track_missing_pools(store: &Store, platform: &str, current_ids: &[String]) {
    for old_id in store.pool_ids(platform) {
        let key = format!("missing:{platform}:{old_id}");
        if current_ids.contains(&old_id) {
            store.delete_kv(&key);
            continue;
        }
        let missing = store.get_kv(&key).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0) + 1;
        if missing >= 3 {
            store.delete_kv(&key);
            store.delete_kv_prefix(&format!("pending:{platform}:{old_id}:"));
            store.delete_pool_state_one(platform, &old_id);
        } else {
            store.set_kv(&key, &missing.to_string());
        }
    }
}

/// 机场额度只在 Clash Verge 刷新订阅时更新，刷新间隔通常以小时计，
/// 因此用更宽的过期阈值（24 小时），避免卡片长期显示「数据已过期」。
fn stale_after_secs_for(settings: &Settings, snap: &PoolSnapshot) -> i64 {
    if snap.platform == PLATFORM_CLASH {
        24 * 3600
    } else {
        stale_after_secs(settings)
    }
}

/// 机场套餐：由周期开始时间与重置时间推算窗口时长（分钟），供规划页计算周期进度、计划剩余与每日预算。
/// 开始时间优先取 QuotaPilot 当前生效周期（只读），其次取每日明细同步记录的周期起始日期；
/// 推算结果只用于展示与规划计算，不写回快照，避免影响采样分组与事件判定。
fn clash_window_minutes(store: &Store, resets_at: i64) -> Option<i64> {
    for start in [crate::quota_history::active_cycle_start(resets_at), crate::quota_history::stored_cycle_start_ts_for(store, resets_at)]
        .into_iter()
        .flatten()
    {
        if start < resets_at {
            let minutes = (resets_at - start) / 60;
            // 合理周期范围：至少 1 天、最多 366 天，避免异常数据把规划曲线拉坏
            if (1440..=366 * 1440).contains(&minutes) {
                return Some(minutes);
            }
        }
    }
    None
}

/// 机场套餐窗口的有效时长：快照自带时长优先，缺失时按周期起止时间推算。
fn effective_window_minutes(store: &Store, platform: &str, resets_at: Option<i64>, window_minutes: Option<i64>) -> Option<i64> {
    match (window_minutes, resets_at) {
        (Some(m), _) => Some(m),
        (None, Some(r)) if platform == PLATFORM_CLASH => clash_window_minutes(store, r),
        _ => None,
    }
}

/// 同一平台内的额度池展示顺序：Antigravity 的 Gemini Models 排在 Claude and GPT models 前面。
fn pool_order_rank(snap: &PoolSnapshot) -> u8 {
    if snap.platform != PLATFORM_AGY {
        return 0;
    }
    let label = snap.pool_label.to_lowercase();
    if label.contains("gemini") {
        0
    } else if label.contains("claude") || label.contains("gpt") {
        2
    } else {
        1
    }
}

/// 窗口展示顺序：周额度在前，短周期在后；同类型按窗口时长从长到短。
fn window_order_rank(w: &QuotaWindow) -> (u8, i64) {
    let rank = match w.kind.as_str() {
        "weekly" => 0,
        "short" => 1,
        _ => 2,
    };
    (rank, -w.window_minutes.unwrap_or(0))
}

/// 换算估算的回看时长（秒）。采样保留 60 天，这里取 30 天，兼顾样本量与查询开销。
const RATIO_LOOKBACK_SECS: i64 = 30 * 86400;

/// 把同一额度池的 5 小时与周窗口采样按采集时刻配对（同一次快照的两个窗口共用 captured_at）。
/// 只保留真实采集的采样，模拟数据不参与估算。
fn pair_window_samples(short: &[SampleRow], weekly: &[SampleRow]) -> Vec<planner::RatioPair> {
    let mut out = Vec::new();
    let mut j = 0usize;
    for s in short {
        if !s.is_real {
            continue;
        }
        while j < weekly.len() && weekly[j].captured_at < s.captured_at {
            j += 1;
        }
        if j >= weekly.len() {
            break;
        }
        let w = &weekly[j];
        if w.captured_at == s.captured_at && w.is_real {
            out.push(planner::RatioPair {
                captured_at: s.captured_at,
                short_used_percent: s.used_percent,
                short_resets_at: s.resets_at,
                weekly_used_percent: w.used_percent,
                weekly_resets_at: w.resets_at,
            });
        }
    }
    out
}

pub fn build_dashboard(state: &AppState) -> Dashboard {
    let now = now_ts();
    let settings = state.settings();
    let rt = state.runtime.lock().unwrap().clone();
    let mut pools_out: Vec<PoolView> = Vec::new();
    let recent_since = now - 24 * 3600;
    let clash_today = crate::quota_history::today_used(&state.store, now);

    for snap in state.store.load_pool_snapshots() {
        // 平台被禁用时不展示
        if snap.platform == PLATFORM_CODEX && !settings.codex_enabled {
            continue;
        }
        if snap.platform == PLATFORM_AGY && settings.agy_mode == "off" {
            continue;
        }
        if snap.platform == PLATFORM_CLASH && !settings.clash_quota_enabled {
            continue;
        }
        let plan = state.plan_for(&settings, &snap.pool_id);
        let provider_state = rt.providers.get(&snap.platform).map(|p| p.state.clone()).unwrap_or_default();
        let provider_msg = rt.providers.get(&snap.platform).and_then(|p| p.message.clone());
        let (data_status, data_status_text) = match snap.source.as_str() {
            "mock" => ("mock".to_string(), "模拟数据 · 仅用于体验流程".to_string()),
            "manual" => {
                if snap.status == "stale" {
                    ("stale_manual".to_string(), snap.error.clone().unwrap_or_else(|| "手动数据已过期".into()))
                } else {
                    ("manual".to_string(), "手动输入 · 不会自动更新".to_string())
                }
            }
            _ => {
                if provider_state == "error" {
                    (
                        "error_stale".to_string(),
                        format!("采集失败，显示的是上一次成功的数据{}", provider_msg.map(|m| format!("（{m}）")).unwrap_or_default()),
                    )
                } else if now - snap.captured_at > stale_after_secs_for(&settings, &snap) {
                    ("stale".to_string(), "数据已过期，显示的是上一次成功的数据".to_string())
                } else {
                    ("live".to_string(), "实时采集".to_string())
                }
            }
        };

        let mut windows_out = Vec::new();
        for w in &snap.windows {
            let anchor = match w.resets_at {
                Some(r) => active_plan_anchor(&state.store, &snap.platform, &snap.pool_id, &w.kind, r, now),
                None => None,
            };
            let eff_minutes = effective_window_minutes(&state.store, &snap.platform, w.resets_at, w.window_minutes);
            // 只取当前窗口内的采样估算近期速度，避免上一周期的采样污染斜率；
            // 重锚后只用锚点之后的采样，避免重置跳变把斜率带偏。
            let since = planner::window_sample_since(recent_since, w.resets_at, eff_minutes);
            let pace_since = anchor.as_ref().map(|a| a.at.max(since)).unwrap_or(since);
            let samples = state.store.samples(&snap.platform, &snap.pool_id, &w.kind, pace_since);
            let pts: Vec<SamplePoint> = samples
                .iter()
                .filter(|s| planner::sample_in_current_cycle(s.resets_at, w.resets_at, eff_minutes))
                .map(|s| SamplePoint { captured_at: s.captured_at, used_percent: s.used_percent })
                .collect();
            let pace = planner::compute_pace(&pts, w.remaining_percent, w.resets_at, now);
            let eval = match (eff_minutes, w.resets_at) {
                (Some(m), Some(r)) => planner::eval_plan_with_anchor(&plan, m, r, w.remaining_percent, now, anchor.as_ref()),
                _ => None,
            };
            let card_deadline = w.resets_at.and_then(|r| earliest_card_deadline(&snap, r, now));
            let mut win = w.clone();
            win.window_minutes = eff_minutes;
            windows_out.push(WindowView { window: win, eval, pace, plan: plan.clone(), anchor, card_deadline });
        }
        // 固定展示顺序：周额度在前，5 小时（短周期）在后
        windows_out.sort_by_key(|wv| window_order_rank(&wv.window));

        // 近 48 小时内的官方重置类公告 → 平台卡片提醒（不含仅发放重置卡或未分类公告）
        let intel_alert = state.store.latest_reset_alert(&snap.platform, now - 48 * 3600);

        // 5 小时与周额度的换算估算：仅真实采集、两个窗口都存在时计算；样本不足时为 None
        let ratio_estimate = if snap.is_real
            && snap.windows.iter().any(|w| w.kind == "short")
            && snap.windows.iter().any(|w| w.kind == "weekly")
        {
            let since = now - RATIO_LOOKBACK_SECS;
            let short = state.store.samples(&snap.platform, &snap.pool_id, "short", since);
            let weekly = state.store.samples(&snap.platform, &snap.pool_id, "weekly", since);
            planner::estimate_ratio(&pair_window_samples(&short, &weekly))
        } else {
            None
        };

        let (today_used_bytes, today_used_date) = if snap.platform == PLATFORM_CLASH {
            (clash_today.used_bytes, Some(clash_today.date.clone()))
        } else {
            (None, None)
        };
        pools_out.push(PoolView {
            source_label: source_label(&snap.source).to_string(),
            snapshot: snap,
            data_status,
            data_status_text,
            windows: windows_out,
            intel_alert,
            ratio_estimate,
            today_used_bytes,
            today_used_date,
        });
    }
    // 固定展示顺序：Codex 在前，Antigravity 在后
    let platform_rank = |p: &str| match p {
        PLATFORM_CODEX => 0,
        PLATFORM_AGY => 1,
        PLATFORM_CLASH => 2,
        _ => 3,
    };
    pools_out.sort_by(|a, b| {
        platform_rank(&a.snapshot.platform)
            .cmp(&platform_rank(&b.snapshot.platform))
            .then_with(|| pool_order_rank(&a.snapshot).cmp(&pool_order_rank(&b.snapshot)))
            .then_with(|| a.snapshot.pool_id.cmp(&b.snapshot.pool_id))
    });

    let mut providers_view: Vec<ProviderRuntime> = Vec::new();
    for (platform, label) in [(PLATFORM_CODEX, "Codex"), (PLATFORM_AGY, "Antigravity"), (PLATFORM_CLASH, "机场额度")] {
        let entry = rt.providers.get(platform).cloned().unwrap_or(ProviderRuntime {
            platform: platform.into(),
            state: "idle".into(),
            message: Some(format!("{label} 尚未采集")),
            last_attempt_at: None,
            last_success_at: None,
            next_retry_at: None,
        });
        providers_view.push(entry);
    }

    Dashboard {
        unread_count: state.store.unread_count(),
        events: state.store.list_events(None, 30),
        credits: vec![
            CreditLink { label: "Codex 重置公告 · Data: tokenusage.dev".into(), url: tokenusage::CREDIT_CODEX.into() },
            CreditLink { label: "Antigravity 重置公告 · Data: tokenusage.dev".into(), url: tokenusage::CREDIT_AGY.into() },
        ],
        runtime: RuntimeView {
            providers: providers_view,
            intel_last_poll_at: rt.intel_last_poll_at,
            intel_last_success_at: rt.intel_last_success_at,
            intel_error: rt.intel_error,
            last_provider_cycle_at: rt.last_provider_cycle_at,
            last_intel_cycle_at: rt.last_intel_cycle_at,
            recheck_pending: rt.recheck_at.map(|t| t > now).unwrap_or(false),
            db_integrity_error: rt.db_integrity_error,
        },
        settings,
        pools: pools_out,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CurvePoint {
    pub ts: i64,
    pub plan_remaining: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct PlannerSample {
    pub captured_at: i64,
    pub used_percent: f64,
    pub remaining_percent: f64,
    pub resets_at: Option<i64>,
    pub source: String,
    pub is_real: bool,
}

fn planner_sample(r: &SampleRow) -> PlannerSample {
    PlannerSample {
        captured_at: r.captured_at,
        used_percent: r.used_percent,
        remaining_percent: r.remaining_percent,
        resets_at: r.resets_at,
        source: r.source.clone(),
        is_real: r.is_real,
    }
}

/// 计划重锚点按平台 / 池 / 窗口分别保存；普通采样不会改写它，只有确认的外部额度突变或
/// 用户主动启用重置卡临期规划时才会更新。
fn plan_anchor_key(platform: &str, pool_id: &str, window_kind: &str) -> String {
    format!("plan_anchor:{platform}:{pool_id}:{window_kind}")
}

fn load_plan_anchor(store: &Store, platform: &str, pool_id: &str, window_kind: &str) -> Option<planner::PlanAnchor> {
    store
        .get_kv(&plan_anchor_key(platform, pool_id, window_kind))
        .and_then(|s| serde_json::from_str(&s).ok())
}

fn save_plan_anchor(store: &Store, platform: &str, pool_id: &str, window_kind: &str, anchor: &planner::PlanAnchor) {
    if let Ok(js) = serde_json::to_string(anchor) {
        store.set_kv(&plan_anchor_key(platform, pool_id, window_kind), &js);
    }
}

fn clear_plan_anchor(store: &Store, platform: &str, pool_id: &str, window_kind: &str) {
    store.delete_kv(&plan_anchor_key(platform, pool_id, window_kind));
}

fn active_plan_anchor(
    store: &Store,
    platform: &str,
    pool_id: &str,
    window_kind: &str,
    resets_at: i64,
    now: i64,
) -> Option<planner::PlanAnchor> {
    load_plan_anchor(store, platform, pool_id, window_kind)
        .filter(|a| planner::anchor_is_active(a, resets_at, now))
}

/// 最早到期的可用重置卡；只有过期时间早于当前窗口重置时间时才值得为它提前加速。
fn earliest_card_deadline(snap: &PoolSnapshot, resets_at: i64, now: i64) -> Option<i64> {
    let credits = snap.reset_credits.as_ref()?;
    if credits.available_count <= 0 {
        return None;
    }
    credits
        .credits
        .iter()
        .filter_map(|c| c.expires_at)
        .filter(|e| *e > now && *e < resets_at)
        .min()
}

/// 一个周期的计划剩余曲线：没有重锚点时从周期起点到重置时间；有重锚点时从锚点到计划截止。
fn plan_curve(
    cfg: &PlanConfig,
    resets_at: i64,
    window_minutes: i64,
    anchor: Option<&planner::PlanAnchor>,
) -> Vec<CurvePoint> {
    if let Some(a) = anchor {
        let span = (a.deadline - a.at).max(1) as f64;
        return (0..=60)
            .map(|i| {
                let p = i as f64 / 60.0;
                CurvePoint {
                    ts: a.at + (p * span) as i64,
                    plan_remaining: planner::plan_remaining_with_baseline(cfg, a.remaining, p),
                }
            })
            .collect();
    }
    let dur = window_minutes as i64 * 60;
    let start = resets_at - dur;
    (0..=60)
        .map(|i| {
            let p = i as f64 / 60.0;
            CurvePoint { ts: start + (p * dur as f64) as i64, plan_remaining: planner::plan_remaining_at(cfg, p) }
        })
        .collect()
}

/// 用户在额度详情页主动启用「按重置卡规划」：以当前剩余为基线、卡过期时间为计划截止。
pub fn start_card_plan(state: &AppState, platform: &str, pool_id: &str, window_kind: &str) -> Result<planner::PlanAnchor, String> {
    let now = now_ts();
    let snaps = state.store.load_pool_snapshots();
    let snap = snaps
        .iter()
        .find(|s| s.platform == platform && s.pool_id == pool_id)
        .ok_or_else(|| "未找到该额度池的采集数据".to_string())?;
    let w = snap
        .windows
        .iter()
        .find(|w| w.kind == window_kind)
        .ok_or_else(|| "该额度池没有此窗口".to_string())?;
    let resets_at = w.resets_at.ok_or_else(|| "该窗口缺少重置时间，无法用重置卡规划".to_string())?;
    if w.remaining_percent <= 0.0 {
        return Err("当前剩余额度为 0，无需按重置卡规划".into());
    }
    let deadline = earliest_card_deadline(snap, resets_at, now)
        .ok_or_else(|| "当前没有早于周期重置的可用重置卡".to_string())?;
    let anchor = planner::PlanAnchor {
        at: now,
        remaining: w.remaining_percent.clamp(0.0, 100.0),
        deadline,
        cycle_resets_at: resets_at,
        reason: "reset_card".into(),
    };
    save_plan_anchor(&state.store, platform, pool_id, window_kind, &anchor);
    Ok(anchor)
}

/// 关闭「按重置卡规划」，恢复接口给出的正常重置截止时间。
pub fn stop_card_plan(state: &AppState, platform: &str, pool_id: &str, window_kind: &str) -> Result<(), String> {
    if let Some(a) = load_plan_anchor(&state.store, platform, pool_id, window_kind) {
        if a.reason == "reset_card" {
            clear_plan_anchor(&state.store, platform, pool_id, window_kind);
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize)]
pub struct PlannerView {
    pub now: i64,
    pub platform: String,
    pub pool_id: String,
    pub pool_label: String,
    pub source: String,
    pub source_label: String,
    pub is_real: bool,
    pub window: QuotaWindow,
    pub plan: PlanConfig,
    pub eval: Option<PlanEval>,
    pub pace: Pace,
    pub curve: Vec<CurvePoint>,
    pub samples: Vec<PlannerSample>,
    pub daily_budgets: Vec<DayBudget>,
    pub events: Vec<EventItem>,
    pub anchor: Option<planner::PlanAnchor>,
    pub card_deadline: Option<i64>,
}

pub fn build_planner_view(state: &AppState, platform: &str, pool_id: &str, window_kind: &str) -> Result<PlannerView, String> {
    let now = now_ts();
    let settings = state.settings();
    let snaps = state.store.load_pool_snapshots();
    let snap = snaps
        .iter()
        .find(|s| s.platform == platform && s.pool_id == pool_id)
        .ok_or_else(|| "未找到该额度池的采集数据".to_string())?;
    let w = snap
        .windows
        .iter()
        .find(|w| w.kind == window_kind)
        .ok_or_else(|| "该额度池没有此窗口".to_string())?;
    let plan = state.plan_for(&settings, &snap.pool_id);
    let anchor = match w.resets_at {
        Some(r) => active_plan_anchor(&state.store, &snap.platform, &snap.pool_id, &w.kind, r, now),
        None => None,
    };
    let eff_minutes = effective_window_minutes(&state.store, &snap.platform, w.resets_at, w.window_minutes);
    let eval = match (eff_minutes, w.resets_at) {
        (Some(m), Some(r)) => planner::eval_plan_with_anchor(&plan, m, r, w.remaining_percent, now, anchor.as_ref()),
        _ => None,
    };
    // 只查询当前窗口内采样（最多回溯 60 天），避免每次读取整段历史；
    // 没有窗口时长的窗口（如机场套餐按到期时间展示）整周期都可能超过 24 小时，按保留期取
    let sample_since = match (w.resets_at, eff_minutes) {
        (Some(r), Some(m)) if m > 0 => (r - m * 60 - 120).max(now - 60 * 86400),
        (_, None) => now - 60 * 86400,
        _ => now - 24 * 3600,
    };
    let samples_all = state.store.samples(&snap.platform, &snap.pool_id, &w.kind, sample_since);
    let pace_since = planner::window_sample_since(now - 24 * 3600, w.resets_at, eff_minutes);
    let pace_since = anchor.as_ref().map(|a| a.at.max(pace_since)).unwrap_or(pace_since);
    let pts: Vec<SamplePoint> = samples_all
        .iter()
        .filter(|s| s.captured_at >= pace_since)
        .filter(|s| planner::sample_in_current_cycle(s.resets_at, w.resets_at, eff_minutes))
        .map(|s| SamplePoint { captured_at: s.captured_at, used_percent: s.used_percent })
        .collect();
    let pace = planner::compute_pace(&pts, w.remaining_percent, w.resets_at, now);

    let (curve, samples) = match (eff_minutes, w.resets_at) {
        (Some(mins), Some(resets)) => {
            // 当前窗口内的采样；Codex 短窗口的 resetsAt 每次采集会顺延，采样时间可能比窗口起点早几秒。
            // 再按采样记录的重置时间排除上一周期采样（重置前 2 分钟内的采样不能混进本周期）。
            let start = resets - mins * 60;
            let window_samples: Vec<PlannerSample> = samples_all
                .iter()
                .filter(|s| s.captured_at >= start - 120)
                .filter(|s| planner::sample_in_current_cycle(s.resets_at, Some(resets), Some(mins)))
                .map(planner_sample)
                .collect();
            (plan_curve(&plan, resets, mins, anchor.as_ref()), window_samples)
        }
        // 没有窗口时长（机场套餐按到期时间展示，不参与规划）：只返回当前周期的实际采样，
        // 不生成计划曲线，供额度规划图画出实际剩余曲线
        (None, resets) => {
            let current: Vec<PlannerSample> =
                samples_all.iter().filter(|s| s.resets_at == resets).map(planner_sample).collect();
            (vec![], current)
        }
        _ => (vec![], vec![]),
    };

    let daily_budgets = match (eff_minutes, w.resets_at) {
        (Some(m), Some(r)) => planner::daily_budgets_with_anchor(&plan, m, r, anchor.as_ref(), now),
        _ => vec![],
    };
    let card_deadline = w.resets_at.and_then(|r| earliest_card_deadline(snap, r, now));
    let events = state
        .store
        .list_pool_events(&snap.platform, &snap.pool_id, Some(w.kind.as_str()), 50);

    let mut win = w.clone();
    win.window_minutes = eff_minutes;
    Ok(PlannerView {
        now,
        platform: snap.platform.clone(),
        pool_id: snap.pool_id.clone(),
        pool_label: snap.pool_label.clone(),
        source: snap.source.clone(),
        source_label: source_label(&snap.source).to_string(),
        is_real: snap.is_real,
        window: win,
        plan,
        eval,
        pace,
        curve,
        samples,
        daily_budgets,
        events,
        anchor,
        card_deadline,
    })
}

/// 「近 N 天」跨周期视图：`get_history` 返回。回看最近一个窗口时长内的采样，不受当前周期限制，
/// 供规划图在重置后仍能看到完整的历史曲线。
#[derive(Clone, Debug, Serialize)]
pub struct HistoryView {
    pub now: i64,
    pub platform: String,
    pub pool_id: String,
    pub pool_label: String,
    pub source: String,
    pub is_real: bool,
    pub window_kind: String,
    pub window_minutes: Option<i64>,
    /// 回看起点（now − 窗口时长，不超过采样保留期）
    pub since: i64,
    /// 回看范围内该池该窗口的全部采样，按时间升序
    pub samples: Vec<PlannerSample>,
    /// 各周期的计划剩余曲线，按时间升序、互不重叠；没有重置时间或窗口时长的周期为空数组
    pub curves: Vec<Vec<CurvePoint>>,
}

/// 采样保留期（秒），与采集周期末的清理一致。
const SAMPLE_RETENTION_SECS: i64 = 60 * 86400;

/// 历史视图最多返回的周期（计划曲线段）数，避免异常数据把响应撑大。
const HISTORY_MAX_CYCLES: usize = 64;

/// 「近 N 天」的回看时长：窗口时长；缺少时长时按 7 天；不超过采样保留期。
fn history_span_secs(window_minutes: Option<i64>) -> i64 {
    window_minutes.filter(|m| *m > 0).map(|m| m * 60).unwrap_or(7 * 86400).min(SAMPLE_RETENTION_SECS)
}

pub fn build_history_view(state: &AppState, platform: &str, pool_id: &str, window_kind: &str) -> Result<HistoryView, String> {
    let now = now_ts();
    let settings = state.settings();
    let snaps = state.store.load_pool_snapshots();
    let snap = snaps
        .iter()
        .find(|s| s.platform == platform && s.pool_id == pool_id)
        .ok_or_else(|| "未找到该额度池的采集数据".to_string())?;
    let w = snap
        .windows
        .iter()
        .find(|w| w.kind == window_kind)
        .ok_or_else(|| "该额度池没有此窗口".to_string())?;
    let plan = state.plan_for(&settings, &snap.pool_id);
    let eff_minutes = effective_window_minutes(&state.store, &snap.platform, w.resets_at, w.window_minutes);
    let since = now - history_span_secs(eff_minutes);
    let rows = state.store.samples(&snap.platform, &snap.pool_id, &w.kind, since);
    let cycle_samples: Vec<planner::CycleSample> = rows
        .iter()
        .map(|r| planner::CycleSample { captured_at: r.captured_at, resets_at: r.resets_at, window_minutes: r.window_minutes })
        .collect();
    // 每条采样所属周期由 group_by_cycle 给出，前端用曲线段的起止时间反推周期
    let (index, cycles) = planner::group_by_cycle(&cycle_samples);
    let skip = cycles.len().saturating_sub(HISTORY_MAX_CYCLES);
    // 历史周期沿用当前策略绘制计划曲线（没有保存各周期当时的策略）
    let curves: Vec<Vec<CurvePoint>> = cycles
        .iter()
        .skip(skip)
        .map(|c| match (c.resets_at, c.window_minutes.or(eff_minutes)) {
            (Some(r), Some(m)) if m > 0 => plan_curve(&plan, r, m, None),
            _ => vec![],
        })
        .collect();
    // 采样同步截断到保留的周期，避免曲线段被截断后旧采样无法归属
    let samples: Vec<PlannerSample> = rows
        .iter()
        .zip(index.iter())
        .filter(|(_, i)| **i >= skip)
        .map(|(r, _)| planner_sample(r))
        .collect();
    Ok(HistoryView {
        now,
        platform: snap.platform.clone(),
        pool_id: snap.pool_id.clone(),
        pool_label: snap.pool_label.clone(),
        source: snap.source.clone(),
        is_real: snap.is_real,
        window_kind: w.kind.clone(),
        window_minutes: eff_minutes,
        since,
        samples,
        curves,
    })
}

pub async fn sleep_or_wake(state: &Arc<AppState>, secs: u64) {
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_secs(secs.max(1))) => {}
        _ = state.wake.notified() => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试里整份替换设置。生产代码走 patch_settings：主题只由 set_theme 修改，不被整份提交覆盖。
    fn replace_settings(state: &AppState, s: Settings) -> Settings {
        state.patch_settings(|cur| *cur = s)
    }

    #[tokio::test]
    async fn manual_agy_pipeline_builds_dashboard_and_planner() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        let mut s = Settings::default();
        s.codex_enabled = false;
        s.agy_mode = "manual".into();
        s.agy_manual = AgyManual {
            short_remaining_percent: Some(80.0),
            short_resets_at: Some(now + 3 * 3600),
            short_window_minutes: Some(300),
            weekly_remaining_percent: Some(60.0),
            weekly_resets_at: Some(now + 4 * 86400),
            weekly_window_minutes: Some(10080),
        };
        replace_settings(&state,s);

        let res = providers::collect_agy(&state.settings(), now).await;
        assert_eq!(res.state, "ok");
        for snap in &res.snapshots {
            state.store.save_pool_snapshot(snap).unwrap();
        }

        let d = build_dashboard(&state);
        assert_eq!(d.pools.len(), 1);
        assert_eq!(d.pools[0].data_status, "manual");
        assert!(!d.pools[0].snapshot.is_real);
        assert_eq!(d.pools[0].windows.len(), 2);
        for w in &d.pools[0].windows {
            let e = w.eval.as_ref().expect("manual data with reset time should be evaluated");
            assert!(e.plan_remaining >= 0.0 && e.plan_remaining <= 100.0);
            assert!(!w.pace.sufficient_history, "single snapshot must not estimate pace");
        }

        let pv = build_planner_view(&state, "agy", "agy:default", "weekly").unwrap();
        assert_eq!(pv.curve.len(), 61);
        assert_eq!(pv.daily_budgets.len(), 7);
        assert!(pv.is_real == false);
        let before = pv.eval.as_ref().unwrap().plan_remaining;

        // 启用临时加速：计划剩余应更低，最终归零
        let mut s2 = state.settings();
        s2.plans.entry("agy:default".into()).or_insert_with(planner::default_plan).temp_boost = true;
        replace_settings(&state,s2);
        let pv2 = build_planner_view(&state, "agy", "agy:default", "weekly").unwrap();
        assert!(pv2.plan.temp_boost);
        assert!(pv2.eval.as_ref().unwrap().plan_remaining < before);
        assert_eq!(pv2.curve.last().unwrap().plan_remaining, 0.0);
    }

    #[test]
    fn planner_view_without_window_minutes_returns_current_cycle_samples_only() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        let old_reset = now - 3600;
        let resets = now + 14 * 86400;
        let clash_snap = |captured_at: i64, remaining: f64, resets_at: i64| PoolSnapshot {
            platform: "clash".into(),
            pool_id: "clash:test".into(),
            pool_label: "测试机场 · 机场额度".into(),
            plan_type: Some("订阅套餐".into()),
            account_hint: None,
            windows: vec![QuotaWindow {
                kind: "billing".into(),
                label: "本周期流量额度".into(),
                used_percent: 100.0 - remaining,
                remaining_percent: remaining,
                window_minutes: None,
                resets_at: Some(resets_at),
            }],
            reset_credits: None,
            captured_at,
            source: "clash-profile".into(),
            is_real: true,
            status: "ok".into(),
            error: None,
            total_bytes: None,
            used_bytes: None,
        };
        // 上一周期采样（resets_at 不同）不应混入当前周期
        state.store.save_pool_snapshot(&clash_snap(now - 2 * 3600, 10.0, old_reset)).unwrap();
        // 当前周期采样，最早一条在 36 小时前（超过原先 24 小时回看范围）
        state.store.save_pool_snapshot(&clash_snap(now - 36 * 3600, 70.0, resets)).unwrap();
        state.store.save_pool_snapshot(&clash_snap(now - 3600, 55.0, resets)).unwrap();
        state.store.save_pool_snapshot(&clash_snap(now, 50.0, resets)).unwrap();

        let pv = build_planner_view(&state, "clash", "clash:test", "billing").unwrap();
        assert!(pv.eval.is_none(), "无窗口时长的套餐不参与额度规划");
        assert!(pv.curve.is_empty());
        assert!(pv.daily_budgets.is_empty());
        let times: Vec<i64> = pv.samples.iter().map(|s| s.captured_at).collect();
        assert_eq!(times, vec![now - 36 * 3600, now - 3600, now]);
        assert_eq!(pv.samples[0].remaining_percent, 70.0);
    }

    #[test]
    fn clash_planner_uses_cycle_start_for_planning() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        let resets = now + 5 * 86400;
        // 周期起始日期取重置前 10 天（北京时间），由每日明细同步记录的周期元数据推算窗口时长
        let start_ts = resets - 10 * 86400;
        let d = time::OffsetDateTime::from_unix_timestamp(start_ts + 8 * 3600).unwrap();
        let start_date = format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day());
        let e = time::OffsetDateTime::from_unix_timestamp(resets + 8 * 3600).unwrap();
        let end_date = format!("{:04}-{:02}-{:02}", e.year(), u8::from(e.month()), e.day());
        state.store.set_kv(
            "quota_history_cycle",
            &format!(r#"{{"plan_name":"测试","total_bytes":100,"start_date":"{start_date}","end_date":"{end_date}"}}"#),
        );
        state.store.save_pool_snapshot(&PoolSnapshot {
            platform: "clash".into(),
            pool_id: "clash:test".into(),
            pool_label: "测试机场 · 机场额度".into(),
            plan_type: Some("订阅套餐".into()),
            account_hint: None,
            windows: vec![QuotaWindow {
                kind: "billing".into(),
                label: "本周期流量额度".into(),
                used_percent: 60.0,
                remaining_percent: 40.0,
                window_minutes: None,
                resets_at: Some(resets),
            }],
            reset_credits: None,
            captured_at: now,
            source: "clash-panel".into(),
            is_real: true,
            status: "ok".into(),
            error: None,
            total_bytes: Some(200 * 1024 * 1024 * 1024),
            used_bytes: Some(120 * 1024 * 1024 * 1024),
        }).unwrap();
        let pv = build_planner_view(&state, "clash", "clash:test", "billing").unwrap();
        assert!(pv.window.window_minutes.unwrap() > 9 * 1440);
        assert!(pv.eval.is_some(), "知道周期起始时间后机场套餐参与规划");
        assert!(!pv.curve.is_empty());
        assert!(!pv.daily_budgets.is_empty());
        let d = build_dashboard(&state);
        assert!(d.pools[0].windows[0].eval.is_some());
    }

    #[test]
    fn settings_sanitize_normalizes_shares_and_interval() {
        let state = AppState::new(Store::open_memory().unwrap());
        let mut s = Settings::default();
        s.refresh_intel_minutes = 1; // 低于数据源频率限制
        s.refresh_provider_minutes = 0;
        let mut plan = planner::default_plan();
        plan.phases[0].share_percent = 30.0; // 合计 85
        plan.deviation_threshold_percent = -3.0;
        s.plans.insert("codex:codex".into(), plan);
        let saved = replace_settings(&state,s);
        assert_eq!(saved.refresh_intel_minutes, 5);
        assert_eq!(saved.refresh_provider_minutes, 1);
        let p = &saved.plans["codex:codex"];
        let sum: f64 = p.phases.iter().map(|x| x.share_percent).sum();
        assert!((sum - 100.0).abs() < 1e-6);
        assert_eq!(p.deviation_threshold_percent, 0.0);
    }

    fn test_snapshot(platform: &str, pool_id: &str, source: &str, captured_at: i64, remaining: f64, resets_at: i64, window_minutes: i64) -> PoolSnapshot {
        PoolSnapshot {
            platform: platform.into(),
            pool_id: pool_id.into(),
            pool_label: "Test".into(),
            plan_type: None,
            account_hint: None,
            windows: vec![QuotaWindow {
                kind: "short".into(),
                label: "5 小时额度".into(),
                used_percent: 100.0 - remaining,
                remaining_percent: remaining,
                window_minutes: Some(window_minutes),
                resets_at: Some(resets_at),
            }],
            reset_credits: None,
            captured_at,
            source: source.into(),
            is_real: source != "manual",
            status: "ok".into(),
            error: None,
            total_bytes: None,
            used_bytes: None,
        }
    }

    #[test]
    fn missing_pool_is_removed_after_three_rounds_without_touching_others() {
        let store = Store::open_memory().unwrap();
        let now = now_ts();
        let resets = now + 86400;
        store.save_pool_snapshot(&test_snapshot("agy", "agy:cli:gemini", "agy-cli", now, 50.0, resets, 10080)).unwrap();
        store.save_pool_snapshot(&test_snapshot("agy", "agy:cli:3p", "agy-cli", now, 60.0, resets, 10080)).unwrap();
        let keep = vec!["agy:cli:3p".to_string()];
        track_missing_pools(&store, "agy", &keep);
        track_missing_pools(&store, "agy", &keep);
        assert_eq!(store.pool_ids("agy").len(), 2, "未满 3 轮保留旧池");
        track_missing_pools(&store, "agy", &keep);
        assert_eq!(
            store.pool_ids("agy"),
            vec!["agy:cli:3p".to_string()],
            "只删除缺失池，同平台正常池不受影响"
        );
    }

    #[test]
    fn dashboard_pace_ignores_previous_window_samples() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        // 上一周期：3 小时前剩余 20%（已用 80%）
        state.store.save_pool_snapshot(&test_snapshot(
            "codex", "codex:codex", "codex-app-server", now - 3 * 3600, 20.0, now - 3 * 3600, 300,
        )).unwrap();
        // 当前周期起点 = now - 2h（重置时间 now + 3h，窗口 5h）
        state.store.save_pool_snapshot(&test_snapshot(
            "codex", "codex:codex", "codex-app-server", now - 110 * 60, 80.0, now + 3 * 3600, 300,
        )).unwrap();
        state.store.save_pool_snapshot(&test_snapshot(
            "codex", "codex:codex", "codex-app-server", now - 10 * 60, 75.0, now + 3 * 3600, 300,
        )).unwrap();
        let d = build_dashboard(&state);
        let w = &d.pools[0].windows[0];
        assert!(w.pace.sufficient_history);
        // 仅当前窗口两点：100 分钟消耗 5pp → 3pp/h；若混入上一周期（80% → 20%）斜率会被压成 0
        let burn = w.pace.burn_per_hour.unwrap();
        assert!((burn - 3.0).abs() < 0.1, "burn={burn}");
    }

    fn dual_window_snapshot(captured_at: i64, short_used: f64, weekly_used: f64, short_reset: i64, weekly_reset: i64) -> PoolSnapshot {
        PoolSnapshot {
            platform: "codex".into(),
            pool_id: "codex:codex".into(),
            pool_label: "Codex".into(),
            plan_type: Some("plus".into()),
            account_hint: None,
            windows: vec![
                QuotaWindow {
                    kind: "short".into(),
                    label: "5 小时额度".into(),
                    used_percent: short_used,
                    remaining_percent: 100.0 - short_used,
                    window_minutes: Some(300),
                    resets_at: Some(short_reset),
                },
                QuotaWindow {
                    kind: "weekly".into(),
                    label: "周额度".into(),
                    used_percent: weekly_used,
                    remaining_percent: 100.0 - weekly_used,
                    window_minutes: Some(10080),
                    resets_at: Some(weekly_reset),
                },
            ],
            reset_credits: None,
            captured_at,
            source: "codex-app-server".into(),
            is_real: true,
            status: "ok".into(),
            error: None,
            total_bytes: None,
            used_bytes: None,
        }
    }

    #[test]
    fn dashboard_estimates_short_to_weekly_ratio_from_real_samples() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        let short_reset = now + 2 * 3600;
        let weekly_reset = now + 5 * 86400;
        // 同一 5 小时周期内：5 小时已用 0 → 40，周已用 10 → 18（Δ比 0.2）；
        // 之后 5 小时窗口重置（重置时间变化）的区间不计入
        for (dt, s, w, sr) in [
            (3 * 3600, 0.0, 10.0, short_reset - 3600),
            (2 * 3600, 20.0, 14.0, short_reset - 3600),
            (3600, 40.0, 18.0, short_reset - 3600),
            (600, 5.0, 18.0, short_reset),
        ] {
            state.store.save_pool_snapshot(&dual_window_snapshot(now - dt, s, w, sr, weekly_reset)).unwrap();
        }
        let d = build_dashboard(&state);
        let est = d.pools[0].ratio_estimate.as_ref().expect("ratio estimate should be available");
        assert!((est.ratio - 0.2).abs() < 1e-9, "ratio={}", est.ratio);
        assert!((est.short_span_pp - 40.0).abs() < 1e-9);
        assert!((est.weekly_span_pp - 8.0).abs() < 1e-9);
        assert_eq!(est.interval_count, 2);
    }

    #[test]
    fn dashboard_ratio_skips_mock_data() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        let short_reset = now + 2 * 3600;
        let weekly_reset = now + 5 * 86400;
        for (dt, s, w) in [(2 * 3600, 0.0, 10.0), (3600, 40.0, 18.0)] {
            let mut snap = dual_window_snapshot(now - dt, s, w, short_reset, weekly_reset);
            snap.source = "mock".into();
            snap.is_real = false;
            state.store.save_pool_snapshot(&snap).unwrap();
        }
        let d = build_dashboard(&state);
        assert!(d.pools[0].ratio_estimate.is_none(), "mock data must not be used for ratio estimation");
    }

    fn weekly_snapshot(pool_id: &str, captured_at: i64, remaining: f64, resets_at: i64, window_minutes: Option<i64>) -> PoolSnapshot {
        PoolSnapshot {
            platform: "codex".into(),
            pool_id: pool_id.into(),
            pool_label: "Test".into(),
            plan_type: None,
            account_hint: None,
            windows: vec![QuotaWindow {
                kind: "weekly".into(),
                label: "周额度".into(),
                used_percent: 100.0 - remaining,
                remaining_percent: remaining,
                window_minutes,
                resets_at: Some(resets_at),
            }],
            reset_credits: None,
            captured_at,
            source: "codex-app-server".into(),
            is_real: true,
            status: "ok".into(),
            error: None,
            total_bytes: None,
            used_bytes: None,
        }
    }

    #[test]
    fn history_view_spans_cycles_with_one_curve_per_cycle() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        let w = 7 * 86400;
        // 当前周期起点在 3 天前、4 天后重置；上一周期的重置时间再往前 7 天
        let cur_resets = now + 4 * 86400;
        let prev_resets = cur_resets - w;
        for (captured, remaining, resets) in [
            (now - 8 * 86400, 95.0, prev_resets), // 早于回看起点
            (now - 6 * 86400, 90.0, prev_resets),
            (now - 5 * 86400, 40.0, prev_resets),
            (now - 3 * 86400 + 60, 100.0, cur_resets),
            (now - 60, 70.0, cur_resets),
        ] {
            state.store.save_pool_snapshot(&weekly_snapshot("codex:codex", captured, remaining, resets, Some(w / 60))).unwrap();
        }
        let h = build_history_view(&state, "codex", "codex:codex", "weekly").unwrap();
        assert!((h.since - (now - w)).abs() <= 5, "since={}", h.since);
        // 早于回看起点的采样不返回；其余按时间升序，带各自周期的重置时间
        assert_eq!(h.samples.len(), 4);
        assert!(h.samples.windows(2).all(|p| p[0].captured_at <= p[1].captured_at));
        assert_eq!(h.samples[0].resets_at, Some(prev_resets));
        assert_eq!(h.samples[3].resets_at, Some(cur_resets));
        // 两个周期各一条曲线：起点为各自周期起点，终点为重置时间
        assert_eq!(h.curves.len(), 2);
        for (i, resets) in [prev_resets, cur_resets].iter().enumerate() {
            let c = &h.curves[i];
            assert_eq!(c.len(), 61);
            assert_eq!((c[0].ts, c[60].ts), (resets - w, *resets));
            assert!((c[0].plan_remaining - 100.0).abs() < 1e-6);
            assert!((c[60].plan_remaining - 0.0).abs() < 1e-6);
        }
        assert!(h.is_real);
        assert_eq!(h.window_minutes, Some(10080));
        // 不存在的额度池 / 窗口
        assert!(build_history_view(&state, "codex", "nope", "weekly").is_err());
        assert!(build_history_view(&state, "codex", "codex:codex", "short").is_err());
    }

    #[test]
    fn history_view_handles_missing_window_info() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        // 当前窗口缺少时长：按 7 天回看；采样没有时长 → 周期不生成曲线
        state.store.save_pool_snapshot(&weekly_snapshot("codex:codex", now - 60, 50.0, now + 86400, None)).unwrap();
        state.store.save_pool_snapshot(&weekly_snapshot("codex:codex", now - 8 * 86400, 50.0, now - 7 * 86400, None)).unwrap();
        let h = build_history_view(&state, "codex", "codex:codex", "weekly").unwrap();
        assert_eq!(h.window_minutes, None);
        assert!((h.since - (now - 7 * 86400)).abs() <= 5);
        assert_eq!(h.samples.len(), 1);
        assert_eq!(h.curves, vec![Vec::<CurvePoint>::new()]);
        // 回看时长：缺少或非法时按 7 天，不超过采样保留期
        assert_eq!(history_span_secs(None), 7 * 86400);
        assert_eq!(history_span_secs(Some(0)), 7 * 86400);
        assert_eq!(history_span_secs(Some(90 * 1440)), 60 * 86400);
    }

    #[tokio::test]
    async fn disabling_platform_keeps_sample_history() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        state.store.save_pool_snapshot(&test_snapshot(
            "codex", "codex:codex", "codex-app-server", now - 60, 80.0, now + 3600, 300,
        )).unwrap();
        let mut s = Settings::default();
        s.codex_enabled = false;
        s.agy_mode = "off".into();
        s.clash_quota_enabled = false;
        replace_settings(&state,s);
        state.run_provider_cycle().await;
        assert_eq!(state.store.samples("codex", "codex:codex", "short", 0).len(), 1);
        assert!(state.store.load_pool_snapshots().is_empty());
    }

    #[tokio::test]
    async fn manual_snapshot_skips_samples_and_keeps_capture_time() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        let mut s = Settings::default();
        s.codex_enabled = false;
        s.agy_mode = "manual".into();
        s.clash_quota_enabled = false;
        s.agy_manual = AgyManual {
            short_remaining_percent: Some(70.0),
            short_resets_at: Some(now + 3600),
            short_window_minutes: Some(300),
            weekly_remaining_percent: None,
            weekly_resets_at: None,
            weekly_window_minutes: Some(10080),
        };
        replace_settings(&state,s);
        let mut prev = providers::agy::manual_snapshot(&state.settings().agy_manual, now - 3600).unwrap();
        prev.captured_at = now - 3600;
        state.store.save_pool_snapshot(&prev).unwrap();

        state.run_provider_cycle().await;
        let snaps = state.store.load_pool_snapshots();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].captured_at, now - 3600, "内容未变时沿用上次采集时间");
        assert!(state.store.samples("agy", "agy:default", "short", 0).is_empty());

        // 手动内容变化后更新采集时间，仍不写入历史采样
        let mut s2 = state.settings();
        s2.agy_manual.short_remaining_percent = Some(60.0);
        replace_settings(&state,s2);
        state.run_provider_cycle().await;
        let snaps2 = state.store.load_pool_snapshots();
        assert!(snaps2[0].captured_at >= now);
        assert!(state.store.samples("agy", "agy:default", "short", 0).is_empty());
    }

    #[test]
    fn disabled_or_unconfigured_platforms_are_not_shown() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        let mut s = Settings::default();
        s.codex_enabled = false;
        s.agy_mode = "off".into();
        replace_settings(&state,s);
        // 写入一份旧快照，但平台已禁用 → 不应展示
        let snap = providers::agy::mock_snapshot(now).unwrap();
        state.store.save_pool_snapshot(&snap).unwrap();
        let d = build_dashboard(&state);
        assert!(d.pools.is_empty());
    }

    #[test]
    fn dashboard_orders_gemini_before_claude_and_weekly_before_short() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        let mut s = Settings::default();
        s.codex_enabled = false;
        s.agy_mode = "cli".into();
        replace_settings(&state,s);
        let make = |pool_id: &str, label: &str| {
            let mut snap = test_snapshot("agy", pool_id, "agy-cli", now, 60.0, now + 86400, 300);
            snap.pool_label = label.into();
            snap.windows.push(QuotaWindow {
                kind: "weekly".into(),
                label: "周额度".into(),
                used_percent: 40.0,
                remaining_percent: 60.0,
                window_minutes: Some(10080),
                resets_at: Some(now + 3 * 86400),
            });
            snap
        };
        state.store.save_pool_snapshot(&make("agy:cli:3p", "Antigravity · Claude and GPT models")).unwrap();
        state.store.save_pool_snapshot(&make("agy:cli:gemini", "Antigravity · Gemini Models")).unwrap();
        let d = build_dashboard(&state);
        let labels: Vec<&str> = d.pools.iter().map(|p| p.snapshot.pool_label.as_str()).collect();
        assert_eq!(labels, vec!["Antigravity · Gemini Models", "Antigravity · Claude and GPT models"]);
        for pool in &d.pools {
            let kinds: Vec<&str> = pool.windows.iter().map(|w| w.window.kind.as_str()).collect();
            assert_eq!(kinds, vec!["weekly", "short"]);
        }
    }

    #[test]
    fn legacy_system_theme_migrates_to_light() {
        let store = Store::open_memory().unwrap();
        let mut old = Settings::default();
        old.theme = "system".into();
        store.set_kv("settings", &serde_json::to_string(&old).unwrap());
        let state = AppState::new(store);
        assert_eq!(state.settings().theme, "light");
    }

    #[test]
    fn settings_with_missing_fields_keep_user_values() {
        let store = Store::open_memory().unwrap();
        // 旧版本写入的设置：缺少后来新增的字段（temp_boost、agy_manual 等）
        store.set_kv(
            "settings",
            r#"{"refresh_provider_minutes":30,"refresh_intel_minutes":5,"notifications":{"enabled":false,"intel_new":false,"anomaly":false},"theme":"light","codex_enabled":false,"agy_mode":"manual","tokenusage_enabled":false,"plans":{"codex:codex":{"mode":"uniform","phases":[],"deviation_threshold_percent":3}}}"#,
        );
        let state = AppState::new(store);
        let s = state.settings();
        assert_eq!(s.refresh_provider_minutes, 30);
        assert!(!s.notifications.enabled);
        // 旧设置缺少 reset 字段时按新默认值开启周期重置提醒
        assert!(s.notifications.reset);
        assert!(!s.codex_enabled);
        assert_eq!(s.agy_manual, AgyManual::default());
        // 自定义策略保留，缺失的阶段补默认值
        let plan = &s.plans["codex:codex"];
        assert_eq!(plan.mode, "uniform");
        assert_eq!(plan.deviation_threshold_percent, 3.0);
        assert_eq!(plan.phases.len(), 3);
        assert!(!plan.temp_boost);
    }

    #[test]
    fn invalid_values_in_stored_settings_are_sanitized_on_load() {
        let store = Store::open_memory().unwrap();
        // 手改过的库：采集间隔为 0 会让调度器每秒采集一轮，主题与模式也不再合法
        store.set_kv(
            "settings",
            r#"{"refresh_provider_minutes":0,"refresh_intel_minutes":1,"notifications":{"enabled":true,"intel_new":true,"anomaly":true},"theme":"system","codex_enabled":true,"agy_mode":"unconfigured","agy_manual":{"short_remaining_percent":null,"short_resets_at":null,"short_window_minutes":null,"weekly_remaining_percent":null,"weekly_resets_at":null,"weekly_window_minutes":null},"tokenusage_enabled":true,"plans":{}}"#,
        );
        let s = AppState::new(store).settings();
        assert_eq!(s.refresh_provider_minutes, 1);
        assert_eq!(s.refresh_intel_minutes, 5);
        assert_eq!(s.theme, "light");
        assert_eq!(s.agy_mode, "cli");
    }

    fn intel(platform: &str, post_id: &str) -> IntelItem {
        let now = now_ts();
        IntelItem {
            uid: format!("tokenusage:{platform}:{post_id}"),
            source: "tokenusage.dev".into(),
            platform: platform.into(),
            post_id: post_id.into(),
            url: format!("https://x.com/i/status/{post_id}"),
            event_type: "official_reset".into(),
            reset_type: Some("automatic".into()),
            title: "t".into(),
            summary: "s".into(),
            posted_at: now,
            discovered_at: now,
            credibility: "official_relayed".into(),
            is_read: false,
        }
    }

    fn source(platform: &str, post_ids: &[&str]) -> SourceResult {
        SourceResult {
            platform: platform.into(),
            items: post_ids.iter().map(|id| intel(platform, id)).collect(),
            error: None,
        }
    }

    fn failed(platform: &str) -> SourceResult {
        SourceResult { platform: platform.into(), items: vec![], error: Some("boom".into()) }
    }

    #[test]
    fn intel_first_sync_is_tracked_per_platform() {
        let store = Store::open_memory().unwrap();
        // 第一轮：Codex 成功、Antigravity 失败
        let (new, errors) = ingest_intel(&store, vec![source("codex", &["1"]), failed("agy")]);
        assert!(new.is_empty(), "首次同步的历史消息不产生新情报");
        assert_eq!(errors.len(), 1);
        assert!(store.get_kv(&first_sync_key("codex")).is_some());
        assert!(store.get_kv(&first_sync_key("agy")).is_none());
        assert_eq!(store.unread_count(), 0);

        // 第二轮：Antigravity 仍失败，Codex 出现新公告 —— 必须照常提醒，不能被另一平台的失败吞掉
        let (new, _) = ingest_intel(&store, vec![source("codex", &["1", "2"]), failed("agy")]);
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].post_id, "2");
        assert_eq!(store.unread_count(), 1);

        // Antigravity 首次成功：其历史条目全部标记已读
        let (new, errors) = ingest_intel(&store, vec![source("agy", &["9"])]);
        assert!(new.is_empty() && errors.is_empty());
        assert!(store.get_kv(&first_sync_key("agy")).is_some());
        assert_eq!(store.unread_count(), 1);
        // 之后 Antigravity 的新条目正常提醒
        let (new, _) = ingest_intel(&store, vec![source("agy", &["9", "10"])]);
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].post_id, "10");
    }

    #[test]
    fn legacy_first_sync_marker_migrates_per_platform() {
        let store = Store::open_memory().unwrap();
        store.set_kv("intel_first_sync_done", "1");
        let state = AppState::new(store);
        assert!(state.store.get_kv("intel_first_sync_done").is_none());
        for platform in [PLATFORM_CODEX, PLATFORM_AGY] {
            assert!(state.store.get_kv(&first_sync_key(platform)).is_some());
        }
        // 迁移后不再被视为首次同步：新条目照常进入提醒列表
        let (new, _) = ingest_intel(&state.store, vec![source("codex", &["1"])]);
        assert_eq!(new.len(), 1);
    }

    #[test]
    fn saving_settings_keeps_theme_owned_by_set_theme() {
        let state = AppState::new(Store::open_memory().unwrap());
        // 与 commands::save_settings / set_theme 相同的调用方式：先切到深色，再保存一份带着旧主题的整份设置
        state.patch_settings(|s| s.theme = "dark".into());
        let mut stale_form = state.settings();
        stale_form.theme = "light".into();
        stale_form.refresh_provider_minutes = 15;
        let saved = state.patch_settings(|s| {
            stale_form.theme = s.theme.clone();
            *s = stale_form;
        });
        assert_eq!(saved.theme, "dark");
        assert_eq!(saved.refresh_provider_minutes, 15);
        assert_eq!(state.settings().theme, "dark");
    }

    #[test]
    fn transient_network_errors_retry_quickly_then_back_off() {
        assert_eq!(retry_delay_secs(1, 5, false), 300);
        assert_eq!(retry_delay_secs(1, 5, true), 30);
        assert_eq!(retry_delay_secs(4, 5, true), 30);
        assert_eq!(retry_delay_secs(8, 5, true), 30);
        assert_eq!(retry_delay_secs(9, 5, true), backoff_secs(9, 5), "持续失败后回到正常退避");
        assert_eq!(retry_delay_secs(1, 1, true), 30);
    }

    #[test]
    fn backoff_grows_then_caps() {
        // 首次失败按常规间隔重试，之后 2 / 4 / 8 倍，上限 30 分钟
        assert_eq!(backoff_secs(1, 5), 300);
        assert_eq!(backoff_secs(2, 5), 600);
        assert_eq!(backoff_secs(3, 5), 1200);
        assert_eq!(backoff_secs(4, 5), 1800);
        assert_eq!(backoff_secs(9, 5), 1800);
        assert_eq!(backoff_secs(2, 1), 120);
        assert_eq!(backoff_secs(3, 30), 1800);
        // 长间隔（> 30 分钟）：退避上限为一个采集间隔，不会被 30 分钟截短，也不超过一个间隔
        assert_eq!(backoff_secs(1, 60), 3600);
        assert_eq!(backoff_secs(4, 60), 3600);
        assert_eq!(backoff_secs(1, 240), 14400);
        assert_eq!(backoff_secs(4, 240), 14400);
    }

    #[test]
    fn manual_window_minutes_are_clamped() {
        let mut s = Settings::default();
        s.agy_manual.short_window_minutes = Some(0);
        s.agy_manual.weekly_window_minutes = Some(999_999_999);
        sanitize_settings(&mut s);
        assert_eq!(s.agy_manual.short_window_minutes, Some(1));
        assert_eq!(s.agy_manual.weekly_window_minutes, Some(MAX_MANUAL_WINDOW_MINUTES));
        // 未填写时保持 None，由来源层使用默认值
        s.agy_manual.short_window_minutes = None;
        sanitize_settings(&mut s);
        assert_eq!(s.agy_manual.short_window_minutes, None);
    }

    /// 测试期间临时设置环境变量，结束时恢复，避免影响其他用例。
    struct EnvGuard {
        key: &'static str,
        prev: Option<String>,
    }
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.prev {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }

    #[tokio::test]
    async fn failing_platform_backs_off_until_forced() {
        // 指向不存在的可执行文件 → 采集必然失败且不会真的拉起子进程
        let _guard = EnvGuard { key: "ANTIGRAVITY_CLI_PATH", prev: std::env::var("ANTIGRAVITY_CLI_PATH").ok() };
        std::env::set_var("ANTIGRAVITY_CLI_PATH", r"Z:\nonexistent\agy.exe");

        let state = AppState::new(Store::open_memory().unwrap());
        let mut s = Settings::default();
        s.codex_enabled = false;
        // 机场额度依赖本机面板/Clash 配置：CI 上采集失败会留下 clash 的退避记录，干扰末尾的 backoff 断言
        s.clash_quota_enabled = false;
        s.agy_mode = "cli".into();
        replace_settings(&state,s);

        // 手动刷新：立即尝试并失败，安排 5 分钟后重试
        state.run_provider_cycle().await;
        let first = state.runtime.lock().unwrap().providers["agy"].clone();
        assert_eq!(first.state, "error");
        let attempt_at = first.last_attempt_at.unwrap();
        assert_eq!(first.next_retry_at, Some(attempt_at + 300));
        assert_eq!(state.runtime.lock().unwrap().backoff["agy"].streak, 1);

        // 自动周期：处于退避期 → 不发起采集，状态、错误信息与尝试时间保持不变
        state.run_provider_cycle_inner(false).await;
        let skipped = state.runtime.lock().unwrap().providers["agy"].clone();
        assert_eq!(skipped.last_attempt_at, first.last_attempt_at, "退避期内不应再次尝试");
        assert_eq!(skipped.message, first.message);
        assert_eq!(skipped.next_retry_at, first.next_retry_at);
        assert_eq!(state.runtime.lock().unwrap().backoff["agy"].streak, 1);

        // 退避期内由保存设置触发（force_provider_cycle）：必须立即重试，而不是被退避跳过
        state.runtime.lock().unwrap().force_provider_cycle = true;
        assert!(state.run_provider_cycle_if_due().await.is_some());
        let forced = state.runtime.lock().unwrap().providers["agy"].clone();
        assert!(forced.last_attempt_at >= first.last_attempt_at);
        assert_eq!(forced.next_retry_at, Some(forced.last_attempt_at.unwrap() + 600));
        assert_eq!(state.runtime.lock().unwrap().backoff["agy"].streak, 2, "强制采集应绕过退避并真实尝试");

        // 手动刷新不受退避限制：再次尝试并累计失败次数，退避时间翻倍
        state.run_provider_cycle().await;
        let second = state.runtime.lock().unwrap().providers["agy"].clone();
        assert!(second.last_attempt_at >= forced.last_attempt_at);
        assert_eq!(second.next_retry_at, Some(second.last_attempt_at.unwrap() + 1200));
        assert_eq!(state.runtime.lock().unwrap().backoff["agy"].streak, 3);

        // 平台被关闭后不再处于退避状态
        let mut s = state.settings();
        s.agy_mode = "off".into();
        replace_settings(&state,s);
        state.run_provider_cycle().await;
        let rt = state.runtime.lock().unwrap();
        assert!(rt.backoff.is_empty());
        assert_eq!(rt.providers["agy"].next_retry_at, None);
        assert_eq!(rt.providers["agy"].state, "disabled");
    }

    #[tokio::test]
    async fn forced_cycle_runs_once_and_clears_flag() {
        let state = AppState::new(Store::open_memory().unwrap());
        let mut s = Settings::default();
        s.codex_enabled = false;
        s.agy_mode = "off".into();
        replace_settings(&state,s);
        // 首轮后尚未到定时间隔
        state.run_provider_cycle().await;
        assert!(state.run_provider_cycle_if_due().await.is_none());

        // 保存设置请求立即采集：只强制执行一轮，之后恢复按间隔调度
        state.runtime.lock().unwrap().force_provider_cycle = true;
        assert!(state.run_provider_cycle_if_due().await.is_some());
        assert!(!state.runtime.lock().unwrap().force_provider_cycle, "强制标记消费后清零");
        assert!(state.run_provider_cycle_if_due().await.is_none());

        // 情报检查同理
        let mut s = state.settings();
        s.tokenusage_enabled = false; // 关闭情报源后检查不发起网络请求
        replace_settings(&state,s);
        state.run_intel_cycle_inner().await;
        assert!(state.run_intel_cycle_if_due().await.is_none());
        state.runtime.lock().unwrap().force_intel_cycle = true;
        assert!(state.run_intel_cycle_if_due().await.is_some());
        assert!(!state.runtime.lock().unwrap().force_intel_cycle);
    }

    #[tokio::test]
    async fn retry_due_triggers_cycle_before_interval() {
        let state = AppState::new(Store::open_memory().unwrap());
        let mut s = Settings::default();
        s.codex_enabled = false;
        s.agy_mode = "off".into();
        replace_settings(&state, s);
        state.run_provider_cycle().await;
        assert!(state.run_provider_cycle_if_due().await.is_none());

        // 模拟某个平台退避重试时间已到：即使还没到常规采集间隔，也应触发一轮
        let now = now_ts();
        state.runtime.lock().unwrap().backoff.insert(
            PLATFORM_AGY.into(),
            Backoff { streak: 1, retry_at: now },
        );
        assert!(state.run_provider_cycle_if_due().await.is_some());
    }

    #[test]
    fn db_integrity_result_is_exposed_until_it_passes_again() {
        let state = AppState::new(Store::open_memory().unwrap());
        assert_eq!(build_dashboard(&state).runtime.db_integrity_error, None);

        let problem: Result<(), String> = Err("Page 6 page 6 cell 0: invalid page number 36".into());
        assert!(state.set_db_integrity(problem.clone()), "新发现的问题需要提示");
        assert!(!state.set_db_integrity(problem.clone()), "同一问题不重复提示");
        assert_eq!(
            build_dashboard(&state).runtime.db_integrity_error.as_deref(),
            Some("Page 6 page 6 cell 0: invalid page number 36")
        );

        assert!(state.set_db_integrity(Ok(())), "恢复后需要撤下提示");
        assert_eq!(build_dashboard(&state).runtime.db_integrity_error, None);
    }

    #[test]
    fn card_plan_uses_card_expiry_and_can_be_stopped() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        let mut snap = test_snapshot("codex", "codex:codex", "codex-app-server", now, 70.0, now + 5 * 86400, 10080);
        snap.windows[0].kind = "weekly".into();
        snap.windows[0].label = "周额度".into();
        snap.reset_credits = Some(ResetCredits {
            available_count: 1,
            credits: vec![ResetCredit {
                id: "c1".into(),
                title: Some("重置卡".into()),
                description: None,
                status: "available".into(),
                granted_at: Some(now - 86400),
                expires_at: Some(now + 2 * 86400),
            }],
        });
        state.store.save_pool_snapshot(&snap).unwrap();

        let anchor = start_card_plan(&state, "codex", "codex:codex", "weekly").unwrap();
        assert_eq!(anchor.reason, "reset_card");
        assert_eq!(anchor.deadline, now + 2 * 86400);
        let pv = build_planner_view(&state, "codex", "codex:codex", "weekly").unwrap();
        assert!(pv.anchor.is_some());
        assert!(pv.eval.as_ref().unwrap().anchored);
        assert_eq!(pv.eval.as_ref().unwrap().plan_deadline, Some(now + 2 * 86400));

        stop_card_plan(&state, "codex", "codex:codex", "weekly").unwrap();
        let pv = build_planner_view(&state, "codex", "codex:codex", "weekly").unwrap();
        assert!(pv.anchor.is_none());
        assert!(!pv.eval.as_ref().unwrap().anchored);
    }
}
