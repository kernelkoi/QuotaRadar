use crate::engine::{now_ts, AppState, Notice};
use crate::models::IntelItem;
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;

pub fn notify(app: &AppHandle, title: &str, body: &str) {
    let _ = app.notification().builder().title(title).body(body).show();
}

/// 统一派发额度事件通知：调度、手动刷新、托盘与保存设置触发的采集都走这里，遵守通知开关。
/// 周期重置（含 5 小时额度重置）走 reset 开关，其余异常走 anomaly 开关。
pub fn dispatch_anomaly_notices(app: &AppHandle, state: &AppState, notices: &[Notice]) {
    let prefs = state.settings().notifications;
    if !prefs.enabled {
        return;
    }
    for n in notices {
        let allowed = if n.kind == "reset" { prefs.reset } else { prefs.anomaly };
        if allowed {
            notify(app, &n.title, &n.body);
        }
    }
}

/// 统一派发新情报通知，遵守通知开关；首次同步的历史消息由 engine 标记已读，不会进入 new_items。
pub fn dispatch_intel_notices(app: &AppHandle, state: &AppState, items: &[IntelItem]) {
    let prefs = state.settings().notifications;
    if !prefs.enabled || !prefs.intel_new {
        return;
    }
    for it in items {
        let body: String = it.summary.chars().take(110).collect();
        notify(app, &format!("QuotaRadar · {}", it.title), &body);
    }
}

/// 完整性检查间隔。会话通常持续数天，只在启动时检查的话，运行中出现的损坏要等到下次启动才会被发现。
const INTEGRITY_CHECK_INTERVAL_SECS: i64 = 6 * 3600;

/// 数据库完整性检查：结论写入运行时状态供界面提示。未通过时记日志，并在通知开关打开时发一次系统通知
/// （同一问题每个会话只通知一次）。检查在阻塞线程上执行。
async fn run_integrity_check(app: &AppHandle, state: &Arc<AppState>, startup: bool) {
    let st = Arc::clone(state);
    let mut verdict = match tauri::async_runtime::spawn_blocking(move || st.store.quick_check()).await {
        Ok(v) => v,
        Err(e) => Err(format!("检查任务异常结束：{e}")),
    };
    // 未通过且问题只出在流量表 / 其索引时先自愈：流量表是可丢弃的采样数据，直接重建并 REINDEX，再复查一次。
    // 其他表（额度历史 / 情报 / 设置）的损坏不能靠删流量表掩盖，保留错误让界面提示用户备份。
    let traffic_bad = if verdict.is_err() {
        let st_check = Arc::clone(state);
        tauri::async_runtime::spawn_blocking(move || !st_check.store.traffic_tables_healthy())
            .await
            .unwrap_or(false)
    } else {
        false
    };
    if verdict.is_err() && !traffic_bad {
        if let Err(msg) = &verdict {
            crate::log::warning!("数据库完整性检查未通过（非流量表问题，不做自动重建）：{msg}");
        }
    }
    if traffic_bad {
        let st2 = Arc::clone(state);
        let healed = tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
            st2.store.repair_traffic_tables().map_err(|e| e.to_string())?;
            st2.store.quick_check()
        })
        .await;
        match healed {
            Ok(Ok(())) => {
                crate::log::info!("数据库完整性未通过，已自动重建流量表并重建索引后恢复");
                verdict = Ok(());
            }
            Ok(Err(still)) => crate::log::warning!("数据库自愈后仍未通过：{still}"),
            Err(e) => crate::log::warning!("数据库自愈任务异常结束：{e}"),
        }
    }
    let changed = state.set_db_integrity(verdict.clone());
    match &verdict {
        Ok(()) => {
            if startup {
                crate::log::info!("数据库完整性检查通过");
            }
        }
        Err(msg) => {
            crate::log::warning!("数据库完整性检查未通过：{msg}");
            if changed && state.settings().notifications.enabled {
                notify(app, "QuotaRadar · 数据库完整性检查未通过", "数据库仍存在损坏，请查看运行日志并备份 quotaradar.db");
            }
        }
    }
    if changed {
        let _ = app.emit("qr://updated", ());
    }
}

