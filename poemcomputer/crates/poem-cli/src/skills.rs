use crate::{CliContext, CliError, runtime};
use poem_i18n::{t, t_with_params};
use poem_skills::{Skill, SkillLoadedFrom, SkillLoader};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

const SKILLS_MENU_RUNTIME_GAP: &str =
    "TS /skills opens the interactive SkillsMenu backed by live AppState command metadata";

/// Render `/skills`.
///
/// 旧版命令打开 React/Ink `SkillsMenu`。Rust 入口当前还没有交互菜单，
/// 但已有与 `SkillTool` 和启动附件共享的 runtime catalog；这里输出该 catalog
/// 的只读快照，并明确标记它不是旧交互 UI。
pub fn render_skills_list(context: &CliContext) -> Result<String, CliError> {
    let catalog = runtime::load_skill_catalog_for_runtime(context);
    let groups = group_skills_for_menu(context, &catalog.skills);
    let mut lines = vec![
        format!("skills: read-only SkillsMenu catalog; note={SKILLS_MENU_RUNTIME_GAP}"),
        "interactive_menu=not-opened; result=read-only catalog snapshot".to_string(),
        format!(
            "skills_total={};conditional_pending={}",
            catalog.skills.len(),
            catalog.conditional_skills.len()
        ),
    ];

    if catalog.skills.is_empty() && catalog.conditional_skills.is_empty() {
        lines.push("title=Skills;subtitle=No skills found".to_string());
        lines.push("empty_hint=Create skills in .poem/skills/ or ~/.poem/skills/".to_string());
        return Ok(lines.join("\n"));
    }

    for group in GROUP_ORDER {
        let Some(skills) = groups.get(group) else {
            continue;
        };
        if skills.is_empty() {
            continue;
        }
        lines.push(render_group_header(context, *group, skills));
        for skill in skills {
            lines.push(render_skill_line("skill", skill));
        }
    }

    let mut seen = rendered_skill_keys(&catalog.skills);
    let mut conditional = catalog
        .conditional_skills
        .iter()
        .filter(|skill| remember_rendered_skill(skill, &mut seen))
        .collect::<Vec<_>>();
    conditional.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| skill_source(left).cmp(skill_source(right)))
    });
    for skill in conditional {
        lines.push(render_skill_line("conditional_skill", skill));
    }

    Ok(lines.join("\n"))
}

/// Validate a skill file.
///
/// This uses the same `SkillLoader` parser as the runtime catalog. Validation
/// therefore checks the actual executable skill representation instead of a
/// separate compatibility schema.
pub fn validate_skill_file(path: &Path) -> Result<String, CliError> {
    let loader_root = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let loader = SkillLoader::new(loader_root);
    let skill = if path.is_dir() {
        loader.load_skill_from_dir(path)
    } else {
        loader.load_skill_from_file(path)
    }
    .map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.skills.validateFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ),
    })?
    .ok_or_else(|| CliError::Config {
        reason: t_with_params(
            "cli.skills.validateExpectedSkillFile",
            &[("path", &path.display().to_string())],
        ),
    })?;

    let mut dependencies = skill.dependencies.iter().cloned().collect::<Vec<_>>();
    dependencies.sort();
    let mut allowed_tools = skill.allowed_tools.clone();
    allowed_tools.sort();
    Ok([
        "skills validate: valid".to_string(),
        format!("path={}", display_path(path)),
        format!("name={}", one_line(&skill.name)),
        format!("source={}", skill.loaded_from.as_ts_str()),
        format!("user_invocable={}", skill.user_invocable),
        format!("model_invocable={}", !skill.disable_model_invocation),
        format!("arguments={}", skill.argument_names.join(",")),
        format!("allowed_tools={}", allowed_tools.join(",")),
        format!("dependencies={}", dependencies.join(",")),
    ]
    .join("\n"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SkillMenuGroup {
    ProjectSettings,
    UserSettings,
    PolicySettings,
    Plugin,
    Mcp,
    OtherSkills,
    CommandsDeprecated,
}

const GROUP_ORDER: &[SkillMenuGroup] = &[
    SkillMenuGroup::ProjectSettings,
    SkillMenuGroup::UserSettings,
    SkillMenuGroup::PolicySettings,
    SkillMenuGroup::Plugin,
    SkillMenuGroup::Mcp,
    SkillMenuGroup::OtherSkills,
    SkillMenuGroup::CommandsDeprecated,
];

fn group_skills_for_menu<'a>(
    context: &CliContext,
    skills: &'a [Skill],
) -> BTreeMap<SkillMenuGroup, Vec<&'a Skill>> {
    let mut seen = HashSet::new();
    let mut groups: BTreeMap<SkillMenuGroup, Vec<&Skill>> = BTreeMap::new();
    for skill in skills {
        if !remember_rendered_skill(skill, &mut seen) {
            continue;
        }
        groups
            .entry(infer_menu_group(context, skill))
            .or_default()
            .push(skill);
    }
    for group_skills in groups.values_mut() {
        group_skills.sort_by(|left, right| {
            display_skill_name(left)
                .cmp(&display_skill_name(right))
                .then_with(|| skill_source(left).cmp(skill_source(right)))
                .then_with(|| left.name.cmp(&right.name))
        });
    }
    groups
}

