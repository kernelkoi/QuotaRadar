//! 轻量滚动日志。release 构建没有控制台，`eprintln!` 的诊断信息用户完全看不到；
//! 这里把运行诊断（数据库错误、采集失败原因等）追加到应用数据目录下的 `quotaradar.log`，
//! 超过上限时轮转为一个 `.1` 备份。只记录运行诊断，不记录任何凭证。

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 单个日志文件的上限，超过后轮转
const MAX_BYTES: u64 = 512 * 1024;

struct Logger {
    file: Option<File>,
    path: PathBuf,
    written: u64,
}

static LOGGER: Mutex<Option<Logger>> = Mutex::new(None);

/// 初始化日志文件（应用启动时调用一次）。目录不可写时保持未初始化，诊断信息只进 stderr。
pub fn init(path: &Path) {
    let file = OpenOptions::new().create(true).append(true).open(path).ok();
    let written = file.as_ref().and_then(|f| f.metadata().ok()).map(|m| m.len()).unwrap_or(0);
    let mut logger = Logger { file, path: path.to_path_buf(), written };
    if logger.written >= MAX_BYTES {
        rotate(&mut logger);
    }
    if let Ok(mut guard) = LOGGER.lock() {
        *guard = Some(logger);
    }
}

/// 轮转：当前日志改名为 `<path>.1`（覆盖旧备份），再新建空文件。
/// 改名失败（文件被占用等）时继续写原文件，并按实际文件大小记录计数，下次写入仍会重试轮转。
fn rotate(logger: &mut Logger) {
    logger.file = None;
    let backup = logger.path.with_extension("log.1");
    let renamed = std::fs::rename(&logger.path, backup).is_ok();
    logger.file = OpenOptions::new().create(true).append(true).open(&logger.path).ok();
    logger.written = if renamed {
        0
    } else {
        logger.file.as_ref().and_then(|f| f.metadata().ok()).map(|m| m.len()).unwrap_or(0)
    };
}

pub fn write(level: &str, args: std::fmt::Arguments<'_>) {
    let line = format!("{} [{level}] {args}\n", crate::local_time::now_local_second());
    // 调试构建保留 stderr 输出，便于 cargo test / tauri dev 直接看到
    if cfg!(debug_assertions) {
        eprint!("{line}");
    }
    let Ok(mut guard) = LOGGER.lock() else { return };
    let Some(logger) = guard.as_mut() else { return };
    if logger.written >= MAX_BYTES {
        rotate(logger);
    }
    if let Some(file) = logger.file.as_mut() {
        match file.write_all(line.as_bytes()) {
            Ok(()) => logger.written += line.len() as u64,
            Err(_) => logger.file = None, // 写失败（磁盘满、文件被占用）后不再重试，避免每条日志都报错
        }
    }
}

// 宏名不能叫 warn：与内置属性 #[warn] 冲突（E0659）。
macro_rules! info {
    ($($arg:tt)*) => { $crate::log::write("INFO", format_args!($($arg)*)) };
}
macro_rules! warning {
    ($($arg:tt)*) => { $crate::log::write("WARN", format_args!($($arg)*)) };
}
pub(crate) use info;
pub(crate) use warning;
