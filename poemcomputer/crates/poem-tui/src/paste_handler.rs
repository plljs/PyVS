//! 粘贴处理组件。
//!
//! 对齐 TypeScript 的 usePasteHandler，处理剪贴板粘贴操作。

use crate::{ImageDimensions, TextStyle, TuiColor, UiNode};
use std::path::{Path, PathBuf};

/// 旧 PromptInput 判定长文本粘贴的字符阈值。
pub const PASTE_THRESHOLD: usize = 800;

/// 旧 imageResizer 的客户端图片最大显示宽度。
const IMAGE_MAX_WIDTH: u32 = 2000;

/// 旧 imageResizer 的客户端图片最大显示高度。
const IMAGE_MAX_HEIGHT: u32 = 2000;

/// 旧 API 图片 base64 最大长度。
const API_IMAGE_MAX_BASE64_SIZE: usize = 5 * 1024 * 1024;

/// 旧 imageResizer 的目标原始字节大小。
const IMAGE_TARGET_RAW_SIZE: usize = API_IMAGE_MAX_BASE64_SIZE * 3 / 4;

/// 粘贴内容类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteContentType {
    /// 纯文本。
    Text,
    /// 图片。
    Image,
    /// 文件路径。
    FilePath,
    /// 代码。
    Code,
}

/// 粘贴内容。
#[derive(Debug, Clone, PartialEq)]
pub struct PasteContent {
    /// 内容类型。
    pub content_type: PasteContentType,
    /// 文本内容。
    pub text: String,
    /// 文件路径（图片粘贴时）。
    pub file_path: Option<String>,
    /// 行数。
    pub line_count: usize,
    /// 字符数。
    pub char_count: usize,
}

/// 从图片文件路径读取出的粘贴图片。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedImageFile {
    /// 原始路径。
    pub path: String,
    /// 文件名。
    pub filename: String,
    /// base64 图片内容。
    pub base64: String,
    /// media type。
    pub media_type: String,
    /// 图片尺寸元数据。
    pub dimensions: Option<ImageDimensions>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcessedPastedImage {
    bytes: Vec<u8>,
    media_type: String,
    dimensions: Option<ImageDimensions>,
}

impl PasteContent {
    /// 创建文本粘贴。
    pub fn text(text: impl Into<String>) -> Self {
        let text = text.into();
        let line_count = get_pasted_text_num_lines(&text);
        let char_count = legacy_text_length(&text);
        Self {
            content_type: PasteContentType::Text,
            text,
            file_path: None,
            line_count,
            char_count,
        }
    }

    /// 创建图片粘贴。
    pub fn image(file_path: impl Into<String>) -> Self {
        Self {
            content_type: PasteContentType::Image,
            text: String::new(),
            file_path: Some(file_path.into()),
            line_count: 0,
            char_count: 0,
        }
    }

    /// 是否超过阈值（需要特殊处理）。
    pub fn exceeds_threshold(&self, max_lines: usize) -> bool {
        self.line_count > max_lines || self.char_count > PASTE_THRESHOLD
    }

    /// 摘要。
    pub fn summary(&self) -> String {
        match self.content_type {
            PasteContentType::Text => {
                if self.line_count > 1 {
                    format!("{} lines, {} chars", self.line_count, self.char_count)
                } else {
                    format!("{} chars", self.char_count)
                }
            }
            PasteContentType::Image => "Image".to_string(),
            PasteContentType::FilePath => {
                format!("File: {}", self.file_path.as_deref().unwrap_or(""))
            }
            PasteContentType::Code => {
                format!("Code: {} lines", self.line_count)
            }
        }
    }
}

/// 粘贴处理状态。
#[derive(Debug, Clone, PartialEq)]
pub struct PasteHandlerState {
    /// 最近粘贴的内容。
    pub last_paste: Option<PasteContent>,
    /// 粘贴预览是否显示。
    pub preview_visible: bool,
    /// 粘贴确认对话框是否显示。
    pub confirm_visible: bool,
    /// 粘贴阈值（行数）。
    pub threshold: usize,
    /// 粘贴历史。
    pub history: Vec<PasteContent>,
}

