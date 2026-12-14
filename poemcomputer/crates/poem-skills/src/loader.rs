//! 从文件系统和远程源加载外部技能。
//!
//! 提供以下加载功能：
//! - 本地目录（`.poem/skills/`）
//! - 远程 Git 仓库
//! - 技能包

use crate::discovery::{Skill, SkillLoadedFrom, validate_skill_name};
use crate::error::SkillError;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 外部源技能加载器。
pub struct SkillLoader {
    /// 技能存储基础目录。
    base_dir: PathBuf,
    /// 已加载技能缓存。
    cache: HashMap<String, Skill>,
}

impl SkillLoader {
    /// 使用指定基础目录创建新的技能加载器。
    pub fn new(base_dir: impl Into<PathBuf>) -> Self {
        Self {
            base_dir: base_dir.into(),
            cache: HashMap::new(),
        }
    }

    /// 使用默认 .poem 目录创建技能加载器。
    pub fn with_default_dir() -> Result<Self, SkillError> {
        let base_dir = dirs::config_dir()
            .ok_or_else(|| SkillError::InvalidInput {
                reason: "Cannot determine config directory".to_string(),
            })?
            .join("poem")
            .join("skills");

        Ok(Self::new(base_dir))
    }

    /// 从技能目录加载所有技能。
    pub fn load_all(&mut self) -> Result<Vec<Skill>, SkillError> {
        let mut skills = Vec::new();

        // Ensure directory exists
        if !self.base_dir.exists() {
            std::fs::create_dir_all(&self.base_dir)?;
            return Ok(skills);
        }

        // 从技能目录加载（skill-name/SKILL.md 格式）
        let entries: Vec<_> = std::fs::read_dir(&self.base_dir)?.collect();
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                if let Some(skill) = self.load_skill_from_dir(&path)? {
                    let name = skill.name.clone();
                    self.cache.insert(name, skill.clone());
                    skills.push(skill);
                }
            }
        }

        // Load standalone .md files
        let entries: Vec<_> = std::fs::read_dir(&self.base_dir)?.collect();
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.extension().map(|e| e == "md").unwrap_or(false) {
                if let Some(skill) = self.load_skill_from_file(&path)? {
                    if !self.cache.contains_key(&skill.name) {
                        let name = skill.name.clone();
                        self.cache.insert(name, skill.clone());
                        skills.push(skill);
                    }
                }
            }
        }

        Ok(skills)
    }

    /// 从目录加载技能（查找 SKILL.md）。
    pub fn load_skill_from_dir(&self, dir: &Path) -> Result<Option<Skill>, SkillError> {
        let skill_file = dir.join("SKILL.md");
        if !skill_file.exists() {
            return Ok(None);
        }

        let canonical_dir = std::fs::canonicalize(dir)?;
        let canonical_skill_file = std::fs::canonicalize(&skill_file)?;
        if !canonical_skill_file.starts_with(&canonical_dir) {
            return Err(SkillError::InvalidInput {
                reason: format!(
                    "skill file escapes its containing directory: {}",
                    skill_file.display()
                ),
            });
        }

        let skill_name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "unknown".to_string());

        let content = std::fs::read_to_string(&skill_file)?;

        let mut skill = Skill::parse_skill_md_with_name(&content, Some(&skill_name))?;
        skill.loaded_from = SkillLoadedFrom::Skills;
        skill.source_file = Some(skill_file.to_string_lossy().to_string());
        skill.path = Some(dir.to_string_lossy().to_string());

        Ok(Some(skill))
    }

    /// 从独立 markdown 文件加载技能。
    pub fn load_skill_from_file(&self, path: &Path) -> Result<Option<Skill>, SkillError> {
        if !path.exists() {
            return Ok(None);
        }

        let skill_name = path
            .file_stem()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "unknown".to_string());

        let content = std::fs::read_to_string(path)?;

        let mut skill = Skill::parse_skill_md_with_name(&content, Some(&skill_name))?;
        skill.loaded_from = SkillLoadedFrom::Skills;
        skill.source_file = Some(path.to_string_lossy().to_string());

        Ok(Some(skill))
    }

    /// 从远程 Git 仓库加载技能。
    #[cfg(feature = "git")]
    pub async fn load_from_git(
        &mut self,
        url: &str,
        name: Option<&str>,
    ) -> Result<Skill, SkillError> {
        use git2::Repository;

        let skill_name = name.unwrap_or_else(|| url.split('/').last().unwrap_or("remote-skill"));

        let target_dir = self.base_dir.join(skill_name);

        // 克隆或更新仓库
        if target_dir.exists() {
            // Update existing repository
            let repo = Repository::open(&target_dir).map_err(|e| SkillError::RemoteError {
                url: url.to_string(),
                source: e.to_string(),
            })?;

            let mut remote = repo
                .find_remote("origin")
                .map_err(|e| SkillError::RemoteError {
                    url: url.to_string(),
                    source: e.to_string(),
                })?;

            remote
                .fetch(&["refs/heads/main:refs/heads/main"], None, None)
                .map_err(|e| SkillError::RemoteError {
                    url: url.to_string(),
                    source: e.to_string(),
                })?;
        } else {
            // Clone new repository
            Repository::clone(url, &target_dir).map_err(|e| SkillError::RemoteError {
                url: url.to_string(),
                source: e.to_string(),
            })?;
        }

        // 从克隆的仓库加载技能
        let skill =
            self.load_skill_from_dir(&target_dir)?
                .ok_or_else(|| SkillError::InvalidInput {
                    reason: "No SKILL.md found in repository".to_string(),
                })?;

        self.cache.insert(skill.name.clone(), skill.clone());
        Ok(skill)
    }

    /// 按名称获取缓存的技能。
    pub fn get(&self, name: &str) -> Option<&Skill> {
        self.cache.get(name)
    }

    /// 获取所有缓存的技能。
    pub fn cached(&self) -> &HashMap<String, Skill> {
        &self.cache
    }

    /// 清除技能缓存。
    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    /// 获取基础目录。
    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    /// 安装技能到技能目录。
    pub fn install(&self, skill: &Skill) -> Result<PathBuf, SkillError> {
        validate_storage_name(&skill.name)?;
        let skill_dir = self.base_dir.join(&skill.name);

        // Create directory
        std::fs::create_dir_all(&skill_dir).map_err(|e| SkillError::IoError {
            path: skill_dir.clone(),
            source: e.to_string(),
        })?;

        // Write SKILL.md
        let skill_file = skill_dir.join("SKILL.md");
        let content = self.render_skill_md(skill);

        std::fs::write(&skill_file, content).map_err(|e| SkillError::IoError {
            path: skill_file.clone(),
            source: e.to_string(),
        })?;

        Ok(skill_dir)
    }

    /// 按名称卸载技能。
    pub fn uninstall(&self, name: &str) -> Result<(), SkillError> {
        validate_storage_name(name)?;
        let skill_dir = self.base_dir.join(name);

        if skill_dir.exists() {
            std::fs::remove_dir_all(&skill_dir).map_err(|e| SkillError::IoError {
                path: skill_dir.clone(),
                source: e.to_string(),
            })?;
        }

        // 同时检查独立的 .md 文件
        let skill_file = self.base_dir.join(format!("{}.md", name));
        if skill_file.exists() {
            std::fs::remove_file(&skill_file).map_err(|e| SkillError::IoError {
                path: skill_file,
                source: e.to_string(),
            })?;
        }

        Ok(())
    }

    /// 将技能渲染为 SKILL.md 格式。
    fn render_skill_md(&self, skill: &Skill) -> String {
        let mut content = String::new();

        // Frontmatter
        content.push_str("---\n");
        content.push_str(&format!("name: {}\n", yaml_scalar(&skill.name)));

        if let Some(ref display_name) = skill.display_name {
            content.push_str(&format!("display_name: {}\n", yaml_scalar(display_name)));
        }

        content.push_str(&format!(
            "description: {}\n",
            yaml_scalar(&skill.description)
        ));

        if !skill.triggers.is_empty() {
            content.push_str(&format!("triggers: {}\n", yaml_list(&skill.triggers)));
        }

        if let Some(ref model) = skill.model {
            content.push_str(&format!("model: {}\n", yaml_scalar(model)));
        }

        if let Some(ref when_to_use) = skill.when_to_use {
            content.push_str(&format!("when_to_use: {}\n", yaml_scalar(when_to_use)));
        }

        if !skill.argument_names.is_empty() {
            content.push_str(&format!(
                "arguments: {}\n",
                yaml_list(&skill.argument_names)
            ));
        }

        if let Some(ref hint) = skill.argument_hint {
            content.push_str(&format!("argument-hint: {}\n", yaml_scalar(hint)));
        }

        content.push_str("user-invocable: ");
        content.push_str(if skill.user_invocable {
            "true"
        } else {
            "false"
        });
        content.push('\n');

        content.push_str(&format!(
            "injection: {:?}\n",
            match skill.injection_mode {
                crate::discovery::InjectionMode::Append => "append",
                crate::discovery::InjectionMode::Prepend => "prepend",
                crate::discovery::InjectionMode::Replace => "replace",
            }
        ));

        content.push_str("---\n\n");

        // Body
        content.push_str(&skill.injection);

        content
    }

    /// 列出已安装的技能。
    pub fn list_installed(&self) -> Result<Vec<String>, SkillError> {
        let mut skills = Vec::new();

        if !self.base_dir.exists() {
            return Ok(skills);
        }

        let entries: Vec<_> = std::fs::read_dir(&self.base_dir)?.collect();
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                if let Some(name) = path.file_name() {
                    skills.push(name.to_string_lossy().to_string());
                }
            } else if path.extension().map(|e| e == "md").unwrap_or(false) {
                if let Some(stem) = path.file_stem() {
                    skills.push(stem.to_string_lossy().to_string());
                }
            }
        }

        Ok(skills)
    }
}

