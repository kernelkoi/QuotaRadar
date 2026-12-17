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
        let settings: Settings = store
            .get_kv("settings")
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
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
        if !matches!(new_settings.theme.as_str(), "system" | "light" | "dark") {
            new_settings.theme = "system".into();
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
    pub async fn refresh_now(&self) {
        let _guard = self.cycle_lock.lock().await;
        self.run_provider_cycle_inner().await;
        self.run_intel_cycle_inner().await;
    }

    pub async fn run_provider_cycle(&self) -> Vec<Notice> {
        let _guard = self.cycle_lock.lock().await;
        self.run_provider_cycle_inner().await
    }

    async fn run_provider_cycle_inner(&self) -> Vec<Notice> {
        let now = now_ts();
        let settings = self.settings();
        let prev_snaps = self.store.load_pool_snapshots();
        let mut notices: Vec<Notice> = Vec::new();
        let mut needs_recheck = false;

        let codex_res = providers::collect_codex(settings.codex_enabled).await;
        let agy_res = providers::collect_agy(&settings, now).await;
        let results = vec![codex_res, agy_res];

        for res in results {
            let platform = res.platform.clone();
            let prev_rt = self.runtime.lock().unwrap().providers.get(&platform).cloned();
            let success_state = res.state == "ok" || res.state == "unconfigured";

            if res.state == "disabled" {
                // 关闭的平台的旧缓存不再展示
                self.store.delete_pool_state(&platform, None);
            }
            if res.state == "unconfigured" {
                // 未配置（例如 AGY 手动数据清空）时不展示旧快照
                self.store.delete_pool_state(&platform, None);
            }
            if success_state && !res.snapshots.is_empty() {
                // 清理该平台下已不存在的池（例如 manual ↔ mock 切换）
                let ids: Vec<String> = res.snapshots.iter().map(|s| s.pool_id.clone()).collect();
                self.store.delete_pool_state(&platform, Some(&ids));
                for snap in &res.snapshots {
                    let prev_hint = prev_snaps
                        .iter()
                        .find(|p| p.platform == snap.platform && p.pool_id == snap.pool_id)
                        .and_then(|p| p.account_hint.clone());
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

    async fn run_intel_cycle_inner(&self) -> Vec<IntelItem> {
        let now = now_ts();
        let settings = self.settings();
        if !settings.tokenusage_enabled {
            let mut rt = self.runtime.lock().unwrap();
            rt.last_intel_cycle_at = Some(now);
            rt.intel_error = Some("情报源已在设置中关闭".into());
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

pub fn build_dashboard(state: &AppState) -> Dashboard {
    let now = now_ts();
    let settings = state.settings();
    let rt = state.runtime.lock().unwrap().clone();
    let mut pools_out: Vec<PoolView> = Vec::new();
    let recent_since = now - 24 * 3600;

    let latest_intel = state.store.list_intel(None, false, 200);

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
            let samples = state.store.samples(&snap.platform, &snap.pool_id, &w.kind, recent_since);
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

        // 近 48 小时内的官方公告 → 平台卡片提醒
        let intel_alert = latest_intel
            .iter()
            .find(|it| it.platform == snap.platform && it.posted_at >= now - 48 * 3600)
            .cloned();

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
        intel_latest: latest_intel.into_iter().take(6).collect(),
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
    pub days_of_history: Vec<i64>,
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
    let samples_all = state.store.samples(&snap.platform, &snap.pool_id, &w.kind, now - 60 * 86400);
    let pts: Vec<SamplePoint> = samples_all
        .iter()
        .filter(|s| s.captured_at >= now - 24 * 3600)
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
        .list_events(Some(&snap.platform), 50)
        .into_iter()
        .filter(|e| e.pool_id == snap.pool_id && (e.window_kind.is_none() || e.window_kind.as_deref() == Some(w.kind.as_str())))
        .collect();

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
        days_of_history: vec![],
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
}