impl PasteHandlerState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            last_paste: None,
            preview_visible: false,
            confirm_visible: false,
            threshold: 2,
            history: Vec::new(),
        }
    }

    /// 处理粘贴。
    pub fn handle_paste(&mut self, content: PasteContent) {
        let exceeds = content.exceeds_threshold(self.threshold);
        self.last_paste = Some(content.clone());
        self.history.push(content);

        if exceeds {
            self.confirm_visible = true;
        } else {
            self.preview_visible = true;
        }
    }

    /// 确认粘贴。
    pub fn confirm(&mut self) -> Option<String> {
        self.confirm_visible = false;
        self.preview_visible = false;
        self.last_paste.as_ref().map(|p| p.text.clone())
    }

    /// 取消粘贴。
    pub fn cancel(&mut self) {
        self.confirm_visible = false;
        self.preview_visible = false;
        self.last_paste = None;
    }

    /// 渲染预览。
    pub fn render_preview(&self) -> UiNode {
        if !self.preview_visible {
            return UiNode::EmptyLine;
        }

        let paste = match &self.last_paste {
            Some(p) => p,
            None => return UiNode::EmptyLine,
        };

        UiNode::row(vec![
            UiNode::styled_text("📋 ", TextStyle::default()),
            UiNode::styled_text(paste.summary(), TextStyle::dim()),
        ])
    }

    /// 渲染确认对话框。
    pub fn render_confirm(&self) -> UiNode {
        if !self.confirm_visible {
            return UiNode::EmptyLine;
        }

        let paste = match &self.last_paste {
            Some(p) => p,
            None => return UiNode::EmptyLine,
        };

        UiNode::column(vec![
            UiNode::styled_text(poem_i18n::t("tui.text.1817ac0045cf"), TextStyle::bold()),
            UiNode::EmptyLine,
            UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.d11a3010426c",
                    &[("p0", &format!("{}", paste.line_count))],
                ),
                TextStyle::default(),
            ),
            UiNode::styled_text(poem_i18n::t("tui.text.f139530e6788"), TextStyle::dim()),
            UiNode::EmptyLine,
            UiNode::styled_text(
                poem_i18n::t("tui.text.a3b78fe95b33"),
                TextStyle::color(TuiColor::Suggestion),
            ),
        ])
    }
}

impl Default for PasteHandlerState {
    fn default() -> Self {
        Self::new()
    }
}

/// 按旧历史格式格式化粘贴文本引用。
pub fn format_pasted_text_ref(id: usize, num_lines: usize) -> String {
    // These are persisted reference tokens consumed by the input parsers.
    if num_lines == 0 {
        format!("[Pasted text #{id}]")
    } else {
        format!("[Pasted text #{id} +{num_lines} lines]")
    }
}

/// 格式化粘贴的图片引用。
pub fn format_image_ref(id: usize) -> String {
    format!("[Image #{id}]")
}

/// 获取粘贴文本引用中的行数。
///
/// 旧实现这里统计换行符数量，所以 `a\nb\nc` 是 `+2 lines`。
pub fn get_pasted_text_num_lines(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut count = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                count += 1;
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
            }
            b'\n' => count += 1,
            _ => {}
        }
        i += 1;
    }
    count
}

/// 清理粘贴文本：去除常见 ANSI CSI，归一换行并把 tab 转为四空格。
pub fn normalize_pasted_text(raw: &str) -> String {
    strip_ansi_csi(raw)
        .replace('\r', "\n")
        .replace('\t', "    ")
}

/// 判断文本是否是旧实现支持的图片文件路径。
pub fn is_image_file_path(text: &str) -> bool {
    as_image_file_path(text).is_some()
}

/// 清理并解析可能的图片文件路径。
pub fn as_image_file_path(text: &str) -> Option<PathBuf> {
    let cleaned = remove_outer_quotes(text.trim());
    let unescaped = strip_backslash_escapes(cleaned);
    let path = PathBuf::from(unescaped);
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp").then_some(path)
}

/// 读取图片路径并转换为 PromptInput 可保存的图片内容。
///
/// 该路径覆盖旧 usePasteHandler 的拖入图片文件行为；尺寸 metadata 使用旧
/// imageResizer 的 2000x2000 显示约束，实际像素压缩由图像处理链负责。
pub fn try_read_image_from_path(text: &str) -> Option<PastedImageFile> {
    let path = as_image_file_path(text)?;
    let bytes = std::fs::read(&path).ok()?;
    let path_text = path.to_string_lossy().to_string();
    let filename = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "Pasted image".to_string());
    pasted_image_from_bytes(&bytes, filename, Some(path_text), Some(&path))
}

