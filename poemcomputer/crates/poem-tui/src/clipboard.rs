//! 剪贴板集成。
//!
//! 提供复制/粘贴功能，支持 OSC 52 转义序列。

use crate::{PastedImageFile, pasted_image_from_bytes};
use std::path::{Path, PathBuf};
use std::process::Command;

/// 剪贴板操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardOperation {
    /// 复制到剪贴板。
    Copy,
    /// 从剪贴板粘贴。
    Paste,
}

/// 系统剪贴板复制结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardCopyResult {
    /// 文本已经写入系统剪贴板。
    System,
    /// 系统剪贴板不可用，但文本已保存在本地回退缓冲区。
    LocalFallback { reason: String },
    /// 系统剪贴板初始化后写入失败；本地缓冲区仍然保留文本。
    Failed { reason: String },
}

/// 剪贴板管理器。
pub struct Clipboard {
    /// 本地缓冲区（备用，也用于测试和无桌面环境）。
    local_buffer: String,
    /// 是否允许尝试系统剪贴板。
    system_available: bool,
    /// 延迟创建的 arboard 句柄，避免初始化 TUI 时访问桌面服务。
    system_clipboard: Option<arboard::Clipboard>,
}

impl std::fmt::Debug for Clipboard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Clipboard")
            .field("local_buffer", &self.local_buffer)
            .field("system_available", &self.system_available)
            .field(
                "system_clipboard_initialized",
                &self.system_clipboard.is_some(),
            )
            .finish()
    }
}

/// 系统平台。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardPlatform {
    /// macOS。
    Darwin,
    /// Linux。
    Linux,
    /// Windows。
    Win32,
}

impl ClipboardPlatform {
    /// 当前进程平台。
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Darwin
        } else if cfg!(target_os = "windows") {
            Self::Win32
        } else {
            Self::Linux
        }
    }
}

/// 图片剪贴板命令集合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardImageCommands {
    /// 检查剪贴板是否有图片的 shell 命令。
    pub check_image: String,
    /// 保存图片到临时文件的 shell 命令。
    pub save_image: String,
    /// 读取剪贴板路径文本的 shell 命令。
    pub get_path: String,
    /// 删除临时图片文件的 shell 命令。
    pub delete_file: String,
    /// 临时图片文件路径。
    pub screenshot_path: PathBuf,
}

impl Clipboard {
    /// 创建剪贴板管理器。
    pub fn new() -> Self {
        Self {
            local_buffer: String::new(),
            system_available: true,
            system_clipboard: None,
        }
    }

    /// 设置系统剪贴板可用性。
    pub fn set_system_available(&mut self, available: bool) {
        self.system_available = available;
    }

    /// 复制文本到系统剪贴板，并始终更新本地回退缓冲区。
    pub fn copy_to_system(&mut self, text: &str) -> ClipboardCopyResult {
        self.local_buffer = text.to_string();
        if !self.system_available {
            return ClipboardCopyResult::LocalFallback {
                reason: "system clipboard disabled".to_string(),
            };
        }

        if self.system_clipboard.is_none() {
            match arboard::Clipboard::new() {
                Ok(clipboard) => self.system_clipboard = Some(clipboard),
                Err(error) => {
                    return ClipboardCopyResult::LocalFallback {
                        reason: error.to_string(),
                    };
                }
            }
        }

        let Some(clipboard) = self.system_clipboard.as_mut() else {
            return ClipboardCopyResult::LocalFallback {
                reason: "system clipboard initialization failed".to_string(),
            };
        };
        match clipboard.set_text(text.to_string()) {
            Ok(()) => ClipboardCopyResult::System,
            Err(error) => ClipboardCopyResult::LocalFallback {
                reason: error.to_string(),
            },
        }
    }

    /// 返回本地回退缓冲区内容。
    pub fn local_contents(&self) -> &str {
        &self.local_buffer
    }

    /// 复制文本到剪贴板。
    pub fn copy(&mut self, text: &str) {
        self.local_buffer = text.to_string();
    }

    /// 从剪贴板粘贴。
    pub fn paste(&self) -> &str {
        &self.local_buffer
    }