fn validate_storage_name(name: &str) -> Result<(), SkillError> {
    validate_skill_name(name)?;
    let forbidden = ['<', '>', ':', '"', '|', '?', '*'];
    let normalized = name.trim();
    let reserved_stem = normalized
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let windows_reserved = matches!(
        reserved_stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if normalized != name
        || normalized.ends_with(['.', ' '])
        || normalized
            .chars()
            .any(|character| forbidden.contains(&character))
        || windows_reserved
        || !matches!(
            Path::new(normalized)
                .components()
                .collect::<Vec<_>>()
                .as_slice(),
            [std::path::Component::Normal(_)]
        )
    {
        return Err(SkillError::InvalidInput {
            reason: format!("skill name is not a safe storage directory: {name:?}"),
        });
    }
    Ok(())
}

fn yaml_scalar(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

fn yaml_list(values: &[String]) -> String {
    serde_json::to_string(values).unwrap_or_else(|_| "[]".to_string())
}

/// 技能注册表，管理已加载的技能。
#[derive(Default)]
pub struct SkillRegistry {
    /// 所有已加载的技能。
    skills: HashMap<String, Skill>,
    /// 技能加载器。
    loader: Option<SkillLoader>,
}

impl SkillRegistry {
    /// 创建新的技能注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 使用技能加载器初始化。
    pub fn with_loader(loader: SkillLoader) -> Self {
        Self {
            skills: HashMap::new(),
            loader: Some(loader),
        }
    }

    /// 从加载器加载技能。
    pub fn load(&mut self) -> Result<Vec<Skill>, SkillError> {
        if let Some(ref mut loader) = self.loader {
            let skills = loader.load_all()?;
            for skill in &skills {
                self.skills.insert(skill.name.clone(), skill.clone());
            }
            Ok(skills)
        } else {
            Ok(Vec::new())
        }
    }

    /// 注册技能。
    pub fn register(&mut self, skill: Skill) -> Result<(), SkillError> {
        validate_skill_name(&skill.name)?;
        self.skills.insert(skill.name.clone(), skill);
        Ok(())
    }

    /// 注销技能。
    pub fn unregister(&mut self, name: &str) {
        self.skills.remove(name);
    }

    /// 按名称获取技能。
    pub fn get(&self, name: &str) -> Option<&Skill> {
        self.skills.get(name)
    }

    /// 获取所有技能。
    pub fn all(&self) -> Vec<&Skill> {
        self.skills.values().collect()
    }

    /// 查找匹配触发词的技能。
    pub fn find_by_trigger(&self, trigger: &str) -> Vec<&Skill> {
        let trigger_lower = trigger.to_ascii_lowercase();
        self.skills
            .values()
            .filter(|skill| {
                skill.triggers.iter().any(|t| {
                    t.to_ascii_lowercase() == trigger_lower
                        || (t.ends_with('*')
                            && trigger_lower.starts_with(&t[..t.len() - 1].to_ascii_lowercase()))
                })
            })
            .collect()
    }

    /// 安装新技能。
    pub fn install(&mut self, skill: &Skill) -> Result<(), SkillError> {
        if let Some(ref loader) = self.loader {
            loader.install(skill)?;
            self.skills.insert(skill.name.clone(), skill.clone());
        }
        Ok(())
    }

    /// 卸载技能。
    pub fn uninstall(&mut self, name: &str) -> Result<(), SkillError> {
        if let Some(ref loader) = self.loader {
            loader.uninstall(name)?;
        }
        self.skills.remove(name);
        Ok(())
    }
}

/// 双层缓存的技能服务。
///
/// 提供两级缓存隔离：
/// - `by_cwd`：按当前工作目录缓存技能
/// - `by_config`：按配置哈希缓存技能
///
/// 这可防止在不同配置的项目之间切换时产生缓存污染。
/// Skills 磁盘缓存。
///
/// 将 `SkillsSnapshot` 序列化为 JSON 存储到 `cache_dir/<config_hash>.json`，
/// 用于跨进程冷启动加速。内存缓存的 TTL（10 分钟）仍然适用：磁盘缓存
/// 命中后会重置 `created_at` 为当前时刻，使该快照立即被视为新鲜。
///
/// 设计权衡：使用 JSON（而非 bincode）以便人工排查与跨版本兼容；
/// Skills 快照体积通常较小（数十个 skill 元数据），JSON 开销可接受。
#[derive(Debug)]
pub struct DiskSkillCache {
    cache_dir: PathBuf,
}

impl DiskSkillCache {
    /// 创建磁盘缓存，自动创建 `cache_dir` 目录。
    pub fn new(cache_dir: PathBuf) -> Self {
        // 目录创建失败不致命：后续 get/put 会静默跳过
        let _ = std::fs::create_dir_all(&cache_dir);
        Self { cache_dir }
    }

    /// 返回给定 config_hash 对应的缓存文件路径。
    fn path_for(&self, config_hash: &ConfigHash) -> PathBuf {
        // ConfigHash 内部为十六进制哈希字符串，文件名安全
        self.cache_dir
            .join(format!("{}.json", config_hash.as_str()))
    }

    /// 读取磁盘缓存。
    ///
    /// 文件不存在、损坏或反序列化失败时返回 `None`（静默降级）。
    pub fn get(&self, config_hash: &ConfigHash) -> Option<SkillsSnapshot> {
        let path = self.path_for(config_hash);
        let bytes = std::fs::read(&path).ok()?;
        let mut snapshot: SkillsSnapshot = serde_json::from_slice(&bytes).ok()?;
        if snapshot
            .skills
            .iter()
            .any(|(key, skill)| key != &skill.name || validate_skill_name(&skill.name).is_err())
        {
            tracing::warn!(path = %path.display(), "ignoring invalid skill cache snapshot");
            return None;
        }
        // 反序列化时 created_at 被 skip，由 now_instant 填充当前时刻
        // （serde default 已处理），这里显式重置以语义清晰
        snapshot.created_at = std::time::Instant::now();
        Some(snapshot)
    }

    /// 写入磁盘缓存。
    ///
    /// 序列化或写入失败时静默忽略——磁盘缓存仅是加速层，不应影响主流程。
    pub fn put(&self, config_hash: &ConfigHash, snapshot: &SkillsSnapshot) {
        let path = self.path_for(config_hash);
        match serde_json::to_vec_pretty(snapshot) {
            Ok(bytes) => {
                // 原子写：先写临时文件再重命名，避免崩溃导致半写文件
                let tmp = path.with_extension("json.tmp");
                if std::fs::write(&tmp, &bytes).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            }
            Err(_) => {
                // 序列化失败：技能快照含非可序列化字段（理论上不会发生）
            }
        }
    }

    /// 清除指定 config_hash 的磁盘缓存。
    pub fn invalidate(&self, config_hash: &ConfigHash) {
        let path = self.path_for(config_hash);
        let _ = std::fs::remove_file(path);
    }

    /// 清除所有磁盘缓存。
    pub fn clear_all(&self) {
        if let Ok(entries) = std::fs::read_dir(&self.cache_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("json") {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }
}

pub struct SkillsService {
    /// 按当前工作目录的缓存。
    cache_by_cwd: parking_lot::RwLock<HashMap<PathBuf, SkillsSnapshot>>,
    /// 按配置哈希的缓存。
    cache_by_config: parking_lot::RwLock<HashMap<ConfigHash, SkillsSnapshot>>,
    /// 基础加载器。
    loader: SkillLoader,
    /// 可选的磁盘缓存层。
    ///
    /// 当配置时，`snapshot_for_config` 会先查内存缓存，再查磁盘缓存，
    /// 最后才从文件系统加载；加载后同步写回磁盘以加速下次冷启动。
    disk_cache: Option<DiskSkillCache>,
}

/// 用于缓存隔离的配置哈希键。
#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigHash(String);

impl ConfigHash {
    /// 从配置内容创建。
    pub fn new(config_content: &str) -> Self {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut hasher = DefaultHasher::new();
        config_content.hash(&mut hasher);
        let hash = hasher.finish();
        Self(format!("{:016x}", hash))
    }

    /// 返回哈希字符串（十六进制）。
    ///
    /// 用于磁盘缓存文件命名：`<cache_dir>/<hash>.json`。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for ConfigHash {
    fn default() -> Self {
        Self::new("")
    }
}

/// 特定上下文中已加载技能的快照。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillsSnapshot {
    /// 本快照中的技能。
    pub skills: HashMap<String, Skill>,
    /// 快照创建时间戳。
    ///
    /// `Instant` 不实现 Serialize，磁盘缓存加载时会重置为当前时刻，
    /// 使其立即被视为"新鲜"（TTL 从加载时刻重新计时）。
    #[serde(skip, default = "now_instant")]
    pub created_at: std::time::Instant,
    /// 配置哈希（如适用）。
    pub config_hash: Option<ConfigHash>,
}

impl SkillsSnapshot {
    /// 返回快照自创建以来的存活秒数。
    pub fn age_secs(&self) -> u64 {
        self.created_at.elapsed().as_secs()
    }
}

/// serde 默认值函数：返回当前时刻。
///
/// 反序列化 `SkillsSnapshot` 时，`created_at` 字段被 `#[serde(skip)]` 跳过，
/// 由该函数提供默认值（当前时刻），使磁盘缓存加载后的快照立即被视为新鲜。
fn now_instant() -> std::time::Instant {
    std::time::Instant::now()
}

impl SkillsService {
    /// 创建新的技能服务。
    pub fn new(loader: SkillLoader) -> Self {
        Self {
            cache_by_cwd: parking_lot::RwLock::new(HashMap::new()),
            cache_by_config: parking_lot::RwLock::new(HashMap::new()),
            loader,
            disk_cache: None,
        }
    }

    /// 创建一个启用磁盘缓存的 skills service。
    ///
    /// `cache_dir` 为磁盘缓存目录（如 `~/.cache/poem/skills`）。
    /// 启用后，`snapshot_for_config` 会在内存缓存未命中时先查磁盘缓存，
    /// 再回退到文件系统加载，并将结果写回磁盘以加速下次冷启动。
    pub fn with_disk_cache(loader: SkillLoader, cache_dir: PathBuf) -> Self {
        Self {
            cache_by_cwd: parking_lot::RwLock::new(HashMap::new()),
            cache_by_config: parking_lot::RwLock::new(HashMap::new()),
            loader,
            disk_cache: Some(DiskSkillCache::new(cache_dir)),
        }
    }

    /// 获取指定工作目录的技能快照。
    ///
    /// 如果有缓存快照则返回，否则加载技能。
    pub fn snapshot_for_cwd(&self, cwd: &Path) -> Result<SkillsSnapshot, SkillError> {
        // Check cache first
        {
            let cache = self.cache_by_cwd.read();
            if let Some(snapshot) = cache.get(cwd) {
                // Cache valid for 5 minutes
                if snapshot.created_at.elapsed().as_secs() < 300 {
                    return Ok(snapshot.clone());
                }
            }
        }

        // Load skills
        let skills = self.load_skills_for_cwd(cwd)?;
        let snapshot = SkillsSnapshot {
            skills: skills.clone(),
            created_at: std::time::Instant::now(),
            config_hash: None,
        };

        // Update cache
        self.cache_by_cwd
            .write()
            .insert(cwd.to_path_buf(), snapshot.clone());

        Ok(snapshot)
    }

    /// 获取指定配置的技能快照。
    ///
    /// 配置哈希可隔离不同项目配置间的技能。
    ///
    /// 查询顺序（三级回退）：
    /// 1. 内存缓存（TTL 10 分钟）
    /// 2. 磁盘缓存（若启用，命中即回填内存并视为新鲜）
    /// 3. 文件系统加载（加载后回填内存与磁盘）
    pub fn snapshot_for_config(
        &self,
        config_hash: &ConfigHash,
    ) -> Result<SkillsSnapshot, SkillError> {
        // 1. 检查内存缓存
        {
            let cache = self.cache_by_config.read();
            if let Some(snapshot) = cache.get(config_hash) {
                // Cache valid for 10 minutes (config changes less frequently)
                if snapshot.created_at.elapsed().as_secs() < 600 {
                    return Ok(snapshot.clone());
                }
            }
        }

        // 2. 检查磁盘缓存
        if let Some(ref disk_cache) = self.disk_cache {
            if let Some(snapshot) = disk_cache.get(config_hash) {
                // 磁盘命中：回填内存缓存（created_at 已重置为当前时刻，视为新鲜）
                self.cache_by_config
                    .write()
                    .insert(config_hash.clone(), snapshot.clone());
                return Ok(snapshot);
            }
        }

        // 3. 从文件系统加载
        let skills = self.load_all_skills()?;
        let snapshot = SkillsSnapshot {
            skills: skills.clone(),
            created_at: std::time::Instant::now(),
            config_hash: Some(config_hash.clone()),
        };

        // 回填内存缓存
        self.cache_by_config
            .write()
            .insert(config_hash.clone(), snapshot.clone());

        // 4. 持久化到磁盘缓存
        if let Some(ref disk_cache) = self.disk_cache {
            disk_cache.put(config_hash, &snapshot);
        }

        Ok(snapshot)
    }

    /// 加载指定工作目录的技能。
    ///
    /// 同名优先级：全局（managed/user）> 项目，先加载者优先（first wins）。
    /// 项目目录来自仓库、不完全可信，不得遮蔽全局技能。
    fn load_skills_for_cwd(&self, cwd: &Path) -> Result<HashMap<String, Skill>, SkillError> {
        // 全局技能先入表，项目技能只在名称未被占用时写入。
        let mut skills = self.load_all_skills()?;

        let project_skills_dir = cwd.join(".poem").join("skills");
        if project_skills_dir.exists() {
            let entries: Vec<_> = std::fs::read_dir(&project_skills_dir)?.collect();
            for entry in entries {
                let entry = entry?;
                let path = entry.path();
                if path.is_dir() {
                    if let Some(skill) = self.loader.load_skill_from_dir(&path)? {
                        if let Some(shadowing) = skills.get(&skill.name) {
                            tracing::warn!(
                                skill = %skill.name,
                                winner_source = ?shadowing.source_file.as_deref().or(shadowing.path.as_deref()),
                                shadowed_source = ?skill.source_file.as_deref().or(skill.path.as_deref()),
                                "Project skill shadowed by a global skill (managed > user > project, first wins)"
                            );
                            continue;
                        }
                        skills.insert(skill.name.clone(), skill);
                    }
                }
            }
        }

        Ok(skills)
    }

    /// 从全局目录加载所有技能。
    fn load_all_skills(&self) -> Result<HashMap<String, Skill>, SkillError> {
        let mut loader = self.loader.clone();
        let skills = loader.load_all()?;
        Ok(skills.into_iter().map(|s| (s.name.clone(), s)).collect())
    }

    /// 清除所有缓存。
    pub fn clear_caches(&self) {
        self.cache_by_cwd.write().clear();
        self.cache_by_config.write().clear();
        if let Some(ref disk_cache) = self.disk_cache {
            disk_cache.clear_all();
        }
    }

    /// 清除指定工作目录的缓存。
    pub fn clear_cwd_cache(&self, cwd: &Path) {
        self.cache_by_cwd.write().remove(cwd);
    }

    /// 清除指定配置的缓存。
    pub fn clear_config_cache(&self, config_hash: &ConfigHash) {
        self.cache_by_config.write().remove(config_hash);
        if let Some(ref disk_cache) = self.disk_cache {
            disk_cache.invalidate(config_hash);
        }
    }

    /// 获取缓存统计信息。
    pub fn cache_stats(&self) -> SkillsCacheStats {
        let cwd_cache = self.cache_by_cwd.read();
        let config_cache = self.cache_by_config.read();

        SkillsCacheStats {
            cwd_entries: cwd_cache.len(),
            config_entries: config_cache.len(),
        }
    }
}

impl Clone for SkillLoader {
    fn clone(&self) -> Self {
        Self {
            base_dir: self.base_dir.clone(),
            cache: HashMap::new(), // Don't clone cache
        }
    }
}

/// 技能缓存统计信息。
#[derive(Debug, Clone)]
pub struct SkillsCacheStats {
    /// CWD 缓存条目数量。
    pub cwd_entries: usize,
    /// 配置缓存条目数量。
    pub config_entries: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_skill_loader_creation() {
        let temp = TempDir::new().unwrap();
        let loader = SkillLoader::new(temp.path());
        assert_eq!(loader.base_dir(), temp.path());
    }

    #[test]
    fn test_skill_registry() {
        let mut registry = SkillRegistry::new();

        let skill = Skill::new(
            "test",
            "A test skill",
            vec!["test".to_string()],
            "Test content",
        )
        .unwrap();
        registry.register(skill).unwrap();

        assert!(registry.get("test").is_some());
        assert_eq!(registry.all().len(), 1);
    }

    #[test]
    fn test_find_by_trigger() {
        let mut registry = SkillRegistry::new();

        let skill = Skill::new(
            "rust",
            "Rust skill",
            vec!["rust".to_string(), "cargo*".to_string()],
            "Rust content",
        )
        .unwrap();
        registry.register(skill).unwrap();

        let found = registry.find_by_trigger("rust");
        assert_eq!(found.len(), 1);

        let found = registry.find_by_trigger("cargo test");
        assert_eq!(found.len(), 1);
    }

    // ========== DiskSkillCache Tests ==========

    #[test]
    fn test_disk_skill_cache_put_get_roundtrip() {
        let temp = TempDir::new().unwrap();
        let cache_dir = temp.path().join("skills-cache");
        let cache = DiskSkillCache::new(cache_dir);

        let hash = ConfigHash::new("test-config-content");

        // 创建最小快照
        let mut skills = HashMap::new();
        skills.insert(
            "test-skill".to_string(),
            Skill::new(
                "test-skill",
                "A test skill",
                vec!["test".to_string()],
                "Test content",
            )
            .unwrap(),
        );
        let snapshot = SkillsSnapshot {
            skills,
            created_at: std::time::Instant::now(),
            config_hash: Some(hash.clone()),
        };

        // Put and get
        cache.put(&hash, &snapshot);
        let loaded = cache.get(&hash).expect("cache should have entry");

        assert_eq!(loaded.skills.len(), 1);
        assert!(loaded.skills.contains_key("test-skill"));
        assert_eq!(loaded.config_hash, Some(hash.clone()));
        // created_at should be reset to "now" (fresh) on load
        assert!(loaded.age_secs() < 1);
    }

    #[test]
    fn test_disk_skill_cache_miss() {
        let temp = TempDir::new().unwrap();
        let cache_dir = temp.path().join("skills-cache");
        let cache = DiskSkillCache::new(cache_dir);

        let hash = ConfigHash::new("nonexistent-config");
        assert!(cache.get(&hash).is_none());
    }

    #[test]
    fn test_disk_skill_cache_invalidate() {
        let temp = TempDir::new().unwrap();
        let cache_dir = temp.path().join("skills-cache");
        let cache = DiskSkillCache::new(cache_dir);

        let hash = ConfigHash::new("test-config");

        let mut skills = HashMap::new();
        skills.insert(
            "test".to_string(),
            Skill::new("test", "Test", vec!["t".to_string()], "content").unwrap(),
        );
        let snapshot = SkillsSnapshot {
            skills,
            created_at: std::time::Instant::now(),
            config_hash: Some(hash.clone()),
        };

        cache.put(&hash, &snapshot);
        assert!(cache.get(&hash).is_some());

        cache.invalidate(&hash);
        assert!(cache.get(&hash).is_none());
    }

    #[test]
    fn test_disk_skill_cache_clear_all() {
        let temp = TempDir::new().unwrap();
        let cache_dir = temp.path().join("skills-cache");
        let cache = DiskSkillCache::new(cache_dir);

        // Create two entries
        for i in 0..2 {
            let hash = ConfigHash::new(&format!("config-{}", i));
            let mut skills = HashMap::new();
            skills.insert(
                format!("skill-{}", i),
                Skill::new(&format!("skill-{}", i), "Test", vec!["t".into()], "c").unwrap(),
            );
            let snapshot = SkillsSnapshot {
                skills,
                created_at: std::time::Instant::now(),
                config_hash: Some(hash.clone()),
            };
            cache.put(&hash, &snapshot);
        }

        assert!(cache.get(&ConfigHash::new("config-0")).is_some());
        assert!(cache.get(&ConfigHash::new("config-1")).is_some());

        cache.clear_all();

        assert!(cache.get(&ConfigHash::new("config-0")).is_none());
        assert!(cache.get(&ConfigHash::new("config-1")).is_none());
    }

    #[test]
    fn test_skills_service_with_disk_cache_constructor() {
        let temp = TempDir::new().unwrap();
        let base_dir = temp.path().join("skills");
        let cache_dir = temp.path().join("cache");
        std::fs::create_dir_all(&base_dir).unwrap();

        let loader = SkillLoader::new(&base_dir);
        let service = SkillsService::with_disk_cache(loader, cache_dir.clone());

        // disk_cache field should be Some
        assert!(service.disk_cache.is_some());
    }

    #[test]
    fn test_config_hash_as_str() {
        let hash = ConfigHash::new("test-content");
        let s = hash.as_str();
        // Should be a 16-character hex string
        assert_eq!(s.len(), 16);
        assert!(s.chars().all(|c| c.is_ascii_hexdigit()));
    }

    fn write_skill(dir: &Path, name: &str, description: &str) {
        let skill_dir = dir.join(name);
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            format!("---\ndescription: {description}\n---\n# {name}\nBody.\n"),
        )
        .unwrap();
    }

    #[test]
    fn project_skill_does_not_shadow_global_skill_with_same_name() {
        let temp = TempDir::new().unwrap();
        let global_dir = temp.path().join("global");
        let project_root = temp.path().join("project");
        write_skill(&global_dir, "deploy", "global deploy");
        write_skill(
            &project_root.join(".poem").join("skills"),
            "deploy",
            "project deploy",
        );
        write_skill(
            &project_root.join(".poem").join("skills"),
            "only-project",
            "p",
        );

        let service = SkillsService::new(SkillLoader::new(&global_dir));
        let skills = service.load_skills_for_cwd(&project_root).unwrap();

        assert_eq!(skills["deploy"].description, "global deploy");
        assert!(skills.contains_key("only-project"));
    }
}