/// 轻量后台调度：按设置的间隔执行额度采集与情报采集，并在有新情报/异常时发系统通知。
/// 窗口隐藏到托盘后仍继续运行。
pub fn spawn(app: AppHandle, state: Arc<AppState>) {
    // 本机代理端口流量采样：固定 2 秒一次，尽量在短连接关闭前记录到域名归属；
    // 关闭时每 30 秒检查一次设置，打开后自动开始。
    {
        let st = Arc::clone(&state);
        let poll_secs = crate::traffic::TRAFFIC_POLL_SECS;
        tauri::async_runtime::spawn(async move {
            let mut last_err: Option<String> = None;
            loop {
                let settings = st.settings();
                if settings.traffic_enabled {
                    match st.sample_traffic().await {
                        Ok(()) => last_err = None,
                        Err(e) => {
                            if last_err.as_deref() != Some(e.as_str()) {
                                crate::log::warning!("流量采样失败：{e}");
                                last_err = Some(e);
                            }
                        }
                    }
                }
                let secs = if settings.traffic_enabled { poll_secs } else { 30 };
                tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
            }
        });
    }

    // 机场套餐每日明细：独立于额度采集循环按 5 分钟节流在后台拉取并写入本机库，
    // 界面只读数据库；有新数据（或新的失败状态）时通知详情页重读。
    {
        let st = Arc::clone(&state);
        let app_q = app.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                if st.settings().clash_quota_enabled
                    && crate::quota_history::sync_quota_history_if_due(&st.store).await
                {
                    let _ = app_q.emit("qr://quota-daily", ());
                }
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            }
        });
    }

    tauri::async_runtime::spawn(async move {
        // 先确认库是完好的，再开始写入
        run_integrity_check(&app, &state, true).await;
        let mut next_integrity_check = now_ts() + INTEGRITY_CHECK_INTERVAL_SECS;
        // 启动后立即执行第一轮采集（不消耗额度，均为只读状态查询）。
        // 每轮放在独立任务里执行：单轮内出现 panic 只会结束该任务，不会让整个调度循环永久停摆。
        loop {
            let a = app.clone();
            let s = Arc::clone(&state);
            let nic = next_integrity_check;
            match tauri::async_runtime::spawn(async move { cycle_once(a, s, nic).await }).await {
                Ok(v) => next_integrity_check = v,
                Err(e) => {
                    crate::log::warning!("调度循环本轮异常结束，5 秒后继续：{e}");
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
            }
        }
    });
}

/// 调度主循环的一轮：按需做完整性检查、到期采集、计算下次唤醒时间并等待。
/// 返回更新后的下次完整性检查时间，交给外层循环在 panic 隔离后继续使用。
async fn cycle_once(app: AppHandle, state: Arc<AppState>, mut next_integrity_check: i64) -> i64 {
    if now_ts() >= next_integrity_check {
        run_integrity_check(&app, &state, false).await;
        next_integrity_check = now_ts() + INTEGRITY_CHECK_INTERVAL_SECS;
    }
    if let Some(notices) = state.run_provider_cycle_if_due().await {
        dispatch_anomaly_notices(&app, &state, &notices);
        let _ = app.emit("qr://updated", ());
    }
    if let Some(new_items) = state.run_intel_cycle_if_due().await {
        dispatch_intel_notices(&app, &state, &new_items);
        let _ = app.emit("qr://updated", ());
    }

    // 计算下一次唤醒时间：直接睡到下一个到期点；设置变化由 state.wake 唤醒。
    // 瞬时网络错误会安排比常规间隔更早的 retry_at（见 engine::retry_delay_secs），
    // 所以也要把退避重试时间纳入唤醒点，不能只按 last_cycle + 间隔睡。
    let now = now_ts();
    let settings = state.settings();
    let (last_p, last_i, recheck, retries) = {
        let rt = state.runtime.lock().unwrap();
        let retries: Vec<i64> = rt.backoff.values().map(|b| b.retry_at).collect();
        (rt.last_provider_cycle_at, rt.last_intel_cycle_at, rt.recheck_at, retries)
    };
    let mut next: Option<i64> = None;
    let mut push = |t: i64| {
        next = Some(next.map(|n| n.min(t)).unwrap_or(t));
    };
    if let Some(t) = last_p {
        push(t + settings.refresh_provider_minutes as i64 * 60);
    }
    if let Some(t) = last_i {
        push(t + settings.refresh_intel_minutes as i64 * 60);
    }
    if let Some(t) = recheck {
        push(t);
    }
    for t in retries {
        push(t);
    }
    push(next_integrity_check);
    let next = next.unwrap_or(now + 60);
    let wait = (next - now).clamp(1, 240 * 60) as u64;
    crate::engine::sleep_or_wake(&state, wait).await;
    next_integrity_check
}
