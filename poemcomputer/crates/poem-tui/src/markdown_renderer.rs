//! Markdown 渲染器。
//!
//! 使用 pulldown-cmark 解析 Markdown，生成带样式的 TUI 节点。
//! 支持标题、粗体、斜体、行内代码、代码块（带语言标识）、
//! 有序/无序列表、表格、链接和引用块。

use crate::text_width::{text_display_width, wrap_display_width};
use crate::{Direction, TextStyle, TuiColor, UiNode};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use unicode_segmentation::UnicodeSegmentation;

/// Markdown 渲染器配置。
#[derive(Debug, Clone)]
pub struct MarkdownRenderOptions {
    /// 是否显示行号（代码块）。
    pub show_line_numbers: bool,
    /// 最大渲染宽度。
    pub max_width: usize,
    /// 是否渲染链接 URL。
    pub show_link_urls: bool,
    /// 是否启用 fenced code block 语法高亮。
    pub syntax_highlighting: bool,
}

impl Default for MarkdownRenderOptions {
    fn default() -> Self {
        Self {
            show_line_numbers: false,
            max_width: 120,
            show_link_urls: true,
            syntax_highlighting: true,
        }
    }
}

/// 内联样式上下文。
#[derive(Debug, Clone, Default)]
struct InlineStyle {
    /// 是否粗体。
    bold: bool,
    /// 是否斜体。
    italic: bool,
    /// 是否删除线。
    strikethrough: bool,
}

/// Markdown 渲染器。
///
/// 将 Markdown 文本解析为 `Vec<UiNode>`，每个块级元素对应一个节点。
pub struct MarkdownRenderer {
    /// 渲染配置。
    options: MarkdownRenderOptions,
}

impl MarkdownRenderer {
    /// 创建 Markdown 渲染器。
    pub fn new(options: MarkdownRenderOptions) -> Self {
        Self { options }
    }

    /// 使用默认配置创建渲染器。
    pub fn default_renderer() -> Self {
        Self::new(MarkdownRenderOptions::default())
    }

    /// 渲染 Markdown 文本为 UI 节点列表。
    ///
    /// `markdown` 是原始 Markdown 文本。
    /// 返回值是块级 UI 节点列表。
    pub fn render(&self, markdown: &str) -> Vec<UiNode> {
        let mut options = Options::empty();
        options.insert(Options::ENABLE_TABLES);
        options.insert(Options::ENABLE_FOOTNOTES);
        options.insert(Options::ENABLE_STRIKETHROUGH);
        options.insert(Options::ENABLE_TASKLISTS);
        options.insert(Options::ENABLE_HEADING_ATTRIBUTES);

        let parser = Parser::new_ext(markdown, options);
        let mut renderer = BlockRenderer::new(&self.options);
        renderer.process(parser);
        renderer.finish()
    }
}

/// 块级渲染器，收集最终的 UI 节点。
struct BlockRenderer<'a> {
    /// 配置引用。
    options: &'a MarkdownRenderOptions,
    /// 已完成的块级节点。
    blocks: Vec<UiNode>,
    /// 当前正在构建的行节点。
    current_line: Vec<UiNode>,
    /// 当前内联样式。
    style: InlineStyle,
    /// 当前块的缩进级别（用于列表）。
    list_indent: usize,
    /// 列表项前缀缓冲。
    list_prefix: Option<String>,
    /// 是否在代码块内。
    in_code_block: bool,
    /// 代码块语言。
    code_language: Option<String>,
    /// 代码块内容行。
    code_lines: Vec<String>,
    /// 当前代码行。
    current_code_line: String,
    /// 是否在表格内。
    in_table: bool,
    /// 表格行缓冲。
    table_rows: Vec<Vec<String>>,
    /// 当前表格行。
    current_table_row: Vec<String>,
    /// 当前表格单元格。
    current_cell: String,
    /// 表头分隔标记。
    table_header_seen: bool,
    /// 引用块嵌套深度。
    blockquote_depth: usize,
    /// 标题级别（1-6）。
    heading_level: Option<u32>,
    /// 当前链接的URL（在Link标签对之间捕获）。
    current_link_url: Option<String>,
    /// 当前链接的文本内容。
    current_link_text: String,
    /// 表格列对齐信息。
    table_alignment: Vec<pulldown_cmark::Alignment>,
}

impl<'a> BlockRenderer<'a> {
    /// 创建块级渲染器。
    fn new(options: &'a MarkdownRenderOptions) -> Self {
        Self {
            options,
            blocks: Vec::new(),
            current_line: Vec::new(),
            style: InlineStyle::default(),
            list_indent: 0,
            list_prefix: None,
            in_code_block: false,
            code_language: None,
            code_lines: Vec::new(),
            current_code_line: String::new(),
            in_table: false,
            table_rows: Vec::new(),
            current_table_row: Vec::new(),
            current_cell: String::new(),
            table_header_seen: false,
            blockquote_depth: 0,
            heading_level: None,
            current_link_url: None,
            current_link_text: String::new(),
            table_alignment: Vec::new(),
        }
    }

