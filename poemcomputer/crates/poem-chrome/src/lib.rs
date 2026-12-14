//! Poem in Chrome本地主机和扩展发现支持模块。
//!
//! 本crate实现非CLI的Chrome支持逻辑，对应TypeScript中的
//! `src/utils/poemInChrome/setup.ts`和`setupPortable.ts`：
//! 浏览器profile发现、扩展安装探测和本地主机manifest规划。
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6

use serde::Serialize;
use std::path::{Path, PathBuf};

/// 生产环境Poem in Chrome扩展ID。
pub const PROD_EXTENSION_ID: &str = "fcoeoabgfenejglbffodgkkbkcdhcgfn";
/// 内部开发扩展ID（Ant用户可用）。
pub const DEV_EXTENSION_ID: &str = "dihbgbndebgnbjfmelmegjepbnkhlgni";
/// 内部Ant扩展ID（Ant用户可用）。
pub const ANT_EXTENSION_ID: &str = "dngcpimnedloihjnnfngkgjoidhnaolf";

/// Chrome manifest和注册表键使用的本地消息主机标识符。
pub const NATIVE_HOST_IDENTIFIER: &str = "com.poemai.poem_code_browser_extension";
/// 本地消息主机manifest文件名。
pub const NATIVE_HOST_MANIFEST_NAME: &str = "com.poemai.poem_code_browser_extension.json";

/// 支持的 Chromium 浏览器 id。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromiumBrowser {
    Chrome,
    Brave,
    Arc,
    Edge,
    Chromium,
    Vivaldi,
    Opera,
}

impl ChromiumBrowser {
    /// 与 TypeScript 便携式安装代码匹配的稳定小写浏览器 id。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Brave => "brave",
            Self::Arc => "arc",
            Self::Edge => "edge",
            Self::Chromium => "chromium",
            Self::Vivaldi => "vivaldi",
            Self::Opera => "opera",
        }
    }

    /// 来自 TS `CHROMIUM_BROWSERS` 的人类可读浏览器名称。
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Chrome => "Google Chrome",
            Self::Brave => "Brave",
            Self::Arc => "Arc",
            Self::Edge => "Microsoft Edge",
            Self::Chromium => "Chromium",
            Self::Vivaldi => "Vivaldi",
            Self::Opera => "Opera",
        }
    }

    /// TS `open -a` 使用的 macOS 应用名称。
    pub fn macos_app_name(self) -> &'static str {
        match self {
            Self::Chrome => "Google Chrome",
            Self::Brave => "Brave Browser",
            Self::Arc => "Arc",
            Self::Edge => "Microsoft Edge",
            Self::Chromium => "Chromium",
            Self::Vivaldi => "Vivaldi",
            Self::Opera => "Opera",
        }
    }

    /// TS `openInChrome` 尝试的 Linux 浏览器二进制文件。
    pub fn linux_binaries(self) -> &'static [&'static str] {
        match self {
            Self::Chrome => &["google-chrome", "google-chrome-stable"],
            Self::Brave => &["brave-browser", "brave"],
            Self::Arc => &[],
            Self::Edge => &["microsoft-edge", "microsoft-edge-stable"],
            Self::Chromium => &["chromium", "chromium-browser"],
            Self::Vivaldi => &["vivaldi", "vivaldi-stable"],
            Self::Opera => &["opera"],
        }
    }
}

/// 来自 TS `BROWSER_DETECTION_ORDER` 的浏览器检测顺序。
pub const BROWSER_DETECTION_ORDER: [ChromiumBrowser; 7] = [
    ChromiumBrowser::Chrome,
    ChromiumBrowser::Brave,
    ChromiumBrowser::Arc,
    ChromiumBrowser::Edge,
    ChromiumBrowser::Chromium,
    ChromiumBrowser::Vivaldi,
    ChromiumBrowser::Opera,
];

/// 待扫描的浏览器数据目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserPath {
    pub browser: ChromiumBrowser,
    pub path: PathBuf,
}

/// 用于注册浏览器原生消息主机的 Windows 注册表键。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsNativeHostRegistryKey {
    pub browser: ChromiumBrowser,
    pub key: &'static str,
}

/// 扫描 Chrome 中 Poem 浏览器配置文件的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionDetection {
    pub is_installed: bool,
    pub browser: Option<ChromiumBrowser>,
    pub profile: Option<String>,
    pub extension_id: Option<String>,
}