/// 把已读取的图片字节转换为 PromptInput 可保存的图片内容。
///
/// 该函数复用图片路径粘贴的格式识别、BMP 转换和 resize/downsample 逻辑，
/// 供系统剪贴板图片读取等入口共享。
pub fn pasted_image_from_bytes(
    bytes: &[u8],
    filename: impl Into<String>,
    source_path: Option<String>,
    media_hint_path: Option<&Path>,
) -> Option<PastedImageFile> {
    if bytes.is_empty() {
        return None;
    }
    let fallback_path = Path::new("pasted-image.png");
    let image = process_pasted_image_bytes(bytes, media_hint_path.unwrap_or(fallback_path))?;
    Some(PastedImageFile {
        path: source_path.unwrap_or_default(),
        filename: filename.into(),
        base64: encode_base64(&image.bytes),
        media_type: image.media_type,
        dimensions: image.dimensions,
    })
}

/// 按旧 usePasteHandler 的规则把粘贴文本拆成可能的图片路径片段。
pub fn split_pasted_path_candidates(text: &str) -> Vec<String> {
    text.split('\n')
        .flat_map(|part| split_windows_or_unix_absolute_paths(part).into_iter())
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn split_windows_or_unix_absolute_paths(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut starts = vec![0];
    let mut i = 0;
    while i + 1 < bytes.len() {
        if (bytes[i] == b' ' && bytes[i + 1] == b'/')
            || (i + 3 < bytes.len()
                && bytes[i] == b' '
                && bytes[i + 1].is_ascii_alphabetic()
                && bytes[i + 2] == b':'
                && bytes[i + 3] == b'\\')
        {
            starts.push(i + 1);
        }
        i += 1;
    }
    starts
        .iter()
        .enumerate()
        .map(|(index, start)| {
            let end = starts
                .get(index + 1)
                .map(|next| next.saturating_sub(1))
                .unwrap_or(text.len());
            &text[*start..end]
        })
        .collect()
}

fn remove_outer_quotes(text: &str) -> &str {
    if text.len() >= 2
        && ((text.starts_with('"') && text.ends_with('"'))
            || (text.starts_with('\'') && text.ends_with('\'')))
    {
        &text[1..text.len() - 1]
    } else {
        text
    }
}

fn strip_backslash_escapes(path: &str) -> String {
    if cfg!(windows) {
        path.to_string()
    } else {
        let mut output = String::with_capacity(path.len());
        let mut chars = path.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    output.push(next);
                }
            } else {
                output.push(ch);
            }
        }
        output
    }
}

fn detect_image_media_type(bytes: &[u8], path: &Path) -> Option<String> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n']) {
        return Some("image/png".to_string());
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg".to_string());
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif".to_string());
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes[8..12] == *b"WEBP" {
        return Some("image/webp".to_string());
    }
    if bytes.starts_with(b"BM") {
        return Some("image/bmp".to_string());
    }
    match path
        .extension()?
        .to_string_lossy()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => Some("image/png".to_string()),
        "jpg" | "jpeg" => Some("image/jpeg".to_string()),
        "gif" => Some("image/gif".to_string()),
        "webp" => Some("image/webp".to_string()),
        "bmp" => Some("image/bmp".to_string()),
        _ => None,
    }
}

fn process_pasted_image_bytes(bytes: &[u8], path: &Path) -> Option<ProcessedPastedImage> {
    let media_type = detect_image_media_type(bytes, path)?;
    let dimensions = image_dimensions_from_bytes(bytes);
    let can_keep_original = media_type != "image/bmp"
        && bytes.len() <= IMAGE_TARGET_RAW_SIZE
        && image_base64_len(bytes.len()) <= API_IMAGE_MAX_BASE64_SIZE
        && dimensions.as_ref().is_none_or(|dims| {
            matches!(
                (
                    dims.original_width,
                    dims.original_height,
                    dims.display_width,
                    dims.display_height
                ),
                (Some(ow), Some(oh), Some(dw), Some(dh)) if ow == dw && oh == dh
            )
        });
    if can_keep_original {
        return Some(ProcessedPastedImage {
            bytes: bytes.to_vec(),
            media_type,
            dimensions,
        });
    }

    resize_and_downsample_pasted_image(bytes, dimensions)
}

