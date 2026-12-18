fn main() {
    // 图标变化时重跑构建脚本，确保 exe 内嵌图标（Windows 资源图标 / 托盘 PNG）同步更新
    for path in [
        "icons/icon.ico",
        "icons/tray-light.png",
        "icons/tray-dark.png",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    tauri_build::build()
}
