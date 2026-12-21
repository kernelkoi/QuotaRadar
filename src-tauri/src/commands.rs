use crate::engine::{build_dashboard, build_history_view, build_planner_view, start_card_plan, stop_card_plan, AppState, Dashboard, HistoryView, PlannerView};
use crate::models::{IntelItem, Settings};
use crate::planner::PlanAnchor;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

// 查询与落库类命令一律声明为 async：非异步命令会在主线程内联执行，SQLite 查询/事务提交
// 会阻塞窗口消息循环（见 tauri::command 的 async 选项）。函数体本身仍是同步的。
#[tauri::command(async)]
pub fn get_dashboard(state: State<'_, Arc<AppState>>) -> Dashboard {
    build_dashboard(&state)
}

#[tauri::command]
pub async fn refresh_now(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let (notices, new_items) = state.refresh_now().await;
    crate::scheduler::dispatch_anomaly_notices(&app, &state, &notices);
    crate::scheduler::dispatch_intel_notices(&app, &state, &new_items);
    let _ = app.emit("qr://updated", ());
    // 每日明细同样按 5 分钟节流在后台拉取，完成后通知详情页重读数据库
    let quota_state = state.inner().clone();
    let quota_app = app.clone();
    tauri::async_runtime::spawn(async move {
        if crate::quota_history::sync_quota_history_if_due(&quota_state.store).await {
            let _ = quota_app.emit("qr://quota-daily", ());
        }
    });
    Ok(())
}

#[tauri::command(async)]
pub fn get_planner(state: State<'_, Arc<AppState>>, platform: String, pool_id: String, window_kind: String) -> Result<PlannerView, String> {
    build_planner_view(&state, &platform, &pool_id, &window_kind)
}

/// 「近 N 天」跨周期历史：只在规划图切到该视图时按需拉取，不随每次采集刷新。
#[tauri::command(async)]
pub fn get_history(state: State<'_, Arc<AppState>>, platform: String, pool_id: String, window_kind: String) -> Result<HistoryView, String> {
    build_history_view(&state, &platform, &pool_id, &window_kind)
}

/// 用户在额度详情页主动启用「按重置卡规划」：以当前剩余为基线、卡过期时间为计划截止。
/// 只重算计划曲线，不兑换重置卡。
#[tauri::command(async)]
pub fn start_reset_card_plan(state: State<'_, Arc<AppState>>, platform: String, pool_id: String, window_kind: String) -> Result<PlanAnchor, String> {
    start_card_plan(&state, &platform, &pool_id, &window_kind)
}

#[tauri::command(async)]
pub fn stop_reset_card_plan(state: State<'_, Arc<AppState>>, platform: String, pool_id: String, window_kind: String) -> Result<(), String> {
    stop_card_plan(&state, &platform, &pool_id, &window_kind)
}

#[tauri::command(async)]
pub fn get_intel(state: State<'_, Arc<AppState>>, platform: Option<String>, unread_only: bool) -> Vec<IntelItem> {
    state.store.list_intel(platform.as_deref(), unread_only, 200)
}

/// 标记已读并返回最新未读数。不广播 qr://updated：调用方用返回值就地更新角标，
/// 避免为一次已读状态变化重建整份 dashboard。
#[tauri::command(async)]
pub fn mark_intel_read(state: State<'_, Arc<AppState>>, uid: Option<String>, platform: Option<String>) -> i64 {
    state.store.mark_intel_read(uid.as_deref(), platform.as_deref());
    state.store.unread_count()
}

#[tauri::command(async)]
pub fn get_traffic_overview(state: State<'_, Arc<AppState>>) -> crate::traffic::TrafficOverview {
    state.traffic_overview()
}

/// 机场套餐每日额度历史：只读本机 SQLite 缓存，界面查询不再等待网络。
/// 面板拉取由后台调度与手动刷新在到期时执行，完成后通过 `qr://quota-daily` 通知界面重读。
#[tauri::command(async)]
pub fn get_quota_daily(
    state: State<'_, Arc<AppState>>,
) -> Result<crate::quota_history::QuotaDailyView, String> {
    let error = crate::quota_history::last_error(&state.store);
    Ok(crate::quota_history::build_quota_daily(&state.store, error))
}

#[tauri::command(async)]
pub fn get_settings(state: State<'_, Arc<AppState>>) -> Settings {
    state.settings()
}

#[tauri::command]
pub async fn save_settings(app: AppHandle, state: State<'_, Arc<AppState>>, mut settings: Settings) -> Result<Settings, String> {
    let prev = state.settings();
    // 开机自启先同步系统、成功后才保存：注册失败时不留下「设置已开、系统里却没登记」的状态
    if settings.autostart != prev.autostart {
        crate::autostart::apply(&crate::autostart::app_name(&app.config().identifier), settings.autostart)?;
    }
    let saved = state.patch_settings(|s| {
        // 主题只由 set_theme 修改：保留当前已保存的主题，表单里的主题副本不参与保存，
        // 避免刚切换主题后立刻保存设置时被旧副本写回去
        settings.theme = s.theme.clone();
        *s = settings;
    });
    // 只有影响采集的设置变化才触发后台采集；仅改策略/通知/主题时不重复请求平台与情报源。
    // 采集交给调度器立即执行，而不是在这里另起一轮：与定时周期共用同一把锁和同一套退避 / 通知逻辑，
    // 也避免恰逢定时到期时连续采集两次。设置已生效，界面先按新设置刷新。
    {
        let mut rt = state.runtime.lock().unwrap();
        if prev.codex_enabled != saved.codex_enabled
            || prev.agy_mode != saved.agy_mode
            || prev.agy_manual != saved.agy_manual
            || prev.refresh_provider_minutes != saved.refresh_provider_minutes
            || prev.clash_quota_enabled != saved.clash_quota_enabled
            || prev.clash_config_dir != saved.clash_config_dir
        {
            rt.force_provider_cycle = true;
        }
        if prev.tokenusage_enabled != saved.tokenusage_enabled || prev.refresh_intel_minutes != saved.refresh_intel_minutes {
            rt.force_intel_cycle = true;
        }
    }
    state.wake.notify_one();
    let _ = app.emit("qr://updated", ());
    Ok(saved)
}

/// 仅切换主题：只写设置，不触发采集、不广播更新（界面已先行切换，设置页表单也不依赖这份主题）。
/// 主题只由本命令修改；`save_settings` 提交的整份设置不覆盖主题（见其中的说明）。
#[tauri::command(async)]
pub fn set_theme(state: State<'_, Arc<AppState>>, theme: String) -> Result<Settings, String> {
    let saved = state.patch_settings(|s| {
        s.theme = if matches!(theme.as_str(), "light" | "dark") { theme.clone() } else { "light".into() };
    });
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
#[tauri::command(async)]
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