    /// 生成 OSC 52 复制序列。
    ///
    /// `text` 是要复制的文本（Base64 编码后）。
    pub fn osc52_copy(encoded: &str) -> String {
        format!("\x1b]52;c;{encoded}\x1b\\")
    }

    /// 生成 OSC 52 粘贴请求序列。
    pub fn osc52_paste() -> &'static str {
        "\x1b]52;c;?\x1b\\"
    }
}

/// 构造旧 imagePaste.ts 对应的平台剪贴板图片命令。
pub fn clipboard_image_commands(
    platform: ClipboardPlatform,
    base_tmp_dir: Option<&Path>,
) -> ClipboardImageCommands {
    let base = base_tmp_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| default_clipboard_tmp_dir(platform));
    let screenshot_path = base.join("poemai_cli_latest_screenshot.png");
    let path = screenshot_path.to_string_lossy();
    let escaped_win_path = path.replace('\\', "\\\\");

    match platform {
        ClipboardPlatform::Darwin => ClipboardImageCommands {
            check_image: "osascript -e 'the clipboard as «class PNGf»'".to_string(),
            save_image: format!(
                "osascript -e 'set png_data to (the clipboard as «class PNGf»)' -e 'set fp to open for access POSIX file \"{path}\" with write permission' -e 'write png_data to fp' -e 'close access fp'"
            ),
            get_path: "osascript -e 'get POSIX path of (the clipboard as «class furl»)'"
                .to_string(),
            delete_file: format!("rm -f \"{path}\""),
            screenshot_path,
        },
        ClipboardPlatform::Linux => ClipboardImageCommands {
            check_image:
                "xclip -selection clipboard -t TARGETS -o 2>/dev/null | grep -E \"image/(png|jpeg|jpg|gif|webp|bmp)\" || wl-paste -l 2>/dev/null | grep -E \"image/(png|jpeg|jpg|gif|webp|bmp)\""
                    .to_string(),
            save_image: format!(
                "xclip -selection clipboard -t image/png -o > \"{path}\" 2>/dev/null || wl-paste --type image/png > \"{path}\" 2>/dev/null || xclip -selection clipboard -t image/bmp -o > \"{path}\" 2>/dev/null || wl-paste --type image/bmp > \"{path}\""
            ),
            get_path:
                "xclip -selection clipboard -t text/plain -o 2>/dev/null || wl-paste 2>/dev/null"
                    .to_string(),
            delete_file: format!("rm -f \"{path}\""),
            screenshot_path,
        },
        ClipboardPlatform::Win32 => ClipboardImageCommands {
            check_image: format!(
                "{} -NoProfile -NonInteractive -Command \"(Get-Clipboard -Format Image) -ne $null\"",
                windows_powershell_program().unwrap_or_else(|| "cmd.exe /C exit 1".to_string())
            ),
            save_image: format!(
                "{} -NoProfile -NonInteractive -Command \"$img = Get-Clipboard -Format Image; if ($img) {{ $img.Save('{escaped_win_path}', [System.Drawing.Imaging.ImageFormat]::Png) }}\"",
                windows_powershell_program().unwrap_or_else(|| "cmd.exe /C exit 1".to_string())
            ),
            get_path: format!(
                "{} -NoProfile -NonInteractive -Command \"Get-Clipboard\"",
                windows_powershell_program().unwrap_or_else(|| "cmd.exe /C exit 1".to_string())
            ),
            delete_file: format!("del /f \"{path}\""),
            screenshot_path,
        },
    }
}

