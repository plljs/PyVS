//! Windows 资源编译脚本。
//!
//! 将版本信息、版权信息和图标嵌入到 Windows 可执行文件中。

#[cfg(windows)]
fn main() {
    use std::env;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const BIN_NAME: &str = "poem-cli-app";

    let version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION is set by Cargo");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    let rc_path = out_dir.join("resource.rc");
    let resource_path = out_dir.join("poem_cli_resource.lib");

    let mut res = winres::WindowsResource::new();
    res.set("ProductName", "PoemAI");
    res.set("ProductVersion", &version);
    res.set("CompanyName", "JensenLi");
    res.set(
        "FileDescription",
        "PoemAI - AI-powered command line interface",
    );
    res.set("FileVersion", &version);
    res.set(
        "LegalCopyright",
        "Copyright (c) 2024-2025 JensenLi. All rights reserved.",
    );
    res.set("OriginalFilename", "poem.exe");
    res.set("InternalName", "poem-cli");
    // 如有 .ico 图标文件，取消下行注释：
    // res.set_icon("winres/poem.ico");

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        res.compile().expect("Failed to compile Windows resources");
        return;
    }

    res.write_resource_file(&rc_path)
        .expect("Failed to write Windows resource file");

    let rc_exe = find_rc_exe().unwrap_or_else(|| PathBuf::from("rc.exe"));
    let output = Command::new(&rc_exe)
        .arg(format!("/I{}", env::var("CARGO_MANIFEST_DIR").unwrap()))
        .arg(format!("/fo{}", resource_path.display()))
        .arg(rc_path.as_os_str())
        .output()
        .expect("Failed to run rc.exe");

    if !output.status.success() {
        panic!(
            "Failed to compile Windows resources with {}:\nstdout:\n{}\nstderr:\n{}",
            rc_exe.display(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    // 当 `poem-cli` 用作库依赖时也会运行包构建脚本。仅将资源链接到 CLI
    // 可执行文件中，以便 GUI 构建不会继承第二个 VERSION 资源
    // 与 Tauri 的资源并列。
    println!(
        "cargo:rustc-link-arg-bin={}={}",
        BIN_NAME,
        resource_path.display()
    );

    fn find_rc_exe() -> Option<PathBuf> {
        if let Ok(rc) = env::var("RC") {
            let path = PathBuf::from(rc);
            if path.exists() {
                return Some(path);
            }
        }

        if let Ok(path) = env::var("WindowsSdkVerBinPath") {
            if let Some(rc) = rc_in_bin_dir(Path::new(&path)) {
                return Some(rc);
            }
        }

        if let Ok(sdk_dir) = env::var("WindowsSdkDir") {
            let sdk_dir = PathBuf::from(sdk_dir);
            if let Ok(version) = env::var("WindowsSDKVersion") {
                if let Some(rc) = rc_in_bin_dir(&sdk_dir.join("bin").join(version)) {
                    return Some(rc);
                }
            }

            if let Some(rc) = find_rc_under_sdk(&sdk_dir) {
                return Some(rc);
            }
        }

        ["ProgramFiles(x86)", "ProgramFiles"]
            .into_iter()
            .filter_map(|var| env::var(var).ok())
            .map(|root| PathBuf::from(root).join("Windows Kits").join("10"))
            .find_map(|sdk_dir| find_rc_under_sdk(&sdk_dir))
    }

    fn find_rc_under_sdk(sdk_dir: &Path) -> Option<PathBuf> {
        sdk_dir
            .join("bin")
            .read_dir()
            .ok()?
            .filter_map(Result::ok)
            .find_map(|entry| {
                if entry.file_type().ok()?.is_dir() {
                    rc_in_bin_dir(&entry.path())
                } else {
                    None
                }
            })
    }

    fn rc_in_bin_dir(dir: &Path) -> Option<PathBuf> {
        let rc = dir.join("rc.exe");
        if rc.exists() {
            return Some(rc);
        }

        let arch_dir = if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86") {
            "x86"
        } else {
            "x64"
        };
        let rc = dir.join(arch_dir).join("rc.exe");
        rc.exists().then_some(rc)
    }
}

#[cfg(not(windows))]
fn main() {}