    /// 处理 parser 事件流。
    fn process<'b>(&mut self, parser: impl Iterator<Item = Event<'b>>) {
        for event in parser {
            self.handle_event(event);
        }
    }

    /// 处理单个事件。
    fn handle_event<'b>(&mut self, event: Event<'b>) {
        match event {
            Event::Start(tag) => self.handle_tag_start(tag),
            Event::End(tag_end) => self.handle_tag_end(tag_end),
            Event::Text(text) => self.handle_text(&text),
            Event::Code(code) => self.handle_inline_code(&code),
            Event::Html(html) => self.handle_text(&html),
            Event::FootnoteReference(_) => {}
            Event::SoftBreak => self.push_text(" "),
            Event::HardBreak => self.flush_line(),
            Event::Rule => self.push_rule(),
            Event::TaskListMarker(checked) => self.push_task_marker(checked),
            _ => {}
        }
    }

    /// 处理标签开始。
    fn handle_tag_start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => {}
            Tag::Heading { level, .. } => {
                self.heading_level = Some(level as u32);
            }
            Tag::BlockQuote(_) => {
                self.blockquote_depth += 1;
            }
            Tag::CodeBlock(kind) => {
                self.in_code_block = true;
                self.code_language = match kind {
                    pulldown_cmark::CodeBlockKind::Fenced(info) => {
                        let lang = info.split_whitespace().next().unwrap_or("");
                        if lang.is_empty() {
                            None
                        } else {
                            Some(lang.to_string())
                        }
                    }
                    _ => None,
                };
                self.code_lines.clear();
                self.current_code_line.clear();
            }
            Tag::List(first_item) => {
                self.list_indent += 1;
                if first_item.is_some() {
                    self.list_prefix = Some(format!("{}. ", first_item.unwrap_or(1)));
                } else {
                    self.list_prefix = Some("• ".to_string());
                }
            }
            Tag::Item => {
                // 列表项开始，将在 flush_line 中处理前缀
            }
            Tag::Table(alignment) => {
                self.in_table = true;
                self.table_rows.clear();
                self.table_header_seen = false;
                self.table_alignment = alignment.to_vec();
            }
            Tag::TableHead => {
                self.table_header_seen = true;
            }
            Tag::TableRow => {
                // 开始新行前刷新所有待处理的表头单元格
                if !self.current_table_row.is_empty() {
                    self.table_rows.push(self.current_table_row.clone());
                }
                self.current_table_row.clear();
            }
            Tag::TableCell => {
                self.current_cell.clear();
            }
            Tag::Emphasis => {
                self.style.italic = true;
            }
            Tag::Strong => {
                self.style.bold = true;
            }
            Tag::Strikethrough => {
                self.style.strikethrough = true;
            }
            Tag::Link { dest_url, .. } => {
                // 捕获链接URL，等待End时处理
                self.current_link_url = Some(dest_url.to_string());
                self.current_link_text.clear();
            }
            Tag::Image { .. } => {}
            _ => {}
        }
    }

    /// 处理标签结束。
    fn handle_tag_end(&mut self, tag_end: TagEnd) {
        match tag_end {
            TagEnd::Paragraph => {
                self.flush_line();
            }
            TagEnd::Heading(_) => {
                self.flush_heading();
                self.heading_level = None;
            }
            TagEnd::BlockQuote(_) => {
                self.blockquote_depth = self.blockquote_depth.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                self.flush_code_block();
                self.in_code_block = false;
                self.code_language = None;
            }
            TagEnd::List(_) => {
                self.list_indent = self.list_indent.saturating_sub(1);
                if self.list_indent == 0 {
                    self.list_prefix = None;
                }
            }
            TagEnd::Item => {
                self.flush_line();
            }
            TagEnd::Table => {
                self.flush_table();
                self.in_table = false;
            }
            TagEnd::TableHead => {}
            TagEnd::TableRow => {
                self.table_rows.push(self.current_table_row.clone());
                self.current_table_row.clear();
            }
            TagEnd::TableCell => {
                self.current_table_row.push(self.current_cell.clone());
                self.current_cell.clear();
            }
            TagEnd::Emphasis => {
                self.style.italic = false;
            }
            TagEnd::Strong => {
                self.style.bold = false;
            }
            TagEnd::Strikethrough => {
                self.style.strikethrough = false;
            }
            TagEnd::Link => {
                // 创建超链接节点：蓝色+下划线样式
                if let Some(url) = self.current_link_url.take() {
                    let text = self.current_link_text.clone();
                    self.current_link_text.clear();
                    let style = TextStyle {
                        color: Some(TuiColor::AnsiBlue),
                        underline: true,
                        ..TextStyle::default()
                    };
                    self.current_line
                        .push(UiNode::styled_hyperlink(text, style, url));
                }
            }
            other => {
                // 通用处理其余 TagEnd 变体
                // （包括不同 pulldown-cmark 版本中可能变化的 Link）
                let _ = other;
            }
        }
    }

    /// 处理文本。
    fn handle_text(&mut self, text: &str) {
        if self.in_code_block {
            self.current_code_line.push_str(text);
            return;
        }
        if self.in_table {
            self.current_cell.push_str(text);
            return;
        }
        // 如果在链接内，捕获文本
        if self.current_link_url.is_some() {
            self.current_link_text.push_str(text);
            return;
        }
        // 尝试自动链接检测
        let style = self.current_inline_style();
        let nodes = autolink_text(text, style);
        for node in nodes {
            self.current_line.push(node);
        }
    }

    /// 处理行内代码。
    fn handle_inline_code(&mut self, code: &str) {
        if self.in_table {
            self.current_cell.push_str(code);
            return;
        }
        // 只用蓝色前景色，去掉灰白背景
        let style = TextStyle::color(TuiColor::AnsiCyan);
        self.current_line
            .push(UiNode::styled_text(format!(" {code} "), style));
    }

    /// 推入文本节点。
    fn push_text(&mut self, text: &str) {
        if self.in_code_block {
            self.current_code_line.push_str(text);
            return;
        }
        if self.in_table {
            self.current_cell.push_str(text);
            return;
        }
        let style = self.current_inline_style();
        self.current_line.push(UiNode::styled_text(text, style));
    }

    /// 推入水平分隔线。
    fn push_rule(&mut self) {
        self.flush_line();
        let width = self.options.max_width.min(80);
        let rule = "─".repeat(width);
        self.blocks
            .push(UiNode::styled_text(rule, TextStyle::dim()));
    }

    /// 推入任务列表标记。
    fn push_task_marker(&mut self, checked: bool) {
        let marker = if checked { "☑" } else { "☐" };
        let style = if checked {
            TextStyle::color(TuiColor::Success)
        } else {
            TextStyle::dim()
        };
        self.current_line.push(UiNode::styled_text(marker, style));
        self.current_line.push(UiNode::text(" "));
    }

    /// 获取当前内联样式。
    fn current_inline_style(&self) -> TextStyle {
        TextStyle {
            bold: self.style.bold,
            italic: self.style.italic,
            strikethrough: self.style.strikethrough,
            color: if self.blockquote_depth > 0 {
                Some(TuiColor::Dim)
            } else {
                None
            },
            ..TextStyle::default()
        }
    }

    /// 刷新当前行到块列表。
    fn flush_line(&mut self) {
        if self.current_line.is_empty() {
            return;
        }

        let mut nodes = Vec::new();

        // 列表前缀
        if let Some(ref prefix) = self.list_prefix {
            let indent = "  ".repeat(self.list_indent.saturating_sub(1));
            nodes.push(UiNode::styled_text(
                format!("{indent}{prefix}"),
                TextStyle::dim(),
            ));
        }

        // 引用块前缀
        for _ in 0..self.blockquote_depth {
            nodes.push(UiNode::styled_text("│ ", TextStyle::color(TuiColor::Dim)));
        }

        nodes.append(&mut self.current_line);
        self.blocks.push(UiNode::row(nodes));
    }

    /// 刷新标题行。
    fn flush_heading(&mut self) {
        if self.current_line.is_empty() {
            return;
        }

        let level = self.heading_level.unwrap_or(1);

        // 终端不提供逐行字号。逐步增强强调效果，同时让 H4 及以上保持正文大小，且不重新输出 Markdown“#”。
        let style = match level {
            1 => TextStyle {
                bold: true,
                underline: true,
                color: Some(crate::theme_opencode::accent()),
                ..TextStyle::default()
            },
            2 => TextStyle {
                bold: true,
                color: Some(crate::theme_opencode::accent()),
                ..TextStyle::default()
            },
            3 => TextStyle {
                bold: true,
                color: Some(crate::theme_opencode::primary()),
                ..TextStyle::default()
            },
            _ => TextStyle {
                bold: false,
                color: Some(crate::theme_opencode::text()),
                ..TextStyle::default()
            },
        };

        // 不再添加#前缀，直接渲染内容
        let nodes: Vec<UiNode> = self
            .current_line
            .drain(..)
            .map(|node| match node {
                UiNode::Text(text_node) => UiNode::styled_text(text_node.text, style.clone()),
                other => other,
            })
            .collect();

        if level == 1 && !self.blocks.is_empty() {
            self.blocks.push(UiNode::EmptyLine);
        }
        self.blocks.push(UiNode::row(nodes));
        if level <= 2 {
            self.blocks.push(UiNode::EmptyLine);
        }
    }

    /// 刷新代码块。
    fn flush_code_block(&mut self) {
        // 收集最后一行
        if !self.current_code_line.is_empty() {
            self.code_lines.push(self.current_code_line.clone());
            self.current_code_line.clear();
        }

        let code = self.code_lines.join("\n");
        let lang = self.code_language.as_deref();

        let code_node = if self.options.syntax_highlighting {
            crate::syntax_highlight::render_code_block(&code, lang, self.options.show_line_numbers)
        } else {
            render_plain_code_block(&code, self.options.show_line_numbers)
        };

        // opencode 的代码块是 panel 内部的连续内容；块结束不额外制造空行。
        let lang_label = lang.unwrap_or("text");
        let header = UiNode::styled_text(
            format!(" ── {} ──", lang_label),
            TextStyle::color(crate::theme_opencode::text_muted()),
        );

        self.blocks.push(header);
        self.blocks.push(code_node);

        self.code_lines.clear();
    }

    /// 刷新表格。
    fn flush_table(&mut self) {
        // 刷新 current_table_row 中剩余的单元格（例如表头行）
        if !self.current_table_row.is_empty()
            && !self.table_rows.iter().any(|r| r == &self.current_table_row)
        {
            self.table_rows.push(self.current_table_row.clone());
        }
        if self.table_rows.is_empty() {
            return;
        }

        // 计算列宽
        let col_count = self.table_rows.iter().map(|r| r.len()).max().unwrap_or(0);
        let mut col_widths = vec![0usize; col_count];
        for row in &self.table_rows {
            for (i, cell) in row.iter().enumerate() {
                if i < col_count {
                    col_widths[i] = col_widths[i].max(text_display_width(cell) + 2);
                }
            }
        }

        // 使完整网格适应消息宽度。先缩小最宽列，再换行各单元格；这样可保持每个物理行对齐，避免通用行包装器移动整个单元格。
        let separators_width = col_count.saturating_sub(1);
        let available = self
            .options
            .max_width
            // 为会预留最右列以避免终端隐式换行的渲染器保留一个终端单元格的安全空间。
            .saturating_sub(separators_width.saturating_add(1))
            .max(col_count);
        while col_widths.iter().sum::<usize>() > available {
            let Some((widest, _)) = col_widths
                .iter()
                .enumerate()
                .filter(|(_, width)| **width > 3)
                .max_by_key(|(_, width)| **width)
            else {
                break;
            };
            col_widths[widest] -= 1;
        }

        // 格式化单元格，应用对齐
        let format_cell = |cell: &str, width: usize, align: Option<pulldown_cmark::Alignment>| {
            let cell_width = text_display_width(cell);
            let padding = width.saturating_sub(cell_width + 1);
            match align {
                Some(pulldown_cmark::Alignment::Center) => {
                    let left_pad = padding / 2;
                    let right_pad = padding - left_pad;
                    format!(" {}{}{}", " ".repeat(left_pad), cell, " ".repeat(right_pad))
                }
                Some(pulldown_cmark::Alignment::Right) => {
                    format!(" {}{}", " ".repeat(padding), cell)
                }
                _ => {
                    // Left or None: 左对齐
                    format!(" {cell}{}", " ".repeat(padding))
                }
            }
        };

        let render_row = |row: &[String], style: TextStyle| {
            let wrapped = (0..col_count)
                .map(|i| {
                    let cell = row.get(i).map(String::as_str).unwrap_or("");
                    wrap_display_width(cell, col_widths[i].saturating_sub(2).max(1))
                })
                .collect::<Vec<_>>();
            let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
            (0..height)
                .map(|line_index| {
                    let mut rendered = String::new();
                    for i in 0..col_count {
                        if i > 0 {
                            rendered.push('│');
                        }
                        let cell = wrapped[i].get(line_index).map(String::as_str).unwrap_or("");
                        rendered.push_str(&format_cell(
                            cell,
                            col_widths[i],
                            self.table_alignment.get(i).copied(),
                        ));
                    }
                    UiNode::styled_text(rendered, style.clone())
                })
                .collect::<Vec<_>>()
        };

        // 渲染表头
        if let Some(header) = self.table_rows.first() {
            self.blocks.extend(render_row(header, TextStyle::bold()));

            // 分隔线
            let separator: String = col_widths
                .iter()
                .map(|w| "─".repeat(*w))
                .collect::<Vec<_>>()
                .join("┼");
            self.blocks
                .push(UiNode::styled_text(separator, TextStyle::dim()));
        }

        // 渲染数据行
        for row in self.table_rows.iter().skip(1) {
            self.blocks.extend(render_row(row, TextStyle::default()));
        }

        self.table_rows.clear();
        self.table_alignment.clear();
    }

    /// 获取最终的块级节点列表。
    fn finish(mut self) -> Vec<UiNode> {
        // 刷新剩余内容
        if self.in_code_block {
            self.flush_code_block();
        }
        if !self.current_line.is_empty() {
            self.flush_line();
        }
        self.blocks
    }
}

