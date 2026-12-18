mod commands;
mod engine;
mod events;
mod intelligence;
mod models;
mod planner;
mod providers;
mod scheduler;
mod storage;

use engine::AppState;
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
    // 从托盘打开窗口时刷新一次额度；15 秒内刚采集过则跳过，避免重复请求。
    // 只刷新额度采集，情报源仍由调度器按 refresh_intel_minutes 间隔拉取，避免绕过频率限制。
    // 使用 try_state：单实例回调可能早于状态初始化，避免此时 panic。
    let Some(st) = app.try_state::<Arc<AppState>>().map(|s| s.inner().clone()) else {
        return;
    };
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let due = {
            let rt = st.runtime.lock().unwrap();
            rt.last_provider_cycle_at
                .map(|t| engine::now_ts() - t >= 15)
                .unwrap_or(true)
        };
        if due {
            let notices = st.run_provider_cycle().await;
            crate::scheduler::dispatch_anomaly_notices(&app2, &st, &notices);
            let _ = app2.emit("qr://updated", ());
        }
    });
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?;
    let refresh = MenuItem::with_id(app, "refresh", "立即刷新", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 QuotaRadar", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &refresh, &quit])?;
    let mut builder = TrayIconBuilder::with_id("main-tray")
        .tooltip("QuotaRadar — AI 额度与重置情报")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id().as_ref() {
            "show" => show_main(app),
            "refresh" => {
                let app2 = app.clone();
                let st = app.state::<Arc<AppState>>().inner().clone();
                tauri::async_runtime::spawn(async move {
                    let (notices, new_items) = st.refresh_now().await;
                    crate::scheduler::dispatch_anomaly_notices(&app2, &st, &notices);
                    crate::scheduler::dispatch_intel_notices(&app2, &st, &new_items);
                    let _ = app2.emit("qr://updated", ());
                    if st.settings().notifications.enabled {
                        let n = st.store.unread_count();
                        let _ = app2
                            .notification()
                            .builder()
                            .title("QuotaRadar")
                            .body(format!("刷新完成，当前有 {n} 条未读重置情报"))
                            .show();
                    }
                });
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app);
        }))
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let dir = app.path().app_data_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            let db_path = dir.join("quotaradar.db");
            let store = storage::Store::open(&db_path).map_err(|e| format!("无法打开数据库 {}：{e}", db_path.display()))?;
            let state = AppState::new(store);
            app.manage(state.clone());
            setup_tray(app.handle())?;
            scheduler::spawn(app.handle().clone(), state);
            Ok(())
        })
        .on_window_event(|window, event| {
            // 关闭窗口时隐藏到托盘，后台继续调度
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_dashboard,
            commands::refresh_now,
            commands::get_planner,
            commands::get_intel,
            commands::mark_intel_read,
            commands::get_settings,
            commands::save_settings,
            commands::set_theme,
            commands::open_external,
        ])
        .run(tauri::generate_context!())
        .expect("启动 QuotaRadar 失败");
}
