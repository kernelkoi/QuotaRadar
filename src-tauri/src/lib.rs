mod autostart;
mod commands;
mod engine;
mod events;
mod intelligence;
mod local_time;
mod log;
mod models;
mod planner;
mod providers;
mod quota_history;
mod scheduler;
mod storage;
mod traffic;

use engine::AppState;
use std::sync::Arc;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Theme};
use tauri_plugin_notification::NotificationExt;

// 系统托盘图标：浅色任务栏用品牌主色 #D97757，深色任务栏用 #FCFCFB（透明底，均为 64×64）
const TRAY_ICON_LIGHT: Image<'static> = tauri::include_image!("./icons/tray-light.png");
const TRAY_ICON_DARK: Image<'static> = tauri::include_image!("./icons/tray-dark.png");

fn tray_icon_for(theme: Theme) -> Image<'static> {
    match theme {
        Theme::Light => TRAY_ICON_LIGHT,
        _ => TRAY_ICON_DARK,
    }
}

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
                    // 有未读情报时才提示，避免每次刷新都弹一条「0 条未读」
                    let unread = st.store.unread_count();
                    if unread > 0 && st.settings().notifications.enabled {
                        let _ = app2
                            .notification()
                            .builder()
                            .title("QuotaRadar")
                            .body(format!("刷新完成，当前有 {unread} 条未读重置情报"))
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
    // 托盘图标跟随系统任务栏主题（浅色任务栏 → 品牌色；深色任务栏 → 浅色）
    let system_theme = app
        .get_webview_window("main")
        .and_then(|w| w.theme().ok())
        .unwrap_or(Theme::Dark);
    builder = builder.icon(tray_icon_for(system_theme));
    builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 由开机自启拉起时窗口保持隐藏，只在托盘里运行（见 autostart 模块）
    let at_login = autostart::launched_at_login();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app);
        }))
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| {
            // 窗口在配置里默认不可见：平时启动在这里显示，登录自启则留在托盘
            if !at_login {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                }
            }
            let dir = app.path().app_data_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            // 先初始化日志，后续启动阶段的失败都能落盘（release 构建没有控制台）
            log::init(&dir.join("quotaradar.log"));
            log::info!("QuotaRadar {} 启动", env!("CARGO_PKG_VERSION"));
            // 数据库放到 LocalAppData（不属于漫游/同步目录），避免同步/备份/漫游工具在写入时触碰库文件导致损坏；
            // 首次运行时从旧的 Roaming 位置迁移既有数据。
            let db_dir = app.path().app_local_data_dir().unwrap_or_else(|_| dir.clone());
            let db_path = storage::prepare_db_path(&db_dir, &dir);
            let store = match storage::Store::open(&db_path) {
                Ok(s) => s,
                Err(e) => {
                    log::warning!("无法打开数据库 {}：{e}", db_path.display());
                    return Err(format!("无法打开数据库 {}：{e}", db_path.display()).into());
                }
            };
            let state = AppState::new(store);
            app.manage(state.clone());
            // 开机自启以已保存的设置为准：每次启动对齐一次，程序移动 / 重装后登记的启动命令失效也能自动修复
            let name = autostart::app_name(&app.config().identifier);
            if let Err(e) = autostart::sync(&name, state.settings().autostart) {
                log::warning!("{e}");
            }
            setup_tray(app.handle())?;
            scheduler::spawn(app.handle().clone(), state);
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // 关闭窗口时隐藏到托盘，后台继续调度
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                let _ = window.hide();
            }
            // 系统浅色/深色切换时更新托盘图标
            tauri::WindowEvent::ThemeChanged(theme) => {
                if let Some(tray) = window.app_handle().tray_by_id("main-tray") {
                    let _ = tray.set_icon(Some(tray_icon_for(*theme)));
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_dashboard,
            commands::refresh_now,
            commands::get_planner,
            commands::get_history,
            commands::start_reset_card_plan,
            commands::stop_reset_card_plan,
            commands::get_intel,
            commands::mark_intel_read,
            commands::get_settings,
            commands::save_settings,
            commands::set_theme,
            commands::open_external,
            commands::get_traffic_overview,
            commands::get_quota_daily,
        ])
        .build(tauri::generate_context!())
        .expect("启动 QuotaRadar 失败");
    app.run(|app_handle, event| {
        // 退出前把 WAL 合并回主库并截断，减少下次异常启动时的恢复风险。
        if let tauri::RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<std::sync::Arc<AppState>>() {
                state.store.checkpoint();
                crate::log::info!("退出前已把 WAL 合并回主库");
            }
        }
    });
}