/// 将 UI 节点提取为纯文本。
#[cfg(test)]
fn node_to_text(node: &UiNode) -> String {
    match node {
        UiNode::Text(text_node) => text_node.text.clone(),
        UiNode::Box { children, .. } => children.iter().map(|c| node_to_text(c)).collect(),
        UiNode::EmptyLine => String::new(),
    }
}

/// 便捷函数：渲染 Markdown 为 UI 节点列表。
pub fn render_markdown_nodes(markdown: &str) -> Vec<UiNode> {
    MarkdownRenderer::default_renderer().render(markdown)
}

pub fn render_markdown_nodes_with_width(markdown: &str, max_width: usize) -> Vec<UiNode> {
    render_markdown_nodes_with_width_and_syntax(markdown, max_width, true)
}

pub fn render_markdown_nodes_with_width_and_syntax(
    markdown: &str,
    max_width: usize,
    syntax_highlighting: bool,
) -> Vec<UiNode> {
    let width = max_width.max(1);
    MarkdownRenderer::new(MarkdownRenderOptions {
        max_width: width,
        syntax_highlighting,
        ..MarkdownRenderOptions::default()
    })
    .render(markdown)
    .into_iter()
    .flat_map(|node| constrain_markdown_node(node, width))
    .collect()
}

fn render_plain_code_block(code: &str, show_line_numbers: bool) -> UiNode {
    let line_count = code.lines().count().max(1);
    let number_width = line_count.to_string().len();
    UiNode::column(
        code.lines()
            .enumerate()
            .map(|(index, line)| {
                let prefix = if show_line_numbers {
                    format!("{:>number_width$} ", index + 1)
                } else {
                    String::new()
                };
                UiNode::styled_text(format!("{prefix}{line}"), TextStyle::default())
            })
            .collect(),
    )
}

