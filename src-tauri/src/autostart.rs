//! 开机自启：登录后在后台启动并驻留托盘，后台采集不因没手动打开程序而中断。
//!
//! Windows 下登记的是当前用户的注册表项 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//!（值名为应用名，内容为带引号的程序路径加 `--autostart`），不需要管理员权限。
//! 以设置里的 `autostart` 为准：保存设置时先同步系统、成功才落库；启动时做一次对齐（见 [`sync`]）。

use auto_launch::{AutoLaunch, AutoLaunchBuilder};

/// 登录启动时带上的参数：带上它启动时窗口保持隐藏，只在托盘里运行。
pub const LAUNCH_ARG: &str = "--autostart";

#[cfg(target_os = "windows")]
use auto_launch::WindowsEnableMode;
#[cfg(target_os = "windows")]
const RUN_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";

/// 正式版的 bundle identifier；其他标识（开发 / 验证实例）的自启项另起名称，互不覆盖。
const RELEASE_IDENTIFIER: &str = "dev.quotaradar.app";

/// 自启项名称：正式版为 QuotaRadar，其余带上标识以示区分。
pub fn app_name(identifier: &str) -> String {
    if identifier == RELEASE_IDENTIFIER {
        "QuotaRadar".to_string()
    } else {
        format!("QuotaRadar [{identifier}]")
    }
}

/// 本次进程是否由开机自启拉起。
pub fn launched_at_login() -> bool {
    std::env::args().skip(1).any(|a| a == LAUNCH_ARG)
}

fn manager(name: &str) -> Result<AutoLaunch, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法确定程序所在路径：{e}"))?;
    let mut builder = AutoLaunchBuilder::new();
    builder
        .set_app_name(name)
        .set_app_path(&exe.display().to_string())
        .set_args(&[LAUNCH_ARG]);
    // 只登记当前用户：不尝试需要管理员权限的系统级项
    #[cfg(target_os = "windows")]
    builder.set_windows_enable_mode(WindowsEnableMode::CurrentUser);
    builder.build().map_err(|e| format!("无法初始化开机自启：{e}"))
}

fn run(manager: &AutoLaunch, enabled: bool) -> Result<(), String> {
    let action = if enabled { "注册" } else { "取消" };
    let result = if enabled { manager.enable() } else { manager.disable() };
    result.map_err(|e| format!("{action}开机自启失败：{e}"))
}

/// 登记或取消自启项（用户在设置里切换开关时调用）。
pub fn apply(name: &str, enabled: bool) -> Result<(), String> {
    run(&manager(name)?, enabled)
}

/// 启动时把系统里的自启项对齐到设置：
/// - 设置为关：删除登记项（本来就没有则不写注册表）；
/// - 设置为开：登记项缺失，或指向的程序路径 / 启动参数与当前不一致（程序移动、重装、升级）时重新登记。
///
/// 登记项完好时不碰它：用户在任务管理器里禁用了本程序的自启，不会被每次启动悄悄改回。
/// 路径变化需要重写登记命令时也只改 Run 值，不调用 enable()——enable() 会把
/// `Explorer\StartupApproved\Run` 重写成启用状态，覆盖任务管理器里的禁用。
pub fn sync(name: &str, enabled: bool) -> Result<(), String> {
    let m = manager(name)?;
    // 已经一致的情况：非 Windows 平台只能看「是否已启用」
    #[cfg(not(target_os = "windows"))]
    {
        if m.is_enabled().map_err(|e| format!("读取开机自启状态失败：{e}"))? == enabled {
            return Ok(());
        }
        return run(&m, enabled);
    }
    #[cfg(target_os = "windows")]
    {
        let registered = registered_command(name)?;
        let exe = std::env::current_exe().map_err(|e| format!("无法确定程序所在路径：{e}"))?;
        let exe_path = exe.display().to_string();
        match (&registered, enabled) {
            (None, false) => Ok(()),
            (Some(cmd), true) if command_matches(cmd, &exe_path) => Ok(()),
            // 程序移动 / 重装 / 升级：只更新 Run 命令，保留 StartupApproved 里的启用/禁用状态
            (Some(_), true) => update_run_command(name, &exe_path),
            _ => run(&m, enabled),
        }
    }
}

