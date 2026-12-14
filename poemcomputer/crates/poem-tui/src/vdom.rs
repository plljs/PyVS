//! 虚拟 DOM 实现。
//!
//! 对齐 Ink 的 `dom.ts`，提供 DOM 元素、文本节点和树操作。
//! 支持属性/样式设置、脏标记和事件处理器。

use crate::core::{TextStyle, TextWrap};
use crate::layout::style::LayoutStyle;
use std::collections::HashMap;

/// 元素名称。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ElementName {
    /// 根节点。
    Root,
    /// Box 容器。
    Box,
    /// 文本。
    Text,
    /// 虚拟文本（内联文本）。
    VirtualText,
    /// 链接。
    Link,
    /// 进度条。
    Progress,
    /// 原始 ANSI。
    RawAnsi,
}

/// DOM 属性值。
#[derive(Debug, Clone, PartialEq)]
pub enum AttributeValue {
    Bool(bool),
    String(String),
    Number(f64),
}

/// DOM 元素。
#[derive(Debug)]
pub struct DomElement {
    /// 元素名称。
    pub name: ElementName,
    /// 属性。
    pub attributes: HashMap<String, AttributeValue>,
    /// 子节点。
    pub children: Vec<DomNode>,
    /// 样式。
    pub style: LayoutStyle,
    /// 文本样式。
    pub text_style: TextStyle,
    /// 是否需要重新渲染。
    pub dirty: bool,
    /// 是否隐藏。
    pub hidden: bool,
    /// 事件处理器。
    pub event_handlers: HashMap<String, String>,
    /// 父节点引用（用索引表示）。
    pub parent_index: Option<usize>,
    /// 滚动偏移。
    pub scroll_top: Option<f64>,
    /// 滚动高度。
    pub scroll_height: Option<f64>,
    /// 视口高度。
    pub scroll_viewport_height: Option<f64>,
    /// 粘性滚动。
    pub sticky_scroll: bool,
    /// 文本换行模式。
    pub text_wrap: TextWrap,
}

impl DomElement {
    /// 创建新的 DOM 元素。
    pub fn new(name: ElementName) -> Self {
        Self {
            name,
            attributes: HashMap::new(),
            children: Vec::new(),
            style: LayoutStyle::default(),
            text_style: TextStyle::default(),
            dirty: true,
            hidden: false,
            event_handlers: HashMap::new(),
            parent_index: None,
            scroll_top: None,
            scroll_height: None,
            scroll_viewport_height: None,
            sticky_scroll: false,
            text_wrap: TextWrap::Wrap,
        }
    }

    /// 设置属性。
    pub fn set_attribute(&mut self, key: &str, value: AttributeValue) {
        if key == "children" {
            return;
        }
        if self.attributes.get(key) == Some(&value) {
            return;
        }
        self.attributes.insert(key.to_string(), value);
        self.dirty = true;
    }

    /// 设置样式。
    pub fn set_style(&mut self, style: LayoutStyle) {
        self.style = style;
        self.dirty = true;
    }

    /// 设置文本样式。
    pub fn set_text_style(&mut self, text_style: TextStyle) {
        self.text_style = text_style;
        self.dirty = true;
    }

    /// 添加子节点。
    pub fn append_child(&mut self, child: DomNode) {
        self.children.push(child);
        self.dirty = true;
    }

    /// 在指定位置插入子节点。
    pub fn insert_before(&mut self, new_child: DomNode, before_index: usize) {
        if before_index <= self.children.len() {
            self.children.insert(before_index, new_child);
            self.dirty = true;
        }
    }

    /// 移除子节点。
    pub fn remove_child(&mut self, index: usize) -> Option<DomNode> {
        if index < self.children.len() {
            self.dirty = true;
            Some(self.children.remove(index))
        } else {
            None
        }
    }

    /// 标记为脏。
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// 隐藏元素。
    pub fn hide(&mut self) {
        self.hidden = true;
        self.dirty = true;
    }

    /// 显示元素。
    pub fn unhide(&mut self) {
        self.hidden = false;
        self.dirty = true;
    }

    /// 获取布尔属性。
    pub fn bool_attr(&self, key: &str) -> bool {
        match self.attributes.get(key) {
            Some(AttributeValue::Bool(v)) => *v,
            _ => false,
        }
    }

    /// 获取字符串属性。
    pub fn string_attr(&self, key: &str) -> Option<&str> {
        match self.attributes.get(key) {
            Some(AttributeValue::String(v)) => Some(v),
            _ => None,
        }
    }

    /// 获取数值属性。
    pub fn number_attr(&self, key: &str) -> Option<f64> {
        match self.attributes.get(key) {
            Some(AttributeValue::Number(v)) => Some(*v),
            _ => None,
        }
    }
}

/// 文本节点。
#[derive(Debug)]
pub struct DomTextNode {
    /// 文本内容。
    pub value: String,
    /// 父节点引用。
    pub parent_index: Option<usize>,
}