fn windows_powershell_program() -> Option<String> {
    if !cfg!(target_os = "windows") {
        return Some("powershell".to_string());
    }
    ["powershell.exe", "pwsh.exe", "pwsh"]
        .into_iter()
        .find(|program| {
            Command::new(program)
                .args(["-NoProfile", "-NonInteractive", "-Command", "exit 0"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
        .map(str::to_string)
}

/// 从系统剪贴板读取图片。
///
/// 该函数执行旧 imagePaste.ts 同等的平台命令，把图片保存到临时文件后复用
/// `pasted_image_from_bytes` 完成格式识别、BMP 转换和 resize/downsample。
pub fn read_image_from_clipboard() -> Option<PastedImageFile> {
    let base_tmp_dir = std::env::var_os("POEM_CODE_TMPDIR").map(PathBuf::from);
    let commands = clipboard_image_commands(ClipboardPlatform::current(), base_tmp_dir.as_deref());
    read_image_from_clipboard_with_commands(&commands)
}

/// 使用给定命令集合读取剪贴板图片。
pub fn read_image_from_clipboard_with_commands(
    commands: &ClipboardImageCommands,
) -> Option<PastedImageFile> {
    if !run_shell_command_success(&commands.check_image) {
        return None;
    }
    if !run_shell_command_success(&commands.save_image) {
        return None;
    }
    let bytes = std::fs::read(&commands.screenshot_path).ok()?;
    let _ = run_shell_command_success(&commands.delete_file);
    pasted_image_from_bytes(
        &bytes,
        "Pasted image",
        None,
        Some(&commands.screenshot_path),
    )
}

fn default_clipboard_tmp_dir(platform: ClipboardPlatform) -> PathBuf {
    match platform {
        ClipboardPlatform::Win32 => std::env::var_os("TEMP")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Temp")),
        ClipboardPlatform::Darwin | ClipboardPlatform::Linux => PathBuf::from("/tmp"),
    }
}

fn run_shell_command_success(command: &str) -> bool {
    if cfg!(target_os = "windows") {
        Command::new("cmd")
            .args(["/C", command])
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    } else {
        Command::new("sh")
            .args(["-c", command])
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
}

impl Default for Clipboard {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_copy_paste() {
        let mut clipboard = Clipboard::new();
        clipboard.copy("hello");
        assert_eq!(clipboard.paste(), "hello");
    }

    #[test]
    fn osc52_copy_sequence() {
        let seq = Clipboard::osc52_copy("aGVsbG8=");
        assert!(seq.contains("52;c;aGVsbG8="));
    }

    #[test]
    fn clipboard_image_commands_match_legacy_platform_shapes() {
        let tmp = Path::new("/tmp/poem-clip");

        let darwin = clipboard_image_commands(ClipboardPlatform::Darwin, Some(tmp));
        assert!(darwin.check_image.contains("osascript"));
        assert!(darwin.save_image.contains("«class PNGf»"));
        assert!(darwin.get_path.contains("«class furl»"));
        assert_eq!(
            darwin.screenshot_path,
            tmp.join("poemai_cli_latest_screenshot.png")
        );

        let linux = clipboard_image_commands(ClipboardPlatform::Linux, Some(tmp));
        assert!(linux.check_image.contains("xclip"));
        assert!(linux.check_image.contains("wl-paste"));
        assert!(linux.save_image.contains("image/bmp"));

        let win32 = clipboard_image_commands(ClipboardPlatform::Win32, Some(tmp));
        assert!(win32.check_image.contains("Get-Clipboard -Format Image"));
        assert!(
            win32
                .save_image
                .contains("System.Drawing.Imaging.ImageFormat")
        );
    }

    #[test]
    fn read_image_from_clipboard_with_commands_reads_saved_image_bytes() {
        let dir =
            std::env::temp_dir().join(format!("poem-tui-clipboard-image-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let screenshot_path = dir.join("poemai_cli_latest_screenshot.png");
        std::fs::write(&screenshot_path, real_png_bytes(4, 3)).unwrap();
        let commands = ClipboardImageCommands {
            check_image: "exit 0".to_string(),
            save_image: "exit 0".to_string(),
            get_path: "exit 0".to_string(),
            delete_file: "exit 0".to_string(),
            screenshot_path,
        };

        let image = read_image_from_clipboard_with_commands(&commands).unwrap();

        assert_eq!(image.filename, "Pasted image");
        assert!(image.path.is_empty());
        assert_eq!(image.media_type, "image/png");
        assert_eq!(
            image.dimensions,
            Some(crate::ImageDimensions {
                original_width: Some(4),
                original_height: Some(3),
                display_width: Some(4),
                display_height: Some(3),
            })
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    fn real_png_bytes(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([12, 34, 56]));
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }
}