fn resize_and_downsample_pasted_image(
    bytes: &[u8],
    header_dimensions: Option<ImageDimensions>,
) -> Option<ProcessedPastedImage> {
    let image = image::load_from_memory(bytes).ok()?;
    let decoded_width = image.width();
    let decoded_height = image.height();
    let original_width = header_dimensions
        .as_ref()
        .and_then(|dims| dims.original_width)
        .unwrap_or(decoded_width);
    let original_height = header_dimensions
        .as_ref()
        .and_then(|dims| dims.original_height)
        .unwrap_or(decoded_height);
    let (display_width, display_height) =
        constrained_image_display_dimensions(original_width, original_height);
    let (resize_width, resize_height) =
        constrained_image_display_dimensions(decoded_width, decoded_height);
    let resized = if resize_width == decoded_width && resize_height == decoded_height {
        image
    } else {
        image.resize_exact(
            resize_width,
            resize_height,
            image::imageops::FilterType::Lanczos3,
        )
    };

    if bytes.starts_with(b"BM") && bytes.len() <= IMAGE_TARGET_RAW_SIZE {
        let mut encoded = Vec::new();
        if resized
            .write_to(
                &mut std::io::Cursor::new(&mut encoded),
                image::ImageFormat::Png,
            )
            .is_ok()
            && image_base64_len(encoded.len()) <= API_IMAGE_MAX_BASE64_SIZE
        {
            return Some(ProcessedPastedImage {
                bytes: encoded,
                media_type: "image/png".to_string(),
                dimensions: Some(ImageDimensions {
                    original_width: Some(original_width),
                    original_height: Some(original_height),
                    display_width: Some(display_width),
                    display_height: Some(display_height),
                }),
            });
        }
    }

    let rgb = resized.to_rgb8();
    for quality in [85_u8, 75, 60, 45, 30, 20] {
        let mut encoded = Vec::new();
        if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, quality)
            .encode(
                &rgb,
                rgb.width(),
                rgb.height(),
                image::ExtendedColorType::Rgb8,
            )
            .is_ok()
            && image_base64_len(encoded.len()) <= API_IMAGE_MAX_BASE64_SIZE
        {
            return Some(ProcessedPastedImage {
                bytes: encoded,
                media_type: "image/jpeg".to_string(),
                dimensions: Some(ImageDimensions {
                    original_width: Some(original_width),
                    original_height: Some(original_height),
                    display_width: Some(display_width),
                    display_height: Some(display_height),
                }),
            });
        }
    }

    None
}

fn image_base64_len(byte_len: usize) -> usize {
    byte_len.div_ceil(3) * 4
}

fn image_dimensions_from_bytes(bytes: &[u8]) -> Option<ImageDimensions> {
    let (width, height) = detect_image_dimensions(bytes)?;
    let (display_width, display_height) = constrained_image_display_dimensions(width, height);
    Some(ImageDimensions {
        original_width: Some(width),
        original_height: Some(height),
        display_width: Some(display_width),
        display_height: Some(display_height),
    })
}

fn constrained_image_display_dimensions(original_width: u32, original_height: u32) -> (u32, u32) {
    let mut width = original_width;
    let mut height = original_height;

    if width > IMAGE_MAX_WIDTH {
        height = rounded_scaled_dimension(height, IMAGE_MAX_WIDTH, width);
        width = IMAGE_MAX_WIDTH;
    }

    if height > IMAGE_MAX_HEIGHT {
        width = rounded_scaled_dimension(width, IMAGE_MAX_HEIGHT, height);
        height = IMAGE_MAX_HEIGHT;
    }

    (width, height)
}

fn rounded_scaled_dimension(value: u32, numerator: u32, denominator: u32) -> u32 {
    if denominator == 0 {
        return value;
    }
    (((value as u64) * (numerator as u64) + (denominator as u64 / 2)) / (denominator as u64)).max(1)
        as u32
}

fn detect_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    detect_png_dimensions(bytes)
        .or_else(|| detect_gif_dimensions(bytes))
        .or_else(|| detect_jpeg_dimensions(bytes))
        .or_else(|| detect_webp_dimensions(bytes))
}

fn detect_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || !bytes.starts_with(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'])
    {
        return None;
    }
    if &bytes[12..16] != b"IHDR" {
        return None;
    }
    Some((
        u32::from_be_bytes(bytes[16..20].try_into().ok()?),
        u32::from_be_bytes(bytes[20..24].try_into().ok()?),
    ))
}

fn detect_gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return None;
    }
    Some((
        u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32,
        u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32,
    ))
}