impl DomTextNode {
    /// 创建文本节点。
    pub fn new(text: &str) -> Self {
        Self {
            value: text.to_string(),
            parent_index: None,
        }
    }

    /// 设置文本值。
    pub fn set_value(&mut self, text: &str) {
        self.value = text.to_string();
    }
}

/// DOM 节点。
#[derive(Debug)]
pub enum DomNode {
    /// 元素节点。
    Element(Box<DomElement>),
    /// 文本节点。
    Text(DomTextNode),
}

impl DomNode {
    /// 是否是元素节点。
    pub fn is_element(&self) -> bool {
        matches!(self, DomNode::Element(_))
    }

    /// 是否是文本节点。
    pub fn is_text(&self) -> bool {
        matches!(self, DomNode::Text(_))
    }

    /// 获取元素引用。
    pub fn as_element(&self) -> Option<&DomElement> {
        match self {
            DomNode::Element(e) => Some(e),
            _ => None,
        }
    }

    /// 获取可变元素引用。
    pub fn as_element_mut(&mut self) -> Option<&mut DomElement> {
        match self {
            DomNode::Element(e) => Some(e),
            _ => None,
        }
    }

    /// 获取文本引用。
    pub fn as_text(&self) -> Option<&DomTextNode> {
        match self {
            DomNode::Text(t) => Some(t),
            _ => None,
        }
    }

    /// 获取可变文本引用。
    pub fn as_text_mut(&mut self) -> Option<&mut DomTextNode> {
        match self {
            DomNode::Text(t) => Some(t),
            _ => None,
        }
    }

    /// 标记节点及其祖先为脏。
    pub fn mark_dirty(&mut self) {
        match self {
            DomNode::Element(e) => e.dirty = true,
            DomNode::Text(_) => {}
        }
    }
}

/// 创建元素节点。
pub fn create_element(name: ElementName) -> DomNode {
    DomNode::Element(Box::new(DomElement::new(name)))
}

/// 创建文本节点。
pub fn create_text_node(text: &str) -> DomNode {
    DomNode::Text(DomTextNode::new(text))
}

/// 添加子节点到父节点。
pub fn append_child(parent: &mut DomElement, child: DomNode) {
    parent.append_child(child);
}

/// 在指定子节点之前插入新子节点。
pub fn insert_before(parent: &mut DomElement, new_child: DomNode, before_index: usize) {
    parent.insert_before(new_child, before_index);
}

/// 移除子节点。
pub fn remove_child(parent: &mut DomElement, index: usize) -> Option<DomNode> {
    parent.remove_child(index)
}

/// 设置文本节点值。
pub fn set_text_node_value(node: &mut DomTextNode, text: &str) {
    node.set_value(text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_element_node() {
        let node = create_element(ElementName::Box);
        assert!(node.is_element());
        assert!(!node.is_text());
    }

    #[test]
    fn test_create_text_node() {
        let node = create_text_node("hello");
        assert!(node.is_text());
        assert_eq!(node.as_text().unwrap().value, "hello");
    }

    #[test]
    fn test_append_child_to_element() {
        let mut parent = DomElement::new(ElementName::Box);
        let child = create_text_node("child");
        append_child(&mut parent, child);
        assert_eq!(parent.children.len(), 1);
        assert!(parent.dirty);
    }

    #[test]
    fn test_set_attribute_marks_dirty() {
        let mut elem = DomElement::new(ElementName::Box);
        elem.dirty = false;
        elem.set_attribute("id", AttributeValue::String("test".to_string()));
        assert!(elem.dirty);
    }

    #[test]
    fn test_set_same_attribute_no_dirty() {
        let mut elem = DomElement::new(ElementName::Box);
        elem.set_attribute("id", AttributeValue::String("test".to_string()));
        elem.dirty = false;
        elem.set_attribute("id", AttributeValue::String("test".to_string()));
        assert!(!elem.dirty);
    }

    #[test]
    fn test_remove_child_from_element() {
        let mut parent = DomElement::new(ElementName::Box);
        append_child(&mut parent, create_text_node("a"));
        append_child(&mut parent, create_text_node("b"));
        parent.dirty = false;
        let removed = parent.remove_child(0);
        assert!(removed.is_some());
        assert_eq!(parent.children.len(), 1);
        assert!(parent.dirty);
    }

    #[test]
    fn test_hide_unhide() {
        let mut elem = DomElement::new(ElementName::Box);
        elem.hide();
        assert!(elem.hidden);
        assert!(elem.dirty);
        elem.dirty = false;
        elem.unhide();
        assert!(!elem.hidden);
        assert!(elem.dirty);
    }

    #[test]
    fn test_insert_before_works() {
        let mut parent = DomElement::new(ElementName::Box);
        append_child(&mut parent, create_text_node("a"));
        append_child(&mut parent, create_text_node("b"));
        insert_before(&mut parent, create_text_node("x"), 1);
        assert_eq!(parent.children.len(), 3);
    }
}
