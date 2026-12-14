//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：plans.rs
//! 作者：JensenLi
//! 时间：2026/6

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use poem_i18n::t_with_params;
use poem_protocol::SessionId;
use poem_word_slug::generate_word_slug;

use crate::SessionError;

/// 旧版计划 slug 的最大碰撞重试次数。
///
/// TypeScript `getPlanSlug()` 会尝试 10 次生成不与 `{slug}.md` 冲突的文件名；
/// 如果 10 次仍然冲突，也会缓存最后一次生成的 slug。
const MAX_SLUG_RETRIES: usize = 10;

/// 生成旧版 word slug 的抽象。
///
/// 该 trait 让测试可以注入确定性候选，同时让生产逻辑保持与 TS
/// `generateWordSlug()` 相同的三段词结构。
pub trait WordSlugGenerator {
    /// 生成一个 `adjective-verb-noun` 格式的 slug。
    ///
    /// 返回错误只表示随机源或生成器自身不可用；调用方负责处理文件名碰撞。
    fn generate_word_slug(&mut self) -> Result<String, SessionError>;
}

/// 默认 word slug 生成器。
///
/// 生产逻辑复用 `poem-word-slug` 中从 TS `words.ts` 迁入的完整词表和随机算法。
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultWordSlugGenerator;

impl WordSlugGenerator for DefaultWordSlugGenerator {
    /// 生成默认计划 slug。
    fn generate_word_slug(&mut self) -> Result<String, SessionError> {
        generate_word_slug().map_err(|error| SessionError::InvalidInput {
            reason: error.to_string(),
        })
    }
}

/// 计划 slug 缓存。
///
/// 旧版 TS 将 slug 缓存在 `sessionId -> slug` 的全局 Map 中。Rust 版先用显式对象承载，
/// 便于 CLI/TUI/session restore 后续按会话注入和清理。
#[derive(Debug, Default, Clone)]
pub struct PlanSlugCache {
    /// 每个会话对应的计划 slug。
    slugs: HashMap<SessionId, String>,
}

/// fork 计划文件复制结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkedPlanCopy {
    /// 原会话计划文件路径。
    pub original_path: PathBuf,
    /// fork 目标会话的新计划文件路径。
    pub new_path: PathBuf,
    /// fork 目标会话的新 slug。
    pub new_slug: String,
}

impl PlanSlugCache {
    /// 创建空的计划 slug 缓存。
    pub fn new() -> Self {
        Self::default()
    }

    /// 获取或生成指定会话的计划 slug。
    ///
    /// `session_id` 是当前会话；`plans_dir` 是已经解析好的计划目录；`generator`
    /// 提供候选 slug。函数会按 TS 语义懒生成并缓存：第一次访问时最多重试 10 次避开
    /// 已存在的 `{slug}.md`，后续访问直接返回缓存值。
    pub fn get_or_generate_with(
        &mut self,
        session_id: &SessionId,
        plans_dir: &Path,
        generator: &mut impl WordSlugGenerator,
    ) -> Result<String, SessionError> {
        if let Some(slug) = self.slugs.get(session_id) {
            return Ok(slug.clone());
        }

        let mut slug = None;
        for _ in 0..MAX_SLUG_RETRIES {
            let candidate = generator.generate_word_slug()?;
            let file_path = plans_dir.join(format!("{candidate}.md"));
            let exists = file_path.try_exists().map_err(|error| {
                SessionError::io(
                    t_with_params(
                        "session.checkPlanFileExistsFailed",
                        &[("path", &file_path.display().to_string())],
                    ),
                    error,
                )
            })?;
            slug = Some(candidate);
            if !exists {
                break;
            }
        }

        let slug = slug.ok_or_else(|| SessionError::InvalidInput {
            reason: t_with_params("session.generatePlanSlugFailedNoCandidates", &[]),
        })?;
        self.slugs.insert(session_id.clone(), slug.clone());
        Ok(slug)
    }

    /// 使用默认生成器获取或生成指定会话的计划 slug。
    pub fn get_or_generate(
        &mut self,
        session_id: &SessionId,
        plans_dir: &Path,
    ) -> Result<String, SessionError> {
        self.get_or_generate_with(session_id, plans_dir, &mut DefaultWordSlugGenerator)
    }

