use crate::events::{self, NewEvent};
use crate::intelligence::{self, tokenusage};
use crate::models::*;
use crate::planner::{self, DayBudget, Pace, PlanEval, SamplePoint};
use crate::providers;
use crate::storage::Store;
use serde::{Deserialize, Serialize};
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
        "manual" => "手动输入",
        "mock" => "模拟数据",
        _ => "未知来源",
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct RuntimeState {
    pub providers: BTreeMap<String, ProviderRuntime>,
    pub intel_last_poll_at: Option<i64>,
    pub intel_last_success_at: Option<i64>,
    pub intel_error: Option<String>,
    pub last_provider_cycle_at: Option<i64>,
    pub last_intel_cycle_at: Option<i64>,
    pub recheck_at: Option<i64>,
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
    settings: RwLock<Settings>,
    pub runtime: Mutex<RuntimeState>,
    pub cycle_lock: tokio::sync::Mutex<()>,
    pub wake: tokio::sync::Notify,
}

impl AppState {
    pub fn new(store: Store) -> Arc<Self> {
        let mut settings: Settings = store
            .get_kv("settings")
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        // 旧版本默认使用跟随系统（system），现在统一迁移为浅色
        if !matches!(settings.theme.as_str(), "light" | "dark") {
            settings.theme = "light".into();
        }
        let client = reqwest::Client::builder()
            .user_agent(tokenusage::USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Arc::new(Self {
            store,
            client,
            settings: RwLock::new(settings),
            runtime: Mutex::new(RuntimeState::default()),
            cycle_lock: tokio::sync::Mutex::new(()),
            wake: tokio::sync::Notify::new(),
        })
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    pub fn plan_for(&self, settings: &Settings, pool_id: &str) -> PlanConfig {
        settings.plans.get(pool_id).cloned().unwrap_or_else(planner::default_plan)
    }

    pub fn update_settings(&self, mut new_settings: Settings) -> Settings {
        // 基础校验
        new_settings.refresh_provider_minutes = new_settings.refresh_provider_minutes.clamp(1, 240);
        new_settings.refresh_intel_minutes = new_settings.refresh_intel_minutes.clamp(5, 240);
        if !matches!(new_settings.theme.as_str(), "light" | "dark") {
            new_settings.theme = "light".into();
        }
        if !matches!(new_settings.agy_mode.as_str(), "cli" | "manual" | "mock" | "off") {
            new_settings.agy_mode = "cli".into();
        }
        for plan in new_settings.plans.values_mut() {
            sanitize_plan(plan);
        }
        *self.settings.write().unwrap() = new_settings.clone();
        if let Ok(js) = serde_json::to_string(&new_settings) {
            self.store.set_kv("settings", &js);
        }
        new_settings
    }

    /// 手动刷新：依次执行额度采集与情报采集（与调度周期共用同一把锁）。
    /// 返回 (异常通知, 新情报)，由调用方统一派发通知。
    pub async fn refresh_now(&self) -> (Vec<Notice>, Vec<IntelItem>) {
        let _guard = self.cycle_lock.lock().await;
        let notices = self.run_provider_cycle_inner().await;
        let new_items = self.run_intel_cycle_inner().await;
        (notices, new_items)
    }

    pub async fn run_provider_cycle(&self) -> Vec<Notice> {
        let _guard = self.cycle_lock.lock().await;
        self.run_provider_cycle_inner().await
    }

    /// 仅当额度采集到期（或有待确认的二次采样）时才执行。
    /// 拿到锁后重新检查到期时间，避免与手动刷新/保存设置触发的采集重复执行。
    pub async fn run_provider_cycle_if_due(&self) -> Option<Vec<Notice>> {
        let _guard = self.cycle_lock.lock().await;
        let now = now_ts();
        let settings = self.settings();
        let (last, recheck) = {
            let rt = self.runtime.lock().unwrap();
            (rt.last_provider_cycle_at, rt.recheck_at)
        };
        let due = last
            .map(|t| now - t >= settings.refresh_provider_minutes as i64 * 60)
            .unwrap_or(true)
            || recheck.map(|t| now >= t).unwrap_or(false);
        if !due {
            return None;
        }
        Some(self.run_provider_cycle_inner().await)
    }

    async fn run_provider_cycle_inner(&self) -> Vec<Notice> {
        let now = now_ts();
        let settings = self.settings();
        let prev_snaps = self.store.load_pool_snapshots();
        let mut notices: Vec<Notice> = Vec::new();
        let mut needs_recheck = false;

        // Codex（最长 25s）与 AGY（最长 45s）并行采集，缩短整体等待时间
        let (codex_res, agy_res) = tokio::join!(
            providers::collect_codex(settings.codex_enabled),
            providers::collect_agy(&settings, now)
        );
        let results = vec![codex_res, agy_res];

        for mut res in results {
            let platform = res.platform.clone();
            let prev_rt = self.runtime.lock().unwrap().providers.get(&platform).cloned();
            let success_state = res.state == "ok" || res.state == "unconfigured";

            if res.state == "disabled" || res.state == "unconfigured" {
                // 关闭/未配置时只清理缓存快照与待确认状态；保留采样历史，
                // 避免用户临时关闭平台或切换来源后丢失历史曲线与速度估算（采样按 pool_id 隔离）。
                self.store.delete_pool_state(&platform, None);
                self.store.delete_kv_prefix(&format!("pending:{platform}:"));
            }
            if success_state && !res.snapshots.is_empty() {
                // 清理该平台下已不存在的池的缓存快照与 pending；采样按 pool_id 隔离，保留历史
                let ids: Vec<String> = res.snapshots.iter().map(|s| s.pool_id.clone()).collect();
                for old_id in self.store.pool_ids(&platform) {
                    if !ids.contains(&old_id) {
                        self.store.delete_kv_prefix(&format!("pending:{platform}:{old_id}:"));
                    }
                }
                self.store.delete_pool_state(&platform, Some(&ids));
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
                    self.store.save_pool_snapshot(snap);
                    for ev in analysis.events {
                        self.record_event(&ev);
                        if ev.notify {
                            notices.push(Notice {
                                title: format!("QuotaRadar · {}", ev.title),
                                body: format!("{} · {}", ev.platform, ev.detail),
                                kind: "anomaly".into(),
                            });
                        }
                    }
                    if analysis.needs_recheck {
                        needs_recheck = true;
                    }
                }
            }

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
            };
            self.runtime.lock().unwrap().providers.insert(platform, rt);
        }

        {
            let mut rt = self.runtime.lock().unwrap();
            rt.last_provider_cycle_at = Some(now);
            rt.recheck_at = if needs_recheck { Some(now + 15) } else { None };
        }
        // 清理 60 天前的采样
        self.store.prune_samples(now - 60 * 86400);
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

    pub async fn run_intel_cycle(&self) -> Vec<IntelItem> {
        let _guard = self.cycle_lock.lock().await;
        self.run_intel_cycle_inner().await
    }

    /// 仅当情报检查到期时才执行；拿到锁后重新检查，避免重复请求数据源。
    pub async fn run_intel_cycle_if_due(&self) -> Option<Vec<IntelItem>> {
        let _guard = self.cycle_lock.lock().await;
        let now = now_ts();
        let settings = self.settings();
        let last = self.runtime.lock().unwrap().last_intel_cycle_at;
        let due = last
            .map(|t| now - t >= settings.refresh_intel_minutes as i64 * 60)
            .unwrap_or(true);
        if !due {
            return None;
        }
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
        let (items, errors) = intelligence::fetch_all(&self.client, true, now).await;
        let first_sync = self.store.get_kv("intel_first_sync_done").is_none();
        let mut new_items = Vec::new();
        for item in items {
            if first_sync {
                let mut it = item.clone();
                it.is_read = true; // 首次同步的历史消息全部标记已读，不弹通知
                self.store.upsert_intel(&it);
            } else if self.store.upsert_intel(&item) {
                new_items.push(item);
            }
        }
        if first_sync && errors.is_empty() {
            self.store.set_kv("intel_first_sync_done", "1");
        }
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

fn same_window_values(a: &[QuotaWindow], b: &[QuotaWindow]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.kind == y.kind
                && (x.remaining_percent - y.remaining_percent).abs() < 1e-9
                && x.resets_at == y.resets_at
                && x.window_minutes == y.window_minutes
        })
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
    plan.reserve_percent = plan.reserve_percent.clamp(0.0, 50.0);
    plan.deviation_threshold_percent = plan.deviation_threshold_percent.clamp(0.0, 50.0);
}

// ============================ 视图模型 ============================

#[derive(Clone, Debug, Serialize)]
pub struct WindowView {
    pub window: QuotaWindow,
    pub eval: Option<PlanEval>,
    pub pace: Pace,
    pub plan: PlanConfig,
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
}

#[derive(Clone, Debug, Serialize)]
pub struct CreditLink {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Dashboard {
    pub now: i64,
    pub settings: Settings,
    pub runtime: RuntimeView,
    pub pools: Vec<PoolView>,
    pub intel_latest: Vec<IntelItem>,
    pub unread_count: i64,
    pub events: Vec<EventItem>,
    pub credits: Vec<CreditLink>,
}

fn stale_after_secs(settings: &Settings) -> i64 {
    ((settings.refresh_provider_minutes as i64) * 60 * 2).max(600)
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

pub fn build_dashboard(state: &AppState) -> Dashboard {
    let now = now_ts();
    let settings = state.settings();
    let rt = state.runtime.lock().unwrap().clone();
    let mut pools_out: Vec<PoolView> = Vec::new();
    let recent_since = now - 24 * 3600;

    let latest_intel = state.store.list_intel(None, false, 6);

    for snap in state.store.load_pool_snapshots() {
        // 平台被禁用时不展示
        if snap.platform == PLATFORM_CODEX && !settings.codex_enabled {
            continue;
        }
        if snap.platform == PLATFORM_AGY && (settings.agy_mode == "off" || settings.agy_mode == "unconfigured") {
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
                } else if now - snap.captured_at > stale_after_secs(&settings) {
                    ("stale".to_string(), "数据已过期，显示的是上一次成功的数据".to_string())
                } else {
                    ("live".to_string(), "实时采集".to_string())
                }
            }
        };

        let mut windows_out = Vec::new();
        for w in &snap.windows {
            // 只取当前窗口内的采样估算近期速度，避免上一周期的采样污染斜率
            let since = planner::window_sample_since(recent_since, w.resets_at, w.window_minutes);
            let samples = state.store.samples(&snap.platform, &snap.pool_id, &w.kind, since);
            let pts: Vec<SamplePoint> = samples
                .iter()
                .map(|s| SamplePoint { captured_at: s.captured_at, used_percent: s.used_percent })
                .collect();
            let pace = planner::compute_pace(&pts, w.remaining_percent, w.resets_at, plan.reserve_percent, now);
            let eval = match (w.window_minutes, w.resets_at) {
                (Some(m), Some(r)) => planner::eval_plan(&plan, m, r, w.remaining_percent, now),
                _ => None,
            };
            windows_out.push(WindowView { window: w.clone(), eval, pace, plan: plan.clone() });
        }
        // 固定展示顺序：周额度在前，5 小时（短周期）在后
        windows_out.sort_by_key(|wv| window_order_rank(&wv.window));

        // 近 48 小时内的官方重置类公告 → 平台卡片提醒（不含仅发放重置卡或未分类公告）
        let intel_alert = state.store.latest_reset_alert(&snap.platform, now - 48 * 3600);

        pools_out.push(PoolView {
            source_label: source_label(&snap.source).to_string(),
            snapshot: snap,
            data_status,
            data_status_text,
            windows: windows_out,
            intel_alert,
        });
    }
    // 固定展示顺序：Codex 在前，Antigravity 在后
    let platform_rank = |p: &str| match p {
        PLATFORM_CODEX => 0,
        PLATFORM_AGY => 1,
        _ => 2,
    };
    pools_out.sort_by(|a, b| {
        platform_rank(&a.snapshot.platform)
            .cmp(&platform_rank(&b.snapshot.platform))
            .then_with(|| pool_order_rank(&a.snapshot).cmp(&pool_order_rank(&b.snapshot)))
            .then_with(|| a.snapshot.pool_id.cmp(&b.snapshot.pool_id))
    });

