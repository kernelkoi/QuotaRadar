use crate::engine::{build_dashboard, build_planner_view, AppState, Dashboard, PlannerView};
use crate::models::{IntelItem, Settings};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

#[tauri::command]
pub fn get_dashboard(state: State<'_, Arc<AppState>>) -> Dashboard {
    build_dashboard(&state)
}

#[tauri::command]
pub async fn refresh_now(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state.refresh_now().await;
    let _ = app.emit("qr://updated", ());
    Ok(())
}

#[tauri::command]
pub fn get_planner(state: State<'_, Arc<AppState>>, platform: String, pool_id: String, window_kind: String) -> Result<PlannerView, String> {
    build_planner_view(&state, &platform, &pool_id, &window_kind)
}

#[tauri::command]
pub fn get_intel(state: State<'_, Arc<AppState>>, platform: Option<String>, unread_only: bool) -> Vec<IntelItem> {
    state.store.list_intel(platform.as_deref(), unread_only, 200)
}

#[tauri::command]
pub fn mark_intel_read(app: AppHandle, state: State<'_, Arc<AppState>>, uid: Option<String>) {
    state.store.mark_intel_read(uid.as_deref());
    let _ = app.emit("qr://updated", ());
}

#[tauri::command]
pub fn get_settings(state: State<'_, Arc<AppState>>) -> Settings {
    state.settings()
}

#[tauri::command]
pub async fn save_settings(app: AppHandle, state: State<'_, Arc<AppState>>, settings: Settings) -> Result<Settings, String> {
    let saved = state.update_settings(settings);
    // 立即返回，不阻塞界面；采集在后台进行，完成后推送更新
    state.wake.notify_one();
    let _ = app.emit("qr://updated", ());
    let state = state.inner().clone();
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        state.run_provider_cycle().await;
        let _ = app2.emit("qr://updated", ());
    });
    Ok(saved)
}

/// 仅切换主题：只写设置，不触发采集，立即生效。
#[tauri::command]
pub fn set_theme(app: AppHandle, state: State<'_, Arc<AppState>>, theme: String) -> Result<Settings, String> {
    let mut s = state.settings();
    s.theme = if matches!(theme.as_str(), "system" | "light" | "dark") { theme } else { "system".into() };
    let saved = state.update_settings(s);
    let _ = app.emit("qr://updated", ());
    Ok(saved)
}

#[tauri::command]
pub fn set_temp_boost(app: AppHandle, state: State<'_, Arc<AppState>>, pool_id: String, enabled: bool) -> Result<Settings, String> {
    let mut s = state.settings();
    let entry = s.plans.entry(pool_id).or_insert_with(crate::planner::default_plan);
    entry.temp_boost = enabled;
    let saved = state.update_settings(s);
    let _ = app.emit("qr://updated", ());
    Ok(saved)
}

/// 用系统默认浏览器打开外部链接（仅允许 https）。
#[tauri::command]
pub fn open_external(url: String) -> Result<(), String> {
    if !url.starts_with("https://") || url.len() > 500 || url.contains(['"', '\'', ' ', '\r', '\n']) {
        return Err("仅支持打开 https 链接".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &url])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .map_err(|e| format!("打开链接失败：{e}"))?;
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("xdg-open").arg(&url).spawn().map_err(|e| format!("打开链接失败：{e}"))?;
    }
    Ok(())
}