    /// 为指定会话设置计划 slug。
    ///
    /// 该函数对应 TS `setPlanSlug(sessionId, slug)`，主要用于 resume 时复用原会话 slug。
    pub fn set(&mut self, session_id: SessionId, slug: impl Into<String>) {
        self.slugs.insert(session_id, slug.into());
    }

    /// 清除指定会话的计划 slug。
    ///
    /// 该函数对应 TS `clearPlanSlug(sessionId)`。
    pub fn clear(&mut self, session_id: &SessionId) {
        self.slugs.remove(session_id);
    }

    /// 清除所有会话的计划 slug。
    ///
    /// 该函数对应 TS `clearAllPlanSlugs()`，用于 `/clear` 同时释放子会话 slug。
    pub fn clear_all(&mut self) {
        self.slugs.clear();
    }

    /// 返回指定会话和 agent 的计划文件路径。
    ///
    /// 主会话返回 `{plans_dir}/{slug}.md`；子 agent 返回
    /// `{plans_dir}/{slug}-agent-{agentId}.md`，与 TS `getPlanFilePath(agentId)` 一致。
    pub fn plan_file_path(
        &mut self,
        session_id: &SessionId,
        plans_dir: &Path,
        agent_id: Option<&str>,
    ) -> Result<PathBuf, SessionError> {
        let slug = self.get_or_generate(session_id, plans_dir)?;
        Ok(plan_file_path_for_slug(plans_dir, &slug, agent_id))
    }

    /// 返回指定会话和 agent 的计划文件路径，并使用调用方提供的生成器。
    ///
    /// 该函数主要用于测试碰撞与缓存语义，也可供后续上层恢复逻辑注入固定 slug。
    pub fn plan_file_path_with(
        &mut self,
        session_id: &SessionId,
        plans_dir: &Path,
        agent_id: Option<&str>,
        generator: &mut impl WordSlugGenerator,
    ) -> Result<PathBuf, SessionError> {
        let slug = self.get_or_generate_with(session_id, plans_dir, generator)?;
        Ok(plan_file_path_for_slug(plans_dir, &slug, agent_id))
    }

    /// 读取指定会话和 agent 的计划内容。
    ///
    /// 该函数对应 TS `getPlan(agentId)`：目标文件不存在时返回 `Ok(None)`；
    /// 其他 IO 错误会被保留为 `SessionError`，方便上层记录或展示诊断。
    pub fn read_plan(
        &mut self,
        session_id: &SessionId,
        plans_dir: &Path,
        agent_id: Option<&str>,
    ) -> Result<Option<String>, SessionError> {
        let file_path = self.plan_file_path(session_id, plans_dir, agent_id)?;
        read_plan_file(&file_path)
    }

    /// 使用调用方提供的生成器读取计划内容。
    ///
    /// 该函数主要服务测试和后续恢复流程，让调用方可以控制首次生成的 slug。
    pub fn read_plan_with(
        &mut self,
        session_id: &SessionId,
        plans_dir: &Path,
        agent_id: Option<&str>,
        generator: &mut impl WordSlugGenerator,
    ) -> Result<Option<String>, SessionError> {
        let file_path = self.plan_file_path_with(session_id, plans_dir, agent_id, generator)?;
        read_plan_file(&file_path)
    }

    /// 为 fork 会话复制主计划文件。
    ///
    /// TS `copyPlanForFork()` 不复用原 slug，而是先为目标 session 调用
    /// `getPlanSlug(targetSessionId)` 生成新 slug，再把 `{originalSlug}.md` 复制到
    /// `{newSlug}.md`。原文件不存在时返回 `Ok(None)`。
    pub fn copy_plan_for_fork_with(
        &mut self,
        original_slug: &str,
        target_session_id: &SessionId,
        plans_dir: &Path,
        generator: &mut impl WordSlugGenerator,
    ) -> Result<Option<ForkedPlanCopy>, SessionError> {
        let original_path = plan_file_path_for_slug(plans_dir, original_slug, None);
        let new_slug = self.get_or_generate_with(target_session_id, plans_dir, generator)?;
        let new_path = plan_file_path_for_slug(plans_dir, &new_slug, None);
        match std::fs::copy(&original_path, &new_path) {
            Ok(_) => Ok(Some(ForkedPlanCopy {
                original_path,
                new_path,
                new_slug,
            })),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(SessionError::io(
                t_with_params(
                    "session.copyForkPlanFailed",
                    &[
                        ("from", &original_path.display().to_string()),
                        ("to", &new_path.display().to_string()),
                    ],
                ),
                error,
            )),
        }
    }

