use crate::engine::{now_ts, AppState, Notice};
use crate::models::IntelItem;
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;

pub fn notify(app: &AppHandle, title: &str, body: &str) {
    let _ = app.notification().builder().title(title).body(body).show();
}

/// 统一派发异常通知：调度、手动刷新、托盘与保存设置触发的采集都走这里，遵守通知开关。
pub fn dispatch_anomaly_notices(app: &AppHandle, state: &AppState, notices: &[Notice]) {
    let prefs = state.settings().notifications;
    if !prefs.enabled || !prefs.anomaly {
        return;
    }
    for n in notices {
        notify(app, &n.title, &n.body);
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

/// 轻量后台调度：按设置的间隔执行额度采集与情报采集，并在有新情报/异常时发系统通知。
/// 窗口隐藏到托盘后仍继续运行。
pub fn spawn(app: AppHandle, state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        // 启动后立即执行第一轮采集（不消耗额度，均为只读状态查询）
        loop {
            if let Some(notices) = state.run_provider_cycle_if_due().await {
                dispatch_anomaly_notices(&app, &state, &notices);
                let _ = app.emit("qr://updated", ());
            }
            if let Some(new_items) = state.run_intel_cycle_if_due().await {
                dispatch_intel_notices(&app, &state, &new_items);
                let _ = app.emit("qr://updated", ());
            }

            // 计算下一次唤醒时间：直接睡到下一个到期点；设置变化由 state.wake 唤醒
            let now = now_ts();
            let settings = state.settings();
            let (last_p, last_i, recheck) = {
                let rt = state.runtime.lock().unwrap();
                (rt.last_provider_cycle_at, rt.last_intel_cycle_at, rt.recheck_at)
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
            let next = next.unwrap_or(now + 60);
            let wait = (next - now).clamp(1, 240 * 60) as u64;
            crate::engine::sleep_or_wake(&state, wait).await;
        }
    });
}