fn rendered_skill_keys(skills: &[Skill]) -> HashSet<String> {
    let mut seen = HashSet::new();
    for skill in skills {
        let _ = remember_rendered_skill(skill, &mut seen);
    }
    seen
}

fn infer_menu_group(context: &CliContext, skill: &Skill) -> SkillMenuGroup {
    match skill.loaded_from {
        SkillLoadedFrom::Plugin => return SkillMenuGroup::Plugin,
        SkillLoadedFrom::Mcp => return SkillMenuGroup::Mcp,
        SkillLoadedFrom::CommandsDeprecated => return SkillMenuGroup::CommandsDeprecated,
        SkillLoadedFrom::Unknown => return SkillMenuGroup::OtherSkills,
        SkillLoadedFrom::Skills => {}
    }

    let Some(source_path) = skill_path(skill) else {
        return SkillMenuGroup::OtherSkills;
    };
    let normalized = normalize_path(&source_path);

    if path_is_under(
        &normalized,
        &context.workspace_root.join(".poem").join("skills"),
    ) || context.additional_working_dirs.iter().any(|dir| {
        let root = PathBuf::from(dir);
        let root = if root.is_absolute() {
            root
        } else {
            context.workspace_root.join(root)
        };
        path_is_under(&normalized, &root.join(".poem").join("skills"))
    }) {
        return SkillMenuGroup::ProjectSettings;
    }

    if path_is_under(&normalized, &managed_skills_dir_for_display()) {
        return SkillMenuGroup::PolicySettings;
    }

    if path_is_under(&normalized, &config_home_skills_dir_for_display())
        || path_is_under(&normalized, &default_user_skills_dir_for_display())
    {
        return SkillMenuGroup::UserSettings;
    }

    SkillMenuGroup::OtherSkills
}

fn render_group_header(context: &CliContext, group: SkillMenuGroup, skills: &[&Skill]) -> String {
    let subtitle = group_subtitle(context, group, skills);
    format!(
        "group: title={};source={};count={};subtitle={}",
        group_title(group),
        group_source_name(group),
        skills.len(),
        one_line(&subtitle)
    )
}

fn group_title(group: SkillMenuGroup) -> &'static str {
    match group {
        SkillMenuGroup::ProjectSettings => "Project skills",
        SkillMenuGroup::UserSettings => "User skills",
        SkillMenuGroup::PolicySettings => "Policy skills",
        SkillMenuGroup::Plugin => "Plugin skills",
        SkillMenuGroup::Mcp => "MCP skills",
        SkillMenuGroup::OtherSkills => "Skills",
        SkillMenuGroup::CommandsDeprecated => "Commands skills",
    }
}

fn group_source_name(group: SkillMenuGroup) -> &'static str {
    match group {
        SkillMenuGroup::ProjectSettings => "projectSettings",
        SkillMenuGroup::UserSettings => "userSettings",
        SkillMenuGroup::PolicySettings => "policySettings",
        SkillMenuGroup::Plugin => "plugin",
        SkillMenuGroup::Mcp => "mcp",
        SkillMenuGroup::OtherSkills => "skills",
        SkillMenuGroup::CommandsDeprecated => "commands_DEPRECATED",
    }
}

