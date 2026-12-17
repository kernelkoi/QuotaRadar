use crate::engine::{now_ts, AppState};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;

pub fn notify(app: &AppHandle, title: &str, body: &str) {
    let _ = app.notification().builder().title(title).body(body).show();
}

/// 轻量后台调度：按设置的间隔执行额度采集与情报采集，并在有新情报/异常时发系统通知。
/// 窗口隐藏到托盘后仍继续运行。
pub fn spawn(app: AppHandle, state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        crate::engine::sleep_or_wake(&state, 1).await;
        loop {
            let settings = state.settings();

            let (last_p, last_i, recheck) = {
                let rt = state.runtime.lock().unwrap();
                (rt.last_provider_cycle_at, rt.last_intel_cycle_at, rt.recheck_at)
            };
            let now = now_ts();
            let provider_due = last_p
                .map(|t| now - t >= settings.refresh_provider_minutes as i64 * 60)
                .unwrap_or(true)
                || recheck.map(|t| now >= t).unwrap_or(false);
            let intel_due = last_i
                .map(|t| now - t >= settings.refresh_intel_minutes as i64 * 60)
                .unwrap_or(true);

            if provider_due {
                let notices = state.run_provider_cycle().await;
                if settings.notifications.enabled && settings.notifications.anomaly {
                    for n in &notices {
                        notify(&app, &n.title, &n.body);
                    }
                }
                let _ = app.emit("qr://updated", ());
            }
            if intel_due {
                let new_items = state.run_intel_cycle().await;
                if settings.notifications.enabled && settings.notifications.intel_new {
                    for it in &new_items {
                        let body: String = it.summary.chars().take(110).collect();
                        notify(&app, &format!("QuotaRadar · {}", it.title), &body);
                    }
                }
                let _ = app.emit("qr://updated", ());
            }

            // 计算下一次唤醒时间
            let now = now_ts();
            let (last_p, last_i, recheck) = {
                let rt = state.runtime.lock().unwrap();
                (rt.last_provider_cycle_at, rt.last_intel_cycle_at, rt.recheck_at)
            };
            let mut next = now + 20;
            if let Some(t) = last_p {
                next = next.min(t + settings.refresh_provider_minutes as i64 * 60);
            }
            if let Some(t) = last_i {
                next = next.min(t + settings.refresh_intel_minutes as i64 * 60);
            }
            if let Some(t) = recheck {
                next = next.min(t);
            }
            let wait = (next - now).clamp(1, 30) as u64;
            crate::engine::sleep_or_wake(&state, wait).await;
        }
    });
}