    let mut providers_view: Vec<ProviderRuntime> = Vec::new();
    for (platform, label) in [(PLATFORM_CODEX, "Codex"), (PLATFORM_AGY, "Antigravity")] {
        let entry = rt.providers.get(platform).cloned().unwrap_or(ProviderRuntime {
            platform: platform.into(),
            state: "idle".into(),
            message: Some(format!("{label} 尚未采集")),
            last_attempt_at: None,
            last_success_at: None,
        });
        providers_view.push(entry);
    }

    Dashboard {
        now,
        unread_count: state.store.unread_count(),
        intel_latest: latest_intel,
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
        },
        settings,
        pools: pools_out,
    }
}

#[derive(Clone, Debug, Serialize)]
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

#[derive(Clone, Debug, Serialize)]
pub struct WindowRef {
    pub kind: String,
    pub label: String,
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
    pub windows: Vec<WindowRef>,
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
    let eval = match (w.window_minutes, w.resets_at) {
        (Some(m), Some(r)) => planner::eval_plan(&plan, m, r, w.remaining_percent, now),
        _ => None,
    };
    // 只查询当前窗口内采样（最多回溯 60 天），避免每次读取整段历史
    let sample_since = match (w.resets_at, w.window_minutes) {
        (Some(r), Some(m)) if m > 0 => (r - m * 60 - 120).max(now - 60 * 86400),
        _ => now - 24 * 3600,
    };
    let samples_all = state.store.samples(&snap.platform, &snap.pool_id, &w.kind, sample_since);
    let pace_since = planner::window_sample_since(now - 24 * 3600, w.resets_at, w.window_minutes);
    let pts: Vec<SamplePoint> = samples_all
        .iter()
        .filter(|s| s.captured_at >= pace_since)
        .map(|s| SamplePoint { captured_at: s.captured_at, used_percent: s.used_percent })
        .collect();
    let pace = planner::compute_pace(&pts, w.remaining_percent, w.resets_at, plan.reserve_percent, now);

