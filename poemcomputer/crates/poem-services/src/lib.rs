//! PoemAI 服务层。
//!
//! 本模块对齐 TS `services/` 目录，提供所有服务功能。

pub mod analytics;
pub mod api_client;
pub mod auto_dream;
pub mod auto_mode;
pub mod compact;
pub mod extract_memories;
pub mod local_services;
pub mod memory_phase1;
pub mod memory_phase2;
pub mod memory_recall;
pub mod monitoring;
pub mod oauth;
pub mod permission_engine;
pub mod plugins;
pub mod policy_limits;
pub mod prompt_suggestion;
pub mod provider_policy;
pub mod remote_managed_settings;
pub mod session_memory;
pub mod settings_sync;
pub mod team_memory_sync;
pub mod tips;
pub mod tool_execution;
pub mod tool_hooks;
pub mod tool_orchestration;
pub mod tool_use_summary;