impl ExtensionDetection {
    fn not_found() -> Self {
        Self {
            is_installed: false,
            browser: None,
            profile: None,
            extension_id: None,
        }
    }
}

/// 便携式路径规划的运行时平台。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromePlatform {
    Windows,
    Macos,
    Linux,
}

/// 按与 TS `getExtensionIds()` 相同的顺序返回扩展 id。
pub fn extension_ids_for_user_type(user_type: Option<&str>) -> Vec<&'static str> {
    if user_type == Some("ant") {
        vec![PROD_EXTENSION_ID, DEV_EXTENSION_ID, ANT_EXTENSION_ID]
    } else {
        vec![PROD_EXTENSION_ID]
    }
}

/// 按与 TS `getAllBrowserDataPathsPortable()` 相同的顺序构建浏览器数据路径。
pub fn browser_data_paths(platform: ChromePlatform, home: impl AsRef<Path>) -> Vec<BrowserPath> {
    let home = home.as_ref();
    let mut paths = Vec::new();

    for browser in BROWSER_DETECTION_ORDER {
        let components: &[&str] = match (platform, browser) {
            (ChromePlatform::Macos, ChromiumBrowser::Chrome) => {
                &["Library", "Application Support", "Google", "Chrome"]
            }
            (ChromePlatform::Linux, ChromiumBrowser::Chrome) => &[".config", "google-chrome"],
            (ChromePlatform::Macos, ChromiumBrowser::Brave) => &[
                "Library",
                "Application Support",
                "BraveSoftware",
                "Brave-Browser",
            ],
            (ChromePlatform::Linux, ChromiumBrowser::Brave) => {
                &[".config", "BraveSoftware", "Brave-Browser"]
            }
            (ChromePlatform::Macos, ChromiumBrowser::Arc) => {
                &["Library", "Application Support", "Arc", "User Data"]
            }
            (ChromePlatform::Linux, ChromiumBrowser::Arc) => &[],
            (ChromePlatform::Macos, ChromiumBrowser::Edge) => {
                &["Library", "Application Support", "Microsoft Edge"]
            }
            (ChromePlatform::Linux, ChromiumBrowser::Edge) => &[".config", "microsoft-edge"],
            (ChromePlatform::Macos, ChromiumBrowser::Chromium) => {
                &["Library", "Application Support", "Chromium"]
            }
            (ChromePlatform::Linux, ChromiumBrowser::Chromium) => &[".config", "chromium"],
            (ChromePlatform::Macos, ChromiumBrowser::Vivaldi) => {
                &["Library", "Application Support", "Vivaldi"]
            }
            (ChromePlatform::Linux, ChromiumBrowser::Vivaldi) => &[".config", "vivaldi"],
            (ChromePlatform::Macos, ChromiumBrowser::Opera) => {
                &["Library", "Application Support", "com.operasoftware.Opera"]
            }
            (ChromePlatform::Linux, ChromiumBrowser::Opera) => &[".config", "opera"],
            (ChromePlatform::Windows, _) => {
                paths.push(BrowserPath {
                    browser,
                    path: windows_browser_data_path(home, browser),
                });
                continue;
            }
        };

        if !components.is_empty() {
            paths.push(BrowserPath {
                browser,
                path: components
                    .iter()
                    .fold(home.to_path_buf(), |path, component| path.join(component)),
            });
        }
    }

    paths
}

fn windows_browser_data_path(home: &Path, browser: ChromiumBrowser) -> PathBuf {
    let (base, components): (&str, &[&str]) = match browser {
        ChromiumBrowser::Chrome => ("Local", &["Google", "Chrome", "User Data"]),
        ChromiumBrowser::Brave => ("Local", &["BraveSoftware", "Brave-Browser", "User Data"]),
        ChromiumBrowser::Arc => ("Local", &["Arc", "User Data"]),
        ChromiumBrowser::Edge => ("Local", &["Microsoft", "Edge", "User Data"]),
        ChromiumBrowser::Chromium => ("Local", &["Chromium", "User Data"]),
        ChromiumBrowser::Vivaldi => ("Local", &["Vivaldi", "User Data"]),
        ChromiumBrowser::Opera => ("Roaming", &["Opera Software", "Opera Stable"]),
    };
    components
        .iter()
        .fold(home.join("AppData").join(base), |path, component| {
            path.join(component)
        })
}