    let (curve, samples) = match (w.window_minutes, w.resets_at) {
        (Some(mins), Some(resets)) => {
            let dur = mins as i64 * 60;
            let start = resets - dur;
            let mut curve = Vec::new();
            for i in 0..=60 {
                let p = i as f64 / 60.0;
                curve.push(CurvePoint { ts: start + (p * dur as f64) as i64, plan_remaining: planner::plan_remaining_at(&plan, p) });
            }
            // 当前窗口内的采样；Codex 短窗口的 resetsAt 每次采集会顺延，采样时间可能比窗口起点早几秒
            let window_samples: Vec<PlannerSample> = samples_all
                .iter()
                .filter(|s| s.captured_at >= start - 120)
                .map(|s| PlannerSample {
                    captured_at: s.captured_at,
                    used_percent: s.used_percent,
                    remaining_percent: s.remaining_percent,
                    resets_at: s.resets_at,
                    source: s.source.clone(),
                    is_real: s.is_real,
                })
                .collect();
            (curve, window_samples)
        }
        _ => (vec![], vec![]),
    };

    let daily_budgets = match w.window_minutes {
        Some(m) => planner::daily_budgets(&plan, m),
        None => vec![],
    };
    let events = state
        .store
        .list_pool_events(&snap.platform, &snap.pool_id, Some(w.kind.as_str()), 50);