fn group_subtitle(context: &CliContext, group: SkillMenuGroup, skills: &[&Skill]) -> String {
    match group {
        SkillMenuGroup::ProjectSettings => display_path(&context.workspace_root.join(".poem/skills")),
        SkillMenuGroup::UserSettings => display_path(&config_home_skills_dir_for_display()),
        SkillMenuGroup::PolicySettings => display_path(&managed_skills_dir_for_display()),
        SkillMenuGroup::Plugin => plugin_names(skills).join(", "),
        SkillMenuGroup::Mcp => mcp_server_names(skills).join(", "),
        SkillMenuGroup::OtherSkills => "loadedFrom=skills source could not be mapped to a settings source from Rust catalog path".to_string(),
        SkillMenuGroup::CommandsDeprecated => t("cli.skills.legacyCommandsDirectory"),
    }
}

fn plugin_names(skills: &[&Skill]) -> Vec<String> {
    let mut names = skills
        .iter()
        .filter_map(|skill| skill.plugin.as_ref())
        .map(|plugin| {
            plugin
                .source
                .as_deref()
                .filter(|source| !source.trim().is_empty())
                .unwrap_or(&plugin.root)
                .to_string()
        })
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    names
}

fn mcp_server_names(skills: &[&Skill]) -> Vec<String> {
    let mut names = skills
        .iter()
        .filter_map(|skill| {
            skill
                .name
                .split_once(':')
                .map(|(server, _)| server.to_string())
        })
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    names
}

fn remember_rendered_skill(skill: &Skill, seen: &mut HashSet<String>) -> bool {
    let path = skill
        .source_file
        .as_ref()
        .or(skill.path.as_ref())
        .map(|path| one_line(path))
        .unwrap_or_default();
    seen.insert(format!("{}\0{}\0{}", skill.name, skill_source(skill), path))
}

fn render_skill_line(prefix: &str, skill: &Skill) -> String {
    let mut parts = vec![
        format!("{prefix}: {}", display_skill_name(skill)),
        format!("command_name={}", skill.name),
        format!("source={}", skill_source(skill)),
        format!("enabled={}", skill.is_enabled),
        format!("model_invocable={}", !skill.disable_model_invocation),
        format!("user_invocable={}", skill.user_invocable),
        format!("description_tokens={}", estimate_description_tokens(skill)),
    ];
    if !skill.description.trim().is_empty() {
        parts.push(format!("description={}", one_line(&skill.description)));
    }
    if let Some(when_to_use) = &skill.when_to_use
        && !when_to_use.trim().is_empty()
    {
        parts.push(format!("when_to_use={}", one_line(when_to_use)));
    }
    if let Some(path) = skill.source_file.as_ref().or(skill.path.as_ref()) {
        parts.push(format!("path={}", one_line(path)));
    }
    if skill.loaded_from == SkillLoadedFrom::Plugin
        && let Some(plugin) = &skill.plugin
    {
        parts.push(format!("plugin_root={}", one_line(&plugin.root)));
    }
    parts.join("\t")
}

fn display_skill_name(skill: &Skill) -> String {
    skill
        .display_name
        .as_ref()
        .filter(|name| !name.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| skill.name.clone())
}

fn skill_source(skill: &Skill) -> &'static str {
    if skill.plugin.is_some() {
        "plugin"
    } else {
        let source = skill.loaded_from.as_ts_str();
        if source.is_empty() { "unknown" } else { source }
    }
}

fn skill_path(skill: &Skill) -> Option<PathBuf> {
    skill
        .source_file
        .as_ref()
        .or(skill.path.as_ref())
        .map(PathBuf::from)
}

fn estimate_description_tokens(skill: &Skill) -> usize {
    let mut text = String::new();
    text.push_str(&skill.description);
    if let Some(when_to_use) = &skill.when_to_use {
        text.push(' ');
        text.push_str(when_to_use);
    }
    let chars = text.chars().filter(|ch| !ch.is_whitespace()).count();
    chars
        .div_ceil(4)
        .max(if text.trim().is_empty() { 0 } else { 1 })
}

