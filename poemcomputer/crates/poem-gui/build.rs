fn build_resources() {
    println!("cargo:rerun-if-env-changed=CARGO_MANIFEST_DIR");
    #[cfg(all(windows, target_env = "msvc"))]
    {
        // 调试 GUI 二进制文件在进程主线程上初始化 Tauri、WebView2 和大型命令
        // 处理器图。在 Windows 上保留额外的栈空间以避免 MSVC 构建期间
        // 启动时的 STATUS_STACK_OVERFLOW。
        println!("cargo:rustc-link-arg-bin=poem-gui-app=/STACK:8388608");
    }

    let manifest_dir =
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo did not provide CARGO_MANIFEST_DIR");
    let icon_path = std::path::Path::new(&manifest_dir).join("icons/icon.ico");
    let icon = std::fs::read(&icon_path).unwrap_or_else(|error| {
        panic!(
            "required GUI icon is missing or unreadable at {}: {error}",
            icon_path.display()
        )
    });
    assert!(
        icon.len() >= 6 && icon[..4] == [0, 0, 1, 0],
        "GUI icon at {} is not a valid ICO file",
        icon_path.display()
    );

    // 关键:调用 tauri-build 生成 Windows 资源文件(.rc),
    // 其中包含应用程序 manifest(声明 Common Controls v6 依赖)、
    // 图标、版本信息等。不调用则 exe 不会内嵌 manifest,
    // 导致 Windows 加载 v5 comctl32.dll,缺少 TaskDialogIndirect 入口。
    tauri_build::try_build(
        tauri_build::Attributes::new().windows_attributes(tauri_build::WindowsAttributes::new()),
    )
    .expect("failed to run tauri-build");
}

fn main() {
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    let timestamp = match std::env::var("SOURCE_DATE_EPOCH") {
        Ok(value) => value
            .parse::<u64>()
            .expect("SOURCE_DATE_EPOCH must be Unix seconds"),
        Err(std::env::VarError::NotPresent) => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("build time precedes Unix epoch")
            .as_secs(),
        Err(error) => panic!("invalid SOURCE_DATE_EPOCH: {error}"),
    };
    println!("cargo:rustc-env=POEM_BUILD_TIMESTAMP={timestamp}");
    // Resource code generation can exceed the Windows main-thread stack when
    // bundled plugins contain large dependency trees. Keep failures visible.
    let worker = std::thread::Builder::new()
        .name("tauri-resource-build".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(build_resources)
        .expect("cannot start GUI resource builder");
    if let Err(error) = worker.join() {
        std::panic::resume_unwind(error);
    }
}
