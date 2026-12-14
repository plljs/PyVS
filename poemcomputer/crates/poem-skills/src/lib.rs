//! PoemAI 技能系统。
//!
//! 本 crate 重建 skill discovery、trigger、ranking 和 injection 的核心逻辑。
//!
//! ## 功能
//!
//! - **技能发现**: 从用户配置、插件和远程源加载技能
//! - **触发匹配**: 支持精确匹配和通配符匹配
//! - **排名算法**: 根据输入内容对技能进行相关性排序
//! - **上下文注入**: 将技能内容注入到模型上下文
//! - **外部加载**: 从本地目录和远程仓库加载自定义技能
//! - **依赖管理**: 处理技能间的依赖关系
//! - **热加载**: 可选的文件系统监听，自动重新加载变更的技能

pub mod argument_substitution;
pub mod dependencies;
pub mod discovery;
pub mod enhanced_ranking;
pub mod error;
pub mod file_extraction;
pub mod injection;
pub mod loader;
pub mod mentions;
pub mod ranking;
pub mod trigger;

#[cfg(feature = "hot-reload")]
pub mod watcher;

pub use argument_substitution::{
    SkillShellError, execute_shell_commands_in_prompt, substitute_arguments,
};
pub use dependencies::{DependencyGraph, DependencyResolver, SkillDependency, parse_dependencies};
pub use discovery::{
    InjectionMode, RuntimeCommandBinding, ShadowedSkill, Skill, SkillCatalog, SkillEffort,
    SkillExecutionContext, SkillLoadedFrom, SkillMcpSource, SkillPluginMetadata,
    SkillPluginUserConfig, SkillScope, SkillShell,
};
pub use error::SkillError;
pub use file_extraction::{
    ExtractResult, extract_skill_files, prepend_base_dir, resolve_skill_file_path,
};
pub use injection::{InjectedSkill, SkillInjector};
pub use loader::{ConfigHash, SkillLoader, SkillRegistry, SkillsService, SkillsSnapshot};
pub use mentions::{
    InMemoryInvocationLog, MentionResolution, MentionSyntax, SkillInvocationObserver,
    SkillInvocationRecord, SkillMention, SkillTrigger, extract_skill_mentions, resolve_mention,
    shadowing_note,
};
pub use ranking::{RankedSkill, SkillRanker};
pub use trigger::{TriggerMatch, TriggerRule};

#[cfg(feature = "hot-reload")]
pub use watcher::{
    SkillChangeEvent, SkillChangeType, SkillWatcher, SkillWatcherError, skill_generation,
    start_watching, stop_watching,
};