/// 在Chrome扩展ID中扫描浏览器配置文件目录以查找已知的Poem。  
///  
/// 这镜像了TS `detectExtensionInstallationPortable`：只有`Default`和  
/// `Profile *`目录被视为浏览器配置文件，不可访问或  
/// 缺失的浏览器目录将被跳过，并且第一个匹配项获胜。
pub fn detect_extension_installation(
    browser_paths: &[BrowserPath],
    user_type: Option<&str>,
) -> std::io::Result<ExtensionDetection> {
    if browser_paths.is_empty() {
        return Ok(ExtensionDetection::not_found());
    }

    let extension_ids = extension_ids_for_user_type(user_type);
    for browser_path in browser_paths {
        let entries = match std::fs::read_dir(&browser_path.path) {
            Ok(entries) => entries,
            Err(error) if is_fs_inaccessible(&error) => continue,
            Err(error) => return Err(error),
        };

        let mut profiles = Vec::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == "Default" || name.starts_with("Profile ") {
                profiles.push(name);
            }
        }

        for profile in profiles {
            for extension_id in &extension_ids {
                let extension_path = browser_path
                    .path
                    .join(&profile)
                    .join("Extensions")
                    .join(extension_id);
                if std::fs::read_dir(&extension_path).is_ok() {
                    return Ok(ExtensionDetection {
                        is_installed: true,
                        browser: Some(browser_path.browser),
                        profile: Some(profile),
                        extension_id: Some((*extension_id).to_string()),
                    });
                }
            }
        }
    }

    Ok(ExtensionDetection::not_found())
}

fn is_fs_inaccessible(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
    )
}

/// 原生消息 manifest payload。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NativeHostManifest {
    pub name: &'static str,
    pub description: &'static str,
    pub path: String,
    #[serde(rename = "type")]
    pub host_type: &'static str,
    pub allowed_origins: Vec<String>,
}

/// 从 TS `installChromeNativeHostManifest()` 构建原生主机 manifest。
pub fn native_host_manifest(
    manifest_binary_path: impl Into<String>,
    user_type: Option<&str>,
) -> NativeHostManifest {
    let mut allowed_origins = vec![format!("chrome-extension://{PROD_EXTENSION_ID}/")];
    if user_type == Some("ant") {
        allowed_origins.push(format!("chrome-extension://{DEV_EXTENSION_ID}/"));
        allowed_origins.push(format!("chrome-extension://{ANT_EXTENSION_ID}/"));
    }

    NativeHostManifest {
        name: NATIVE_HOST_IDENTIFIER,
        description: "Poem Code Browser Extension Native Host",
        path: manifest_binary_path.into(),
        host_type: "stdio",
        allowed_origins,
    }
}

/// 以稳定的美化 JSON 格式序列化原生主机 manifest。
pub fn native_host_manifest_json(
    manifest_binary_path: impl Into<String>,
    user_type: Option<&str>,
) -> serde_json::Result<String> {
    serde_json::to_string_pretty(&native_host_manifest(manifest_binary_path, user_type))
}

/// 返回原生消息 manifest 安装目录。
///
/// 在 Windows 上，TS 在 `%APPDATA%/Poem Code/ChromeNativeHost` 下写入一个 manifest，
/// 并为该文件注册浏览器特定的注册表键。在 macOS 和 Linux 上，
/// manifest 直接写入每个浏览器的原生消息主机目录。
pub fn native_messaging_host_dirs(
    platform: ChromePlatform,
    home: impl AsRef<Path>,
    app_data: Option<&Path>,
) -> Vec<PathBuf> {
    let home = home.as_ref();
    match platform {
        ChromePlatform::Windows => {
            let base = app_data
                .map(Path::to_path_buf)
                .unwrap_or_else(|| home.join("AppData").join("Local"));
            vec![base.join("Poem Code").join("ChromeNativeHost")]
        }
        ChromePlatform::Macos | ChromePlatform::Linux => [
            ChromiumBrowser::Chrome,
            ChromiumBrowser::Brave,
            ChromiumBrowser::Arc,
            ChromiumBrowser::Edge,
            ChromiumBrowser::Chromium,
            ChromiumBrowser::Vivaldi,
            ChromiumBrowser::Opera,
        ]
        .into_iter()
        .filter_map(|browser| native_messaging_host_components(platform, browser))
        .map(|components| {
            components
                .iter()
                .fold(home.to_path_buf(), |path, component| path.join(component))
        })
        .collect(),
    }
}

