//! Ratatui-based view components.
//!
//! This module provides ratatui widget implementations for the core TUI components:
//! - [`conversation`] — Message list with markdown rendering
//! - [`input`] — Text input with vim mode and completion
//! - [`status_bar`] — Single-line status display
//! - [`sidebar`] — Toggleable sidebar (sessions/files/tools)
//! - [`theme`] — Semantic style definitions
//! - [`markdown_widget`] — Markdown → ratatui text conversion

pub mod conversation;
pub mod input;
pub mod markdown_widget;
pub mod sidebar;
pub mod status_bar;
pub mod theme;
