//! 树形选择器组件。
//!
//! 提供可展开/折叠的树形选择 UI。

use crate::{TextStyle, TuiColor, UiNode};

/// 树节点。
#[derive(Debug, Clone, PartialEq)]
pub struct TreeNode {
    /// 节点 ID。
    pub id: String,
    /// 显示标签。
    pub label: String,
    /// 子节点。
    pub children: Vec<TreeNode>,
    /// 是否展开。
    pub expanded: bool,
    /// 是否选中。
    pub selected: bool,
    /// 是否禁用。
    pub disabled: bool,
    /// 图标。
    pub icon: Option<&'static str>,
}

impl TreeNode {
    /// 创建节点。
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            children: Vec::new(),
            expanded: false,
            selected: false,
            disabled: false,
            icon: None,
        }
    }

    /// 添加子节点。
    pub fn with_child(mut self, child: TreeNode) -> Self {
        self.children.push(child);
        self
    }

    /// 设置展开。
    pub fn with_expanded(mut self, expanded: bool) -> Self {
        self.expanded = expanded;
        self
    }

    /// 设置图标。
    pub fn with_icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 是否有子节点。
    pub fn has_children(&self) -> bool {
        !self.children.is_empty()
    }
}

/// 树形选择器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct TreeSelectState {
    /// 根节点列表。
    pub nodes: Vec<TreeNode>,
    /// 当前光标节点 ID。
    pub cursor_id: Option<String>,
    /// 是否激活。
    pub active: bool,
    /// 可见节点数。
    pub visible_rows: usize,
}

impl TreeSelectState {
    /// 创建树形选择器。
    pub fn new(nodes: Vec<TreeNode>) -> Self {
        Self {
            nodes,
            cursor_id: None,
            active: true,
            visible_rows: 15,
        }
    }

    /// 展开/折叠节点。
    pub fn toggle(&mut self, id: &str) {
        Self::toggle_in_nodes(&mut self.nodes, id);
    }

    fn toggle_in_nodes(nodes: &mut [TreeNode], id: &str) {
        for node in nodes.iter_mut() {
            if node.id == id {
                node.expanded = !node.expanded;
                return;
            }
            Self::toggle_in_nodes(&mut node.children, id);
        }
    }

    /// 选择节点。
    pub fn select(&mut self, id: &str) {
        Self::deselect_all(&mut self.nodes);
        Self::select_in_nodes(&mut self.nodes, id);
    }

    fn deselect_all(nodes: &mut [TreeNode]) {
        for node in nodes.iter_mut() {
            node.selected = false;
            Self::deselect_all(&mut node.children);
        }
    }

    fn select_in_nodes(nodes: &mut [TreeNode], id: &str) -> bool {
        for node in nodes.iter_mut() {
            if node.id == id {
                node.selected = true;
                return true;
            }
            if Self::select_in_nodes(&mut node.children, id) {
                return true;
            }
        }
        false
    }

    /// 渲染树。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();
        self.render_nodes(&self.nodes, 0, &mut rows);
        UiNode::column(rows)
    }

    fn render_nodes(&self, nodes: &[TreeNode], depth: usize, rows: &mut Vec<UiNode>) {
        for node in nodes {
            let indent = "  ".repeat(depth);
            let toggle = if node.has_children() {
                if node.expanded { "▼ " } else { "▶ " }
            } else {
                "  "
            };

            let icon = node.icon.unwrap_or("");
            let style = if node.selected {
                TextStyle::color(TuiColor::Suggestion)
            } else if node.disabled {
                TextStyle::dim()
            } else {
                TextStyle::default()
            };

            let mut parts = vec![
                UiNode::styled_text(&indent, TextStyle::default()),
                UiNode::styled_text(toggle, TextStyle::dim()),
            ];
            if !icon.is_empty() {
                parts.push(UiNode::styled_text(
                    format!("{} ", icon),
                    TextStyle::default(),
                ));
            }
            parts.push(UiNode::styled_text(&node.label, style));

            rows.push(UiNode::row(parts));

            if node.expanded && node.has_children() {
                self.render_nodes(&node.children, depth + 1, rows);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tree() -> Vec<TreeNode> {
        vec![
            TreeNode::new("src", "src")
                .with_icon("📁")
                .with_expanded(true)
                .with_child(TreeNode::new("main", "main.rs").with_icon("📄"))
                .with_child(
                    TreeNode::new("lib", "lib.rs")
                        .with_icon("📄")
                        .with_child(TreeNode::new("mod1", "mod1.rs")),
                ),
            TreeNode::new("tests", "tests").with_icon("📁"),
        ]
    }

    #[test]
    fn tree_node_new() {
        let node = TreeNode::new("test", "Test");
        assert_eq!(node.id, "test");
        assert!(!node.has_children());
    }

    #[test]
    fn tree_node_with_children() {
        let node = TreeNode::new("parent", "Parent").with_child(TreeNode::new("child", "Child"));
        assert!(node.has_children());
    }

    #[test]
    fn tree_select_new() {
        let state = TreeSelectState::new(sample_tree());
        assert_eq!(state.nodes.len(), 2);
    }

    #[test]
    fn tree_select_toggle() {
        let mut state = TreeSelectState::new(sample_tree());
        state.toggle("tests");
        assert!(state.nodes[1].expanded);
        state.toggle("tests");
        assert!(!state.nodes[1].expanded);
    }

    #[test]
    fn tree_select_select() {
        let mut state = TreeSelectState::new(sample_tree());
        state.select("main");
        // 找到选中的节点
        fn find_selected(nodes: &[TreeNode]) -> Option<&str> {
            for node in nodes {
                if node.selected {
                    return Some(&node.id);
                }
                if let Some(id) = find_selected(&node.children) {
                    return Some(id);
                }
            }
            None
        }
        assert_eq!(find_selected(&state.nodes), Some("main"));
    }

    #[test]
    fn tree_select_render() {
        let state = TreeSelectState::new(sample_tree());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("src"));
        assert!(output.contains("main.rs"));
        assert!(output.contains("tests"));
    }

    #[test]
    fn tree_select_render_collapsed() {
        let mut nodes = sample_tree();
        nodes[0].expanded = false;
        let state = TreeSelectState::new(nodes);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("src"));
        // 折叠时子节点不应可见
        assert!(!output.contains("main.rs"));
    }
}