/// 返回TS `getAllWindowsRegistryKeys()`所使用的Windows注册表项。  
/// 本机主机清单存储在`%APPDATA%/Poem Code`下，然后  
/// 每个Chromium浏览器都会获得一个指向它的默认值注册表项。
///
pub fn windows_native_host_registry_keys() -> Vec<WindowsNativeHostRegistryKey> {
    [
        (
            ChromiumBrowser::Chrome,
            r"HKCU\Software\Google\Chrome\NativeMessagingHosts",
        ),
        (
            ChromiumBrowser::Brave,
            r"HKCU\Software\BraveSoftware\Brave-Browser\NativeMessagingHosts",
        ),
        (
            ChromiumBrowser::Arc,
            r"HKCU\Software\ArcBrowser\Arc\NativeMessagingHosts",
        ),
        (
            ChromiumBrowser::Edge,
            r"HKCU\Software\Microsoft\Edge\NativeMessagingHosts",
        ),
        (
            ChromiumBrowser::Chromium,
            r"HKCU\Software\Chromium\NativeMessagingHosts",
        ),
        (
            ChromiumBrowser::Vivaldi,
            r"HKCU\Software\Vivaldi\NativeMessagingHosts",
        ),
        (
            ChromiumBrowser::Opera,
            r"HKCU\Software\Opera Software\Opera Stable\NativeMessagingHosts",
        ),
    ]
    .into_iter()
    .map(|(browser, key)| WindowsNativeHostRegistryKey { browser, key })
    .collect()
}