fn detect_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut index = 2;
    while index + 3 < bytes.len() {
        while index < bytes.len() && bytes[index] != 0xff {
            index += 1;
        }
        while index < bytes.len() && bytes[index] == 0xff {
            index += 1;
        }
        if index >= bytes.len() {
            return None;
        }
        let marker = bytes[index];
        index += 1;
        if marker == 0xd9 || marker == 0xda {
            return None;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        if index + 1 >= bytes.len() {
            return None;
        }
        let segment_len = u16::from_be_bytes(bytes[index..index + 2].try_into().ok()?) as usize;
        if segment_len < 2 || index + segment_len > bytes.len() {
            return None;
        }
        if is_jpeg_sof_marker(marker) {
            if segment_len < 7 {
                return None;
            }
            let height = u16::from_be_bytes(bytes[index + 3..index + 5].try_into().ok()?) as u32;
            let width = u16::from_be_bytes(bytes[index + 5..index + 7].try_into().ok()?) as u32;
            return Some((width, height));
        }
        index += segment_len;
    }
    None
}

fn is_jpeg_sof_marker(marker: u8) -> bool {
    matches!(
        marker,
        0xc0 | 0xc1 | 0xc2 | 0xc3 | 0xc5 | 0xc6 | 0xc7 | 0xc9 | 0xca | 0xcb | 0xcd | 0xce | 0xcf
    )
}

fn detect_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 16 || !bytes.starts_with(b"RIFF") || bytes[8..12] != *b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8 " => detect_webp_vp8_dimensions(bytes),
        b"VP8L" => detect_webp_vp8l_dimensions(bytes),
        b"VP8X" => detect_webp_vp8x_dimensions(bytes),
        _ => None,
    }
}

fn detect_webp_vp8_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 30 || bytes[23..26] != [0x9d, 0x01, 0x2a] {
        return None;
    }
    let width = u16::from_le_bytes(bytes[26..28].try_into().ok()?) & 0x3fff;
    let height = u16::from_le_bytes(bytes[28..30].try_into().ok()?) & 0x3fff;
    Some((width as u32, height as u32))
}

fn detect_webp_vp8l_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 25 || bytes[20] != 0x2f {
        return None;
    }
    let b0 = bytes[21] as u32;
    let b1 = bytes[22] as u32;
    let b2 = bytes[23] as u32;
    let b3 = bytes[24] as u32;
    let width = 1 + (((b1 & 0x3f) << 8) | b0);
    let height = 1 + ((b3 << 6) | (b2 >> 2) | ((b1 & 0xc0) << 6));
    Some((width, height))
}