/// 仅更新当前用户 Run 项里的启动命令，不触碰 StartupApproved。
#[cfg(target_os = "windows")]
fn update_run_command(name: &str, exe: &str) -> Result<(), String> {
    let cmd = format!("\"{exe}\" {LAUNCH_ARG}");
    windows_registry::CURRENT_USER
        .create(RUN_KEY)
        .and_then(|key| key.set_string(name, &cmd))
        .map_err(|e| format!("更新开机自启登记失败：{e}"))
}

/// 当前用户 Run 项里登记的启动命令；没有登记时为 None。
#[cfg(target_os = "windows")]
fn registered_command(name: &str) -> Result<Option<String>, String> {
    // ERROR_FILE_NOT_FOUND：Run 项或其中的值不存在
    const ERROR_FILE_NOT_FOUND: i32 = 0x8007_0002_u32 as i32;
    match windows_registry::CURRENT_USER.open(RUN_KEY).and_then(|k| k.get_string(name)) {
        Ok(cmd) => Ok(Some(cmd)),
        Err(e) if e.code().0 == ERROR_FILE_NOT_FOUND => Ok(None),
        Err(e) => Err(format!("读取开机自启登记失败：{e}")),
    }
}

/// 登记的启动命令是否就是「当前程序路径 + `--autostart`」。
/// 登记形如 `"C:\路径\quotaradar.exe" --autostart`；路径不含空格的旧登记可能没有引号。
#[cfg(target_os = "windows")]
fn command_matches(cmd: &str, exe: &str) -> bool {
    let cmd = cmd.trim();
    let (path, rest) = match cmd.strip_prefix('"') {
        Some(after) => match after.find('"') {
            Some(end) => (&after[..end], &after[end + 1..]),
            None => return false,
        },
        None => match cmd.find(' ') {
            Some(i) => (&cmd[..i], &cmd[i..]),
            None => (cmd, ""),
        },
    };
    // Windows 路径不区分大小写
    path.eq_ignore_ascii_case(exe) && rest.split_whitespace().any(|a| a == LAUNCH_ARG)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_name_separates_non_release_identifiers() {
        assert_eq!(app_name("dev.quotaradar.app"), "QuotaRadar");
        assert_eq!(app_name("dev.quotaradar.app.review"), "QuotaRadar [dev.quotaradar.app.review]");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn command_matches_current_exe_with_launch_arg() {
        let exe = r"C:\Users\Lenovo\AppData\Local\QuotaRadar\quotaradar.exe";
        assert!(command_matches(r#""C:\Users\Lenovo\AppData\Local\QuotaRadar\quotaradar.exe" --autostart"#, exe));
        // 大小写不敏感
        assert!(command_matches(r#""c:\users\lenovo\appdata\local\quotaradar\QUOTARADAR.exe" --autostart"#, exe));
        // 旧登记没有引号
        assert!(command_matches(r#"C:\Users\Lenovo\AppData\Local\QuotaRadar\quotaradar.exe --autostart"#, exe));
        // 多余空白
        assert!(command_matches(r#""C:\Users\Lenovo\AppData\Local\QuotaRadar\quotaradar.exe"   --autostart  "#, exe));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn command_mismatches_other_path_or_missing_arg() {
        let exe = r"C:\Users\Lenovo\AppData\Local\QuotaRadar\quotaradar.exe";
        // 程序移动 / 重装后路径变了
        assert!(!command_matches(r#""E:\code_project\target\release\quotaradar.exe" --autostart"#, exe));
        // 旧版本登记时没有启动参数
        assert!(!command_matches(r#""C:\Users\Lenovo\AppData\Local\QuotaRadar\quotaradar.exe""#, exe));
        assert!(!command_matches(r#""C:\Users\Lenovo\AppData\Local\QuotaRadar\quotaradar.exe" --minimized"#, exe));
        // 引号不完整
        assert!(!command_matches(r#""C:\Users\Lenovo\AppData\Local\QuotaRadar\quotaradar.exe --autostart"#, exe));
        // 路径是另一个文件（前缀相同）
        assert!(!command_matches(r#""C:\Users\Lenovo\AppData\Local\QuotaRadar\quotaradar.exe.bak" --autostart"#, exe));
    }
}