    Ok(PlannerView {
        now,
        platform: snap.platform.clone(),
        pool_id: snap.pool_id.clone(),
        pool_label: snap.pool_label.clone(),
        source: snap.source.clone(),
        source_label: source_label(&snap.source).to_string(),
        is_real: snap.is_real,
        window: w.clone(),
        plan,
        eval,
        pace,
        curve,
        samples,
        daily_budgets,
        events,
        windows: snap.windows.iter().map(|x| WindowRef { kind: x.kind.clone(), label: x.label.clone() }).collect(),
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
        state.update_settings(s);

        let res = providers::collect_agy(&state.settings(), now).await;
        assert_eq!(res.state, "ok");
        for snap in &res.snapshots {
            state.store.save_pool_snapshot(snap);
        }

        let d = build_dashboard(&state);
        assert_eq!(d.pools.len(), 1);
        assert_eq!(d.pools[0].data_status, "manual");
        assert!(!d.pools[0].snapshot.is_real);
        assert_eq!(d.pools[0].windows.len(), 2);
        for w in &d.pools[0].windows {
            let e = w.eval.as_ref().expect("manual data with reset time should be evaluated");
            assert!(e.plan_remaining >= e.reserve_percent && e.plan_remaining <= 100.0);
            assert!(!w.pace.sufficient_history, "single snapshot must not estimate pace");
        }

        let pv = build_planner_view(&state, "agy", "agy:default", "weekly").unwrap();
        assert_eq!(pv.curve.len(), 61);
        assert_eq!(pv.daily_budgets.len(), 7);
        assert!(pv.is_real == false);
        let before = pv.eval.as_ref().unwrap().plan_remaining;

        // 启用临时加速：计划剩余应更低，但应急储备仍为 5%
        let mut s2 = state.settings();
        s2.plans.entry("agy:default".into()).or_insert_with(planner::default_plan).temp_boost = true;
        state.update_settings(s2);
        let pv2 = build_planner_view(&state, "agy", "agy:default", "weekly").unwrap();
        assert!(pv2.plan.temp_boost);
        assert!(pv2.eval.as_ref().unwrap().plan_remaining < before);
        assert_eq!(pv2.curve.last().unwrap().plan_remaining, 5.0);
    }

    #[test]
    fn settings_sanitize_normalizes_shares_and_interval() {
        let state = AppState::new(Store::open_memory().unwrap());
        let mut s = Settings::default();
        s.refresh_intel_minutes = 1; // 低于数据源频率限制
        s.refresh_provider_minutes = 0;
        let mut plan = planner::default_plan();
        plan.phases[0].share_percent = 30.0; // 合计 85
        plan.reserve_percent = 99.0;
        plan.deviation_threshold_percent = -3.0;
        s.plans.insert("codex:codex".into(), plan);
        let saved = state.update_settings(s);
        assert_eq!(saved.refresh_intel_minutes, 5);
        assert_eq!(saved.refresh_provider_minutes, 1);
        let p = &saved.plans["codex:codex"];
        let sum: f64 = p.phases.iter().map(|x| x.share_percent).sum();
        assert!((sum - 100.0).abs() < 1e-6);
        assert_eq!(p.reserve_percent, 50.0);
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
        }
    }