fn constrain_markdown_node(node: UiNode, max_width: usize) -> Vec<UiNode> {
    match node {
        UiNode::Text(text) => wrap_text_node(text, max_width),
        UiNode::Box {
            direction,
            padding_left,
            children,
        } => {
            let child_width = max_width.saturating_sub(padding_left).max(1);
            if direction == Direction::Row {
                let mut wrapped_rows = wrap_row_children(children, child_width);
                if padding_left > 0 {
                    wrapped_rows = wrapped_rows
                        .into_iter()
                        .map(|row| row.with_padding_left(padding_left))
                        .collect();
                }
                wrapped_rows
            } else {
                vec![UiNode::Box {
                    direction,
                    padding_left,
                    children: children
                        .into_iter()
                        .flat_map(|child| constrain_markdown_node(child, child_width))
                        .collect(),
                }]
            }
        }
        UiNode::EmptyLine => vec![UiNode::EmptyLine],
    }
}

fn wrap_text_node(text: crate::TextNode, max_width: usize) -> Vec<UiNode> {
    // 不要将已适配宽度的样式行交给通用单词包装器：
    // 它会裁剪边界空白，而表格、悬挂缩进和对齐代码依赖这些空白的结构。
    if !text.text.contains('\n') && text_display_width(&text.text) <= max_width {
        return vec![UiNode::Text(text)];
    }
    let lines = wrap_display_width(&text.text, max_width);
    lines
        .into_iter()
        .map(|line| {
            UiNode::Text(crate::TextNode {
                text: line,
                style: text.style.clone(),
                hyperlink: text.hyperlink.clone(),
            })
        })
        .collect()
}