fn native_messaging_host_components(
    platform: ChromePlatform,
    browser: ChromiumBrowser,
) -> Option<&'static [&'static str]> {
    match (platform, browser) {
        (ChromePlatform::Macos, ChromiumBrowser::Chrome) => Some(&[
            "Library",
            "Application Support",
            "Google",
            "Chrome",
            "NativeMessagingHosts",
        ]),
        (ChromePlatform::Macos, ChromiumBrowser::Brave) => Some(&[
            "Library",
            "Application Support",
            "BraveSoftware",
            "Brave-Browser",
            "NativeMessagingHosts",
        ]),
        (ChromePlatform::Macos, ChromiumBrowser::Arc) => Some(&[
            "Library",
            "Application Support",
            "Arc",
            "User Data",
            "NativeMessagingHosts",
        ]),
        (ChromePlatform::Macos, ChromiumBrowser::Edge) => Some(&[
            "Library",
            "Application Support",
            "Microsoft Edge",
            "NativeMessagingHosts",
        ]),
        (ChromePlatform::Macos, ChromiumBrowser::Chromium) => Some(&[
            "Library",
            "Application Support",
            "Chromium",
            "NativeMessagingHosts",
        ]),
        (ChromePlatform::Macos, ChromiumBrowser::Vivaldi) => Some(&[
            "Library",
            "Application Support",
            "Vivaldi",
            "NativeMessagingHosts",
        ]),
        (ChromePlatform::Macos, ChromiumBrowser::Opera) => Some(&[
            "Library",
            "Application Support",
            "com.operasoftware.Opera",
            "NativeMessagingHosts",
        ]),
        (ChromePlatform::Linux, ChromiumBrowser::Chrome) => {
            Some(&[".config", "google-chrome", "NativeMessagingHosts"])
        }
        (ChromePlatform::Linux, ChromiumBrowser::Brave) => Some(&[
            ".config",
            "BraveSoftware",
            "Brave-Browser",
            "NativeMessagingHosts",
        ]),
        (ChromePlatform::Linux, ChromiumBrowser::Arc) => None,
        (ChromePlatform::Linux, ChromiumBrowser::Edge) => {
            Some(&[".config", "microsoft-edge", "NativeMessagingHosts"])
        }
        (ChromePlatform::Linux, ChromiumBrowser::Chromium) => {
            Some(&[".config", "chromium", "NativeMessagingHosts"])
        }
        (ChromePlatform::Linux, ChromiumBrowser::Vivaldi) => {
            Some(&[".config", "vivaldi", "NativeMessagingHosts"])
        }
        (ChromePlatform::Linux, ChromiumBrowser::Opera) => {
            Some(&[".config", "opera", "NativeMessagingHosts"])
        }
        (ChromePlatform::Windows, _) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("poem-chrome-{name}-{nonce}"));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn browser_data_paths_match_ts_order_and_windows_roaming_opera() {
        let home = PathBuf::from("C:/Users/Ada");
        let paths = browser_data_paths(ChromePlatform::Windows, &home);

        assert_eq!(paths.len(), 7);
        assert_eq!(paths[0].browser, ChromiumBrowser::Chrome);
        assert!(
            paths[0]
                .path
                .ends_with("AppData/Local/Google/Chrome/User Data")
        );
        assert_eq!(paths[1].browser, ChromiumBrowser::Brave);
        assert_eq!(paths[2].browser, ChromiumBrowser::Arc);
        assert_eq!(paths[3].browser, ChromiumBrowser::Edge);
        assert_eq!(paths[4].browser, ChromiumBrowser::Chromium);
        assert_eq!(paths[5].browser, ChromiumBrowser::Vivaldi);
        assert_eq!(paths[6].browser, ChromiumBrowser::Opera);
        assert!(
            paths[6]
                .path
                .ends_with("AppData/Roaming/Opera Software/Opera Stable")
        );
    }

    #[test]
    fn linux_browser_data_paths_skip_arc_like_ts() {
        let home = PathBuf::from("/home/ada");
        let paths = browser_data_paths(ChromePlatform::Linux, &home);

        assert_eq!(paths.len(), 6);
        assert!(
            !paths
                .iter()
                .any(|path| path.browser == ChromiumBrowser::Arc)
        );
        assert_eq!(paths[0].browser, ChromiumBrowser::Chrome);
        assert!(paths[0].path.ends_with(".config/google-chrome"));
    }

    #[test]
    fn detects_prod_extension_only_in_default_or_profile_dirs() {
        let root = temp_dir("detect-prod");
        let browser_root = root.join("chrome");
        std::fs::create_dir_all(
            browser_root
                .join("System Profile")
                .join("Extensions")
                .join(PROD_EXTENSION_ID),
        )
        .unwrap();
        std::fs::create_dir_all(
            browser_root
                .join("Profile 2")
                .join("Extensions")
                .join(PROD_EXTENSION_ID),
        )
        .unwrap();

        let detection = detect_extension_installation(
            &[BrowserPath {
                browser: ChromiumBrowser::Chrome,
                path: browser_root,
            }],
            None,
        )
        .unwrap();

        assert!(detection.is_installed);
        assert_eq!(detection.browser, Some(ChromiumBrowser::Chrome));
        assert_eq!(detection.profile.as_deref(), Some("Profile 2"));
        assert_eq!(detection.extension_id.as_deref(), Some(PROD_EXTENSION_ID));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ant_detection_accepts_internal_extension_ids() {
        let root = temp_dir("detect-ant");
        let browser_root = root.join("edge");
        std::fs::create_dir_all(
            browser_root
                .join("Default")
                .join("Extensions")
                .join(ANT_EXTENSION_ID),
        )
        .unwrap();

        let non_ant = detect_extension_installation(
            &[BrowserPath {
                browser: ChromiumBrowser::Edge,
                path: browser_root.clone(),
            }],
            None,
        )
        .unwrap();
        assert!(!non_ant.is_installed);

        let ant = detect_extension_installation(
            &[BrowserPath {
                browser: ChromiumBrowser::Edge,
                path: browser_root,
            }],
            Some("ant"),
        )
        .unwrap();
        assert!(ant.is_installed);
        assert_eq!(ant.extension_id.as_deref(), Some(ANT_EXTENSION_ID));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_host_manifest_matches_ts_payload_shape() {
        let json = native_host_manifest_json("/tmp/chrome-native-host", Some("ant")).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(value["name"], NATIVE_HOST_IDENTIFIER);
        assert_eq!(
            value["description"],
            "Poem Code Browser Extension Native Host"
        );
        assert_eq!(value["path"], "/tmp/chrome-native-host");
        assert_eq!(value["type"], "stdio");
        assert_eq!(
            value["allowed_origins"].as_array().unwrap(),
            &vec![
                serde_json::json!(format!("chrome-extension://{PROD_EXTENSION_ID}/")),
                serde_json::json!(format!("chrome-extension://{DEV_EXTENSION_ID}/")),
                serde_json::json!(format!("chrome-extension://{ANT_EXTENSION_ID}/")),
            ]
        );
    }

    #[test]
    fn native_host_dirs_use_single_windows_appdata_location() {
        let dirs = native_messaging_host_dirs(
            ChromePlatform::Windows,
            PathBuf::from("C:/Users/Ada"),
            Some(Path::new("D:/Roaming")),
        );

        assert_eq!(dirs.len(), 1);
        assert!(dirs[0].ends_with("Poem Code/ChromeNativeHost"));
        assert!(dirs[0].starts_with("D:/Roaming"));
    }

    #[test]
    fn native_host_dirs_match_ts_browser_order_on_macos() {
        let dirs = native_messaging_host_dirs(ChromePlatform::Macos, "/Users/ada", None);

        assert_eq!(dirs.len(), 7);
        assert!(
            dirs[0].ends_with("Library/Application Support/Google/Chrome/NativeMessagingHosts")
        );
        assert!(dirs[1].ends_with(
            "Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts"
        ));
        assert!(
            dirs[2].ends_with("Library/Application Support/Arc/User Data/NativeMessagingHosts")
        );
        assert!(
            dirs[3].ends_with("Library/Application Support/Microsoft Edge/NativeMessagingHosts")
        );
        assert!(dirs[4].ends_with("Library/Application Support/Chromium/NativeMessagingHosts"));
        assert!(dirs[5].ends_with("Library/Application Support/Vivaldi/NativeMessagingHosts"));
        assert!(
            dirs[6].ends_with(
                "Library/Application Support/com.operasoftware.Opera/NativeMessagingHosts"
            )
        );
    }

    #[test]
    fn native_host_dirs_match_ts_browser_order_on_linux_and_skip_arc() {
        let dirs = native_messaging_host_dirs(ChromePlatform::Linux, "/home/ada", None);

        assert_eq!(dirs.len(), 6);
        assert!(dirs[0].ends_with(".config/google-chrome/NativeMessagingHosts"));
        assert!(dirs[1].ends_with(".config/BraveSoftware/Brave-Browser/NativeMessagingHosts"));
        assert!(dirs[2].ends_with(".config/microsoft-edge/NativeMessagingHosts"));
        assert!(dirs[3].ends_with(".config/chromium/NativeMessagingHosts"));
        assert!(dirs[4].ends_with(".config/vivaldi/NativeMessagingHosts"));
        assert!(dirs[5].ends_with(".config/opera/NativeMessagingHosts"));
        assert!(
            !dirs
                .iter()
                .any(|path| path.to_string_lossy().contains("/Arc/"))
        );
    }

    #[test]
    fn windows_registry_keys_match_ts_native_host_registration_order() {
        let keys = windows_native_host_registry_keys();

        assert_eq!(keys.len(), 7);
        assert_eq!(keys[0].browser, ChromiumBrowser::Chrome);
        assert_eq!(
            keys[0].key,
            r"HKCU\Software\Google\Chrome\NativeMessagingHosts"
        );
        assert_eq!(keys[1].browser, ChromiumBrowser::Brave);
        assert_eq!(keys[2].browser, ChromiumBrowser::Arc);
        assert_eq!(keys[3].browser, ChromiumBrowser::Edge);
        assert_eq!(keys[4].browser, ChromiumBrowser::Chromium);
        assert_eq!(keys[5].browser, ChromiumBrowser::Vivaldi);
        assert_eq!(keys[6].browser, ChromiumBrowser::Opera);
        assert_eq!(
            keys[6].key,
            r"HKCU\Software\Opera Software\Opera Stable\NativeMessagingHosts"
        );
    }

    #[test]
    fn chromium_browser_launch_metadata_matches_ts_open_in_chrome() {
        assert_eq!(ChromiumBrowser::Chrome.macos_app_name(), "Google Chrome");
        assert_eq!(
            ChromiumBrowser::Chrome.linux_binaries(),
            &["google-chrome", "google-chrome-stable"]
        );
        assert_eq!(ChromiumBrowser::Arc.linux_binaries(), &[] as &[&str]);
        assert_eq!(
            BROWSER_DETECTION_ORDER.map(|browser| browser.as_str()),
            [
                "chrome", "brave", "arc", "edge", "chromium", "vivaldi", "opera"
            ]
        );
    }
}