    #[test]
    fn dashboard_pace_ignores_previous_window_samples() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        // 上一周期：3 小时前剩余 20%（已用 80%）
        state.store.save_pool_snapshot(&test_snapshot(
            "codex", "codex:codex", "codex-app-server", now - 3 * 3600, 20.0, now - 3 * 3600, 300,
        ));
        // 当前周期起点 = now - 2h（重置时间 now + 3h，窗口 5h）
        state.store.save_pool_snapshot(&test_snapshot(
            "codex", "codex:codex", "codex-app-server", now - 110 * 60, 80.0, now + 3 * 3600, 300,
        ));
        state.store.save_pool_snapshot(&test_snapshot(
            "codex", "codex:codex", "codex-app-server", now - 10 * 60, 75.0, now + 3 * 3600, 300,
        ));
        let d = build_dashboard(&state);
        let w = &d.pools[0].windows[0];
        assert!(w.pace.sufficient_history);
        // 仅当前窗口两点：100 分钟消耗 5pp → 3pp/h；若混入上一周期（80% → 20%）斜率会被压成 0
        let burn = w.pace.burn_per_hour.unwrap();
        assert!((burn - 3.0).abs() < 0.1, "burn={burn}");
    }

    #[tokio::test]
    async fn disabling_platform_keeps_sample_history() {
        let state = AppState::new(Store::open_memory().unwrap());
        let now = now_ts();
        state.store.save_pool_snapshot(&test_snapshot(
            "codex", "codex:codex", "codex-app-server", now - 60, 80.0, now + 3600, 300,
        ));
        let mut s = Settings::default();
        s.codex_enabled = false;
        s.agy_mode = "off".into();
        state.update_settings(s);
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
        s.agy_manual = AgyManual {
            short_remaining_percent: Some(70.0),
            short_resets_at: Some(now + 3600),
            short_window_minutes: Some(300),
            weekly_remaining_percent: None,
            weekly_resets_at: None,
            weekly_window_minutes: Some(10080),
        };
        state.update_settings(s);
        let mut prev = providers::agy::manual_snapshot(&state.settings().agy_manual, now - 3600).unwrap();
        prev.captured_at = now - 3600;
        state.store.save_pool_snapshot(&prev);

        state.run_provider_cycle().await;
        let snaps = state.store.load_pool_snapshots();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].captured_at, now - 3600, "内容未变时沿用上次采集时间");
        assert!(state.store.samples("agy", "agy:default", "short", 0).is_empty());

        // 手动内容变化后更新采集时间，仍不写入历史采样
        let mut s2 = state.settings();
        s2.agy_manual.short_remaining_percent = Some(60.0);
        state.update_settings(s2);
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
        state.update_settings(s);
        // 写入一份旧快照，但平台已禁用 → 不应展示
        let snap = providers::agy::mock_snapshot(now).unwrap();
        state.store.save_pool_snapshot(&snap);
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
        state.update_settings(s);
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
        state.store.save_pool_snapshot(&make("agy:cli:3p", "Antigravity · Claude and GPT models"));
        state.store.save_pool_snapshot(&make("agy:cli:gemini", "Antigravity · Gemini Models"));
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
}