fn wrap_row_children(children: Vec<UiNode>, max_width: usize) -> Vec<UiNode> {
    let mut rows = Vec::new();
    let mut current = Vec::new();
    let mut used = 0usize;

    for child in children {
        if let UiNode::Text(text) = child {
            let mut segment = String::new();
            for grapheme in text.text.graphemes(true) {
                if grapheme == "\n" {
                    if !segment.is_empty() {
                        current.push(UiNode::Text(crate::TextNode {
                            text: std::mem::take(&mut segment),
                            style: text.style.clone(),
                            hyperlink: text.hyperlink.clone(),
                        }));
                    }
                    rows.push(UiNode::row(std::mem::take(&mut current)));
                    used = 0;
                    continue;
                }

                let width = text_display_width(grapheme);
                if used > 0 && used.saturating_add(width) > max_width {
                    if !segment.is_empty() {
                        current.push(UiNode::Text(crate::TextNode {
                            text: std::mem::take(&mut segment),
                            style: text.style.clone(),
                            hyperlink: text.hyperlink.clone(),
                        }));
                    }
                    rows.push(UiNode::row(std::mem::take(&mut current)));
                    used = 0;
                }
                segment.push_str(grapheme);
                used = used.saturating_add(width);
            }
            if !segment.is_empty() {
                current.push(UiNode::Text(crate::TextNode {
                    text: segment,
                    style: text.style,
                    hyperlink: text.hyperlink,
                }));
            }
            continue;
        }

        let wrapped_children = constrain_markdown_node(child, max_width);
        for child in wrapped_children {
            let child_width = markdown_node_width(&child);
            if !current.is_empty() && child_width > 0 && used + child_width > max_width {
                rows.push(UiNode::row(std::mem::take(&mut current)));
                used = 0;
            }

            // 已跨越多行的子节点必须从自己的行开始；渲染器随后会保留其内部垂直结构。
            if !current.is_empty() && markdown_node_height(&child) > 1 {
                rows.push(UiNode::row(std::mem::take(&mut current)));
                used = 0;
            }
            used = used.saturating_add(child_width);
            current.push(child);
        }
    }

    if !current.is_empty() {
        rows.push(UiNode::row(current));
    }
    if rows.is_empty() {
        rows.push(UiNode::row(Vec::new()));
    }
    rows
}