    /// 使用默认 word slug 生成器为 fork 会话复制主计划文件。
    pub fn copy_plan_for_fork(
        &mut self,
        original_slug: &str,
        target_session_id: &SessionId,
        plans_dir: &Path,
    ) -> Result<Option<ForkedPlanCopy>, SessionError> {
        self.copy_plan_for_fork_with(
            original_slug,
            target_session_id,
            plans_dir,
            &mut DefaultWordSlugGenerator,
        )
    }
}

/// 根据已知 slug 拼出计划文件路径。
fn plan_file_path_for_slug(plans_dir: &Path, slug: &str, agent_id: Option<&str>) -> PathBuf {
    match agent_id {
        Some(agent_id) => plans_dir.join(format!("{slug}-agent-{agent_id}.md")),
        None => plans_dir.join(format!("{slug}.md")),
    }
}

/// 读取计划文件内容。
///
/// `file_path` 是已经由 slug/path API 生成的路径；文件不存在时按 TS `getPlan()`
/// 语义返回空值，其他错误返回给调用方处理。
fn read_plan_file(file_path: &Path) -> Result<Option<String>, SessionError> {
    match std::fs::read_to_string(file_path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(SessionError::io(
            t_with_params(
                "session.readPlanFileFailed",
                &[("path", &file_path.display().to_string())],
            ),
            error,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{DefaultWordSlugGenerator, PlanSlugCache, WordSlugGenerator};
    use crate::SessionError;
    use poem_i18n::t_with_params;
    use poem_protocol::SessionId;
    use poem_word_slug::{ADJECTIVES, NOUNS, VERBS};

    /// 确定性 slug 生成器。
    struct FixedSlugGenerator {
        /// 待返回的候选 slug。
        candidates: Vec<&'static str>,
        /// 当前读取位置。
        index: usize,
    }

    impl FixedSlugGenerator {
        /// 创建固定候选生成器。
        fn new(candidates: Vec<&'static str>) -> Self {
            Self {
                candidates,
                index: 0,
            }
        }
    }

    impl WordSlugGenerator for FixedSlugGenerator {
        /// 按顺序返回候选 slug。
        fn generate_word_slug(&mut self) -> Result<String, SessionError> {
            let candidate =
                self.candidates
                    .get(self.index)
                    .ok_or_else(|| SessionError::InvalidInput {
                        reason: t_with_params("session.testSlugCandidatesInsufficient", &[]),
                    })?;
            self.index += 1;
            Ok((*candidate).to_string())
        }
    }

    /// 校验同一会话只生成一次 slug。
    #[test]
    fn plan_slug_is_cached_per_session_like_ts() {
        let temp = tempfile::tempdir().unwrap();
        let session_id = SessionId::new("session-plan-cache").unwrap();
        let mut cache = PlanSlugCache::new();
        let mut generator =
            FixedSlugGenerator::new(vec!["bright-building-anchor", "calm-crafting-atlas"]);

        let first = cache
            .get_or_generate_with(&session_id, temp.path(), &mut generator)
            .unwrap();
        let second = cache
            .get_or_generate_with(&session_id, temp.path(), &mut generator)
            .unwrap();

        assert_eq!(first, "bright-building-anchor");
        assert_eq!(second, first);
        assert_eq!(generator.index, 1);
    }

    /// 校验碰撞时最多沿用 TS 规则继续生成候选。
    #[test]
    fn plan_slug_retries_when_plan_file_exists_like_ts() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("bright-building-anchor.md"), "old").unwrap();
        let session_id = SessionId::new("session-plan-collision").unwrap();
        let mut cache = PlanSlugCache::new();
        let mut generator =
            FixedSlugGenerator::new(vec!["bright-building-anchor", "calm-crafting-atlas"]);

        let slug = cache
            .get_or_generate_with(&session_id, temp.path(), &mut generator)
            .unwrap();

        assert_eq!(slug, "calm-crafting-atlas");
        assert_eq!(generator.index, 2);
    }

    /// 校验 10 次都冲突时缓存最后一个候选，保持 TS 的 break-only 语义。
    #[test]
    fn plan_slug_keeps_tenth_conflicting_candidate_like_ts() {
        let temp = tempfile::tempdir().unwrap();
        let candidates = (0..10)
            .map(|index| format!("bright-building-anchor-{index}"))
            .collect::<Vec<_>>();
        for candidate in &candidates {
            std::fs::write(temp.path().join(format!("{candidate}.md")), "old").unwrap();
        }
        let leaked = candidates
            .iter()
            .map(|candidate| Box::leak(candidate.clone().into_boxed_str()) as &'static str)
            .collect::<Vec<_>>();
        let session_id = SessionId::new("session-plan-all-collide").unwrap();
        let mut cache = PlanSlugCache::new();
        let mut generator = FixedSlugGenerator::new(leaked);

        let slug = cache
            .get_or_generate_with(&session_id, temp.path(), &mut generator)
            .unwrap();

        assert_eq!(slug, "bright-building-anchor-9");
        assert_eq!(generator.index, 10);
    }

    /// 校验主会话和 agent 计划文件路径格式与 TS 一致。
    #[test]
    fn plan_file_path_uses_slug_and_agent_suffix_like_ts() {
        let temp = tempfile::tempdir().unwrap();
        let session_id = SessionId::new("session-plan-path").unwrap();
        let mut cache = PlanSlugCache::new();
        let mut generator = FixedSlugGenerator::new(vec!["bright-building-anchor"]);

        let main_path = cache
            .plan_file_path_with(&session_id, temp.path(), None, &mut generator)
            .unwrap();
        let agent_path = cache
            .plan_file_path_with(&session_id, temp.path(), Some("worker-a"), &mut generator)
            .unwrap();

        assert_eq!(main_path, temp.path().join("bright-building-anchor.md"));
        assert_eq!(
            agent_path,
            temp.path().join("bright-building-anchor-agent-worker-a.md")
        );
        assert_eq!(generator.index, 1);
    }

    /// 校验 set、clear 和 clear_all 与 TS 缓存 API 语义一致。
    #[test]
    fn plan_slug_cache_set_and_clear_match_ts_api() {
        let temp = tempfile::tempdir().unwrap();
        let first = SessionId::new("session-plan-first").unwrap();
        let second = SessionId::new("session-plan-second").unwrap();
        let mut cache = PlanSlugCache::new();

        cache.set(first.clone(), "resume-slug");
        cache.set(second.clone(), "fork-slug");
        assert_eq!(
            cache
                .get_or_generate_with(
                    &first,
                    temp.path(),
                    &mut FixedSlugGenerator::new(vec!["unused"])
                )
                .unwrap(),
            "resume-slug"
        );

        cache.clear(&first);
        assert_eq!(
            cache
                .get_or_generate_with(
                    &first,
                    temp.path(),
                    &mut FixedSlugGenerator::new(vec!["fresh-slug"])
                )
                .unwrap(),
            "fresh-slug"
        );

        cache.clear_all();
        assert_eq!(
            cache
                .get_or_generate_with(
                    &second,
                    temp.path(),
                    &mut FixedSlugGenerator::new(vec!["after-clear-all"])
                )
                .unwrap(),
            "after-clear-all"
        );
    }

    /// 校验默认生成器保持三段词 slug 形状。
    #[test]
    fn default_plan_slug_generator_uses_word_slug_shape() {
        let mut generator = DefaultWordSlugGenerator;
        let slug = generator.generate_word_slug().unwrap();
        let parts = slug.split('-').collect::<Vec<_>>();

        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|part| !part.is_empty()));
        assert!(ADJECTIVES.contains(&parts[0]));
        assert!(VERBS.contains(&parts[1]));
        assert!(NOUNS.contains(&parts[2]));
    }

    /// 校验读取计划文件时，缺失文件返回空值，存在文件返回内容。
    #[test]
    fn read_plan_returns_content_or_none_like_ts_get_plan() {
        let temp = tempfile::tempdir().unwrap();
        let session_id = SessionId::new("session-plan-read").unwrap();
        let mut cache = PlanSlugCache::new();
        let mut generator = FixedSlugGenerator::new(vec!["bright-building-anchor"]);

        let missing = cache
            .read_plan_with(&session_id, temp.path(), None, &mut generator)
            .expect("missing plan should be readable as none");
        assert_eq!(missing, None);

        std::fs::write(temp.path().join("bright-building-anchor.md"), "1. Patch").unwrap();
        let content = cache
            .read_plan_with(&session_id, temp.path(), None, &mut generator)
            .unwrap();
        assert_eq!(content.as_deref(), Some("1. Patch"));
        assert_eq!(generator.index, 1);
    }

    /// 校验 fork 计划复制会为目标 session 生成新 slug，不复用原 slug。
    #[test]
    fn copy_plan_for_fork_generates_new_slug_and_copies_original_like_ts() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(
            temp.path().join("amber-coding-river.md"),
            "1. Original plan",
        )
        .unwrap();
        let target_session_id = SessionId::new("session-plan-fork-target").unwrap();
        let mut cache = PlanSlugCache::new();
        let mut generator = FixedSlugGenerator::new(vec!["bright-building-anchor"]);

        let copied = cache
            .copy_plan_for_fork_with(
                "amber-coding-river",
                &target_session_id,
                temp.path(),
                &mut generator,
            )
            .unwrap()
            .expect("fork plan should be copied");

        assert_eq!(
            copied.original_path,
            temp.path().join("amber-coding-river.md")
        );
        assert_eq!(
            copied.new_path,
            temp.path().join("bright-building-anchor.md")
        );
        assert_eq!(copied.new_slug, "bright-building-anchor");
        assert_eq!(
            std::fs::read_to_string(temp.path().join("bright-building-anchor.md")).unwrap(),
            "1. Original plan"
        );
        assert_eq!(
            cache
                .get_or_generate_with(
                    &target_session_id,
                    temp.path(),
                    &mut FixedSlugGenerator::new(vec!["unused"])
                )
                .unwrap(),
            "bright-building-anchor"
        );
        assert_eq!(generator.index, 1);
    }

    /// 校验 fork 原计划缺失时返回空，但仍按 TS 顺序缓存目标 session 新 slug。
    #[test]
    fn copy_plan_for_fork_missing_original_returns_none_after_generating_target_slug_like_ts() {
        let temp = tempfile::tempdir().unwrap();
        let target_session_id = SessionId::new("session-plan-fork-missing").unwrap();
        let mut cache = PlanSlugCache::new();
        let mut generator = FixedSlugGenerator::new(vec!["bright-building-anchor"]);

        let copied = cache
            .copy_plan_for_fork_with(
                "amber-coding-river",
                &target_session_id,
                temp.path(),
                &mut generator,
            )
            .unwrap();

        assert_eq!(copied, None);
        assert_eq!(
            cache
                .get_or_generate_with(
                    &target_session_id,
                    temp.path(),
                    &mut FixedSlugGenerator::new(vec!["unused"])
                )
                .unwrap(),
            "bright-building-anchor"
        );
        assert_eq!(generator.index, 1);
    }

    /// 校验 fork 复制沿用 TS copyFile 语义：目标文件已存在时会被原计划内容覆盖。
    #[test]
    fn copy_plan_for_fork_overwrites_existing_target_file_like_node_copy_file() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(
            temp.path().join("amber-coding-river.md"),
            "1. Original plan",
        )
        .unwrap();
        std::fs::write(
            temp.path().join("bright-building-anchor.md"),
            "old fork plan",
        )
        .unwrap();
        let target_session_id = SessionId::new("session-plan-fork-overwrite").unwrap();
        let mut cache = PlanSlugCache::new();
        cache.set(target_session_id.clone(), "bright-building-anchor");
        let mut generator = FixedSlugGenerator::new(vec!["unused"]);

        let copied = cache
            .copy_plan_for_fork_with(
                "amber-coding-river",
                &target_session_id,
                temp.path(),
                &mut generator,
            )
            .unwrap()
            .expect("fork plan should be copied over existing target");

        assert_eq!(
            copied.new_path,
            temp.path().join("bright-building-anchor.md")
        );
        assert_eq!(
            std::fs::read_to_string(temp.path().join("bright-building-anchor.md")).unwrap(),
            "1. Original plan"
        );
        assert_eq!(generator.index, 0);
    }
}