fn detect_webp_vp8x_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 30 {
        return None;
    }
    let width = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
    let height = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
    Some((width, height))
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        output.push(TABLE[(b0 >> 2) as usize] as char);
        output.push(TABLE[(((b0 & 0b0000_0011) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            output.push(TABLE[(((b1 & 0b0000_1111) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            output.push('=');
        }
        if chunk.len() > 2 {
            output.push(TABLE[(b2 & 0b0011_1111) as usize] as char);
        } else {
            output.push('=');
        }
    }
    output
}

/// 返回旧 TypeScript `String.length` 语义下的文本长度。
///
/// `text` 是已经归一化后的粘贴文本；返回值按 UTF-16 code unit 计数，
/// 使 Rust 的阈值判断与 JavaScript 非 BMP 字符处理保持一致。
pub fn legacy_text_length(text: &str) -> usize {
    text.encode_utf16().count()
}

fn strip_ansi_csi(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            output.push(ch);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_content_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let content = PasteContent::text("hello\nworld");
        assert_eq!(content.line_count, 1);
        assert_eq!(content.char_count, 11);
        assert!(!content.exceeds_threshold(10));
    }

    #[test]
    fn paste_content_large() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let large_text = "line\n".repeat(100);
        let content = PasteContent::text(&large_text);
        assert!(content.exceeds_threshold(2));
    }

    #[test]
    fn paste_threshold_matches_legacy_character_boundary() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let at_threshold = PasteContent::text("a".repeat(PASTE_THRESHOLD));
        let over_threshold = PasteContent::text("a".repeat(PASTE_THRESHOLD + 1));

        assert!(!at_threshold.exceeds_threshold(2));
        assert!(over_threshold.exceeds_threshold(2));
    }

    #[test]
    fn paste_threshold_matches_legacy_newline_boundary() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let two_newlines = PasteContent::text("a\nb\nc");
        let three_newlines = PasteContent::text("a\nb\nc\nd");

        assert_eq!(two_newlines.line_count, 2);
        assert_eq!(three_newlines.line_count, 3);
        assert!(!two_newlines.exceeds_threshold(2));
        assert!(three_newlines.exceeds_threshold(2));
    }

    #[test]
    fn paste_threshold_uses_utf16_length_like_javascript() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let text = "🙂".repeat(PASTE_THRESHOLD / 2);
        let over = format!("{text}a");

        assert_eq!(PasteContent::text(&text).char_count, PASTE_THRESHOLD);
        assert_eq!(PasteContent::text(&over).char_count, PASTE_THRESHOLD + 1);
        assert!(!PasteContent::text(text).exceeds_threshold(2));
        assert!(PasteContent::text(over).exceeds_threshold(2));
    }

    #[test]
    fn paste_content_image() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let content = PasteContent::image("/tmp/screenshot.png");
        assert_eq!(content.content_type, PasteContentType::Image);
    }

    #[test]
    fn paste_handler_basic() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PasteHandlerState::new();
        state.handle_paste(PasteContent::text("hello"));
        assert!(state.preview_visible);
        assert!(!state.confirm_visible);
    }

    #[test]
    fn paste_handler_large() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PasteHandlerState::new();
        let large = PasteContent::text("a".repeat(PASTE_THRESHOLD + 1));
        state.handle_paste(large);
        assert!(state.confirm_visible);
    }

    #[test]
    fn paste_handler_confirm() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PasteHandlerState::new();
        state.handle_paste(PasteContent::text("hello"));
        let text = state.confirm();
        assert_eq!(text, Some("hello".to_string()));
    }

    #[test]
    fn format_pasted_text_short() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(format_pasted_text_ref(1, 0), "[Pasted text #1]");
    }

    #[test]
    fn format_pasted_text_long() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(format_pasted_text_ref(2, 5), "[Pasted text #2 +5 lines]");
    }

    #[test]
    fn format_image_ref_test() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(format_image_ref(3), "[Image #3]");
    }

    #[test]
    fn pasted_text_num_lines_matches_legacy_newline_count() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(get_pasted_text_num_lines("line1"), 0);
        assert_eq!(get_pasted_text_num_lines("line1\nline2\nline3"), 2);
        assert_eq!(get_pasted_text_num_lines("line1\r\nline2"), 1);
    }

    #[test]
    fn normalize_pasted_text_matches_legacy_cleanup() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(
            normalize_pasted_text("\x1b[31mred\x1b[0m\r\ttext"),
            "red\n    text"
        );
    }

    #[test]
    fn image_path_detection_matches_legacy_extensions_and_quotes() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert!(is_image_file_path("\"C:\\Users\\me\\shot.PNG\""));
        assert!(is_image_file_path("'./dragged image.webp'"));
        assert!(!is_image_file_path("./notes.txt"));
    }

    #[test]
    fn split_pasted_path_candidates_handles_newlines_and_absolute_path_boundaries() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let paths = split_pasted_path_candidates(
            "C:\\shots\\one.png C:\\shots\\two.jpg\n/tmp/three.gif /tmp/four.webp",
        );

        assert_eq!(
            paths,
            vec![
                "C:\\shots\\one.png",
                "C:\\shots\\two.jpg",
                "/tmp/three.gif",
                "/tmp/four.webp"
            ]
        );
    }

    #[test]
    fn try_read_image_from_path_reads_png_as_base64() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let dir = std::env::temp_dir().join(format!("poem-tui-image-paste-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shot.png");
        let bytes = png_bytes(640, 480);
        std::fs::write(&path, &bytes).unwrap();

        let image = try_read_image_from_path(&format!("\"{}\"", path.display())).unwrap();

        assert_eq!(image.filename, "shot.png");
        assert_eq!(image.media_type, "image/png");
        assert_eq!(image.base64, encode_base64(&bytes));
        assert_eq!(
            image.dimensions,
            Some(ImageDimensions {
                original_width: Some(640),
                original_height: Some(480),
                display_width: Some(640),
                display_height: Some(480),
            })
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn image_dimension_detection_supports_legacy_image_path_formats() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(
            detect_image_dimensions(&png_bytes(320, 240)),
            Some((320, 240))
        );
        assert_eq!(
            detect_image_dimensions(&gif_bytes(321, 241)),
            Some((321, 241))
        );
        assert_eq!(
            detect_image_dimensions(&jpeg_bytes(322, 242)),
            Some((322, 242))
        );
        assert_eq!(
            detect_image_dimensions(&webp_vp8x_bytes(323, 243)),
            Some((323, 243))
        );
    }

    #[test]
    fn image_dimensions_apply_legacy_display_constraints() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(
            image_dimensions_from_bytes(&png_bytes(4000, 1000)),
            Some(ImageDimensions {
                original_width: Some(4000),
                original_height: Some(1000),
                display_width: Some(2000),
                display_height: Some(500),
            })
        );
        assert_eq!(
            image_dimensions_from_bytes(&png_bytes(1000, 4000)),
            Some(ImageDimensions {
                original_width: Some(1000),
                original_height: Some(4000),
                display_width: Some(500),
                display_height: Some(2000),
            })
        );
        assert_eq!(
            image_dimensions_from_bytes(&png_bytes(3000, 3000)),
            Some(ImageDimensions {
                original_width: Some(3000),
                original_height: Some(3000),
                display_width: Some(2000),
                display_height: Some(2000),
            })
        );
    }

    #[test]
    fn try_read_image_from_path_resizes_real_oversized_png_to_jpeg() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let dir = std::env::temp_dir().join(format!(
            "poem-tui-image-resize-paste-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wide.png");
        let bytes = real_png_bytes(2100, 100);
        std::fs::write(&path, &bytes).unwrap();

        let image = try_read_image_from_path(&format!("\"{}\"", path.display())).unwrap();
        let decoded = decode_base64_for_test(&image.base64);

        assert_eq!(image.media_type, "image/jpeg");
        assert_eq!(detect_image_dimensions(&decoded), Some((2000, 95)));
        assert_eq!(
            image.dimensions,
            Some(ImageDimensions {
                original_width: Some(2100),
                original_height: Some(100),
                display_width: Some(2000),
                display_height: Some(95),
            })
        );
        assert!(image_base64_len(decoded.len()) <= API_IMAGE_MAX_BASE64_SIZE);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn process_pasted_image_bytes_converts_bmp_to_supported_media_type() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let bytes = real_bmp_bytes(3, 2);
        let image = process_pasted_image_bytes(&bytes, Path::new("shot.bmp")).unwrap();

        assert_eq!(image.media_type, "image/png");
        assert!(!image.bytes.starts_with(b"BM"));
        assert_eq!(detect_image_dimensions(&image.bytes), Some((3, 2)));
        assert_eq!(
            image.dimensions,
            Some(ImageDimensions {
                original_width: Some(3),
                original_height: Some(2),
                display_width: Some(3),
                display_height: Some(2),
            })
        );
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0]);
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes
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

    fn real_bmp_bytes(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([90, 120, 150]));
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Bmp,
            )
            .unwrap();
        bytes
    }

    fn decode_base64_for_test(input: &str) -> Vec<u8> {
        let mut output = Vec::new();
        let mut buffer = 0u32;
        let mut bits = 0u8;
        for byte in input.bytes() {
            let value = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => break,
                _ => continue,
            } as u32;
            buffer = (buffer << 6) | value;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                output.push(((buffer >> bits) & 0xff) as u8);
            }
        }
        output
    }

    fn gif_bytes(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        bytes
    }

    fn jpeg_bytes(width: u16, height: u16) -> Vec<u8> {
        vec![
            0xff,
            0xd8,
            0xff,
            0xe0,
            0x00,
            0x04,
            0x00,
            0x00,
            0xff,
            0xc0,
            0x00,
            0x11,
            0x08,
            (height >> 8) as u8,
            height as u8,
            (width >> 8) as u8,
            width as u8,
            0x03,
            0x01,
            0x00,
            0x00,
            0x02,
            0x00,
            0x00,
            0x03,
            0x00,
            0x00,
        ]
    }

    fn webp_vp8x_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&22u32.to_le_bytes());
        bytes.extend_from_slice(b"WEBP");
        bytes.extend_from_slice(b"VP8X");
        bytes.extend_from_slice(&10u32.to_le_bytes());
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        let encoded_width = width - 1;
        let encoded_height = height - 1;
        bytes.extend_from_slice(&encoded_width.to_le_bytes()[..3]);
        bytes.extend_from_slice(&encoded_height.to_le_bytes()[..3]);
        bytes
    }
}