fn markdown_node_width(node: &UiNode) -> usize {
    match node {
        UiNode::Text(text) => text_display_width(&text.text),
        UiNode::Box {
            direction,
            padding_left,
            children,
        } => {
            let content_width = match direction {
                Direction::Row | Direction::RowReverse => {
                    children.iter().map(markdown_node_width).sum()
                }
                Direction::Column | Direction::ColumnReverse => {
                    children.iter().map(markdown_node_width).max().unwrap_or(0)
                }
            };
            padding_left.saturating_add(content_width)
        }
        UiNode::EmptyLine => 0,
    }
}

fn markdown_node_height(node: &UiNode) -> usize {
    match node {
        UiNode::Text(_) | UiNode::EmptyLine => 1,
        UiNode::Box {
            direction,
            children,
            ..
        } => match direction {
            Direction::Row | Direction::RowReverse => {
                children.iter().map(markdown_node_height).max().unwrap_or(1)
            }
            Direction::Column | Direction::ColumnReverse => children
                .iter()
                .map(markdown_node_height)
                .sum::<usize>()
                .max(1),
        },
    }
}

pub fn render_markdown_styled(markdown: &str) -> UiNode {
    let nodes = render_markdown_nodes(markdown);
    UiNode::column(nodes)
}

/// 自动链接检测：将文本中的URL和文件路径转为超链接。
///
/// 支持的格式：
/// - http:// 或 https:// URL
/// - file:// 路径
/// - 看起来像绝对路径的字符串（以/或盘符开头，如 C:\）
fn autolink_text(text: &str, base_style: TextStyle) -> Vec<UiNode> {
    let mut nodes = Vec::new();
    for chunk in text.split_inclusive(char::is_whitespace) {
        let word_end = chunk.trim_end_matches(char::is_whitespace).len();
        let (word, whitespace) = chunk.split_at(word_end);
        let leading_len = word.len()
            - word
                .trim_start_matches(['(', '[', '{', '<', '\'', '"'])
                .len();
        let candidate_with_tail = &word[leading_len..];
        let candidate = candidate_with_tail
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '>', '\'', '"']);
        let trailing = &candidate_with_tail[candidate.len()..];

        if leading_len > 0 {
            nodes.push(UiNode::styled_text(
                word[..leading_len].to_string(),
                base_style.clone(),
            ));
        }

        if candidate.starts_with("http://")
            || candidate.starts_with("https://")
            || candidate.starts_with("file://")
        {
            let link_style = TextStyle {
                color: Some(TuiColor::AnsiBlue),
                underline: true,
                ..TextStyle::default()
            };
            nodes.push(UiNode::styled_hyperlink(
                candidate.to_string(),
                link_style,
                candidate.to_string(),
            ));
        } else if looks_like_file_path(candidate) {
            let normalized = candidate.replace('\\', "/");
            let absolute = if normalized.starts_with('/')
                || normalized.as_bytes().get(1).copied() == Some(b':')
            {
                normalized
            } else if let Ok(cwd) = std::env::current_dir() {
                cwd.join(candidate).to_string_lossy().replace('\\', "/")
            } else {
                normalized
            };
            let target = if absolute.starts_with('/') {
                format!("file://{absolute}")
            } else {
                format!("file:///{absolute}")
            };
            nodes.push(UiNode::styled_hyperlink(
                candidate.to_string(),
                TextStyle {
                    color: Some(TuiColor::AnsiCyan),
                    underline: true,
                    ..base_style.clone()
                },
                target,
            ));
        } else {
            nodes.push(UiNode::styled_text(
                candidate.to_string(),
                base_style.clone(),
            ));
        }

        if !trailing.is_empty() || !whitespace.is_empty() {
            nodes.push(UiNode::styled_text(
                format!("{trailing}{whitespace}"),
                base_style.clone(),
            ));
        }
    }

    nodes
}