fn managed_skills_dir_for_display() -> PathBuf {
    managed_file_path_for_display().join(".poem").join("skills")
}

fn config_home_skills_dir_for_display() -> PathBuf {
    config_home_dir_for_display().join("skills")
}

fn default_user_skills_dir_for_display() -> PathBuf {
    user_home_dir_for_display()
        .map(|home| home.join(".poem").join("skills"))
        .unwrap_or_else(|| PathBuf::from(".poem").join("skills"))
}

fn config_home_dir_for_display() -> PathBuf {
    std::env::var_os("POEM_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            user_home_dir_for_display()
                .map(|home| home.join(".poem"))
                .unwrap_or_else(|| PathBuf::from(".poem"))
        })
}

fn managed_file_path_for_display() -> PathBuf {
    if std::env::var("USER_TYPE").ok().as_deref() == Some("ant")
        && let Some(path) = std::env::var_os("POEM_CODE_MANAGED_SETTINGS_PATH")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    #[cfg(target_os = "macos")]
    {
        PathBuf::from("/Library/Application Support/PoemCode")
    }
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(r"C:\Program Files\PoemCode")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        PathBuf::from("/etc/poem-code")
    }
}

fn user_home_dir_for_display() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
}

fn path_is_under(path: &Path, root: &Path) -> bool {
    let path = normalize_path(path);
    let root = normalize_path(root);
    path == root || path.starts_with(root)
}

fn normalize_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn one_line(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_list_renders_runtime_catalog_without_claiming_skills_menu() {
        let context = CliContext::snapshot();
        let message = render_skills_list(&context).unwrap();
        assert!(message.contains("skills: read-only SkillsMenu catalog"));
        assert!(message.contains("interactive SkillsMenu"));
        assert!(message.contains("interactive_menu=not-opened"));
        assert!(!message.contains("Skills dialog dismissed"));
        assert!(message.contains("skills_total="));
        assert!(!message.contains("group: title=Bundled skills;source=bundled"));
        assert!(!message.contains("source=bundled"));
    }

    #[test]
    fn skills_menu_groups_catalog_by_ts_skills_menu_sources() {
        let root = std::env::temp_dir().join(format!(
            "poem-cli-skills-menu-groups-{}",
            std::process::id()
        ));
        let project_skill_path = root
            .join(".poem")
            .join("skills")
            .join("review")
            .join("SKILL.md");
        let _ = std::fs::create_dir_all(project_skill_path.parent().unwrap());
        let _ = std::fs::write(&project_skill_path, "Prompt body.");

        let context = CliContext::snapshot().with_workspace_root(&root);
        let mut skill =
            Skill::new("review", "Review code changes", Vec::new(), "Prompt body.").unwrap();
        skill.loaded_from = SkillLoadedFrom::Skills;
        skill.display_name = Some("Review Code".to_string());
        skill.path = Some(project_skill_path.to_string_lossy().to_string());

        let skills = [skill];
        let groups = group_skills_for_menu(&context, &skills);
        let project = groups.get(&SkillMenuGroup::ProjectSettings).unwrap();
        assert_eq!(project.len(), 1);
        assert_eq!(display_skill_name(project[0]), "Review Code");
        let header = render_group_header(&context, SkillMenuGroup::ProjectSettings, project);
        assert!(header.contains("title=Project skills"));
        assert!(header.contains("source=projectSettings"));
        assert!(render_skill_line("skill", project[0]).contains("description_tokens="));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn skills_validate_uses_runtime_parser() {
        let root =
            std::env::temp_dir().join(format!("poem-cli-skills-validate-{}", std::process::id()));
        let path = root.join("review.md");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            &path,
            "---\nname: Review\nallowed-tools: Read, Grep\narguments: target\n---\nReview $target.",
        )
        .unwrap();

        let message = validate_skill_file(&path).unwrap();
        assert!(message.contains("skills validate: valid"));
        assert!(message.contains("name=review"));
        assert!(message.contains("arguments=target"));
        assert!(message.contains("allowed_tools=Grep,Read"));
        let _ = std::fs::remove_dir_all(root);
    }
}
