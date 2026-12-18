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
    let (notices, new_items) = state.refresh_now().await;
    crate::scheduler::dispatch_anomaly_notices(&app, &state, &notices);
    crate::scheduler::dispatch_intel_notices(&app, &state, &new_items);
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
pub fn mark_intel_read(app: AppHandle, state: State<'_, Arc<AppState>>, uid: Option<String>, platform: Option<String>) {
    state.store.mark_intel_read(uid.as_deref(), platform.as_deref());
    let _ = app.emit("qr://updated", ());
}

#[tauri::command]
pub fn get_settings(state: State<'_, Arc<AppState>>) -> Settings {
    state.settings()
}

#[tauri::command]
pub async fn save_settings(app: AppHandle, state: State<'_, Arc<AppState>>, settings: Settings) -> Result<Settings, String> {
    let prev = state.settings();
    let saved = state.update_settings(settings);
    // 只有影响采集的设置变化才触发后台采集；仅改策略/通知/主题时不重复请求平台与情报源
    let provider_changed = prev.codex_enabled != saved.codex_enabled
        || prev.agy_mode != saved.agy_mode
        || prev.agy_manual != saved.agy_manual
        || prev.refresh_provider_minutes != saved.refresh_provider_minutes;
    let intel_changed = prev.tokenusage_enabled != saved.tokenusage_enabled
        || prev.refresh_intel_minutes != saved.refresh_intel_minutes;
    // 立即返回，不阻塞界面；采集在后台进行，完成后推送更新
    state.wake.notify_one();
    let _ = app.emit("qr://updated", ());
    if !provider_changed && !intel_changed {
        return Ok(saved);
    }
    let state = state.inner().clone();
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let (notices, new_items) = match (provider_changed, intel_changed) {
            (true, true) => state.refresh_now().await,
            (true, false) => (state.run_provider_cycle().await, Vec::new()),
            (false, true) => (Vec::new(), state.run_intel_cycle().await),
            (false, false) => (Vec::new(), Vec::new()),
        };
        crate::scheduler::dispatch_anomaly_notices(&app2, &state, &notices);
        crate::scheduler::dispatch_intel_notices(&app2, &state, &new_items);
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

/// 校验待打开的外部链接：仅允许 https、长度受限、仅可打印 ASCII 且不含空白与引号。
fn validate_external_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") || url.len() > 500 || url.len() <= "https://".len() {
        return Err("仅支持打开 https 链接".into());
    }
    if !url.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Err("链接包含非法字符".into());
    }
    if url.contains(['"', '\'', '`', '\\']) {
        return Err("链接包含非法字符".into());
    }
    Ok(())
}

/// 用系统默认浏览器打开外部链接（仅允许 https）。
/// 直接以参数方式启动浏览器打开器，不经过 cmd/sh，避免 URL 中的元字符被解释为命令。
#[tauri::command]
pub fn open_external(url: String) -> Result<(), String> {
    validate_external_url(&url)?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer.exe")
            .arg(&url)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .map_err(|e| format!("打开链接失败：{e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(&url).spawn().map_err(|e| format!("打开链接失败：{e}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open").arg(&url).spawn().map_err(|e| format!("打开链接失败：{e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_external_url;

    #[test]
    fn external_url_validation() {
        assert!(validate_external_url("https://tokenusage.dev/resets").is_ok());
        assert!(validate_external_url("https://x.com/i/status/123?a=1&b=2").is_ok());
        assert!(validate_external_url("http://tokenusage.dev/resets").is_err());
        // 不再经过 shell，& 等元字符不会被执行；仅作为普通 URL 字符
        assert!(validate_external_url("https://x.com/a&calc.exe").is_ok());
        assert!(validate_external_url("https://x.com/a\" b").is_err());
        assert!(validate_external_url("https://x.com/中文").is_err());
        assert!(validate_external_url("https://").is_err());
        assert!(validate_external_url(&format!("https://x.com/{}", "a".repeat(600))).is_err());
    }
}