fn looks_like_file_path(candidate: &str) -> bool {
    if candidate.is_empty() {
        return false;
    }
    let bytes = candidate.as_bytes();
    candidate.starts_with('/')
        || candidate.starts_with("./")
        || candidate.starts_with("../")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
        || ((candidate.contains('/') || candidate.contains('\\'))
            && candidate
                .rsplit(['/', '\\'])
                .next()
                .is_some_and(|name| name.contains('.') && !name.ends_with('.')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_heading() {
        let nodes = MarkdownRenderer::default_renderer().render("# Hello World");
        assert!(!nodes.is_empty());
        let text = nodes_to_string(&nodes);
        assert!(text.contains("Hello World"));
        assert!(!text.contains('#'));
    }

    #[test]
    fn heading_levels_keep_the_requested_emphasis() {
        let h1 = MarkdownRenderer::default_renderer().render("# One");
        let h2 = MarkdownRenderer::default_renderer().render("## Two");
        let h3 = MarkdownRenderer::default_renderer().render("### Three");
        let h4 = MarkdownRenderer::default_renderer().render("#### Four");

        let style = |nodes: &[UiNode]| {
            nodes.iter().find_map(|node| match node {
                UiNode::Text(text) => Some(text.style.clone()),
                UiNode::Box { children, .. } => children.iter().find_map(|child| match child {
                    UiNode::Text(text) => Some(text.style.clone()),
                    _ => None,
                }),
                UiNode::EmptyLine => None,
            })
        };
        assert!(style(&h1).unwrap().bold);
        assert!(style(&h1).unwrap().underline);
        assert!(style(&h2).unwrap().bold);
        assert!(style(&h3).unwrap().bold);
        assert!(!style(&h4).unwrap().bold);
    }

    #[test]
    fn render_paragraph() {
        let nodes = MarkdownRenderer::default_renderer().render("这是普通段落。");
        assert!(!nodes.is_empty());
        let text = nodes_to_string(&nodes);
        assert!(text.contains("这是普通段落。"));
    }

    #[test]
    fn render_code_block() {
        let md = "```rust\nfn main() {\n    println!(\"hi\");\n}\n```";
        let nodes = MarkdownRenderer::default_renderer().render(md);
        let text = nodes_to_string(&nodes);
        assert!(text.contains("fn main"));
        assert!(text.contains("rust"));
    }

    #[test]
    fn render_inline_code() {
        let nodes = MarkdownRenderer::default_renderer().render("使用 `cargo build` 编译");
        let text = nodes_to_string(&nodes);
        assert!(text.contains("cargo build"));
    }

    #[test]
    fn render_bold() {
        let nodes = MarkdownRenderer::default_renderer().render("这是**粗体**文本");
        let text = nodes_to_string(&nodes);
        assert!(text.contains("粗体"));
    }

    #[test]
    fn render_italic() {
        let nodes = MarkdownRenderer::default_renderer().render("这是*斜体*文本");
        let text = nodes_to_string(&nodes);
        assert!(text.contains("斜体"));
    }

    #[test]
    fn render_unordered_list() {
        let md = "- 第一项\n- 第二项\n- 第三项";
        let nodes = MarkdownRenderer::default_renderer().render(md);
        let text = nodes_to_string(&nodes);
        assert!(text.contains("第一项"));
        assert!(text.contains("第二项"));
    }

    #[test]
    fn render_ordered_list() {
        let md = "1. 第一步\n2. 第二步\n3. 第三步";
        let nodes = MarkdownRenderer::default_renderer().render(md);
        let text = nodes_to_string(&nodes);
        assert!(text.contains("第一步"));
        assert!(text.contains("第二步"));
    }

    #[test]
    fn render_table() {
        let md = "| 名称 | 值 |\n|------|----|\n| a | 1 |\n| b | 2 |";
        let nodes = MarkdownRenderer::default_renderer().render(md);
        let text = nodes_to_string(&nodes);
        assert!(text.contains("名称"));
        assert!(text.contains("1"));
    }

    #[test]
    fn narrow_unicode_table_stays_aligned_and_within_width() {
        let md = "| 名称 | Description |\n|:---|---:|\n| 中文项目 | a deliberately long value |";
        let nodes = render_markdown_nodes_with_width(md, 24);
        let logical_table_lines = nodes
            .iter()
            .map(node_to_text)
            .filter(|line| line.contains('│'))
            .collect::<Vec<_>>();
        let divider_columns = logical_table_lines
            .iter()
            .filter_map(|line| line.find('│').map(|byte| text_display_width(&line[..byte])))
            .collect::<Vec<_>>();
        assert!(!divider_columns.is_empty());
        assert!(
            divider_columns.windows(2).all(|pair| pair[0] == pair[1]),
            "misaligned logical columns {divider_columns:?}: {logical_table_lines:?}"
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(24, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&UiNode::column(nodes));
        assert!(output.lines().all(|line| text_display_width(line) <= 24));
    }

    #[test]
    fn autolinks_urls_and_file_paths_without_trailing_punctuation() {
        let nodes = MarkdownRenderer::default_renderer().render(
            "See https://example.com/docs, crates/poem-tui/src/lib.rs and C:\\work\\main.ps1.",
        );
        let mut links = Vec::new();
        fn collect_links(nodes: &[UiNode], links: &mut Vec<(String, String)>) {
            for node in nodes {
                match node {
                    UiNode::Text(text) => {
                        if let Some(link) = &text.hyperlink {
                            links.push((text.text.clone(), link.clone()));
                        }
                    }
                    UiNode::Box { children, .. } => collect_links(children, links),
                    UiNode::EmptyLine => {}
                }
            }
        }
        collect_links(&nodes, &mut links);
        assert!(links.iter().any(|(text, link)| {
            text == "https://example.com/docs" && link == "https://example.com/docs"
        }));
        assert!(links.iter().any(|(text, link)| {
            text == "crates/poem-tui/src/lib.rs" && link.starts_with("file://")
        }));
        assert!(
            links
                .iter()
                .any(|(text, link)| text == "C:\\work\\main.ps1"
                    && link == "file:///C:/work/main.ps1")
        );
    }

    #[test]
    fn render_blockquote() {
        let md = "> 这是引用\n> 多行引用";
        let nodes = MarkdownRenderer::default_renderer().render(md);
        let text = nodes_to_string(&nodes);
        assert!(text.contains("这是引用"));
        assert!(text.contains("多行引用"));
    }

    #[test]
    fn render_horizontal_rule() {
        let md = "段落1\n\n---\n\n段落2";
        let nodes = MarkdownRenderer::default_renderer().render(md);
        let text = nodes_to_string(&nodes);
        assert!(text.contains("段落1"));
        assert!(text.contains("段落2"));
    }

    #[test]
    fn render_mixed_content() {
        let md = r#"# 标题

这是一段包含 `代码` 和 **粗体** 的文本。

```rust
fn hello() {
    println!("world");
}
```

- 列表项 1
- 列表项 2
"#;
        let nodes = MarkdownRenderer::default_renderer().render(md);
        assert!(!nodes.is_empty());
        let text = nodes_to_string(&nodes);
        assert!(text.contains("标题"));
        assert!(text.contains("代码"));
        assert!(text.contains("fn hello"));
        assert!(text.contains("列表项"));
    }

    #[test]
    fn render_with_options() {
        let options = MarkdownRenderOptions {
            show_line_numbers: true,
            max_width: 80,
            show_link_urls: false,
            syntax_highlighting: true,
        };
        let renderer = MarkdownRenderer::new(options);
        let nodes = renderer.render("段落文本");
        assert!(!nodes.is_empty());
    }

    #[test]
    fn width_constrained_markdown_wraps_unicode_without_losing_graphemes() {
        let markdown = "中文内容😀\u{200d}💻e\u{301}https://example.com/very-long-token";
        let nodes = render_markdown_nodes_with_width(markdown, 12);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(12, 100).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&UiNode::column(nodes));

        assert!(output.lines().all(|line| text_display_width(line) <= 12));
        assert!(output.replace('\n', "").contains(markdown));
    }

    #[test]
    fn width_constrained_markdown_wraps_styled_inline_spans() {
        let markdown = "前缀 **粗体内容跨越窄视口** 和 `long-inline-code-token`";
        let nodes = render_markdown_nodes_with_width(markdown, 10);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(10, 100).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&UiNode::column(nodes));

        assert!(output.lines().all(|line| text_display_width(line) <= 10));
        // 下一枚中文 grapheme 占 2 列；首行只剩 1 列时必须整体移到下一行。
        assert!(text_display_width(output.lines().next().unwrap_or("")) >= 9);
        let compact = output.replace('\n', "");
        assert!(compact.contains("粗体内容跨越窄视口"));
        assert!(compact.contains("long-inline-code-token"));

        let ascii = render_markdown_nodes_with_width("abc **defghijklmnop**", 10);
        let ascii_output = renderer.render(&UiNode::column(ascii));
        assert_eq!(
            text_display_width(ascii_output.lines().next().unwrap_or("")),
            10
        );
    }

    #[test]
    fn render_task_list() {
        let md = "- [x] 已完成\n- [ ] 未完成";
        let nodes = MarkdownRenderer::default_renderer().render(md);
        let text = nodes_to_string(&nodes);
        assert!(text.contains("已完成"));
        assert!(text.contains("未完成"));
    }

    /// 辅助函数：将节点列表转为纯文本。
    fn nodes_to_string(nodes: &[UiNode]) -> String {
        nodes
            .iter()
            .map(|n| node_to_text(n))
            .collect::<Vec<_>>()
            .join("\n")
    }
}
