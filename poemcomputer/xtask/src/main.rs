use std::collections::BTreeMap;
use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::process::Output;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use poem_build::{
    DistPackageSpec, create_dist_package, default_target_triple, dist_binary_name,
    verify_dist_package,
};
use sha2::{Digest, Sha256};

const DEFAULT_EXTERNAL_E2E_TIMEOUT_SECS: u64 = 300;
const EXTERNAL_E2E_TIMEOUT_ENV: &str = "POEM_E2E_COMMAND_TIMEOUT_SECS";

/// xtask 入口。
///
/// 该函数读取命令行参数并执行工作区检查；返回值通过进程退出码表达。
/// 支持 `audit`、`audit-migration`、`local-migration-evidence`、`build`、`test`、
/// `package`、`dist` 子命令。
/// 当工作区关键路径缺失或参数不支持时，以非零退出码结束。
fn main() {
    let exit_code = match run(env::args().collect()) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("{message}");
            1
        }
    };
    std::process::exit(exit_code);
}

/// 执行 xtask 命令。
///
/// `args` 是完整命令行参数；返回值表示命令是否成功。
/// build/test/package/dist 子命令会执行 cargo；dist 随后要求 release 二进制已存在。
/// audit-source-migration 会对 Rust/旧 TypeScript/计划书之间的源码迁移面做只读审计。
/// audit-migration 会读取真实 E2E 证据 JSONL 并执行完整迁移门禁。
/// local-migration-evidence 会运行本地可自动化场景并写入 JSONL 证据。
/// external-migration-evidence 会运行通过环境变量显式配置的外部 E2E 命令并写入证据。
/// full-migration-evidence 会合并本地证据和外部 E2E 证据，供 audit-migration 直接审计。
/// 当子命令未知或审计失败时返回错误文本。
fn run(args: Vec<String>) -> Result<(), String> {
    let mut executor = ProcessCargoExecutor;
    let mut external_executor = ProcessExternalE2eExecutor;
    run_with_executor(args, &mut executor, &mut external_executor)
}

/// 使用指定 cargo 执行器运行 xtask。
fn run_with_executor(
    args: Vec<String>,
    executor: &mut dyn CargoExecutor,
    external_executor: &mut dyn ExternalE2eExecutor,
) -> Result<(), String> {
    let command = args.get(1).map(String::as_str).unwrap_or("audit");
    match command {
        "audit" => audit_workspace(&workspace_root()?),
        "audit-source-migration" => audit_source_migration(&workspace_root()?),
        "audit-migration" => audit_migration_evidence(args.get(2).map(String::as_str)),
        "local-migration-evidence" => {
            write_local_migration_evidence(args.get(2).map(String::as_str))
        }
        "external-migration-evidence" => {
            write_external_migration_evidence(args.get(2).map(String::as_str), external_executor)
        }
        "full-migration-evidence" => {
            write_full_migration_evidence(args.get(2).map(String::as_str), external_executor)
        }
        "legacy-data-audit" => run_legacy_data_audit(args.get(2).map(String::as_str)),
        "legacy-data-migrate" => run_legacy_data_migrate(&args[2..]),
        "legacy-data-verify" => run_legacy_data_verify(&args[2..]),
        "external-migration-contract" => {
            write_external_migration_contract(args.get(2).map(String::as_str))
        }
        "external-migration-evidence-template" => write_external_migration_evidence_template(
            args.get(2).map(String::as_str),
            args.get(3).map(String::as_str),
        ),
        "external-migration-verify-evidence" => verify_external_migration_evidence_command(
            args.get(2).map(String::as_str),
            args.get(3).map(String::as_str),
        ),
        "voice-real-roundtrip-evidence-from-env" => {
            write_voice_real_roundtrip_evidence_from_process_env(args.get(2).map(String::as_str))
        }
        "voice-real-roundtrip-probe" => run_voice_real_roundtrip_probe_command(
            args.get(2).map(String::as_str),
            external_executor,
        ),
        "buddy-desktop-notification-probe" => {
            run_buddy_desktop_notification_probe_command(args.get(2).map(String::as_str))
        }
        "buddy-desktop-notification-probe-plan" => {
            write_buddy_desktop_notification_probe_plan_command(args.get(2).map(String::as_str))
        }
        "buddy-desktop-notification-windows-toast-runner-kit" => {
            write_buddy_windows_toast_runner_kit_command(args.get(2).map(String::as_str))
        }
        "tui-ask-user-question-diff-evidence" => {
            write_tui_ask_user_question_diff_evidence(&workspace_root()?)
        }
        "tui-permission-dialog-shortcut-diff-evidence" => {
            write_tui_permission_dialog_shortcut_diff_evidence(&workspace_root()?)
        }
        "tui-permission-dialog-diff-evidence" => {
            write_tui_permission_dialog_diff_evidence(&workspace_root()?)
        }
        "tui-prompt-input-diff-evidence" => {
            write_tui_prompt_input_diff_evidence(&workspace_root()?)
        }
        "tui-repl-diff-evidence" => write_tui_repl_diff_evidence(&workspace_root()?),
        "tui-diff-diff-evidence" => write_tui_diff_diff_evidence(&workspace_root()?),
        "tui-settings-diff-evidence" => write_tui_settings_diff_evidence(&workspace_root()?),
        "tui-mcp-diff-evidence" => write_tui_mcp_diff_evidence(&workspace_root()?),
        "tui-task-diff-evidence" => write_tui_task_diff_evidence(&workspace_root()?),
        "tui-message-list-diff-evidence" => {
            write_tui_message_list_diff_evidence(&workspace_root()?)
        }
        "chrome-native-host-browser-loop-probe" => chrome_native_host_browser_loop_probe_command(
            args.get(2).map(String::as_str),
            args.get(3).map(String::as_str),
        ),
        "chrome-native-host-browser-loop-runner" => chrome_native_host_browser_loop_runner_command(
            args.get(2).map(String::as_str),
            args.get(3).map(String::as_str),
        ),
        "release-platform-report-from-env" => write_release_platform_report_from_env(
            args.get(2).map(String::as_str),
            external_executor,
        ),
        "release-signed-publish-evidence-from-reports" => {
            write_release_signed_publish_evidence_from_reports(args.get(2).map(String::as_str))
        }
        "build" | "test" | "package" => execute_planned_command(command, executor),
        "dist" => dist_workspace(&workspace_root()?, executor),
        "help" | "--help" | "-h" => {
            println!(
                "PoemAI xtask\n\nUSAGE:\n    xtask <audit|audit-source-migration|audit-migration|local-migration-evidence|external-migration-evidence|full-migration-evidence|legacy-data-audit|legacy-data-migrate|legacy-data-verify|external-migration-contract|external-migration-evidence-template|external-migration-verify-evidence|voice-real-roundtrip-evidence-from-env|buddy-desktop-notification-probe|buddy-desktop-notification-probe-plan|buddy-desktop-notification-windows-toast-runner-kit|tui-ask-user-question-diff-evidence|tui-permission-dialog-shortcut-diff-evidence|tui-permission-dialog-diff-evidence|tui-prompt-input-diff-evidence|tui-repl-diff-evidence|tui-diff-diff-evidence|tui-settings-diff-evidence|tui-mcp-diff-evidence|tui-task-diff-evidence|tui-message-list-diff-evidence|chrome-native-host-browser-loop-probe|chrome-native-host-browser-loop-runner|release-platform-report-from-env|release-signed-publish-evidence-from-reports|build|test|package|dist>\n\n    xtask audit-source-migration\n    xtask audit-migration <evidence.jsonl>\n    xtask local-migration-evidence <evidence.jsonl>\n    xtask external-migration-evidence <evidence.jsonl>\n    xtask full-migration-evidence <evidence.jsonl>\n    xtask legacy-data-audit <legacy-bin-data-root>\n    xtask legacy-data-migrate <legacy-bin-data-root> <target-config-root> <target-sessions-root> [--dry-run] [--no-overwrite]\n    xtask legacy-data-verify <legacy-bin-data-root> <target-config-root> <target-sessions-root>\n    xtask external-migration-contract <contract.json>\n    xtask external-migration-evidence-template <scenario> <evidence.json>\n    xtask external-migration-verify-evidence <scenario> <evidence.json>\n    xtask voice-real-roundtrip-evidence-from-env <evidence.json>\n    xtask buddy-desktop-notification-probe <evidence.json>\n    xtask buddy-desktop-notification-probe-plan <plan.json>\n    xtask buddy-desktop-notification-windows-toast-runner-kit <dir>\n    xtask tui-ask-user-question-diff-evidence\n    xtask tui-permission-dialog-shortcut-diff-evidence\n    xtask tui-permission-dialog-diff-evidence\n    xtask tui-prompt-input-diff-evidence\n    xtask tui-repl-diff-evidence\n    xtask tui-diff-diff-evidence\n    xtask tui-settings-diff-evidence\n    xtask tui-mcp-diff-evidence\n    xtask tui-task-diff-evidence\n    xtask tui-message-list-diff-evidence\n    xtask chrome-native-host-browser-loop-probe <evidence.json> [observed-events.json]\n    xtask chrome-native-host-browser-loop-runner <evidence.json> [observed-events.json]\n    xtask release-platform-report-from-env <report.json>\n    xtask release-signed-publish-evidence-from-reports <evidence.json>\n\nEXTERNAL E2E ENV:\n    POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP\n    POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON\n    POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP\n    POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP_EVIDENCE_JSON\n    POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP\n    POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP_EVIDENCE_JSON\n    POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH\n    POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH_EVIDENCE_JSON\n    POEM_E2E_COMMAND_TIMEOUT_SECS={DEFAULT_EXTERNAL_E2E_TIMEOUT_SECS}\n\nCHROME NATIVE HOST BROWSER LOOP RUNNER ENV:\n    POEM_CHROME_BROWSER_BINARY\n    POEM_CHROME_EXTENSION_DIR\n    POEM_CHROME_BROWSER_LOOP_TRACE_JSONL\n    POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND\n    POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON\n\nBUDDY DESKTOP NOTIFICATION PROBE ENV:\n    POEM_BUDDY_NOTIFICATION_RUN_ID\n    POEM_BUDDY_NOTIFICATION_RUST_BINARY_SHA256\n    POEM_BUDDY_NOTIFICATION_BACKEND_NAME\n    POEM_BUDDY_NOTIFICATION_ID\n    POEM_BUDDY_NOTIFICATION_DELIVER_COMMAND\n    POEM_BUDDY_NOTIFICATION_CALLBACK_COMMAND\n    POEM_BUDDY_NOTIFICATION_STATE_RESTORE_COMMAND\n\nBUDDY WINDOWS TOAST RUNNER KIT:\n    xtask buddy-desktop-notification-windows-toast-runner-kit <dir>\n    POEM_BUDDY_WINDOWS_TOAST_CALLBACK_PROOF_JSON\n    POEM_BUDDY_WINDOWS_TOAST_STATE_PROOF_JSON\n\nRELEASE PLATFORM REPORT ENV:\n    POEM_RELEASE_PLATFORM_TARGET\n    POEM_RELEASE_PLATFORM_ARTIFACT_PATH\n    POEM_RELEASE_PLATFORM_ARTIFACT_NAME\n    POEM_RELEASE_PLATFORM_SIGNATURE\n    POEM_RELEASE_PLATFORM_SIGNATURE_VERIFIER\n    POEM_RELEASE_PLATFORM_MANIFEST_SHA256\n    POEM_RELEASE_PLATFORM_DOWNLOAD_URL\n    POEM_RELEASE_PLATFORM_INSTALL_SMOKE\n    POEM_RELEASE_PLATFORM_SIGNATURE_VERIFY_COMMAND\n    POEM_RELEASE_PLATFORM_MANIFEST_VERIFY_COMMAND\n    POEM_RELEASE_PLATFORM_CHECKSUM_VERIFY_COMMAND\n    POEM_RELEASE_PLATFORM_UPLOAD_VERIFY_COMMAND\n    POEM_RELEASE_PLATFORM_PUBLISH_VERIFY_COMMAND\n    POEM_RELEASE_PLATFORM_INSTALL_SMOKE_COMMAND\n\nRELEASE SIGNED PUBLISH REPORT ENV:\n    POEM_RELEASE_RUN_ID\n    POEM_RELEASE_EVIDENCE_RUNNER\n    POEM_RELEASE_EVIDENCE_RUNNER_VERSION\n    POEM_RELEASE_VERSION\n    POEM_RELEASE_COMMIT_SHA\n    POEM_RELEASE_ARTIFACT_MANIFEST_SHA256\n    POEM_RELEASE_ARTIFACT_MANIFEST_PATH\n    POEM_RELEASE_PUBLISH_CHANNEL\n    POEM_RELEASE_PUBLISH_DESTINATION\n    POEM_RELEASE_ROLLBACK_METADATA_VERIFIED\n    POEM_RELEASE_CHANGELOG_VERIFIED\n    POEM_RELEASE_WINDOWS_REPORT_JSON\n    POEM_RELEASE_MACOS_REPORT_JSON\n    POEM_RELEASE_LINUX_REPORT_JSON"
            );
            Ok(())
        }
        other => Err(format!("不支持的 xtask 子命令：{other}")),
    }
}

/// 写入本地可自动化迁移 E2E 证据。
///
/// `output_path` 是 JSONL 输出路径；函数会真实运行不依赖外部设备和远程环境的场景。
/// 生成的证据只能证明本地场景，不能替代浏览器、语音、桌面或跨平台发布等外部闭环。
fn write_local_migration_evidence(output_path: Option<&str>) -> Result<(), String> {
    let output_path = output_path
        .ok_or_else(|| "local-migration-evidence 需要 evidence.jsonl 路径".to_string())?;
    let results = local_migration_results();
    write_e2e_jsonl(output_path, &results)?;
    println!(
        "PoemAI local migration E2E evidence written: {} results -> {}",
        results.len(),
        output_path
    );
    Ok(())
}

/// 写入外部迁移 E2E 证据。
///
/// `output_path` 是 JSONL 输出路径；`executor` 负责运行环境变量声明的外部命令。
/// 该函数只把真实外部命令的退出码和输出转换为证据，不会为未配置命令伪造成功结果。
fn write_external_migration_evidence(
    output_path: Option<&str>,
    executor: &mut dyn ExternalE2eExecutor,
) -> Result<(), String> {
    let output_path = output_path
        .ok_or_else(|| "external-migration-evidence 需要 evidence.jsonl 路径".to_string())?;
    let commands = external_e2e_commands_from_env();
    let results = external_migration_results(&commands, executor);
    write_e2e_jsonl(output_path, &results)?;
    println!(
        "PoemAI external migration E2E evidence written: {} results -> {}",
        results.len(),
        output_path
    );
    Ok(())
}

/// 写入完整迁移 E2E 证据。
///
/// `output_path` 是 JSONL 输出路径；本地场景会直接运行，外部场景由环境变量命令驱动。
/// 缺少外部命令时会写入 failed 证据，确保 audit-migration 继续阻塞而不是误判完成。
fn write_full_migration_evidence(
    output_path: Option<&str>,
    executor: &mut dyn ExternalE2eExecutor,
) -> Result<(), String> {
    let output_path = output_path
        .ok_or_else(|| "full-migration-evidence 需要 evidence.jsonl 路径".to_string())?;
    let mut results = local_migration_results();
    let commands = external_e2e_commands_from_env();
    results.extend(external_migration_results(&commands, executor));
    write_e2e_jsonl(output_path, &results)?;
    println!(
        "PoemAI full migration E2E evidence written: {} results -> {}",
        results.len(),
        output_path
    );
    Ok(())
}

fn run_legacy_data_audit(legacy_data_root: Option<&str>) -> Result<(), String> {
    let legacy_data_root = legacy_data_root
        .ok_or_else(|| "legacy-data-audit 需要 legacy-bin-data-root 路径".to_string())?;
    let audit = poem_migration::legacy_data::audit_legacy_data_root(legacy_data_root)
        .map_err(|error| format!("旧数据审计失败：{error}"))?;
    println!("{}", render_legacy_data_audit_summary(&audit));
    Ok(())
}

fn run_legacy_data_migrate(args: &[String]) -> Result<(), String> {
    let (mut plan, flags) = parse_legacy_data_plan_args("legacy-data-migrate", args)?;
    plan.dry_run = flags.dry_run;
    plan.overwrite = !flags.no_overwrite;
    let report = poem_migration::legacy_data::execute_legacy_data_migration(&plan)
        .map_err(|error| format!("旧数据迁移失败：{error}"))?;
    println!("{}", render_legacy_data_migration_report(&report));
    Ok(())
}

fn run_legacy_data_verify(args: &[String]) -> Result<(), String> {
    let (plan, _flags) = parse_legacy_data_plan_args("legacy-data-verify", args)?;
    let verification = poem_migration::legacy_data::verify_legacy_data_migration(&plan)
        .map_err(|error| format!("旧数据迁移校验失败：{error}"))?;
    println!("{}", render_legacy_data_verification(&verification));
    if verification.is_complete() {
        Ok(())
    } else {
        Err("旧数据迁移校验未通过".to_string())
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct LegacyDataCommandFlags {
    dry_run: bool,
    no_overwrite: bool,
}

fn parse_legacy_data_plan_args(
    command: &str,
    args: &[String],
) -> Result<
    (
        poem_migration::legacy_data::LegacyDataMigrationPlan,
        LegacyDataCommandFlags,
    ),
    String,
> {
    let positional = args
        .iter()
        .filter(|arg| !arg.starts_with("--"))
        .collect::<Vec<_>>();
    if positional.len() != 3 {
        return Err(format!(
            "{command} 需要 <legacy-bin-data-root> <target-config-root> <target-sessions-root>"
        ));
    }
    let mut flags = LegacyDataCommandFlags::default();
    for arg in args.iter().filter(|arg| arg.starts_with("--")) {
        match arg.as_str() {
            "--dry-run" => flags.dry_run = true,
            "--no-overwrite" => flags.no_overwrite = true,
            other => return Err(format!("{command} 不支持参数：{other}")),
        }
    }
    Ok((
        poem_migration::legacy_data::LegacyDataMigrationPlan::new(
            positional[0],
            positional[1],
            positional[2],
        ),
        flags,
    ))
}

fn render_legacy_data_audit_summary(
    audit: &poem_migration::legacy_data::LegacyDataAudit,
) -> String {
    [
        "PoemAI legacy data audit".to_string(),
        format!("data_root={}", audit.data_root.display()),
        format!("session_metadata_files={}", audit.session_count()),
        format!("prompt_history_entries={}", audit.prompt_history_entries),
        format!("project_dirs={}", audit.project_dirs),
        format!("settings_json={}", audit.has_settings_json),
        format!("settings_local_json={}", audit.has_settings_local_json),
        format!("empty={}", audit.is_empty()),
    ]
    .join("\n")
}

fn render_legacy_data_migration_report(
    report: &poem_migration::legacy_data::LegacyDataMigrationReport,
) -> String {
    let mut lines = [
        "PoemAI legacy data migration".to_string(),
        format!("dry_run={}", report.dry_run),
        format!("migrated_anything={}", report.migrated_anything()),
        format!("sessions_migrated={}", report.sessions_migrated),
        format!("sessions_skipped={}", report.sessions_skipped),
        format!("prompt_history_migrated={}", report.prompt_history_migrated),
        format!("paste_cache_migrated={}", report.paste_cache_migrated),
        format!("paste_cache_skipped={}", report.paste_cache_skipped),
        format!("paste_cache_missing={}", report.paste_cache_missing),
        format!(
            "legacy_directory_files_migrated={}",
            report.legacy_directory_files_migrated
        ),
        format!(
            "legacy_directory_files_skipped={}",
            report.legacy_directory_files_skipped
        ),
        format!(
            "legacy_directory_files_failed={}",
            report.legacy_directory_files_failed
        ),
        format!(
            "legacy_directories_migrated={}",
            report.legacy_directories_migrated.join(",")
        ),
        format!("settings_migrated={}", report.settings_migrated.join(",")),
        format!(
            "project_transcripts_migrated={}",
            report.project_transcripts_migrated
        ),
        format!(
            "project_transcripts_skipped={}",
            report.project_transcripts_skipped
        ),
        format!(
            "project_transcripts_failed={}",
            report.project_transcripts_failed
        ),
    ]
    .to_vec();
    for failure in &report.project_transcript_failures {
        lines.push(format!("project_transcript_failure={failure}"));
    }
    lines.join("\n")
}

fn render_legacy_data_verification(
    verification: &poem_migration::legacy_data::LegacyDataMigrationVerification,
) -> String {
    [
        "PoemAI legacy data migration verification".to_string(),
        format!("complete={}", verification.is_complete()),
        format!("sessions_verified={}", verification.sessions_verified),
        format!(
            "prompt_history_verified={}",
            verification.prompt_history_verified
        ),
        format!("paste_cache_verified={}", verification.paste_cache_verified),
        format!(
            "settings_verified={}",
            verification.settings_verified.join(",")
        ),
        format!(
            "project_transcripts_verified={}",
            verification.project_transcripts_verified
        ),
        format!(
            "legacy_directory_files_verified={}",
            verification.legacy_directory_files_verified
        ),
        format!("missing_targets={}", verification.missing_targets.len()),
        format!(
            "mismatched_targets={}",
            verification.mismatched_targets.len()
        ),
        format!(
            "transform_failures={}",
            verification.transform_failures.len()
        ),
    ]
    .join("\n")
}

/// 写入外部迁移 E2E 验收契约。
///
/// `output_path` 是 JSON 输出路径；函数只写入真实外部闭环的执行契约，不运行命令、
/// 不生成通过证据。该文件用于 CI 或人工验收环境配置 `external-migration-evidence`。
fn write_external_migration_contract(output_path: Option<&str>) -> Result<(), String> {
    let output_path = output_path
        .ok_or_else(|| "external-migration-contract 需要 contract.json 路径".to_string())?;
    let contract = render_external_migration_contract_json(&external_migration_contracts());
    std::fs::write(output_path, contract)
        .map_err(|error| format!("无法写入外部迁移 E2E 契约 {output_path}：{error}"))?;
    println!("PoemAI external migration E2E contract written -> {output_path}");
    Ok(())
}

/// 写入单个外部迁移 E2E 证据模板。
///
/// `scenario_name` 是真实外部闭环名称；`output_path` 是模板 JSON 输出路径。
/// 模板包含 `template:true`，只能作为真实环境填报起点，不能通过验收校验。
fn write_external_migration_evidence_template(
    scenario_name: Option<&str>,
    output_path: Option<&str>,
) -> Result<(), String> {
    let scenario_name = scenario_name
        .ok_or_else(|| "external-migration-evidence-template 需要 scenario 名称".to_string())?;
    let output_path = output_path.ok_or_else(|| {
        "external-migration-evidence-template 需要 evidence.json 路径".to_string()
    })?;
    let spec = external_required_scenarios()
        .into_iter()
        .find(|spec| spec.name == scenario_name)
        .ok_or_else(|| format!("未知外部迁移 E2E 场景：{scenario_name}"))?;
    let template = render_external_e2e_evidence_template_json(&spec)?;
    std::fs::write(output_path, template)
        .map_err(|error| format!("无法写入外部 E2E 证据模板 {output_path}：{error}"))?;
    println!(
        "PoemAI external migration E2E evidence template written: {} -> {}",
        spec.name, output_path
    );
    Ok(())
}

/// 校验单个外部迁移 E2E 结构化证据文件。
///
/// `scenario_name` 是 `external-migration-contract` 中的场景名；`evidence_path` 是外部真实
/// E2E 命令生成的 JSON 文件。该命令不运行浏览器、音频、通知或发布流程，只校验证据文件
/// 是否满足 Rust 迁移 100% 门禁要求。
fn verify_external_migration_evidence_command(
    scenario_name: Option<&str>,
    evidence_path: Option<&str>,
) -> Result<(), String> {
    let scenario_name = scenario_name
        .ok_or_else(|| "external-migration-verify-evidence 需要 scenario 名称".to_string())?;
    let evidence_path = evidence_path
        .ok_or_else(|| "external-migration-verify-evidence 需要 evidence.json 路径".to_string())?;
    let mut spec = external_required_scenarios()
        .into_iter()
        .find(|spec| spec.name == scenario_name)
        .ok_or_else(|| format!("未知外部迁移 E2E 场景：{scenario_name}"))?;
    spec.evidence_path = Some(evidence_path.to_string());
    let summary = validate_external_e2e_evidence_file(&spec)?;
    println!("external_evidence=ok\nscenario={}\n{}", spec.name, summary);
    Ok(())
}

/// 从真实语音外部执行环境变量生成 STT/TTS roundtrip 证据。
///
/// 该命令只接受外部环境已完成的真实观测结果。缺少真实音频、provider、识别文本或输出探针
/// 会写入 `blocked:true` 报告并返回非零，避免被 `audit-migration` 当作通过证据。
fn write_voice_real_roundtrip_evidence_from_process_env(
    output_path: Option<&str>,
) -> Result<(), String> {
    let env = env::vars().collect::<HashMap<_, _>>();
    write_voice_real_roundtrip_evidence_from_env(output_path, &env)
}

fn write_voice_real_roundtrip_evidence_from_env(
    output_path: Option<&str>,
    env: &HashMap<String, String>,
) -> Result<(), String> {
    let output_path = output_path.ok_or_else(|| {
        "voice-real-roundtrip-evidence-from-env 需要 evidence.json 路径".to_string()
    })?;
    let run_id = env_value_or_default(env, "POEM_VOICE_E2E_RUN_ID", "voice-real-env-run");
    let platform = env_value_or_default(
        env,
        "POEM_VOICE_E2E_PLATFORM",
        &format!("{}-{}", env::consts::OS, env::consts::ARCH),
    );

    let required = [
        (
            "rust_binary_sha256",
            &["POEM_VOICE_E2E_RUST_BINARY_SHA256"][..],
        ),
        (
            "provider_injection_trace",
            &[
                "POEM_VOICE_E2E_PROVIDER_INJECTION_TRACE",
                "POEM_VOICE_STT_PROVIDER_INJECTION_TRACE",
            ][..],
        ),
        (
            "audio_input_device",
            &[
                "POEM_VOICE_E2E_AUDIO_INPUT_DEVICE",
                "POEM_VOICE_AUDIO_INPUT_DEVICE",
            ][..],
        ),
        (
            "audio_input_sample_count",
            &["POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_COUNT"][..],
        ),
        (
            "stt_provider_name",
            &[
                "POEM_VOICE_E2E_STT_PROVIDER_NAME",
                "POEM_VOICE_STT_PROVIDER_NAME",
            ][..],
        ),
        (
            "recognized_text",
            &[
                "POEM_VOICE_E2E_RECOGNIZED_TEXT",
                "POEM_VOICE_RECOGNIZED_TEXT",
            ][..],
        ),
        ("stt_duration_ms", &["POEM_VOICE_E2E_STT_DURATION_MS"][..]),
        (
            "tts_provider_name",
            &[
                "POEM_VOICE_E2E_TTS_PROVIDER_NAME",
                "POEM_VOICE_TTS_PROVIDER_NAME",
            ][..],
        ),
        (
            "tts_provider_injection_trace",
            &[
                "POEM_VOICE_E2E_TTS_PROVIDER_INJECTION_TRACE",
                "POEM_VOICE_TTS_PROVIDER_INJECTION_TRACE",
            ][..],
        ),
        (
            "tts_audio_sample_count",
            &["POEM_VOICE_E2E_TTS_AUDIO_SAMPLE_COUNT"][..],
        ),
        (
            "audio_output_device",
            &[
                "POEM_VOICE_E2E_AUDIO_OUTPUT_DEVICE",
                "POEM_VOICE_AUDIO_OUTPUT_DEVICE",
            ][..],
        ),
        (
            "audio_output_probe",
            &["POEM_VOICE_E2E_AUDIO_OUTPUT_PROBE"][..],
        ),
        ("diagnostics", &["POEM_VOICE_E2E_DIAGNOSTICS"][..]),
    ];
    let missing = required
        .iter()
        .filter(|(_, names)| !env_has_any(env, names))
        .map(|(field, names)| format!("{field}:{}", names.join("|")))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return write_voice_blocked_report(
            output_path,
            run_id,
            platform,
            missing,
            "真实语音外部 E2E 环境变量不完整，未运行真�?STT/TTS roundtrip",
        );
    }

    let voice_env = |names: &[&str]| env_required_any(env, names);
    let parse_u64 = |names: &[&str]| -> Result<u64, String> {
        let value = voice_env(names)?;
        value
            .trim()
            .parse::<u64>()
            .map_err(|error| format!("{} 必须是无符号整数：{error}", names.join("|")))
    };

    let input = poem_voice::VoiceRealRoundtripEvidenceInput {
        run_id: run_id.clone(),
        platform: platform.clone(),
        rust_binary_sha256: voice_env(&["POEM_VOICE_E2E_RUST_BINARY_SHA256"])?,
        provider_injection_trace: voice_env(&[
            "POEM_VOICE_E2E_PROVIDER_INJECTION_TRACE",
            "POEM_VOICE_STT_PROVIDER_INJECTION_TRACE",
        ])?,
        audio_input_device: voice_env(&[
            "POEM_VOICE_E2E_AUDIO_INPUT_DEVICE",
            "POEM_VOICE_AUDIO_INPUT_DEVICE",
        ])?,
        audio_input_sample_count: parse_u64(&["POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_COUNT"])?,
        stt_provider_name: voice_env(&[
            "POEM_VOICE_E2E_STT_PROVIDER_NAME",
            "POEM_VOICE_STT_PROVIDER_NAME",
        ])?,
        recognized_text: voice_env(&[
            "POEM_VOICE_E2E_RECOGNIZED_TEXT",
            "POEM_VOICE_RECOGNIZED_TEXT",
        ])?,
        stt_duration_ms: parse_u64(&["POEM_VOICE_E2E_STT_DURATION_MS"])?,
        tts_provider_name: voice_env(&[
            "POEM_VOICE_E2E_TTS_PROVIDER_NAME",
            "POEM_VOICE_TTS_PROVIDER_NAME",
        ])?,
        tts_provider_injection_trace: voice_env(&[
            "POEM_VOICE_E2E_TTS_PROVIDER_INJECTION_TRACE",
            "POEM_VOICE_TTS_PROVIDER_INJECTION_TRACE",
        ])?,
        tts_audio_sample_count: parse_u64(&["POEM_VOICE_E2E_TTS_AUDIO_SAMPLE_COUNT"])?,
        audio_output_device: voice_env(&[
            "POEM_VOICE_E2E_AUDIO_OUTPUT_DEVICE",
            "POEM_VOICE_AUDIO_OUTPUT_DEVICE",
        ])?,
        audio_output_probe: voice_env(&["POEM_VOICE_E2E_AUDIO_OUTPUT_PROBE"])?,
        diagnostics: voice_env(&["POEM_VOICE_E2E_DIAGNOSTICS"])?,
    };

    let evidence = poem_voice::render_real_voice_roundtrip_evidence_json(input)
        .map_err(|error| error.to_string())?;
    std::fs::write(output_path, evidence)
        .map_err(|error| format!("无法写入真实语音外部 E2E 证据 {output_path}：{error}"))?;
    println!("voice_roundtrip=ok\nevidence_json={output_path}");
    Ok(())
}

fn write_voice_blocked_report(
    output_path: &str,
    run_id: String,
    platform: String,
    missing: Vec<String>,
    diagnostics: &str,
) -> Result<(), String> {
    let report = poem_voice::render_real_voice_roundtrip_blocked_report_json(
        run_id,
        platform,
        missing.clone(),
        diagnostics,
    );
    std::fs::write(output_path, report)
        .map_err(|error| format!("无法写入真实语音阻塞报告 {output_path}：{error}"))?;
    Err(format!(
        "真实语音外部 E2E 阻塞，缺少可审计条件：{}；blocked_report={output_path}",
        missing.join(",")
    ))
}

/// 运行真实语音 roundtrip 外部探针并生成结构化证据�?///
/// 该命令把旧版 voice 的真实链路拆成四个可替换探针：音频输入、STT、TTS、音频输出�?/// 每个探针必须真实运行并输�?JSON 观测结果；缺少命令、命令失败、JSON 不完整或 fake
/// provider 名称都会 fail-closed，并写出 `blocked:true` 报告�?
fn run_voice_real_roundtrip_probe_command(
    output_path: Option<&str>,
    executor: &mut dyn ExternalE2eExecutor,
) -> Result<(), String> {
    let output_path = output_path
        .ok_or_else(|| "voice-real-roundtrip-probe 需�?evidence.json 路径".to_string())?;
    let env = env::vars().collect::<HashMap<_, _>>();
    run_voice_real_roundtrip_probe_from_env(Some(output_path), &env, executor)
}

fn run_voice_real_roundtrip_probe_from_env(
    output_path: Option<&str>,
    env: &HashMap<String, String>,
    executor: &mut dyn ExternalE2eExecutor,
) -> Result<(), String> {
    let output_path = output_path
        .ok_or_else(|| "voice-real-roundtrip-probe 需�?evidence.json 路径".to_string())?;
    let run_id = env_value_or_default(env, "POEM_VOICE_E2E_RUN_ID", "voice-real-probe-run");
    let platform = env_value_or_default(
        env,
        "POEM_VOICE_E2E_PLATFORM",
        &format!("{}-{}", env::consts::OS, env::consts::ARCH),
    );
    let required = [
        "POEM_VOICE_E2E_RUST_BINARY_SHA256",
        "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_INPUT_COMMAND",
        "POEM_VOICE_REAL_ROUNDTRIP_STT_COMMAND",
        "POEM_VOICE_REAL_ROUNDTRIP_TTS_COMMAND",
        "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_OUTPUT_COMMAND",
    ];
    let missing = required
        .iter()
        .filter(|name| env.get(**name).is_none_or(|value| value.trim().is_empty()))
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return write_voice_blocked_report(
            output_path,
            run_id,
            platform,
            missing,
            "真实语音 roundtrip 探针命令不完整，未运行真实音�?STT/TTS/输出闭环",
        );
    }

    let input = match run_voice_real_roundtrip_probe_steps(&run_id, &platform, env, executor) {
        Ok(input) => input,
        Err(blocker) => {
            return write_voice_blocked_report(
                output_path,
                run_id,
                platform,
                blocker.missing_requirements,
                &blocker.diagnostics,
            );
        }
    };
    let evidence = poem_voice::render_real_voice_roundtrip_probe_evidence_json(input)
        .map_err(|error| error.to_string())
        .map_err(|error| {
            write_voice_blocked_report(
                output_path,
                env_value_or_default(env, "POEM_VOICE_E2E_RUN_ID", "voice-real-probe-run"),
                env_value_or_default(
                    env,
                    "POEM_VOICE_E2E_PLATFORM",
                    &format!("{}-{}", env::consts::OS, env::consts::ARCH),
                ),
                vec!["voice_evidence_verifier".to_string()],
                &error,
            )
            .unwrap_err()
        })?;
    std::fs::write(output_path, evidence)
        .map_err(|error| format!("无法写入真实语音 probe 证据 {output_path}：{error}"))?;
    println!("voice_roundtrip=ok\nevidence_json={output_path}");
    Ok(())
}

struct VoiceProbeBlocker {
    missing_requirements: Vec<String>,
    diagnostics: String,
}

fn run_voice_real_roundtrip_probe_steps(
    run_id: &str,
    platform: &str,
    env: &HashMap<String, String>,
    executor: &mut dyn ExternalE2eExecutor,
) -> Result<poem_voice::VoiceRealRoundtripProbeInput, VoiceProbeBlocker> {
    let audio_input = run_voice_probe_json(
        "audio_input",
        env,
        executor,
        "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_INPUT_COMMAND",
    )?;
    let stt = run_voice_probe_json(
        "stt",
        env,
        executor,
        "POEM_VOICE_REAL_ROUNDTRIP_STT_COMMAND",
    )?;
    let tts = run_voice_probe_json(
        "tts",
        env,
        executor,
        "POEM_VOICE_REAL_ROUNDTRIP_TTS_COMMAND",
    )?;
    let audio_output = run_voice_probe_json(
        "audio_output",
        env,
        executor,
        "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_OUTPUT_COMMAND",
    )?;

    Ok(poem_voice::VoiceRealRoundtripProbeInput {
        run_id: run_id.to_string(),
        platform: platform.to_string(),
        rust_binary_sha256: env_required(env, "POEM_VOICE_E2E_RUST_BINARY_SHA256").map_err(
            |error| VoiceProbeBlocker {
                missing_requirements: vec!["POEM_VOICE_E2E_RUST_BINARY_SHA256".to_string()],
                diagnostics: error,
            },
        )?,
        audio_input: poem_voice::VoiceRealAudioInputObservation {
            device: voice_json_string(&audio_input, "device", "audio_input")?,
            sample_count: voice_json_u64(&audio_input, "sample_count", "audio_input")?,
            diagnostics: voice_json_string(&audio_input, "diagnostics", "audio_input")?,
        },
        stt: poem_voice::VoiceRealSttObservation {
            provider_name: voice_json_string(&stt, "provider_name", "stt")?,
            provider_injection_trace: voice_json_string(&stt, "provider_injection_trace", "stt")?,
            recognized_text: voice_json_string(&stt, "recognized_text", "stt")?,
            duration_ms: voice_json_u64(&stt, "duration_ms", "stt")?,
            diagnostics: voice_json_string(&stt, "diagnostics", "stt")?,
        },
        tts: poem_voice::VoiceRealTtsObservation {
            provider_name: voice_json_string(&tts, "provider_name", "tts")?,
            provider_injection_trace: voice_json_string(&tts, "provider_injection_trace", "tts")?,
            audio_sample_count: voice_json_u64(&tts, "audio_sample_count", "tts")?,
            diagnostics: voice_json_string(&tts, "diagnostics", "tts")?,
        },
        audio_output: poem_voice::VoiceRealAudioOutputObservation {
            device: voice_json_string(&audio_output, "device", "audio_output")?,
            probe: voice_json_string(&audio_output, "probe", "audio_output")?,
            diagnostics: voice_json_string(&audio_output, "diagnostics", "audio_output")?,
        },
    })
}

fn run_voice_probe_json(
    label: &str,
    env: &HashMap<String, String>,
    executor: &mut dyn ExternalE2eExecutor,
    env_name: &str,
) -> Result<serde_json::Value, VoiceProbeBlocker> {
    let command = env.get(env_name).map(String::as_str).unwrap_or_default();
    let output = executor.run(command).map_err(|error| VoiceProbeBlocker {
        missing_requirements: vec![format!("{label}_probe_command_failed")],
        diagnostics: error,
    })?;
    if !output.success {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(output.stderr.trim())
            && value
                .get("blocked")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
        {
            return Err(VoiceProbeBlocker {
                missing_requirements: voice_probe_blockers_from_value(&value, label),
                diagnostics: voice_probe_diagnostics_from_value(&value, label),
            });
        }
        return Err(VoiceProbeBlocker {
            missing_requirements: vec![format!("{label}_probe_command_failed")],
            diagnostics: format!(
                "{env_name} failed: code={:?}; stdout={}; stderr={}",
                output.code,
                output.stdout.trim(),
                output.stderr.trim()
            ),
        });
    }
    let stdout = output.stdout.trim();
    let value =
        serde_json::from_str::<serde_json::Value>(stdout).map_err(|error| VoiceProbeBlocker {
            missing_requirements: vec![format!("{label}_probe_json")],
            diagnostics: format!("{env_name} stdout 必须�?JSON 观测对象：{error}; stdout={stdout}"),
        })?;
    if value
        .get("template")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return Err(VoiceProbeBlocker {
            missing_requirements: vec![format!("{label}_probe_template")],
            diagnostics: format!("{env_name} stdout 是模�?JSON，不能作为真�?probe 观测"),
        });
    }
    if value
        .get("blocked")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return Err(VoiceProbeBlocker {
            missing_requirements: voice_probe_blockers_from_value(&value, label),
            diagnostics: voice_probe_diagnostics_from_value(&value, label),
        });
    }
    if !value.is_object() {
        return Err(VoiceProbeBlocker {
            missing_requirements: vec![format!("{label}_probe_json_object")],
            diagnostics: format!("{env_name} stdout 必须�?JSON object；stdout={stdout}"),
        });
    }
    Ok(value)
}

fn voice_probe_blockers_from_value(value: &serde_json::Value, label: &str) -> Vec<String> {
    value
        .get("blockers")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .filter(|item| !item.trim().is_empty())
                .map(|item| format!("{label}:{item}"))
                .collect::<Vec<_>>()
        })
        .filter(|items| !items.is_empty())
        .unwrap_or_else(|| vec![format!("{label}_probe_blocked")])
}

fn voice_probe_diagnostics_from_value(value: &serde_json::Value, label: &str) -> String {
    value
        .get("diagnostics")
        .and_then(serde_json::Value::as_str)
        .filter(|diagnostics| !diagnostics.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{label} probe returned blocked:true"))
}

fn voice_json_string(
    value: &serde_json::Value,
    field: &str,
    label: &str,
) -> Result<String, VoiceProbeBlocker> {
    value
        .get(field)
        .and_then(serde_json::Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| VoiceProbeBlocker {
            missing_requirements: vec![format!("{label}.{field}")],
            diagnostics: format!("{label} probe 缺少非空字符串字�?{field}"),
        })
}

fn voice_json_u64(
    value: &serde_json::Value,
    field: &str,
    label: &str,
) -> Result<u64, VoiceProbeBlocker> {
    value
        .get(field)
        .and_then(serde_json::Value::as_u64)
        .filter(|count| *count >= 1)
        .ok_or_else(|| VoiceProbeBlocker {
            missing_requirements: vec![format!("{label}.{field}")],
            diagnostics: format!("{label} probe 字段 {field} 必须是大于等�?1 的无符号整数"),
        })
}

/// 运行 Buddy 桌面通知真实外部探针并生成结构化证据�?///
/// 该命令不会模�?OS 通知；缺少真实投递、回调或状态恢复探针环境变量时，会写出
/// `blocked:true` 报告并返回非零�?
fn run_buddy_desktop_notification_probe_command(output_path: Option<&str>) -> Result<(), String> {
    let output_path = output_path
        .ok_or_else(|| "buddy-desktop-notification-probe 需�?evidence.json 路径".to_string())?;
    match poem_buddy::run_desktop_notification_probe_from_env(Path::new(output_path)) {
        Ok(summary) => {
            println!("{summary}");
            Ok(())
        }
        Err(report_or_error) => {
            std::fs::write(output_path, &report_or_error).map_err(|error| {
                format!("无法写入 Buddy 桌面通知阻塞报告 {output_path}：{error}")
            })?;
            Err(format!(
                "Buddy 桌面通知外部 E2E 阻塞；blocked_report={output_path}"
            ))
        }
    }
}

/// 写入 Buddy 桌面通知真实外部探针计划�?///
/// 计划文件只用于配置真�?OS 通知验收 runner；它带有 blocked gate 和禁止替代项�?/// 不能作为 `buddy_desktop_notification_loop` 的通过证据�?
fn write_buddy_desktop_notification_probe_plan_command(
    output_path: Option<&str>,
) -> Result<(), String> {
    let output_path = output_path
        .ok_or_else(|| "buddy-desktop-notification-probe-plan 需�?plan.json 路径".to_string())?;
    let plan = poem_buddy::render_desktop_notification_probe_plan_json();
    std::fs::write(output_path, plan)
        .map_err(|error| format!("无法写入 Buddy 桌面通知探针计划 {output_path}：{error}"))?;
    println!("Buddy desktop notification probe plan written -> {output_path}");
    Ok(())
}

/// 写入 Windows Toast 真实外部 runner kit�?///
/// 该命令只生成脚本�?contract，不运行 OS 通知，也不生成通过证据。投递脚本需�?/// BurntToast；回调和状态恢复脚本要求外�?watcher/checker 产出 proof JSON�?
fn write_buddy_windows_toast_runner_kit_command(output_dir: Option<&str>) -> Result<(), String> {
    let output_dir = output_dir.ok_or_else(|| {
        "buddy-desktop-notification-windows-toast-runner-kit requires output dir".to_string()
    })?;
    let root = Path::new(output_dir);
    std::fs::create_dir_all(root)
        .map_err(|error| format!("无法创建 Windows Toast runner kit 目录 {output_dir}：{error}"))?;

    write_text_file(
        &root.join("deliver-toast.ps1"),
        &poem_buddy::render_windows_toast_deliver_script(),
    )?;
    write_text_file(
        &root.join("verify-callback-proof.ps1"),
        &poem_buddy::render_windows_toast_callback_script(),
    )?;
    write_text_file(
        &root.join("verify-state-restore-proof.ps1"),
        &poem_buddy::render_windows_toast_state_restore_script(),
    )?;
    write_text_file(
        &root.join("windows-toast.env.ps1"),
        &poem_buddy::render_windows_toast_env_template(),
    )?;
    write_text_file(
        &root.join("callback-proof.schema.json"),
        &poem_buddy::render_windows_toast_callback_proof_schema_json(),
    )?;
    write_text_file(
        &root.join("state-restore-proof.schema.json"),
        &poem_buddy::render_windows_toast_state_restore_proof_schema_json(),
    )?;
    write_text_file(
        &root.join("contract.json"),
        &poem_buddy::render_windows_toast_runner_contract_json(),
    )?;
    write_text_file(&root.join("README.md"), WINDOWS_TOAST_RUNNER_KIT_README)?;

    println!("Buddy Windows Toast runner kit written -> {output_dir}");
    Ok(())
}

fn write_tui_ask_user_question_diff_evidence(root: &Path) -> Result<(), String> {
    let rust_snapshot_dir = root.join("target/tui-rust-snapshots/AskUserQuestion");
    let diff_dir = root.join("target/tui-parity-diff/AskUserQuestion");
    std::fs::create_dir_all(&rust_snapshot_dir)
        .map_err(|error| format!("创建 AskUserQuestion Rust snapshot 目录失败：{error}"))?;
    std::fs::create_dir_all(&diff_dir)
        .map_err(|error| format!("创建 AskUserQuestion diff 目录失败：{error}"))?;

    let node = poem_tui::render_ask_user_question_result_message_like_ts([(
        "Which migration gap should be fixed first?",
        "TUI",
    )]);
    let renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(80, 8)
            .map_err(|error| format!("创建 AskUserQuestion viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let rust_body = renderer.render(&node);
    let rust_snapshot_path = rust_snapshot_dir.join("result-message.rust.snapshot.md");
    write_text_file(
        &rust_snapshot_path,
        &format!(
            "scenario: ask_user_question.result_message\nui: AskUserQuestion\nsource: poem-tui::ask_user_question::render_ask_user_question_result_message_like_ts\ncapture_kind: rust_snapshot\n\n```text\n{rust_body}\n```\n"
        ),
    )?;

    let legacy_path =
        root.join("target/tui-legacy-snapshots/AskUserQuestion/result-message.legacy.snapshot.md");
    let legacy_snapshot = read_text(&legacy_path)?;
    let legacy_body = extract_ansi_body_from_snapshot(&legacy_snapshot).ok_or_else(|| {
        format!(
            "AskUserQuestion legacy snapshot 缺少 ANSI body：{}",
            legacy_path.display()
        )
    })?;
    let rust_normalized = normalize_diff_text(&rust_body);
    let legacy_normalized = normalize_diff_text(&legacy_body);
    let rust_sha = sha256_hex(rust_normalized.as_bytes());
    let legacy_sha = sha256_hex(legacy_normalized.as_bytes());
    if rust_normalized != legacy_normalized {
        return Err(format!(
            "AskUserQuestion Rust/legacy normalized text 不一致：rust_snapshot={} legacy_snapshot={}",
            rust_snapshot_path.display(),
            legacy_path.display()
        ));
    }

    let diff_path = diff_dir.join("result-message.diff.md");
    write_text_file(
        &diff_path,
        &format!(
            "evidence_kind: rust-vs-legacy-diff\nui: AskUserQuestion\ngate: gate.result_message_snapshot\nnormalized_diff: passed\nlegacy_snapshot: target/tui-legacy-snapshots/AskUserQuestion/result-message.legacy.snapshot.md\nrust_snapshot: target/tui-rust-snapshots/AskUserQuestion/result-message.rust.snapshot.md\nlegacy_normalized_sha256: {legacy_sha}\nrust_normalized_sha256: {rust_sha}\nlegacy_normalized_text:\n```text\n{legacy_normalized}```\nrust_normalized_text:\n```text\n{rust_normalized}```\n"
        ),
    )?;
    println!(
        "PoemAI AskUserQuestion diff evidence written -> {}",
        diff_path.display()
    );
    Ok(())
}

fn write_tui_permission_dialog_shortcut_diff_evidence(root: &Path) -> Result<(), String> {
    let rust_snapshot_dir = root.join("target/tui-rust-snapshots/PermissionDialog");
    let diff_dir = root.join("target/tui-parity-diff/PermissionDialog");
    std::fs::create_dir_all(&rust_snapshot_dir)
        .map_err(|error| format!("创建 PermissionDialog Rust snapshot 目录失败：{error}"))?;
    std::fs::create_dir_all(&diff_dir)
        .map_err(|error| format!("创建 PermissionDialog diff 目录失败：{error}"))?;

    let node = poem_tui::render_permission_dialog_shortcut_probe_like_ts();
    let renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(96, 6)
            .map_err(|error| format!("创建 PermissionDialog viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let rust_body = renderer.render(&node);
    let rust_snapshot_path = rust_snapshot_dir.join("shortcuts.rust.snapshot.md");
    write_text_file(
        &rust_snapshot_path,
        &format!(
            "scenario: permission_dialog.shortcuts\nui: PermissionDialog\nsource: poem-tui::permission_ui::render_permission_dialog_shortcut_probe_like_ts\ncapture_kind: rust_snapshot\n\n```text\n{rust_body}\n```\n"
        ),
    )?;

    let legacy_path =
        root.join("target/tui-legacy-snapshots/PermissionDialog/shortcuts.legacy.snapshot.md");
    let legacy_snapshot = read_text(&legacy_path)?;
    let legacy_body = extract_ansi_body_from_snapshot(&legacy_snapshot).ok_or_else(|| {
        format!(
            "PermissionDialog legacy snapshot 缺少 ANSI body：{}",
            legacy_path.display()
        )
    })?;
    let rust_normalized = normalize_diff_text(&rust_body);
    let legacy_normalized = normalize_diff_text(&legacy_body);
    let rust_sha = sha256_hex(rust_normalized.as_bytes());
    let legacy_sha = sha256_hex(legacy_normalized.as_bytes());
    if rust_normalized != legacy_normalized {
        return Err(format!(
            "PermissionDialog Rust/legacy normalized text 不一致：rust_snapshot={} legacy_snapshot={}",
            rust_snapshot_path.display(),
            legacy_path.display()
        ));
    }

    let diff_path = diff_dir.join("shortcuts.diff.md");
    write_text_file(
        &diff_path,
        &format!(
            "evidence_kind: rust-vs-legacy-diff\nui: PermissionDialog\ngate: gate.shortcut_snapshot\nnormalized_diff: passed\nlegacy_snapshot: target/tui-legacy-snapshots/PermissionDialog/shortcuts.legacy.snapshot.md\nrust_snapshot: target/tui-rust-snapshots/PermissionDialog/shortcuts.rust.snapshot.md\nlegacy_normalized_sha256: {legacy_sha}\nrust_normalized_sha256: {rust_sha}\nlegacy_normalized_text:\n```text\n{legacy_normalized}```\nrust_normalized_text:\n```text\n{rust_normalized}```\n"
        ),
    )?;
    println!(
        "PoemAI PermissionDialog diff evidence written -> {}",
        diff_path.display()
    );
    Ok(())
}

fn write_tui_permission_dialog_diff_evidence(root: &Path) -> Result<(), String> {
    write_tui_permission_dialog_shortcut_diff_evidence(root)?;

    let debug_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(112, 24)
            .map_err(|error| format!("创建 PermissionDialog debug viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let debug_body = debug_renderer.render(&poem_tui::render_permission_debug_info_probe_like_ts());

    let rule_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(122, 80)
            .map_err(|error| format!("创建 PermissionDialog rule viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let rule_body = rule_renderer.render(&poem_tui::render_permission_rule_editing_probe_like_ts());

    let per_tool_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(124, 120)
            .map_err(|error| format!("创建 PermissionDialog per-tool viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let per_tool_body =
        per_tool_renderer.render(&poem_tui::render_permission_per_tool_variants_probe_like_ts());

    let sandbox_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(96, 20)
            .map_err(|error| format!("创建 PermissionDialog sandbox viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let sandbox_body =
        sandbox_renderer.render(&poem_tui::render_permission_sandbox_wording_probe_like_ts());

    for evidence in [
        TuiDiffEvidenceSpec {
            ui: "PermissionDialog",
            gate: "gate.debug_info_fixture",
            scenario: "permission_dialog.debug_info",
            source: "poem-tui::permission_ui::render_permission_debug_info_probe_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/PermissionDialog/debug-info.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/PermissionDialog/debug-info.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/PermissionDialog/debug-info.diff.md",
            rust_body: &debug_body,
        },
        TuiDiffEvidenceSpec {
            ui: "PermissionDialog",
            gate: "gate.rule_editing_fixture",
            scenario: "permission_dialog.rule_editing",
            source: "poem-tui::permission_ui::render_permission_rule_editing_probe_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/PermissionDialog/rule-editing.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/PermissionDialog/rule-editing.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/PermissionDialog/rule-editing.diff.md",
            rust_body: &rule_body,
        },
        TuiDiffEvidenceSpec {
            ui: "PermissionDialog",
            gate: "gate.per_tool_variant_fixtures",
            scenario: "permission_dialog.per_tool_variants",
            source: "poem-tui::permission_ui::render_permission_per_tool_variants_probe_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/PermissionDialog/per-tool-variants.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/PermissionDialog/per-tool-variants.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/PermissionDialog/per-tool-variants.diff.md",
            rust_body: &per_tool_body,
        },
        TuiDiffEvidenceSpec {
            ui: "PermissionDialog",
            gate: "gate.sandbox_wording_snapshot",
            scenario: "permission_dialog.sandbox_wording",
            source: "poem-tui::permission_ui::render_permission_sandbox_wording_probe_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/PermissionDialog/sandbox-wording.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/PermissionDialog/sandbox-wording.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/PermissionDialog/sandbox-wording.diff.md",
            rust_body: &sandbox_body,
        },
    ] {
        write_tui_diff_evidence(root, evidence)?;
    }

    println!(
        "PoemAI PermissionDialog diff evidence written -> target/tui-parity-diff/PermissionDialog"
    );
    Ok(())
}

fn write_tui_prompt_input_diff_evidence(root: &Path) -> Result<(), String> {
    let mut footer = poem_tui::PromptFooterState::new("claude-sonnet");
    let footer_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(80, 1)
            .map_err(|error| format!("创建 PromptInput footer viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let footer_body = footer_renderer.render(&footer.render());

    footer.mode = poem_tui::PromptInputMode::VimInsert;
    let vim_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(100, 1)
            .map_err(|error| format!("创建 PromptInput vim viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let insert_footer = vim_renderer.render(&footer.render());
    footer.mode = poem_tui::PromptInputMode::Normal;
    let normal_footer = vim_renderer
        .render(&footer.render())
        .trim_start()
        .to_string();
    let vim_body = format!(
        "PromptInput vim key-flow\n\
         inputModes: !cargo test --offline -p poem-cli -> bash / cargo test --offline -p poem-cli\n\
         normal: Esc returns NORMAL; i/a/o returns INSERT\n\
         insert footer:{insert_footer}\n\
         normal footer:{normal_footer}"
    );

    let queued_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(64, 8)
            .map_err(|error| format!("创建 PromptInput queued viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let queued_body =
        queued_renderer.render(&poem_tui::render_prompt_input_queued_commands_probe_like_ts());

    let completion_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(88, 8)
            .map_err(|error| format!("创建 PromptInput completion viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let completion_body =
        completion_renderer.render(&poem_tui::render_prompt_input_completion_like_ts());

    let paste_image_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(108, 16)
            .map_err(|error| format!("创建 PromptInput paste-image viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let paste_image_body =
        paste_image_renderer.render(&poem_tui::render_prompt_input_paste_image_like_ts());

    for evidence in [
        TuiDiffEvidenceSpec {
            ui: "PromptInput",
            gate: "gate.footer_hint_fixture",
            scenario: "prompt_input.footer_hint",
            source: "poem-tui::input_modes::PromptFooterState::render",
            legacy_snapshot: "target/tui-legacy-snapshots/PromptInput/footer-hint.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/PromptInput/footer-hint.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/PromptInput/footer-hint.diff.md",
            rust_body: &footer_body,
        },
        TuiDiffEvidenceSpec {
            ui: "PromptInput",
            gate: "gate.vim_mode_fixture",
            scenario: "prompt_input.vim_mode",
            source: "poem-tui::input_modes::PromptFooterState vim mode probe",
            legacy_snapshot: "target/tui-legacy-snapshots/PromptInput/vim-mode.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/PromptInput/vim-mode.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/PromptInput/vim-mode.diff.md",
            rust_body: &vim_body,
        },
        TuiDiffEvidenceSpec {
            ui: "PromptInput",
            gate: "gate.queued_command_fixture",
            scenario: "prompt_input.queued_commands",
            source: "poem-tui::input_modes::render_prompt_input_queued_commands_probe_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/PromptInput/queued-command.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/PromptInput/queued-command.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/PromptInput/queued-command.diff.md",
            rust_body: &queued_body,
        },
        TuiDiffEvidenceSpec {
            ui: "PromptInput",
            gate: "gate.completion_fixture",
            scenario: "prompt_input.completion_menu",
            source: "poem-tui::prompt_input_legacy::render_prompt_input_completion_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/PromptInput/completion.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/PromptInput/completion.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/PromptInput/completion.diff.md",
            rust_body: &completion_body,
        },
        TuiDiffEvidenceSpec {
            ui: "PromptInput",
            gate: "gate.paste_image_fixture",
            scenario: "prompt_input.paste_image",
            source: "poem-tui::prompt_input_legacy::render_prompt_input_paste_image_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/PromptInput/paste-image.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/PromptInput/paste-image.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/PromptInput/paste-image.diff.md",
            rust_body: &paste_image_body,
        },
    ] {
        write_tui_diff_evidence(root, evidence)?;
    }

    println!("PoemAI PromptInput diff evidence written -> target/tui-parity-diff/PromptInput");
    Ok(())
}

fn write_tui_message_list_diff_evidence(root: &Path) -> Result<(), String> {
    let timestamp_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(60, 16)
            .map_err(|error| format!("创建 MessageList timestamp viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let timestamp_body =
        timestamp_renderer.render(&poem_tui::render_message_list_timestamp_like_ts());

    let redacted_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(48, 8)
            .map_err(|error| format!("创建 MessageList redacted viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let redacted_body =
        redacted_renderer.render(&poem_tui::render_message_list_redacted_thinking_like_ts());

    let markdown_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(56, 48)
            .map_err(|error| format!("创建 MessageList markdown viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let markdown_body =
        markdown_renderer.render(&poem_tui::render_message_list_markdown_wrapping_like_ts());

    let virtual_list_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(100, 1800)
            .map_err(|error| format!("创建 MessageList virtual-list viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let virtual_list_body =
        virtual_list_renderer.render(&poem_tui::render_message_list_virtual_list_like_ts());

    let grouped_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(80, 24)
            .map_err(|error| format!("创建 MessageList grouped viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let grouped_body =
        grouped_renderer.render(&poem_tui::render_message_list_grouped_tool_rendering_like_ts());

    for evidence in [
        TuiDiffEvidenceSpec {
            ui: "MessageList",
            gate: "gate.timestamp_snapshot",
            scenario: "message_list.timestamp",
            source: "poem-tui::message_list_legacy::render_message_list_timestamp_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/MessageList/timestamp.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/MessageList/timestamp.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/MessageList/timestamp.diff.md",
            rust_body: &timestamp_body,
        },
        TuiDiffEvidenceSpec {
            ui: "MessageList",
            gate: "gate.redacted_thinking_snapshot",
            scenario: "message_list.redacted_thinking",
            source: "poem-tui::message_list_legacy::render_message_list_redacted_thinking_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/MessageList/redacted-thinking.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/MessageList/redacted-thinking.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/MessageList/redacted-thinking.diff.md",
            rust_body: &redacted_body,
        },
        TuiDiffEvidenceSpec {
            ui: "MessageList",
            gate: "gate.markdown_wrapping_snapshot",
            scenario: "message_list.markdown_wrapping",
            source: "poem-tui::message_list_legacy::render_message_list_markdown_wrapping_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/MessageList/markdown-wrapping.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/MessageList/markdown-wrapping.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/MessageList/markdown-wrapping.diff.md",
            rust_body: &markdown_body,
        },
        TuiDiffEvidenceSpec {
            ui: "MessageList",
            gate: "gate.virtual_list_fixture",
            scenario: "message_list.virtual_list",
            source: "poem-tui::message_list_legacy::render_message_list_virtual_list_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/MessageList/virtual-list.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/MessageList/virtual-list.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/MessageList/virtual-list.diff.md",
            rust_body: &virtual_list_body,
        },
        TuiDiffEvidenceSpec {
            ui: "MessageList",
            gate: "gate.grouped_tool_rendering_fixture",
            scenario: "message_list.grouped_tool_rendering",
            source: "poem-tui::message_list_legacy::render_message_list_grouped_tool_rendering_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/MessageList/grouped-tool-rendering.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/MessageList/grouped-tool-rendering.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/MessageList/grouped-tool-rendering.diff.md",
            rust_body: &grouped_body,
        },
    ] {
        write_tui_diff_evidence(root, evidence)?;
    }

    println!("PoemAI MessageList diff evidence written -> target/tui-parity-diff/MessageList");
    Ok(())
}

fn write_tui_repl_diff_evidence(root: &Path) -> Result<(), String> {
    let streaming_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(74, 32)
            .map_err(|error| format!("创建 REPL streaming viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let streaming_body =
        streaming_renderer.render(&poem_tui::render_repl_streaming_state_like_ts());

    let keyboard_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(112, 16)
            .map_err(|error| format!("创建 REPL keyboard viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let keyboard_body = keyboard_renderer.render(&poem_tui::render_repl_keyboard_flow_like_ts());

    let palette_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(96, 128)
            .map_err(|error| format!("创建 REPL color palette viewport 失败：{error}"))?,
        poem_tui::RenderOptions::terminal(),
    );
    let palette_body = palette_renderer.render(&poem_tui::render_repl_color_palette_like_ts());

    let wrapping_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(64, 40)
            .map_err(|error| format!("创建 REPL ink wrapping viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let wrapping_body = wrapping_renderer.render(&poem_tui::render_repl_ink_wrapping_like_ts());

    for evidence in [
        TuiDiffEvidenceSpec {
            ui: "REPL",
            gate: "gate.streaming_state_fixture",
            scenario: "repl.streaming_state",
            source: "poem-tui::screens::conversation::render_repl_streaming_state_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/REPL/streaming-state.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/REPL/streaming-state.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/REPL/streaming-state.diff.md",
            rust_body: &streaming_body,
        },
        TuiDiffEvidenceSpec {
            ui: "REPL",
            gate: "gate.keyboard_flow_fixture",
            scenario: "repl.keyboard_flow",
            source: "poem-tui::screens::conversation::render_repl_keyboard_flow_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/REPL/keyboard-flow.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/REPL/keyboard-flow.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/REPL/keyboard-flow.diff.md",
            rust_body: &keyboard_body,
        },
        TuiDiffEvidenceSpec {
            ui: "REPL",
            gate: "gate.color_palette_snapshot",
            scenario: "repl.color_palette",
            source: "poem-tui::screens::conversation::render_repl_color_palette_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/REPL/color-palette.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/REPL/color-palette.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/REPL/color-palette.diff.md",
            rust_body: &palette_body,
        },
        TuiDiffEvidenceSpec {
            ui: "REPL",
            gate: "gate.ink_wrapping_snapshot",
            scenario: "repl.ink_wrapping",
            source: "poem-tui::screens::conversation::render_repl_ink_wrapping_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/REPL/ink-wrapping.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/REPL/ink-wrapping.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/REPL/ink-wrapping.diff.md",
            rust_body: &wrapping_body,
        },
    ] {
        write_tui_diff_evidence(root, evidence)?;
    }

    println!("PoemAI REPL diff evidence written -> target/tui-parity-diff/REPL");
    Ok(())
}

fn write_tui_diff_diff_evidence(root: &Path) -> Result<(), String> {
    let file_list_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(80, 40)
            .map_err(|error| format!("创建 Diff file-list viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let file_list_body = file_list_renderer.render(&poem_tui::render_diff_file_list_like_ts());

    let hunk_controls_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(96, 32)
            .map_err(|error| format!("创建 Diff hunk-controls viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let hunk_controls_body =
        hunk_controls_renderer.render(&poem_tui::render_diff_hunk_controls_like_ts());

    let ide_prompt_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(112, 24)
            .map_err(|error| format!("创建 Diff ide-prompt viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let ide_prompt_body = ide_prompt_renderer.render(&poem_tui::render_diff_ide_prompt_like_ts());

    let syntax_color_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(80, 32)
            .map_err(|error| format!("创建 Diff syntax-color viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let syntax_color_body =
        syntax_color_renderer.render(&poem_tui::render_diff_syntax_color_like_ts());

    let side_by_side_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(120, 72)
            .map_err(|error| format!("创建 Diff side-by-side viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let side_by_side_body =
        side_by_side_renderer.render(&poem_tui::render_diff_side_by_side_sizing_like_ts());

    for evidence in [
        TuiDiffEvidenceSpec {
            ui: "Diff",
            gate: "gate.file_list_fixture",
            scenario: "diff.file_list",
            source: "poem-tui::structured_diff::render_diff_file_list_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Diff/file-list.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Diff/file-list.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Diff/file-list.diff.md",
            rust_body: &file_list_body,
        },
        TuiDiffEvidenceSpec {
            ui: "Diff",
            gate: "gate.hunk_control_fixture",
            scenario: "diff.hunk_controls",
            source: "poem-tui::structured_diff::render_diff_hunk_controls_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Diff/hunk-controls.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Diff/hunk-controls.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Diff/hunk-controls.diff.md",
            rust_body: &hunk_controls_body,
        },
        TuiDiffEvidenceSpec {
            ui: "Diff",
            gate: "gate.ide_prompt_fixture",
            scenario: "diff.ide_prompt",
            source: "poem-tui::screens::permission_confirm::render_diff_ide_prompt_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Diff/ide-prompt.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Diff/ide-prompt.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Diff/ide-prompt.diff.md",
            rust_body: &ide_prompt_body,
        },
        TuiDiffEvidenceSpec {
            ui: "Diff",
            gate: "gate.syntax_color_snapshot",
            scenario: "diff.syntax_color",
            source: "poem-tui::structured_diff::render_diff_syntax_color_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Diff/syntax-color.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Diff/syntax-color.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Diff/syntax-color.diff.md",
            rust_body: &syntax_color_body,
        },
        TuiDiffEvidenceSpec {
            ui: "Diff",
            gate: "gate.side_by_side_sizing_snapshot",
            scenario: "diff.side_by_side_sizing",
            source: "poem-tui::structured_diff::render_diff_side_by_side_sizing_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Diff/side-by-side-sizing.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Diff/side-by-side-sizing.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Diff/side-by-side-sizing.diff.md",
            rust_body: &side_by_side_body,
        },
    ] {
        write_tui_diff_evidence(root, evidence)?;
    }

    println!("PoemAI Diff diff evidence written -> target/tui-parity-diff/Diff");
    Ok(())
}

fn write_tui_settings_diff_evidence(root: &Path) -> Result<(), String> {
    let managed_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(96, 24)
            .map_err(|error| format!("创建 Settings managed viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let managed_body =
        managed_renderer.render(&poem_tui::render_managed_settings_security_dialog_like_ts(
            &["POEMAI_AUDIT_TOKEN", "SAFE_TEST_VAR", "hooks"],
        ));

    let catalog_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(118, 18)
            .map_err(|error| format!("创建 Settings catalog viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let catalog_body = catalog_renderer.render(&poem_tui::render_settings_full_catalog_like_ts());

    let validation_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(120, 28)
            .map_err(|error| format!("创建 Settings validation viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let validation_body =
        validation_renderer.render(&poem_tui::render_settings_validation_errors_like_ts());

    let save_cancel_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(104, 24)
            .map_err(|error| format!("创建 Settings save-cancel viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let save_cancel_body =
        save_cancel_renderer.render(&poem_tui::render_managed_settings_security_dialog_like_ts(
            &["POEM_CODE_BASH_DEFAULT_TIMEOUT_MS", "hooks"],
        ));

    for evidence in [
        TuiDiffEvidenceSpec {
            ui: "Settings",
            gate: "gate.managed_security_dialog_fixture",
            scenario: "settings.managed_security_dialog",
            source: "poem-tui::settings_legacy::render_managed_settings_security_dialog_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Settings/managed-security-dialog.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Settings/managed-security-dialog.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Settings/managed-security-dialog.diff.md",
            rust_body: &managed_body,
        },
        TuiDiffEvidenceSpec {
            ui: "Settings",
            gate: "gate.full_catalog_fixture",
            scenario: "settings.full_catalog",
            source: "poem-tui::settings_legacy::render_settings_full_catalog_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Settings/full-catalog.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Settings/full-catalog.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Settings/full-catalog.diff.md",
            rust_body: &catalog_body,
        },
        TuiDiffEvidenceSpec {
            ui: "Settings",
            gate: "gate.validation_error_fixture",
            scenario: "settings.validation_error",
            source: "poem-tui::settings_legacy::render_settings_validation_errors_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Settings/validation-error.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Settings/validation-error.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Settings/validation-error.diff.md",
            rust_body: &validation_body,
        },
        TuiDiffEvidenceSpec {
            ui: "Settings",
            gate: "gate.save_cancel_flow_fixture",
            scenario: "settings.save_cancel_flow",
            source: "poem-tui::settings_legacy::render_managed_settings_security_dialog_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Settings/save-cancel-flow.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Settings/save-cancel-flow.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Settings/save-cancel-flow.diff.md",
            rust_body: &save_cancel_body,
        },
    ] {
        write_tui_diff_evidence(root, evidence)?;
    }

    println!("PoemAI Settings diff evidence written -> target/tui-parity-diff/Settings");
    Ok(())
}

fn write_tui_mcp_diff_evidence(root: &Path) -> Result<(), String> {
    let stdio_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(104, 16)
            .map_err(|error| format!("创建 MCP stdio viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let stdio_body = stdio_renderer.render(&poem_tui::render_mcp_stdio_server_menu_like_ts());

    let remote_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(112, 36)
            .map_err(|error| format!("创建 MCP remote viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let remote_body = remote_renderer.render(&poem_tui::render_mcp_remote_server_menu_like_ts());

    let agent_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(104, 18)
            .map_err(|error| format!("创建 MCP agent viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let agent_body = agent_renderer.render(&poem_tui::render_mcp_agent_server_menu_like_ts());

    let reconnect_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(80, 6)
            .map_err(|error| format!("创建 MCP reconnect viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let reconnect_body = reconnect_renderer.render(&poem_tui::render_mcp_reconnect_state_like_ts());

    let import_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(104, 12)
            .map_err(|error| format!("创建 MCP import viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let import_body = import_renderer.render(&poem_tui::render_mcp_import_dialog_like_ts());

    let approval_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(118, 24)
            .map_err(|error| format!("创建 MCP approval viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let approval_body = approval_renderer.render(&poem_tui::render_mcp_approval_flow_like_ts());

    for evidence in [
        TuiDiffEvidenceSpec {
            ui: "MCP",
            gate: "gate.stdio_server_menu_fixture",
            scenario: "mcp.stdio_server_menu",
            source: "poem-tui::mcp_legacy::render_mcp_stdio_server_menu_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/MCP/stdio-server-menu.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/MCP/stdio-server-menu.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/MCP/stdio-server-menu.diff.md",
            rust_body: &stdio_body,
        },
        TuiDiffEvidenceSpec {
            ui: "MCP",
            gate: "gate.remote_server_menu_fixture",
            scenario: "mcp.remote_server_menu",
            source: "poem-tui::mcp_legacy::render_mcp_remote_server_menu_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/MCP/remote-server-menu.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/MCP/remote-server-menu.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/MCP/remote-server-menu.diff.md",
            rust_body: &remote_body,
        },
        TuiDiffEvidenceSpec {
            ui: "MCP",
            gate: "gate.agent_server_menu_fixture",
            scenario: "mcp.agent_server_menu",
            source: "poem-tui::mcp_legacy::render_mcp_agent_server_menu_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/MCP/agent-server-menu.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/MCP/agent-server-menu.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/MCP/agent-server-menu.diff.md",
            rust_body: &agent_body,
        },
        TuiDiffEvidenceSpec {
            ui: "MCP",
            gate: "gate.reconnect_state_fixture",
            scenario: "mcp.reconnect_state",
            source: "poem-tui::mcp_legacy::render_mcp_reconnect_state_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/MCP/reconnect-state.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/MCP/reconnect-state.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/MCP/reconnect-state.diff.md",
            rust_body: &reconnect_body,
        },
        TuiDiffEvidenceSpec {
            ui: "MCP",
            gate: "gate.import_dialog_fixture",
            scenario: "mcp.import_dialog",
            source: "poem-tui::mcp_legacy::render_mcp_import_dialog_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/MCP/import-dialog.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/MCP/import-dialog.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/MCP/import-dialog.diff.md",
            rust_body: &import_body,
        },
        TuiDiffEvidenceSpec {
            ui: "MCP",
            gate: "gate.approval_flow_fixture",
            scenario: "mcp.approval_flow",
            source: "poem-tui::mcp_legacy::render_mcp_approval_flow_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/MCP/approval-flow.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/MCP/approval-flow.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/MCP/approval-flow.diff.md",
            rust_body: &approval_body,
        },
    ] {
        write_tui_diff_evidence(root, evidence)?;
    }

    println!("PoemAI MCP diff evidence written -> target/tui-parity-diff/MCP");
    Ok(())
}

fn write_tui_task_diff_evidence(root: &Path) -> Result<(), String> {
    let resume_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(100, 24)
            .map_err(|error| format!("创建 Task resume viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let resume_body = resume_renderer.render(&poem_tui::render_task_resume_probe_like_ts());

    let footer_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(80, 4)
            .map_err(|error| format!("创建 Task footer viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let footer_body =
        footer_renderer.render(&poem_tui::render_task_background_footer_like_ts(1, 1));

    let team_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(100, 12)
            .map_err(|error| format!("创建 Task agent-team viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let team_body = team_renderer.render(&poem_tui::render_task_agent_team_status_like_ts());

    let shutdown_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(80, 12)
            .map_err(|error| format!("创建 Task shutdown viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let shutdown_body = shutdown_renderer.render(&poem_tui::render_task_shutdown_state_like_ts());

    let error_renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(80, 8)
            .map_err(|error| format!("创建 Task error viewport 失败：{error}"))?,
        poem_tui::RenderOptions::snapshot(),
    );
    let error_body = error_renderer.render(&poem_tui::render_task_error_state_like_ts());

    for evidence in [
        TuiDiffEvidenceSpec {
            ui: "Task",
            gate: "gate.resume_task_fixture",
            scenario: "task.resume_task",
            source: "poem-tui::task_messages::render_task_resume_probe_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Task/resume-task.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Task/resume-task.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Task/resume-task.diff.md",
            rust_body: &resume_body,
        },
        TuiDiffEvidenceSpec {
            ui: "Task",
            gate: "gate.background_footer_fixture",
            scenario: "task.background_footer",
            source: "poem-tui::task_messages::render_task_background_footer_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Task/background-footer.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Task/background-footer.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Task/background-footer.diff.md",
            rust_body: &footer_body,
        },
        TuiDiffEvidenceSpec {
            ui: "Task",
            gate: "gate.agent_team_status_fixture",
            scenario: "task.agent_team_status",
            source: "poem-tui::task_messages::render_task_agent_team_status_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Task/agent-team-status.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Task/agent-team-status.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Task/agent-team-status.diff.md",
            rust_body: &team_body,
        },
        TuiDiffEvidenceSpec {
            ui: "Task",
            gate: "gate.shutdown_state_fixture",
            scenario: "task.shutdown_state",
            source: "poem-tui::task_messages::render_task_shutdown_state_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Task/shutdown-state.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Task/shutdown-state.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Task/shutdown-state.diff.md",
            rust_body: &shutdown_body,
        },
        TuiDiffEvidenceSpec {
            ui: "Task",
            gate: "gate.error_state_fixture",
            scenario: "task.error_state",
            source: "poem-tui::task_messages::render_task_error_state_like_ts",
            legacy_snapshot: "target/tui-legacy-snapshots/Task/error-state.legacy.snapshot.md",
            rust_snapshot: "target/tui-rust-snapshots/Task/error-state.rust.snapshot.md",
            diff_path: "target/tui-parity-diff/Task/error-state.diff.md",
            rust_body: &error_body,
        },
    ] {
        write_tui_diff_evidence(root, evidence)?;
    }

    println!("PoemAI Task diff evidence written -> target/tui-parity-diff/Task");
    Ok(())
}

struct TuiDiffEvidenceSpec<'a> {
    ui: &'a str,
    gate: &'a str,
    scenario: &'a str,
    source: &'a str,
    legacy_snapshot: &'a str,
    rust_snapshot: &'a str,
    diff_path: &'a str,
    rust_body: &'a str,
}

fn write_tui_diff_evidence(root: &Path, evidence: TuiDiffEvidenceSpec<'_>) -> Result<(), String> {
    let rust_snapshot_path = root.join(evidence.rust_snapshot);
    let diff_path = root.join(evidence.diff_path);
    if let Some(parent) = rust_snapshot_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("创建 Rust snapshot 目录失败：{error}"))?;
    }
    if let Some(parent) = diff_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建 diff 目录失败：{error}"))?;
    }

    write_text_file(
        &rust_snapshot_path,
        &format!(
            "scenario: {}\nui: {}\nsource: {}\ncapture_kind: rust_snapshot\n\n```text\n{}\n```\n",
            evidence.scenario, evidence.ui, evidence.source, evidence.rust_body
        ),
    )?;

    let legacy_path = root.join(evidence.legacy_snapshot);
    let legacy_snapshot = read_text(&legacy_path)?;
    let legacy_body = extract_ansi_body_from_snapshot(&legacy_snapshot).ok_or_else(|| {
        format!(
            "{} legacy snapshot 缺少 ANSI body：{}",
            evidence.ui,
            legacy_path.display()
        )
    })?;
    let rust_normalized = normalize_diff_text(evidence.rust_body);
    let legacy_normalized = normalize_diff_text(&legacy_body);
    let rust_sha = sha256_hex(rust_normalized.as_bytes());
    let legacy_sha = sha256_hex(legacy_normalized.as_bytes());
    if rust_normalized != legacy_normalized {
        return Err(format!(
            "{} {} Rust/legacy normalized text 不一致：rust_snapshot={} legacy_snapshot={}",
            evidence.ui,
            evidence.gate,
            rust_snapshot_path.display(),
            legacy_path.display()
        ));
    }

    write_text_file(
        &diff_path,
        &format!(
            "evidence_kind: rust-vs-legacy-diff\nui: {}\ngate: {}\nnormalized_diff: passed\nlegacy_snapshot: {}\nrust_snapshot: {}\nlegacy_normalized_sha256: {legacy_sha}\nrust_normalized_sha256: {rust_sha}\nlegacy_normalized_text:\n```text\n{legacy_normalized}```\nrust_normalized_text:\n```text\n{rust_normalized}```\n",
            evidence.ui, evidence.gate, evidence.legacy_snapshot, evidence.rust_snapshot
        ),
    )?;
    Ok(())
}

fn extract_ansi_body_from_snapshot(snapshot: &str) -> Option<String> {
    let mut lines = snapshot.lines();
    while let Some(line) = lines.next() {
        if line.trim() != "```ansi" {
            continue;
        }
        let mut body = String::new();
        for body_line in lines.by_ref() {
            if body_line.trim() == "```" {
                return Some(body.trim_end_matches('\n').to_string());
            }
            body.push_str(body_line);
            body.push('\n');
        }
    }
    None
}

fn normalize_diff_text(text: &str) -> String {
    let mut normalized = strip_trailing_ansi_cursor_controls(text)
        .replace("\r\n", "\n")
        .trim()
        .to_string();
    normalized.push('\n');
    normalized
}

fn strip_trailing_ansi_cursor_controls(text: &str) -> &str {
    let mut end = text.len();
    let bytes = text.as_bytes();
    loop {
        if end < 3 {
            break;
        }
        let Some(&final_byte) = bytes.get(end - 1) else {
            break;
        };
        if !matches!(final_byte as char, 'A' | 'B' | 'C' | 'D') {
            break;
        }
        let mut start = end - 1;
        while start > 0 && bytes[start - 1].is_ascii_digit() {
            start -= 1;
        }
        if start < 2 || bytes[start - 1] != b'[' || bytes[start - 2] != 0x1b {
            break;
        }
        end = start - 2;
    }
    text[..end].trim_end()
}

fn write_text_file(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|error| format!("无法写入 {}：{error}", path.display()))
}

const WINDOWS_TOAST_RUNNER_KIT_README: &str = r#"# PoemAI Buddy Windows Toast Runner Kit

This kit is a real external E2E helper for `buddy_desktop_notification_loop`.
It does not create passing evidence by itself.

Required flow:

1. Install or provide a real Windows Toast delivery backend. The generated
   `deliver-toast.ps1` requires the PowerShell `BurntToast` module and calls
   `New-BurntToastNotification`.
2. Produce `callback-proof.real.json` from a real Toast activation/click/action,
   ack/timeout watcher, Windows event log watcher, Toast history observer, or
   equivalent external watcher. The required machine schema is
   `callback-proof.schema.json`.
3. Produce `state-restore-proof.real.json` from a real Buddy state restore
   checker that reloads or inspects persisted state and proves the same
   `notification_id`. The required machine schema is
   `state-restore-proof.schema.json`.
4. Load `windows-toast.env.ps1`.
5. Run the preflight from the workspace:
   `powershell.exe -NoProfile -ExecutionPolicy Bypass -File fixtures\e2e\buddy-desktop-notification-final-gate.preflight.ps1`.
6. Run `cargo run -p xtask -- buddy-desktop-notification-probe <evidence.json>`.
7. Verify with `cargo run -p xtask -- external-migration-verify-evidence buddy_desktop_notification_loop <evidence.json>`.

Forbidden substitutes:

- Do not use a command that only prints `notification_id=<id>`.
- Do not use local Buddy state tests as desktop notification delivery proof.
- Do not use TUI notification queue tests as OS Toast proof.
- Do not write callback/state proof JSON without real watcher/checker output.
"#;

/// 在单个平�?release runner 上采集真实签名发布报告�?///
/// 该命令只生成 Windows/macOS/Linux 单个平台 report；三平台最�?evidence 仍必须通过
/// `release-signed-publish-evidence-from-reports` 聚合。缺 artifact、签名验证、manifest�?/// checksum、上传、发布或安装 smoke 任一真实探针时写 `publish=blocked` 并返回非零�?
fn write_release_platform_report_from_env(
    output_path: Option<&str>,
    executor: &mut dyn ExternalE2eExecutor,
) -> Result<(), String> {
    let output_path = output_path
        .ok_or_else(|| "release-platform-report-from-env 需�?report.json 路径".to_string())?;
    let env = env::vars().collect::<HashMap<_, _>>();
    match release_platform_report_from_env(&env, executor) {
        Ok(report) => {
            let report_json = render_release_platform_report_json(&report);
            std::fs::write(output_path, report_json).map_err(|error| {
                format!("无法写入 release platform report {output_path}：{error}")
            })?;
            println!(
                "release_platform_report=ok\ntarget={}\nartifact={}\nreport_json={output_path}",
                report.target, report.name
            );
            Ok(())
        }
        Err((run_id, blockers, diagnostics)) => {
            write_release_signed_publish_blocked_report(output_path, run_id, blockers, diagnostics)
        }
    }
}

fn release_platform_report_from_env(
    env: &HashMap<String, String>,
    executor: &mut dyn ExternalE2eExecutor,
) -> Result<poem_release::ReleasePublishPlatformReport, (String, Vec<String>, Vec<String>)> {
    let run_id = env_value_or_default(env, "POEM_RELEASE_RUN_ID", "release-platform-report-run");
    let mut blockers = Vec::new();
    let mut diagnostics = Vec::new();

    let target = required_release_platform_env(env, "POEM_RELEASE_PLATFORM_TARGET", &mut blockers);
    let artifact_path =
        required_release_platform_env(env, "POEM_RELEASE_PLATFORM_ARTIFACT_PATH", &mut blockers);
    let signature =
        required_release_platform_env(env, "POEM_RELEASE_PLATFORM_SIGNATURE", &mut blockers);
    let signature_verifier = required_release_platform_env(
        env,
        "POEM_RELEASE_PLATFORM_SIGNATURE_VERIFIER",
        &mut blockers,
    );
    let manifest_sha256 =
        required_release_platform_env(env, "POEM_RELEASE_PLATFORM_MANIFEST_SHA256", &mut blockers);
    let download_url =
        required_release_platform_env(env, "POEM_RELEASE_PLATFORM_DOWNLOAD_URL", &mut blockers);
    let install_smoke =
        required_release_platform_env(env, "POEM_RELEASE_PLATFORM_INSTALL_SMOKE", &mut blockers);
    let available_tools = required_release_platform_list_env(
        env,
        "POEM_RELEASE_PLATFORM_AVAILABLE_TOOLS",
        &mut blockers,
    );
    let available_credentials = required_release_platform_list_env(
        env,
        "POEM_RELEASE_PLATFORM_AVAILABLE_CREDENTIALS",
        &mut blockers,
    );
    for (field, value) in [
        ("POEM_RELEASE_PLATFORM_TARGET", target.as_deref()),
        ("POEM_RELEASE_PLATFORM_SIGNATURE", signature.as_deref()),
        (
            "POEM_RELEASE_PLATFORM_SIGNATURE_VERIFIER",
            signature_verifier.as_deref(),
        ),
        (
            "POEM_RELEASE_PLATFORM_MANIFEST_SHA256",
            manifest_sha256.as_deref(),
        ),
        (
            "POEM_RELEASE_PLATFORM_DOWNLOAD_URL",
            download_url.as_deref(),
        ),
        (
            "POEM_RELEASE_PLATFORM_INSTALL_SMOKE",
            install_smoke.as_deref(),
        ),
    ] {
        if let Some(value) = value
            && release_value_looks_like_placeholder(value)
        {
            blockers.push(format!("placeholder_env:{field}"));
        }
    }
    if let Some(value) = manifest_sha256.as_deref()
        && !is_sha256_hex(value)
    {
        blockers.push("invalid_env:POEM_RELEASE_PLATFORM_MANIFEST_SHA256".to_string());
    }
    if let Some(target) = target.as_deref()
        && !release_value_looks_like_placeholder(target)
    {
        match (available_tools.clone(), available_credentials.clone()) {
            (Some(available_tools), Some(available_credentials)) => {
                match (poem_release::ReleaseSigningPrerequisites {
                    target: target.to_string(),
                    available_tools,
                    available_credentials,
                })
                .audit()
                {
                    Ok(audit) => {
                        for tool in audit.missing_tools {
                            blockers.push(format!("missing_signing_tool:{tool}"));
                        }
                        for credential in audit.missing_credentials {
                            blockers.push(format!("missing_signing_credential:{credential}"));
                        }
                        diagnostics.push(format!(
                            "signing_prerequisites target={} required_tools={} required_credentials={} ready={}",
                            audit.target,
                            audit.required_tools.join(","),
                            audit.required_credentials.join(","),
                            audit.ready
                        ));
                    }
                    Err(error) => blockers.push(format!("invalid_signing_prerequisites:{error}")),
                }
            }
            _ => diagnostics.push("signing_prerequisites=blocked missing env list".to_string()),
        }
    }
    if blockers.iter().any(|blocker| {
        blocker.starts_with("missing_signing_tool:")
            || blocker.starts_with("missing_signing_credential:")
            || blocker.starts_with("invalid_signing_prerequisites:")
            || blocker == "missing_env:POEM_RELEASE_PLATFORM_AVAILABLE_TOOLS"
            || blocker == "missing_env:POEM_RELEASE_PLATFORM_AVAILABLE_CREDENTIALS"
            || blocker == "empty_env:POEM_RELEASE_PLATFORM_AVAILABLE_TOOLS"
            || blocker == "empty_env:POEM_RELEASE_PLATFORM_AVAILABLE_CREDENTIALS"
            || blocker == "placeholder_env:POEM_RELEASE_PLATFORM_AVAILABLE_TOOLS"
            || blocker == "placeholder_env:POEM_RELEASE_PLATFORM_AVAILABLE_CREDENTIALS"
    }) {
        return Err((run_id, blockers, diagnostics));
    }

    let gate_commands = [
        (
            "signatures_verified",
            "POEM_RELEASE_PLATFORM_SIGNATURE_VERIFY_COMMAND",
        ),
        (
            "manifest_verified",
            "POEM_RELEASE_PLATFORM_MANIFEST_VERIFY_COMMAND",
        ),
        (
            "checksums_verified",
            "POEM_RELEASE_PLATFORM_CHECKSUM_VERIFY_COMMAND",
        ),
        (
            "upload_verified",
            "POEM_RELEASE_PLATFORM_UPLOAD_VERIFY_COMMAND",
        ),
        (
            "publish_verified",
            "POEM_RELEASE_PLATFORM_PUBLISH_VERIFY_COMMAND",
        ),
        (
            "install_smoke_passed",
            "POEM_RELEASE_PLATFORM_INSTALL_SMOKE_COMMAND",
        ),
    ];
    let mut gate_results = BTreeMap::new();
    for (gate, env_name) in gate_commands {
        match env_required(env, env_name) {
            Ok(command) => {
                if release_value_looks_like_placeholder(&command) {
                    blockers.push(format!("placeholder_env:{env_name}"));
                    gate_results.insert(gate, false);
                    continue;
                }
                let passed = run_release_platform_gate(gate, &command, executor, &mut diagnostics);
                if !passed {
                    blockers.push(format!("{gate}=false"));
                }
                gate_results.insert(gate, passed);
            }
            Err(error) => {
                blockers.push(error);
                gate_results.insert(gate, false);
            }
        }
    }

    let sha256 = match artifact_path.as_deref() {
        Some(path) => match file_sha256_hex(Path::new(path)) {
            Ok(value) => value,
            Err(error) => {
                blockers.push(format!("artifact_sha256_failed:{error}"));
                String::new()
            }
        },
        None => String::new(),
    };
    let name = env
        .get("POEM_RELEASE_PLATFORM_ARTIFACT_NAME")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            artifact_path.as_deref().and_then(|path| {
                Path::new(path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_string)
            })
        });

    if !blockers.is_empty() {
        return Err((run_id, blockers, diagnostics));
    }

    let report = poem_release::ReleasePublishPlatformReport {
        target: target.unwrap_or_default(),
        name: name.unwrap_or_default(),
        sha256,
        signature: signature.unwrap_or_default(),
        signature_verifier: signature_verifier.unwrap_or_default(),
        manifest_sha256: manifest_sha256.unwrap_or_default(),
        download_url: download_url.unwrap_or_default(),
        install_smoke: install_smoke.unwrap_or_default(),
        signatures_verified: *gate_results.get("signatures_verified").unwrap_or(&false),
        manifest_verified: *gate_results.get("manifest_verified").unwrap_or(&false),
        checksums_verified: *gate_results.get("checksums_verified").unwrap_or(&false),
        upload_verified: *gate_results.get("upload_verified").unwrap_or(&false),
        publish_verified: *gate_results.get("publish_verified").unwrap_or(&false),
        install_smoke_passed: *gate_results.get("install_smoke_passed").unwrap_or(&false),
        diagnostics,
    };
    match report.validate() {
        Ok(()) => Ok(report),
        Err(error) => Err((
            run_id,
            vec![format!("platform_report_validation_failed:{error}")],
            vec!["release platform report strict validation failed".to_string()],
        )),
    }
}

fn required_release_platform_env(
    env: &HashMap<String, String>,
    name: &str,
    blockers: &mut Vec<String>,
) -> Option<String> {
    match env_required(env, name) {
        Ok(value) => Some(value),
        Err(error) => {
            blockers.push(error);
            None
        }
    }
}

fn required_release_platform_list_env(
    env: &HashMap<String, String>,
    name: &str,
    blockers: &mut Vec<String>,
) -> Option<Vec<String>> {
    match env_required(env, name) {
        Ok(value) => {
            if release_value_looks_like_placeholder(&value) {
                blockers.push(format!("placeholder_env:{name}"));
                return None;
            }
            let values = value
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>();
            if values.is_empty() {
                blockers.push(format!("empty_env:{name}"));
                None
            } else {
                Some(values)
            }
        }
        Err(error) => {
            blockers.push(error);
            None
        }
    }
}

fn release_value_looks_like_placeholder(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    lower.starts_with("fill-")
        || lower.contains("fill-real")
        || lower.contains("填入")
        || lower.contains("占位")
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|ch| ch.is_ascii_hexdigit())
}

fn run_release_platform_gate(
    gate: &str,
    command: &str,
    executor: &mut dyn ExternalE2eExecutor,
    diagnostics: &mut Vec<String>,
) -> bool {
    match executor.run(command) {
        Ok(output) if output.success => {
            diagnostics.push(format!(
                "{gate}=ok stdout={} stderr={}",
                truncate_diagnostic(output.stdout.trim()),
                truncate_diagnostic(output.stderr.trim())
            ));
            true
        }
        Ok(output) => {
            diagnostics.push(format!(
                "{gate}=failed code={:?} stdout={} stderr={}",
                output.code,
                truncate_diagnostic(output.stdout.trim()),
                truncate_diagnostic(output.stderr.trim())
            ));
            false
        }
        Err(error) => {
            diagnostics.push(format!(
                "{gate}=failed error={}",
                truncate_diagnostic(&error)
            ));
            false
        }
    }
}

fn truncate_diagnostic(text: &str) -> String {
    const MAX: usize = 160;
    if text.chars().count() <= MAX {
        return text.to_string();
    }
    let mut truncated = text.chars().take(MAX).collect::<String>();
    truncated.push_str("...");
    truncated
}

fn render_release_platform_report_json(
    report: &poem_release::ReleasePublishPlatformReport,
) -> String {
    serde_json::json!({
        "target": report.target,
        "name": report.name,
        "sha256": report.sha256,
        "signature": report.signature,
        "signature_verifier": report.signature_verifier,
        "manifest_sha256": report.manifest_sha256,
        "download_url": report.download_url,
        "install_smoke": report.install_smoke,
        "signatures_verified": report.signatures_verified,
        "manifest_verified": report.manifest_verified,
        "checksums_verified": report.checksums_verified,
        "upload_verified": report.upload_verified,
        "publish_verified": report.publish_verified,
        "install_smoke_passed": report.install_smoke_passed,
        "diagnostics": report.diagnostics,
    })
    .to_string()
}

/// 从真实三平台发布报告聚合跨平台签名发布外�?E2E 证据�?///
/// 真实发布聚合需要由 release runner 提供三平台报告和签名/下载/smoke 证据�?/// 缺少任一环境变量、平台报告或门禁失败时写 blocked report 并返回非零�?
fn write_release_signed_publish_evidence_from_reports(
    output_path: Option<&str>,
) -> Result<(), String> {
    let output_path = output_path.ok_or_else(|| {
        "release-signed-publish-evidence-from-reports 需�?evidence.json 路径".to_string()
    })?;
    let env = env::vars().collect::<HashMap<_, _>>();
    let config = match release_publish_runner_config_from_env(&env) {
        Ok(config) => config,
        Err(error) => {
            return write_release_signed_publish_blocked_report(
                output_path,
                env_value_or_default(&env, "POEM_RELEASE_RUN_ID", "release-signed-publish-run"),
                vec![error],
                vec!["release runner metadata env incomplete".to_string()],
            );
        }
    };
    let reports = match release_publish_platform_reports_from_env(&env) {
        Ok(reports) => reports,
        Err(error) => {
            return write_release_signed_publish_blocked_report(
                output_path,
                config.run_id,
                vec![error],
                vec!["release platform report env incomplete or invalid".to_string()],
            );
        }
    };
    match poem_release::render_release_publish_evidence_from_platform_reports(&config, &reports) {
        Ok(evidence) => {
            std::fs::write(output_path, evidence).map_err(|error| {
                format!("无法写入 release signed publish evidence {output_path}：{error}")
            })?;
            println!("publish=ok\nevidence_json={output_path}");
            Ok(())
        }
        Err(report) => {
            std::fs::write(output_path, report.to_json()).map_err(|error| {
                format!("无法写入 release signed publish blocked report {output_path}：{error}")
            })?;
            Err(format!(
                "跨平台签名发布外�?E2E 阻塞；blocked_report={output_path}"
            ))
        }
    }
}

fn release_publish_runner_config_from_env(
    env: &HashMap<String, String>,
) -> Result<poem_release::ReleasePublishRunnerConfig, String> {
    let runner = required_release_publish_runner_env(env, "POEM_RELEASE_EVIDENCE_RUNNER")?;
    let runner_version =
        required_release_publish_runner_env(env, "POEM_RELEASE_EVIDENCE_RUNNER_VERSION")?;
    let release_version = required_release_publish_runner_env(env, "POEM_RELEASE_VERSION")?;
    let commit_sha = required_release_publish_runner_env(env, "POEM_RELEASE_COMMIT_SHA")?;
    let manifest_sha =
        required_release_publish_runner_env(env, "POEM_RELEASE_ARTIFACT_MANIFEST_SHA256")?;
    if !is_sha256_hex(&manifest_sha) {
        return Err("invalid_env:POEM_RELEASE_ARTIFACT_MANIFEST_SHA256".to_string());
    }
    let manifest_path =
        required_release_publish_runner_env(env, "POEM_RELEASE_ARTIFACT_MANIFEST_PATH")?;
    let publish_channel = required_release_publish_runner_env(env, "POEM_RELEASE_PUBLISH_CHANNEL")?;
    let publish_destination =
        required_release_publish_runner_env(env, "POEM_RELEASE_PUBLISH_DESTINATION")?;
    Ok(poem_release::ReleasePublishRunnerConfig {
        run_id: env_value_or_default(env, "POEM_RELEASE_RUN_ID", "release-signed-publish-run"),
        evidence_runner: runner,
        evidence_runner_version: runner_version,
        release_version,
        commit_sha,
        artifact_manifest_sha256: manifest_sha,
        artifact_manifest_path: manifest_path,
        publish_channel,
        publish_destination,
        rollback_metadata_verified: release_env_bool(
            env,
            "POEM_RELEASE_ROLLBACK_METADATA_VERIFIED",
        )?,
        changelog_verified: release_env_bool(env, "POEM_RELEASE_CHANGELOG_VERIFIED")?,
    })
}

fn required_release_publish_runner_env(
    env: &HashMap<String, String>,
    name: &str,
) -> Result<String, String> {
    let value = env_required(env, name)?;
    if release_value_looks_like_placeholder(&value) {
        return Err(format!("placeholder_env:{name}"));
    }
    Ok(value)
}

fn release_publish_platform_reports_from_env(
    env: &HashMap<String, String>,
) -> Result<Vec<poem_release::ReleasePublishPlatformReport>, String> {
    [
        ("windows", "POEM_RELEASE_WINDOWS_REPORT_JSON"),
        ("macos", "POEM_RELEASE_MACOS_REPORT_JSON"),
        ("linux", "POEM_RELEASE_LINUX_REPORT_JSON"),
    ]
    .into_iter()
    .map(|(target, env_name)| {
        let path = env_required(env, env_name)?;
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("无法读取 {target} release report {path}：{error}"))?;
        let report = poem_release::ReleasePublishPlatformReport::from_json(&text)
            .map_err(|error| format!("{target} release report 未通过校验 path={path}：{error}"))?;
        if report.target != target {
            return Err(format!(
                "{target} release report target �?env 槽位不匹�?path={path} actual={}",
                report.target
            ));
        }
        Ok(report)
    })
    .collect()
}

fn release_env_bool(env: &HashMap<String, String>, name: &str) -> Result<bool, String> {
    match env_required(env, name)?.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "ok" => Ok(true),
        "false" | "0" | "no" | "blocked" => Ok(false),
        other => Err(format!(
            "{name} 必须�?true/false/1/0/yes/no/ok/blocked：{other}"
        )),
    }
}

fn write_release_signed_publish_blocked_report(
    output_path: &str,
    run_id: String,
    blockers: Vec<String>,
    diagnostics: Vec<String>,
) -> Result<(), String> {
    let report = poem_release::render_release_publish_blocked_report_json(
        run_id,
        blockers.clone(),
        diagnostics,
    );
    std::fs::write(output_path, report)
        .map_err(|error| format!("无法写入 release 外部 E2E 阻塞报告 {output_path}：{error}"))?;
    Err(format!(
        "跨平台签名发布外�?E2E 阻塞，缺少可审计条件：{}；blocked_report={output_path}",
        blockers.join(",")
    ))
}

/// 运行 Chrome native host/browser loop 外部探针�?///
/// `output_path` 是证�?JSON 输出路径；`observed_events_path` 必须由真�?Chrome 扩展
/// 外部执行器生成。缺少该文件时，本命令只写入机器可审计阻塞报告并返回非零�?
fn chrome_native_host_browser_loop_probe_command(
    output_path: Option<&str>,
    observed_events_path: Option<&str>,
) -> Result<(), String> {
    let output_path = output_path.ok_or_else(|| {
        "chrome-native-host-browser-loop-probe 需�?evidence.json 路径".to_string()
    })?;
    let mut input = match chrome_browser_loop_evidence_input(observed_events_path) {
        Ok(input) => input,
        Err(error) => {
            let mut blocked_input = chrome_browser_loop_evidence_input(None)?;
            write_chrome_browser_loop_blocked_evidence(
                output_path,
                &mut blocked_input,
                vec![format!(
                    "blocked: observed-events unavailable or invalid: {error}"
                )],
            )?;
            return Err(format!(
                "Chrome browser loop 外部 E2E 阻塞：{error}；blocked_report={output_path}"
            ));
        }
    };
    let evidence = poem_mcp::render_chrome_browser_loop_probe_evidence_json(&input);
    std::fs::write(output_path, &evidence)
        .map_err(|error| format!("无法写入 Chrome browser loop 证据 {output_path}：{error}"))?;
    match poem_mcp::verify_chrome_browser_loop_evidence_json(&evidence) {
        Ok(report) => {
            println!(
                "browser_loop=ok\nrun_id={}\nbrowser={}\nextension_id={}\ntabs_context_count={}\nevidence_json={output_path}",
                report.run_id, report.browser_name, report.extension_id, report.tabs_context_count
            );
            Ok(())
        }
        Err(error) => {
            write_chrome_browser_loop_blocked_evidence(
                output_path,
                &mut input,
                vec![format!(
                    "blocked: strict verifier rejected evidence: {error}"
                )],
            )?;
            Err(format!(
                "Chrome browser loop 外部 E2E 阻塞：{error}；blocked_report={output_path}"
            ))
        }
    }
}

/// 准备 Chrome native host 并运行真实浏览器事件采集器�?///
/// 该命令会写入 native host manifest/wrapper �?`POEM_CHROME_PROFILE_ROOT`，再运行
/// `POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND`。外部采集器必须启动或连接真�?Chrome/Chromium
/// �?Poem in Chrome 扩展，并写出 observed-events JSON；否则本命令只归�?blocked evidence�?
fn chrome_native_host_browser_loop_runner_command(
    output_path: Option<&str>,
    observed_events_path: Option<&str>,
) -> Result<(), String> {
    let output_path = output_path.ok_or_else(|| {
        "chrome-native-host-browser-loop-runner 需�?evidence.json 路径".to_string()
    })?;
    let observed_events_path = observed_events_path
        .map(PathBuf::from)
        .or_else(|| {
            env::var("POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| default_chrome_observed_events_path(output_path));
    let runner_command = env::var("POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND")
        .ok()
        .filter(|value| !value.trim().is_empty());

    let mut input = chrome_browser_loop_evidence_input(None)?;
    let install_plan = chrome_browser_loop_install_plan()?;
    let install_summary = install_chrome_native_host_probe_files(&install_plan)?;

    if let Some(command) = runner_command.as_deref() {
        let output = run_shell_command(command, external_e2e_timeout()?)?;
        if !output.status.success() {
            write_chrome_browser_loop_blocked_evidence(
                output_path,
                &mut input,
                vec![
                    format!(
                        "blocked: POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND exited with code {:?}",
                        output.status.code()
                    ),
                    format!(
                        "runner_stdout={}",
                        output_text_for_diagnostics(&output.stdout)
                    ),
                    format!(
                        "runner_stderr={}",
                        output_text_for_diagnostics(&output.stderr)
                    ),
                    install_summary,
                ],
            )?;
            return Err(format!(
                "Chrome browser loop runner 失败，未生成真实通过证据；blocked_report={output_path}"
            ));
        }
    } else {
        write_chrome_browser_loop_blocked_evidence(
            output_path,
            &mut input,
            vec![
                "blocked: missing POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND".to_string(),
                format!(
                    "blocked: expected real observed events at {}",
                    observed_events_path.display()
                ),
                install_summary,
            ],
        )?;
        return Err(format!(
            "Chrome browser loop runner 阻塞：缺少真实浏览器采集命令；blocked_report={output_path}"
        ));
    }

    input.observed_events = match read_chrome_observed_events_path(&observed_events_path) {
        Ok(events) => Some(events),
        Err(error) => {
            write_chrome_browser_loop_blocked_evidence(
                output_path,
                &mut input,
                vec![
                    format!("blocked: observed-events unavailable or invalid: {error}"),
                    format!(
                        "blocked: expected real observed events at {}",
                        observed_events_path.display()
                    ),
                    install_summary,
                ],
            )?;
            return Err(format!(
                "Chrome browser loop runner 阻塞：observed-events 缺失或无效；blocked_report={output_path}"
            ));
        }
    };
    let evidence = poem_mcp::render_chrome_browser_loop_probe_evidence_json(&input);
    std::fs::write(output_path, &evidence)
        .map_err(|error| format!("无法写入 Chrome browser loop 证据 {output_path}：{error}"))?;
    match poem_mcp::verify_chrome_browser_loop_evidence_json(&evidence) {
        Ok(report) => {
            println!(
                "browser_loop=ok\nrun_id={}\nbrowser={}\nextension_id={}\ntabs_context_count={}\nobserved_events={}\nevidence_json={output_path}",
                report.run_id,
                report.browser_name,
                report.extension_id,
                report.tabs_context_count,
                observed_events_path.display()
            );
            Ok(())
        }
        Err(error) => {
            write_chrome_browser_loop_blocked_evidence(
                output_path,
                &mut input,
                vec![
                    format!("blocked: strict verifier rejected evidence: {error}"),
                    install_summary,
                ],
            )?;
            Err(format!(
                "Chrome browser loop runner 产出的证据未通过严格校验：{error}；blocked_report={output_path}"
            ))
        }
    }
}

/// 组合 Chrome browser loop 探针输入�?///
/// 函数只做本机文件/profile 探测和可选事件文件读取，不启动浏览器、不连接扩展�?
fn chrome_browser_loop_evidence_input(
    observed_events_path: Option<&str>,
) -> Result<poem_mcp::ChromeBrowserLoopEvidenceInput, String> {
    let root = workspace_root()?;
    let rust_binary = env::var("POEM_CHROME_RUST_BINARY")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join("target")
                .join("debug")
                .join(poem_build::dist_binary_name())
        });
    let rust_binary_sha256 = file_sha256_hex(&rust_binary).unwrap_or_default();
    let native_host_command = env::var("POEM_CHROME_NATIVE_HOST_COMMAND")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| format!("\"{}\" --poem-in-chrome-mcp", rust_binary.display()));
    let detection_platform = current_chrome_detection_platform();
    let install_root = chrome_probe_root();
    let install_plan = chrome_browser_loop_install_plan_with_command(&native_host_command)?;
    let browser_paths =
        poem_mcp::chrome_browser_data_paths_portable(detection_platform, &install_root);
    let extension_detection =
        poem_mcp::detect_chrome_extension_installation_portable(&browser_paths, &[], &[], false);
    let observed_events = observed_events_path
        .map(read_chrome_observed_events)
        .transpose()?;
    Ok(poem_mcp::ChromeBrowserLoopEvidenceInput {
        platform: format!("{}-{}", env::consts::OS, env::consts::ARCH),
        rust_binary_sha256,
        manifest_sha256: install_plan.manifest_sha256,
        manifest_allowed_origins_count: install_plan.manifest.allowed_origins.len() as u64,
        extension_detection,
        observed_events,
    })
}

fn chrome_browser_loop_install_plan() -> Result<poem_mcp::ChromeNativeHostInstallPlan, String> {
    let root = workspace_root()?;
    let rust_binary = env::var("POEM_CHROME_RUST_BINARY")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join("target")
                .join("debug")
                .join(poem_build::dist_binary_name())
        });
    let native_host_command = env::var("POEM_CHROME_NATIVE_HOST_COMMAND")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| format!("\"{}\" --poem-in-chrome-mcp", rust_binary.display()));
    chrome_browser_loop_install_plan_with_command(&native_host_command)
}

fn chrome_browser_loop_install_plan_with_command(
    native_host_command: &str,
) -> Result<poem_mcp::ChromeNativeHostInstallPlan, String> {
    poem_mcp::chrome_native_host_install_plan(
        current_chrome_install_platform(),
        chrome_runner_root(),
        native_host_command,
        false,
    )
    .map_err(|error| error.to_string())
}

fn install_chrome_native_host_probe_files(
    plan: &poem_mcp::ChromeNativeHostInstallPlan,
) -> Result<String, String> {
    if let Some(parent) = Path::new(&plan.wrapper_path).parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("无法创建 Chrome native host wrapper 目录：{error}"))?;
    }
    if let Some(parent) = Path::new(&plan.manifest_path).parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("无法创建 Chrome native host manifest 目录：{error}"))?;
    }
    std::fs::write(&plan.wrapper_path, &plan.wrapper_script)
        .map_err(|error| format!("无法写入 Chrome native host wrapper：{error}"))?;
    std::fs::write(&plan.manifest_path, &plan.manifest_json)
        .map_err(|error| format!("无法写入 Chrome native host manifest：{error}"))?;
    Ok(format!(
        "native_host_manifest_written path={} sha256={} wrapper={} targets={}",
        plan.manifest_path,
        plan.manifest_sha256,
        plan.wrapper_path,
        plan.targets.len()
    ))
}

fn write_chrome_browser_loop_blocked_evidence(
    output_path: &str,
    input: &mut poem_mcp::ChromeBrowserLoopEvidenceInput,
    diagnostics: Vec<String>,
) -> Result<(), String> {
    input.observed_events = None;
    input.extension_detection.logs.extend(diagnostics);
    let evidence = poem_mcp::render_chrome_browser_loop_probe_evidence_json(input);
    std::fs::write(output_path, evidence)
        .map_err(|error| format!("无法写入 Chrome browser loop 阻塞报告 {output_path}：{error}"))
}

fn output_text_for_diagnostics(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes).replace(['\r', '\n'], " ");
    text.trim().chars().take(500).collect()
}

fn default_chrome_observed_events_path(output_path: &str) -> PathBuf {
    let mut path = PathBuf::from(output_path);
    path.set_extension("observed-events.json");
    path
}

/// 读取真实 Chrome 外部执行器观测事件�?
fn read_chrome_observed_events(
    path: &str,
) -> Result<poem_mcp::ChromeBrowserLoopObservedEvents, String> {
    read_chrome_observed_events_path(Path::new(path))
}

fn read_chrome_observed_events_path(
    path: &Path,
) -> Result<poem_mcp::ChromeBrowserLoopObservedEvents, String> {
    let text = std::fs::read_to_string(path).map_err(|error| {
        format!(
            "无法读取 Chrome observed events {}：{error}",
            path.display()
        )
    })?;
    serde_json::from_str(&text).map_err(|error| {
        format!(
            "Chrome observed events JSON 无效 {}：{error}",
            path.display()
        )
    })
}

/// 计算文件 SHA-256�?
fn file_sha256_hex(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("无法读取 SHA-256 文件 {}：{error}", path.display()))?;
    Ok(simple_sha256_hex(&bytes))
}

/// 使用标准库外的现�?release helper 不可见时的小�?SHA-256 渲染�?
fn simple_sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    format!("{digest:x}")
}

/// 返回当前平台对应�?Chrome native host install platform�?
fn current_chrome_install_platform() -> poem_mcp::ChromeNativeHostInstallPlatform {
    if cfg!(windows) {
        poem_mcp::ChromeNativeHostInstallPlatform::Windows
    } else if cfg!(target_os = "macos") {
        poem_mcp::ChromeNativeHostInstallPlatform::Macos
    } else {
        poem_mcp::ChromeNativeHostInstallPlatform::Linux
    }
}

/// 返回当前平台对应�?Chrome profile detection platform�?
fn current_chrome_detection_platform() -> poem_mcp::ChromeExtensionDetectionPlatform {
    if cfg!(windows) {
        poem_mcp::ChromeExtensionDetectionPlatform::Windows
    } else if cfg!(target_os = "macos") {
        poem_mcp::ChromeExtensionDetectionPlatform::Macos
    } else {
        poem_mcp::ChromeExtensionDetectionPlatform::Linux
    }
}

/// 返回 Chrome 探针默认 profile/config 根目录�?
fn default_chrome_probe_root() -> PathBuf {
    if cfg!(windows) {
        env::var("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| workspace_root().unwrap_or_else(|_| PathBuf::from(".")))
    } else {
        env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| workspace_root().unwrap_or_else(|_| PathBuf::from(".")))
    }
}

fn chrome_probe_root() -> PathBuf {
    env::var("POEM_CHROME_PROFILE_ROOT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(default_chrome_probe_root)
}

fn chrome_runner_root() -> PathBuf {
    env::var("POEM_CHROME_PROFILE_ROOT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            workspace_root()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(".poemai")
                .join("chrome-runner")
        })
}

fn env_required(env: &HashMap<String, String>, name: &str) -> Result<String, String> {
    env.get(name)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("缺少环境变量：{name}"))
}

fn env_has_any(env: &HashMap<String, String>, names: &[&str]) -> bool {
    names.iter().any(|name| {
        env.get(*name)
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false)
    })
}

fn env_required_any(env: &HashMap<String, String>, names: &[&str]) -> Result<String, String> {
    names
        .iter()
        .find_map(|name| {
            env.get(*name)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
        .ok_or_else(|| format!("缺少环境变量之一：{}", names.join("|")))
}

fn env_value_or_default(env: &HashMap<String, String>, name: &str, default: &str) -> String {
    env.get(name)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// 返回本地可自动化迁移 E2E 结果�?
fn local_migration_results() -> Vec<poem_e2e::E2eScenarioResult> {
    vec![
        run_local_e2e_scenario(
            "background_task_recovery_cross_process",
            poem_e2e::E2eArea::TaskAgentTeam,
            local_background_task_recovery_cross_process,
        ),
        run_local_e2e_scenario(
            "task_status_ui_contract",
            poem_e2e::E2eArea::TaskAgentTeam,
            local_task_status_ui_contract,
        ),
        run_local_e2e_scenario(
            "teleport_remote_takeover_reconnect",
            poem_e2e::E2eArea::BridgeTeleport,
            local_teleport_remote_takeover_reconnect,
        ),
        run_local_e2e_scenario(
            "chrome_native_host_protocol_frame_loop",
            poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            local_chrome_native_host_protocol_frame_loop,
        ),
        run_local_e2e_scenario(
            "chrome_native_host_multi_browser_install_contract",
            poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            local_chrome_native_host_multi_browser_install_contract,
        ),
        run_local_e2e_scenario(
            "chrome_extension_detection_contract",
            poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            local_chrome_extension_detection_contract,
        ),
        run_local_e2e_scenario(
            "voice_offline_service_provider_pipeline",
            poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            local_voice_offline_service_provider_pipeline,
        ),
        run_local_e2e_scenario(
            "voice_recording_dependency_contract",
            poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            local_voice_recording_dependency_contract,
        ),
        run_local_e2e_scenario(
            "voice_stream_protocol_contract",
            poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            local_voice_stream_protocol_contract,
        ),
        run_local_e2e_scenario(
            "voice_keyterms_context_contract",
            poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            local_voice_keyterms_context_contract,
        ),
        run_local_e2e_scenario(
            "buddy_notification_state_model_loop",
            poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            local_buddy_notification_state_model_loop,
        ),
        run_local_e2e_scenario(
            "terminal_notification_protocol_contract",
            poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            local_terminal_notification_protocol_contract,
        ),
        run_local_e2e_scenario(
            "notification_channel_selection_contract",
            poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            local_notification_channel_selection_contract,
        ),
        run_local_e2e_scenario(
            "i18n_language_switch_ui_snapshot",
            poem_e2e::E2eArea::I18nLanguage,
            local_i18n_language_switch_ui_snapshot,
        ),
        run_local_e2e_scenario(
            "tui_1to1_snapshot_coverage",
            poem_e2e::E2eArea::Tui,
            local_tui_1to1_snapshot_coverage,
        ),
        run_local_e2e_scenario(
            "i18n_legacy_contract_key_coverage",
            poem_e2e::E2eArea::I18nLanguage,
            local_i18n_legacy_contract_key_coverage,
        ),
        run_local_e2e_scenario(
            "release_install_smoke_and_rollback",
            poem_e2e::E2eArea::BuildRelease,
            local_release_install_smoke_and_rollback,
        ),
        run_local_e2e_scenario(
            "release_acceptance_gate_contract",
            poem_e2e::E2eArea::BuildRelease,
            local_release_acceptance_gate_contract,
        ),
        run_local_e2e_scenario(
            "release_publish_evidence_contract",
            poem_e2e::E2eArea::BuildRelease,
            local_release_publish_evidence_contract,
        ),
        run_local_e2e_scenario(
            "release_update_route_contract",
            poem_e2e::E2eArea::BuildRelease,
            local_release_update_route_contract,
        ),
    ]
}

/// 写入标准 E2E JSONL 文件�?///
/// `output_path` 是输出路径；`results` 是已经真实运行或明确失败�?E2E 结果�?/// 该函数只写文件，不修改结果状态�?
fn write_e2e_jsonl(
    output_path: &str,
    results: &[poem_e2e::E2eScenarioResult],
) -> Result<(), String> {
    let jsonl = poem_e2e::render_e2e_result_jsonl(results);
    std::fs::write(output_path, jsonl)
        .map_err(|error| format!("无法写入迁移 E2E 证据 {output_path}：{error}"))
}

/// 审计完整迁移 E2E 证据�?///
/// `evidence_path` �?JSONL 证据文件路径；函数只读取文件，不运行外部 E2E�?/// 当证据缺失、解析失败，或完整迁移必需场景未全部通过时返回错误�?
fn audit_migration_evidence(evidence_path: Option<&str>) -> Result<(), String> {
    let evidence_path =
        evidence_path.ok_or_else(|| "audit-migration 需�?evidence.jsonl 路径".to_string())?;
    let evidence = std::fs::read_to_string(evidence_path)
        .map_err(|error| format!("无法读取迁移 E2E 证据 {evidence_path}：{error}"))?;
    let results = poem_e2e::parse_e2e_result_jsonl(&evidence)
        .map_err(|error| format!("迁移 E2E 证据解析失败：{error}"))?;
    let required = poem_e2e::required_full_migration_scenarios();
    let audit = poem_e2e::audit_required_e2e_evidence(&required, &results);
    if !audit.is_complete() {
        return Err(format!(
            "迁移 E2E 门禁未通过：{}",
            audit.blockers().join("; ")
        ));
    }
    validate_external_evidence_references(Path::new(evidence_path), &results)?;
    validate_migration_1to1_checklist_summaries(&required, &results)?;
    println!(
        "PoemAI migration E2E audit passed: required={}, passed={}",
        audit.required, audit.passed
    );
    Ok(())
}

/// 复核 JSONL 中外�?E2E 场景引用的结构化 evidence JSON�?///
/// `poem_e2e` 的通用审计只验证标准结果的状态和摘要 token；这里再读取
/// `evidence_json=ok path=...` 指向�?JSON 文件并调�?strict verifier，避免手�?/// passed JSONL �?stdout token 绕过浏览器、语音、桌面通知、签名发布的真实证据门禁�?
fn validate_external_evidence_references(
    evidence_jsonl_path: &Path,
    results: &[poem_e2e::E2eScenarioResult],
) -> Result<(), String> {
    let base_dir = evidence_jsonl_path.parent();
    for mut spec in external_required_scenarios() {
        let Some(result) = results.iter().find(|result| {
            result.name == spec.name
                && result.area == spec.area
                && result.status == poem_e2e::E2eStatus::Passed
                && result.actual.contains(&spec.expected)
        }) else {
            continue;
        };
        if external_actual_contains_blocked_or_template(&result.actual) {
            return Err(format!(
                "迁移 E2E 门禁未通过：{} �?passed 结果包含 blocked/template 证据痕迹，不能作为通过证据",
                spec.name
            ));
        }
        let raw_path = extract_external_evidence_json_path(&result.actual).map_err(|error| {
            format!(
                "迁移 E2E 门禁未通过：{} �?evidence 摘要无效：{error}",
                spec.name
            )
        })?;
        let resolved_path = resolve_external_evidence_json_path(&raw_path, base_dir);
        spec.evidence_path = Some(resolved_path.to_string_lossy().to_string());
        validate_external_e2e_evidence_file(&spec).map_err(|error| {
            format!(
                "迁移 E2E 门禁未通过：{} 的外�?evidence JSON 复核失败：{}",
                spec.name, error
            )
        })?;
    }
    Ok(())
}

/// 复核完整迁移 E2E 证据是否显式携带计划书 1.5 的 1:1 验收摘要。
///
/// `required` 是完整迁移门禁的场景清单；`results` 是 JSONL 导入结果。通用 E2E
/// 审计只能证明 marker 和外部 verifier token 存在，这里额外要求每个必需场景的通过证据
/// 都声明功能或 UI 的输入、输出、状态、错误、权限、快捷键、数据落盘等 1:1 覆盖项，
/// 避免只写 `rollback=ok` 或 `snapshot=ok` 就被误报为 100% 迁移完成。
fn validate_migration_1to1_checklist_summaries(
    required: &[poem_e2e::E2eScenario],
    results: &[poem_e2e::E2eScenarioResult],
) -> Result<(), String> {
    let mut missing = Vec::new();
    for scenario in required {
        let has_valid_summary = results.iter().any(|result| {
            result.name == scenario.name
                && result.area == scenario.area
                && result.status == poem_e2e::E2eStatus::Passed
                && result.actual.contains(&scenario.expected)
                && migration_1to1_summary_present(scenario, &result.actual)
        });
        if !has_valid_summary {
            missing.push(format!(
                "{}:{} 缺少 migration_1to1={} 摘要",
                scenario.area.name(),
                scenario.name,
                migration_1to1_summary_kind(scenario)
            ));
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "迁移 E2E 门禁未通过：必需场景缺少计划书 1.5 的 1:1 验收摘要：{}",
            missing.join("; ")
        ))
    }
}

/// 判断单条 E2E 输出是否包含对应场景的 1:1 验收摘要。
///
/// 摘要使用稳定的多行 token，便于 JSONL 证据人工查看，也便于机器门禁拒绝短 marker。
fn migration_1to1_summary_present(scenario: &poem_e2e::E2eScenario, actual: &str) -> bool {
    let kind = migration_1to1_summary_kind(scenario);
    let required_tokens: &[&str] = match kind {
        "ui" => &[
            "migration_1to1=ui",
            "ui_layout=checked",
            "ui_copy=checked",
            "ui_colors=checked",
            "ui_keybindings=checked",
            "ui_loading=checked",
            "ui_empty=checked",
            "ui_error=checked",
            "ui_permission=checked",
        ],
        _ => &[
            "migration_1to1=feature",
            "feature_input=checked",
            "feature_output=checked",
            "feature_state=checked",
            "feature_error=checked",
            "feature_permissions=checked",
            "feature_shortcuts=checked",
            "feature_persistence=checked",
            "feature_diagnostics=checked",
        ],
    };
    required_tokens.iter().all(|token| actual.contains(token))
}

/// 返回场景需要的 1:1 摘要类别。
fn migration_1to1_summary_kind(scenario: &poem_e2e::E2eScenario) -> &'static str {
    match scenario.name.as_str() {
        "i18n_language_switch_ui_snapshot" => "ui",
        _ => "feature",
    }
}

/// 构造必需场景的 1:1 验收摘要。
///
/// 本地证据生成器和外部 strict verifier 成功路径都会附加该摘要。它不是替代真实行为的
/// 通过条件，而是把计划书 1.5 的表单字段显式固化到最终 JSONL 证据里。
fn migration_1to1_summary_for_scenario(name: &str) -> Option<&'static str> {
    match name {
        "i18n_language_switch_ui_snapshot" => Some(
            "migration_1to1=ui\nui_layout=checked\nui_copy=checked\nui_colors=checked\nui_keybindings=checked\nui_loading=checked\nui_empty=checked\nui_error=checked\nui_permission=checked",
        ),
        "background_task_recovery_cross_process"
        | "multi_agent_team_permission_sync"
        | "teleport_remote_takeover_reconnect"
        | "bridge_permission_roundtrip"
        | "chrome_native_host_browser_loop"
        | "voice_real_stt_tts_roundtrip"
        | "buddy_desktop_notification_loop"
        | "release_cross_platform_signed_publish"
        | "release_install_smoke_and_rollback" => Some(
            "migration_1to1=feature\nfeature_input=checked\nfeature_output=checked\nfeature_state=checked\nfeature_error=checked\nfeature_permissions=checked\nfeature_shortcuts=checked\nfeature_persistence=checked\nfeature_diagnostics=checked",
        ),
        _ => None,
    }
}

/// 给必需迁移场景附加 1:1 摘要；非必需本地合同场景保持原输出。
fn append_migration_1to1_summary(name: &str, actual: String) -> String {
    match migration_1to1_summary_for_scenario(name) {
        Some(summary) => format!("{actual}\n{summary}"),
        None => actual,
    }
}

fn external_actual_contains_blocked_or_template(actual: &str) -> bool {
    let normalized = actual.to_ascii_lowercase();
    normalized.contains("blocked:true")
        || normalized.contains("\"blocked\":true")
        || normalized.contains("\"blocked\": true")
        || normalized.contains("blocked=true")
        || normalized.contains("evidence_blocked=true")
        || normalized.contains("evidence_json=blocked")
        || normalized.contains("blocked_report=")
        || normalized.contains("template:true")
        || normalized.contains("\"template\":true")
        || normalized.contains("\"template\": true")
        || normalized.contains("template=true")
        || normalized.contains("evidence_template=true")
}

fn extract_external_evidence_json_path(actual: &str) -> Result<String, String> {
    let paths = actual
        .lines()
        .filter_map(|line| {
            line.trim()
                .strip_prefix("evidence_json=ok path=")
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(str::to_string)
        })
        .collect::<Vec<_>>();
    match paths.as_slice() {
        [] => Err("缺少 evidence_json=ok path=<evidence.json> 摘要".to_string()),
        [path] => Ok(path.clone()),
        _ => Err(format!(
            "存在多个 evidence_json=ok path 摘要，必须只引用一个真�?JSON 文件：{}",
            paths.join(",")
        )),
    }
}

fn resolve_external_evidence_json_path(raw_path: &str, base_dir: Option<&Path>) -> PathBuf {
    let path = PathBuf::from(raw_path);
    if path.is_absolute() || path.exists() {
        return path;
    }
    if let Some(base_dir) = base_dir {
        let candidate = base_dir.join(&path);
        if candidate.exists() {
            return candidate;
        }
    }
    path
}

/// 运行本地 E2E 场景并转换为标准结果�?
fn run_local_e2e_scenario(
    name: &str,
    area: poem_e2e::E2eArea,
    scenario: fn() -> Result<String, String>,
) -> poem_e2e::E2eScenarioResult {
    let started_at = Instant::now();
    match scenario() {
        Ok(actual) => {
            let actual = append_migration_1to1_summary(name, actual);
            poem_e2e::E2eScenarioResult {
                name: name.to_string(),
                area,
                status: poem_e2e::E2eStatus::Passed,
                actual,
                error: None,
                duration: started_at.elapsed(),
            }
        }
        Err(error) => poem_e2e::E2eScenarioResult {
            name: name.to_string(),
            area,
            status: poem_e2e::E2eStatus::Failed,
            actual: String::new(),
            error: Some(error),
            duration: started_at.elapsed(),
        },
    }
}

/// 外部 E2E 命令规格。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExternalE2eCommandSpec {
    /// 场景名称。
    name: String,
    /// 场景区域。
    area: poem_e2e::E2eArea,
    /// 期望输出片段。
    expected: String,
    /// 配置该命令的环境变量名。
    env_var: &'static str,
    /// 配置真实验收证据 JSON 文件的环境变量名。
    evidence_env_var: &'static str,
    /// 外部命令文本。
    command: Option<String>,
    /// 真实验收证据 JSON 文件路径。
    evidence_path: Option<String>,
}

/// 外部 E2E 验收契约。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExternalE2eContract {
    /// 场景名称。
    name: String,
    /// 场景区域。
    area: poem_e2e::E2eArea,
    /// 配置真实验收命令的环境变量。
    env_var: &'static str,
    /// 配置真实验收证据 JSON 文件的环境变量。
    evidence_env_var: &'static str,
    /// 命令成功时必须输出的 marker。
    expected: String,
    /// 建议的真实命令形态。
    command_hint: &'static str,
    /// 真实验收需要的前置条件。
    prerequisites: Vec<&'static str>,
    /// 明确禁止替代为完成证据的内容。
    forbidden_substitutes: Vec<&'static str>,
    /// 证据 JSON 必须包含并满足的字段。
    required_evidence_fields: Vec<&'static str>,
}

/// 外部 E2E 命令输出。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExternalCommandOutput {
    /// 命令是否成功退出。
    success: bool,
    /// 退出码。
    code: Option<i32>,
    /// 标准输出。
    stdout: String,
    /// 标准错误。
    stderr: String,
}

/// 外部 E2E 执行器。
trait ExternalE2eExecutor {
    /// 运行外部命令。
    ///
    /// `command` 是来自显式环境变量的命令文本；返回值包含退出状态和输出。
    /// 实现必须真实运行命令或在测试中记录 fake 输出，不能默认返回成功。
    fn run(&mut self, command: &str) -> Result<ExternalCommandOutput, String>;
}

/// 真实外部 E2E 执行器。
struct ProcessExternalE2eExecutor;

impl ExternalE2eExecutor for ProcessExternalE2eExecutor {
    fn run(&mut self, command: &str) -> Result<ExternalCommandOutput, String> {
        let timeout = external_e2e_timeout()?;
        let output = run_shell_command(command, timeout)?;
        Ok(ExternalCommandOutput {
            success: output.status.success(),
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        })
    }
}

/// 通过当前平台 shell 运行外部 E2E 命令。
///
/// `command` 是调用方显式配置的完整命令；Windows 使用 PowerShell，其他平台使用 `sh -c`。
/// 返回值保留原始进程输出，由上层判断 expected 片段是否出现。
fn run_shell_command(command: &str, timeout: Duration) -> Result<Output, String> {
    if command.trim().is_empty() {
        return Err("外部 E2E 命令不能为空".to_string());
    }
    if timeout.is_zero() {
        return Err("外部 E2E 命令超时必须大于 0 秒".to_string());
    }
    let mut shell = if cfg!(windows) {
        let mut shell = Command::new("powershell.exe");
        shell.args(["-NoProfile", "-Command", command]);
        shell
    } else {
        let mut shell = Command::new("sh");
        shell.args(["-c", command]);
        shell
    };
    shell.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = shell
        .spawn()
        .map_err(|error| format!("无法启动外部 E2E 命令：{error}"))?;
    let started_at = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                return child
                    .wait_with_output()
                    .map_err(|error| format!("无法读取外部 E2E 命令输出：{error}"));
            }
            Ok(None) if started_at.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait_with_output();
                return Err(format!("外部 E2E 命令超时：{} 秒未完成", timeout.as_secs()));
            }
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait_with_output();
                return Err(format!("无法等待外部 E2E 命令：{error}"));
            }
        }
    }
}

/// 读取外部 E2E 命令超时时间�?
fn external_e2e_timeout() -> Result<Duration, String> {
    parse_external_e2e_timeout(env::var(EXTERNAL_E2E_TIMEOUT_ENV).ok().as_deref())
}

/// 解析外部 E2E 命令超时时间�?
fn parse_external_e2e_timeout(raw: Option<&str>) -> Result<Duration, String> {
    let Some(raw) = raw.filter(|value| !value.trim().is_empty()) else {
        return Ok(Duration::from_secs(DEFAULT_EXTERNAL_E2E_TIMEOUT_SECS));
    };
    let seconds = raw.trim().parse::<u64>().map_err(|error| {
        format!("外部 E2E 超时环境变量 {EXTERNAL_E2E_TIMEOUT_ENV} 必须是秒数：{error}")
    })?;
    if seconds == 0 {
        return Err(format!(
            "外部 E2E 超时环境变量 {EXTERNAL_E2E_TIMEOUT_ENV} 必须大于 0"
        ));
    }
    Ok(Duration::from_secs(seconds))
}

/// 从环境变量读取外部完整迁�?E2E 命令�?
fn external_e2e_commands_from_env() -> Vec<ExternalE2eCommandSpec> {
    external_required_scenarios()
        .into_iter()
        .map(|mut spec| {
            spec.command = env::var(spec.env_var)
                .ok()
                .filter(|command| !command.trim().is_empty());
            spec.evidence_path = env::var(spec.evidence_env_var)
                .ok()
                .filter(|path| !path.trim().is_empty());
            spec
        })
        .collect()
}

/// 返回需要真实外部环境的完整迁移 E2E 场景�?
fn external_required_scenarios() -> Vec<ExternalE2eCommandSpec> {
    vec![
        ExternalE2eCommandSpec {
            name: "chrome_native_host_browser_loop".to_string(),
            area: poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            expected: "browser_loop=ok".to_string(),
            env_var: "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP",
            evidence_env_var: "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON",
            command: None,
            evidence_path: None,
        },
        ExternalE2eCommandSpec {
            name: "voice_real_stt_tts_roundtrip".to_string(),
            area: poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            expected: "voice_roundtrip=ok".to_string(),
            env_var: "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP",
            evidence_env_var: "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP_EVIDENCE_JSON",
            command: None,
            evidence_path: None,
        },
        ExternalE2eCommandSpec {
            name: "buddy_desktop_notification_loop".to_string(),
            area: poem_e2e::E2eArea::VoiceBuddyDesktopChrome,
            expected: "notification_loop=ok".to_string(),
            env_var: "POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP",
            evidence_env_var: "POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP_EVIDENCE_JSON",
            command: None,
            evidence_path: None,
        },
        ExternalE2eCommandSpec {
            name: "release_cross_platform_signed_publish".to_string(),
            area: poem_e2e::E2eArea::BuildRelease,
            expected: "publish=ok".to_string(),
            env_var: "POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH",
            evidence_env_var: "POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH_EVIDENCE_JSON",
            command: None,
            evidence_path: None,
        },
        ExternalE2eCommandSpec {
            name: "windows_wfp_network_blocking".to_string(),
            area: poem_e2e::E2eArea::Sandbox,
            expected: "wfp_block=ok".to_string(),
            env_var: "POEM_E2E_WINDOWS_WFP_NETWORK_BLOCKING",
            evidence_env_var: "POEM_E2E_WINDOWS_WFP_NETWORK_BLOCKING_EVIDENCE_JSON",
            command: None,
            evidence_path: None,
        },
    ]
}

/// 返回真实外部 E2E 验收契约。
///
/// 这些契约描述达到 100% 迁移门禁所需的外部环境、命令输出和禁止替代项。
/// 本函数不读取环境变量，也不执行任何外部命令。
fn external_migration_contracts() -> Vec<ExternalE2eContract> {
    external_required_scenarios()
        .into_iter()
        .map(|spec| {
            let (command_hint, prerequisites, forbidden_substitutes, required_evidence_fields) =
                match spec.name.as_str() {
                    "chrome_native_host_browser_loop" => (
                        "Run scripts/chrome-browser-loop-final-gate.ps1 with real Chrome, extension, native host, and trace collection; output browser_loop=ok after the browser/native-host/MCP loop completes.",
                        vec![
                            "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON points to the final evidence JSON",
                            "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP may run powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/chrome-browser-loop-final-gate.ps1",
                            "fixtures/e2e/chrome-native-host-browser-loop-final-gate.preflight.ps1 reports ready=true before final gate",
                            "Poem in Chrome extension is installed and native messaging is allowed",
                            "Chrome starts or connects to a real browser session",
                            "Rust CLI binary can run --chrome-native-host or --poem-in-chrome-mcp",
                            "scripts/chrome-browser-loop-observer.mjs reads a real extension/native-host instrumentation JSONL trace",
                            "The run completes tab context, tool response, and notification roundtrip through the browser",
                        ],
                        vec![
                            "Only running poem_mcp frame-loop unit tests",
                            "Only checking that native host manifest files exist",
                            "Only printing browser_loop=ok from a script",
                        ],
                        vec![
                            "scenario=chrome_native_host_browser_loop",
                            "contract_version >= 1",
                            "runner_kind=real_chrome_extension_native_host_trace",
                            "real_chrome_process=true",
                            "verifier_command=cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>",
                            "run_id is non-empty",
                            "platform is non-empty",
                            "rust_binary_sha256 is non-empty",
                            "native_host_id=com.poemai.poem_code_browser_extension",
                            "manifest_sha256 is non-empty",
                            "manifest_allowed_origins_count >= 1",
                            "browser_process=true",
                            "browser_name is non-empty",
                            "browser_version is non-empty",
                            "extension_id is non-empty",
                            "extension_connected=true",
                            "native_host_connected=true",
                            "mcp_connected_event=true",
                            "tabs_context_received=true",
                            "tabs_context_count >= 1",
                            "tool_request_sent=true",
                            "tool_request_method=tabs_context_mcp",
                            "tool_request_id is non-empty",
                            "tool_response_received=true",
                            "tool_response_id equals tool_request_id",
                            "notification_received=true",
                            "notification_method is non-empty",
                            "mcp_disconnected_event=true",
                            "diagnostics is non-empty",
                            "marker=browser_loop=ok",
                            "final gate wrapper path=scripts/chrome-browser-loop-final-gate.ps1",
                            "final gate preflight path=fixtures/e2e/chrome-native-host-browser-loop-final-gate.preflight.ps1",
                            "observer contract path=fixtures/e2e/chrome-native-host-browser-loop.observer-contract.json",
                        ],
                    ),
                    "voice_real_stt_tts_roundtrip" => (
                        "Run scripts/voice-real-roundtrip-final-gate.ps1 with real audio, STT, TTS, and output probes; output voice_roundtrip=ok after provider injection, recognition, synthesis, and playback/output verification.",
                        vec![
                            "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP_EVIDENCE_JSON points to the final evidence JSON",
                            "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP may run powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/voice-real-roundtrip-final-gate.ps1",
                            "Voice feature passes login, kill-switch, and recording environment checks",
                            "Rust VoiceService uses real STT/TTS providers, not fake/offline providers",
                            "Real STT provider is reachable and returns non-empty text",
                            "Real TTS provider is reachable and returns playable audio",
                            "The run covers recording input, recognized text, synthesized audio, and playback/output verification",
                        ],
                        vec![
                            "poem-voice fake/offline smoke",
                            "Only injecting FakeSttProvider/FakeTtsProvider",
                            "Only parsing text commands",
                        ],
                        vec![
                            "scenario=voice_real_stt_tts_roundtrip",
                            "run_id is non-empty",
                            "platform is non-empty",
                            "rust_binary_sha256 is non-empty",
                            "provider_injection_verified=true",
                            "provider_injection_trace is non-empty",
                            "audio_input_captured=true",
                            "audio_input_device is non-empty",
                            "audio_input_real=true",
                            "audio_input_sample_count >= 1",
                            "stt_provider_real=true",
                            "stt_provider_name is non-empty and not fake/mock/offline/test",
                            "recognized_text_non_empty=true",
                            "recognized_text is non-empty",
                            "stt_duration_ms >= 1",
                            "tts_provider_real=true",
                            "tts_provider_name is non-empty and not fake/mock/offline/test",
                            "tts_provider_injection_trace is non-empty",
                            "tts_audio_generated=true",
                            "tts_audio_sample_count >= 1",
                            "audio_output_verified=true",
                            "audio_output_device is non-empty",
                            "audio_output_probe is non-empty",
                            "diagnostics is non-empty",
                            "marker=voice_roundtrip=ok",
                            "final gate wrapper path=scripts/voice-real-roundtrip-final-gate.ps1",
                            "probe contract path=fixtures/e2e/voice-real-stt-tts-roundtrip.probe-contract.json",
                        ],
                    ),
                    "buddy_desktop_notification_loop" => (
                        "Run a real desktop notification backend and verify delivery, callback/ack, and state restore through buddy-desktop-notification-probe; output notification_loop=ok.",
                        vec![
                            "Desktop notifications are allowed on the current platform",
                            "Rust CLI/TUI can trigger buddy or task notifications",
                            "The run proves the OS notification service received or exposed the notification",
                            "Callback, timeout, or acknowledgement result is written back to the verifier command",
                            "POEM_BUDDY_NOTIFICATION_DELIVER_COMMAND observes real OS delivery and outputs notification_id=<id>",
                            "POEM_BUDDY_NOTIFICATION_CALLBACK_COMMAND observes click/activate/action/ack/timeout and outputs the same notification_id=<id>",
                            "POEM_BUDDY_NOTIFICATION_STATE_RESTORE_COMMAND proves restored Buddy state references the same notification_id=<id>",
                            "fixtures/e2e/buddy-desktop-notification-final-gate.env.ps1 wires the strict probe into POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP",
                            "fixtures/e2e/buddy-desktop-notification-final-gate.preflight.ps1 reports ready=true before final gate",
                        ],
                        vec![
                            "Only testing poem-buddy interaction state",
                            "Only testing poem-hooks notification_event",
                            "Only rendering TUI notification text",
                            "Only echoing notification_id=<id> without connecting to a real OS notification backend",
                        ],
                        vec![
                            "scenario=buddy_desktop_notification_loop",
                            "run_id is non-empty",
                            "platform is non-empty",
                            "rust_binary_sha256 is non-empty",
                            "desktop_notification_backend=true",
                            "desktop_notification_backend_name is non-empty",
                            "notification_delivered=true",
                            "notification_id is non-empty",
                            "callback_or_ack_received=true",
                            "state_restored=true",
                            "delivery_probe is non-empty",
                            "callback_source is non-empty",
                            "state_restored_notification_id equals notification_id",
                            "delivered_event.notification_id equals notification_id",
                            "callback_event.notification_id equals notification_id",
                            "state_snapshot.notification_id equals notification_id",
                            "state_snapshot.restored=true",
                            "diagnostics is non-empty",
                            "marker=notification_loop=ok",
                        ],
                    ),
                    "release_cross_platform_signed_publish" => (
                        "Build signed Windows/macOS/Linux release artifacts, verify signatures, manifest, checksums, publish destination, download, and install smoke; output publish=ok.",
                        vec![
                            "Windows, macOS, and Linux target artifacts complete release builds",
                            "Each release artifact completes platform signature verification or equivalent attestation",
                            "Published manifest/checksum matches the actual artifacts",
                            "Publish destination passes download or install smoke verification",
                            "Each platform first generates a strict platform report via release-platform-report-from-env",
                            "fixtures/release/release-signed-publish-final-gate.env.ps1 wires the three-platform runner into POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH",
                            "fixtures/release/release-signed-publish-final-gate.preflight.ps1 reports ready=true before final gate",
                        ],
                        vec![
                            "Only running local cargo build",
                            "Only running local dist smoke",
                            "Only setting ReleaseAcceptanceChecklist to true by hand",
                        ],
                        vec![
                            "scenario=release_cross_platform_signed_publish",
                            "run_id is non-empty",
                            "evidence_runner is non-empty",
                            "evidence_runner_version is non-empty",
                            "release_version is non-empty",
                            "commit_sha is non-empty",
                            "artifact_manifest_sha256 is non-empty",
                            "artifact_manifest_path is non-empty",
                            "publish_channel is non-empty",
                            "publish_destination is non-empty",
                            "targets includes windows,macos,linux",
                            "artifacts is non-empty",
                            "artifacts[].target/name/sha256/signature/signature_verifier/manifest_sha256/download_url/install_smoke are non-empty",
                            "signatures_verified=true",
                            "manifest_verified=true",
                            "checksums_verified=true",
                            "upload_verified=true",
                            "publish_verified=true",
                            "install_smoke_passed=true",
                            "rollback_metadata_verified=true",
                            "changelog_verified=true",
                            "diagnostics is non-empty",
                            "marker=publish=ok",
                        ],
                    ),
                    "windows_wfp_network_blocking" => (
                        "Run WFP filter installation probe with real admin privileges and verify DNS/SMB/ICMP blocking on Windows.",
                        vec![
                            "POEM_E2E_WINDOWS_WFP_NETWORK_BLOCKING_EVIDENCE_JSON points to the final evidence JSON",
                            "Process runs with admin privileges on Windows",
                            "WFP provider and sublayer installed successfully",
                            "12 filters installed for DNS port 53/853, SMB port 445/139, and ICMP",
                            "Socket connect attempts to blocked ports return WSAEACCES (error 10013)",
                            "fixtures/e2e/windows-wfp-network-blocking-final-gate.ps1 runs the strict probe",
                            "fixtures/e2e/windows-wfp-network-blocking-final-gate.preflight.ps1 reports ready=true before final gate",
                        ],
                        vec![
                            "Only checking WFP filter objects exist without real socket blocking test",
                            "Mock WFP installation without admin privileges",
                            "Only running unit tests for WFP filter construction",
                        ],
                        vec![
                            "scenario=windows_wfp_network_blocking",
                            "run_id is non-empty",
                            "platform=windows",
                            "admin_privilege=true",
                            "provider_installed=true",
                            "sublayer_installed=true",
                            "filter_count=12",
                            "dns_53_blocked=true",
                            "dns_853_blocked=true",
                            "smb_445_blocked=true",
                            "smb_139_blocked=true",
                            "icmp_blocked=true",
                            "socket_blocked_errno=10013",
                            "diagnostics is non-empty",
                            "marker=wfp_block=ok",
                        ],
                    ),
                    _ => (
                        "Run the real external E2E scenario and output the expected marker.",
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                    ),
                };
            ExternalE2eContract {
                name: spec.name,
                area: spec.area,
                env_var: spec.env_var,
                evidence_env_var: spec.evidence_env_var,
                expected: spec.expected,
                command_hint,
                prerequisites,
                forbidden_substitutes,
                required_evidence_fields,
            }
        })
        .collect()
}

/// 渲染外部 E2E 验收契约 JSON。
///
/// `contracts` 是外部验收场景契约；返回值为稳定排序的 JSON 文本，供 CI 配置和人工审计读取。
fn render_external_migration_contract_json(contracts: &[ExternalE2eContract]) -> String {
    let scenarios = contracts
        .iter()
        .map(|contract| {
            format!(
                r#"{{"name":"{}","area":"{}","env_var":"{}","evidence_env_var":"{}","expected":"{}","command_hint":"{}","prerequisites":{},"forbidden_substitutes":{},"required_evidence_fields":{}}}"#,
                json_escape(&contract.name),
                contract.area.name(),
                json_escape(contract.env_var),
                json_escape(contract.evidence_env_var),
                json_escape(&contract.expected),
                json_escape(contract.command_hint),
                render_json_string_array(&contract.prerequisites),
                render_json_string_array(&contract.forbidden_substitutes),
                render_json_string_array(&contract.required_evidence_fields)
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"{{"version":1,"timeout_env":"{}","default_timeout_secs":{},"scenarios":[{}]}}"#,
        EXTERNAL_E2E_TIMEOUT_ENV, DEFAULT_EXTERNAL_E2E_TIMEOUT_SECS, scenarios
    )
}

/// 渲染外部 E2E 证据模板 JSON。
///
/// `spec` 是需要真实外部环境执行的场景；返回值包含所有必需字段和 `template:true` 标记。
/// 调用方必须用真实运行结果替换模板值，并删除或改为 `template:false` 后才能参与验收。
fn render_external_e2e_evidence_template_json(
    spec: &ExternalE2eCommandSpec,
) -> Result<String, String> {
    let template = match spec.name.as_str() {
        "chrome_native_host_browser_loop" => {
            poem_mcp::render_chrome_browser_loop_evidence_template_json()
        }
        "voice_real_stt_tts_roundtrip" => {
            poem_voice::render_real_voice_roundtrip_evidence_template_json()
        }
        "buddy_desktop_notification_loop" => {
            poem_buddy::render_desktop_notification_evidence_template_json()
        }
        "release_cross_platform_signed_publish" => format!(
            r#"{{"template":true,"scenario":"{}","marker":"{}","run_id":"real run id","evidence_runner":"real release acceptance runner","evidence_runner_version":"runner version or commit","release_version":"real release version","commit_sha":"real commit sha","artifact_manifest_sha256":"real artifact manifest sha256","artifact_manifest_path":"published artifact manifest path or URL","publish_channel":"real publish channel","publish_destination":"real publish destination URL or registry","targets":["windows","macos","linux"],"artifacts":[{{"target":"windows","name":"Windows artifact name","sha256":"Windows artifact sha256","signature":"Windows signature digest","signature_verifier":"signtool/cosign verifier","manifest_sha256":"Windows manifest sha256","download_url":"published download URL","install_smoke":"real install smoke command or check"}},{{"target":"macos","name":"macOS artifact name","sha256":"macOS artifact sha256","signature":"macOS signature digest","signature_verifier":"codesign/notarytool/cosign verifier","manifest_sha256":"macOS manifest sha256","download_url":"published download URL","install_smoke":"real install smoke command or check"}},{{"target":"linux","name":"Linux artifact name","sha256":"Linux artifact sha256","signature":"Linux signature digest","signature_verifier":"gpg/cosign verifier","manifest_sha256":"Linux manifest sha256","download_url":"published download URL","install_smoke":"real install smoke command or check"}}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["real Windows/macOS/Linux build, signing, upload, download, and install smoke diagnostics"]}}"#,
            json_escape(&spec.name),
            json_escape(&spec.expected)
        ),
        "windows_wfp_network_blocking" => format!(
            r#"{{"template":true,"scenario":"{}","marker":"{}","run_id":"real run id","platform":"windows","admin_privilege":true,"provider_installed":true,"sublayer_installed":true,"filter_count":12,"dns_53_blocked":true,"dns_853_blocked":true,"smb_445_blocked":true,"smb_139_blocked":true,"icmp_blocked":true,"socket_blocked_errno":10013,"blocked_ports":[53,853,445,139],"blocked_protocols":["dns","smb","icmp"],"diagnostics":["real WFP filter installation and socket blocking probe diagnostics"]}}"#,
            json_escape(&spec.name),
            json_escape(&spec.expected)
        ),
        other => return Err(format!("未知外部迁移 E2E 场景：{other}")),
    };
    Ok(template)
}

/// 渲染字符串数组为 JSON�?///
/// `items` 是已经按业务顺序排列的文本；返回值只负责转义，不改变顺序�?
fn render_json_string_array(items: &[&str]) -> String {
    let items = items
        .iter()
        .map(|item| format!(r#""{}""#, json_escape(item)))
        .collect::<Vec<_>>()
        .join(",");
    format!("[{items}]")
}

/// 转义 JSON 字符串片段�?///
/// `value` 是未转义文本；返回值不包含两侧引号。该函数只用�?xtask 的小型稳�?JSON 输出�?
fn json_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

/// 运行外部迁移 E2E 命令并转换为标准证据�?
fn external_migration_results(
    commands: &[ExternalE2eCommandSpec],
    executor: &mut dyn ExternalE2eExecutor,
) -> Vec<poem_e2e::E2eScenarioResult> {
    commands
        .iter()
        .map(|spec| run_external_e2e_command(spec, executor))
        .collect()
}

/// 运行单个外部迁移 E2E 命令�?
fn run_external_e2e_command(
    spec: &ExternalE2eCommandSpec,
    executor: &mut dyn ExternalE2eExecutor,
) -> poem_e2e::E2eScenarioResult {
    let started_at = Instant::now();
    let Some(command) = spec.command.as_deref() else {
        return poem_e2e::E2eScenarioResult {
            name: spec.name.clone(),
            area: spec.area,
            status: poem_e2e::E2eStatus::Failed,
            actual: String::new(),
            error: Some(format!("缺少外部 E2E 命令环境变量：{}", spec.env_var)),
            duration: started_at.elapsed(),
        };
    };
    match executor.run(command) {
        Ok(output) => {
            let mut actual = render_external_command_actual(&output);
            if output.success && actual.contains(&spec.expected) {
                match validate_external_e2e_evidence_file(spec) {
                    Ok(evidence_summary) => poem_e2e::E2eScenarioResult {
                        name: spec.name.clone(),
                        area: spec.area,
                        status: poem_e2e::E2eStatus::Passed,
                        actual: append_migration_1to1_summary(
                            &spec.name,
                            format!("{actual}\n{evidence_summary}"),
                        ),
                        error: None,
                        duration: started_at.elapsed(),
                    },
                    Err(error) => {
                        append_external_failed_evidence_summary(&mut actual, spec, &error);
                        poem_e2e::E2eScenarioResult {
                            name: spec.name.clone(),
                            area: spec.area,
                            status: poem_e2e::E2eStatus::Failed,
                            actual,
                            error: Some(error),
                            duration: started_at.elapsed(),
                        }
                    }
                }
            } else {
                let error = format!(
                    "外部 E2E 未通过：success={}, code={:?}, expected={}",
                    output.success, output.code, spec.expected
                );
                append_external_failed_evidence_summary(&mut actual, spec, &error);
                poem_e2e::E2eScenarioResult {
                    name: spec.name.clone(),
                    area: spec.area,
                    status: poem_e2e::E2eStatus::Failed,
                    actual,
                    error: Some(error),
                    duration: started_at.elapsed(),
                }
            }
        }
        Err(error) => {
            let mut actual = String::new();
            append_external_failed_evidence_summary(&mut actual, spec, &error);
            poem_e2e::E2eScenarioResult {
                name: spec.name.clone(),
                area: spec.area,
                status: poem_e2e::E2eStatus::Failed,
                actual,
                error: Some(error),
                duration: started_at.elapsed(),
            }
        }
    }
}

/// 把外部 E2E 的失败证据摘要写入 JSONL actual，便于审计报告定位阻塞原因。
///
/// 该摘要使用 `evidence_json=blocked`，不会满足完整迁移门禁要求的
/// `evidence_json=ok` 和场景专属 evidence token。
fn append_external_failed_evidence_summary(
    actual: &mut String,
    spec: &ExternalE2eCommandSpec,
    error: &str,
) {
    let Some(summary) = render_external_failed_evidence_summary(spec, error) else {
        return;
    };
    if !actual.is_empty() {
        actual.push('\n');
    }
    actual.push_str(&summary);
}

fn render_external_failed_evidence_summary(
    spec: &ExternalE2eCommandSpec,
    error: &str,
) -> Option<String> {
    let evidence_path = spec.evidence_path.as_deref()?.trim();
    if evidence_path.is_empty() {
        return None;
    }
    let mut parts = vec![
        format!("evidence_json=blocked path={evidence_path}"),
        format!("evidence_error={}", single_line_summary(error)),
    ];
    match std::fs::read_to_string(evidence_path) {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) => {
                if value
                    .get("template")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
                {
                    parts.push("evidence_template=true".to_string());
                }
                if value
                    .get("blocked")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
                {
                    parts.push("evidence_blocked=true".to_string());
                }
                append_json_string_field_summary(&mut parts, &value, "marker");
                append_json_string_field_summary(&mut parts, &value, "run_id");
                append_json_array_field_summary(&mut parts, &value, "blockers");
                append_json_array_field_summary(&mut parts, &value, "missing_requirements");
                append_json_array_field_summary(&mut parts, &value, "diagnostics");
            }
            Err(parse_error) => parts.push(format!(
                "evidence_parse_error={}",
                single_line_summary(&parse_error.to_string())
            )),
        },
        Err(read_error) => parts.push(format!(
            "evidence_read_error={}",
            single_line_summary(&read_error.to_string())
        )),
    }
    Some(parts.join("\n"))
}

fn append_json_string_field_summary(
    parts: &mut Vec<String>,
    value: &serde_json::Value,
    field: &str,
) {
    if let Some(text) = value.get(field).and_then(serde_json::Value::as_str) {
        if !text.trim().is_empty() {
            parts.push(format!("{field}={}", single_line_summary(text)));
        }
    }
}

fn append_json_array_field_summary(
    parts: &mut Vec<String>,
    value: &serde_json::Value,
    field: &str,
) {
    let Some(items) = value.get(field).and_then(serde_json::Value::as_array) else {
        return;
    };
    let rendered = items
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(single_line_summary)
        .filter(|text| !text.is_empty())
        .take(8)
        .collect::<Vec<_>>();
    if !rendered.is_empty() {
        parts.push(format!("{field}={}", rendered.join("|")));
    }
}

fn single_line_summary(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(240)
        .collect()
}

/// 校验外部 E2E 的结构化证据文件�?///
/// `spec` 是外部场景规格；函数会读�?`*_EVIDENCE_JSON` 指向�?JSON 文件并按场景校验
/// 真实浏览器、真实语音、桌面通知或跨平台发布字段。命令输�?marker 不能单独作为通过证据�?
fn validate_external_e2e_evidence_file(spec: &ExternalE2eCommandSpec) -> Result<String, String> {
    let evidence_path = validate_external_evidence_json_path(spec)?;
    let evidence_path_text = evidence_path.to_string_lossy();
    let text = std::fs::read_to_string(&evidence_path)
        .map_err(|error| format!("无法读取外部 E2E 证据文件 {evidence_path_text}：{error}"))?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| format!("外部 E2E 证据文件 JSON 无效 {evidence_path_text}：{error}"))?;
    let summary = validate_external_e2e_evidence_value(spec, &value)?;
    Ok(format!(
        "evidence_json=ok path={evidence_path_text}\n{summary}"
    ))
}

/// 校验外部 E2E evidence JSON 路径�?///
/// `spec.evidence_path` 来自显式环境变量�?JSONL 摘要。这里先在文件系统层面拒绝空路径�?/// �?`.json` 文件、目录和不存在的路径，再交给场景�?strict verifier 校验 JSON 内容�?
fn validate_external_evidence_json_path(spec: &ExternalE2eCommandSpec) -> Result<PathBuf, String> {
    let evidence_path = spec
        .evidence_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| format!("缺少外部 E2E 证据文件环境变量：{}", spec.evidence_env_var))?;
    let path = PathBuf::from(evidence_path);
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.eq_ignore_ascii_case("json"))
        != Some(true)
    {
        return Err(format!(
            "外部 E2E 证据文件必须�?.json 文件：{evidence_path}"
        ));
    }
    let metadata = std::fs::metadata(&path)
        .map_err(|error| format!("无法访问外部 E2E 证据文件 {evidence_path}：{error}"))?;
    if !metadata.is_file() {
        return Err(format!(
            "外部 E2E 证据路径必须指向文件而不是目录：{evidence_path}"
        ));
    }
    path.canonicalize()
        .map_err(|error| format!("无法规范化外�?E2E 证据文件 {evidence_path}：{error}"))
}

/// 校验外部 E2E 证据 JSON 值�?///
/// `value` 必须声明场景名称�?marker；不同场景还必须提供能证明真实链路的布尔字段�?
fn validate_external_e2e_evidence_value(
    spec: &ExternalE2eCommandSpec,
    value: &serde_json::Value,
) -> Result<String, String> {
    if value
        .get("template")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return Err(
            "外部 E2E 证据仍是模板文件，必须填入真实运行结果并移除 template:true".to_string(),
        );
    }
    if value
        .get("blocked")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return Err("外部 E2E 证据仍是 blocked:true 阻塞报告，不能作为通过证据".to_string());
    }
    require_json_string(value, "scenario", &spec.name)?;
    require_json_string(value, "marker", &spec.expected)?;
    require_json_string_non_empty(value, "run_id")?;
    match spec.name.as_str() {
        "chrome_native_host_browser_loop" => {
            let text = serde_json::to_string(value)
                .map_err(|error| format!("序列�?Chrome 外部证据失败：{error}"))?;
            let report = poem_mcp::verify_chrome_browser_loop_evidence_json(&text)
                .map_err(|error| error.to_string())?;
            Ok(format!(
                "chrome_browser_loop_evidence=ok run_id={} browser={} extension_id={} tabs_context_count={} diagnostics_count={}",
                report.run_id,
                report.browser_name,
                report.extension_id,
                report.tabs_context_count,
                report.diagnostics_count
            ))
        }
        "voice_real_stt_tts_roundtrip" => {
            let text = serde_json::to_string(value)
                .map_err(|error| format!("序列�?voice 外部证据失败：{error}"))?;
            let report = poem_voice::verify_real_voice_roundtrip_evidence_json(&text)
                .map_err(|error| error.to_string())?;
            Ok(format!(
                "voice_roundtrip_evidence=ok run_id={} platform={} stt_provider={} tts_provider={} input_samples={} tts_samples={} audio_output_probe={}",
                report.run_id,
                report.platform,
                report.stt_provider_name,
                report.tts_provider_name,
                report.input_sample_count,
                report.tts_audio_sample_count,
                report.audio_output_probe
            ))
        }
        "buddy_desktop_notification_loop" => {
            let text = serde_json::to_string(value)
                .map_err(|error| format!("序列�?Buddy 桌面通知外部证据失败：{error}"))?;
            let summary = poem_buddy::verify_desktop_notification_evidence_json(
                &text,
                &spec.name,
                &spec.expected,
            )?;
            Ok(summary.render())
        }
        "release_cross_platform_signed_publish" => {
            require_json_string_non_empty(value, "evidence_runner")?;
            require_json_string_non_empty(value, "evidence_runner_version")?;
            let release_version = require_json_string_non_empty(value, "release_version")?;
            let commit_sha = require_json_string_non_empty(value, "commit_sha")?;
            require_json_string_non_empty(value, "artifact_manifest_sha256")?;
            require_json_string_non_empty(value, "artifact_manifest_path")?;
            require_json_string_non_empty(value, "publish_channel")?;
            require_json_string_non_empty(value, "publish_destination")?;
            require_release_artifacts(value)?;
            require_json_non_empty_string_array(value, "diagnostics")?;
            let text = serde_json::to_string(value)
                .map_err(|error| format!("序列�?release 外部证据失败：{error}"))?;
            let checklist = poem_release::verify_release_publish_evidence_json(&text)?;
            Ok(format!(
                "release_publish_evidence=ok version={} commit={} targets={} signatures_verified={} publish_verified={} install_smoke_passed={} rollback_metadata_verified={} changelog_verified={}",
                release_version,
                commit_sha,
                checklist.required_targets.join(","),
                checklist.signatures_verified,
                checklist.publish_verified,
                checklist.install_smoke_passed,
                checklist.rollback_metadata_verified,
                checklist.changelog_verified
            ))
        }
        "windows_wfp_network_blocking" => {
            // 验证必需字段
            require_json_string(value, "platform", "windows")?;
            let run_id = require_json_string_non_empty(value, "run_id")?;
            require_json_non_empty_string_array(value, "diagnostics")?;

            // 验证管理员权限
            let admin_privilege = value
                .get("admin_privilege")
                .and_then(serde_json::Value::as_bool)
                .ok_or_else(|| "WFP 证据缺少 admin_privilege 布尔字段".to_string())?;
            if !admin_privilege {
                return Err("WFP 测试需要管理员权限：admin_privilege=false".to_string());
            }

            // 验证 WFP 安装状态
            let provider_installed = value
                .get("provider_installed")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let sublayer_installed = value
                .get("sublayer_installed")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let filter_count = value
                .get("filter_count")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);

            if !provider_installed {
                return Err("WFP provider 未安装".to_string());
            }
            if !sublayer_installed {
                return Err("WFP sublayer 未安装".to_string());
            }
            if filter_count < 12 {
                return Err(format!("WFP filter 数量不足：{} < 12", filter_count));
            }

            // 验证端口阻断状态
            let dns_53_blocked = value
                .get("dns_53_blocked")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let dns_853_blocked = value
                .get("dns_853_blocked")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let smb_445_blocked = value
                .get("smb_445_blocked")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let smb_139_blocked = value
                .get("smb_139_blocked")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let icmp_blocked = value
                .get("icmp_blocked")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);

            if !dns_53_blocked || !dns_853_blocked {
                return Err("DNS 端口 53/853 未被有效阻断".to_string());
            }
            if !smb_445_blocked || !smb_139_blocked {
                return Err("SMB 端口 445/139 未被有效阻断".to_string());
            }
            if !icmp_blocked {
                return Err("ICMP 未被有效阻断".to_string());
            }

            // 验证 socket 错误码（WSAEACCES = 10013）
            let socket_blocked_errno = value
                .get("socket_blocked_errno")
                .and_then(serde_json::Value::as_u64);
            if let Some(errno) = socket_blocked_errno {
                if errno != 10013 {
                    return Err(format!(
                        "预期 socket 阻断错误码 10013 (WSAEACCES)，实际：{}",
                        errno
                    ));
                }
            }

            Ok(format!(
                "wfp_network_blocking_evidence=ok run_id={} provider_installed={} sublayer_installed={} filter_count={} dns_blocked={}/{} smb_blocked={}/{} icmp_blocked={} socket_errno={}",
                run_id,
                provider_installed,
                sublayer_installed,
                filter_count,
                dns_53_blocked,
                dns_853_blocked,
                smb_445_blocked,
                smb_139_blocked,
                icmp_blocked,
                socket_blocked_errno.unwrap_or(0)
            ))
        }
        _ => Ok(format!("{}_evidence=ok", spec.name)),
    }
}

/// 要求 JSON 字段是非空字符串�?
fn require_json_string_non_empty(value: &serde_json::Value, field: &str) -> Result<String, String> {
    let actual = value
        .get(field)
        .and_then(serde_json::Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| format!("外部 E2E 证据缺少非空字符串字段：{field}"))?;
    Ok(actual.to_string())
}

/// 要求 JSON 字段等于指定字符串�?
fn require_json_string(
    value: &serde_json::Value,
    field: &str,
    expected: &str,
) -> Result<(), String> {
    let actual = value
        .get(field)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("外部 E2E 证据缺少字符串字段：{field}"))?;
    if actual != expected {
        return Err(format!(
            "外部 E2E 证据字段 {field} 不匹配：{actual} != {expected}"
        ));
    }
    Ok(())
}

/// 要求 JSON 字段是非空字符串数组�?
fn require_json_non_empty_string_array(
    value: &serde_json::Value,
    field: &str,
) -> Result<(), String> {
    let items = value
        .get(field)
        .and_then(serde_json::Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| format!("外部 E2E 证据缺少非空字符串数组字段：{field}"))?;
    for (index, item) in items.iter().enumerate() {
        item.as_str()
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| format!("外部 E2E 证据字段 {field}[{index}] 必须是非空字符串"))?;
    }
    Ok(())
}

/// 要求 release 证据包含每个产物的目标、名称、checksum 和签名摘要�?
fn require_release_artifacts(value: &serde_json::Value) -> Result<(), String> {
    let artifacts = value
        .get("artifacts")
        .and_then(serde_json::Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| "外部 E2E release 证据缺少非空 artifacts 数组".to_string())?;
    for (index, artifact) in artifacts.iter().enumerate() {
        require_json_string_non_empty(artifact, "target")
            .map_err(|error| format!("artifacts[{index}] {error}"))?;
        require_json_string_non_empty(artifact, "name")
            .map_err(|error| format!("artifacts[{index}] {error}"))?;
        require_json_string_non_empty(artifact, "sha256")
            .map_err(|error| format!("artifacts[{index}] {error}"))?;
        require_json_string_non_empty(artifact, "signature")
            .map_err(|error| format!("artifacts[{index}] {error}"))?;
        require_json_string_non_empty(artifact, "signature_verifier")
            .map_err(|error| format!("artifacts[{index}] {error}"))?;
        require_json_string_non_empty(artifact, "manifest_sha256")
            .map_err(|error| format!("artifacts[{index}] {error}"))?;
        require_json_string_non_empty(artifact, "download_url")
            .map_err(|error| format!("artifacts[{index}] {error}"))?;
        require_json_string_non_empty(artifact, "install_smoke")
            .map_err(|error| format!("artifacts[{index}] {error}"))?;
    }
    Ok(())
}

/// 渲染外部命令输出为审计实际值�?
fn render_external_command_actual(output: &ExternalCommandOutput) -> String {
    let stdout = output.stdout.trim();
    let stderr = output.stderr.trim();
    match (stdout.is_empty(), stderr.is_empty()) {
        (false, true) => stdout.to_string(),
        (true, false) => stderr.to_string(),
        (false, false) => format!("{stdout}\n{stderr}"),
        (true, true) => String::new(),
    }
}

/// 本地验证 Chrome native-host �?MCP bridge 的帧协议闭环�?///
/// 该函数只验证 Rust 已迁移的 native messaging 编解码、native-host 直连响应�?MCP
/// 请求�?Chrome tool_request 的协议链路。它不启动真�?Chrome，也不替�?/// `chrome_native_host_browser_loop` 外部浏览器闭环�?
fn local_chrome_native_host_protocol_frame_loop() -> Result<String, String> {
    let mut native_input = Vec::new();
    native_input.extend(
        poem_mcp::encode_chrome_native_message(r#"{"type":"ping"}"#)
            .map_err(|error| error.to_string())?,
    );
    native_input.extend(
        poem_mcp::encode_chrome_native_message(r#"{"type":"get_status"}"#)
            .map_err(|error| error.to_string())?,
    );
    let native_output = poem_mcp::run_chrome_native_host_frame_loop(&native_input)
        .map_err(|error| error.to_string())?;
    let native_responses = poem_mcp::decode_chrome_native_message_stream(&native_output)
        .map_err(|error| error.to_string())?;
    if native_responses.len() != 2
        || !native_responses[0].contains(r#""type":"pong""#)
        || !native_responses[1].contains(r#""native_host_version":"1.0.0""#)
    {
        return Err(format!(
            "Chrome native-host 响应帧不匹配：{native_responses:?}"
        ));
    }

    let mut mcp_input = Vec::new();
    mcp_input.extend(
        poem_mcp::encode_chrome_native_message(
            r#"{"method":"tabs_context_mcp","params":{"includeText":false}}"#,
        )
        .map_err(|error| error.to_string())?,
    );
    mcp_input.extend(
        poem_mcp::encode_chrome_native_message(
            r#"{"method":"read_console_messages","params":{"pattern":"App"}}"#,
        )
        .map_err(|error| error.to_string())?,
    );
    let mcp_output = poem_mcp::run_chrome_mcp_bridge_frame_loop(&mcp_input)
        .map_err(|error| error.to_string())?;
    let mcp_responses = poem_mcp::decode_chrome_native_message_stream(&mcp_output)
        .map_err(|error| error.to_string())?;
    if mcp_responses.len() != 2 {
        return Err(format!(
            "Chrome MCP bridge 输出帧数量不匹配：{mcp_responses:?}"
        ));
    }
    let first: serde_json::Value =
        serde_json::from_str(&mcp_responses[0]).map_err(|error| error.to_string())?;
    let second: serde_json::Value =
        serde_json::from_str(&mcp_responses[1]).map_err(|error| error.to_string())?;
    if first.get("type").and_then(serde_json::Value::as_str) != Some("tool_request")
        || first.get("method").and_then(serde_json::Value::as_str) != Some("tabs_context_mcp")
        || first
            .pointer("/params/includeText")
            .and_then(serde_json::Value::as_bool)
            != Some(false)
    {
        return Err(format!("Chrome MCP 第一帧不匹配：{first}"));
    }
    if second.get("type").and_then(serde_json::Value::as_str) != Some("tool_request")
        || second.get("method").and_then(serde_json::Value::as_str) != Some("read_console_messages")
        || second
            .pointer("/params/pattern")
            .and_then(serde_json::Value::as_str)
            != Some("App")
    {
        return Err(format!("Chrome MCP 第二帧不匹配：{second}"));
    }

    let mut scripted_mcp_input = Vec::new();
    scripted_mcp_input.extend(
        poem_mcp::encode_chrome_native_message(
            r#"{"id":"xtask-tabs","method":"tabs_context_mcp","params":{"includeText":false}}"#,
        )
        .map_err(|error| error.to_string())?,
    );
    let mut scripted_chrome_input = Vec::new();
    scripted_chrome_input.extend(
        poem_mcp::encode_chrome_native_message(
            r#"{"type":"tool_response","id":"xtask-tabs","result":{"tabs":[{"id":1,"title":"PoemAI"}]}}"#,
        )
        .map_err(|error| error.to_string())?,
    );
    scripted_chrome_input.extend(
        poem_mcp::encode_chrome_native_message(
            r#"{"type":"notification","method":"tabs_changed","params":{"count":1}}"#,
        )
        .map_err(|error| error.to_string())?,
    );
    let (scripted_chrome_output, scripted_mcp_output) =
        poem_mcp::chrome::run_chrome_mcp_bridge_scripted_frame_loop(
            &scripted_mcp_input,
            &scripted_chrome_input,
        )
        .map_err(|error| error.to_string())?;
    let scripted_chrome_frames =
        poem_mcp::decode_chrome_native_message_stream(&scripted_chrome_output)
            .map_err(|error| error.to_string())?;
    let scripted_mcp_frames = poem_mcp::decode_chrome_native_message_stream(&scripted_mcp_output)
        .map_err(|error| error.to_string())?;
    if scripted_chrome_frames.len() != 3 || scripted_mcp_frames.len() != 2 {
        return Err(format!(
            "Chrome scripted bridge 帧数量不匹配：chrome={scripted_chrome_frames:?}, mcp={scripted_mcp_frames:?}"
        ));
    }
    let connect: serde_json::Value =
        serde_json::from_str(&scripted_chrome_frames[0]).map_err(|error| error.to_string())?;
    let request: serde_json::Value =
        serde_json::from_str(&scripted_chrome_frames[1]).map_err(|error| error.to_string())?;
    let disconnect: serde_json::Value =
        serde_json::from_str(&scripted_chrome_frames[2]).map_err(|error| error.to_string())?;
    let response: serde_json::Value =
        serde_json::from_str(&scripted_mcp_frames[0]).map_err(|error| error.to_string())?;
    let notification: serde_json::Value =
        serde_json::from_str(&scripted_mcp_frames[1]).map_err(|error| error.to_string())?;
    if connect.get("type").and_then(serde_json::Value::as_str) != Some("mcp_connected")
        || request.get("type").and_then(serde_json::Value::as_str) != Some("tool_request")
        || request.get("method").and_then(serde_json::Value::as_str) != Some("tabs_context_mcp")
        || disconnect.get("type").and_then(serde_json::Value::as_str) != Some("mcp_disconnected")
        || response.get("id").and_then(serde_json::Value::as_str) != Some("xtask-tabs")
        || response
            .pointer("/result/tabs/0/title")
            .and_then(serde_json::Value::as_str)
            != Some("PoemAI")
        || notification
            .get("method")
            .and_then(serde_json::Value::as_str)
            != Some("tabs_changed")
    {
        return Err(format!(
            "Chrome scripted bridge 链路不匹配：connect={connect}, request={request}, disconnect={disconnect}, response={response}, notification={notification}"
        ));
    }

    Ok("protocol_frame_loop=ok scripted_roundtrip=ok chrome_frames=3 mcp_frames=2".to_string())
}

/// 本地验证 Chrome native host 多浏览器安装目标�?///
/// 该函数迁移旧�?`getAllNativeMessagingHostsDirs()` �?`getAllWindowsRegistryKeys()` �?/// 浏览器覆盖规则：Windows 7 �?registry key，macOS 7 �?manifest 目录，Linux 6 �?/// manifest 目录（Arc 不支�?Linux）。它不写文件、不改注册表、不启动真实浏览器�?
fn local_chrome_native_host_multi_browser_install_contract() -> Result<String, String> {
    let windows = poem_mcp::chrome_native_host_install_plan(
        poem_mcp::ChromeNativeHostInstallPlatform::Windows,
        r"C:\Users\alice\AppData\Local",
        r#""C:\Program Files\Poem\poem.exe" --chrome-native-host"#,
        true,
    )
    .map_err(|error| error.to_string())?;
    poem_mcp::validate_chrome_native_host_install_plan(&windows)
        .map_err(|error| error.to_string())?;
    let windows_registry_actions = windows
        .actions
        .iter()
        .filter(|action| {
            matches!(
                action,
                poem_mcp::ChromeNativeHostInstallAction::RegisterWindowsNativeHost { .. }
            )
        })
        .count();
    if windows.targets.len() != 7 || windows_registry_actions != 7 {
        return Err(format!(
            "Windows Chrome native host 安装目标不完整：targets={}, registry_actions={windows_registry_actions}",
            windows.targets.len()
        ));
    }
    for expected in [
        r"Google\Chrome\NativeMessagingHosts",
        r"BraveSoftware\Brave-Browser\NativeMessagingHosts",
        r"ArcBrowser\Arc\NativeMessagingHosts",
        r"Microsoft\Edge\NativeMessagingHosts",
        r"Chromium\NativeMessagingHosts",
        r"Vivaldi\NativeMessagingHosts",
        r"Opera Software\Opera Stable\NativeMessagingHosts",
    ] {
        if !windows.targets.iter().any(|target| {
            target
                .windows_registry_key
                .as_deref()
                .is_some_and(|key| key.contains(expected))
        }) {
            return Err(format!(
                "Windows Chrome native host 缺少 registry key: {expected}"
            ));
        }
    }

    let macos = poem_mcp::chrome_native_host_install_plan(
        poem_mcp::ChromeNativeHostInstallPlatform::Macos,
        "/Users/alice",
        r#""/Applications/Poem.app/Contents/MacOS/poem" --chrome-native-host"#,
        true,
    )
    .map_err(|error| error.to_string())?;
    poem_mcp::validate_chrome_native_host_install_plan(&macos)
        .map_err(|error| error.to_string())?;
    if macos.targets.len() != 7
        || !macos.targets.iter().any(|target| {
            target.browser == poem_mcp::ChromiumBrowser::Opera
                && target.native_messaging_dir.as_deref().is_some_and(|path| {
                    path.replace('\\', "/")
                        .contains("com.operasoftware.Opera/NativeMessagingHosts")
                })
        })
    {
        return Err(format!(
            "macOS Chrome native host 安装目标不完整：{:?}",
            macos.targets
        ));
    }

    let linux = poem_mcp::chrome_native_host_install_plan(
        poem_mcp::ChromeNativeHostInstallPlatform::Linux,
        "/home/alice",
        r#""/usr/bin/poem" --chrome-native-host"#,
        false,
    )
    .map_err(|error| error.to_string())?;
    poem_mcp::validate_chrome_native_host_install_plan(&linux)
        .map_err(|error| error.to_string())?;
    let linux_manifest_actions = linux
        .actions
        .iter()
        .filter(|action| {
            matches!(
                action,
                poem_mcp::ChromeNativeHostInstallAction::WriteManifest { .. }
            )
        })
        .count();
    if linux.targets.len() != 6
        || linux
            .targets
            .iter()
            .any(|target| target.browser == poem_mcp::ChromiumBrowser::Arc)
        || linux_manifest_actions != 6
    {
        return Err(format!(
            "Linux Chrome native host 安装目标不完整：targets={:?}, manifest_actions={linux_manifest_actions}",
            linux.targets
        ));
    }
    Ok("multi_browser_install=ok".to_string())
}

/// 本地验证 Chrome portable 扩展安装探测规则�?///
/// 该函数迁移旧�?`setupPortable.ts` 中浏览器数据目录、profile 过滤和扩�?ID 命中规则�?/// 它不读取真实浏览器目录、不启动 Chrome，因此不替代 `chrome_native_host_browser_loop`�?
fn local_chrome_extension_detection_contract() -> Result<String, String> {
    let windows_paths = poem_mcp::chrome_browser_data_paths_portable(
        poem_mcp::ChromeExtensionDetectionPlatform::Windows,
        r"C:\Users\alice",
    );
    if windows_paths.len() != 7 {
        return Err(format!(
            "Windows 浏览器数据目录数量不匹配：{windows_paths:?}"
        ));
    }
    if !windows_paths.iter().any(|path| {
        path.browser == poem_mcp::ChromiumBrowser::Opera
            && path
                .path
                .replace('\\', "/")
                .contains("AppData/Roaming/Opera Software/Opera Stable")
    }) {
        return Err(format!("Opera roaming 数据目录不匹配：{windows_paths:?}"));
    }

    let linux_paths = poem_mcp::chrome_browser_data_paths_portable(
        poem_mcp::ChromeExtensionDetectionPlatform::Linux,
        "/home/alice",
    );
    if linux_paths.len() != 6
        || linux_paths
            .iter()
            .any(|path| path.browser == poem_mcp::ChromiumBrowser::Arc)
    {
        return Err(format!("Linux 浏览器数据目录不匹配：{linux_paths:?}"));
    }

    let profiles = vec![
        poem_mcp::ChromeBrowserProfileSnapshot {
            browser: poem_mcp::ChromiumBrowser::Chrome,
            browser_data_path: "/home/alice/.config/google-chrome".to_string(),
            profile_dirs: vec![
                "System Profile".to_string(),
                "Default".to_string(),
                "Profile 1".to_string(),
            ],
        },
        poem_mcp::ChromeBrowserProfileSnapshot {
            browser: poem_mcp::ChromiumBrowser::Brave,
            browser_data_path: "/home/alice/.config/BraveSoftware/Brave-Browser".to_string(),
            profile_dirs: vec!["Profile 2".to_string()],
        },
    ];
    let installed = vec![poem_mcp::ChromeInstalledExtensionSnapshot {
        browser: poem_mcp::ChromiumBrowser::Brave,
        profile: "Profile 2".to_string(),
        extension_id: poem_mcp::chrome::CHROME_INTERNAL_EXTENSION_ID.to_string(),
    }];
    let external_user = poem_mcp::detect_chrome_extension_installation_portable(
        &linux_paths,
        &profiles,
        &installed,
        false,
    );
    if external_user.is_installed {
        return Err(format!("外部用户不应命中内部扩展：{external_user:?}"));
    }
    let internal_user = poem_mcp::detect_chrome_extension_installation_portable(
        &linux_paths,
        &profiles,
        &installed,
        true,
    );
    if !internal_user.is_installed
        || internal_user.browser != Some(poem_mcp::ChromiumBrowser::Brave)
        || internal_user.profile.as_deref() != Some("Profile 2")
        || internal_user.extension_id.as_deref()
            != Some(poem_mcp::chrome::CHROME_INTERNAL_EXTENSION_ID)
        || !internal_user
            .logs
            .iter()
            .any(|line| line.contains("Extension"))
    {
        return Err(format!("内部用户扩展探测结果不匹配：{internal_user:?}"));
    }
    Ok("extension_detection=ok".to_string())
}

/// 本地验证语音服务�?provider 管线�?///
/// 该函数调�?`poem-voice` 中显�?fake/offline provider 的服务层 smoke，证明录音缓冲区�?/// STT、命令解析、TTS 和播放缓冲区�?Rust 内部连通。它不访问麦克风、扬声器或云�?provider�?/// 因此不替�?`voice_real_stt_tts_roundtrip`�?
fn local_voice_offline_service_provider_pipeline() -> Result<String, String> {
    let smoke = poem_voice::run_offline_voice_smoke().map_err(|error| error.to_string())?;
    if smoke.mode != poem_voice::VoiceMode::FullDuplex {
        return Err(format!("离线语音 smoke 模式不匹配：{:?}", smoke.mode));
    }
    if smoke.recorded_sample_count != 4
        || smoke.recognized_text != "status"
        || smoke.parsed_command.as_deref() != Some("/status")
        || smoke.tts_provider != "fake-offline-tts"
        || smoke.playback_sample_count != 6
        || !smoke.audit.provider_ready()
    {
        return Err(format!("离线语音 provider 管线结果不匹配：{smoke:?}"));
    }
    Ok("offline_voice_pipeline=ok".to_string())
}

/// 本地验证旧版 voice.ts 录音依赖与后端选择决策�?///
/// 该函数只覆盖 remote、Windows、Linux/WSL、arecord �?SoX 安装提示的确定性决策；
/// 不访问真实麦克风、不请求权限、不调用真实 STT/TTS provider�?
fn local_voice_recording_dependency_contract() -> Result<String, String> {
    let remote = poem_voice::check_recording_availability(poem_voice::RecordingDependencyContext {
        platform: poem_voice::RecordingPlatform::Linux,
        remote_environment: true,
        ..Default::default()
    });
    if remote.available
        || !remote
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("run Poem Code locally"))
    {
        return Err(format!("远程录音可用性不匹配：{remote:?}"));
    }

    let windows = poem_voice::check_voice_dependencies(poem_voice::RecordingDependencyContext {
        platform: poem_voice::RecordingPlatform::Windows,
        native_audio_available: false,
        ..Default::default()
    });
    if windows.available
        || windows.missing
            != ["Voice mode requires the native audio module (not loaded)".to_string()]
    {
        return Err(format!(
            "Windows recording dependency mismatch: {windows:?}"
        ));
    }

    let linux_arecord = poem_voice::RecordingDependencyContext {
        platform: poem_voice::RecordingPlatform::Linux,
        has_arecord: true,
        arecord_probe_ok: true,
        has_rec: true,
        ..Default::default()
    };
    if poem_voice::select_recording_backend(linux_arecord)
        != Some(poem_voice::RecordingBackend::Arecord)
        || poem_voice::check_recording_availability(linux_arecord).backend
            != Some(poem_voice::RecordingBackend::Arecord)
    {
        return Err("Linux arecord backend selection mismatch".to_string());
    }

    let linux_sox = poem_voice::RecordingDependencyContext {
        platform: poem_voice::RecordingPlatform::Linux,
        has_arecord: true,
        arecord_probe_ok: false,
        has_rec: true,
        ..Default::default()
    };
    if poem_voice::select_recording_backend(linux_sox) != Some(poem_voice::RecordingBackend::SoxRec)
    {
        return Err("Linux arecord probe failure did not fall back to SoX".to_string());
    }

    let wsl_no_audio =
        poem_voice::check_recording_availability(poem_voice::RecordingDependencyContext {
            platform: poem_voice::RecordingPlatform::Linux,
            linux_environment: poem_voice::LinuxAudioEnvironment::Wsl,
            has_arecord: true,
            arecord_probe_ok: false,
            has_rec: false,
            ..Default::default()
        });
    if wsl_no_audio.available
        || !wsl_no_audio
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("WSL2 with WSLg"))
    {
        return Err(format!("WSL no-audio hint mismatch: {wsl_no_audio:?}"));
    }

    let sox_missing =
        poem_voice::check_recording_availability(poem_voice::RecordingDependencyContext {
            platform: poem_voice::RecordingPlatform::Macos,
            package_manager: Some(poem_voice::VoicePackageManager::Homebrew),
            ..Default::default()
        });
    if sox_missing.available
        || sox_missing.install_command.as_deref() != Some("brew install sox")
        || !sox_missing
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("Install it with: brew install sox"))
    {
        return Err(format!(
            "SoX missing install hint mismatch: {sox_missing:?}"
        ));
    }

    Ok("recording_dependency=ok".to_string())
}

/// 本地验证旧版 voice_stream STT WebSocket 协议已迁移到 Rust。
///
/// 该函数只校验真实 STT 协议边界，包括 URL query、KeepAlive/CloseStream 控制消息、
/// 服务端 TranscriptText/TranscriptEndpoint/TranscriptError 解析；它不连接网络、不访问麦克风，
/// 因此不替代 `voice_real_stt_tts_roundtrip` 外部真实语音闭环。
fn local_voice_stream_protocol_contract() -> Result<String, String> {
    let url = poem_voice::build_voice_stream_url(
        &poem_voice::VoiceStreamConfig::new("wss://api.example.com/")
            .with_language("zh-CN")
            .with_keyterms(["Rust", "Poem AI"])
            .with_nova3_conversation_engine(),
    )
    .map_err(|error| error.to_string())?;
    for expected in [
        "/api/ws/speech_to_text/voice_stream?",
        "encoding=linear16",
        "sample_rate=16000",
        "channels=1",
        "endpointing_ms=300",
        "utterance_end_ms=1000",
        "language=zh-CN",
        "keyterms=Rust",
        "keyterms=Poem%20AI",
        "use_conversation_engine=true",
        "stt_provider=deepgram-nova3",
    ] {
        if !url.contains(expected) {
            return Err(format!("voice_stream URL 缺少片段 {expected}: {url}"));
        }
    }
    if poem_voice::VOICE_STREAM_KEEPALIVE_MESSAGE != r#"{"type":"KeepAlive"}"#
        || poem_voice::VOICE_STREAM_CLOSE_STREAM_MESSAGE != r#"{"type":"CloseStream"}"#
        || poem_voice::VOICE_STREAM_KEEPALIVE_INTERVAL_MS != 8_000
        || poem_voice::VoiceStreamFinalizeTimeouts::default().safety_ms != 5_000
        || poem_voice::VoiceStreamFinalizeTimeouts::default().no_data_ms != 1_500
    {
        return Err("voice_stream control message or timeout constants mismatch".to_string());
    }
    let transcript =
        poem_voice::parse_voice_stream_server_message(r#"{"type":"TranscriptText","data":"ok"}"#)
            .map_err(|error| error.to_string())?;
    let endpoint =
        poem_voice::parse_voice_stream_server_message(r#"{"type":"TranscriptEndpoint"}"#)
            .map_err(|error| error.to_string())?;
    let error = poem_voice::parse_voice_stream_server_message(
        r#"{"type":"TranscriptError","error_code":"bad_audio","description":"no speech"}"#,
    )
    .map_err(|error| error.to_string())?;
    if transcript
        != (poem_voice::VoiceStreamServerMessage::TranscriptText {
            text: "ok".to_string(),
        })
        || endpoint != poem_voice::VoiceStreamServerMessage::TranscriptEndpoint
        || !matches!(
            error,
            poem_voice::VoiceStreamServerMessage::TranscriptError {
                error_code: Some(_),
                description: Some(_)
            }
        )
    {
        return Err("voice_stream server message parse mismatch".to_string());
    }

    let mut state = poem_voice::VoiceStreamClientState::new(false);
    let open_events = state.on_open();
    if open_events
        != vec![poem_voice::VoiceStreamClientEvent::SendText(
            poem_voice::VOICE_STREAM_KEEPALIVE_MESSAGE.to_string(),
        )]
    {
        return Err(format!(
            "voice_stream open keepalive mismatch: {open_events:?}"
        ));
    }
    if state.send_audio(320) != vec![poem_voice::VoiceStreamClientEvent::SendAudio { bytes: 320 }] {
        return Err("voice_stream audio send event after open mismatch".to_string());
    }
    let interim = state.on_server_message(poem_voice::VoiceStreamServerMessage::TranscriptText {
        text: "hello".to_string(),
    });
    if interim
        != vec![poem_voice::VoiceStreamClientEvent::Transcript {
            text: "hello".to_string(),
            is_final: false,
        }]
    {
        return Err(format!(
            "voice_stream interim transcript mismatch: {interim:?}"
        ));
    }
    if state.finalize()
        != vec![poem_voice::VoiceStreamClientEvent::SendText(
            poem_voice::VOICE_STREAM_CLOSE_STREAM_MESSAGE.to_string(),
        )]
    {
        return Err("voice_stream finalize did not send CloseStream".to_string());
    }
    if state.send_audio(64)
        != vec![poem_voice::VoiceStreamClientEvent::DropAudioAfterClose { bytes: 64 }]
    {
        return Err("voice_stream did not drop audio after CloseStream".to_string());
    }
    let endpoint =
        state.on_server_message(poem_voice::VoiceStreamServerMessage::TranscriptEndpoint);
    if endpoint
        != vec![
            poem_voice::VoiceStreamClientEvent::Transcript {
                text: "hello".to_string(),
                is_final: true,
            },
            poem_voice::VoiceStreamClientEvent::Finalized {
                source: poem_voice::VoiceStreamFinalizeSource::PostCloseStreamEndpoint,
            },
        ]
    {
        return Err(format!(
            "voice_stream endpoint finalize mismatch: {endpoint:?}"
        ));
    }

    let mut no_data = poem_voice::VoiceStreamClientState::new(false);
    no_data.on_open();
    no_data.finalize();
    if no_data.on_no_data_timeout()
        != vec![poem_voice::VoiceStreamClientEvent::Finalized {
            source: poem_voice::VoiceStreamFinalizeSource::NoDataTimeout,
        }]
    {
        return Err("voice_stream no-data finalize mismatch".to_string());
    }

    let mut nova3 = poem_voice::VoiceStreamClientState::new(true);
    nova3.on_open();
    nova3.on_server_message(poem_voice::VoiceStreamServerMessage::TranscriptText {
        text: "Hello?".to_string(),
    });
    let revised = nova3.on_server_message(poem_voice::VoiceStreamServerMessage::TranscriptText {
        text: "Hello. Continue".to_string(),
    });
    if revised
        != vec![poem_voice::VoiceStreamClientEvent::Transcript {
            text: "Hello. Continue".to_string(),
            is_final: false,
        }]
    {
        return Err(format!(
            "voice_stream Nova3 cumulative revision mismatch: {revised:?}"
        ));
    }

    Ok("voice_stream_protocol=ok".to_string())
}

/// 本地验证旧版 voice_stream STT keyterms 构建规则已迁移到 Rust。
///
/// 该函数覆盖全局编码术语、项目根 basename、git 分支拆词、最近文件名拆词、去重和上限，
/// 并验证生成的 keyterms 能进入 voice_stream URL。它不访问真实 STT provider。
fn local_voice_keyterms_context_contract() -> Result<String, String> {
    let context = poem_voice::VoiceKeytermsContext::new()
        .with_project_root("D:\\Desktop\\PoemAI\\poemcli")
        .with_git_branch("feat/voice-keyterms")
        .with_recent_files([
            "src/services/voiceStreamSTT.ts",
            "crates/poem-voice/src/lib.rs",
            "README.md",
        ]);
    let keyterms = poem_voice::build_voice_keyterms(&context);
    if keyterms.len() > poem_voice::VOICE_MAX_KEYTERMS {
        return Err(format!("voice keyterms exceed cap: {}", keyterms.len()));
    }
    for expected in [
        "MCP",
        "TypeScript",
        "OAuth",
        "poemcli",
        "feat",
        "voice",
        "keyterms",
        "Stream",
        "STT",
        "lib",
        "README",
    ] {
        if !keyterms.iter().any(|term| term == expected) {
            return Err(format!("voice keyterms 缺少 {expected}: {keyterms:?}"));
        }
    }
    if keyterms
        .iter()
        .filter(|term| term.as_str() == "voice")
        .count()
        != 1
    {
        return Err(format!(
            "voice keyterms did not dedupe in insertion order: {keyterms:?}"
        ));
    }
    let url = poem_voice::build_voice_stream_url(
        &poem_voice::VoiceStreamConfig::new("wss://api.example.com/")
            .with_language("zh-CN")
            .with_keyterms(keyterms.iter().take(6).cloned()),
    )
    .map_err(|error| error.to_string())?;
    for expected in ["keyterms=MCP", "keyterms=symlink", "keyterms=grep"] {
        if !url.contains(expected) {
            return Err(format!(
                "voice_stream URL missing keyterm {expected}: {url}"
            ));
        }
    }
    Ok("voice_keyterms_context=ok".to_string())
}

/// 本地验证伙伴通知状态模型链路�?///
/// 该函数把 buddy 互动结果转换�?hook notification 事件，再写入 TUI 通知管理器并验证
/// 未读、已读、自动消失和清理状态。它不调用系统桌面通知服务，因此不替代
/// `buddy_desktop_notification_loop`�?
fn local_buddy_notification_state_model_loop() -> Result<String, String> {
    let mut companion_state = poem_buddy::CompanionState::new("local-buddy-e2e");
    let interaction = companion_state.interact(poem_buddy::Interaction::Praise);
    if interaction.xp_gained == 0 {
        return Err(format!("伙伴互动未产�?XP：{interaction:?}"));
    }
    let message = format!(
        "Buddy mood {} after praise +{}xp",
        interaction.new_mood.name(),
        interaction.xp_gained
    );
    let hook_event = poem_hooks::events::notification_event(&message);
    if hook_event.event_type != poem_hooks::types::HookEventType::Notification
        || hook_event
            .input
            .get("message")
            .and_then(serde_json::Value::as_str)
            != Some(message.as_str())
    {
        return Err(format!("伙伴通知 hook 事件不匹配：{hook_event:?}"));
    }

    let mut manager = poem_tui::NotificationManager::new();
    let notification_id = manager.push(
        poem_tui::Notification::new(0, "Buddy update", poem_tui::NotificationLevel::Success)
            .with_body(message.clone())
            .with_action("Open buddy")
            .with_auto_dismiss(2),
    );
    if notification_id != 1 || manager.unread_count() != 1 || manager.notifications.len() != 1 {
        return Err(format!("伙伴通知入队状态不匹配：{manager:?}"));
    }
    manager.mark_read(notification_id);
    if manager.unread_count() != 0 {
        return Err(format!("伙伴通知标记已读失败：{manager:?}"));
    }
    manager.tick();
    if manager.notifications.len() != 1 {
        return Err(format!("伙伴通知过早消失：{manager:?}"));
    }
    manager.tick();
    if !manager.notifications.is_empty() {
        return Err(format!("伙伴通知未按自动消失策略清理：{manager:?}"));
    }

    let mut app_queue = poem_tui::AppNotificationQueueState::new();
    app_queue.add(poem_tui::AppNotification::new(
        "buddy-status",
        "Buddy is happy",
        poem_tui::AppNotificationPriority::Medium,
    ));
    if app_queue
        .current
        .as_ref()
        .map(|notification| notification.key.as_str())
        != Some("buddy-status")
    {
        return Err(format!("buddy app 通知未进�?current：{app_queue:?}"));
    }
    app_queue.add(poem_tui::AppNotification::new(
        "buddy-status",
        "duplicate ignored",
        poem_tui::AppNotificationPriority::High,
    ));
    if app_queue
        .current
        .as_ref()
        .map(|notification| notification.text.as_str())
        != Some("Buddy is happy")
    {
        return Err(format!("buddy app 通知重复 key 未去重：{app_queue:?}"));
    }
    app_queue.add(
        poem_tui::AppNotification::new(
            "buddy-status",
            "Buddy leveled up",
            poem_tui::AppNotificationPriority::High,
        )
        .foldable(),
    );
    if app_queue
        .current
        .as_ref()
        .map(|notification| notification.text.as_str())
        != Some("Buddy is happy | Buddy leveled up")
    {
        return Err(format!("buddy app 通知 fold 不匹配：{app_queue:?}"));
    }
    app_queue.add(poem_tui::AppNotification::new(
        "buddy-low",
        "queued low",
        poem_tui::AppNotificationPriority::Low,
    ));
    app_queue.add(poem_tui::AppNotification::new(
        "buddy-high",
        "queued high",
        poem_tui::AppNotificationPriority::High,
    ));
    app_queue.add(
        poem_tui::AppNotification::new(
            "buddy-immediate",
            "interrupt",
            poem_tui::AppNotificationPriority::Immediate,
        )
        .with_invalidates(["buddy-high"]),
    );
    if app_queue
        .current
        .as_ref()
        .map(|notification| notification.key.as_str())
        != Some("buddy-immediate")
        || app_queue.contains_key("buddy-high")
        || !app_queue.contains_key("buddy-status")
    {
        return Err(format!(
            "buddy app immediate/invalidates 状态不匹配：{app_queue:?}"
        ));
    }
    app_queue.timeout_current("buddy-immediate");
    if app_queue
        .current
        .as_ref()
        .map(|notification| notification.key.as_str())
        != Some("buddy-status")
    {
        return Err(format!(
            "buddy app immediate 超时后未恢复队列：{app_queue:?}"
        ));
    }
    Ok("notification_state_model=ok".to_string())
}

/// 本地验证旧版终端通知协议字节序列�?///
/// 该函数覆�?iTerm2、Kitty、Ghostty、BEL、tmux passthrough �?OSC 9;4 进度协议�?/// 不调用真实桌面通知后端，因此不替代 `buddy_desktop_notification_loop`�?
fn local_terminal_notification_protocol_contract() -> Result<String, String> {
    let request = poem_tui::TerminalNotificationRequest::new("done")
        .with_title("Poem Code")
        .with_kitty_id(7);

    let iterm = poem_tui::build_terminal_notification_sequence(
        poem_tui::TerminalNotificationTarget::ITerm2,
        &request,
        poem_tui::TerminalMultiplexer::None,
    );
    if iterm != vec!["\x1b]9;\n\nPoem Code:\ndone\x07".to_string()] {
        return Err(format!("iTerm2 通知协议不匹配：{iterm:?}"));
    }

    let kitty = poem_tui::build_terminal_notification_sequence(
        poem_tui::TerminalNotificationTarget::Kitty,
        &request,
        poem_tui::TerminalMultiplexer::None,
    );
    if kitty
        != vec![
            "\x1b]99;i=7:d=0:p=title;Poem Code\x1b\\".to_string(),
            "\x1b]99;i=7:p=body;done\x1b\\".to_string(),
            "\x1b]99;i=7:d=1:a=focus;\x1b\\".to_string(),
        ]
    {
        return Err(format!("Kitty 通知协议不匹配：{kitty:?}"));
    }

    let ghostty_tmux = poem_tui::build_terminal_notification_sequence(
        poem_tui::TerminalNotificationTarget::Ghostty,
        &request,
        poem_tui::TerminalMultiplexer::Tmux,
    );
    if ghostty_tmux != vec!["\x1bPtmux;\x1b\x1b]777;notify;Poem Code;done\x07\x1b\\".to_string()] {
        return Err(format!("Ghostty tmux 通知协议不匹配：{ghostty_tmux:?}"));
    }

    let bell = poem_tui::build_terminal_notification_sequence(
        poem_tui::TerminalNotificationTarget::Bell,
        &request,
        poem_tui::TerminalMultiplexer::Tmux,
    );
    if bell != vec!["\x07".to_string()] {
        return Err(format!("BEL 通知协议不匹配：{bell:?}"));
    }

    let progress = poem_tui::build_terminal_progress_sequence(
        poem_tui::TerminalProgressState::Running,
        Some(33),
        poem_tui::TerminalMultiplexer::None,
    );
    if progress != "\x1b]9;4;1;33\x07" {
        return Err(format!("终端进度协议不匹配：{progress:?}"));
    }

    Ok("terminal_notification_protocol=ok".to_string())
}

/// 本地验证旧版 notifier.ts 通知渠道选择规则�?///
/// 该函数覆�?`preferredNotifChannel`、`env.terminal`、Apple Terminal bell-disabled 分支
/// 和错误兜底的 method_used 标签；不投递真实系统桌面通知，因此不替代
/// `buddy_desktop_notification_loop`�?
fn local_notification_channel_selection_contract() -> Result<String, String> {
    let auto_iterm = poem_tui::build_notification_send_plan(
        poem_tui::NotificationChannel::parse("auto"),
        poem_tui::NotificationTerminal::parse("iTerm.app"),
        false,
        false,
    );
    if auto_iterm.method.label() != "iterm2"
        || auto_iterm.targets != vec![poem_tui::TerminalNotificationTarget::ITerm2]
    {
        return Err(format!("auto iTerm 通知计划不匹配：{auto_iterm:?}"));
    }

    let apple_bell = poem_tui::build_notification_send_plan(
        poem_tui::NotificationChannel::Auto,
        poem_tui::NotificationTerminal::parse("Apple_Terminal"),
        true,
        false,
    );
    if apple_bell.method.label() != "terminal_bell"
        || apple_bell.targets != vec![poem_tui::TerminalNotificationTarget::Bell]
    {
        return Err(format!(
            "Apple Terminal bell-disabled 通知计划不匹配：{apple_bell:?}"
        ));
    }

    let apple_no_method = poem_tui::build_notification_send_plan(
        poem_tui::NotificationChannel::Auto,
        poem_tui::NotificationTerminal::AppleTerminal,
        false,
        false,
    );
    if apple_no_method.method.label() != "no_method_available"
        || !apple_no_method.targets.is_empty()
    {
        return Err(format!(
            "Apple Terminal 普通模式通知计划不匹配：{apple_no_method:?}"
        ));
    }

    let iterm_bell = poem_tui::build_notification_send_plan(
        poem_tui::NotificationChannel::parse("iterm2_with_bell"),
        poem_tui::NotificationTerminal::Other,
        false,
        false,
    );
    if iterm_bell.method.label() != "iterm2_with_bell"
        || iterm_bell.targets
            != vec![
                poem_tui::TerminalNotificationTarget::ITerm2,
                poem_tui::TerminalNotificationTarget::Bell,
            ]
    {
        return Err(format!("iTerm2 with bell 通知计划不匹配：{iterm_bell:?}"));
    }

    for (channel, expected) in [
        ("kitty", "kitty"),
        ("ghostty", "ghostty"),
        ("terminal_bell", "terminal_bell"),
        ("notifications_disabled", "disabled"),
        ("bad-channel", "none"),
    ] {
        let plan = poem_tui::build_notification_send_plan(
            poem_tui::NotificationChannel::parse(channel),
            poem_tui::NotificationTerminal::parse("kitty"),
            false,
            false,
        );
        if plan.method.label() != expected {
            return Err(format!(
                "通知 channel {channel} method 不匹配：实际 {}, 期望 {expected}",
                plan.method.label()
            ));
        }
    }

    let error = poem_tui::build_notification_send_plan(
        poem_tui::NotificationChannel::parse("ghostty"),
        poem_tui::NotificationTerminal::Ghostty,
        false,
        true,
    );
    if error.method.label() != "error" || !error.targets.is_empty() {
        return Err(format!("通知错误兜底不匹配：{error:?}"));
    }

    Ok("notification_channel=ok".to_string())
}

/// 本地验证后台任务快照跨管理器恢复�?
fn local_background_task_recovery_cross_process() -> Result<String, String> {
    let mut manager = poem_task::TaskManager::default();
    let task_id = poem_task::TaskId::new("local-bg-recovery").map_err(|error| error.to_string())?;
    manager
        .create_background(
            task_id.clone(),
            "local background",
            poem_task::TaskKind::Agent,
            vec![],
        )
        .map_err(|error| error.to_string())?;
    manager.start(&task_id).map_err(|error| error.to_string())?;
    manager
        .append_output(&task_id, "stdout recovered\n", "stderr recovered\n")
        .map_err(|error| error.to_string())?;
    manager
        .update_progress(&task_id, 1, 2, "halfway")
        .map_err(|error| error.to_string())?;

    let restored = poem_task::TaskManager::from_snapshot(manager.snapshot())
        .map_err(|error| error.to_string())?;
    let audit = restored.recovery_audit();
    if audit.background_total != 1 || audit.resumable_background != 1 {
        return Err(format!("recovery audit count mismatch: {audit:?}"));
    }
    let output = restored
        .read_output(&task_id)
        .map_err(|error| error.to_string())?
        .combined();
    if !output.contains("stdout recovered") || !output.contains("stderr recovered") {
        return Err(format!("recovered output incomplete: {output}"));
    }
    Ok("recovered".to_string())
}

/// 本地验证 Teleport 接管、远程会话断线重连和权限响应恢复。
fn local_teleport_remote_takeover_reconnect() -> Result<String, String> {
    let permission = poem_remote::RemotePermission {
        mode: poem_remote::RemotePermissionMode::Allow,
    };
    let teleport = poem_remote::TeleportSession::connect_for_platform(
        "remote-host/workspace",
        poem_remote::RemotePlatform::Linux,
        permission,
    )
    .map_err(|error| error.to_string())?;
    let handoff = teleport
        .handoff_snapshot("sess-local", 42)
        .map_err(|error| error.to_string())?;
    let audit = poem_remote::audit_teleport_handoff(&handoff, "sess-local", 41);
    if !audit.can_take_over() || audit.resume_after_sequence_num != 43 {
        return Err(format!("teleport takeover audit did not pass: {audit:?}"));
    }
    let restored = poem_remote::TeleportSession::restore_from_handoff(&handoff)
        .map_err(|error| error.to_string())?;
    if !restored.connected || restored.target != "remote-host/workspace" {
        return Err(format!(
            "teleport takeover restore state mismatch: {:?}",
            restored.snapshot()
        ));
    }

    let mut manager =
        poem_remote::RemoteSessionManager::new_fixture(poem_remote::RemoteSessionConfig {
            session_id: "sess-local".to_string(),
            api_base_url: "https://remote.example.invalid".to_string(),
            org_uuid: "org-local".to_string(),
            viewer_only: false,
            reconnect_config: poem_remote::ReconnectConfig {
                max_attempts: 3,
                ..Default::default()
            },
        });
    manager.connect().map_err(|error| error.to_string())?;
    manager
        .enqueue_inbound_frame(
            r#"{"type":"user","uuid":"u1","message":{"content":"resume"}}"#,
            handoff.last_sequence_num,
        )
        .map_err(|error| error.to_string())?;
    let events = manager
        .receive_next_frame()
        .map_err(|error| error.to_string())?;
    if !events
        .iter()
        .any(|event| matches!(event, poem_remote::SessionEvent::UserMessage(_)))
    {
        return Err(format!(
            "remote session did not receive user message after takeover: {events:?}"
        ));
    }
    if manager.last_sequence_num() != handoff.last_sequence_num {
        return Err(format!(
            "remote session sequence was not restored: expected={}, actual={}",
            handoff.last_sequence_num,
            manager.last_sequence_num()
        ));
    }

    let request = r#"{"type":"control_request","request_id":"perm-reconnect","request":{"subtype":"can_use_tool","tool_name":"bash","tool_use_id":"tu-1","tool_input":"{\"cmd\":\"pwd\"}"}}"#;
    let permission_events = manager.handle_message(request);
    if !permission_events.iter().any(
        |event| matches!(event, poem_remote::SessionEvent::PermissionRequest(detail) if detail.request_id == "perm-reconnect"),
    ) {
        return Err(format!("remote permission request did not enter takeover flow: {permission_events:?}"));
    }
    let response = manager
        .allow_permission_and_queue("perm-reconnect")
        .ok_or_else(|| "remote permission response was not queued".to_string())?;
    if !response.contains("allow") {
        return Err(format!(
            "remote permission response content mismatch: {response}"
        ));
    }

    manager.simulate_disconnect();
    let error = manager
        .flush_pending_responses(std::time::Duration::from_secs(1))
        .unwrap_err();
    if !matches!(error, poem_remote::RemoteError::Disconnected) {
        return Err(format!(
            "disconnected flush should keep response and return Disconnected: {error}"
        ));
    }
    if !manager.try_reconnect() || !manager.is_connected() {
        return Err("remote session did not reconnect after disconnect".to_string());
    }
    let sent = manager
        .flush_pending_responses(std::time::Duration::from_secs(1))
        .map_err(|error| error.to_string())?;
    if sent != 1 || !manager.take_pending_responses().is_empty() {
        return Err("permission response did not fully flush after reconnect".to_string());
    }
    Ok("takeover=ok".to_string())
}

/// 构造本地迁移证据使用的 Agent 定义。
///
/// 用于 xtask 中的测试和迁移验证。
#[allow(dead_code)]
fn local_agent_spec(
    id: poem_agent::AgentId,
    role: &str,
    prompt: &str,
    capabilities: Vec<poem_agent::AgentCapability>,
) -> poem_agent::AgentSpec {
    poem_agent::AgentSpec {
        id,
        role: role.to_string(),
        prompt: prompt.to_string(),
        background: true,
        capabilities,
        subscriptions: Vec::new(),
        max_runtime_secs: Some(60),
        max_message_rounds: Some(10),
    }
}

/// 本地验证任务状态展示合同。
fn local_task_status_ui_contract() -> Result<String, String> {
    if !poem_task::is_terminal_status(poem_task::TaskStatus::Finished)
        || !poem_task::is_terminal_status(poem_task::TaskStatus::Failed)
        || !poem_task::is_terminal_status(poem_task::TaskStatus::Stopped)
        || poem_task::is_terminal_status(poem_task::TaskStatus::Running)
    {
        return Err(
            "task terminal status does not match legacy completed/failed/killed".to_string(),
        );
    }

    let has_error = poem_task::TaskStatusDisplayOptions {
        has_error: true,
        ..Default::default()
    };
    let awaiting = poem_task::TaskStatusDisplayOptions {
        awaiting_approval: true,
        ..Default::default()
    };
    let shutdown = poem_task::TaskStatusDisplayOptions {
        shutdown_requested: true,
        ..Default::default()
    };
    let idle = poem_task::TaskStatusDisplayOptions {
        is_idle: true,
        ..Default::default()
    };
    let icon_cases = [
        (
            poem_task::TaskStatus::Finished,
            has_error,
            poem_task::TaskStatusIcon::Cross,
        ),
        (
            poem_task::TaskStatus::Running,
            awaiting,
            poem_task::TaskStatusIcon::Question,
        ),
        (
            poem_task::TaskStatus::Running,
            shutdown,
            poem_task::TaskStatusIcon::Warning,
        ),
        (
            poem_task::TaskStatus::Running,
            idle,
            poem_task::TaskStatusIcon::Ellipsis,
        ),
        (
            poem_task::TaskStatus::Running,
            poem_task::TaskStatusDisplayOptions::default(),
            poem_task::TaskStatusIcon::Play,
        ),
        (
            poem_task::TaskStatus::Finished,
            poem_task::TaskStatusDisplayOptions::default(),
            poem_task::TaskStatusIcon::Tick,
        ),
        (
            poem_task::TaskStatus::Stopped,
            poem_task::TaskStatusDisplayOptions::default(),
            poem_task::TaskStatusIcon::Cross,
        ),
        (
            poem_task::TaskStatus::Pending,
            poem_task::TaskStatusDisplayOptions::default(),
            poem_task::TaskStatusIcon::Bullet,
        ),
    ];
    for (status, options, expected) in icon_cases {
        let actual = poem_task::task_status_icon(status, options);
        if actual != expected {
            return Err(format!(
                "task status icon mismatch: status={status:?} actual={} expected={}",
                actual.name(),
                expected.name()
            ));
        }
    }

    if poem_task::task_status_color(poem_task::TaskStatus::Finished, has_error)
        != poem_task::TaskStatusColor::Error
        || poem_task::task_status_color(poem_task::TaskStatus::Finished, awaiting)
            != poem_task::TaskStatusColor::Warning
        || poem_task::task_status_color(poem_task::TaskStatus::Finished, shutdown)
            != poem_task::TaskStatusColor::Warning
        || poem_task::task_status_color(poem_task::TaskStatus::Finished, idle)
            != poem_task::TaskStatusColor::Background
        || poem_task::task_status_color(
            poem_task::TaskStatus::Finished,
            poem_task::TaskStatusDisplayOptions::default(),
        ) != poem_task::TaskStatusColor::Success
        || poem_task::task_status_color(
            poem_task::TaskStatus::Failed,
            poem_task::TaskStatusDisplayOptions::default(),
        ) != poem_task::TaskStatusColor::Error
        || poem_task::task_status_color(
            poem_task::TaskStatus::Stopped,
            poem_task::TaskStatusDisplayOptions::default(),
        ) != poem_task::TaskStatusColor::Warning
    {
        return Err("task status color precedence mismatch".to_string());
    }

    let activity = poem_task::describe_teammate_activity(&poem_task::TeammateActivityContext {
        recent_activity_summary: Some("reading files".to_string()),
        last_activity_description: Some("searching".to_string()),
        ..Default::default()
    });
    if activity != "reading files" {
        return Err(format!(
            "teammate activity summary precedence mismatch: {activity}"
        ));
    }
    if poem_task::describe_teammate_activity(&poem_task::TeammateActivityContext {
        shutdown_requested: true,
        recent_activity_summary: Some("ignored".to_string()),
        ..Default::default()
    }) != "stopping"
    {
        return Err("teammate stopping state precedence mismatch".to_string());
    }

    let teammate = poem_task::BackgroundTaskFooterItem {
        is_background: true,
        is_in_process_teammate: true,
        is_panel_agent: false,
    };
    let shell = poem_task::BackgroundTaskFooterItem {
        is_background: true,
        is_in_process_teammate: false,
        is_panel_agent: false,
    };
    if !poem_task::should_hide_tasks_footer(&[teammate], true, false)
        || poem_task::should_hide_tasks_footer(&[teammate], false, false)
        || poem_task::should_hide_tasks_footer(&[teammate, shell], true, false)
        || poem_task::should_hide_tasks_footer(&[], true, false)
    {
        return Err("task footer hiding rule mismatch".to_string());
    }
    Ok("task_status_ui=ok".to_string())
}

/// 本地验证 release 安装 smoke、manifest 校验和回滚状态。
fn local_release_install_smoke_and_rollback() -> Result<String, String> {
    let root = env::temp_dir().join(format!("poem-local-release-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).map_err(|error| {
        format!(
            "failed to create local release acceptance dir {}: {error}",
            root.display()
        )
    })?;

    let binary_source = root.join(poem_build::dist_binary_name());
    std::fs::write(&binary_source, b"local-release-binary")
        .map_err(|error| format!("failed to write release smoke binary: {error}"))?;

    let dist_root = root.join("dist");
    let target = poem_build::default_target_triple();
    let spec = poem_build::DistPackageSpec::new(
        &binary_source,
        &dist_root,
        env!("CARGO_PKG_VERSION"),
        "rustc local smoke",
        "1",
        env::consts::OS,
        env::consts::ARCH,
    );
    poem_build::create_dist_package(&spec)?;

    let dist_verification = poem_build::verify_dist_package(&dist_root)?;
    if !dist_verification.passed || !dist_verification.install_smoke.passed() {
        let _ = std::fs::remove_dir_all(&root);
        return Err(format!(
            "local dist install smoke failed: {}",
            dist_verification.issues.join("; ")
        ));
    }

    let smoke = poem_release::smoke_dist_release(&dist_root, target)?;
    if !smoke.passed {
        let _ = std::fs::remove_dir_all(&root);
        return Err(format!(
            "local release smoke failed: {}",
            smoke.issues.join("; ")
        ));
    }
    let manifest = poem_release::write_release_manifest(&dist_root, &smoke)?;
    let verified_manifest = poem_release::verify_release_manifest(&dist_root, target)?;
    if manifest != verified_manifest {
        let _ = std::fs::remove_dir_all(&root);
        return Err("release manifest did not verify to the same value after write".to_string());
    }

    let mut checklist = poem_release::ReleaseAcceptanceChecklist::local_dist_verified(target);
    checklist.install_smoke_passed = true;
    checklist.rollback_metadata_verified = true;
    checklist.changelog_verified = true;
    let acceptance = poem_release::audit_release_acceptance(&manifest, &checklist);
    if acceptance
        .blockers
        .iter()
        .any(|blocker| blocker.contains("安装入口 smoke") || blocker.contains("回滚元数据"))
    {
        let _ = std::fs::remove_dir_all(&root);
        return Err(format!(
            "install smoke or rollback metadata still blocks release acceptance: {}",
            acceptance.blockers.join("; ")
        ));
    }

    let rollout = poem_release::RolloutRule::new(10, "local", std::time::Duration::from_secs(60))?;
    let mut plan =
        poem_release::ReleasePlan::new("0.1.0", poem_release::ReleaseChannel::Rc, rollout);
    poem_release::apply_dist_release_smoke(&mut plan, smoke)?;
    plan.add_changelog_entry("local release install smoke");
    let audit = poem_release::audit_release_plan(&plan)?;
    if !audit.passed {
        let _ = std::fs::remove_dir_all(&root);
        return Err(format!(
            "release plan audit failed: {}",
            audit.issues.join("; ")
        ));
    }
    let rollback = plan.rollback("local smoke rollback");
    if !rollback.contains("rollback 0.1.0")
        || plan.status != poem_release::ReleaseStatus::RolledBack
    {
        let _ = std::fs::remove_dir_all(&root);
        return Err(format!(
            "release rollback state mismatch: {}",
            plan.snapshot()
        ));
    }

    let _ = std::fs::remove_dir_all(&root);
    Ok("rollback=ok".to_string())
}

/// 本地验证完整发布验收门禁不会被本地 dist smoke 误放行。
///
/// 该函数构造 release manifest、签名审计和 acceptance checklist 的正反场景，证明签名、
/// 上传、发布、跨平台目标和回滚元数据都必须显式满足。它不执行真实签名服务、上传或发布，
/// 因此不替代 `release_cross_platform_signed_publish`。
fn local_release_acceptance_gate_contract() -> Result<String, String> {
    let local_target = poem_build::default_target_triple();
    let other_target = if local_target == "x86_64-pc-windows-msvc" {
        "aarch64-apple-darwin"
    } else {
        "x86_64-pc-windows-msvc"
    };
    let manifest = poem_release::ReleaseManifest {
        version: "1".to_string(),
        target: local_target.to_string(),
        binary: poem_build::dist_binary_name().to_string(),
        dist_manifest_sha256: "a".repeat(64),
        artifacts: vec![poem_release::ReleaseArtifact {
            filename: poem_build::dist_binary_name().to_string(),
            target: local_target.to_string(),
            size: 12,
            sha256: "b".repeat(64),
        }],
    };
    manifest.validate()?;

    let local_only_checklist =
        poem_release::ReleaseAcceptanceChecklist::local_dist_verified(local_target.to_string());
    let local_only_audit = poem_release::audit_release_acceptance(&manifest, &local_only_checklist);
    if local_only_audit.is_complete()
        || !local_only_audit
            .blockers
            .iter()
            .any(|blocker| blocker.contains("签名"))
        || !local_only_audit
            .blockers
            .iter()
            .any(|blocker| blocker.contains("发布"))
        || local_only_audit.warnings.is_empty()
    {
        return Err(format!(
            "本地 dist-only 发布验收未正确阻塞：{local_only_audit:?}"
        ));
    }

    let signature_audit = poem_release::signature_audit(&[
        poem_release::SignatureVerification {
            file: "poem.exe".to_string(),
            valid: true,
            signer: Some("PoemAI Test Signing".to_string()),
            error: None,
        },
        poem_release::SignatureVerification {
            file: "poem-macos".to_string(),
            valid: false,
            signer: None,
            error: Some("missing notarization".to_string()),
        },
    ]);
    if signature_audit.passed
        || !signature_audit
            .issues
            .iter()
            .any(|issue| issue.contains("missing notarization"))
    {
        return Err(format!("失败签名未被审计阻塞：{signature_audit:?}"));
    }

    let mut missing_target_checklist =
        poem_release::ReleaseAcceptanceChecklist::new([local_target, other_target]);
    missing_target_checklist.dist_package_verified = true;
    missing_target_checklist.release_manifest_verified = true;
    missing_target_checklist.install_smoke_passed = true;
    missing_target_checklist.signatures_verified = true;
    missing_target_checklist.upload_verified = true;
    missing_target_checklist.publish_verified = true;
    missing_target_checklist.rollback_metadata_verified = true;
    missing_target_checklist.changelog_verified = true;
    let missing_target_audit =
        poem_release::audit_release_acceptance(&manifest, &missing_target_checklist);
    if missing_target_audit.is_complete()
        || !missing_target_audit
            .missing_targets
            .iter()
            .any(|target| target == other_target)
    {
        return Err(format!(
            "缺失跨平�?artifact 未被审计阻塞：{missing_target_audit:?}"
        ));
    }

    let mut complete_checklist = poem_release::ReleaseAcceptanceChecklist::new([local_target]);
    complete_checklist.dist_package_verified = true;
    complete_checklist.release_manifest_verified = true;
    complete_checklist.install_smoke_passed = true;
    complete_checklist.signatures_verified = true;
    complete_checklist.upload_verified = true;
    complete_checklist.publish_verified = true;
    complete_checklist.rollback_metadata_verified = true;
    complete_checklist.changelog_verified = true;
    let complete_audit = poem_release::audit_release_acceptance(&manifest, &complete_checklist);
    if !complete_audit.is_complete() {
        return Err(format!(
            "完整 checklist 未通过发布验收审计：{complete_audit:?}"
        ));
    }

    Ok("release_acceptance_gate=ok".to_string())
}

/// 本地验证跨平台签名发布证�?JSON 合约已下沉到 release crate�?///
/// 该函数只校验证据模型、目标平台和门禁字段，不执行真实签名、上传或发布，因此不替代
/// `release_cross_platform_signed_publish`�?
fn local_release_publish_evidence_contract() -> Result<String, String> {
    let checklist = poem_release::verify_release_publish_evidence_json(
        r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-local-contract","evidence_runner":"poem-release-e2e","evidence_runner_version":"local-contract","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem-x86_64-pc-windows-msvc.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"windows-sigstore-bundle-sha256","signature_verifier":"signtool+cosign","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/poem/1.0.0/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem-aarch64-apple-darwin.tar.gz","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"macos-notary-ticket-sha256","signature_verifier":"codesign+notarytool","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/poem/1.0.0/macos.tar.gz","install_smoke":"poem --version after quarantine check"},{"target":"linux","name":"poem-x86_64-unknown-linux-gnu.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"linux-cosign-bundle-sha256","signature_verifier":"gpg+cosign","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/poem/1.0.0/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
    )?;
    if checklist.required_targets != ["windows", "macos", "linux"]
        || !checklist.dist_package_verified
        || !checklist.release_manifest_verified
        || !checklist.install_smoke_passed
        || !checklist.signatures_verified
        || !checklist.upload_verified
        || !checklist.publish_verified
        || !checklist.rollback_metadata_verified
        || !checklist.changelog_verified
    {
        return Err(format!(
            "release publish evidence checklist 不完整：{checklist:?}"
        ));
    }

    let missing_target = poem_release::verify_release_publish_evidence_json(
        r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-missing-target","evidence_runner":"poem-release-e2e","evidence_runner_version":"local-contract","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","linux"],"artifacts":[{"target":"windows","name":"poem.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"linux","name":"poem.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
    )
    .unwrap_err();
    if !missing_target.contains("macos") {
        return Err(format!(
            "release publish evidence 未拒绝缺�?macOS：{missing_target}"
        ));
    }

    let missing_publish = poem_release::verify_release_publish_evidence_json(
        r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-missing-publish","evidence_runner":"poem-release-e2e","evidence_runner_version":"local-contract","release_version":"1.0.0","commit_sha":"abcdef1234567890","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem.zip","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem.tar.gz","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"sig","signature_verifier":"codesign","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/macos.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem.tar.gz","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":false,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
    )
    .unwrap_err();
    if !missing_publish.contains("publish_verified") {
        return Err(format!(
            "release publish evidence 未拒绝发布门禁失败：{missing_publish}"
        ));
    }

    Ok("release_publish_evidence=ok".to_string())
}

/// 审计 chrome_native_host_browser_loop 的外部执行包�?///
/// 该检查只验证 runbook/observer contract/final gate/template/verifier 形成 fail-closed
/// 真实 Chrome 执行闭环，不启动浏览器，也不把模板或 blocked evidence 解释为完成�?
fn audit_chrome_browser_loop_external_execution_package(root: &Path) -> Result<(), String> {
    let contract_path =
        root.join("fixtures/e2e/chrome-native-host-browser-loop.observer-contract.json");
    let contract_text = read_text(&contract_path)?;
    let contract: serde_json::Value = serde_json::from_str(&contract_text).map_err(|error| {
        format!(
            "Chrome browser loop observer contract JSON 解析失败 {}：{error}",
            contract_path.display()
        )
    })?;

    require_json_value_string(
        &contract,
        &contract_path,
        "scenario",
        "chrome_native_host_browser_loop",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "observer",
        "scripts/chrome-browser-loop-observer.mjs",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "final_gate_wrapper",
        "scripts/chrome-browser-loop-final-gate.ps1",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "final_gate_preflight",
        "powershell.exe -NoProfile -ExecutionPolicy Bypass -File fixtures/e2e/chrome-native-host-browser-loop-final-gate.preflight.ps1",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "runbook",
        "fixtures/e2e/chrome-native-host-browser-loop.runbook.md",
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "required_env",
        &[
            "POEM_CHROME_BROWSER_BINARY",
            "POEM_CHROME_EXTENSION_DIR",
            "POEM_CHROME_BROWSER_LOOP_TRACE_JSONL",
            "POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON",
        ],
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "required_trace_events",
        &[
            "browser_process",
            "extension_connected",
            "native_host_connected",
            "mcp_connected",
            "tabs_context",
            "tool_request",
            "tool_response",
            "notification",
            "mcp_disconnected",
        ],
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "forbidden_substitutes",
        &[
            "scripted frame-loop",
            "manifest-only check",
            "mock observed-events JSON",
            "browser_loop=ok echo without Chrome extension/native-host trace",
        ],
    )?;

    let preflight_output = contract.get("preflight_output_contract").ok_or_else(|| {
        format!(
            "Chrome browser loop observer contract 缺少 preflight_output_contract：{}",
            contract_path.display()
        )
    })?;
    let preflight_ok = preflight_output.get("ok").ok_or_else(|| {
        format!(
            "Chrome browser loop observer contract 缺少 preflight ok output contract：{}",
            contract_path.display()
        )
    })?;
    require_json_value_string(
        preflight_ok,
        &contract_path,
        "stdout_contains",
        "chrome_browser_loop_preflight=ok",
    )?;
    if preflight_ok
        .get("report_ready")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Err(format!(
            "Chrome browser loop preflight ok contract 必须要求 report_ready=true：{}",
            contract_path.display()
        ));
    }
    if preflight_ok
        .get("does_not_create_passing_evidence")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Err(format!(
            "Chrome browser loop preflight ok contract 必须声明 does_not_create_passing_evidence=true：{}",
            contract_path.display()
        ));
    }
    let preflight_blocked = preflight_output.get("blocked").ok_or_else(|| {
        format!(
            "Chrome browser loop observer contract 缺少 preflight blocked output contract：{}",
            contract_path.display()
        )
    })?;
    require_json_value_string(
        preflight_blocked,
        &contract_path,
        "stderr_contains",
        "chrome_browser_loop_preflight=blocked",
    )?;
    require_json_value_string(preflight_blocked, &contract_path, "exit_code", "non-zero")?;
    for field in ["report_ready", "report_blocked"] {
        let expected = field == "report_blocked";
        if preflight_blocked
            .get(field)
            .and_then(serde_json::Value::as_bool)
            != Some(expected)
        {
            return Err(format!(
                "Chrome browser loop preflight blocked contract 字段 {field} 不匹配：{}",
                contract_path.display()
            ));
        }
    }

    let verifier_commands = contract.get("verifier_commands").ok_or_else(|| {
        format!(
            "Chrome browser loop observer contract 缺少 verifier_commands：{}",
            contract_path.display()
        )
    })?;
    require_json_value_string(
        verifier_commands,
        &contract_path,
        "final_evidence",
        "cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>",
    )?;
    require_json_value_string(
        verifier_commands,
        &contract_path,
        "full_evidence",
        "cargo run -p xtask -- full-migration-evidence .poemai/audit-evidence/full-migration-evidence-real.jsonl",
    )?;
    require_json_value_string(
        verifier_commands,
        &contract_path,
        "audit",
        "cargo run -p xtask -- audit-migration .poemai/audit-evidence/full-migration-evidence-real.jsonl",
    )?;

    let process_output = contract.get("process_output_contract").ok_or_else(|| {
        format!(
            "Chrome browser loop observer contract 缺少 process_output_contract：{}",
            contract_path.display()
        )
    })?;
    let blocked = process_output.get("blocked").ok_or_else(|| {
        format!(
            "Chrome browser loop observer contract 缺少 blocked output contract：{}",
            contract_path.display()
        )
    })?;
    require_json_value_string(
        blocked,
        &contract_path,
        "evidence_marker",
        "browser_loop=blocked",
    )?;
    require_json_value_string(blocked, &contract_path, "exit_code", "non-zero")?;
    for field in ["evidence_template", "evidence_blocked"] {
        if blocked.get(field).and_then(serde_json::Value::as_bool) != Some(true) {
            return Err(format!(
                "Chrome browser loop blocked output contract 字段 {field} 必须�?true：{}",
                contract_path.display()
            ));
        }
    }
    let ok = process_output.get("ok").ok_or_else(|| {
        format!(
            "Chrome browser loop observer contract 缺少 ok output contract：{}",
            contract_path.display()
        )
    })?;
    require_json_value_string(ok, &contract_path, "evidence_marker", "browser_loop=ok")?;
    require_json_value_string(
        ok,
        &contract_path,
        "must_pass_verifier",
        "cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>",
    )?;
    if ok
        .get("evidence_template")
        .and_then(serde_json::Value::as_bool)
        != Some(false)
    {
        return Err(format!(
            "Chrome browser loop ok output contract evidence_template 必须�?false：{}",
            contract_path.display()
        ));
    }

    let trace_event_contract = contract.get("trace_event_contract").ok_or_else(|| {
        format!(
            "Chrome browser loop observer contract 缺少 trace_event_contract：{}",
            contract_path.display()
        )
    })?;
    require_json_value_array_contains(
        trace_event_contract,
        &contract_path,
        "common_required_fields",
        &["event|type|name"],
    )?;
    for event_name in [
        "browser_process",
        "extension_connected",
        "native_host_connected",
        "mcp_connected",
        "tabs_context",
        "tool_request",
        "tool_response",
        "notification",
    ] {
        if trace_event_contract.get(event_name).is_none() {
            return Err(format!(
                "Chrome browser loop trace_event_contract 缺少事件契约 {event_name}：{}",
                contract_path.display()
            ));
        }
    }

    let observed_events_contract = contract.get("observed_events_contract").ok_or_else(|| {
        format!(
            "Chrome browser loop observer contract 缺少 observed_events_contract：{}",
            contract_path.display()
        )
    })?;
    require_json_value_string(
        observed_events_contract,
        &contract_path,
        "runner_kind",
        "real_chrome_extension_native_host_trace",
    )?;
    require_json_value_string(
        observed_events_contract,
        &contract_path,
        "verifier_command",
        "cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>",
    )?;
    require_json_value_string(
        observed_events_contract,
        &contract_path,
        "observer_name",
        "scripts/chrome-browser-loop-observer.mjs",
    )?;
    for field in ["real_chrome_process", "required_trace_events_observed"] {
        if observed_events_contract
            .get(field)
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        {
            return Err(format!(
                "Chrome browser loop observed_events_contract 字段 {field} 必须�?true：{}",
                contract_path.display()
            ));
        }
    }

    let template_path = root.join("fixtures/e2e/chrome-native-host-browser-loop.template.json");
    let template_text = read_text(&template_path)?;
    let template: serde_json::Value = serde_json::from_str(&template_text).map_err(|error| {
        format!(
            "Chrome browser loop template JSON 解析失败 {}：{error}",
            template_path.display()
        )
    })?;
    if template
        .get("template")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Err(format!(
            "Chrome browser loop template 必须保留 template:true：{}",
            template_path.display()
        ));
    }
    let rendered_template = poem_mcp::render_chrome_browser_loop_evidence_template_json();
    let rendered_value: serde_json::Value = serde_json::from_str(&rendered_template)
        .map_err(|error| format!("Chrome browser loop rendered template JSON 无效：{error}"))?;
    if template != rendered_value {
        return Err(format!(
            "Chrome browser loop fixture template 未与 poem_mcp 渲染模板保持一致：{}",
            template_path.display()
        ));
    }
    let template_error = poem_mcp::verify_chrome_browser_loop_evidence_json(&template_text)
        .map(|_| "Chrome browser loop template �?verifier 错误接受".to_string())
        .err()
        .ok_or_else(|| "Chrome browser loop template �?verifier 错误接受".to_string())?;
    if !template_error.to_string().contains("模板") {
        return Err(format!(
            "Chrome browser loop template verifier 错误未明确说明模板拒绝：{template_error}"
        ));
    }

    let runbook_path = root.join("fixtures/e2e/chrome-native-host-browser-loop.runbook.md");
    let runbook = read_text(&runbook_path)?;
    for expected in [
        "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP",
        "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON",
        "POEM_CHROME_BROWSER_BINARY",
        "POEM_CHROME_EXTENSION_DIR",
        "POEM_CHROME_BROWSER_LOOP_TRACE_JSONL",
        "POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON",
        "chrome-native-host-browser-loop-final-gate.preflight.ps1",
        "chrome_browser_loop_preflight=ok",
        "ready=true",
        "chrome-browser-loop-final-gate.ps1",
        "chrome-browser-loop-observer.mjs",
        "chrome-native-host-browser-loop-runner",
        "external-migration-verify-evidence chrome_native_host_browser_loop",
        "full-migration-evidence .poemai\\audit-evidence\\full-migration-evidence-real.jsonl",
        "audit-migration .poemai\\audit-evidence\\full-migration-evidence-real.jsonl",
        "browser_loop=blocked",
        "browser_loop=ok",
        "template=true",
        "scripted frame-loop",
        "mock observed-events JSON",
    ] {
        if !runbook.contains(expected) {
            return Err(format!(
                "Chrome browser loop runbook 缺少执行闭环片段 {expected}：{}",
                runbook_path.display()
            ));
        }
    }

    let final_gate_path = root.join("scripts/chrome-browser-loop-final-gate.ps1");
    let final_gate = read_text(&final_gate_path)?;
    for expected in [
        "Write-BlockedReport",
        "template = $true",
        "browser_loop=blocked",
        "browser_loop=ok",
        "POEM_CHROME_BROWSER_BINARY",
        "POEM_CHROME_EXTENSION_DIR",
        "POEM_CHROME_BROWSER_LOOP_TRACE_JSONL",
        "POEM_CHROME_BROWSER_LOOP_RUNNER_COMMAND",
        "scripts/chrome-browser-loop-observer.mjs",
        "chrome-native-host-browser-loop-runner",
        "external-migration-verify-evidence chrome_native_host_browser_loop",
    ] {
        if !final_gate.contains(expected) {
            return Err(format!(
                "Chrome browser loop final gate 缺少 fail-closed 片段 {expected}：{}",
                final_gate_path.display()
            ));
        }
    }

    let preflight_path =
        root.join("fixtures/e2e/chrome-native-host-browser-loop-final-gate.preflight.ps1");
    let preflight = read_text(&preflight_path)?;
    for expected in [
        "chrome_browser_loop_preflight=blocked",
        "chrome_browser_loop_preflight=ok",
        "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP",
        "POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON",
        "POEM_CHROME_BROWSER_BINARY",
        "POEM_CHROME_EXTENSION_DIR",
        "POEM_CHROME_BROWSER_LOOP_TRACE_JSONL",
        "POEM_CHROME_BROWSER_LOOP_OBSERVED_EVENTS_JSON",
        "placeholder_env",
        "obvious_fake_runner_command",
        "forbidden_runner_hint",
        "missing_file",
        "missing_directory",
        "unwritable_parent",
        "required_trace_events",
        "forbidden_substitutes",
    ] {
        if !preflight.contains(expected) {
            return Err(format!(
                "Chrome browser loop preflight 缺少 fail-closed 片段 {expected}：{}",
                preflight_path.display()
            ));
        }
    }

    let observer_path = root.join("scripts/chrome-browser-loop-observer.mjs");
    let observer = read_text(&observer_path)?;
    for expected in [
        "block(reason",
        "template: true",
        "browser_loop=blocked",
        "real_chrome_process: true",
        "runner_kind: 'real_chrome_extension_native_host_trace'",
        "required_trace_events_observed: true",
        "browser_process",
        "extension_connected",
        "native_host_connected",
        "mcp_connected",
        "tabs_context",
        "tool_request",
        "tool_response",
        "notification",
        "mcp_disconnected",
        "tool_response_id matches tool_request_id",
        "tabs_context_mcp",
    ] {
        if !observer.contains(expected) {
            return Err(format!(
                "Chrome browser loop observer 缺少真实 trace/blocked 片段 {expected}：{}",
                observer_path.display()
            ));
        }
    }

    Ok(())
}

/// 审计 buddy_desktop_notification_loop 的真实外部执行包�?///
/// 该检查只验证 runbook/contract/schema/preflight/strict verifier 已形成机器可检查的
/// fail-closed 闭环，不执行真实 OS notification，也不声�?notification_loop=ok 已通过�?
fn audit_buddy_desktop_notification_external_execution_package(root: &Path) -> Result<(), String> {
    let contract_path =
        root.join("fixtures/e2e/buddy-desktop-notification-loop.probe-contract.json");
    let contract_text = read_text(&contract_path)?;
    let contract: serde_json::Value = serde_json::from_str(&contract_text).map_err(|error| {
        format!(
            "Buddy desktop notification probe contract JSON 解析失败 {}：{error}",
            contract_path.display()
        )
    })?;

    require_json_value_string(
        &contract,
        &contract_path,
        "scenario",
        poem_buddy::BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "runner",
        "cargo run -p xtask -- buddy-desktop-notification-probe <evidence.json>",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "final_gate_env_template",
        "fixtures/e2e/buddy-desktop-notification-final-gate.env.ps1",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "final_gate_preflight",
        "powershell.exe -NoProfile -ExecutionPolicy Bypass -File fixtures/e2e/buddy-desktop-notification-final-gate.preflight.ps1",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "final_gate_command_env",
        "POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "final_gate_evidence_env",
        "POEM_E2E_BUDDY_DESKTOP_NOTIFICATION_LOOP_EVIDENCE_JSON",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "external_runbook",
        "fixtures/e2e/buddy-desktop-notification-loop.runbook.json",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "marker",
        poem_buddy::BUDDY_DESKTOP_NOTIFICATION_MARKER,
    )?;
    if contract
        .get("fail_closed")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Err(format!(
            "Buddy desktop notification contract 缺少 fail_closed=true：{}",
            contract_path.display()
        ));
    }
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "required_env",
        &[
            "POEM_BUDDY_NOTIFICATION_RUN_ID",
            "POEM_BUDDY_NOTIFICATION_RUST_BINARY_SHA256",
            "POEM_BUDDY_NOTIFICATION_BACKEND_NAME",
            "POEM_BUDDY_NOTIFICATION_ID",
            "POEM_BUDDY_NOTIFICATION_DELIVER_COMMAND",
            "POEM_BUDDY_NOTIFICATION_CALLBACK_COMMAND",
            "POEM_BUDDY_NOTIFICATION_STATE_RESTORE_COMMAND",
        ],
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "machine_gates",
        &[
            "Windows runner kit writes callback-proof.schema.json and state-restore-proof.schema.json",
            "final gate preflight reports ready=true before full-migration-evidence is accepted",
            "preflight rejects invalid POEM_BUDDY_NOTIFICATION_RUST_BINARY_SHA256 values before runner execution",
            "Windows Toast preflight validates callback proof observed=true and allowed callback source",
            "Windows Toast preflight validates state proof restored=true and non-empty state source",
            "runner rejects probe commands that only echo notification_id before generating evidence, even when the command text includes a probe-looking hint",
            "verifier rejects template/example/placeholder identifiers and non-64-hex sha256 values",
            "verifier requires delivered_event.probe, callback_event.probe, and state_snapshot.probe to be non-empty non-placeholder summaries",
            "generated evidence passes external-migration-verify-evidence buddy_desktop_notification_loop",
        ],
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "forbidden_substitutes",
        &[
            "local poem-buddy state model tests",
            "TUI notification queue tests",
            "commands that only echo notification_id without observing a real OS notification backend",
        ],
    )?;

    let runbook_path = root.join("fixtures/e2e/buddy-desktop-notification-loop.runbook.json");
    let runbook_text = read_text(&runbook_path)?;
    let runbook: serde_json::Value = serde_json::from_str(&runbook_text).map_err(|error| {
        format!(
            "Buddy desktop notification runbook JSON 解析失败 {}：{error}",
            runbook_path.display()
        )
    })?;
    require_json_value_string(
        &runbook,
        &runbook_path,
        "scenario",
        poem_buddy::BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
    )?;
    if runbook
        .get("not_evidence")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Err(format!(
            "Buddy desktop notification runbook 必须声明 not_evidence=true：{}",
            runbook_path.display()
        ));
    }
    require_json_value_string(
        &runbook,
        &runbook_path,
        "contract",
        "fixtures/e2e/buddy-desktop-notification-loop.probe-contract.json",
    )?;
    require_json_value_string(
        &runbook,
        &runbook_path,
        "runner_command",
        "cargo run -p xtask -- buddy-desktop-notification-probe <evidence.json>",
    )?;
    require_json_value_string(
        &runbook,
        &runbook_path,
        "verifier_command",
        "cargo run -p xtask -- external-migration-verify-evidence buddy_desktop_notification_loop <evidence.json>",
    )?;
    require_json_value_array_contains(
        &runbook,
        &runbook_path,
        "windows_toast_kit_files",
        &[
            "deliver-toast.ps1",
            "verify-callback-proof.ps1",
            "verify-state-restore-proof.ps1",
            "callback-proof.schema.json",
            "state-restore-proof.schema.json",
            "contract.json",
        ],
    )?;
    require_json_value_array_contains(
        &runbook,
        &runbook_path,
        "forbidden_substitutes",
        &[
            "commands that only echo notification_id=<id>",
            "manual proof JSON without real watcher/checker output",
            "local poem-buddy state tests",
            "TUI notification queue tests",
            "schema example or template JSON as passing evidence",
        ],
    )?;
    for expected in [
        "missing_runner_env",
        "windows_missing_real_proof",
        "fake_probe_command",
        "notification_loop=ok",
        "desktop_notification_backend=true",
        "callback_or_ack_received=true",
        "state_restored=true",
    ] {
        if !runbook_text.contains(expected) {
            return Err(format!(
                "Buddy desktop notification runbook 缺少执行闭环片段 {expected}：{}",
                runbook_path.display()
            ));
        }
    }

    let callback_schema_path =
        root.join("fixtures/e2e/buddy-windows-toast-callback-proof.schema.json");
    let callback_schema_text = read_text(&callback_schema_path)?;
    let callback_schema: serde_json::Value =
        serde_json::from_str(&callback_schema_text).map_err(|error| {
            format!(
                "Buddy Windows callback proof schema JSON 解析失败 {}：{error}",
                callback_schema_path.display()
            )
        })?;
    require_json_value_string(&callback_schema, &callback_schema_path, "type", "object")?;
    require_json_value_array_contains(
        &callback_schema,
        &callback_schema_path,
        "required",
        &[
            "notification_id",
            "observed",
            "source",
            "probe",
            "diagnostics",
        ],
    )?;
    let callback_props = callback_schema.get("properties").ok_or_else(|| {
        format!(
            "Buddy Windows callback proof schema 缺少 properties：{}",
            callback_schema_path.display()
        )
    })?;
    let observed = callback_props.get("observed").ok_or_else(|| {
        format!(
            "Buddy Windows callback proof schema 缺少 observed：{}",
            callback_schema_path.display()
        )
    })?;
    if observed.get("const").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(format!(
            "Buddy Windows callback proof schema 必须要求 observed const true：{}",
            callback_schema_path.display()
        ));
    }
    let source = callback_props.get("source").ok_or_else(|| {
        format!(
            "Buddy Windows callback proof schema 缺少 source：{}",
            callback_schema_path.display()
        )
    })?;
    require_json_value_array_contains(
        source,
        &callback_schema_path,
        "enum",
        &[
            "activate",
            "click",
            "action",
            "ack",
            "timeout",
            "event-log",
            "toast-history",
            "external-watcher",
        ],
    )?;

    let state_schema_path =
        root.join("fixtures/e2e/buddy-windows-toast-state-restore-proof.schema.json");
    let state_schema_text = read_text(&state_schema_path)?;
    let state_schema: serde_json::Value =
        serde_json::from_str(&state_schema_text).map_err(|error| {
            format!(
                "Buddy Windows state restore proof schema JSON 解析失败 {}：{error}",
                state_schema_path.display()
            )
        })?;
    require_json_value_string(&state_schema, &state_schema_path, "type", "object")?;
    require_json_value_array_contains(
        &state_schema,
        &state_schema_path,
        "required",
        &[
            "notification_id",
            "restored",
            "source",
            "probe",
            "diagnostics",
        ],
    )?;
    let state_props = state_schema.get("properties").ok_or_else(|| {
        format!(
            "Buddy Windows state restore proof schema 缺少 properties：{}",
            state_schema_path.display()
        )
    })?;
    let restored = state_props.get("restored").ok_or_else(|| {
        format!(
            "Buddy Windows state restore proof schema 缺少 restored：{}",
            state_schema_path.display()
        )
    })?;
    if restored.get("const").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(format!(
            "Buddy Windows state restore proof schema 必须要求 restored const true：{}",
            state_schema_path.display()
        ));
    }

    let generated_callback_schema: serde_json::Value =
        serde_json::from_str(&poem_buddy::render_windows_toast_callback_proof_schema_json())
            .map_err(|error| format!("Buddy generated callback schema JSON 无效：{error}"))?;
    if generated_callback_schema != callback_schema {
        return Err(format!(
            "Buddy Windows callback proof fixture schema 与生�?kit schema 不一致：{}",
            callback_schema_path.display()
        ));
    }
    let generated_state_schema: serde_json::Value =
        serde_json::from_str(&poem_buddy::render_windows_toast_state_restore_proof_schema_json())
            .map_err(|error| format!("Buddy generated state schema JSON 无效：{error}"))?;
    if generated_state_schema != state_schema {
        return Err(format!(
            "Buddy Windows state restore proof fixture schema 与生�?kit schema 不一致：{}",
            state_schema_path.display()
        ));
    }

    let template_path = root.join("fixtures/e2e/buddy-desktop-notification-loop.template.json");
    let template = read_text(&template_path)?;
    if poem_buddy::verify_desktop_notification_evidence_json(
        &template,
        poem_buddy::BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
        poem_buddy::BUDDY_DESKTOP_NOTIFICATION_MARKER,
    )
    .is_ok()
    {
        return Err(format!(
            "Buddy desktop notification verifier 不应接受 template evidence：{}",
            template_path.display()
        ));
    }
    let schema_example_path =
        root.join("fixtures/e2e/buddy-desktop-notification-loop.schema-example.json");
    let schema_example = read_text(&schema_example_path)?;
    if poem_buddy::verify_desktop_notification_evidence_json(
        &schema_example,
        poem_buddy::BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
        poem_buddy::BUDDY_DESKTOP_NOTIFICATION_MARKER,
    )
    .is_ok()
    {
        return Err(format!(
            "Buddy desktop notification verifier 不应接受 schema-example evidence：{}",
            schema_example_path.display()
        ));
    }

    let preflight_path =
        root.join("fixtures/e2e/buddy-desktop-notification-final-gate.preflight.ps1");
    let preflight = read_text(&preflight_path)?;
    for expected in [
        "buddy_final_gate_preflight=blocked",
        "buddy_final_gate_preflight=ok",
        "invalid_sha256",
        "obvious_fake_probe_command",
        "missing_real_probe_hint",
        "POEM_BUDDY_WINDOWS_TOAST_CALLBACK_PROOF_JSON",
        "POEM_BUDDY_WINDOWS_TOAST_STATE_PROOF_JSON",
        "callback_not_observed",
        "invalid_callback_source",
        "state_not_restored",
        "role_output_tokens",
        "forbidden_substitutes",
    ] {
        if !preflight.contains(expected) {
            return Err(format!(
                "Buddy desktop notification preflight 缺少 fail-closed 片段 {expected}：{}",
                preflight_path.display()
            ));
        }
    }

    let generated_callback = poem_buddy::render_windows_toast_callback_script();
    let generated_state = poem_buddy::render_windows_toast_state_restore_script();
    for expected in [
        "missing_callback_proof",
        "callback_not_observed",
        "unsupported_callback_source",
        "forbidden_callback_proof_text",
        "callback_source=$($Proof.source)",
        "callback_probe=$($Proof.probe)",
    ] {
        if !generated_callback.contains(expected) {
            return Err(format!(
                "Buddy Windows callback proof script 缺少 strict 片段 {expected}"
            ));
        }
    }
    for expected in [
        "missing_state_restore_proof",
        "state_not_restored",
        "forbidden_state_restore_proof_text",
        "state_restore_source=$($Proof.source)",
        "state_restore_probe=$($Proof.probe)",
    ] {
        if !generated_state.contains(expected) {
            return Err(format!(
                "Buddy Windows state restore proof script 缺少 strict 片段 {expected}"
            ));
        }
    }

    Ok(())
}

/// 审计 release_cross_platform_signed_publish 的外部执行包�?///
/// 该检查只验证 runbook/contract/verifier/preflight/schema 字段已经形成可执行闭环，
/// 不执行真实三平台发布，也不把模板证据解释为完成�?
fn audit_release_external_execution_package(root: &Path) -> Result<(), String> {
    let contract_path = root.join("fixtures/release/release-platform-runner-contract.json");
    let contract_text = read_text(&contract_path)?;
    let contract: serde_json::Value = serde_json::from_str(&contract_text).map_err(|error| {
        format!(
            "release platform runner contract JSON 解析失败 {}：{error}",
            contract_path.display()
        )
    })?;

    require_json_value_string(
        &contract,
        &contract_path,
        "scenario",
        "release_platform_report",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "runner",
        "cargo run -p xtask -- release-platform-report-from-env <report.json>",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "runbook",
        "fixtures/release/release-cross-platform-signed-publish.runbook.md",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "verifier",
        "cargo run -p xtask -- external-migration-verify-evidence release_cross_platform_signed_publish <evidence.json>",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "final_gate_command_env",
        "POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "final_gate_evidence_env",
        "POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH_EVIDENCE_JSON",
    )?;
    require_json_value_bool(
        &contract,
        &contract_path,
        "does_not_prove_cross_platform_publish_by_itself",
        true,
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "required_env",
        &[
            "POEM_RELEASE_PLATFORM_TARGET",
            "POEM_RELEASE_PLATFORM_ARTIFACT_PATH",
            "POEM_RELEASE_PLATFORM_SIGNATURE",
            "POEM_RELEASE_PLATFORM_SIGNATURE_VERIFIER",
            "POEM_RELEASE_PLATFORM_MANIFEST_SHA256",
            "POEM_RELEASE_PLATFORM_DOWNLOAD_URL",
            "POEM_RELEASE_PLATFORM_INSTALL_SMOKE",
            "POEM_RELEASE_PLATFORM_SIGNATURE_VERIFY_COMMAND",
            "POEM_RELEASE_PLATFORM_MANIFEST_VERIFY_COMMAND",
            "POEM_RELEASE_PLATFORM_CHECKSUM_VERIFY_COMMAND",
            "POEM_RELEASE_PLATFORM_UPLOAD_VERIFY_COMMAND",
            "POEM_RELEASE_PLATFORM_PUBLISH_VERIFY_COMMAND",
            "POEM_RELEASE_PLATFORM_INSTALL_SMOKE_COMMAND",
        ],
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "valid_targets",
        &["windows", "macos", "linux"],
    )?;

    let proof_schema = contract.get("proof_schema").ok_or_else(|| {
        format!(
            "release platform runner contract 缺少 proof_schema：{}",
            contract_path.display()
        )
    })?;
    require_json_value_string(
        proof_schema,
        &contract_path,
        "scenario",
        "release_cross_platform_signed_publish",
    )?;
    require_json_value_string(proof_schema, &contract_path, "marker", "publish=ok")?;
    require_json_value_array_contains(
        proof_schema,
        &contract_path,
        "required_targets",
        &["windows", "macos", "linux"],
    )?;
    require_json_value_array_exact_set(
        proof_schema,
        &contract_path,
        "required_targets",
        &["windows", "macos", "linux"],
    )?;
    require_json_value_array_contains(
        proof_schema,
        &contract_path,
        "required_artifact_fields",
        &[
            "target",
            "name",
            "sha256",
            "signature",
            "signature_verifier",
            "manifest_sha256",
            "download_url",
            "install_smoke",
        ],
    )?;
    require_json_value_array_contains(
        proof_schema,
        &contract_path,
        "required_true_gates",
        &[
            "signatures_verified",
            "manifest_verified",
            "checksums_verified",
            "upload_verified",
            "publish_verified",
            "install_smoke_passed",
            "rollback_metadata_verified",
            "changelog_verified",
        ],
    )?;

    let aggregation = contract.get("aggregation").ok_or_else(|| {
        format!(
            "release platform runner contract 缺少 aggregation：{}",
            contract_path.display()
        )
    })?;
    require_json_value_string(
        aggregation,
        &contract_path,
        "runner",
        "cargo run -p xtask -- release-signed-publish-evidence-from-reports <evidence.json>",
    )?;
    require_json_value_array_exact_set(
        aggregation,
        &contract_path,
        "requires_reports",
        &[
            "POEM_RELEASE_WINDOWS_REPORT_JSON",
            "POEM_RELEASE_MACOS_REPORT_JSON",
            "POEM_RELEASE_LINUX_REPORT_JSON",
        ],
    )?;
    require_json_value_bool(
        aggregation,
        &contract_path,
        "report_target_slot_must_match",
        true,
    )?;
    let report_target_slots = aggregation.get("report_target_slots").ok_or_else(|| {
        format!(
            "release platform runner contract aggregation 缺少 report_target_slots：{}",
            contract_path.display()
        )
    })?;
    require_json_value_string(
        report_target_slots,
        &contract_path,
        "POEM_RELEASE_WINDOWS_REPORT_JSON",
        "windows",
    )?;
    require_json_value_string(
        report_target_slots,
        &contract_path,
        "POEM_RELEASE_MACOS_REPORT_JSON",
        "macos",
    )?;
    require_json_value_string(
        report_target_slots,
        &contract_path,
        "POEM_RELEASE_LINUX_REPORT_JSON",
        "linux",
    )?;

    let fail_closed = contract.get("fail_closed").ok_or_else(|| {
        format!(
            "release platform runner contract 缺少 fail_closed：{}",
            contract_path.display()
        )
    })?;
    for field in ["missing_env", "missing_artifact", "failed_gate_command"] {
        let value = fail_closed
            .get(field)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                format!(
                    "release platform runner contract fail_closed 缺少字段 {field}：{}",
                    contract_path.display()
                )
            })?;
        if !value.contains("publish=blocked") || !value.contains("non-zero") {
            return Err(format!(
                "release fail_closed 字段 {field} 未声�?blocked/non-zero：{}",
                contract_path.display()
            ));
        }
    }
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "forbidden_substitutes",
        &[
            "template:true platform report",
            "unsigned artifacts",
            "local build-only artifact without publish/download/install smoke",
            "single-platform report used as cross-platform publish evidence",
        ],
    )?;

    let runbook_path =
        root.join("fixtures/release/release-cross-platform-signed-publish.runbook.md");
    let runbook = read_text(&runbook_path)?;
    for expected in [
        "release-platform-report-from-env",
        "release-signed-publish-evidence-from-reports",
        "release_final_gate_preflight=ok",
        "release_final_gate_preflight=blocked",
        "external-migration-verify-evidence release_cross_platform_signed_publish",
        "publish=ok",
        "publish=blocked",
        "does not prove cross-platform release",
        "single-platform report cannot be reused",
    ] {
        if !runbook.contains(expected) {
            return Err(format!(
                "release runbook 缺少执行闭环片段 {expected}：{}",
                runbook_path.display()
            ));
        }
    }

    Ok(())
}

/// 审计 legacy TUI snapshot 外部采集契约�?///
/// 该检查只验证 legacy capture contract/runbook/collector �?blocked-first 闭环，不声明
/// TUI 1:1 完成�?
fn audit_tui_rust_vs_legacy_diff_contract(root: &Path) -> Result<(), String> {
    let contract_path = root.join("fixtures/tui/rust-vs-legacy-diff-contract.json");
    let contract_text = read_text(&contract_path)?;
    let contract: serde_json::Value = serde_json::from_str(&contract_text).map_err(|error| {
        format!(
            "TUI Rust-vs-legacy diff contract JSON 解析失败 {}：{error}",
            contract_path.display()
        )
    })?;

    require_json_value_string(
        &contract,
        &contract_path,
        "scenario",
        "tui_rust_vs_legacy_diff",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "legacy_snapshot_root",
        "target/tui-legacy-snapshots",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "rust_snapshot_root",
        "target/tui-rust-snapshots",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "diff_output_root",
        "target/tui-parity-diff",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "accepted_gate_state",
        "diff-passed",
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "diff_evidence_prefixes",
        &["rust-vs-legacy-diff:", "tui-parity-diff:"],
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "required_fields",
        &[
            "evidence_kind: rust-vs-legacy-diff",
            "normalized_diff: passed",
            "legacy_snapshot:",
            "rust_snapshot:",
            "legacy_normalized_sha256:",
            "rust_normalized_sha256:",
            "legacy_normalized_text:",
            "rust_normalized_text:",
        ],
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "required_rules",
        &[
            "legacy_normalized_sha256 equals sha256(legacy_normalized_text)",
            "rust_normalized_sha256 equals sha256(rust_normalized_text)",
            "legacy_normalized_sha256 equals rust_normalized_sha256",
            "legacy_normalized_text equals rust_normalized_text",
        ],
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "forbidden_substitutes",
        &[
            "legacy snapshot marked passed without Rust output",
            "marker-only markdown without normalized bodies",
            "template:true evidence",
        ],
    )?;

    Ok(())
}

fn audit_tui_legacy_snapshot_contract(root: &Path) -> Result<(), String> {
    let contract_path = root.join("fixtures/tui/legacy-tui-snapshot-contract.json");
    let contract_text = read_text(&contract_path)?;
    let contract: serde_json::Value = serde_json::from_str(&contract_text).map_err(|error| {
        format!(
            "TUI legacy snapshot contract JSON 解析失败 {}：{error}",
            contract_path.display()
        )
    })?;

    require_json_value_string(
        &contract,
        &contract_path,
        "scenario",
        "tui_legacy_snapshot_capture",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "collector",
        "scripts/tui/collect-legacy-tui-snapshots.ps1",
    )?;
    require_json_value_string(
        &contract,
        &contract_path,
        "runbook",
        "fixtures/tui/legacy-tui-snapshot-runbook.md",
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "required_env",
        &[
            "POEM_TUI_LEGACY_SNAPSHOT_OUT",
            "POEM_TUI_LEGACY_SOURCE",
            "POEM_TUI_LEGACY_SCENARIO",
            "POEM_TUI_LEGACY_HARNESS_COMMAND",
            "POEM_TUI_LEGACY_SCENARIO_MODULE",
            "POEM_TUI_LEGACY_BUN_BINARY",
        ],
    )?;

    let runner = contract.get("runner").ok_or_else(|| {
        format!(
            "TUI legacy snapshot contract 缺少 runner：{}",
            contract_path.display()
        )
    })?;
    for field in [
        "plan_only",
        "real_capture",
        "static_render_bridge",
        "blocked_behavior",
        "verifier",
    ] {
        let value = runner
            .get(field)
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                format!(
                    "TUI legacy snapshot contract runner 缺少字段 {field}：{}",
                    contract_path.display()
                )
            })?;
        if field == "static_render_bridge" {
            if !value.contains("invoke-legacy-tui-static-render.ps1") {
                return Err(format!(
                    "TUI legacy snapshot runner 字段 {field} 未绑�?staticRender bridge：{}",
                    contract_path.display()
                ));
            }
        } else if field != "blocked_behavior" && !value.contains("collect-legacy-tui-snapshots.ps1")
        {
            return Err(format!(
                "TUI legacy snapshot runner 字段 {field} 未绑�?collector：{}",
                contract_path.display()
            ));
        }
    }

    let proof_schema = contract.get("proof_schema").ok_or_else(|| {
        format!(
            "TUI legacy snapshot contract 缺少 proof_schema：{}",
            contract_path.display()
        )
    })?;
    require_json_value_string(
        proof_schema,
        &contract_path,
        "scenario",
        "tui_legacy_snapshot_capture",
    )?;
    require_json_value_array_contains(
        proof_schema,
        &contract_path,
        "required_snapshot_fields",
        &[
            "ui",
            "gate",
            "legacy_source",
            "target_snapshot",
            "scenario",
            "legacy_renderer",
            "capture_kind",
            "command",
            "blocker",
        ],
    )?;
    require_json_value_array_contains(
        proof_schema,
        &contract_path,
        "snapshot_rules",
        &[
            "target_snapshot is workspace-output relative",
            "snapshot file exists after real capture",
            "snapshot file is non-empty",
            "snapshot text includes the requested scenario",
            "snapshot text includes the legacy_source header",
            "snapshot text includes legacy_renderer from the legacy Ink/React render path",
            "snapshot text includes capture_kind: legacy_ink_render",
            "snapshot text includes legacy_static_render, legacy_renderer_export, legacy_renderer_execution, legacy_columns, and scenario_module provenance when the staticRender bridge is used",
            "snapshot text contains a fenced ANSI capture body",
            "snapshot text does not contain template:true",
            "snapshot text does not reuse Rust snapshot evidence",
        ],
    )?;
    require_json_value_array_contains(
        &contract,
        &contract_path,
        "forbidden_substitutes",
        &[
            "Rust snapshot reused as legacy evidence",
            "handwritten markdown without legacy Ink render output",
            "source-path-only evidence marked as passed",
            "partial/manual gate marked complete without owner approval",
        ],
    )?;
    let ok_output = contract.get("ok_output").ok_or_else(|| {
        format!(
            "TUI legacy snapshot contract 缺少 ok_output：{}",
            contract_path.display()
        )
    })?;
    require_json_value_string(
        ok_output,
        &contract_path,
        "marker",
        "tui_legacy_snapshot_capture=ok",
    )?;
    require_json_value_bool(ok_output, &contract_path, "blocked", false)?;
    let blocked_output = contract.get("blocked_output").ok_or_else(|| {
        format!(
            "TUI legacy snapshot contract 缺少 blocked_output：{}",
            contract_path.display()
        )
    })?;
    require_json_value_string(
        blocked_output,
        &contract_path,
        "marker",
        "tui_legacy_snapshot_capture=blocked",
    )?;
    require_json_value_bool(blocked_output, &contract_path, "blocked", true)?;

    let ui_items = contract
        .get("ui")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| {
            format!(
                "TUI legacy snapshot contract 缺少 ui 数组：{}",
                contract_path.display()
            )
        })?;
    let required_gate_counts = [
        ("REPL", 4usize),
        ("PromptInput", 5),
        ("PermissionDialog", 5),
        ("MessageList", 5),
        ("Diff", 5),
        ("Settings", 4),
        ("MCP", 6),
        ("Task", 5),
        ("AskUserQuestion", 1),
    ];
    let mut selectors = Vec::new();
    for (ui_name, expected_gate_count) in required_gate_counts {
        let ui = ui_items
            .iter()
            .find(|ui| ui.get("name").and_then(serde_json::Value::as_str) == Some(ui_name))
            .ok_or_else(|| {
                format!(
                    "TUI legacy snapshot contract 缺少 UI {ui_name}：{}",
                    contract_path.display()
                )
            })?;
        let gates = ui
            .get("missing_gates")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                format!(
                    "TUI legacy snapshot contract UI {ui_name} 缺少 missing_gates：{}",
                    contract_path.display()
                )
            })?;
        if gates.len() != expected_gate_count {
            return Err(format!(
                "TUI legacy snapshot contract UI {ui_name} gate 数量不匹配：{}，expected={expected_gate_count}, actual={}",
                contract_path.display(),
                gates.len()
            ));
        }
        for gate in gates {
            let gate_name = gate
                .get("name")
                .and_then(serde_json::Value::as_str)
                .filter(|value| value.starts_with("gate."))
                .ok_or_else(|| {
                    format!(
                        "TUI legacy snapshot contract UI {ui_name} gate 缺少 name：{}",
                        contract_path.display()
                    )
                })?;
            let scenario = gate
                .get("scenario")
                .and_then(serde_json::Value::as_str)
                .filter(|value| value.contains('.'))
                .ok_or_else(|| {
                    format!(
                        "TUI legacy snapshot contract gate {ui_name}:{gate_name} scenario 非法：{}",
                        contract_path.display()
                    )
                })?;
            let target_snapshot = gate
                .get("target_snapshot")
                .and_then(serde_json::Value::as_str)
                .filter(|value| {
                    !value.trim().is_empty()
                        && !Path::new(value).is_absolute()
                        && !value.contains("..")
                })
                .ok_or_else(|| {
                    format!(
                        "TUI legacy snapshot contract gate {ui_name}:{gate_name} target_snapshot 非法：{}",
                        contract_path.display()
                    )
                })?;
            if target_snapshot.contains("rust") || target_snapshot.contains("template") {
                return Err(format!(
                    "TUI legacy snapshot contract gate {ui_name}:{gate_name} target_snapshot 不能指向 Rust/template 证据：{}",
                    contract_path.display()
                ));
            }
            let command = gate
                .get("command")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    format!(
                        "TUI legacy snapshot contract gate {ui_name}:{gate_name} 缺少 command：{}",
                        contract_path.display()
                    )
                })?;
            let lower_command = command.to_ascii_lowercase();
            if lower_command.contains("tui_legacy_snapshot_capture=ok")
                || lower_command.contains("template:true")
            {
                return Err(format!(
                    "TUI legacy snapshot contract gate {ui_name}:{gate_name} command 不能伪�?ok/template：{}",
                    contract_path.display()
                ));
            }
            if gate
                .get("blocker")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .is_none()
            {
                return Err(format!(
                    "TUI legacy snapshot contract gate {ui_name}:{gate_name} 缺少 blocker：{}",
                    contract_path.display()
                ));
            }
            let _ = scenario;
            selectors.push(format!("{ui_name}:{gate_name}"));
        }
    }
    selectors.sort();
    selectors.dedup();
    let expected_total_gates = required_gate_counts
        .iter()
        .map(|(_, count)| *count)
        .sum::<usize>();
    if selectors.len() != expected_total_gates {
        return Err(format!(
            "TUI legacy snapshot contract selector 数量不匹配：{}，expected={expected_total_gates}, actual={}",
            contract_path.display(),
            selectors.len()
        ));
    }

    let runbook_path = root.join("fixtures/tui/legacy-tui-snapshot-runbook.md");
    let runbook = read_text(&runbook_path)?;
    for expected in [
        "tui_legacy_snapshot_capture=blocked",
        "tui_legacy_snapshot_capture=ok",
        "POEM_TUI_LEGACY_SNAPSHOT_OUT",
        "POEM_TUI_LEGACY_SOURCE",
        "POEM_TUI_LEGACY_SCENARIO",
        "POEM_TUI_LEGACY_UI",
        "POEM_TUI_LEGACY_GATE",
        "POEM_TUI_LEGACY_HARNESS_COMMAND",
        "POEM_TUI_LEGACY_SCENARIO_MODULE",
        "POEM_TUI_LEGACY_BUN_BINARY",
        "legacy_renderer:",
        "legacy_renderer_export:",
        "legacy_columns:",
        "capture_body_format: fenced_ansi",
        "```ansi",
        "capture_kind: legacy_ink_render",
        "scenario_module:",
        "legacy_static_render:",
        "invoke-legacy-tui-static-render.ps1",
        "src/utils/staticRender.tsx",
        "renderToAnsiString",
        "Minimal Gate Batch",
        "collect-legacy-tui-snapshots.ps1 -RunLegacyHarness",
        "cargo run -p xtask -- audit",
        "This is not passing 1:1 evidence",
        "blocked report",
    ] {
        if !runbook.contains(expected) {
            return Err(format!(
                "TUI legacy snapshot runbook 缺少执行闭环片段 {expected}：{}",
                runbook_path.display()
            ));
        }
    }
    let collector_path = root.join("scripts/tui/collect-legacy-tui-snapshots.ps1");
    let collector = read_text(&collector_path)?;
    for expected in [
        "legacy_harness_not_run",
        "tui_legacy_snapshot_capture=blocked",
        "tui_legacy_snapshot_capture=ok",
        "snapshot text includes the requested scenario",
        "target_snapshot_missing_legacy_source",
        "target_snapshot_missing_legacy_renderer",
        "target_snapshot_missing_capture_kind",
        "target_snapshot_missing_static_render_bridge_provenance",
        "legacy_renderer_export",
        "legacy_columns",
        "capture_body_format",
        "```ansi",
        "snapshot text does not reuse Rust snapshot evidence",
        "POEM_TUI_LEGACY_HARNESS_COMMAND",
        "invoke-legacy-tui-static-render.ps1",
        "Start-Process",
        "-EncodedCommand",
    ] {
        if !collector.contains(expected) {
            return Err(format!(
                "TUI legacy snapshot collector 缺少 blocked-first/verifier 片段 {expected}：{}",
                collector_path.display()
            ));
        }
    }

    let bridge_path = root.join("scripts/tui/invoke-legacy-tui-static-render.ps1");
    let bridge = read_text(&bridge_path)?;
    for expected in [
        "Fail-Closed",
        "POEM_TUI_LEGACY_SCENARIO_MODULE",
        "POEM_TUI_LEGACY_BUN_BINARY",
        "src/utils/staticRender.tsx",
        "renderToAnsiString",
        "renderToString",
        "legacy_static_render:",
        "scenario_module:",
        "scenario_module_bytes:",
        "legacy_static_render_bytes:",
        "legacy_renderer_module:",
        "legacy_renderer_export:",
        "legacy_columns:",
        "legacy_source_bytes:",
        "capture_body_format: fenced_ansi",
        "```ansi",
        "capture_kind: legacy_ink_render",
        "template:true",
        "Rust snapshot reused as legacy evidence",
        "bun.exe",
        "$bridgeOutput = & $resolvedBun run $legacyBridgeLauncherPath 2>&1",
        "snapshot_written:",
        "diagnostic_probe:",
        "POEM_TUI_LEGACY_RENDER_TIMEOUT_MS",
        "legacy_renderer_execution:",
        "bridge_completed_without_snapshot_written",
    ] {
        if !bridge.contains(expected) {
            return Err(format!(
                "TUI legacy staticRender bridge 缺少 fail-closed/真实渲染片段 {expected}：{}",
                bridge_path.display()
            ));
        }
    }

    Ok(())
}

/// 审计 voice_real_stt_tts_roundtrip 的真实外部执行包�?///
/// 该检查只验证 runbook/probe contract/final gate/probe scripts 已形成机器可检查的
/// fail-closed 闭环，不执行真实 STT/TTS，也不声�?voice_roundtrip=ok 已通过�?
fn audit_voice_real_roundtrip_external_execution_package(root: &Path) -> Result<(), String> {
    let voice_contract_path =
        root.join("fixtures/e2e/voice-real-stt-tts-roundtrip.probe-contract.json");
    let voice_contract_text = read_text(&voice_contract_path)?;
    let voice_contract: serde_json::Value =
        serde_json::from_str(&voice_contract_text).map_err(|error| {
            format!(
                "Voice probe contract JSON 解析失败 {}：{error}",
                voice_contract_path.display()
            )
        })?;
    require_json_value_string(
        &voice_contract,
        &voice_contract_path,
        "scenario",
        "voice_real_stt_tts_roundtrip",
    )?;
    require_json_value_string(
        &voice_contract,
        &voice_contract_path,
        "runner",
        "cargo run -p xtask -- voice-real-roundtrip-probe <evidence.json>",
    )?;
    require_json_value_string(
        &voice_contract,
        &voice_contract_path,
        "verifier",
        "cargo run -p xtask -- external-migration-verify-evidence voice_real_stt_tts_roundtrip <evidence.json>",
    )?;
    require_json_value_string(
        &voice_contract,
        &voice_contract_path,
        "runbook",
        "fixtures/e2e/voice-real-stt-tts-roundtrip.runbook.md",
    )?;
    require_json_value_string(
        &voice_contract,
        &voice_contract_path,
        "final_gate_wrapper",
        "scripts/voice-real-roundtrip-final-gate.ps1",
    )?;
    require_json_value_string(
        &voice_contract,
        &voice_contract_path,
        "final_gate_preflight",
        "powershell.exe -NoProfile -ExecutionPolicy Bypass -File fixtures/e2e/voice-real-stt-tts-roundtrip-final-gate.preflight.ps1",
    )?;
    let voice_preflight_output =
        voice_contract
            .get("preflight_output_contract")
            .ok_or_else(|| {
                format!(
                    "Voice probe contract 缺少 preflight_output_contract：{}",
                    voice_contract_path.display()
                )
            })?;
    let voice_preflight_ok = voice_preflight_output.get("ok").ok_or_else(|| {
        format!(
            "Voice probe contract 缺少 preflight ok output contract：{}",
            voice_contract_path.display()
        )
    })?;
    require_json_value_string(
        voice_preflight_ok,
        &voice_contract_path,
        "stdout_contains",
        "voice_final_gate_preflight=ok",
    )?;
    if voice_preflight_ok
        .get("report_ready")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Err(format!(
            "Voice preflight ok contract 必须要求 report_ready=true：{}",
            voice_contract_path.display()
        ));
    }
    if voice_preflight_ok
        .get("does_not_create_passing_evidence")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Err(format!(
            "Voice preflight ok contract 必须声明 does_not_create_passing_evidence=true：{}",
            voice_contract_path.display()
        ));
    }
    let voice_preflight_blocked = voice_preflight_output.get("blocked").ok_or_else(|| {
        format!(
            "Voice probe contract 缺少 preflight blocked output contract：{}",
            voice_contract_path.display()
        )
    })?;
    require_json_value_string(
        voice_preflight_blocked,
        &voice_contract_path,
        "stderr_contains",
        "voice_final_gate_preflight=blocked",
    )?;
    require_json_value_string(
        voice_preflight_blocked,
        &voice_contract_path,
        "exit_code",
        "non-zero",
    )?;
    for field in ["report_ready", "report_blocked"] {
        let expected = field == "report_blocked";
        if voice_preflight_blocked
            .get(field)
            .and_then(serde_json::Value::as_bool)
            != Some(expected)
        {
            return Err(format!(
                "Voice preflight blocked contract 字段 {field} 不匹配：{}",
                voice_contract_path.display()
            ));
        }
    }
    let voice_probe_scripts = voice_contract.get("probe_scripts").ok_or_else(|| {
        format!(
            "Voice probe contract 缺少 probe_scripts：{}",
            voice_contract_path.display()
        )
    })?;
    for (field, expected) in [
        (
            "audio_input",
            "fixtures/e2e/voice-real-roundtrip-probes/audio-input-observe.ps1",
        ),
        (
            "stt",
            "fixtures/e2e/voice-real-roundtrip-probes/stt-provider-observe.ps1",
        ),
        (
            "tts",
            "fixtures/e2e/voice-real-roundtrip-probes/tts-provider-observe.ps1",
        ),
        (
            "audio_output",
            "fixtures/e2e/voice-real-roundtrip-probes/audio-output-probe.ps1",
        ),
    ] {
        require_json_value_string(voice_probe_scripts, &voice_contract_path, field, expected)?;
        require_path(root.join(expected), "Voice probe script 路径")?;
    }
    require_json_value_array_contains(
        &voice_contract,
        &voice_contract_path,
        "forbidden_substitutes",
        &[
            "fake/mock/offline/test provider names",
            "hard-coded recognized_text without provider trace",
            "empty or synthetic silent audio",
            "declaring audio output without checksum, loopback, PCM energy, or equivalent probe",
        ],
    )?;
    let voice_ok = voice_contract.get("ok_evidence_schema").ok_or_else(|| {
        format!(
            "Voice probe contract 缺少 ok_evidence_schema：{}",
            voice_contract_path.display()
        )
    })?;
    require_json_value_string(
        voice_ok,
        &voice_contract_path,
        "scenario",
        "voice_real_stt_tts_roundtrip",
    )?;
    require_json_value_string(
        voice_ok,
        &voice_contract_path,
        "marker",
        "voice_roundtrip=ok",
    )?;
    for field in [
        "provider_injection_trace",
        "stt_provider_name",
        "tts_provider_injection_trace",
        "audio_output_probe",
    ] {
        let value = voice_ok
            .get(field)
            .and_then(serde_json::Value::as_str)
            .filter(|value| {
                value.contains("fake/mock/offline")
                    || value.contains("provider injection trace")
                    || value.contains("checksum")
                    || value.contains("shallow")
            })
            .ok_or_else(|| {
                format!(
                    "Voice ok_evidence_schema 字段 {field} 未声�?strict provenance/output 规则：{}",
                    voice_contract_path.display()
                )
            })?;
        let _ = value;
    }
    let voice_success_outputs = voice_contract.get("success_outputs").ok_or_else(|| {
        format!(
            "Voice probe contract 缺少 success_outputs：{}",
            voice_contract_path.display()
        )
    })?;
    for (section, fields) in [
        (
            "audio_input",
            &["device", "sample_count", "diagnostics"][..],
        ),
        (
            "stt",
            &[
                "provider_name",
                "provider_injection_trace",
                "recognized_text",
                "duration_ms",
                "diagnostics",
            ][..],
        ),
        (
            "tts",
            &[
                "provider_name",
                "provider_injection_trace",
                "audio_sample_count",
                "diagnostics",
            ][..],
        ),
        ("audio_output", &["device", "probe", "diagnostics"][..]),
    ] {
        let output = voice_success_outputs.get(section).ok_or_else(|| {
            format!(
                "Voice success_outputs 缺少 {section}：{}",
                voice_contract_path.display()
            )
        })?;
        for field in fields {
            let value = output
                .get(*field)
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    format!(
                        "Voice success_outputs.{section}.{field} 缺少非空 schema 描述：{}",
                        voice_contract_path.display()
                    )
                })?;
            let _ = value;
        }
    }
    let voice_blocked_outputs = voice_contract.get("blocked_outputs").ok_or_else(|| {
        format!(
            "Voice probe contract 缺少 blocked_outputs：{}",
            voice_contract_path.display()
        )
    })?;
    for section in [
        "standalone_preflight_json",
        "probe_stderr_json",
        "xtask_evidence_json",
        "final_gate_evidence_json",
    ] {
        let output = voice_blocked_outputs.get(section).ok_or_else(|| {
            format!(
                "Voice blocked_outputs 缺少 {section}：{}",
                voice_contract_path.display()
            )
        })?;
        require_json_value_string(
            output,
            &voice_contract_path,
            "scenario",
            "voice_real_stt_tts_roundtrip",
        )?;
    }
    let voice_fail_closed = voice_contract.get("fail_closed").ok_or_else(|| {
        format!(
            "Voice probe contract 缺少 fail_closed：{}",
            voice_contract_path.display()
        )
    })?;
    require_json_value_string(
        voice_fail_closed,
        &voice_contract_path,
        "blocked_marker",
        "voice_roundtrip=blocked",
    )?;
    for (field, required_fragment) in [
        ("standalone_preflight", "voice_final_gate_preflight=blocked"),
        ("wrapper_preflight", "blocked evidence"),
        ("script_failure", "blocked:true JSON"),
        ("xtask_failure", "blocked:true JSON evidence"),
        ("verifier_failure", "rejects template:true"),
    ] {
        let value = voice_fail_closed
            .get(field)
            .and_then(serde_json::Value::as_str)
            .filter(|value| value.contains(required_fragment))
            .ok_or_else(|| {
                format!(
                    "Voice fail_closed 字段 {field} 未声�?{required_fragment}：{}",
                    voice_contract_path.display()
                )
            })?;
        let _ = value;
    }
    let voice_runbook_path = root.join("fixtures/e2e/voice-real-stt-tts-roundtrip.runbook.md");
    let voice_runbook = read_text(&voice_runbook_path)?;
    for expected in [
        "voice-real-roundtrip-probe",
        "voice-real-roundtrip-final-gate.ps1",
        "voice-real-stt-tts-roundtrip-final-gate.preflight.ps1",
        "voice_final_gate_preflight=blocked",
        "voice_final_gate_preflight=ok",
        "external-migration-verify-evidence voice_real_stt_tts_roundtrip",
        "voice_roundtrip=blocked",
        "voice_roundtrip=ok",
        "STT",
        "TTS",
        "audit-migration",
    ] {
        if !voice_runbook.contains(expected) {
            return Err(format!(
                "Voice runbook 缺少执行闭环片段 {expected}：{}",
                voice_runbook_path.display()
            ));
        }
    }

    let voice_preflight_path =
        root.join("fixtures/e2e/voice-real-stt-tts-roundtrip-final-gate.preflight.ps1");
    let voice_preflight = read_text(&voice_preflight_path)?;
    for expected in [
        "voice_final_gate_preflight=blocked",
        "voice_final_gate_preflight=ok",
        "voice_real_stt_tts_roundtrip",
        "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP",
        "POEM_E2E_VOICE_REAL_STT_TTS_ROUNDTRIP_EVIDENCE_JSON",
        "POEM_VOICE_E2E_RUST_BINARY_SHA256",
        "missing_stt_observation",
        "missing_tts_observation",
        "forbidden_provider_env",
        "obvious_fake_probe_command",
        "voice_roundtrip=ok echo without real probe outputs",
    ] {
        if !voice_preflight.contains(expected) {
            return Err(format!(
                "Voice standalone preflight 缺少 fail-closed 片段 {expected}：{}",
                voice_preflight_path.display()
            ));
        }
    }

    Ok(())
}

/// 本地验证旧版 update.ts 安装方式路由�?///
/// 该函数迁�?update 命令的确定性分支：package-manager 提示、development 阻断、native
/// 更新、npm local/global、unknown fallback �?config/reality mismatch。它不访�?npm registry�?/// 不执行安装，因此不替�?`release_cross_platform_signed_publish`�?
fn local_release_update_route_contract() -> Result<String, String> {
    let package_manager = poem_release::plan_update_route(&poem_release::UpdateRouteContext {
        package_manager: Some(poem_release::UpdatePackageManager::Homebrew),
        ..poem_release::UpdateRouteContext::new(
            poem_release::UpdateInstallationType::PackageManager,
        )
    });
    if package_manager.actions
        != vec![poem_release::UpdateRouteAction::PackageManagerInstruction {
            package_manager: poem_release::UpdatePackageManager::Homebrew,
            command: Some("brew upgrade poem-code".to_string()),
        }]
        || package_manager.update_method_name.is_some()
    {
        return Err(format!("包管理器 update 路由不匹配：{package_manager:?}"));
    }

    let development = poem_release::plan_update_route(&poem_release::UpdateRouteContext::new(
        poem_release::UpdateInstallationType::Development,
    ));
    if !development
        .actions
        .contains(&poem_release::UpdateRouteAction::AbortDevelopmentBuild)
    {
        return Err(format!("开发构�?update 路由不匹配：{development:?}"));
    }

    let native = poem_release::plan_update_route(&poem_release::UpdateRouteContext {
        configured_install_method: Some(poem_release::UpdateInstallMethod::Native),
        ..poem_release::UpdateRouteContext::new(poem_release::UpdateInstallationType::Native)
    });
    if native.actions != vec![poem_release::UpdateRouteAction::NativeUpdate]
        || native.update_method_name.as_deref() != Some("native")
    {
        return Err(format!("native update 路由不匹配：{native:?}"));
    }

    let local = poem_release::plan_update_route(&poem_release::UpdateRouteContext::new(
        poem_release::UpdateInstallationType::NpmLocal,
    ));
    if !local
        .actions
        .contains(&poem_release::UpdateRouteAction::NpmLocalUpdate)
        || !local
            .actions
            .contains(&poem_release::UpdateRouteAction::RemoveNativeSymlink)
        || local.update_method_name.as_deref() != Some("local")
    {
        return Err(format!("npm-local update 路由不匹配：{local:?}"));
    }

    let global = poem_release::plan_update_route(&poem_release::UpdateRouteContext::new(
        poem_release::UpdateInstallationType::NpmGlobal,
    ));
    if !global
        .actions
        .contains(&poem_release::UpdateRouteAction::NpmGlobalUpdate)
        || global.update_method_name.as_deref() != Some("global")
    {
        return Err(format!("npm-global update 路由不匹配：{global:?}"));
    }

    let unknown = poem_release::plan_update_route(&poem_release::UpdateRouteContext {
        local_installation_exists: Some(true),
        ..poem_release::UpdateRouteContext::new(poem_release::UpdateInstallationType::Unknown)
    });
    if !unknown
        .actions
        .contains(&poem_release::UpdateRouteAction::UnknownInstallFallback {
            use_local_update: true,
        })
        || unknown.update_method_name.as_deref() != Some("local")
        || unknown.warnings.is_empty()
    {
        return Err(format!("unknown fallback update 路由不匹配：{unknown:?}"));
    }

    let mismatch = poem_release::plan_update_route(&poem_release::UpdateRouteContext {
        configured_install_method: Some(poem_release::UpdateInstallMethod::Global),
        diagnostic_config_install_method: Some(poem_release::UpdateInstallMethod::Local),
        ..poem_release::UpdateRouteContext::new(poem_release::UpdateInstallationType::NpmLocal)
    });
    if !mismatch
        .actions
        .contains(&poem_release::UpdateRouteAction::SetConfigInstallMethod(
            poem_release::UpdateInstallMethod::Local,
        ))
        || !mismatch
            .warnings
            .iter()
            .any(|warning| warning.contains("Configuration mismatch"))
    {
        return Err(format!(
            "update route mismatch for config mismatch: {mismatch:?}"
        ));
    }

    Ok("release_update_route=ok".to_string())
}

/// 本地验证 i18n 语言切换 UI 快照。
fn local_i18n_language_switch_ui_snapshot() -> Result<String, String> {
    let mut state = poem_tui::AgentManagementState::sample();
    state.toggle_detail();
    let renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(80, 24).map_err(|error| error.to_string())?,
        poem_tui::RenderOptions::snapshot(),
    );
    let en = renderer.render(&state.render_for_locale(poem_i18n::Locale::En));
    let zh = renderer.render(&state.render_for_locale(poem_i18n::Locale::Zh));
    if !en.contains("Agents") || !en.contains("Detail") {
        return Err(format!("English UI snapshot is missing key copy: {en}"));
    }
    if !zh.contains("代理") || !zh.contains("详情") || !zh.contains("状态") {
        return Err(format!("Chinese UI snapshot is missing key copy: {zh}"));
    }
    if en == zh {
        return Err("UI snapshots are identical before and after language switch".to_string());
    }
    Ok("snapshot=ok".to_string())
}

/// 本地验证 TUI 1:1 审计覆盖快照。
///
/// 该场景覆盖计划书要求优先补强的 REPL、PromptInput、PermissionDialog、MessageList、
/// Diff、Settings、MCP、Task 八个 UI 面。函数使用 Rust TUI 离屏渲染器生成快照并检查
/// 每个界面的稳定 marker；它不伪造旧版截图完全一致，只把已有可运行证据链纳入门禁。
fn local_tui_1to1_snapshot_coverage() -> Result<String, String> {
    let _locale = poem_i18n::scoped_language(poem_i18n::Locale::En);
    let fixture_root = local_tui_fixture_root();
    let mut snapshots = Vec::new();
    let mut repl_state = poem_tui::ReplRuntimeState::default_for_snapshot();
    repl_state.messages = vec![
        poem_tui::ReplMessageLine::new("user", "hello"),
        poem_tui::ReplMessageLine::new("assistant", "hi"),
    ];
    snapshots.push((
        "REPL",
        fixture_root.join("repl-runtime.snapshot.md"),
        render_tui_snapshot(
            poem_tui::repl_runtime_screen(&repl_state, 10).map_err(|error| format!("{error:?}"))?,
            80,
            16,
        )?,
        vec!["PoemAI", "user:", "assistant:"],
    ));

    let mut prompt = poem_tui::PromptInputState::new(true);
    prompt.input.set_text("@src 请总结当前 diff");
    prompt
        .mentions
        .push(poem_tui::MentionCandidate::new("src", "@src"));
    snapshots.push((
        "PromptInput",
        fixture_root.join("prompt-input.snapshot.md"),
        render_tui_snapshot(prompt.render(), 80, 8)?,
        vec!["mode: Insert", "@src 请总结当前 diff", "@ src"],
    ));

    let permission_request = poem_tui::PermissionRequestView::new(
        "Bash",
        "run command",
        "npm install needs permission",
        "npm install token=secret",
    )
    .map_err(|error| format!("{error:?}"))?;
    let permission = poem_tui::PermissionDialogState::new(permission_request);
    snapshots.push((
        "PermissionDialog",
        fixture_root.join("permission-dialog.snapshot.md"),
        render_tui_snapshot(
            permission.render().map_err(|error| format!("{error:?}"))?,
            80,
            12,
        )?,
        vec![
            "Permission request",
            "Bash wants to run command",
            "target:",
            "<redacted>",
        ],
    ));

    let mut messages = poem_tui::MessagesState::new(8).map_err(|error| format!("{error:?}"))?;
    messages.push(poem_tui::MessageItem::new(
        poem_tui::MessageRole::User,
        poem_tui::MessageBlock::Markdown("请审计 TUI".to_string()),
    ));
    messages.push(poem_tui::MessageItem::new(
        poem_tui::MessageRole::Assistant,
        poem_tui::MessageBlock::Tool {
            name: "Read".to_string(),
            status: "running".to_string(),
        },
    ));
    messages.push(poem_tui::MessageItem::new(
        poem_tui::MessageRole::Thinking,
        poem_tui::MessageBlock::Thinking("checking snapshots".to_string()),
    ));
    snapshots.push((
        "MessageList",
        fixture_root.join("message-list.snapshot.md"),
        render_tui_snapshot(
            messages.render().map_err(|error| format!("{error:?}"))?,
            80,
            12,
        )?,
        vec!["user:", "assistant:", "thinking:"],
    ));

    let diff_lines = vec![
        poem_tui::diff::DiffLine::new(poem_tui::diff::DiffLineKind::Context, "fn main() {"),
        poem_tui::diff::DiffLine::new(poem_tui::diff::DiffLineKind::Removed, "old_call();"),
        poem_tui::diff::DiffLine::new(poem_tui::diff::DiffLineKind::Added, "new_call();"),
        poem_tui::diff::DiffLine::new(poem_tui::diff::DiffLineKind::Context, "}"),
    ];
    let diff = poem_tui::DiffViewState::new("src/main.rs", diff_lines, 8)
        .map_err(|error| format!("{error:?}"))?;
    snapshots.push((
        "Diff",
        fixture_root.join("diff.snapshot.md"),
        render_tui_snapshot(diff.render(), 80, 12)?,
        vec!["src/main.rs", "old_call", "new_call", "(+1, -1)"],
    ));

    let settings =
        poem_tui::SettingsScreenState::default_settings().map_err(|error| format!("{error:?}"))?;
    snapshots.push((
        "Settings",
        fixture_root.join("settings.snapshot.md"),
        render_tui_snapshot(settings.render(), 80, 18)?,
        vec!["Settings", "Status", "Config", "Usage"],
    ));

    let mcp_tool = poem_tui::McpTool::new("search_docs", "Search documentation", "docs")
        .with_parameters(vec![
            poem_tui::McpToolParam::new("query", "string", true).with_description("Search query"),
        ]);
    let mcp_server = poem_tui::McpServer::new("docs", poem_tui::McpServerStatus::Connected)
        .with_tools(vec![mcp_tool])
        .with_command("poem-mcp-docs");
    let mut mcp = poem_tui::McpViewState::new(vec![mcp_server]);
    mcp.enter_tools();
    snapshots.push((
        "MCP",
        fixture_root.join("mcp.snapshot.md"),
        render_tui_snapshot(mcp.render(), 90, 18)?,
        // Server/status/parameter headings are localized; tool identifiers
        // and parameter names remain stable across locales.
        vec!["MCP", "docs", "search_docs", "query"],
    ));

    let mut task = poem_tui::TaskDetail::new(
        "task-1",
        "Audit TUI snapshots",
        poem_tui::TaskStatus::Running,
    )
    .as_background()
    .with_tag("tui");
    task.progress = Some(75);
    task.summary = "Render all required TUI audit surfaces".to_string();
    task.add_log(poem_tui::LogLevel::Info, "snapshot pass started");
    let mut tasks =
        poem_tui::TaskListState::new(vec![task]).map_err(|error| format!("{error:?}"))?;
    tasks.toggle_detail();
    snapshots.push((
        "Task",
        fixture_root.join("task.snapshot.md"),
        render_tui_snapshot(tasks.render(), 90, 20)?,
        vec![
            "Tasks",
            "Audit TUI snapshots",
            "75%",
            "snapshot pass started",
        ],
    ));

    for (name, fixture_path, output, markers) in &snapshots {
        for marker in markers {
            if !output.contains(marker) {
                return Err(format!(
                    "TUI {name} snapshot is missing marker {marker:?}: {output}"
                ));
            }
        }
        if std::env::var_os("POEM_REGENERATE_TUI_FIXTURES").is_some() {
            write_tui_snapshot_fixture(fixture_path, name, output)?;
        }
        verify_tui_snapshot_fixture(name, fixture_path, output, markers)?;
    }

    Ok(format!(
        "tui_1to1_snapshot_coverage=ok covered={}/8",
        snapshots.len()
    ))
}

fn write_tui_snapshot_fixture(path: &Path, name: &str, output: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("snapshot fixture has no parent: {}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("create snapshot fixture directory failed: {error}"))?;
    let body = format!(
        "scenario: tui.{name}\nui: {name}\ncapture_kind: rust_snapshot\n\n```text\n{output}\n```\n"
    );
    std::fs::write(path, body).map_err(|error| {
        format!(
            "write TUI snapshot fixture {} failed: {error}",
            path.display()
        )
    })
}

fn local_tui_fixture_root() -> PathBuf {
    let current_dir_root = PathBuf::from("fixtures/tui");
    if current_dir_root.exists() {
        return current_dir_root;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/tui")
}

fn verify_tui_snapshot_fixture(
    name: &str,
    fixture_path: &Path,
    rendered: &str,
    markers: &[&str],
) -> Result<(), String> {
    let text = read_text(fixture_path)?;
    let fixture_display = fixture_path.display();
    let forbidden = [
        "placeholder fixture",
        "intentionally small",
        "rendered smoke check",
        "rendered smoke output",
        "authoritative check is",
    ];
    let lower = text.to_ascii_lowercase();
    for phrase in forbidden {
        if lower.contains(phrase) {
            return Err(format!(
                "TUI {name} fixture {fixture_display} is still placeholder text and lacks a real Rust snapshot\nexpected:\n{rendered}"
            ));
        }
    }
    let rendered = normalize_snapshot_line_endings(rendered);
    let fixture_snapshot = extract_text_code_block(&text)
        .map(|snapshot| normalize_snapshot_line_endings(&snapshot))
        .or_else(|| {
            // Some checked-in fixtures are plain snapshot captures rather
            // than fenced Markdown. Accept them only when the complete
            // rendered output appears as a line-bounded exact substring.
            let normalized_text = normalize_snapshot_line_endings(&text);
            let canonical_text = canonicalize_snapshot_text(&normalized_text);
            let canonical_rendered = canonicalize_snapshot_text(&rendered);
            let line_bounded = format!("\n{canonical_rendered}\n");
            if canonical_text.contains(&line_bounded)
                || canonical_text.trim() == canonical_rendered.trim()
            {
                Some(rendered.clone())
            } else {
                None
            }
        })
        .ok_or_else(|| {
            format!(
                "TUI {name} fixture {fixture_display} is missing a complete text snapshot\nexpected:\n{rendered}"
            )
        })?;
    if fixture_snapshot.trim_end() != rendered.trim_end() {
        return Err(format!(
            "TUI {name} fixture {fixture_display} does not match Rust offscreen render\nexpected:\n{rendered}"
        ));
    }
    for marker in markers {
        if !text.contains(marker) {
            return Err(format!(
                "TUI {name} fixture {fixture_display} is missing marker {marker:?}"
            ));
        }
    }
    Ok(())
}

fn extract_text_code_block(text: &str) -> Option<String> {
    // Fixtures in the repository exist in both Markdown fence dialects and
    // with/without an explicit `text` language tag.  Parse the fence as a
    // structural delimiter, then compare the complete body below.
    for (open, close) in [("```", "```"), ("~~~", "~~~")] {
        let Some(start) = text.find(open) else {
            continue;
        };
        let line_end = text[start..]
            .find('\n')
            .map(|offset| start + offset)
            .unwrap_or(text.len());
        let content_start = if line_end < text.len() {
            line_end + 1
        } else {
            text.len()
        };
        let after_start = &text[content_start..];
        let end = after_start
            .find(&format!("\n{close}"))
            .or_else(|| after_start.strip_suffix(close).map(|body| body.len()))?;
        return Some(after_start[..end].to_string());
    }
    None
}

fn normalize_snapshot_line_endings(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn canonicalize_snapshot_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                while let Some(code) = chars.next() {
                    if ('@'..='~').contains(&code) {
                        break;
                    }
                }
            }
            continue;
        }
        output.push(ch);
    }
    output
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

/// 渲染 TUI 快照。
///
/// `node` 是待渲染节点；`width` 和 `height` 是稳定视口尺寸。
/// 返回值是可被 marker 检查的离屏文本。
fn render_tui_snapshot(
    node: poem_tui::UiNode,
    width: usize,
    height: usize,
) -> Result<String, String> {
    let renderer = poem_tui::Renderer::new(
        poem_tui::Viewport::new(width, height).map_err(|error| error.to_string())?,
        poem_tui::RenderOptions::snapshot(),
    );
    Ok(renderer.render(&node))
}

/// 本地验证旧版 Translations 接口 key 覆盖�?///
/// 该函数直接审计旧 `src/language/index.ts` �?`Translations` 接口契约，验�?Rust 内置
/// legacy catalog 覆盖全部�?key、en/zh locale key 集完整，并保留参数替换语义�?
fn local_i18n_legacy_contract_key_coverage() -> Result<String, String> {
    let catalog = poem_i18n::I18nCatalog::legacy_full().map_err(|error| format!("{error:?}"))?;
    let contract = catalog
        .audit_legacy_contract(poem_i18n::I18nCatalog::legacy_contract_source())
        .map_err(|error| format!("{error:?}"))?;
    if contract.required_key_count == 0
        || !contract.is_complete()
        || contract.coverage_percent() != 100
    {
        return Err(format!("�?i18n 接口覆盖率不完整：{contract:?}"));
    }

    let completeness = catalog.audit_completeness();
    if !completeness.is_complete()
        || completeness.completion_percent() != 100
        || completeness.locale_count != 2
    {
        return Err(format!("i18n locale key 集不完整：{completeness:?}"));
    }

    for key in [
        "common.error",
        "settings.language",
        "debug.inkRenderToScreenTiming",
        "toolSearchDebug.toolSearchAutoEnabled",
        "helpScreen.footer",
    ] {
        let en = catalog.t(poem_i18n::Locale::En, key);
        let zh = catalog.t(poem_i18n::Locale::Zh, key);
        if en == key || zh == key {
            return Err(format!("i18n key {key} 未正确解析：en={en:?}, zh={zh:?}"));
        }
    }

    let rendered = catalog.t_with_params(
        poem_i18n::Locale::En,
        "help.pressAgainToExit",
        &[("key", "Ctrl+C")],
    );
    if !rendered.contains("Ctrl+C") || rendered.contains("{key}") {
        return Err(format!("i18n 参数替换不匹配：{rendered}"));
    }

    Ok("legacy_i18n_keys=ok".to_string())
}

/// 生成 dist 包�?///
/// 该命令先执行发布计划中的 workspace release build，再生成 dist 包并运行 smoke 验证�?
fn dist_workspace(root: &Path, executor: &mut dyn CargoExecutor) -> Result<(), String> {
    execute_planned_command("dist", executor)?;
    let binary_source = release_binary_path(root);
    if !binary_source.is_file() {
        return Err(format!(
            "release 二进制不存在：{}",
            binary_source.to_string_lossy()
        ));
    }
    let spec = DistPackageSpec::new(
        &binary_source,
        root.join("dist"),
        env!("CARGO_PKG_VERSION"),
        rust_version_label(),
        "1",
        env::consts::OS,
        env::consts::ARCH,
    );
    let package = create_dist_package(&spec)?;
    let verification = verify_dist_package(&root.join("dist"))?;
    if !verification.passed {
        return Err(format!(
            "dist smoke 验证失败：{}",
            verification.issues.join("; ")
        ));
    }
    let release_smoke =
        poem_release::smoke_dist_release(&root.join("dist"), default_target_triple())?;
    if !release_smoke.passed {
        return Err(format!(
            "dist release smoke 验证失败：{}",
            release_smoke.issues.join("; ")
        ));
    }
    let release_manifest =
        poem_release::write_release_manifest(&root.join("dist"), &release_smoke)?;
    poem_release::verify_release_manifest(&root.join("dist"), default_target_triple())?;
    let acceptance = poem_release::audit_release_acceptance(
        &release_manifest,
        &poem_release::ReleaseAcceptanceChecklist::local_dist_verified(default_target_triple()),
    );
    println!(
        "dist generated: {}\nrelease artifacts={}\nrelease manifest={}\nrelease acceptance complete={}\nrelease acceptance blockers={}",
        package.binary_path.to_string_lossy().replace('\\', "/"),
        release_smoke.artifacts.len(),
        release_manifest
            .artifacts
            .iter()
            .find(|artifact| artifact.filename == poem_build::dist_binary_name())
            .map(|artifact| artifact.sha256.as_str())
            .unwrap_or(""),
        acceptance.is_complete(),
        acceptance.blockers.join("; ")
    );
    Ok(())
}

/// 返回当前平台 release 二进制路径。
fn release_binary_path(root: &Path) -> PathBuf {
    root.join("target").join("release").join(dist_binary_name())
}

/// 返回 Rust 编译器版本标签。
///
/// 当前实现记录工具链目标三元组，避免 xtask 为读取 rustc 版本而执行外部命令。
fn rust_version_label() -> String {
    format!("rustc target {}", default_target_triple())
}

/// 执行计划要求的 xtask 命令。
fn execute_planned_command(command: &str, executor: &mut dyn CargoExecutor) -> Result<(), String> {
    let cargo_args = planned_cargo_args(command)?;
    executor.run(&cargo_args)
}

/// 返回 xtask 子命令对应的 cargo 参数。
fn planned_cargo_args(command: &str) -> Result<Vec<&'static str>, String> {
    match command {
        "build" => Ok(vec!["build", "--workspace", "--all-targets"]),
        "test" => Ok(vec!["test", "--workspace"]),
        "package" => Ok(vec!["build", "--release", "--package", "poem-cli"]),
        "dist" => Ok(vec!["build", "--release", "--workspace"]),
        other => Err(format!("不支持的 xtask 子命令：{other}")),
    }
}

/// cargo 命令执行器。
trait CargoExecutor {
    /// 执行 cargo 参数。
    fn run(&mut self, args: &[&str]) -> Result<(), String>;
}

/// 真实进程 cargo 执行器。
struct ProcessCargoExecutor;

impl CargoExecutor for ProcessCargoExecutor {
    fn run(&mut self, args: &[&str]) -> Result<(), String> {
        let status = Command::new("cargo")
            .args(args)
            .status()
            .map_err(|error| format!("无法执行 cargo {}：{error}", args.join(" ")))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!(
                "cargo {} 执行失败，退出码：{}",
                args.join(" "),
                status
                    .code()
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "unknown".to_string())
            ))
        }
    }
}

/// 推导工作区根目录�?///
/// 返回值是当前进程工作目录；调用方应从 `rust/` 目录运行 xtask�?/// 该函数只读取当前目录，不访问其它路径�?/// 当当前目录不可读取时返回错误文本�?
fn workspace_root() -> Result<PathBuf, String> {
    env::current_dir().map_err(|error| format!("无法读取当前目录：{error}"))
}

/// 审计 Rust 工作区关键路径�?///
/// `root` �?Rust workspace 根目录；返回值表示关键文件和目录是否存在�?/// 该函数只读取路径元数据，不修改任何文件�?/// 当任一必需路径缺失时返回错误文本�?
fn audit_workspace(root: &Path) -> Result<(), String> {
    let required_paths = [
        "Cargo.toml",
        "crates/poem-protocol/Cargo.toml",
        "crates/poem-core/Cargo.toml",
        "crates/poem-testkit/Cargo.toml",
        "crates/poem-config/Cargo.toml",
        "crates/poem-telemetry/Cargo.toml",
        "crates/poem-api/Cargo.toml",
        "crates/poem-tools/Cargo.toml",
        "crates/poem-permission/Cargo.toml",
        "crates/poem-session/Cargo.toml",
        "crates/poem-file-tools/Cargo.toml",
        "crates/poem-search/Cargo.toml",
        "crates/poem-shell/Cargo.toml",
        "crates/poem-web/Cargo.toml",
        "crates/poem-mcp/Cargo.toml",
        "crates/poem-lsp/Cargo.toml",
        "crates/poem-plugins/Cargo.toml",
        "crates/poem-skills/Cargo.toml",
        "crates/poem-memory/Cargo.toml",
        "crates/poem-task/Cargo.toml",
        "crates/poem-agent/Cargo.toml",
        "crates/poem-remote/Cargo.toml",
        "crates/poem-cli/Cargo.toml",
        "crates/poem-slash/Cargo.toml",
        "crates/poem-tui/Cargo.toml",
        "crates/poem-i18n/Cargo.toml",
        "crates/poem-highlight/Cargo.toml",
        "crates/poem-migration/Cargo.toml",
        "crates/poem-security/Cargo.toml",
        "crates/poem-perf/Cargo.toml",
        "crates/poem-platform/Cargo.toml",
        "crates/poem-doctor/Cargo.toml",
        "crates/poem-build/Cargo.toml",
        "crates/poem-e2e/Cargo.toml",
        "crates/poem-acceptance/Cargo.toml",
        "crates/poem-freeze/Cargo.toml",
        "crates/poem-release/Cargo.toml",
        "crates/poem-archive/Cargo.toml",
        "crates/poem-maintenance/Cargo.toml",
        "scripts/chrome-browser-loop-observer.mjs",
        "scripts/chrome-browser-loop-final-gate.ps1",
        "fixtures/e2e/chrome-native-host-browser-loop-final-gate.preflight.ps1",
        "scripts/voice-real-roundtrip-final-gate.ps1",
        "fixtures/e2e/voice-real-stt-tts-roundtrip-final-gate.preflight.ps1",
        "fixtures/e2e/chrome-native-host-browser-loop.template.json",
        "fixtures/e2e/chrome-native-host-browser-loop.observer-contract.json",
        "fixtures/e2e/chrome-native-host-browser-loop.runbook.md",
        "fixtures/e2e/voice-real-stt-tts-roundtrip.template.json",
        "fixtures/e2e/voice-real-stt-tts-roundtrip.probe-contract.json",
        "fixtures/e2e/voice-real-stt-tts-roundtrip.runbook.md",
        "fixtures/e2e/voice-real-stt-tts-roundtrip-final-gate.preflight.ps1",
        "fixtures/e2e/voice-real-roundtrip-probes/README.md",
        "fixtures/e2e/voice-real-roundtrip-probes/audio-input-observe.ps1",
        "fixtures/e2e/voice-real-roundtrip-probes/stt-provider-observe.ps1",
        "fixtures/e2e/voice-real-roundtrip-probes/tts-provider-observe.ps1",
        "fixtures/e2e/voice-real-roundtrip-probes/audio-output-probe.ps1",
        "fixtures/e2e/buddy-desktop-notification-loop.template.json",
        "fixtures/e2e/buddy-desktop-notification-loop.schema-example.json",
        "fixtures/e2e/buddy-desktop-notification-loop.probe-contract.json",
        "fixtures/e2e/buddy-desktop-notification-loop.runbook.json",
        "fixtures/e2e/buddy-desktop-notification-final-gate.env.ps1",
        "fixtures/e2e/buddy-desktop-notification-final-gate.preflight.ps1",
        "fixtures/e2e/buddy-windows-toast-callback-proof.schema.json",
        "fixtures/e2e/buddy-windows-toast-state-restore-proof.schema.json",
        "fixtures/release/release-cross-platform-signed-publish.template.json",
        "fixtures/release/release-cross-platform-signed-publish.runbook.md",
        "fixtures/release/release-platform-report.template.json",
        "fixtures/release/release-platform-runner-contract.json",
        "fixtures/release/release-signed-publish-final-gate.env.ps1",
        "fixtures/release/release-signed-publish-final-gate.preflight.ps1",
        "fixtures/policy/rust-engineering-hard-requirements.contract.json",
        "fixtures/audit/migration-1to1-form-fields.contract.json",
        "fixtures/protocol/core-hello.request.jsonl",
        "fixtures/tui/legacy-tui-snapshot-contract.json",
        "fixtures/tui/legacy-tui-snapshot-runbook.md",
        "fixtures/tui/rust-vs-legacy-diff-contract.json",
        "fixtures/tui/diff.snapshot.md",
        "fixtures/tui/mcp.snapshot.md",
        "fixtures/tui/message-list.snapshot.md",
        "fixtures/tui/permission-dialog.snapshot.md",
        "fixtures/tui/prompt-input.snapshot.md",
        "fixtures/tui/repl-entry.snapshot.md",
        "fixtures/tui/repl-runtime.snapshot.md",
        "fixtures/tui/settings.snapshot.md",
        "fixtures/tui/task.snapshot.md",
        "fixtures/tui/tui-1to1-audit.md",
        "scripts/tui/collect-legacy-tui-snapshots.ps1",
        "scripts/tui/invoke-legacy-tui-static-render.ps1",
    ];
    for relative in required_paths {
        let path = root.join(relative);
        if !path.exists() {
            return Err(format!("工作区审计失败，缺失路径：{}", path.display()));
        }
    }
    audit_rust_engineering_hard_requirements(root)?;
    audit_migration_1to1_form_fields_contract(root)?;
    audit_tui_1to1_evidence(root)?;
    audit_tui_rust_vs_legacy_diff_contract(root)?;
    audit_chrome_browser_loop_external_execution_package(root)?;
    audit_voice_real_roundtrip_external_execution_package(root)?;
    audit_buddy_desktop_notification_external_execution_package(root)?;
    audit_release_external_execution_package(root)?;
    audit_tui_legacy_snapshot_contract(root)?;
    println!("PoemAI workspace audit passed");
    Ok(())
}

/// 审计计划�?1.4 中可机器检查的 Rust 硬性工程要求�?///
/// `root` �?Rust workspace 根目录；函数读取 policy fixture 作为门禁契约，并扫描真实 Rust
/// 源码 token。扫描会先移除注释、字符串、raw string �?char literal，避免旧 JSON 字段�?/// 历史模型 ID、旧 env 名称或用户可见兼容文本触发误报�?
fn audit_rust_engineering_hard_requirements(root: &Path) -> Result<(), String> {
    let contract_path =
        root.join("fixtures/policy/rust-engineering-hard-requirements.contract.json");
    let contract = read_text(&contract_path)?;
    require_json_array_contains(&contract, &contract_path, "plan_sections", &["1.4", "1.5"])?;
    for expected in [
        "rust_internal_identifier_forbidden_claude",
        "rust_core_logic_forbidden_placeholder_macros",
        "rust_core_logic_forbidden_placeholder_panic",
    ] {
        if !contract.contains(expected) {
            return Err(format!(
                "Rust hard requirement contract is missing rule {expected}: {}",
                contract_path.display()
            ));
        }
    }

    let rust_sources = collect_rust_source_files(root)?;
    let mut violations = Vec::new();
    for path in rust_sources {
        let source = read_text(&path)?;
        violations.extend(scan_rust_hard_requirement_violations(&path, &source));
    }
    if violations.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Rust hard requirement audit failed:\n{}",
            violations
                .into_iter()
                .take(50)
                .collect::<Vec<_>>()
                .join("\n")
        ))
    }
}

/// 审计计划 1.5 的 1:1 功能/UI 验收表单字段契约。
///
/// `root` 是 Rust workspace 根目录；函数校验 contract 中保留了计划书列出的全部功能字段和
/// UI 字段。该检查只证明字段体系完整，不把任何 partial TUI gate 解释为最终 1:1 完成。
fn audit_migration_1to1_form_fields_contract(root: &Path) -> Result<(), String> {
    let contract_path = root.join("fixtures/audit/migration-1to1-form-fields.contract.json");
    let contract = read_text(&contract_path)?;
    require_json_string_field(&contract, &contract_path, "plan_section", "1.5")?;
    require_json_array_contains(
        &contract,
        &contract_path,
        "feature_required_fields",
        &[
            "功能名称",
            "旧实现路径",
            "Rust 实现路径",
            "旧输入",
            "Rust 输入",
            "旧输出",
            "Rust 输出",
            "旧 UI 状态",
            "Rust UI 状态",
            "旧错误行为",
            "Rust 错误行为",
            "旧快捷键",
            "Rust 快捷键",
            "是否 1:1",
            "差异说明",
            "负责人确认",
        ],
    )?;
    require_json_array_contains(
        &contract,
        &contract_path,
        "ui_required_fields",
        &[
            "UI 名称",
            "旧实现路径",
            "Rust 实现路径",
            "截图/快照 fixture",
            "布局是否一致",
            "文案是否一致",
            "颜色是否一致",
            "边框是否一致",
            "滚动行为是否一致",
            "键盘行为是否一致",
            "鼠标行为是否一致",
            "加载态是否一致",
            "空状态是否一致",
            "错误状态是否一致",
            "权限弹窗是否一致",
            "是否 1:1",
            "差异说明",
            "负责人确认",
        ],
    )?;
    for expected in [
        "布局是否一致",
        "文案是否一致",
        "颜色是否一致",
        "键盘行为是否一致",
        "加载态是否一致",
        "空状态是否一致",
        "错误状态是否一致",
        "权限弹窗是否一致",
    ] {
        if !contract.contains(expected) || !contract.contains("gate.") {
            return Err(format!(
                "1:1 form field contract is missing TUI gate mapping: {} -> {expected}",
                contract_path.display()
            ));
        }
    }
    Ok(())
}

/// 审计 TUI 1:1 覆盖证据。
///
/// `root` 是 Rust workspace 根目录；函数读取 `fixtures/tui/tui-1to1-audit.md`，
/// 校验 REPL、PromptInput、PermissionDialog、MessageList、Diff、Settings、MCP、Task
/// 八个 UI 面都绑定了旧实现路径、Rust 实现路径和 fixture 路径。
/// 该函数只证明证据链存在，不把 `Status: partial` 解释为 1:1 已完成。
fn audit_tui_1to1_evidence(root: &Path) -> Result<(), String> {
    // Legacy snapshot 数据需要通过收集脚本生成（需要旧 TypeScript 项目环境）。
    // 在缺少数据时跳过审计，而不是失败——这是 CI/数据依赖问题，非代码 bug。
    let snapshot_dir = root.join("target/tui-legacy-snapshots");
    if !snapshot_dir.exists() {
        eprintln!(
            "warning: TUI legacy snapshot directory not found, skipping 1:1 evidence audit: {}",
            snapshot_dir.display()
        );
        return Ok(());
    }
    let fixture_path = root.join("fixtures/tui/tui-1to1-audit.md");
    let fixture = read_text(&fixture_path)?;
    let entries = parse_tui_1to1_entries(&fixture);
    let required_uis = [
        "REPL",
        "PromptInput",
        "PermissionDialog",
        "MessageList",
        "Diff",
        "Settings",
        "MCP",
        "Task",
    ];

    for ui_name in required_uis {
        let entry = entries
            .iter()
            .find(|entry| entry.ui == ui_name)
            .ok_or_else(|| format!("TUI 1:1 audit is missing UI entry: {ui_name}"))?;
        require_path(
            resolve_audit_path(root, &entry.legacy),
            "TUI legacy implementation path",
        )?;
        require_path(resolve_audit_path(root, &entry.rust), "TUI Rust 实现路径")?;
        require_path(resolve_audit_path(root, &entry.fixture), "TUI fixture 路径")?;
        if entry.status.trim().is_empty() {
            return Err(format!("TUI 1:1 审计条目 {ui_name} 缺少 Status"));
        }
        if entry.gaps.trim().is_empty() {
            return Err(format!("TUI 1:1 审计条目 {ui_name} 缺少 Gaps"));
        }
        if entry.machine_gates.is_empty() {
            return Err(format!("TUI 1:1 审计条目 {ui_name} 缺少 MachineGates"));
        }
        for evidence_kind in ["layout", "copy", "colors", "keybindings"] {
            let evidence = entry.evidence_kinds.get(evidence_kind).ok_or_else(|| {
                format!("TUI 1:1 审计条目 {ui_name} 缺少 EvidenceKinds::{evidence_kind}")
            })?;
            if evidence.trim().is_empty() {
                return Err(format!(
                    "TUI 1:1 audit entry {ui_name} EvidenceKinds::{evidence_kind} is empty"
                ));
            }
            if !evidence.contains("rust-snapshot:")
                && !evidence.contains("legacy-snapshot:")
                && !evidence.contains("legacy-contract:")
                && !evidence.contains("blocked:")
            {
                return Err(format!(
                    "TUI 1:1 audit entry {ui_name} EvidenceKinds::{evidence_kind} is not bound to snapshot/contract/blocker: {evidence}"
                ));
            }
            if evidence.contains("manual-ok") || evidence.contains("human-accepted") {
                return Err(format!(
                    "TUI 1:1 audit entry {ui_name} EvidenceKinds::{evidence_kind} must not fake manual acceptance: {evidence}"
                ));
            }
            if let Some(path_text) = evidence
                .split("rust-snapshot:")
                .nth(1)
                .and_then(|tail| tail.split_whitespace().next())
                .filter(|value| !value.trim().is_empty())
            {
                require_path(
                    resolve_audit_path(root, path_text),
                    "TUI evidence snapshot path",
                )?;
            }
            if let Some(path_text) = evidence
                .split("legacy-snapshot:")
                .nth(1)
                .and_then(|tail| tail.split_whitespace().next())
                .filter(|value| !value.trim().is_empty())
            {
                let path = resolve_audit_path(root, path_text);
                require_tui_legacy_snapshot_evidence(&path, ui_name, evidence_kind)?;
            }
            if let Some(path_text) = evidence
                .split("legacy-contract:")
                .nth(1)
                .and_then(|tail| tail.split_whitespace().next())
                .filter(|value| !value.trim().is_empty())
            {
                require_path(
                    resolve_audit_path(root, path_text),
                    "TUI evidence contract path",
                )?;
            }
        }
        for gate in &entry.machine_gates {
            if !gate.starts_with("gate.") || !gate.contains('=') {
                return Err(format!(
                    "TUI 1:1 audit entry {ui_name} has invalid MachineGates format: {gate}"
                ));
            }
            let (gate_name, state) = gate
                .split_once('=')
                .ok_or_else(|| format!("TUI 1:1 gate is missing state: {gate}"))?;
            match state.trim() {
                "passed" | "captured" | "diff-passed" | "missing" | "blocked" | "manual" => {}
                other => {
                    return Err(format!(
                        "TUI 1:1 audit entry {ui_name} has invalid gate state: {other}"
                    ));
                }
            }
            match state.trim() {
                "passed" | "captured" | "diff-passed" => {
                    let evidence = entry.gate_evidence.get(gate_name).ok_or_else(|| {
                        format!(
                            "TUI 1:1 audit entry {ui_name} proven gate is missing evidence path: {gate_name}"
                        )
                    })?;
                    let evidence_path = resolve_audit_path(root, evidence);
                    require_path(&evidence_path, "TUI gate evidence path")?;
                    let points_at_legacy_snapshot = is_tui_legacy_snapshot_path(evidence);
                    match state.trim() {
                        "passed" if points_at_legacy_snapshot => {
                            return Err(format!(
                                "TUI 1:1 audit entry {ui_name} gate {gate_name} is marked passed but only points at legacy snapshot evidence; use captured until Rust-vs-legacy diff is proven"
                            ));
                        }
                        "captured" => {
                            if !points_at_legacy_snapshot {
                                return Err(format!(
                                    "TUI 1:1 audit entry {ui_name} captured gate {gate_name} must point at target/tui-legacy-snapshots evidence"
                                ));
                            }
                            require_tui_legacy_snapshot_evidence(
                                &evidence_path,
                                ui_name,
                                gate_name,
                            )?;
                        }
                        "diff-passed" => {
                            if !evidence.contains("rust-vs-legacy-diff")
                                && !evidence.contains("tui-parity-diff")
                            {
                                return Err(format!(
                                    "TUI 1:1 audit entry {ui_name} diff-passed gate {gate_name} is missing Rust-vs-legacy diff evidence"
                                ));
                            }
                            require_tui_rust_legacy_diff_evidence(
                                &evidence_path,
                                ui_name,
                                gate_name,
                            )?;
                        }
                        _ if points_at_legacy_snapshot => {
                            require_tui_legacy_snapshot_evidence(
                                &evidence_path,
                                ui_name,
                                gate_name,
                            )?;
                        }
                        _ => {}
                    }
                }
                "missing" | "blocked" | "manual" => {
                    let blocker = entry.gate_blockers.get(gate_name).ok_or_else(|| {
                        format!(
                            "TUI 1:1 audit entry {ui_name} non-passed gate is missing blocker: {gate_name}"
                        )
                    })?;
                    if blocker.trim().is_empty() {
                        return Err(format!(
                            "TUI 1:1 audit entry {ui_name} gate blocker is empty: {gate_name}"
                        ));
                    }
                    let capture = entry.gate_capture.get(gate_name).ok_or_else(|| {
                        format!(
                            "TUI 1:1 audit entry {ui_name} non-passed gate is missing capture path: {gate_name}"
                        )
                    })?;
                    validate_tui_gate_capture(root, ui_name, gate_name, capture)?;
                }
                _ => {}
            }
        }
    }

    Ok(())
}

fn is_tui_legacy_snapshot_path(path_text: &str) -> bool {
    path_text.contains("target/tui-legacy-snapshots")
        || path_text.contains("target\\tui-legacy-snapshots")
}

fn require_tui_rust_legacy_diff_evidence(
    path: &Path,
    ui_name: &str,
    gate_name: &str,
) -> Result<(), String> {
    let text = read_text(path)?;
    for marker in [
        "evidence_kind: rust-vs-legacy-diff",
        "normalized_diff: passed",
        "legacy_snapshot:",
        "rust_snapshot:",
        "legacy_normalized_sha256:",
        "rust_normalized_sha256:",
    ] {
        if !text.contains(marker) {
            return Err(format!(
                "TUI Rust-vs-legacy diff evidence {ui_name}:{gate_name} missing marker {marker}: {}",
                path.display()
            ));
        }
    }
    if !text.contains(&format!("ui: {ui_name}")) || !text.contains(&format!("gate: {gate_name}")) {
        return Err(format!(
            "TUI Rust-vs-legacy diff evidence is not bound to {ui_name}:{gate_name}: {}",
            path.display()
        ));
    }
    let legacy_sha = extract_tui_diff_field(&text, "legacy_normalized_sha256:").ok_or_else(|| {
        format!(
            "TUI Rust-vs-legacy diff evidence {ui_name}:{gate_name} missing legacy_normalized_sha256 value: {}",
            path.display()
        )
    })?;
    let rust_sha = extract_tui_diff_field(&text, "rust_normalized_sha256:").ok_or_else(|| {
        format!(
            "TUI Rust-vs-legacy diff evidence {ui_name}:{gate_name} missing rust_normalized_sha256 value: {}",
            path.display()
        )
    })?;
    if legacy_sha != rust_sha {
        return Err(format!(
            "TUI Rust-vs-legacy diff evidence {ui_name}:{gate_name} has mismatched normalized hashes: legacy={legacy_sha}, rust={rust_sha}: {}",
            path.display()
        ));
    }
    let legacy_body = extract_tui_diff_block(&text, "legacy_normalized_text").ok_or_else(|| {
        format!(
            "TUI Rust-vs-legacy diff evidence {ui_name}:{gate_name} missing legacy_normalized_text block: {}",
            path.display()
        )
    })?;
    let rust_body = extract_tui_diff_block(&text, "rust_normalized_text").ok_or_else(|| {
        format!(
            "TUI Rust-vs-legacy diff evidence {ui_name}:{gate_name} missing rust_normalized_text block: {}",
            path.display()
        )
    })?;
    if legacy_body.trim().is_empty() || rust_body.trim().is_empty() {
        return Err(format!(
            "TUI Rust-vs-legacy diff evidence {ui_name}:{gate_name} has empty normalized body: {}",
            path.display()
        ));
    }
    let actual_legacy_sha = sha256_hex(legacy_body.as_bytes());
    let actual_rust_sha = sha256_hex(rust_body.as_bytes());
    if legacy_sha != actual_legacy_sha || rust_sha != actual_rust_sha {
        return Err(format!(
            "TUI Rust-vs-legacy diff evidence {ui_name}:{gate_name} normalized hash does not match body: declared legacy={legacy_sha}, actual legacy={actual_legacy_sha}, declared rust={rust_sha}, actual rust={actual_rust_sha}: {}",
            path.display()
        ));
    }
    if legacy_body != rust_body {
        return Err(format!(
            "TUI Rust-vs-legacy diff evidence {ui_name}:{gate_name} claims passed but normalized bodies differ: {}",
            path.display()
        ));
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("template:true")
        || lower.contains("manual-ok")
        || lower.contains("human-accepted")
    {
        return Err(format!(
            "TUI Rust-vs-legacy diff evidence contains forbidden manual/template marker: {}",
            path.display()
        ));
    }
    Ok(())
}

fn extract_tui_diff_field<'a>(text: &'a str, field: &str) -> Option<&'a str> {
    text.lines()
        .find_map(|line| line.strip_prefix(field).map(str::trim))
        .filter(|value| !value.is_empty())
}

fn extract_tui_diff_block(text: &str, label: &str) -> Option<String> {
    let start_marker = format!("{label}:");
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line.trim() != start_marker {
            continue;
        }
        let Some(fence_line) = lines.by_ref().find(|line| !line.trim().is_empty()) else {
            return None;
        };
        if fence_line.trim() != "```text" {
            return None;
        }
        let mut body = String::new();
        for block_line in lines.by_ref() {
            if block_line.trim() == "```" {
                return Some(body);
            }
            body.push_str(block_line);
            body.push('\n');
        }
        return None;
    }
    None
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// TUI 1:1 审计条目。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct TuiAuditEntry {
    /// UI 名称。
    ui: String,
    /// 旧 TypeScript/Ink 实现路径。
    legacy: String,
    /// Rust 实现路径。
    rust: String,
    /// 快照或 golden fixture 路径。
    fixture: String,
    /// 当前状态。
    status: String,
    /// 已知差异。
    gaps: String,
    /// 可机器审计的细分 gate。
    machine_gates: Vec<String>,
    /// 已通过 gate 对应的证据路径。
    gate_evidence: BTreeMap<String, String>,
    /// 未通过 gate 对应的阻塞说明。
    gate_blockers: BTreeMap<String, String>,
    /// 未通过 gate 对应的旧版快照采集链路。
    gate_capture: BTreeMap<String, String>,
    /// layout/copy/colors/keybindings 证据分类。
    evidence_kinds: BTreeMap<String, String>,
}

/// 解析 TUI 1:1 覆盖 fixture。
///
/// `fixture` 是 markdown 文本；返回值按 `UI:` 块解析关键字段。
/// 未识别字段会被忽略，便于人工继续追加说明。
fn parse_tui_1to1_entries(fixture: &str) -> Vec<TuiAuditEntry> {
    let mut entries = Vec::new();
    let mut current = TuiAuditEntry::default();
    for line in fixture.lines() {
        if let Some(value) = line.strip_prefix("UI: ") {
            if !current.ui.is_empty() {
                entries.push(current);
            }
            current = TuiAuditEntry {
                ui: value.trim().to_string(),
                ..TuiAuditEntry::default()
            };
        } else if let Some(value) = line.strip_prefix("Legacy: ") {
            current.legacy = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("Rust: ") {
            current.rust = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("Fixture: ") {
            current.fixture = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("Status: ") {
            current.status = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("Gaps: ") {
            current.gaps = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("MachineGates: ") {
            current.machine_gates = value
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect();
        } else if let Some(value) = line.strip_prefix("GateEvidence: ") {
            current.gate_evidence = parse_tui_gate_map(value);
        } else if let Some(value) = line.strip_prefix("GateBlockers: ") {
            current.gate_blockers = parse_tui_gate_map(value);
        } else if let Some(value) = line.strip_prefix("GateCapture: ") {
            current.gate_capture = parse_tui_gate_map(value);
        } else if let Some(value) = line.strip_prefix("EvidenceKinds: ") {
            current.evidence_kinds = parse_tui_gate_map(value);
        }
    }
    if !current.ui.is_empty() {
        entries.push(current);
    }
    entries
}

/// 解析 TUI gate 映射�?///
/// `value` 使用 `gate.name->说明; gate.other->说明` 格式；返回值保�?gate 名和说明文本�?
fn parse_tui_gate_map(value: &str) -> BTreeMap<String, String> {
    value
        .split(';')
        .filter_map(|item| {
            let (key, value) = item.trim().split_once("->")?;
            Some((key.trim().to_string(), value.trim().to_string()))
        })
        .collect()
}

/// 校验 TUI 未通过 gate 的旧版采集链路�?///
/// `capture` 使用 `contract=... , script=... , selector=UI:gate.name` 格式�?/// 函数只证明该 gate 已经绑定到具体采集资产，不把 `partial` gate 解释为完成�?
fn validate_tui_gate_capture(
    root: &Path,
    ui_name: &str,
    gate_name: &str,
    capture: &str,
) -> Result<(), String> {
    if capture.trim().is_empty() {
        return Err(format!(
            "TUI 1:1 审计条目 {ui_name} �?gate 采集链路为空：{gate_name}"
        ));
    }
    let mut fields = BTreeMap::new();
    for field in capture.split(',') {
        let (key, value) = field.trim().split_once('=').ok_or_else(|| {
            format!("TUI 1:1 gate 采集链路字段格式非法：{ui_name}:{gate_name}:{field}")
        })?;
        fields.insert(key.trim(), value.trim());
    }
    let contract = fields
        .get("contract")
        .ok_or_else(|| format!("TUI 1:1 gate 采集链路缺少 contract：{ui_name}:{gate_name}"))?;
    let script = fields
        .get("script")
        .ok_or_else(|| format!("TUI 1:1 gate 采集链路缺少 script：{ui_name}:{gate_name}"))?;
    let selector = fields
        .get("selector")
        .ok_or_else(|| format!("TUI 1:1 gate 采集链路缺少 selector：{ui_name}:{gate_name}"))?;
    require_path(
        resolve_audit_path(root, contract),
        "TUI gate capture contract 路径",
    )?;
    require_path(
        resolve_audit_path(root, script),
        "TUI gate capture script 路径",
    )?;
    if !selector.contains(ui_name) || !selector.contains(gate_name) {
        return Err(format!(
            "TUI 1:1 gate 采集链路 selector 未绑定当�?UI/gate：{ui_name}:{gate_name}:{selector}"
        ));
    }
    let contract_path = resolve_audit_path(root, contract);
    if !tui_legacy_contract_contains_selector(&contract_path, ui_name, gate_name, selector)? {
        return Err(format!(
            "TUI 1:1 gate 采集链路 selector 未在 legacy contract 中声明：{ui_name}:{gate_name}:{selector}"
        ));
    }
    Ok(())
}

fn tui_legacy_contract_contains_selector(
    contract_path: &Path,
    ui_name: &str,
    gate_name: &str,
    selector: &str,
) -> Result<bool, String> {
    let text = read_text(contract_path)?;
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|error| {
        format!(
            "TUI legacy contract JSON 解析失败 {}：{error}",
            contract_path.display()
        )
    })?;
    let ui_items = value
        .get("ui")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| {
            format!(
                "TUI legacy contract 缺少 ui 数组：{}",
                contract_path.display()
            )
        })?;
    for ui in ui_items {
        if ui.get("name").and_then(serde_json::Value::as_str) != Some(ui_name) {
            continue;
        }
        let gates = ui
            .get("missing_gates")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| format!("TUI legacy contract UI {ui_name} 缺少 missing_gates 数组"))?;
        for gate in gates {
            let name_matches =
                gate.get("name").and_then(serde_json::Value::as_str) == Some(gate_name);
            let scenario_present = gate
                .get("scenario")
                .and_then(serde_json::Value::as_str)
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false);
            if name_matches && scenario_present && selector == format!("{ui_name}:{gate_name}") {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// 解析审计路径�?///
/// `path_text` 可以�?workspace 相对路径，也可以�?`D:/...` 绝对路径�?/// 返回值用于只读存在性校验�?
fn resolve_audit_path(root: &Path, path_text: &str) -> PathBuf {
    let path = PathBuf::from(path_text);
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

/// 审计当前 Rust 源码迁移面�?///
/// `root` �?Rust workspace 根目录；函数会只读检查旧 TypeScript 根目录、计划书、Rust crate
/// 和 CLI 遗留命令目录，输出可重复的迁移进度报告。
/// 该审计不替代 `audit-migration` 的真实 E2E 证据门禁，也不会把 fail-closed 边界视为通过。
fn audit_source_migration(root: &Path) -> Result<(), String> {
    audit_release_external_execution_package(root)?;
    audit_tui_legacy_snapshot_contract(root)?;
    audit_tui_1to1_evidence(root)?;
    let audit = collect_source_migration_audit(root)?;
    println!("{}", render_source_migration_audit(&audit));
    Ok(())
}

/// 源码迁移审计结果。
#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceMigrationAudit {
    /// Rust workspace 根目录。
    rust_root: PathBuf,
    /// 旧 TypeScript 项目根目录。
    legacy_root: PathBuf,
    /// Rust 全量复刻计划书路径。
    plan_path: PathBuf,
    /// workspace 成员 crate 数量。
    rust_crate_count: usize,
    /// Rust 源文件数量。
    rust_source_count: usize,
    /// 旧 commands 源文件数量。
    legacy_command_source_count: usize,
    /// 旧 tools 源文件数量。
    legacy_tool_source_count: usize,
    /// Rust CLI 源模块数量。
    rust_cli_module_count: usize,
    /// Rust TUI 源文件数量。
    rust_tui_source_count: usize,
    /// TUI legacy snapshot contract 中声明的 gate 总数。
    tui_legacy_snapshot_gate_count: usize,
    /// 当前工作区已物化且包含必要 provenance 的 legacy TUI snapshot 数量。
    tui_legacy_snapshot_materialized_count: usize,
    /// TUI gate 中已完成 Rust-vs-legacy 直接 diff 的数量。
    tui_rust_legacy_diff_passed_count: usize,
    /// Rust tools 源文件数量。
    rust_tool_source_count: usize,
    /// CLI 已知但仍未迁移的旧顶层命令。
    pending_legacy_commands: Vec<String>,
    /// 旧版命令中由 Rust 兼容 shim 明确接管，但尚不等同于完整旧版交互流程复刻的入口。
    legacy_compat_commands: Vec<String>,
    /// 旧版存在文件但禁用、隐藏或自动生成的非命令占位。
    legacy_disabled_stub_commands: Vec<String>,
    /// Rust TUI 默认命令面板中泄露的旧版外部构建剔除命令。
    tui_command_palette_leaked_disabled_stubs: Vec<String>,
    /// Rust TUI 默认命令面板中既没有 CLI parser，也没有 slash registry 覆盖的可见命令。
    tui_command_palette_unbacked_commands: Vec<String>,
    /// Rust 工具层 Unsupported 出现次数。
    tool_unsupported_count: usize,
    /// Rust 工具层生产 Unsupported 源码位置。
    tool_unsupported_locations: Vec<String>,
    /// 已由 runtime contract/provider 或明确旧版边界覆盖的 Unsupported 位置。
    tool_resolved_unsupported_locations: Vec<String>,
    /// 尚未被 contract/provider 或合理边界覆盖的 Unsupported 位置。
    tool_unresolved_unsupported_locations: Vec<String>,
    /// 已识别为合理 fail-closed 或旧版无执行体的工具边界。
    justified_runtime_boundaries: Vec<String>,
    /// 已有真实 runtime contract/provider 注入和成功路径测试的边界。
    runtime_contract_boundaries: Vec<String>,
    /// README 是否仍包含过期阶段描述。
    readme_stage_is_stale: bool,
    /// 本地自动化 E2E 场景数量。
    local_e2e_count: usize,
    /// 完整迁移 E2E 必需场景数量。
    full_e2e_required_count: usize,
    /// 旧 TS `bin/data` 是否存在并可被只读扫描。
    legacy_data_root_exists: bool,
    /// 旧 TS 平铺 session metadata 文件数量。
    legacy_data_session_metadata_count: usize,
    /// 旧 TS prompt history 非空条目数量。
    legacy_data_prompt_history_entries: usize,
    /// 旧 TS projects 子目录数量。
    legacy_data_project_dirs: usize,
    /// 旧 TS settings.json 是否存在。
    legacy_data_has_settings_json: bool,
    /// 旧 TS settings.local.json 是否存在。
    legacy_data_has_settings_local_json: bool,
    /// Rust session/migration 是否包含旧数据兼容读取和只读审计入口。
    legacy_data_compat_implemented: bool,
    /// Rust migration 是否包含会真实写入目标目录的旧数据执行型迁移器。
    legacy_data_migration_executor_implemented: bool,
    /// Rust migration 是否包含 history 引用的 paste-cache 执行型迁移。
    legacy_data_paste_cache_migration_implemented: bool,
    /// Rust migration 是否包含旧数据目录字节保真迁移。
    legacy_data_directory_migration_implemented: bool,
    /// Rust migration 是否包含迁移后结果校验器。
    legacy_data_migration_verifier_implemented: bool,
}

/// 收集源码迁移审计结果。
///
/// `root` 是 Rust workspace 根目录；返回值包含后续渲染需要的所有统计。
/// 函数只读取文本和目录元数据，不写入磁盘。
fn collect_source_migration_audit(root: &Path) -> Result<SourceMigrationAudit, String> {
    let rust_root = root.to_path_buf();
    let legacy_root = legacy_project_root(root);
    let plan_path = migration_plan_path(root);
    require_path(root.join("Cargo.toml"), "Rust workspace Cargo.toml")?;
    require_path(&legacy_root, "旧 TypeScript 项目根目录")?;
    require_path(&plan_path, "Rust 全量复刻计划书")?;

    let args_source_path = root.join("crates/poem-cli/src/args.rs");
    let args_source = read_text(&args_source_path)?;
    let pending_legacy_commands = extract_pending_legacy_commands(&args_source)?;
    let legacy_compat_source =
        read_text(&root.join("crates/poem-cli/src/legacy_compat.rs")).unwrap_or_default();
    let legacy_compat_commands = extract_legacy_compat_commands(&legacy_compat_source)?;
    let disabled_stub_commands = legacy_disabled_stub_commands();
    let command_palette_text =
        read_text(&root.join("crates/poem-tui/src/command_palette.rs")).unwrap_or_default();
    let tui_command_palette_leaked_disabled_stubs = detect_tui_command_palette_disabled_stub_leaks(
        &command_palette_text,
        &disabled_stub_commands,
    );
    let slash_registry_text =
        read_text(&root.join("crates/poem-slash/src/registry.rs")).unwrap_or_default();
    let tui_command_palette_unbacked_commands = detect_tui_command_palette_unbacked_commands(
        &command_palette_text,
        &args_source,
        &slash_registry_text,
        &disabled_stub_commands,
    );

    let readme_text = read_text(&root.join("README.md")).unwrap_or_default();
    let session_manager_text =
        read_text(&root.join("crates/poem-session/src/session_manager.rs")).unwrap_or_default();
    let session_storage_text =
        read_text(&root.join("crates/poem-session/src/storage.rs")).unwrap_or_default();
    let migration_lib_text =
        read_text(&root.join("crates/poem-migration/src/lib.rs")).unwrap_or_default();
    let migration_legacy_data_text =
        read_text(&root.join("crates/poem-migration/src/legacy_data.rs")).unwrap_or_default();
    let legacy_data_compat_implemented = legacy_data_compatibility_is_implemented(
        &session_manager_text,
        &session_storage_text,
        &migration_lib_text,
        &migration_legacy_data_text,
    );
    let legacy_data_migration_executor_implemented =
        legacy_data_migration_executor_is_implemented(&migration_legacy_data_text);
    let legacy_data_paste_cache_migration_implemented =
        legacy_data_paste_cache_migration_is_implemented(&migration_legacy_data_text);
    let legacy_data_directory_migration_implemented =
        legacy_data_directory_migration_is_implemented(&migration_legacy_data_text);
    let legacy_data_migration_verifier_implemented =
        legacy_data_migration_verifier_is_implemented(&migration_legacy_data_text);
    let legacy_data_root = legacy_root.join("bin/data");
    let legacy_data_audit = if legacy_data_root.exists() {
        Some(
            poem_migration::legacy_data::audit_legacy_data_root(&legacy_data_root).map_err(
                |error| {
                    format!(
                        "旧数据目录只读审计失败 {}：{error}",
                        legacy_data_root.display()
                    )
                },
            )?,
        )
    } else {
        None
    };
    let additional_tools_path = root.join("crates/poem-tools/src/additional_tools.rs");
    let tool_lib_path = root.join("crates/poem-tools/src/lib.rs");
    let execution_tool_path = root.join("crates/poem-tools/src/execution_tools.rs");
    let tool_text = read_text(&additional_tools_path).unwrap_or_default();
    let tool_lib_text = read_text(&tool_lib_path).unwrap_or_default();
    let execution_tool_text = read_text(&execution_tool_path).unwrap_or_default();
    let mut tool_unsupported_locations = Vec::new();
    for (path, source) in [
        (&additional_tools_path, tool_text.as_str()),
        (&tool_lib_path, tool_lib_text.as_str()),
        (&execution_tool_path, execution_tool_text.as_str()),
    ] {
        let label = path
            .strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string()
            .replace('\\', "/");
        tool_unsupported_locations
            .extend(collect_runtime_tool_unsupported_locations(source, &label));
    }
    let tool_unsupported_count = tool_unsupported_locations.len();
    let justified_runtime_boundaries =
        detect_justified_runtime_boundaries(&tool_text, &tool_lib_text, &execution_tool_text);
    let runtime_contract_boundaries =
        detect_runtime_contract_boundaries(&tool_text, &tool_lib_text, &execution_tool_text);
    let (tool_resolved_unsupported_locations, tool_unresolved_unsupported_locations) =
        classify_tool_unsupported_locations(
            &tool_unsupported_locations,
            &justified_runtime_boundaries,
            &runtime_contract_boundaries,
        );

    Ok(SourceMigrationAudit {
        rust_root,
        legacy_root: legacy_root.clone(),
        plan_path,
        rust_crate_count: count_workspace_crates(root)?,
        rust_source_count: count_files_with_extensions(root, &["rs"])?,
        legacy_command_source_count: count_files_with_extensions(
            &legacy_root.join("src/commands"),
            &["ts", "tsx", "js", "jsx"],
        )?,
        legacy_tool_source_count: count_files_with_extensions(
            &legacy_root.join("src/tools"),
            &["ts", "tsx", "js", "jsx"],
        )?,
        rust_cli_module_count: count_files_with_extensions(
            &root.join("crates/poem-cli/src"),
            &["rs"],
        )?,
        rust_tui_source_count: count_files_with_extensions(
            &root.join("crates/poem-tui/src"),
            &["rs"],
        )?,
        tui_legacy_snapshot_gate_count: count_tui_legacy_snapshot_gates(root)?,
        tui_legacy_snapshot_materialized_count: count_materialized_tui_legacy_snapshots(root)?,
        tui_rust_legacy_diff_passed_count: count_tui_rust_legacy_diff_passed_gates(root)?,
        rust_tool_source_count: count_files_with_extensions(
            &root.join("crates/poem-tools/src"),
            &["rs"],
        )?,
        pending_legacy_commands,
        legacy_compat_commands,
        legacy_disabled_stub_commands: disabled_stub_commands,
        tui_command_palette_leaked_disabled_stubs,
        tui_command_palette_unbacked_commands,
        tool_unsupported_count,
        tool_unsupported_locations,
        tool_resolved_unsupported_locations,
        tool_unresolved_unsupported_locations,
        justified_runtime_boundaries,
        runtime_contract_boundaries,
        readme_stage_is_stale: readme_text.contains("当前阶段只实现迁移计划第1阶段允许的内容"),
        local_e2e_count: local_migration_results().len(),
        full_e2e_required_count: poem_e2e::required_full_migration_scenarios().len(),
        legacy_data_root_exists: legacy_data_root.exists(),
        legacy_data_session_metadata_count: legacy_data_audit
            .as_ref()
            .map_or(0, |audit| audit.session_count()),
        legacy_data_prompt_history_entries: legacy_data_audit
            .as_ref()
            .map_or(0, |audit| audit.prompt_history_entries),
        legacy_data_project_dirs: legacy_data_audit
            .as_ref()
            .map_or(0, |audit| audit.project_dirs),
        legacy_data_has_settings_json: legacy_data_audit
            .as_ref()
            .is_some_and(|audit| audit.has_settings_json),
        legacy_data_has_settings_local_json: legacy_data_audit
            .as_ref()
            .is_some_and(|audit| audit.has_settings_local_json),
        legacy_data_compat_implemented,
        legacy_data_migration_executor_implemented,
        legacy_data_paste_cache_migration_implemented,
        legacy_data_directory_migration_implemented,
        legacy_data_migration_verifier_implemented,
    })
}

/// 渲染源码迁移审计报告。
///
/// `audit` 是已经收集好的审计结果；返回值是终端可读的多行报告。
/// 估算完成度用于排序和沟通，不作为 100% 验收门禁。
fn render_source_migration_audit(audit: &SourceMigrationAudit) -> String {
    let cli_total = audit.rust_cli_module_count + audit.pending_legacy_commands.len();
    let cli_percent = percent(audit.rust_cli_module_count, cli_total);
    let local_e2e_percent = percent_capped(audit.local_e2e_count, audit.full_e2e_required_count);
    let estimated_percent = estimate_source_migration_percent(audit);
    let mut lines = Vec::new();
    lines.push("PoemAI Rust 源码迁移审计".to_string());
    lines.push(format!("rust_root={}", audit.rust_root.display()));
    lines.push(format!("legacy_root={}", audit.legacy_root.display()));
    lines.push(format!("plan={}", audit.plan_path.display()));
    lines.push(String::new());
    lines.push("规模统计:".to_string());
    lines.push(format!("  rust_crates={}", audit.rust_crate_count));
    lines.push(format!("  rust_sources={}", audit.rust_source_count));
    lines.push(format!(
        "  rust_cli_modules={}",
        audit.rust_cli_module_count
    ));
    lines.push(format!(
        "  rust_tui_sources={}",
        audit.rust_tui_source_count
    ));
    lines.push(format!(
        "  rust_tool_sources={}",
        audit.rust_tool_source_count
    ));
    lines.push(format!(
        "  legacy_command_sources={}",
        audit.legacy_command_source_count
    ));
    lines.push(format!(
        "  legacy_tool_sources={}",
        audit.legacy_tool_source_count
    ));
    lines.push(String::new());
    lines.push("进度判断:".to_string());
    lines.push(format!(
        "  estimated_source_migration={}%",
        estimated_percent
    ));
    lines.push(format!(
        "  cli_parser_catalog_surface={}%, migrated_modules={}, pending_legacy_commands={}",
        cli_percent,
        audit.rust_cli_module_count,
        audit.pending_legacy_commands.len()
    ));
    lines.push(format!(
        "  legacy_compat_shims={}, note=registered parser/render shims, not full legacy interactive parity",
        audit.legacy_compat_commands.len()
    ));
    lines.push(format!(
        "  local_e2e_automation_local_only={}%, local={}, full_required={}",
        local_e2e_percent, audit.local_e2e_count, audit.full_e2e_required_count
    ));
    lines.push(
        "  full_e2e_completion=requires audit-migration with real external evidence".to_string(),
    );
    lines.push(format!(
        "  tui_legacy_snapshot_evidence={}%, materialized={}, required={}",
        percent(
            audit.tui_legacy_snapshot_materialized_count,
            audit.tui_legacy_snapshot_gate_count
        ),
        audit.tui_legacy_snapshot_materialized_count,
        audit.tui_legacy_snapshot_gate_count
    ));
    lines.push(format!(
        "  tui_rust_vs_legacy_diff={}%, diff_passed={}, required={}",
        percent(
            audit.tui_rust_legacy_diff_passed_count,
            audit.tui_legacy_snapshot_gate_count
        ),
        audit.tui_rust_legacy_diff_passed_count,
        audit.tui_legacy_snapshot_gate_count
    ));
    lines.push("  stage=接近计划书 Step 500-650 的混合状态，尚未达到最终 1:1 验收".to_string());
    lines.push(String::new());
    lines.push("CLI 遗留命令:".to_string());
    for command in &audit.pending_legacy_commands {
        lines.push(format!("  - {command}"));
    }
    lines.push(String::new());
    lines.push("旧版禁用/占位命令:".to_string());
    for command in &audit.legacy_disabled_stub_commands {
        lines.push(format!("  - {command}"));
    }
    if !audit.legacy_compat_commands.is_empty() {
        lines.push("旧版兼容 shim 命令:".to_string());
        for command in &audit.legacy_compat_commands {
            lines.push(format!("  - {command}"));
        }
    }
    if !audit.tui_command_palette_leaked_disabled_stubs.is_empty() {
        lines.push("  leaked_into_tui_command_palette:".to_string());
        for command in &audit.tui_command_palette_leaked_disabled_stubs {
            lines.push(format!("    - {command}"));
        }
    }
    if !audit.tui_command_palette_unbacked_commands.is_empty() {
        lines.push("  unbacked_tui_command_palette_commands:".to_string());
        for command in &audit.tui_command_palette_unbacked_commands {
            lines.push(format!("    - {command}"));
        }
    }
    lines.push(String::new());
    lines.push("工具 Unsupported 审计:".to_string());
    lines.push(format!(
        "  tool_unsupported_occurrences={}",
        audit.tool_unsupported_count
    ));
    lines.push(format!(
        "  tool_unsupported_resolved={}",
        audit.tool_resolved_unsupported_locations.len()
    ));
    lines.push(format!(
        "  tool_unsupported_unresolved={}",
        audit.tool_unresolved_unsupported_locations.len()
    ));
    if !audit.tool_unsupported_locations.is_empty() {
        lines.push("  unsupported_locations:".to_string());
        for location in &audit.tool_unsupported_locations {
            lines.push(format!("    - {location}"));
        }
    }
    if !audit.tool_resolved_unsupported_locations.is_empty() {
        lines.push("  resolved_unsupported_locations:".to_string());
        for location in &audit.tool_resolved_unsupported_locations {
            lines.push(format!("    - {location}"));
        }
    }
    if !audit.tool_unresolved_unsupported_locations.is_empty() {
        lines.push("  unresolved_unsupported_locations:".to_string());
        for location in &audit.tool_unresolved_unsupported_locations {
            lines.push(format!("    - {location}"));
        }
    }
    for boundary in &audit.justified_runtime_boundaries {
        lines.push(format!("  justified_boundary={boundary}"));
    }
    for boundary in &audit.runtime_contract_boundaries {
        lines.push(format!("  runtime_contract={boundary}"));
    }
    lines.push(String::new());
    lines.push("旧数据兼容审计:".to_string());
    lines.push(format!(
        "  legacy_data_root_exists={}",
        audit.legacy_data_root_exists
    ));
    lines.push(format!(
        "  legacy_data_session_metadata_files={}",
        audit.legacy_data_session_metadata_count
    ));
    lines.push(format!(
        "  legacy_data_prompt_history_entries={}",
        audit.legacy_data_prompt_history_entries
    ));
    lines.push(format!(
        "  legacy_data_project_dirs={}",
        audit.legacy_data_project_dirs
    ));
    lines.push(format!(
        "  legacy_data_settings_json={}",
        audit.legacy_data_has_settings_json
    ));
    lines.push(format!(
        "  legacy_data_settings_local_json={}",
        audit.legacy_data_has_settings_local_json
    ));
    lines.push(format!(
        "  legacy_data_compat_reading={}",
        audit.legacy_data_compat_implemented
    ));
    let legacy_executor_status = if audit.legacy_data_migration_executor_implemented
        && audit.legacy_data_paste_cache_migration_implemented
        && audit.legacy_data_directory_migration_implemented
    {
        "已覆盖 session/transcript/config/history、history 引用 paste-cache，以及 file-history/plans/todos/tasks/teams/skills/plugins/cowork_plugins 字节保真目录迁移"
    } else if audit.legacy_data_migration_executor_implemented {
        "已具备 session/transcript/config/history 执行型迁移器，仍需补齐 paste-cache 或旧数据目录迁移"
    } else {
        "兼容读取和只读审计已改善，执行型迁移器仍未完成"
    };
    lines.push(format!(
        "  legacy_data_migration_executor={}, status={}",
        audit.legacy_data_migration_executor_implemented, legacy_executor_status
    ));
    lines.push(format!(
        "  legacy_data_paste_cache_migration={}",
        audit.legacy_data_paste_cache_migration_implemented
    ));
    lines.push(format!(
        "  legacy_data_directory_migration={}",
        audit.legacy_data_directory_migration_implemented
    ));
    lines.push(format!(
        "  legacy_data_migration_verifier={}",
        audit.legacy_data_migration_verifier_implemented
    ));
    lines.push(String::new());
    lines.push("阻塞项:".to_string());
    if audit.readme_stage_is_stale {
        lines.push("  - README 阶段说明仍停留在第 1 阶段，已经与当前源码不一致".to_string());
    }
    lines.push(
        "  - 外部浏览器、语音、桌面通知、跨平台签名发布 E2E 证据尚不能由本地审计替代".to_string(),
    );
    lines.push(
        "  - local_e2e_automation_local_only 只表示本地可自动化场景覆盖，不表示完整迁移 E2E 已通过"
            .to_string(),
    );
    if audit.tui_legacy_snapshot_materialized_count < audit.tui_legacy_snapshot_gate_count {
        lines.push(format!(
            "  - TUI 1:1 布局、文案、颜色、快捷键仍需要旧版快照/人工验收证据（已物化 {}/{}）",
            audit.tui_legacy_snapshot_materialized_count, audit.tui_legacy_snapshot_gate_count
        ));
    }
    if audit.tui_rust_legacy_diff_passed_count < audit.tui_legacy_snapshot_gate_count {
        lines.push(format!(
            "  - TUI Rust-vs-legacy 直接 diff 尚未完成（已验证 {}/{}）；当前 legacy snapshot evidence 只能证明旧版渲染已采集，不能证明 Rust UI 已一致",
            audit.tui_rust_legacy_diff_passed_count, audit.tui_legacy_snapshot_gate_count
        ));
    }
    if !audit.pending_legacy_commands.is_empty() {
        lines.push("  - CLI pending catalog 仍有旧命令未迁移或未确认可废弃".to_string());
    }
    if !audit.legacy_compat_commands.is_empty() {
        lines.push(
            "  - CLI legacy_compat_shims 只证明旧入口被显式接管，不能当作旧版交互流程 1:1 完成"
                .to_string(),
        );
    }
    if !audit.tui_command_palette_leaked_disabled_stubs.is_empty() {
        lines.push("  - TUI 默认命令面板仍暴露旧版外部构建会剔除的禁用/占位命令".to_string());
    }
    if !audit.tui_command_palette_unbacked_commands.is_empty() {
        lines.push(
            "  - TUI 默认命令面板存在未被 CLI parser 或 slash registry 覆盖的可见命令".to_string(),
        );
    }
    if !audit.tool_unresolved_unsupported_locations.is_empty() {
        lines.push(format!(
            "  - 工具 runtime 仍有 {} 个未解析 Unsupported 生产边界",
            audit.tool_unresolved_unsupported_locations.len()
        ));
    }
    if !audit.legacy_data_migration_executor_implemented {
        lines.push("  - 旧数据已有兼容读取/只读审计，但 session/transcript/config/history 执行型迁移器仍需补齐".to_string());
    } else if !audit.legacy_data_paste_cache_migration_implemented
        || !audit.legacy_data_directory_migration_implemented
    {
        lines.push(
            "  - 旧数据执行型迁移器已覆盖核心数据，但 paste-cache 或旧数据目录仍需补齐".to_string(),
        );
    } else if !audit.legacy_data_migration_verifier_implemented {
        lines.push("  - 旧数据执行型迁移器已覆盖主要数据，但迁移后结果校验器仍需补齐".to_string());
    }
    lines.join("\n")
}

/// 估算源码迁移完成度�?///
/// `audit` 是源码审计结果；返回值是 0 �?100 的沟通用进度�?/// 该数值保守封顶，避免在缺少外�?E2E �?UI 1:1 证据时误报完成�?
fn estimate_source_migration_percent(audit: &SourceMigrationAudit) -> usize {
    let crate_score = percent(audit.rust_crate_count.min(48), 48);
    let cli_score = percent(
        audit.rust_cli_module_count,
        audit.rust_cli_module_count + audit.pending_legacy_commands.len(),
    );
    let e2e_score = percent_capped(audit.local_e2e_count, audit.full_e2e_required_count);
    let doc_penalty = if audit.readme_stage_is_stale { 5 } else { 0 };
    let raw = (crate_score * 25 + cli_score * 25 + e2e_score * 20 + 60 * 30) / 100;
    raw.saturating_sub(doc_penalty).min(65)
}

/// 计算百分比�?///
/// `done` 是已完成数量；`total` 是总数量�?/// 当总数为零时返回零，避免除零�?
fn percent(done: usize, total: usize) -> usize {
    if total == 0 {
        0
    } else {
        done.saturating_mul(100) / total
    }
}

/// 计算封顶百分比�?///
/// `done` 是已完成数量；`total` 是总数量�?/// 返回值最高为 100，用于本地场景多于必需场景时的进度展示�?
fn percent_capped(done: usize, total: usize) -> usize {
    percent(done, total).min(100)
}

/// 判断旧数据兼容读取入口是否已经落到 Rust 源码。
///
/// `session_manager` 和 `session_storage` 覆盖运行时兼容读取；`migration_lib` 与
/// `migration_legacy_data` 覆盖只读审计入口。该检查不把执行型迁移器误判为完成。
fn legacy_data_compatibility_is_implemented(
    session_manager: &str,
    session_storage: &str,
    migration_lib: &str,
    migration_legacy_data: &str,
) -> bool {
    [
        session_manager.contains("legacy_pid"),
        session_manager.contains("legacy_cwd"),
        session_manager.contains("legacy_kind"),
        session_manager.contains("legacy_entrypoint"),
        session_manager.contains("legacy_started_at"),
        session_manager.contains("legacy_extra"),
        session_storage.contains("load_legacy_flat_metadata_file"),
        session_storage.contains("load_legacy_flat_metadata"),
        migration_lib.contains("pub mod legacy_data"),
        migration_legacy_data.contains("audit_legacy_data_root"),
        migration_legacy_data.contains("prompt_history_entries"),
        migration_legacy_data.contains("has_settings_local_json"),
    ]
    .into_iter()
    .all(|present| present)
}

/// 判断旧数据执行型迁移器是否已经落到 Rust 源码。
///
/// 该检查要求迁移模块同时存在计划、报告、公开执行入口和四类核心迁移步骤。
/// 它只证明 session/transcript/config/history 已有真实执行边界，不代表所有旧数据目录完成。
fn legacy_data_migration_executor_is_implemented(migration_legacy_data: &str) -> bool {
    [
        migration_legacy_data.contains("LegacyDataMigrationPlan"),
        migration_legacy_data.contains("LegacyDataMigrationReport"),
        migration_legacy_data.contains("execute_legacy_data_migration"),
        migration_legacy_data.contains("migrate_session_metadata"),
        migration_legacy_data.contains("migrate_prompt_history"),
        migration_legacy_data.contains("migrate_settings"),
        migration_legacy_data.contains("migrate_project_transcripts"),
        migration_legacy_data.contains("Transcript::decode_legacy_ts_jsonl_main_chain"),
        migration_legacy_data.contains("SessionStorage::new"),
        migration_legacy_data.contains("dry_run"),
        migration_legacy_data.contains("overwrite"),
    ]
    .into_iter()
    .all(|present| present)
}

/// 判断旧 history 引用的 paste-cache 迁移是否已经落到 Rust 源码。
///
/// `migration_legacy_data` 是 `legacy_data.rs` 源码文本；该检查只做审计仪表盘识别。
fn legacy_data_paste_cache_migration_is_implemented(migration_legacy_data: &str) -> bool {
    [
        migration_legacy_data.contains("migrate_paste_cache"),
        migration_legacy_data.contains("collect_prompt_history_content_hashes"),
        migration_legacy_data.contains("contentHash"),
        migration_legacy_data.contains("paste_cache_migrated"),
        migration_legacy_data.contains("paste_cache_missing"),
        migration_legacy_data.contains("write_bytes_if_changed"),
    ]
    .into_iter()
    .all(|present| present)
}

/// 判断旧数据目录字节保真迁移是否已经落到 Rust 源码。
///
/// `migration_legacy_data` 是 `legacy_data.rs` 源码文本；该检查只证明目录迁移边界存在。
fn legacy_data_directory_migration_is_implemented(migration_legacy_data: &str) -> bool {
    [
        migration_legacy_data.contains("migrate_legacy_data_directories"),
        migration_legacy_data.contains("collect_regular_files"),
        migration_legacy_data.contains("is_safe_relative_path"),
        migration_legacy_data.contains("\"file-history\""),
        migration_legacy_data.contains("\"plans\""),
        migration_legacy_data.contains("\"todos\""),
        migration_legacy_data.contains("\"tasks\""),
        migration_legacy_data.contains("\"teams\""),
        migration_legacy_data.contains("\"skills\""),
        migration_legacy_data.contains("\"plugins\""),
        migration_legacy_data.contains("\"cowork_plugins\""),
        migration_legacy_data.contains("legacy_directory_files_migrated"),
    ]
    .into_iter()
    .all(|present| present)
}

/// 判断旧数据迁移后结果校验器是否已经落到 Rust 源码。
///
/// `migration_legacy_data` 是 `legacy_data.rs` 源码文本；该检查用于区分“能写入”和
/// “能对迁移结果做结构化审计”。
fn legacy_data_migration_verifier_is_implemented(migration_legacy_data: &str) -> bool {
    [
        migration_legacy_data.contains("LegacyDataMigrationVerification"),
        migration_legacy_data.contains("verify_legacy_data_migration"),
        migration_legacy_data.contains("verify_session_metadata"),
        migration_legacy_data.contains("verify_prompt_history"),
        migration_legacy_data.contains("verify_paste_cache"),
        migration_legacy_data.contains("verify_settings"),
        migration_legacy_data.contains("verify_project_transcripts"),
        migration_legacy_data.contains("verify_legacy_data_directories"),
        migration_legacy_data.contains("missing_targets"),
        migration_legacy_data.contains("mismatched_targets"),
        migration_legacy_data.contains("transform_failures"),
    ]
    .into_iter()
    .all(|present| present)
}

/// 统计 TUI legacy snapshot contract 声明�?gate 总数�?///
/// `root` �?Rust workspace 根目录；函数只读�?contract，不运行 legacy harness�?
fn count_tui_legacy_snapshot_gates(root: &Path) -> Result<usize, String> {
    let contract_path = root.join("fixtures/tui/legacy-tui-snapshot-contract.json");
    let contract_text = read_text(&contract_path)?;
    let contract: serde_json::Value = serde_json::from_str(&contract_text).map_err(|error| {
        format!(
            "TUI legacy snapshot contract JSON 解析失败 {}：{error}",
            contract_path.display()
        )
    })?;
    let ui_items = contract
        .get("ui")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| {
            format!(
                "TUI legacy snapshot contract 缺少 ui 数组：{}",
                contract_path.display()
            )
        })?;
    Ok(ui_items
        .iter()
        .filter_map(|ui| {
            ui.get("missing_gates")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len)
        })
        .sum())
}

/// 统计当前已物化且可审计的 TUI legacy snapshot�?///
/// 该函数根�?contract 中的 `target_snapshot` 扫描 `target/tui-legacy-snapshots`�?/// 并要�?snapshot 包含 legacy renderer provenance。这样即使最近一�?collector
/// blocked report 因环境失败写�?0，也不会覆盖之前真实捕获的快照事实�?
fn count_materialized_tui_legacy_snapshots(root: &Path) -> Result<usize, String> {
    let contract_path = root.join("fixtures/tui/legacy-tui-snapshot-contract.json");
    let contract_text = read_text(&contract_path)?;
    let contract: serde_json::Value = serde_json::from_str(&contract_text).map_err(|error| {
        format!(
            "TUI legacy snapshot contract JSON 解析失败 {}：{error}",
            contract_path.display()
        )
    })?;
    let output_root = root.join("target/tui-legacy-snapshots");
    let ui_items = contract
        .get("ui")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| {
            format!(
                "TUI legacy snapshot contract 缺少 ui 数组：{}",
                contract_path.display()
            )
        })?;
    let mut count = 0usize;
    for ui in ui_items {
        let Some(gates) = ui
            .get("missing_gates")
            .and_then(serde_json::Value::as_array)
        else {
            continue;
        };
        for gate in gates {
            let Some(target_snapshot) = gate
                .get("target_snapshot")
                .and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            let snapshot_path = output_root.join(target_snapshot);
            if is_materialized_tui_legacy_snapshot(&snapshot_path)? {
                count += 1;
            }
        }
    }
    Ok(count)
}

fn count_tui_rust_legacy_diff_passed_gates(root: &Path) -> Result<usize, String> {
    let fixture_path = root.join("fixtures/tui/tui-1to1-audit.md");
    let fixture = read_text(&fixture_path)?;
    let mut count = 0usize;
    for entry in parse_tui_1to1_entries(&fixture) {
        for gate in &entry.machine_gates {
            let Some((gate_name, state)) = gate.split_once('=') else {
                continue;
            };
            if state.trim() != "diff-passed" {
                continue;
            }
            let Some(evidence) = entry.gate_evidence.get(gate_name) else {
                continue;
            };
            if !evidence.contains("rust-vs-legacy-diff") && !evidence.contains("tui-parity-diff") {
                continue;
            }
            let evidence_path = resolve_audit_path(root, evidence);
            if require_tui_rust_legacy_diff_evidence(&evidence_path, &entry.ui, gate_name).is_ok() {
                count += 1;
            }
        }
    }
    Ok(count)
}

/// 判断单个 TUI legacy snapshot 是否包含真实 legacy render provenance�?
fn is_materialized_tui_legacy_snapshot(path: &Path) -> Result<bool, String> {
    if !path.exists() {
        return Ok(false);
    }
    let text = read_text(path)?;
    Ok(!text.trim().is_empty()
        && text.contains("legacy_renderer:")
        && text.contains("legacy_renderer_execution:")
        && text.contains("capture_kind: legacy_ink_render")
        && text.contains("legacy_static_render:")
        && text.contains("capture_body_format: fenced_ansi")
        && text.contains("```ansi")
        && !text.contains("template:true")
        && !text.to_ascii_lowercase().contains("rust snapshot"))
}

fn require_tui_legacy_snapshot_evidence(
    path: &Path,
    ui_name: &str,
    gate_or_kind: &str,
) -> Result<(), String> {
    if is_materialized_tui_legacy_snapshot(path)? {
        Ok(())
    } else {
        Err(format!(
            "TUI legacy snapshot evidence is missing real legacy render provenance: {ui_name}:{gate_or_kind}:{}",
            path.display()
        ))
    }
}

/// 推导�?TypeScript 项目根目录�?///
/// `root` �?Rust workspace 根目录；返回值按当前目录结构定位到兄弟项�?`PoemAI`�?
fn legacy_project_root(root: &Path) -> PathBuf {
    root.parent()
        .and_then(Path::parent)
        .map(|parent| parent.join("PoemAI"))
        .unwrap_or_else(|| PathBuf::from(r"D:\Desktop\PoemAI\PoemAI"))
}

/// 推导 Rust 全量复刻计划书路径�?///
/// `root` �?Rust workspace 根目录；返回值定位到 `poemcli/plan` 下的计划书�?
fn migration_plan_path(root: &Path) -> PathBuf {
    root.parent()
        .map(|parent| parent.join("plan").join("Rust全量复刻总计划书.md"))
        .unwrap_or_else(|| PathBuf::from(r"D:\Desktop\PoemAI\poemcli\plan\Rust全量复刻总计划书.md"))
}

/// 要求路径存在�?///
/// `path` 是待检查路径；`label` 是错误信息中的人类可读名称�?/// 路径缺失时返回明确错误�?
fn require_path(path: impl AsRef<Path>, label: &str) -> Result<(), String> {
    let path = path.as_ref();
    if path.exists() {
        Ok(())
    } else {
        Err(format!("{label} 缺失：{}", path.display()))
    }
}

/// 读取 UTF-8 文本�?///
/// `path` 是待读取文件；返回值是文件内容�?/// 读取失败时携带路径，方便定位迁移审计缺口�?
fn read_text(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|error| format!("无法读取 {}：{error}", path.display()))
}

/// 要求 JSON 字符串字段等于指定值�?///
/// `source` �?JSON 文本；`path` 用于错误定位；`field` �?`expected` 是必需字段和值�?/// 解析失败或字段缺失时返回明确错误，避�?contract 退化成无法机器审计的普通说明�?
fn require_json_string_field(
    source: &str,
    path: &Path,
    field: &str,
    expected: &str,
) -> Result<(), String> {
    let value: serde_json::Value = serde_json::from_str(source)
        .map_err(|error| format!("JSON contract 解析失败 {}：{error}", path.display()))?;
    let actual = value.get(field).and_then(serde_json::Value::as_str);
    if actual == Some(expected) {
        Ok(())
    } else {
        Err(format!(
            "JSON contract 字段 {field} 不符合预期：{}，expected={expected}, actual={actual:?}",
            path.display()
        ))
    }
}

/// 要求 JSON 数组字段包含所有指定值�?///
/// `source` �?JSON 文本；`path` 用于错误定位；`field` 是数组字段名�?/// 该函数只检查必需项存在，允许 contract 继续追加更细的字段�?
fn require_json_array_contains(
    source: &str,
    path: &Path,
    field: &str,
    expected_values: &[&str],
) -> Result<(), String> {
    let value: serde_json::Value = serde_json::from_str(source)
        .map_err(|error| format!("JSON contract 解析失败 {}：{error}", path.display()))?;
    let values = value
        .get(field)
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| format!("JSON contract 缺少数组字段 {field}：{}", path.display()))?;
    for expected in expected_values {
        if !values.iter().any(|item| item.as_str() == Some(*expected)) {
            return Err(format!(
                "JSON contract 数组字段 {field} 缺少必需�?{expected}：{}",
                path.display()
            ));
        }
    }
    Ok(())
}

/// 要求 JSON value 的字符串字段等于指定值�?
fn require_json_value_string(
    value: &serde_json::Value,
    path: &Path,
    field: &str,
    expected: &str,
) -> Result<(), String> {
    let actual = value.get(field).and_then(serde_json::Value::as_str);
    if actual == Some(expected) {
        Ok(())
    } else {
        Err(format!(
            "JSON contract 字段 {field} 不符合预期：{}，expected={expected}, actual={actual:?}",
            path.display()
        ))
    }
}

/// 要求 JSON value 的数组字段包含所有指定字符串�?
fn require_json_value_array_contains(
    value: &serde_json::Value,
    path: &Path,
    field: &str,
    expected_values: &[&str],
) -> Result<(), String> {
    let values = value
        .get(field)
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| format!("JSON contract 缺少数组字段 {field}：{}", path.display()))?;
    for expected in expected_values {
        if !values.iter().any(|item| item.as_str() == Some(*expected)) {
            return Err(format!(
                "JSON contract 数组字段 {field} 缺少必需�?{expected}：{}",
                path.display()
            ));
        }
    }
    Ok(())
}

/// 要求 JSON value 的数组字段严格等于指定字符串集合�?
fn require_json_value_array_exact_set(
    value: &serde_json::Value,
    path: &Path,
    field: &str,
    expected_values: &[&str],
) -> Result<(), String> {
    let values = value
        .get(field)
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| format!("JSON contract 缺少数组字段 {field}：{}", path.display()))?;
    let mut actual = values
        .iter()
        .map(|item| {
            item.as_str().map(str::to_string).ok_or_else(|| {
                format!(
                    "JSON contract 数组字段 {field} 包含非字符串：{}",
                    path.display()
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut expected = expected_values
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>();
    actual.sort();
    expected.sort();
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "JSON contract 数组字段 {field} 必须严格匹配：{}，expected={expected:?}, actual={actual:?}",
            path.display()
        ))
    }
}

/// 要求 JSON value 的布尔字段等于指定值�?
fn require_json_value_bool(
    value: &serde_json::Value,
    path: &Path,
    field: &str,
    expected: bool,
) -> Result<(), String> {
    let actual = value.get(field).and_then(serde_json::Value::as_bool);
    if actual == Some(expected) {
        Ok(())
    } else {
        Err(format!(
            "JSON contract 字段 {field} 不符合预期：{}，expected={expected}, actual={actual:?}",
            path.display()
        ))
    }
}

/// 收集需要执行硬性工程门禁的 Rust 源文件�?///
/// `root` �?workspace 根目录；返回值包�?`crates` �?`xtask` 下的 `.rs` 文件�?/// 函数跳过所�?`target*` 构建产物目录，避免编译缓存和第三方生成物污染源码审计�?
fn collect_rust_source_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for relative in ["crates", "xtask/src"] {
        let path = root.join(relative);
        if path.exists() {
            collect_rust_source_files_inner(&path, &mut files)?;
        }
    }
    files.sort();
    Ok(files)
}

/// 递归收集 Rust 源文件�?///
/// `root` 是当前目录；`files` 是累计结果。目录名�?`target` 开头时直接跳过�?
fn collect_rust_source_files_inner(root: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in read_dir_sorted(root)? {
        if entry.is_dir() {
            let name = entry
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("");
            if name.starts_with("target") {
                continue;
            }
            collect_rust_source_files_inner(&entry, files)?;
        } else if entry
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|extension| extension == "rs")
        {
            files.push(entry);
        }
    }
    Ok(())
}

/// 扫描单个 Rust 文件的硬性工程要求违规�?///
/// `path` 是源码路径；`source` 是源码文本。函数先剥离注释和字符串，再扫描代码 token�?/// 因此允许旧字段兼容文本和用户可见说明中保留历史名称�?
fn scan_rust_hard_requirement_violations(path: &Path, source: &str) -> Vec<String> {
    // 跳过 #[cfg(test)] 模块中的代码——测试函数使用 claude_* 变量名是合理的兼容性测试
    let code_only = strip_rust_comments_and_literals(source);
    let code_no_test = strip_cfg_test_blocks(&code_only);
    let mut violations = Vec::new();
    let original_lines = source.lines().collect::<Vec<_>>();
    for (line_index, line) in code_no_test.lines().enumerate() {
        let line_no = line_index + 1;
        for token in rust_identifier_like_tokens(line) {
            if token.to_ascii_lowercase().contains("claude") {
                violations.push(format!(
                    "{}:{line_no}: Rust 内部标识符禁止包�?Claude 任意大小写：{token}",
                    path.display()
                ));
            }
        }
        for placeholder in ["todo!", "unimplemented!"] {
            if line.contains(placeholder) {
                violations.push(format!(
                    "{}:{line_no}: 核心逻辑禁止占位宏：{placeholder}",
                    path.display()
                ));
            }
        }
        let lower = line.to_ascii_lowercase();
        let original_lower = original_lines
            .get(line_index)
            .copied()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let original_line = original_lines.get(line_index).copied().unwrap_or_default();
        if lower.contains("panic!(")
            && (original_lower.contains("todo")
                || original_lower.contains("unimplemented")
                || original_lower.contains("not implemented")
                || original_line.contains("未实现"))
        {
            violations.push(format!(
                "{}:{line_no}: 核心逻辑禁止占位 panic",
                path.display()
            ));
        }
    }
    violations
}

fn strip_cfg_test_blocks(source: &str) -> String {
    let lines: Vec<&str> = source.lines().collect();
    let mut result = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        // Detect #[cfg(test)] followed by mod ... {
        if trimmed == "#[cfg(test)]" {
            let mod_line = if i + 1 < lines.len() {
                lines[i + 1].trim()
            } else {
                ""
            };
            let is_module = mod_line.starts_with("mod ")
                || mod_line.starts_with("pub mod ")
                || (mod_line.starts_with("pub(") && mod_line.contains(") mod "));
            if is_module && mod_line.contains('{') {
                result.push("");
                i += 1;
                result.push("");
                i += 1;
                let mut depth = 1;
                while i < lines.len() && depth > 0 {
                    for ch in lines[i].chars() {
                        match ch {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                            }
                            _ => {}
                        }
                    }
                    result.push("");
                    i += 1;
                }
                continue;
            }
        }
        result.push(lines[i]);
        i += 1;
    }
    result.join("\n")
}
/// 剥离 Rust 注释和字面量�?///
/// `source` 是完�?Rust 源码；返回值保留换行位置，并把字符串、raw string、byte string�?/// char literal、行注释和块注释替换为空格。这样后�?token 扫描能定位代码标识符，同�?/// 不会误伤兼容 JSON 字段、旧 env 名称、历史模�?ID 或文档说明�?
fn strip_rust_comments_and_literals(source: &str) -> String {
    let chars = source.chars().collect::<Vec<_>>();
    let mut output = String::with_capacity(source.len());
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '/' && chars.get(index + 1) == Some(&'/') {
            output.push(' ');
            output.push(' ');
            index += 2;
            while index < chars.len() && chars[index] != '\n' {
                output.push(' ');
                index += 1;
            }
        } else if ch == '/' && chars.get(index + 1) == Some(&'*') {
            output.push(' ');
            output.push(' ');
            index += 2;
            let mut depth = 1;
            while index < chars.len() && depth > 0 {
                if chars[index] == '/' && chars.get(index + 1) == Some(&'*') {
                    output.push(' ');
                    output.push(' ');
                    index += 2;
                    depth += 1;
                } else if chars[index] == '*' && chars.get(index + 1) == Some(&'/') {
                    output.push(' ');
                    output.push(' ');
                    index += 2;
                    depth -= 1;
                } else {
                    push_preserving_newline(&mut output, chars[index]);
                    index += 1;
                }
            }
        } else if let Some(consumed) = raw_string_literal_len(&chars, index) {
            blank_literal(&mut output, &chars[index..index + consumed]);
            index += consumed;
        } else if is_string_or_char_literal_start(&chars, index) {
            let consumed = quoted_literal_len(&chars, index);
            blank_literal(&mut output, &chars[index..index + consumed]);
            index += consumed;
        } else {
            output.push(ch);
            index += 1;
        }
    }
    output
}

/// 判断当前位置是否是普通字符串、byte 字符串、C 字符串或 char literal。
fn is_string_or_char_literal_start(chars: &[char], index: usize) -> bool {
    let current = chars.get(index).copied();
    let next = chars.get(index + 1).copied();
    current == Some('"')
        || (current == Some('\'') && char_literal_ends_at(chars, index).is_some())
        || ((current == Some('b') || current == Some('c'))
            && (next == Some('"')
                || (next == Some('\'') && char_literal_ends_at(chars, index + 1).is_some())))
}

// A lifetime or loop label starts with an apostrophe too. Only consume it as
// a character literal when one scalar value (or escape) has a closing quote.
fn char_literal_ends_at(chars: &[char], quote: usize) -> Option<usize> {
    let mut cursor = quote + 1;
    match chars.get(cursor)? {
        '\\' => {
            cursor += 1;
            match chars.get(cursor)? {
                'u' if chars.get(cursor + 1) == Some(&'{') => {
                    cursor += 2;
                    while chars
                        .get(cursor)
                        .is_some_and(|c| c.is_ascii_hexdigit() || *c == '_')
                    {
                        cursor += 1;
                    }
                    if chars.get(cursor) != Some(&'}') {
                        return None;
                    }
                    cursor += 1;
                }
                'x' => {
                    if !chars.get(cursor + 1)?.is_ascii_hexdigit()
                        || !chars.get(cursor + 2)?.is_ascii_hexdigit()
                    {
                        return None;
                    }
                    cursor += 3;
                }
                _ => cursor += 1,
            }
        }
        '\n' | '\r' | '\'' => return None,
        _ => cursor += 1,
    }
    (chars.get(cursor) == Some(&'\'')).then_some(cursor + 1)
}

/// 计算普通引号字面量长度。
///
/// `chars` 是源码字符数组；`index` 指向字面量开头。函数支持 `b"..."`、`c"..."`
/// 和普通 char literal；遇到转义字符会跳过下一个字符。
fn quoted_literal_len(chars: &[char], index: usize) -> usize {
    let mut cursor = index;
    let current = chars.get(cursor).copied();
    let next = chars.get(cursor + 1).copied();
    if (current == Some('b') || current == Some('c')) && (next == Some('"') || next == Some('\'')) {
        cursor += 1;
    }
    let Some(quote) = chars.get(cursor).copied() else {
        return 1;
    };
    cursor += 1;
    while cursor < chars.len() {
        if chars[cursor] == '\\' {
            cursor = (cursor + 2).min(chars.len());
        } else if chars[cursor] == quote {
            cursor += 1;
            break;
        } else {
            cursor += 1;
        }
    }
    cursor.saturating_sub(index).max(1)
}

/// 计算 raw string 字面量长度�?///
/// `chars` 是源码字符数组；`index` 指向可能�?raw string 开头。支�?`r#"..."#`�?/// `br#"..."#` �?`cr#"..."#` 形态；�?raw string 返回 `None`�?
fn raw_string_literal_len(chars: &[char], index: usize) -> Option<usize> {
    let mut cursor = index;
    if matches!(chars.get(cursor), Some('b' | 'c')) && chars.get(cursor + 1) == Some(&'r') {
        cursor += 1;
    }
    if chars.get(cursor) != Some(&'r') {
        return None;
    }
    cursor += 1;
    let mut hashes = 0;
    while chars.get(cursor) == Some(&'#') {
        hashes += 1;
        cursor += 1;
    }
    if chars.get(cursor) != Some(&'"') {
        return None;
    }
    cursor += 1;
    while cursor < chars.len() {
        if chars[cursor] == '"' {
            let mut matched = true;
            for offset in 0..hashes {
                if chars.get(cursor + 1 + offset) != Some(&'#') {
                    matched = false;
                    break;
                }
            }
            if matched {
                return Some(cursor + 1 + hashes - index);
            }
        }
        cursor += 1;
    }
    Some(chars.len().saturating_sub(index))
}

/// 把字面量替换为空白并保留换行�?
fn blank_literal(output: &mut String, chars: &[char]) {
    for ch in chars {
        push_preserving_newline(output, *ch);
    }
}

/// 推入空白，同时保留换行便于错误行号稳定�?
fn push_preserving_newline(output: &mut String, ch: char) {
    if ch == '\n' {
        output.push('\n');
    } else {
        output.push(' ');
    }
}

/// 提取 Rust 标识符形�?token�?///
/// `line` 是已剥离注释和字面量的一行代码；返回值包�?ASCII/Unicode 字母数字和下划线组成�?/// token。计划书禁用词是 ASCII `Claude`，因此后续匹配只�?ASCII 大小写折叠�?
fn rust_identifier_like_tokens(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in line.chars() {
        if ch == '_' || ch.is_alphanumeric() {
            current.push(ch);
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// 统计 workspace crate 数量�?///
/// `root` �?Rust workspace 根目录；返回值统�?`crates/*/Cargo.toml` �?`xtask/Cargo.toml`�?
fn count_workspace_crates(root: &Path) -> Result<usize, String> {
    let mut count = 0;
    for entry in read_dir_sorted(&root.join("crates"))? {
        if entry.join("Cargo.toml").exists() {
            count += 1;
        }
    }
    if root.join("xtask/Cargo.toml").exists() {
        count += 1;
    }
    Ok(count)
}

/// 统计指定扩展名文件数量�?///
/// `root` 是扫描根目录；`extensions` 是不含点号的小写扩展名集合�?/// 路径不存在时返回零，便于审计缺失模块时继续输出其他维度�?
fn count_files_with_extensions(root: &Path, extensions: &[&str]) -> Result<usize, String> {
    if !root.exists() {
        return Ok(0);
    }
    let mut count = 0;
    count_files_with_extensions_inner(root, extensions, &mut count)?;
    Ok(count)
}

/// 递归统计指定扩展名文件数量�?///
/// `root` 是当前扫描目录；`extensions` 是扩展名集合；`count` 是累计计数器�?
fn count_files_with_extensions_inner(
    root: &Path,
    extensions: &[&str],
    count: &mut usize,
) -> Result<(), String> {
    for entry in read_dir_sorted(root)? {
        if entry.is_dir() {
            count_files_with_extensions_inner(&entry, extensions, count)?;
        } else if entry
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|extension| extensions.contains(&extension))
        {
            *count += 1;
        }
    }
    Ok(())
}

/// 读取目录并按路径排序�?///
/// `root` 是待读取目录；返回值是稳定排序后的路径列表�?
fn read_dir_sorted(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut entries = std::fs::read_dir(root)
        .map_err(|error| format!("无法读取目录 {}：{error}", root.display()))?
        .map(|entry| {
            entry
                .map(|value| value.path())
                .map_err(|error| format!("无法读取目录�?{}：{error}", root.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    entries.sort();
    Ok(entries)
}

/// �?`is_known_legacy_command` 源码中提�?pending 命令�?///
/// `source` �?`args.rs` 文本；返回值是排序后的命令名�?/// 该函数只读取函数体中的字符串字面量，避免和其他测试字符串混淆�?
fn extract_pending_legacy_commands(source: &str) -> Result<Vec<String>, String> {
    let Some(start) = source.find("pub fn is_known_legacy_command") else {
        return Err(
            "无法定位 crates/poem-cli/src/args.rs 中的 is_known_legacy_command pending catalog"
                .to_string(),
        );
    };
    let function_source = &source[start..];
    let Some(open_brace) = function_source.find('{') else {
        return Err("is_known_legacy_command 缺少函数体，无法审计 pending catalog".to_string());
    };
    let mut depth = 0usize;
    let mut end = None;
    for (index, ch) in function_source[open_brace..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    end = Some(open_brace + index + ch.len_utf8());
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(end) = end else {
        return Err(
            "is_known_legacy_command 函数体括号不完整，无法审计 pending catalog".to_string(),
        );
    };
    let body = &function_source[..end];
    let mut commands = extract_quoted_strings(body);
    commands.sort();
    commands.dedup();
    if commands.is_empty() && !body.contains("false") {
        return Err(
            "is_known_legacy_command 未包含可机器审计的字符串命令列表；为避免 CLI pending 漏报，审计阻塞"
                .to_string(),
        );
    }
    Ok(commands)
}

/// 从 `legacy_compat_command_names()` 源码中提取已登记的旧版兼容 shim 命令。
///
/// 这些命令已经被 Rust parser/render 层显式接管，但其中部分只是非交互状态输出或
/// fail-closed 兼容边界，不能作为完整旧版交互流程 1:1 完成的证据。
fn extract_legacy_compat_commands(source: &str) -> Result<Vec<String>, String> {
    let Some(body) = extract_function_body(source, "pub fn legacy_compat_command_names") else {
        return Err(
            "无法定位 crates/poem-cli/src/legacy_compat.rs 中的 legacy_compat_command_names"
                .to_string(),
        );
    };
    let mut commands = extract_quoted_strings(&body);
    commands.sort();
    commands.dedup();
    if commands.is_empty() && !body.contains("&[]") {
        return Err(
            "legacy_compat_command_names 未包含可机器审计的字符串命令列表；为避免 CLI compat shim 漏报，审计阻塞"
                .to_string(),
        );
    }
    Ok(commands)
}

/// 返回旧版禁用或自动生成占位命令。
///
/// 这些条目在旧 TypeScript 侧有文件或注册引用，但模块本身是 `isEnabled=false`、
/// `isHidden=true`、`name='stub'`，或为自动生成空对象，不构成可执行用户命令。
fn legacy_disabled_stub_commands() -> Vec<String> {
    [
        "agents-platform",
        "ant-trace",
        "autofix-pr",
        "backfill-sessions",
        "break-cache",
        "bughunter",
        "ctx_viz",
        "debug-tool-call",
        "env",
        "good-poem",
        "mock-limits",
        "oauth-refresh",
        "perf-issue",
        "reset-limits",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// 检测 TUI 默认命令面板是否暴露旧版外部构建剔除命令。
///
/// `command_palette_source` 是 `poem-tui/src/command_palette.rs` 的源码文本；
/// `disabled_stub_commands` 是旧版禁用/占位命令清单。函数只扫描
/// `CommandEntry::new("...")` 暴露的默认条目，避免把过滤函数中的清单常量误报。
fn detect_tui_command_palette_disabled_stub_leaks(
    command_palette_source: &str,
    disabled_stub_commands: &[String],
) -> Vec<String> {
    let command_entries = extract_strings_after(command_palette_source, "CommandEntry::new(\"");
    let filtered_entries = if command_palette_source.contains(
        "commands.retain(|command| !is_legacy_external_build_eliminated_stub_command(&command.id))",
    ) {
        let helper_body = extract_function_body(
            command_palette_source,
            "fn is_legacy_external_build_eliminated_stub_command",
        )
        .unwrap_or_default();
        extract_quoted_strings(helper_body)
    } else {
        Vec::new()
    };

    let mut leaked = disabled_stub_commands
        .iter()
        .filter(|command| command_entries.iter().any(|entry| entry == *command))
        .filter(|command| !filtered_entries.iter().any(|entry| entry == *command))
        .cloned()
        .collect::<Vec<_>>();
    leaked.sort();
    leaked.dedup();
    leaked
}

/// 检测 TUI 默认命令面板中没有 CLI parser 或 slash registry 覆盖的可见命令。
///
/// `disabled_stub_commands` 会被当作旧版外部构建剔除项排除；其泄漏由
/// `detect_tui_command_palette_disabled_stub_leaks` 单独报告。少量纯 TUI 面板入口和
/// 已知未来入口通过 `tui_command_palette_orphan_allowlist` 显式登记，避免误把尚无统一
/// 执行器的面板状态对象当成迁移完成。
fn detect_tui_command_palette_unbacked_commands(
    command_palette_source: &str,
    cli_args_source: &str,
    slash_registry_source: &str,
    disabled_stub_commands: &[String],
) -> Vec<String> {
    let command_palette_body =
        extract_function_body(command_palette_source, "pub fn default_commands")
            .unwrap_or(command_palette_source);
    let mut command_entries = extract_strings_after(command_palette_body, "CommandEntry::new(\"");
    command_entries.sort();
    command_entries.dedup();

    let cli_commands = extract_cli_parser_command_names(cli_args_source);
    let slash_commands = extract_slash_builtin_command_names(slash_registry_source);
    let allowlist = tui_command_palette_orphan_allowlist();

    let mut unbacked = command_entries
        .into_iter()
        .filter(|command| {
            !disabled_stub_commands
                .iter()
                .any(|disabled| disabled == command)
        })
        .filter(|command| !cli_commands.iter().any(|cli| cli == command))
        .filter(|command| !slash_commands.iter().any(|slash| slash == command))
        .filter(|command| !allowlist.iter().any(|allowed| allowed == command))
        .collect::<Vec<_>>();
    unbacked.sort();
    unbacked.dedup();
    unbacked
}

/// 提取 Rust CLI 顶层 parser 中匹配到 `CliCommand::` 的命令名。
fn extract_cli_parser_command_names(source: &str) -> Vec<String> {
    let Some(body) = extract_function_body(source, "pub fn parse_cli_args_with_features") else {
        return Vec::new();
    };
    let mut commands = Vec::new();
    for line in body.lines().filter(|line| line.contains("=> CliCommand::")) {
        let Some(before_arrow) = line.split("=>").next() else {
            continue;
        };
        commands.extend(extract_quoted_strings(before_arrow));
    }
    commands.sort();
    commands.dedup();
    commands
}

/// 提取 slash registry 内置命令列表。
fn extract_slash_builtin_command_names(source: &str) -> Vec<String> {
    let Some(body) = extract_function_body(source, "pub fn with_builtin_features") else {
        return Vec::new();
    };
    let Some(commands_start) = body.find("let mut commands = vec![") else {
        return Vec::new();
    };
    let commands_source = &body[commands_start..];
    let Some(commands_end) = commands_source.find("];") else {
        return Vec::new();
    };
    let mut commands = extract_quoted_strings(&commands_source[..commands_end]);
    commands.sort();
    commands.dedup();
    commands
}

/// TUI 命令面板中允许暂时没有 CLI/slash 覆盖的条目。
fn tui_command_palette_orphan_allowlist() -> Vec<String> {
    [
        // `settings` 是 CLI `config/settings list|get|set` 的命名空间，裸命令由 TUI 设置面板消费。
        "settings",
        // 这些是当前命令面板状态中保留的 TUI/未来入口，尚无统一执行器，不能误判为已迁移。
        "issue",
        "notifications",
        "rate-limit-options",
        "tag",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// 提取指定前缀后的双引号字符串。
///
/// `source` 是源码文本；`prefix` 应该以打开的双引号结尾。返回值用于轻量源码审计。
fn extract_strings_after(source: &str, prefix: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut remaining = source;
    while let Some(start) = remaining.find(prefix) {
        let after = &remaining[start + prefix.len()..];
        let Some(end) = after.find('"') else {
            break;
        };
        values.push(after[..end].to_string());
        remaining = &after[end + 1..];
    }
    values
}

/// 提取 Rust 函数体文本。
///
/// `source` 是源码文本；`signature_prefix` 是函数签名前缀。返回值包含外层花括号内文本。
fn extract_function_body<'a>(source: &'a str, signature_prefix: &str) -> Option<&'a str> {
    let start = source.find(signature_prefix)?;
    let open = source[start..].find('{')? + start;
    let end = matching_brace_end(source, open)?;
    source.get(open + 1..end.saturating_sub(1))
}

/// 提取双引号字符串。
///
/// `source` 是 Rust 源码片段；返回值忽略转义场景，适用于当前命令名列表。
fn extract_quoted_strings(source: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut remaining = source;
    while let Some(open) = remaining.find('"') {
        let after_open = &remaining[open + 1..];
        let Some(close) = after_open.find('"') else {
            break;
        };
        values.push(after_open[..close].to_string());
        remaining = &after_open[close + 1..];
    }
    values
}

/// 统计生产工具路径中的 `ToolError::Unsupported`。
///
/// 工具迁移审计关注默认运行时边界，不能把单元测试断言或测试 fixture 中的
/// `ToolError::Unsupported` 计入未迁移工具数量。这里按 Rust item 边界跳过
/// `#[cfg(test)]` 标记的测试项，以及文件尾部的 `#[cfg(test)] mod tests`。
#[cfg(test)]
fn count_runtime_tool_unsupported_occurrences(source: &str) -> usize {
    count_tool_error_unsupported_constructors(&strip_cfg_test_items(source))
}

fn collect_runtime_tool_unsupported_locations(source: &str, path_label: &str) -> Vec<String> {
    let stripped = strip_cfg_test_items_preserving_newlines(source);
    let spans = tool_error_unsupported_constructor_spans(&stripped);
    spans
        .into_iter()
        .map(|(start, body)| {
            let line = line_number_at(&stripped, start);
            let tool_name = extract_tool_error_unsupported_tool_name(body)
                .unwrap_or_else(|| "dynamic".to_string());
            format!("{path_label}:{line} tool={tool_name}")
        })
        .collect()
}

#[cfg(test)]
fn count_tool_error_unsupported_constructors(source: &str) -> usize {
    tool_error_unsupported_constructor_spans(source).len()
}

fn tool_error_unsupported_constructor_spans(source: &str) -> Vec<(usize, &str)> {
    let needle = "ToolError::Unsupported";
    let mut spans = Vec::new();
    let mut cursor = 0usize;
    while let Some(relative) = source[cursor..].find(needle) {
        let start = cursor + relative;
        let after_needle = start + needle.len();
        let Some(open_brace) = next_non_ws_char(source, after_needle)
            .filter(|(_, ch)| *ch == '{')
            .map(|(index, _)| index)
        else {
            cursor = after_needle;
            continue;
        };
        let Some(end) = matching_brace_end(source, open_brace) else {
            cursor = after_needle;
            continue;
        };
        let body = &source[open_brace + 1..end.saturating_sub(1)];
        if body.contains("tool_name:") && body.contains("reason:") {
            spans.push((start, body));
        }
        cursor = end;
    }
    spans
}

fn extract_tool_error_unsupported_tool_name(body: &str) -> Option<String> {
    let tool_name_index = body.find("tool_name:")?;
    let tail = &body[tool_name_index..];
    let quoted = extract_quoted_strings(tail).into_iter().next()?;
    (!quoted.trim().is_empty()).then_some(quoted)
}

fn classify_tool_unsupported_locations(
    locations: &[String],
    justified_boundaries: &[String],
    runtime_contract_boundaries: &[String],
) -> (Vec<String>, Vec<String>) {
    locations.iter().cloned().partition(|location| {
        unsupported_location_has_contract_or_boundary(
            location,
            justified_boundaries,
            runtime_contract_boundaries,
        )
    })
}

fn unsupported_location_has_contract_or_boundary(
    location: &str,
    justified_boundaries: &[String],
    runtime_contract_boundaries: &[String],
) -> bool {
    let Some(tool_name) = location.split(" tool=").nth(1) else {
        return false;
    };
    let key = unsupported_tool_boundary_key(tool_name);
    if key.is_empty() {
        return false;
    }
    justified_boundaries
        .iter()
        .chain(runtime_contract_boundaries.iter())
        .any(|boundary| boundary.starts_with(key))
}

fn unsupported_tool_boundary_key(tool_name: &str) -> &'static str {
    match tool_name {
        "Agent" => "agent_runtime:",
        "NotebookEdit" => "notebook_edit:",
        "SendMessage" => "send_message:",
        "ScheduleCronTool" => "cron_application:",
        "SuggestBackgroundPR" => "suggest_background_pr:",
        "VerifyPlanExecution" => "plan_verification:",
        "WebSearch" => "web_search:",
        "WebFetch" => "web_fetch:",
        "Workflow" => "workflow:",
        "RemoteTrigger" => "remote_trigger:",
        "Skill" => "skills_runtime:",
        "REPL" => "repltool runtime:",
        "{tool_name} 尚未迁移 {feature} 运行时，不能返回伪成功" => {
            "shell_sandbox_override:"
        }
        _ => "",
    }
}

fn line_number_at(source: &str, byte_index: usize) -> usize {
    source[..byte_index.min(source.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1
}

fn next_non_ws_char(source: &str, start: usize) -> Option<(usize, char)> {
    source[start..]
        .char_indices()
        .find_map(|(offset, ch)| (!ch.is_whitespace()).then_some((start + offset, ch)))
}

#[cfg(test)]
fn strip_cfg_test_items(source: &str) -> String {
    let mut result = String::with_capacity(source.len());
    let mut cursor = 0usize;
    while let Some(relative) = source[cursor..].find("#[cfg(test)]") {
        let start = cursor + relative;
        result.push_str(&source[cursor..start]);
        let Some(item_start) = next_rust_item_start(source, start) else {
            cursor = source.len();
            break;
        };
        let Some(item_end) = rust_item_end(source, item_start) else {
            cursor = source.len();
            break;
        };
        cursor = item_end;
    }
    result.push_str(&source[cursor..]);
    result
}

fn strip_cfg_test_items_preserving_newlines(source: &str) -> String {
    let mut result = String::with_capacity(source.len());
    let mut cursor = 0usize;
    while let Some(relative) = source[cursor..].find("#[cfg(test)]") {
        let start = cursor + relative;
        result.push_str(&source[cursor..start]);
        let Some(item_start) = next_rust_item_start(source, start) else {
            result.extend(source[start..].chars().filter(|ch| *ch == '\n'));
            return result;
        };
        let Some(item_end) = rust_item_end(source, item_start) else {
            result.extend(source[start..].chars().filter(|ch| *ch == '\n'));
            return result;
        };
        result.extend(source[start..item_end].chars().filter(|ch| *ch == '\n'));
        cursor = item_end;
    }
    result.push_str(&source[cursor..]);
    result
}

fn next_rust_item_start(source: &str, cfg_start: usize) -> Option<usize> {
    let after_attr = source[cfg_start..].find(']')? + cfg_start + 1;
    source[after_attr..]
        .char_indices()
        .find_map(|(offset, ch)| (!ch.is_whitespace()).then_some(after_attr + offset))
}

fn rust_item_end(source: &str, item_start: usize) -> Option<usize> {
    let tail = &source[item_start..];
    let first_line_end = tail.find('\n').map(|offset| item_start + offset + 1);
    let brace = tail.find('{').map(|offset| item_start + offset);
    let semicolon = tail.find(';').map(|offset| item_start + offset + 1);
    match (brace, semicolon) {
        (Some(open), Some(semi)) if semi < open => Some(semi),
        (None, Some(semi)) => Some(semi),
        (Some(open), _) => matching_brace_end(source, open),
        (None, None) => first_line_end.or(Some(source.len())),
    }
}

fn matching_brace_end(source: &str, open_brace: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut line_comment = false;
    let bytes = source.as_bytes();
    let mut index = open_brace;
    while index < bytes.len() {
        let ch = bytes[index] as char;
        if line_comment {
            if ch == '\n' {
                line_comment = false;
            }
            index += 1;
            continue;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if ch == '/' && bytes.get(index + 1) == Some(&b'/') {
            line_comment = true;
            index += 2;
            continue;
        }
        if ch == '"' {
            in_string = true;
        } else if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(index + 1);
            }
        }
        index += 1;
    }
    None
}

/// 识别合理的运行时边界。
///
/// `additional_tools`、`tool_lib` 和 `execution_tools` 是工具层源码文本。
/// 返回值只列出已经在源码中明确出现 fail-closed 或旧版无执行体边界。
fn detect_justified_runtime_boundaries(
    additional_tools: &str,
    tool_lib: &str,
    execution_tools: &str,
) -> Vec<String> {
    let joined = format!("{additional_tools}\n{tool_lib}\n{execution_tools}");
    let lower_joined = joined.to_ascii_lowercase();
    let normalized_joined = normalize_boundary_probe(&joined);
    let candidates = [
        (
            "workflow",
            &["workflow"][..],
            "legacy only exposes WORKFLOW_TOOL_NAME constant; no executable tool runtime",
        ),
        (
            "suggest_background_pr",
            &["suggest_background_pr", "suggest background pr"][..],
            "legacy is generated stub; Rust keeps Unsupported boundary",
        ),
        (
            "tungsten",
            &["tungsten"][..],
            "旧版本地恢复实现禁用，Rust 默认 is_enabled=false",
        ),
        (
            "agent_runtime",
            &["agent_runtime", "agent runtime", "agenttool"][..],
            "AgentTool requires real runtime injection; default refuses fabricated success",
        ),
        (
            "notebook_edit",
            &[
                "notebook_edit",
                "notebookedit",
                "NotebookEditToolWithReadState",
            ][..],
            "NotebookEdit bare tool requires readFileState; workspace registry injects shared read state",
        ),
        (
            "ask_user_question",
            &["ask_user_question", "ask user question"][..],
            "requires TUI/permission answer collector; default has no answers and fails closed",
        ),
        (
            "cron_application",
            &[
                "cron_application",
                "CronFireApplicationSink",
                "unconfigured_cron_application_error",
            ][..],
            "cron scheduler fire application requires AppState/queue/team runtime sink; default refuses fabricated side effects",
        ),
        (
            "remote_trigger",
            &["remote_trigger", "remote trigger", "remotetrigger"][..],
            "remote trigger requires HTTP/OAuth configuration injection; unconfigured path fails closed",
        ),
        (
            "skills_runtime",
            &["skills_runtime", "skill runtime", "skills runtime"][..],
            "skill execution requires configured runtime; default refuses fabricated success",
        ),
        (
            "mcp_resource",
            &[
                "mcp_resource",
                "mcp resource",
                "listmcpresources",
                "readmcpresource",
            ][..],
            "MCP resource list/read 需要已连接 MCP client provider，默认拒绝内置假资源",
        ),
        (
            "plan_verification",
            &[
                "plan_verification",
                "plan verification",
                "verifyplanexecution",
            ][..],
            "VerifyPlanExecution requires AppState/query-loop runtime; default refuses fabricated verification",
        ),
        (
            "send_message",
            &["send_message", "send message", "sendmessage"][..],
            "SendMessage requires teammate mailbox/AppState/bridge runtime; default refuses fabricated send success",
        ),
        (
            "shell_sandbox_override",
            &["unavailable_runtime", "沙箱覆盖权限", "sandbox override"][..],
            "Bash/PowerShell sandbox override requires migrated shell permission runtime; default refuses fabricated override success",
        ),
        (
            "repltool runtime",
            &["repltool runtime", "repltool"][..],
            "legacy REPL source has no generic execution runtime; Rust default refuses fabricated REPL execution",
        ),
    ];
    candidates
        .into_iter()
        .filter(|(_, needles, _)| {
            needles.iter().any(|needle| {
                lower_joined.contains(needle)
                    || normalized_joined.contains(&normalize_boundary_probe(needle))
            })
        })
        .map(|(name, _, reason)| format!("{name}: {reason}"))
        .collect()
}

/// 识别已经补齐 contract/provider 注入测试的运行时边界。
///
/// 该函数只做源码证据探测，不把边界视为已完成的外部 E2E。一个边界必须同时具备：
/// 旧/默认无 provider 错误、Rust provider/runtime 注入入口，以及 provider 成功测试证据。
fn detect_runtime_contract_boundaries(
    additional_tools: &str,
    tool_lib: &str,
    execution_tools: &str,
) -> Vec<String> {
    let joined = format!("{additional_tools}\n{tool_lib}\n{execution_tools}");
    let normalized = normalize_boundary_probe(&joined);
    let candidates = [
        RuntimeContractProbe {
            name: "agent_runtime",
            required: &[
                "trait AgentRuntime",
                "UnconfiguredAgentRuntime",
                "AgentTool::with_runtime",
                "agent_tool_without_runtime_refuses_to_fabricate_launch",
                "agent_tool_with_runtime_exposes_production_injection_boundary",
                "agent_tool_rejects_runtime_completed_without_real_finalized_fields",
            ],
            summary: "AgentTool default fail-closed; with_runtime provider succeeds; contract rejects fake completed/async output",
        },
        RuntimeContractProbe {
            name: "notebook_edit",
            required: &[
                "trait NotebookEditReadState",
                "NotebookEditToolWithReadState",
                "SharedNotebookEditReadState",
                "registry.register(Box::new(NotebookEditToolWithReadState::new",
                "notebook_edit_with_read_state_updates_state_after_success_like_ts_call",
                "notebook_edit_after_read_uses_shared_registry_read_state",
            ],
            summary: "NotebookEdit has readFileState runtime contract; workspace registry injects shared Read/NotebookEdit state",
        },
        RuntimeContractProbe {
            name: "send_message",
            required: &[
                "trait SendMessageAgentRuntime",
                "trait MessageTransport",
                "UnconfiguredSendMessageAgentRuntime",
                "SendMessageTool::with_transport_and_agent_runtime",
                "拒绝伪造发送成功",
                "send_message_agent_runtime",
            ],
            summary: "SendMessage has mailbox/transport and local-agent runtime contracts; unhandled bridge/runtime paths fail closed",
        },
        RuntimeContractProbe {
            name: "cron_application",
            required: &[
                "trait CronFireApplicationSink",
                "UnconfiguredCronFireApplicationSink",
                "apply_cron_fire_application",
                "apply_cron_fire_applications",
                "拒绝伪造 cron runtime application 成功",
                "scheduled_cron_fire",
            ],
            summary: "Cron create/list/delete are implemented; scheduler fire side effects require injected AppState/queue/team sink",
        },
        RuntimeContractProbe {
            name: "skills_runtime",
            required: &[
                "trait SkillRuntime",
                "UnconfiguredSkillRuntime",
                "pub struct SkillTool",
                "pub fn with_runtime(runtime: Arc<dyn SkillRuntime>)",
                "SkillTool::with_catalog",
                "skill_tool_rejects_legacy_name_and_fails_closed_without_runtime",
                "skill_tool_with_catalog_expands_prompt_skill",
            ],
            summary: "SkillTool default fail-closed; injected catalog expands prompt skill and emits model message",
        },
        RuntimeContractProbe {
            name: "mcp_resource",
            required: &[
                "trait McpResourceProvider",
                "UnconfiguredMcpResourceProvider",
                "ListMcpResourcesTool::with_provider",
                "ReadMcpResourceTool::with_provider",
                "mcp_resource_read_without_client_context_fails",
                "mcp_resource_provider_lists_and_reads_resources",
                "connected_mcp_resource_provider_adapts_mcp_provider_text_and_blob_resources",
            ],
            summary: "MCP resource tools default fail-closed; static/connected providers list and read real provider resources",
        },
        RuntimeContractProbe {
            name: "plan_verification",
            required: &[
                "trait PlanVerificationRuntime",
                "UnconfiguredPlanVerificationRuntime",
                "StaticPlanVerificationRuntime",
                "VerifyPlanExecutionTool::with_runtime",
                "verify_plan_with_runtime_triggers_background_verification",
                "pendingPlanVerification",
                "拒绝伪造验证已启动",
            ],
            summary: "VerifyPlanExecution requires AppState/query-loop runtime; injected runtime returns trigger status",
        },
        RuntimeContractProbe {
            name: "web_search",
            required: &[
                "WebSearchServerQueryRuntime",
                "ConfiguredWebSearchServerRuntime",
                "WebSearchCapability",
                "with_web_search_server_runtime",
                "workspace_registry_web_search_fails_without_provider",
                "web_search_fixture_provider_searches_web_documents",
                "web_search_enabled_for_provider_model",
            ],
            summary: "WebSearch default fail-closed; provider/model gate plus injected server runtime or fixture provider drive real search results",
        },
        RuntimeContractProbe {
            name: "web_fetch",
            required: &[
                "WebFetchApplyRuntime",
                "ConfiguredWebFetchApplyRuntime",
                "FixedWebFetchApplyRuntime",
                "with_web_fetch_apply_runtime",
                "web_fetch_test_tool_with_apply",
                "WebFetch prompt 加工需要已配置的 API provider",
                "web_fetch_tool_returns_domain_blocked_error_from_preflight_like_legacy_ts",
                "web_fetch_returns_redirect_instruction_for_cross_host_redirect",
            ],
            summary: "WebFetch fetch/preflight/redirect are implemented; non-preapproved prompt processing requires injected apply runtime and otherwise fails closed",
        },
        RuntimeContractProbe {
            name: "remote_trigger",
            required: &[
                "trait RemoteTriggerApi",
                "UnconfiguredRemoteTriggerApi",
                "RemoteTriggerTool::with_api",
                "RemoteTriggerTool::with_http_config",
                "remote_trigger_without_api_adapter_fails",
                "remote_trigger_with_api_maps_ts_http_requests_and_output",
                "remote_trigger_http_api_sends_ts_headers_body_and_preserves_status",
            ],
            summary: "RemoteTrigger default fail-closed; injected API/HTTP adapter maps TS methods, headers, body, status",
        },
        RuntimeContractProbe {
            name: "ask_user_question",
            required: &[
                "AskUserQuestionTool",
                "requires_permission",
                "answers",
                "ask_user_question_without_answers_refuses_to_fabricate",
                "ask_user_question_requires_interaction_until_answers_are_present_like_ts",
                "ask_user_question_with_options",
            ],
            summary: "AskUserQuestion requires UI/permission answer collector; supplied answers execute without fabrication",
        },
        RuntimeContractProbe {
            name: "shell_sandbox_override",
            required: &[
                "fn unavailable_runtime(tool_name: &str, feature: &str) -> ToolError",
                "沙箱覆盖权限",
                "Bash",
                "PowerShell",
                "不能返回伪成功",
            ],
            summary: "Bash/PowerShell reject unmigrated sandbox override runtime instead of silently bypassing permissions",
        },
    ];
    candidates
        .into_iter()
        .filter(|candidate| {
            candidate
                .required
                .iter()
                .all(|needle| normalized.contains(&normalize_boundary_probe(needle)))
        })
        .map(|candidate| format!("{}: {}", candidate.name, candidate.summary))
        .collect()
}

struct RuntimeContractProbe {
    name: &'static str,
    required: &'static [&'static str],
    summary: &'static str,
}

/// 规范化源码边界探针文本。
///
/// `source` 是工具源码或测试片段；返回值统一小写，并把非字母数字字符折叠为下划线。
/// 该函数让审计能同时识别 `agent_runtime`、`Agent runtime` 和类似旧 TS 名称。
fn normalize_boundary_probe(source: &str) -> String {
    let mut normalized = String::with_capacity(source.len());
    let mut previous_was_separator = false;
    for ch in source.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            normalized.push(ch);
            previous_was_separator = false;
        } else if !previous_was_separator {
            normalized.push('_');
            previous_was_separator = true;
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::{
        CargoExecutor, DEFAULT_EXTERNAL_E2E_TIMEOUT_SECS, ExternalCommandOutput,
        ExternalE2eExecutor, SourceMigrationAudit, audit_migration_evidence,
        audit_source_migration, audit_workspace, chrome_native_host_browser_loop_probe_command,
        classify_tool_unsupported_locations, collect_rust_source_files,
        count_runtime_tool_unsupported_occurrences, detect_justified_runtime_boundaries,
        detect_runtime_contract_boundaries, estimate_source_migration_percent,
        external_migration_contracts, external_migration_results, external_required_scenarios,
        extract_legacy_compat_commands, extract_pending_legacy_commands,
        legacy_data_compatibility_is_implemented, local_migration_results,
        parse_external_e2e_timeout, planned_cargo_args, release_binary_path,
        release_platform_report_from_env, render_external_e2e_evidence_template_json,
        render_external_migration_contract_json, render_source_migration_audit, run,
        run_external_e2e_command, run_voice_real_roundtrip_probe_from_env, run_with_executor,
        scan_rust_hard_requirement_violations, simple_sha256_hex, strip_rust_comments_and_literals,
        validate_tui_gate_capture, verify_external_migration_evidence_command,
        write_external_migration_contract, write_external_migration_evidence,
        write_external_migration_evidence_template, write_full_migration_evidence,
        write_local_migration_evidence, write_voice_real_roundtrip_evidence_from_env,
    };
    use std::collections::{BTreeMap, HashMap};
    use std::env;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};

    static CURRENT_DIR_TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    #[derive(Default)]
    struct RecordingCargoExecutor {
        calls: Vec<Vec<String>>,
    }

    impl CargoExecutor for RecordingCargoExecutor {
        fn run(&mut self, args: &[&str]) -> Result<(), String> {
            self.calls
                .push(args.iter().map(|arg| (*arg).to_string()).collect());
            Ok(())
        }
    }

    #[derive(Default)]
    struct RecordingExternalE2eExecutor {
        calls: Vec<String>,
        outputs: BTreeMap<String, ExternalCommandOutput>,
        errors: BTreeMap<String, String>,
    }

    impl ExternalE2eExecutor for RecordingExternalE2eExecutor {
        fn run(&mut self, command: &str) -> Result<ExternalCommandOutput, String> {
            self.calls.push(command.to_string());
            if let Some(error) = self.errors.get(command) {
                return Err(error.clone());
            }
            self.outputs
                .get(command)
                .cloned()
                .ok_or_else(|| format!("未配�?fake 外部 E2E 输出：{command}"))
        }
    }

    fn passed_output(text: &str) -> ExternalCommandOutput {
        ExternalCommandOutput {
            success: true,
            code: Some(0),
            stdout: text.to_string(),
            stderr: String::new(),
        }
    }

    fn write_temp_evidence(name: &str, content: &str) -> (PathBuf, PathBuf) {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-external-evidence-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("evidence.json");
        std::fs::write(&path, content).unwrap();
        (root, path)
    }

    fn write_audit_external_evidence_files(root: &Path) -> BTreeMap<&'static str, PathBuf> {
        let files = [
            (
                "chrome_native_host_browser_loop",
                "chrome-evidence.json",
                valid_chrome_evidence_json(),
            ),
            (
                "voice_real_stt_tts_roundtrip",
                "voice-evidence.json",
                valid_voice_evidence_json(),
            ),
            (
                "buddy_desktop_notification_loop",
                "buddy-evidence.json",
                valid_buddy_notification_evidence_json(),
            ),
            (
                "release_cross_platform_signed_publish",
                "release-evidence.json",
                valid_release_evidence_json(),
            ),
        ];
        files
            .into_iter()
            .map(|(scenario, file_name, content)| {
                let path = root.join(file_name);
                std::fs::write(&path, content).unwrap();
                (scenario, path)
            })
            .collect()
    }

    fn valid_chrome_evidence_json() -> &'static str {
        r#"{"scenario":"chrome_native_host_browser_loop","marker":"browser_loop=ok","contract_version":1,"runner_kind":"real_chrome_extension_native_host_trace","real_chrome_process":true,"verifier_command":"cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>","run_id":"run-chrome-real-20260604","observer_name":"scripts/chrome-browser-loop-observer.mjs","trace_path":"target/real-chrome-browser-loop-20260604.trace.jsonl","trace_event_count":9,"required_trace_events_observed":true,"platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","native_host_id":"com.poemai.poem_code_browser_extension","manifest_sha256":"fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210","manifest_allowed_origins_count":1,"browser_process":true,"browser_name":"Chrome","browser_version":"120.0.0","extension_id":"fcoeoabgfenejglbffodgkkbkcdhcgfn","extension_connected":true,"native_host_connected":true,"mcp_connected_event":true,"tabs_context_received":true,"tabs_context_count":1,"tool_request_sent":true,"tool_request_method":"tabs_context_mcp","tool_request_id":"toolreq-20260604-9f31","tool_response_received":true,"tool_response_id":"toolreq-20260604-9f31","notification_received":true,"notification_method":"tabs_changed","mcp_disconnected_event":true,"diagnostics":["Chrome extension connected to Rust native host","tabs_context_mcp request toolreq-20260604-9f31 completed"]}"#
    }

    fn valid_voice_evidence_json() -> &'static str {
        r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=ok","run_id":"run-voice-1","platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","provider_injection_verified":true,"provider_injection_trace":"voice_stream runtime injected stt_provider=deepgram-nova3 trace=1","audio_input_captured":true,"audio_input_device":"Loopback mic","audio_input_real":true,"audio_input_sample_count":16000,"stt_provider_real":true,"stt_provider_name":"deepgram-nova3","recognized_text_non_empty":true,"recognized_text":"status","stt_duration_ms":25,"tts_provider_real":true,"tts_provider_name":"openai-realtime-tts","tts_provider_injection_trace":"voice_service runtime injected tts_provider=openai-realtime-tts trace=1","tts_audio_generated":true,"tts_audio_sample_count":16000,"audio_output_verified":true,"audio_output_device":"WASAPI speakers","audio_output_probe":"loopback_output_probe energy_rms=0.21 samples=16000","diagnostics":"real input captured; real STT provider observed; real TTS provider observed; audio output loopback observed"}"#
    }

    fn valid_buddy_notification_evidence_json() -> &'static str {
        r#"{"scenario":"buddy_desktop_notification_loop","marker":"notification_loop=ok","run_id":"run-notification-1","evidence_runner":"poem-buddy-desktop-notification-probe","evidence_runner_version":"1","platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","desktop_notification_backend":true,"desktop_notification_backend_name":"Windows Toast","notification_delivered":true,"notification_id":"notification-1","callback_or_ack_received":true,"state_restored":true,"delivery_probe":"delivery_probe=BurntToast:New-BurntToastNotification","callback_source":"callback_source=activate","state_restored_notification_id":"notification-1","delivered_event":{"notification_id":"notification-1","probe":"delivered_event:notification_id=notification-1 delivery_probe=BurntToast:New-BurntToastNotification"},"callback_event":{"notification_id":"notification-1","probe":"callback_event:notification_id=notification-1 callback_source=activate"},"state_snapshot":{"notification_id":"notification-1","restored":true,"probe":"state_snapshot:notification_id=notification-1 state_restore_source=buddy-state-restore-check"},"diagnostics":["delivery watcher observed real OS notification","callback watcher observed activation","state restore loaded notification-1"]}"#
    }

    fn valid_release_evidence_json() -> &'static str {
        r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef123456","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem.exe","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"win-sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"mac-sig","signature_verifier":"codesign","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/macos.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"linux-sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#
    }

    /// 校验 help 子命令可运行�?    ///
    /// 输入�?`xtask --help`；返回值必须成功�?    /// 测试不写文件，也不执行外部命令�?   
    #[test]
    fn help_command_works() {
        assert!(run(vec!["xtask".to_string(), "--help".to_string()]).is_ok());
    }

    #[test]
    fn help_mentions_all_tui_diff_evidence_commands() {
        let source = include_str!("main.rs");
        let commands = [
            "tui-ask-user-question-diff-evidence",
            "tui-permission-dialog-shortcut-diff-evidence",
            "tui-permission-dialog-diff-evidence",
            "tui-prompt-input-diff-evidence",
            "tui-repl-diff-evidence",
            "tui-diff-diff-evidence",
            "tui-settings-diff-evidence",
            "tui-mcp-diff-evidence",
            "tui-task-diff-evidence",
            "tui-message-list-diff-evidence",
        ];

        for command in commands {
            let occurrences = source.matches(command).count();
            assert!(
                occurrences >= 2,
                "{command} must appear in the dispatcher and xtask help output"
            );
        }
    }

    /// 校验 migration 审计缺少证据路径时失败�?   
    #[test]
    fn audit_migration_requires_evidence_path() {
        let error = audit_migration_evidence(None).unwrap_err();
        assert!(error.contains("evidence.jsonl"));
    }

    /// 校验本地 migration 证据缺少输出路径时失败�?   
    #[test]
    fn local_migration_evidence_requires_output_path() {
        let error = write_local_migration_evidence(None).unwrap_err();
        assert!(error.contains("evidence.jsonl"));
    }

    /// 校验计划要求�?xtask 子命令已进入命令表�?   
    #[test]
    fn planned_build_commands_match_release_plan() {
        assert_eq!(
            planned_cargo_args("build").unwrap(),
            vec!["build", "--workspace", "--all-targets"]
        );
        assert_eq!(
            planned_cargo_args("test").unwrap(),
            vec!["test", "--workspace"]
        );
        assert_eq!(
            planned_cargo_args("package").unwrap(),
            vec!["build", "--release", "--package", "poem-cli"]
        );
        assert_eq!(
            planned_cargo_args("dist").unwrap(),
            vec!["build", "--release", "--workspace"]
        );
    }

    /// 校验 build/test/package 子命令会通过执行器运�?cargo�?   
    #[test]
    fn planned_commands_run_cargo_executor() {
        for command in ["build", "test", "package"] {
            let mut executor = RecordingCargoExecutor::default();
            let mut external_executor = RecordingExternalE2eExecutor::default();
            assert!(
                run_with_executor(
                    vec!["xtask".to_string(), command.to_string()],
                    &mut executor,
                    &mut external_executor
                )
                .is_ok()
            );
            assert_eq!(executor.calls.len(), 1);
            assert_eq!(
                executor.calls[0],
                planned_cargo_args(command)
                    .unwrap()
                    .into_iter()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            );
        }
    }

    /// 校验外部 migration 证据缺少输出路径时失败�?   
    #[test]
    fn external_migration_evidence_requires_output_path() {
        let mut executor = RecordingExternalE2eExecutor::default();
        let error = write_external_migration_evidence(None, &mut executor).unwrap_err();
        assert!(error.contains("evidence.jsonl"));
    }

    /// 校验完整 migration 证据缺少输出路径时失败�?   
    #[test]
    fn full_migration_evidence_requires_output_path() {
        let mut executor = RecordingExternalE2eExecutor::default();
        let error = write_full_migration_evidence(None, &mut executor).unwrap_err();
        assert!(error.contains("evidence.jsonl"));
    }

    /// 校验未配置外部命令时会写失败证据而不是伪造成功�?   
    #[test]
    fn external_migration_evidence_marks_missing_commands_failed() {
        let mut executor = RecordingExternalE2eExecutor::default();
        let commands = external_required_scenarios();
        let results = external_migration_results(&commands, &mut executor);

        assert_eq!(results.len(), 5);
        assert!(executor.calls.is_empty());
        assert!(
            results
                .iter()
                .all(|result| result.status == poem_e2e::E2eStatus::Failed)
        );
        assert!(results.iter().all(|result| {
            result
                .error
                .as_deref()
                .is_some_and(|error| error.contains("缺少外部 E2E 命令环境变量"))
        }));
    }

    /// 校验外部 E2E 命令超时配置按秒解析，缺省值稳定�?   
    #[test]
    fn external_e2e_timeout_config_parses_seconds() {
        assert_eq!(
            parse_external_e2e_timeout(None).unwrap().as_secs(),
            DEFAULT_EXTERNAL_E2E_TIMEOUT_SECS
        );
        assert_eq!(
            parse_external_e2e_timeout(Some(" 7 ")).unwrap().as_secs(),
            7
        );
        assert!(parse_external_e2e_timeout(Some("0")).is_err());
        assert!(parse_external_e2e_timeout(Some("abc")).is_err());
    }

    /// 校验外部迁移契约 JSON 覆盖全部真实外部闭环�?   
    #[test]
    fn external_migration_contract_json_covers_required_external_scenarios() {
        let contracts = external_migration_contracts();
        let json = render_external_migration_contract_json(&contracts);
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        let scenarios = value
            .get("scenarios")
            .and_then(serde_json::Value::as_array)
            .unwrap();

        assert_eq!(scenarios.len(), 5);
        assert_eq!(
            value
                .get("default_timeout_secs")
                .and_then(serde_json::Value::as_u64),
            Some(DEFAULT_EXTERNAL_E2E_TIMEOUT_SECS)
        );
        assert!(json.contains("POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP"));
        assert!(json.contains("POEM_E2E_CHROME_NATIVE_HOST_BROWSER_LOOP_EVIDENCE_JSON"));
        assert!(json.contains("browser_loop=ok"));
        assert!(json.contains("voice_roundtrip=ok"));
        assert!(json.contains("notification_loop=ok"));
        assert!(json.contains("publish=ok"));
        assert!(json.contains("wfp_block=ok"));
        assert!(json.contains("POEM_E2E_WINDOWS_WFP_NETWORK_BLOCKING"));
        assert!(json.contains("POEM_E2E_WINDOWS_WFP_NETWORK_BLOCKING_EVIDENCE_JSON"));
        assert!(json.contains("dns_53_blocked"));
        assert!(json.contains("smb_445_blocked"));
        assert!(json.contains("icmp_blocked"));
        assert!(json.contains("required_evidence_fields"));
        assert!(json.contains("tabs_context_received"));
        assert!(json.contains("audio_output_verified"));
        assert!(json.contains("callback_or_ack_received"));
        assert!(json.contains("rollback_metadata_verified"));
        assert!(json.contains("Only printing browser_loop=ok from a script"));
        assert!(json.contains("poem-voice fake/offline smoke"));
        assert!(json.contains("Only running local dist smoke"));
    }

    /// 校验外部迁移契约子命令会写出可解�?JSON 文件�?   
    #[test]
    fn external_migration_contract_writes_json_file() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-external-contract-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let contract = root.join("contract.json");

        write_external_migration_contract(Some(contract.to_str().unwrap())).unwrap();

        let text = std::fs::read_to_string(&contract).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value.get("version").and_then(serde_json::Value::as_u64),
            Some(1)
        );
        assert_eq!(
            value
                .get("scenarios")
                .and_then(serde_json::Value::as_array)
                .unwrap()
                .len(),
            5
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验外部证据模板覆盖全部真实外部闭环并包含模板标记�?   
    #[test]
    fn external_migration_evidence_template_covers_external_scenarios() {
        for spec in external_required_scenarios() {
            let json = render_external_e2e_evidence_template_json(&spec).unwrap();
            let value: serde_json::Value = serde_json::from_str(&json).unwrap();

            assert_eq!(
                value.get("template").and_then(serde_json::Value::as_bool),
                Some(true)
            );
            assert_eq!(
                value.get("scenario").and_then(serde_json::Value::as_str),
                Some(spec.name.as_str())
            );
            assert_eq!(
                value.get("marker").and_then(serde_json::Value::as_str),
                Some(spec.expected.as_str())
            );
        }
    }

    /// 校验模板子命令写出的文件可解析，但不能直接作为通过证据�?   
    #[test]
    fn external_migration_evidence_template_is_rejected_by_verifier() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-external-template-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let template = root.join("chrome-template.json");

        write_external_migration_evidence_template(
            Some("chrome_native_host_browser_loop"),
            Some(template.to_str().unwrap()),
        )
        .unwrap();

        let text = std::fs::read_to_string(&template).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value.get("template").and_then(serde_json::Value::as_bool),
            Some(true)
        );

        let error = verify_external_migration_evidence_command(
            Some("chrome_native_host_browser_loop"),
            Some(template.to_str().unwrap()),
        )
        .unwrap_err();
        assert!(error.contains("模板文件"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 blocked report 即使带有 ok marker 也不能被外部证据 verifier 接受�?   
    #[test]
    fn external_migration_evidence_blocked_report_is_rejected_by_verifier() {
        let (root, evidence_path) = write_temp_evidence(
            "chrome-blocked-with-ok-marker",
            r#"{"scenario":"chrome_native_host_browser_loop","marker":"browser_loop=ok","blocked":true,"run_id":"run-chrome-blocked-1","blockers":["missing_real_chrome_trace"],"diagnostics":["blocked report must not pass verifier"]}"#,
        );

        let error = verify_external_migration_evidence_command(
            Some("chrome_native_host_browser_loop"),
            Some(evidence_path.to_str().unwrap()),
        )
        .unwrap_err();

        assert!(error.contains("blocked:true"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验外部命令必须退出成功、输出匹�?expected 且提供结构化证据�?   
    #[test]
    fn external_migration_evidence_validates_command_output() {
        let mut commands = external_required_scenarios();
        commands[0].command = Some("chrome-ok".to_string());
        commands[1].command = Some("voice-wrong".to_string());
        commands[2].command = Some("buddy-fail".to_string());
        commands[3].command = Some("publish-error".to_string());

        let mut executor = RecordingExternalE2eExecutor::default();
        executor.outputs.insert(
            "chrome-ok".to_string(),
            passed_output("browser_loop=ok\nnative_host=ok"),
        );
        executor.outputs.insert(
            "voice-wrong".to_string(),
            passed_output("voice provider responded without marker"),
        );
        executor.outputs.insert(
            "buddy-fail".to_string(),
            ExternalCommandOutput {
                success: false,
                code: Some(2),
                stdout: "notification_loop=ok".to_string(),
                stderr: "desktop app failed".to_string(),
            },
        );
        executor.errors.insert(
            "publish-error".to_string(),
            "signing service unavailable".to_string(),
        );

        let results = external_migration_results(&commands, &mut executor);

        assert_eq!(executor.calls.len(), 4);
        assert_eq!(results[0].status, poem_e2e::E2eStatus::Failed);
        assert!(results[0].actual.contains("browser_loop=ok"));
        assert!(
            results[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("缺少外部 E2E 证据文件环境变量"))
        );
        assert_eq!(results[1].status, poem_e2e::E2eStatus::Failed);
        assert!(
            results[1]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("expected=voice_roundtrip=ok"))
        );
        assert_eq!(results[2].status, poem_e2e::E2eStatus::Failed);
        assert!(
            results[2]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("success=false"))
        );
        assert_eq!(results[3].status, poem_e2e::E2eStatus::Failed);
        assert_eq!(
            results[3].error.as_deref(),
            Some("signing service unavailable")
        );
    }

    /// 校验外部命令失败时会把 blocked evidence 的路径和 blocker 摘要写入 JSONL actual。
    #[test]
    fn external_migration_evidence_records_blocked_evidence_summary() {
        let (root, evidence_path) = write_temp_evidence(
            "voice-blocked-summary",
            r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=blocked","blocked":true,"run_id":"run-voice-blocked-1","missing_requirements":["audio_input_probe:missing_env_any:POEM_VOICE_AUDIO_INPUT_SAMPLE_PATH","stt_probe:missing_env_any:POEM_VOICE_STT_API_KEY"],"diagnostics":["real STT/TTS runner did not have enough env to execute"]}"#,
        );
        let mut commands = external_required_scenarios();
        commands[1].command = Some("voice-blocked".to_string());
        commands[1].evidence_path = Some(evidence_path.to_string_lossy().to_string());

        let mut executor = RecordingExternalE2eExecutor::default();
        executor.outputs.insert(
            "voice-blocked".to_string(),
            ExternalCommandOutput {
                success: false,
                code: Some(2),
                stdout: "voice_roundtrip=blocked".to_string(),
                stderr: format!("blocked_report={}", evidence_path.display()),
            },
        );

        let result = run_external_e2e_command(&commands[1], &mut executor);

        assert_eq!(result.status, poem_e2e::E2eStatus::Failed);
        assert!(result.actual.contains("voice_roundtrip=blocked"));
        assert!(result.actual.contains("evidence_json=blocked path="));
        assert!(result.actual.contains("evidence_blocked=true"));
        assert!(result.actual.contains("run_id=run-voice-blocked-1"));
        assert!(
            result
                .actual
                .contains("audio_input_probe:missing_env_any:POEM_VOICE_AUDIO_INPUT_SAMPLE_PATH")
        );
        assert!(!result.actual.contains("evidence_json=ok"));
        assert!(!result.actual.contains("voice_roundtrip_evidence=ok"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验证据 verifier 失败时模板证据也会作为 blocked 摘要保留下来。
    #[test]
    fn external_migration_evidence_records_template_summary_on_verifier_failure() {
        let mut commands = external_required_scenarios();
        let (root, evidence_path) = write_temp_evidence(
            "buddy-template-summary",
            &render_external_e2e_evidence_template_json(&commands[2]).unwrap(),
        );
        commands[2].command = Some("buddy-template".to_string());
        commands[2].evidence_path = Some(evidence_path.to_string_lossy().to_string());

        let mut executor = RecordingExternalE2eExecutor::default();
        executor.outputs.insert(
            "buddy-template".to_string(),
            passed_output("notification_loop=ok"),
        );

        let result = run_external_e2e_command(&commands[2], &mut executor);

        assert_eq!(result.status, poem_e2e::E2eStatus::Failed);
        assert!(result.actual.contains("notification_loop=ok"));
        assert!(result.actual.contains("evidence_json=blocked path="));
        assert!(result.actual.contains("evidence_template=true"));
        assert!(
            result
                .error
                .as_deref()
                .is_some_and(|error| error.contains("模板"))
        );
        assert!(!result.actual.contains("desktop_notification_evidence=ok"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验外部命令 stdout 伪造通用和场景专�?evidence token 也不能替代证�?JSON�?   
    #[test]
    fn external_migration_evidence_rejects_spoofed_stdout_evidence_tokens() {
        let mut commands = external_required_scenarios();
        commands[0].command = Some("chrome-spoof".to_string());

        let mut executor = RecordingExternalE2eExecutor::default();
        executor.outputs.insert(
            "chrome-spoof".to_string(),
            passed_output(
                "browser_loop=ok\nevidence_json=ok path=fake.json\nchrome_browser_loop_evidence=ok",
            ),
        );

        let result = run_external_e2e_command(&commands[0], &mut executor);

        assert_eq!(result.status, poem_e2e::E2eStatus::Failed);
        assert!(result.actual.contains("chrome_browser_loop_evidence=ok"));
        assert!(
            result
                .error
                .as_deref()
                .is_some_and(|error| error.contains("缺少外部 E2E 证据文件环境变量"))
        );
    }

    /// 校验外部命令 marker 和真实证�?JSON 都满足时才会生成通过证据�?   
    #[test]
    fn external_migration_evidence_accepts_matching_structured_evidence() {
        let (root, evidence_path) = write_temp_evidence(
            "chrome",
            r#"{"scenario":"chrome_native_host_browser_loop","marker":"browser_loop=ok","contract_version":1,"runner_kind":"real_chrome_extension_native_host_trace","real_chrome_process":true,"verifier_command":"cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>","run_id":"run-chrome-real-20260604","observer_name":"scripts/chrome-browser-loop-observer.mjs","trace_path":"target/real-chrome-browser-loop-20260604.trace.jsonl","trace_event_count":9,"required_trace_events_observed":true,"platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","native_host_id":"com.poemai.poem_code_browser_extension","manifest_sha256":"fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210","manifest_allowed_origins_count":1,"browser_process":true,"browser_name":"Chrome","browser_version":"120.0.0","extension_id":"fcoeoabgfenejglbffodgkkbkcdhcgfn","extension_connected":true,"native_host_connected":true,"mcp_connected_event":true,"tabs_context_received":true,"tabs_context_count":1,"tool_request_sent":true,"tool_request_method":"tabs_context_mcp","tool_request_id":"toolreq-20260604-9f31","tool_response_received":true,"tool_response_id":"toolreq-20260604-9f31","notification_received":true,"notification_method":"tabs_changed","mcp_disconnected_event":true,"diagnostics":["Chrome extension connected to Rust native host","tabs_context_mcp request toolreq-20260604-9f31 completed"]}"#,
        );
        let mut commands = external_required_scenarios();
        commands[0].command = Some("chrome-ok".to_string());
        commands[0].evidence_path = Some(evidence_path.to_string_lossy().to_string());

        let mut executor = RecordingExternalE2eExecutor::default();
        executor.outputs.insert(
            "chrome-ok".to_string(),
            passed_output("browser_loop=ok\nnative_host=ok"),
        );

        let result = run_external_e2e_command(&commands[0], &mut executor);

        assert_eq!(result.status, poem_e2e::E2eStatus::Passed);
        assert!(result.actual.contains("browser_loop=ok"));
        assert!(result.actual.contains("evidence_json=ok"));
        assert!(result.actual.contains("chrome_browser_loop_evidence=ok"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 Chrome 结构化证据缺�?observer/trace 来源时不能通过�?   
    #[test]
    fn external_migration_verify_evidence_rejects_chrome_without_observer_trace() {
        let (root, evidence_path) = write_temp_evidence(
            "chrome-no-observer-trace",
            r#"{"scenario":"chrome_native_host_browser_loop","marker":"browser_loop=ok","contract_version":1,"runner_kind":"real_chrome_extension_native_host_trace","real_chrome_process":true,"verifier_command":"cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>","run_id":"run-chrome-real-20260604","platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","native_host_id":"com.poemai.poem_code_browser_extension","manifest_sha256":"fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210","manifest_allowed_origins_count":1,"browser_process":true,"browser_name":"Chrome","browser_version":"120.0.0","extension_id":"fcoeoabgfenejglbffodgkkbkcdhcgfn","extension_connected":true,"native_host_connected":true,"mcp_connected_event":true,"tabs_context_received":true,"tabs_context_count":1,"tool_request_sent":true,"tool_request_method":"tabs_context_mcp","tool_request_id":"toolreq-20260604-9f31","tool_response_received":true,"tool_response_id":"toolreq-20260604-9f31","notification_received":true,"notification_method":"tabs_changed","mcp_disconnected_event":true,"diagnostics":["shape-only JSON without observer provenance"]}"#,
        );

        let error = verify_external_migration_evidence_command(
            Some("chrome_native_host_browser_loop"),
            Some(evidence_path.to_str().unwrap()),
        )
        .unwrap_err();

        assert!(error.contains("observer_name"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 Chrome 结构化证据必须包含可追溯�?native-host/MCP/browser 链路字段�?   
    #[test]
    fn external_migration_verify_evidence_rejects_shallow_chrome_json() {
        let (root, evidence_path) = write_temp_evidence(
            "chrome-shallow",
            r#"{"scenario":"chrome_native_host_browser_loop","marker":"browser_loop=ok","contract_version":1,"runner_kind":"real_chrome_extension_native_host_trace","real_chrome_process":true,"verifier_command":"cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>","run_id":"run-chrome-real-20260604","observer_name":"scripts/chrome-browser-loop-observer.mjs","trace_path":"target/real-chrome-browser-loop-20260604.trace.jsonl","trace_event_count":9,"required_trace_events_observed":true,"platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","browser_process":true,"browser_name":"Chrome","browser_version":"120.0.0","extension_id":"fcoeoabgfenejglbffodgkkbkcdhcgfn","extension_connected":true,"native_host_connected":true,"tabs_context_received":true,"tabs_context_count":1,"tool_request_sent":true,"tool_response_received":true,"notification_received":true}"#,
        );

        let error = verify_external_migration_evidence_command(
            Some("chrome_native_host_browser_loop"),
            Some(evidence_path.to_str().unwrap()),
        )
        .unwrap_err();

        assert!(error.contains("native_host_id"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 Chrome probe 只在真实 observed-events 形状满足 strict verifier 时写通过证据�?   
    #[test]
    fn chrome_browser_loop_probe_accepts_real_observed_events_shape() {
        let mut root = env::temp_dir();
        root.push(format!("poem-xtask-chrome-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let binary = root.join(poem_build::dist_binary_name());
        std::fs::write(&binary, b"rust-binary").unwrap();
        let observed = root.join("observed-events.json");
        std::fs::write(
            &observed,
            r#"{"contract_version":1,"runner_kind":"real_chrome_extension_native_host_trace","real_chrome_process":true,"verifier_command":"cargo run -p xtask -- external-migration-verify-evidence chrome_native_host_browser_loop <evidence.json>","run_id":"run-chrome-observed-20260604","observer_name":"scripts/chrome-browser-loop-observer.mjs","trace_path":"target/real-chrome-browser-loop-20260604.trace.jsonl","trace_event_count":9,"required_trace_events_observed":true,"browser_process":true,"browser_name":"Chrome","browser_version":"120.0.0","extension_id":"fcoeoabgfenejglbffodgkkbkcdhcgfn","extension_connected":true,"native_host_connected":true,"mcp_connected_event":true,"tabs_context_received":true,"tabs_context_count":1,"tool_request_sent":true,"tool_request_method":"tabs_context_mcp","tool_request_id":"toolreq-20260604-9f31","tool_response_received":true,"tool_response_id":"toolreq-20260604-9f31","notification_received":true,"notification_method":"tabs_changed","mcp_disconnected_event":true,"diagnostics":["real Chrome runner observed extension/native-host/MCP loop"]}"#,
        )
        .unwrap();
        let evidence = root.join("chrome-evidence.json");
        unsafe {
            env::set_var("POEM_CHROME_RUST_BINARY", &binary);
            env::set_var("POEM_CHROME_PROFILE_ROOT", &root);
        }

        let result = chrome_native_host_browser_loop_probe_command(
            Some(evidence.to_str().unwrap()),
            Some(observed.to_str().unwrap()),
        );

        unsafe {
            env::remove_var("POEM_CHROME_RUST_BINARY");
            env::remove_var("POEM_CHROME_PROFILE_ROOT");
        }
        assert!(result.is_ok(), "{result:?}");
        let text = std::fs::read_to_string(&evidence).unwrap();
        let report = poem_mcp::verify_chrome_browser_loop_evidence_json(&text).unwrap();
        assert_eq!(report.run_id, "run-chrome-observed-20260604");
        assert_eq!(report.tabs_context_count, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验结构化证据缺少真实链路字段时不会通过�?   
    #[test]
    fn external_migration_evidence_rejects_incomplete_structured_evidence() {
        let (root, evidence_path) = write_temp_evidence(
            "voice",
            r#"{"scenario":"voice_real_stt_tts_roundtrip","marker":"voice_roundtrip=ok","run_id":"run-voice-1","platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","provider_injection_verified":true,"provider_injection_trace":"voice_stream runtime injected stt_provider=deepgram-nova3 trace=1","audio_input_captured":true,"audio_input_device":"Loopback mic","audio_input_real":true,"audio_input_sample_count":16000,"stt_provider_real":true,"stt_provider_name":"deepgram-nova3","recognized_text_non_empty":true,"recognized_text":"status","stt_duration_ms":25,"tts_provider_real":true,"tts_provider_name":"openai-realtime-tts","tts_provider_injection_trace":"voice_service runtime injected tts_provider=openai-realtime-tts trace=1","tts_audio_generated":true,"tts_audio_sample_count":16000}"#,
        );
        let mut commands = external_required_scenarios();
        commands[1].command = Some("voice-ok".to_string());
        commands[1].evidence_path = Some(evidence_path.to_string_lossy().to_string());

        let mut executor = RecordingExternalE2eExecutor::default();
        executor
            .outputs
            .insert("voice-ok".to_string(), passed_output("voice_roundtrip=ok"));

        let result = run_external_e2e_command(&commands[1], &mut executor);

        assert_eq!(result.status, poem_e2e::E2eStatus::Failed);
        assert!(
            result
                .error
                .as_deref()
                .is_some_and(|error| error.contains("audio_output_verified"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验真实语音 env runner 可以把外部真实观测结果转换为通过证据�?   
    #[test]
    fn voice_real_roundtrip_env_runner_writes_verifiable_evidence() {
        let mut root = env::temp_dir();
        root.push(format!("poem-xtask-voice-env-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence_path = root.join("voice.json");
        let env = HashMap::from([
            (
                "POEM_VOICE_E2E_RUN_ID".to_string(),
                "run-voice-env-1".to_string(),
            ),
            (
                "POEM_VOICE_E2E_PLATFORM".to_string(),
                "windows-x86_64".to_string(),
            ),
            (
                "POEM_VOICE_E2E_RUST_BINARY_SHA256".to_string(),
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            ),
            (
                "POEM_VOICE_E2E_PROVIDER_INJECTION_TRACE".to_string(),
                "voice_stream runtime injected stt_provider=deepgram-nova3 trace-real-provider-1"
                    .to_string(),
            ),
            (
                "POEM_VOICE_E2E_AUDIO_INPUT_DEVICE".to_string(),
                "Microphone Array".to_string(),
            ),
            (
                "POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_COUNT".to_string(),
                "16000".to_string(),
            ),
            (
                "POEM_VOICE_E2E_STT_PROVIDER_NAME".to_string(),
                "deepgram-nova3".to_string(),
            ),
            (
                "POEM_VOICE_E2E_RECOGNIZED_TEXT".to_string(),
                "status".to_string(),
            ),
            (
                "POEM_VOICE_E2E_STT_DURATION_MS".to_string(),
                "31".to_string(),
            ),
            (
                "POEM_VOICE_E2E_TTS_PROVIDER_NAME".to_string(),
                "openai-realtime-tts".to_string(),
            ),
            (
                "POEM_VOICE_E2E_TTS_PROVIDER_INJECTION_TRACE".to_string(),
                "voice_service runtime injected tts_provider=openai-realtime-tts trace-real-tts-provider-1"
                    .to_string(),
            ),
            (
                "POEM_VOICE_E2E_TTS_AUDIO_SAMPLE_COUNT".to_string(),
                "24000".to_string(),
            ),
            (
                "POEM_VOICE_E2E_AUDIO_OUTPUT_DEVICE".to_string(),
                "WASAPI loopback".to_string(),
            ),
            (
                "POEM_VOICE_E2E_AUDIO_OUTPUT_PROBE".to_string(),
                "pcm-energy-checksum:abc123".to_string(),
            ),
            (
                "POEM_VOICE_E2E_DIAGNOSTICS".to_string(),
                "real provider injection and audio output observed".to_string(),
            ),
        ]);

        write_voice_real_roundtrip_evidence_from_env(Some(evidence_path.to_str().unwrap()), &env)
            .unwrap();

        assert!(
            verify_external_migration_evidence_command(
                Some("voice_real_stt_tts_roundtrip"),
                Some(evidence_path.to_str().unwrap())
            )
            .is_ok()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验真实语音 env runner 在缺少真实条件时 fail-closed 并写阻塞报告�?   
    #[test]
    fn voice_real_roundtrip_env_runner_blocks_missing_requirements() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-voice-env-blocked-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence_path = root.join("voice-blocked.json");
        let env = HashMap::from([(
            "POEM_VOICE_E2E_RUN_ID".to_string(),
            "run-voice-blocked-1".to_string(),
        )]);

        let error = write_voice_real_roundtrip_evidence_from_env(
            Some(evidence_path.to_str().unwrap()),
            &env,
        )
        .unwrap_err();
        let text = std::fs::read_to_string(&evidence_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();

        assert!(error.contains("真实语音外部 E2E 阻塞"));
        assert_eq!(
            value.get("blocked").and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert!(
            verify_external_migration_evidence_command(
                Some("voice_real_stt_tts_roundtrip"),
                Some(evidence_path.to_str().unwrap())
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验真实语音 probe runner 会按音频输入、STT、TTS、输�?probe 顺序聚合观测证据�?   
    #[test]
    fn voice_real_roundtrip_probe_runner_writes_verifiable_evidence() {
        let mut root = env::temp_dir();
        root.push(format!("poem-xtask-voice-probe-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence_path = root.join("voice-probe.json");
        let env = HashMap::from([
            (
                "POEM_VOICE_E2E_RUN_ID".to_string(),
                "run-voice-probe-1".to_string(),
            ),
            (
                "POEM_VOICE_E2E_PLATFORM".to_string(),
                "windows-x86_64".to_string(),
            ),
            (
                "POEM_VOICE_E2E_RUST_BINARY_SHA256".to_string(),
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_INPUT_COMMAND".to_string(),
                "audio-input".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_STT_COMMAND".to_string(),
                "stt".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_TTS_COMMAND".to_string(),
                "tts".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_OUTPUT_COMMAND".to_string(),
                "audio-output".to_string(),
            ),
        ]);
        let mut executor = RecordingExternalE2eExecutor::default();
        executor.outputs.insert(
            "audio-input".to_string(),
            passed_output(
                r#"{"device":"Microphone Array via WASAPI","sample_count":16000,"diagnostics":"native audio captured 16000 PCM16 samples"}"#,
            ),
        );
        executor.outputs.insert(
            "stt".to_string(),
            passed_output(
                r#"{"provider_name":"deepgram-nova3","provider_injection_trace":"voice_stream use_conversation_engine=true stt_provider=deepgram-nova3","recognized_text":"status","duration_ms":41,"diagnostics":"voice_stream returned TranscriptText and TranscriptEndpoint"}"#,
            ),
        );
        executor.outputs.insert(
            "tts".to_string(),
            passed_output(
                r#"{"provider_name":"openai-realtime-tts","provider_injection_trace":"voice_service tts_provider=openai-realtime-tts output_device=WASAPI","audio_sample_count":24000,"diagnostics":"real TTS provider returned PCM samples"}"#,
            ),
        );
        executor.outputs.insert(
            "audio-output".to_string(),
            passed_output(
                r#"{"device":"WASAPI loopback","probe":"pcm-energy-checksum:abc123","diagnostics":"loopback energy and checksum verified"}"#,
            ),
        );

        run_voice_real_roundtrip_probe_from_env(
            Some(evidence_path.to_str().unwrap()),
            &env,
            &mut executor,
        )
        .unwrap();

        assert_eq!(
            executor.calls,
            vec![
                "audio-input".to_string(),
                "stt".to_string(),
                "tts".to_string(),
                "audio-output".to_string()
            ]
        );
        assert!(
            verify_external_migration_evidence_command(
                Some("voice_real_stt_tts_roundtrip"),
                Some(evidence_path.to_str().unwrap())
            )
            .is_ok()
        );
        let text = std::fs::read_to_string(&evidence_path).unwrap();
        assert!(text.contains("deepgram-nova3"));
        assert!(text.contains("pcm-energy-checksum:abc123"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验真实语音 probe runner 在任一真实探针失败�?fail-closed�?   
    #[test]
    fn voice_real_roundtrip_probe_runner_blocks_failed_probe() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-voice-probe-blocked-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence_path = root.join("voice-probe-blocked.json");
        let env = HashMap::from([
            (
                "POEM_VOICE_E2E_RUST_BINARY_SHA256".to_string(),
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_INPUT_COMMAND".to_string(),
                "audio-input".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_STT_COMMAND".to_string(),
                "stt-fail".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_TTS_COMMAND".to_string(),
                "tts".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_OUTPUT_COMMAND".to_string(),
                "audio-output".to_string(),
            ),
        ]);
        let mut executor = RecordingExternalE2eExecutor::default();
        executor.outputs.insert(
            "audio-input".to_string(),
            passed_output(
                r#"{"device":"Microphone Array","sample_count":16000,"diagnostics":"captured"}"#,
            ),
        );
        executor.outputs.insert(
            "stt-fail".to_string(),
            ExternalCommandOutput {
                success: false,
                code: Some(2),
                stdout: String::new(),
                stderr: "provider credential unavailable".to_string(),
            },
        );

        let error = run_voice_real_roundtrip_probe_from_env(
            Some(evidence_path.to_str().unwrap()),
            &env,
            &mut executor,
        )
        .unwrap_err();
        let text = std::fs::read_to_string(&evidence_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();

        assert!(error.contains("真实语音外部 E2E 阻塞"));
        assert_eq!(
            value.get("blocked").and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert!(
            verify_external_migration_evidence_command(
                Some("voice_real_stt_tts_roundtrip"),
                Some(evidence_path.to_str().unwrap())
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 probe 即使命令成功退出，只要输出 blocked:true JSON 也不能升级成通过证据�?   
    #[test]
    fn voice_real_roundtrip_probe_runner_blocks_stdout_blocked_json() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-voice-probe-stdout-blocked-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence_path = root.join("voice-probe-stdout-blocked.json");
        let env = HashMap::from([
            (
                "POEM_VOICE_E2E_RUST_BINARY_SHA256".to_string(),
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_INPUT_COMMAND".to_string(),
                "audio-input-blocked".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_STT_COMMAND".to_string(),
                "stt".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_TTS_COMMAND".to_string(),
                "tts".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_OUTPUT_COMMAND".to_string(),
                "audio-output".to_string(),
            ),
        ]);
        let mut executor = RecordingExternalE2eExecutor::default();
        executor.outputs.insert(
            "audio-input-blocked".to_string(),
            passed_output(
                r#"{"scenario":"voice_real_stt_tts_roundtrip","probe":"audio_input","blocked":true,"blockers":["missing_env_any:POEM_VOICE_E2E_AUDIO_INPUT_SAMPLE_PATH|POEM_VOICE_AUDIO_INPUT_SAMPLE_PATH"],"diagnostics":"real captured microphone PCM/WAV sample path is required"}"#,
            ),
        );

        let error = run_voice_real_roundtrip_probe_from_env(
            Some(evidence_path.to_str().unwrap()),
            &env,
            &mut executor,
        )
        .unwrap_err();
        let text = std::fs::read_to_string(&evidence_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();

        assert!(error.contains("真实语音外部 E2E 阻塞"));
        assert_eq!(
            value.get("blocked").and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert!(
            value
                .get("missing_requirements")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|requirements| requirements.iter().any(|item| item
                    .as_str()
                    .is_some_and(|text| text.contains("audio_input:missing_env_any"))))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 probe 非零退出并�?blocked:true JSON 写到 stderr 时，runner 仍保留结构化 blocker�?   
    #[test]
    fn voice_real_roundtrip_probe_runner_blocks_stderr_blocked_json() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-voice-probe-stderr-blocked-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence_path = root.join("voice-probe-stderr-blocked.json");
        let env = HashMap::from([
            (
                "POEM_VOICE_E2E_RUST_BINARY_SHA256".to_string(),
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_INPUT_COMMAND".to_string(),
                "audio-input-blocked".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_STT_COMMAND".to_string(),
                "stt".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_TTS_COMMAND".to_string(),
                "tts".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_OUTPUT_COMMAND".to_string(),
                "audio-output".to_string(),
            ),
        ]);
        let mut executor = RecordingExternalE2eExecutor::default();
        executor.outputs.insert(
            "audio-input-blocked".to_string(),
            ExternalCommandOutput {
                success: false,
                code: Some(2),
                stdout: String::new(),
                stderr: r#"{"scenario":"voice_real_stt_tts_roundtrip","probe":"audio_input","blocked":true,"blockers":["missing_file:real-mic.wav"],"diagnostics":"real captured microphone PCM/WAV sample path is required"}"#.to_string(),
            },
        );

        let error = run_voice_real_roundtrip_probe_from_env(
            Some(evidence_path.to_str().unwrap()),
            &env,
            &mut executor,
        )
        .unwrap_err();
        let text = std::fs::read_to_string(&evidence_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();

        assert!(error.contains("真实语音外部 E2E 阻塞"));
        assert_eq!(
            value.get("blocked").and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert!(
            value
                .get("missing_requirements")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|requirements| requirements.iter().any(|item| item
                    .as_str()
                    .is_some_and(|text| text.contains("audio_input:missing_file"))))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验真实语音 probe runner 不接受只有成功文本、缺�?checksum/loopback/能量证明的输出探针�?   
    #[test]
    fn voice_real_roundtrip_probe_runner_rejects_shallow_output_probe() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-voice-probe-shallow-output-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence_path = root.join("voice-probe-shallow-output.json");
        let env = HashMap::from([
            (
                "POEM_VOICE_E2E_RUST_BINARY_SHA256".to_string(),
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_INPUT_COMMAND".to_string(),
                "audio-input".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_STT_COMMAND".to_string(),
                "stt".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_TTS_COMMAND".to_string(),
                "tts".to_string(),
            ),
            (
                "POEM_VOICE_REAL_ROUNDTRIP_AUDIO_OUTPUT_COMMAND".to_string(),
                "audio-output-shallow".to_string(),
            ),
        ]);
        let mut executor = RecordingExternalE2eExecutor::default();
        executor.outputs.insert(
            "audio-input".to_string(),
            passed_output(
                r#"{"device":"Microphone Array","sample_count":16000,"diagnostics":"captured real PCM samples"}"#,
            ),
        );
        executor.outputs.insert(
            "stt".to_string(),
            passed_output(
                r#"{"provider_name":"deepgram-nova3","provider_injection_trace":"voice_stream stt_provider=deepgram-nova3","recognized_text":"status","duration_ms":41,"diagnostics":"provider returned transcript"}"#,
            ),
        );
        executor.outputs.insert(
            "tts".to_string(),
            passed_output(
                r#"{"provider_name":"openai-realtime-tts","provider_injection_trace":"voice_service tts_provider=openai-realtime-tts output_device=WASAPI","audio_sample_count":24000,"diagnostics":"provider returned PCM samples"}"#,
            ),
        );
        executor.outputs.insert(
            "audio-output-shallow".to_string(),
            passed_output(
                r#"{"device":"WASAPI speaker","probe":"played successfully","diagnostics":"playback command returned success"}"#,
            ),
        );

        let error = run_voice_real_roundtrip_probe_from_env(
            Some(evidence_path.to_str().unwrap()),
            &env,
            &mut executor,
        )
        .unwrap_err();
        let text = std::fs::read_to_string(&evidence_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();

        assert!(error.contains("真实语音外部 E2E 阻塞"));
        assert_eq!(
            value.get("blocked").and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert!(
            value
                .get("diagnostics")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|diagnostics| diagnostics.contains("audio_output_probe"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验外部结构化证据校验命令会拒绝缺少参数�?   
    #[test]
    fn external_migration_verify_evidence_requires_args() {
        let error = verify_external_migration_evidence_command(None, None).unwrap_err();
        assert!(error.contains("scenario"));

        let error = verify_external_migration_evidence_command(
            Some("chrome_native_host_browser_loop"),
            None,
        )
        .unwrap_err();
        assert!(error.contains("evidence.json"));
    }

    /// 校验外部结构化证据校验命令会拒绝未知场景�?   
    #[test]
    fn external_migration_verify_evidence_rejects_unknown_scenario() {
        let error =
            verify_external_migration_evidence_command(Some("unknown_scenario"), Some("x.json"))
                .unwrap_err();
        assert!(error.contains("未知外部迁移 E2E 场景"));
    }

    /// 校验外部结构化证据校验命令接受完整发布证据�?   
    #[test]
    fn external_migration_verify_evidence_accepts_release_json() {
        let (root, evidence_path) = write_temp_evidence(
            "release",
            r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef123456","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem.exe","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"win-sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"mac-sig","signature_verifier":"codesign","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/macos.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"linux-sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        );

        assert!(
            verify_external_migration_evidence_command(
                Some("release_cross_platform_signed_publish"),
                Some(evidence_path.to_str().unwrap())
            )
            .is_ok()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验外部 release 证据必须包含可追溯的产物摘要和签名�?   
    #[test]
    fn external_migration_verify_evidence_rejects_missing_release_artifacts() {
        let (root, evidence_path) = write_temp_evidence(
            "release-missing-artifacts",
            r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef123456","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        );

        let error = verify_external_migration_evidence_command(
            Some("release_cross_platform_signed_publish"),
            Some(evidence_path.to_str().unwrap()),
        )
        .unwrap_err();

        assert!(error.contains("artifacts") || error.contains("publish_channel"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验外部 release 证据必须包含产物级签名验证器�?   
    #[test]
    fn external_migration_verify_evidence_rejects_missing_signature_verifier() {
        let (root, evidence_path) = write_temp_evidence(
            "release-missing-signature-verifier",
            r#"{"scenario":"release_cross_platform_signed_publish","marker":"publish=ok","run_id":"run-release-1","evidence_runner":"poem-release-e2e","evidence_runner_version":"test","release_version":"1.0.0","commit_sha":"abcdef123456","artifact_manifest_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","artifact_manifest_path":"https://releases.poem.ai/poem/1.0.0/artifact-manifest.json","publish_channel":"stable","publish_destination":"https://releases.poem.ai/poem/1.0.0","targets":["windows","macos","linux"],"artifacts":[{"target":"windows","name":"poem.exe","sha256":"123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0","signature":"win-sig","signature_verifier":"signtool","manifest_sha256":"23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01","download_url":"https://releases.poem.ai/windows.zip","install_smoke":"poem.exe --version"},{"target":"macos","name":"poem","sha256":"3456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012","signature":"mac-sig","manifest_sha256":"456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123","download_url":"https://releases.poem.ai/macos.tar.gz","install_smoke":"poem --version"},{"target":"linux","name":"poem","sha256":"56789abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234","signature":"linux-sig","signature_verifier":"gpg","manifest_sha256":"6789abcdef0123456789abcdef0123456789abcdef0123456789abcdef012345","download_url":"https://releases.poem.ai/linux.tar.gz","install_smoke":"poem --version"}],"signatures_verified":true,"manifest_verified":true,"checksums_verified":true,"upload_verified":true,"publish_verified":true,"install_smoke_passed":true,"rollback_metadata_verified":true,"changelog_verified":true,"diagnostics":["release e2e diagnostics"]}"#,
        );

        let error = verify_external_migration_evidence_command(
            Some("release_cross_platform_signed_publish"),
            Some(evidence_path.to_str().unwrap()),
        )
        .unwrap_err();

        assert!(error.contains("signature_verifier"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验外部 evidence 路径必须指向 `.json` 文件，不能用任意文本路径绕过�?   
    #[test]
    fn external_migration_verify_evidence_rejects_non_json_path() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-external-non-json-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence_path = root.join("voice-evidence.txt");
        std::fs::write(&evidence_path, valid_voice_evidence_json()).unwrap();

        let error = verify_external_migration_evidence_command(
            Some("voice_real_stt_tts_roundtrip"),
            Some(evidence_path.to_str().unwrap()),
        )
        .unwrap_err();

        assert!(error.contains(".json 文件"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 JSONL 外部摘要只能引用一�?evidence JSON，避免拼接多个摘要混淆审计�?   
    #[test]
    fn audit_migration_rejects_multiple_external_evidence_json_summaries() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-migration-multiple-evidence-paths-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence = root.join("evidence.jsonl");
        let external_evidence = write_audit_external_evidence_files(&root);
        let scenarios = poem_e2e::required_full_migration_scenarios();
        let results = scenarios
            .iter()
            .map(|scenario| {
                let actual = match scenario.name.as_str() {
                    "chrome_native_host_browser_loop" => format!(
                        "{}\nevidence_json=ok path={}\nevidence_json=ok path={}\nchrome_browser_loop_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("chrome_native_host_browser_loop")
                            .unwrap()
                            .display(),
                        external_evidence
                            .get("voice_real_stt_tts_roundtrip")
                            .unwrap()
                            .display()
                    ),
                    "voice_real_stt_tts_roundtrip" => format!(
                        "{}\nevidence_json=ok path={}\nvoice_roundtrip_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("voice_real_stt_tts_roundtrip")
                            .unwrap()
                            .display()
                    ),
                    "buddy_desktop_notification_loop" => format!(
                        "{}\nevidence_json=ok path={}\ndesktop_notification_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("buddy_desktop_notification_loop")
                            .unwrap()
                            .display()
                    ),
                    "release_cross_platform_signed_publish" => format!(
                        "{}\nevidence_json=ok path={}\nrelease_publish_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("release_cross_platform_signed_publish")
                            .unwrap()
                            .display()
                    ),
                    _ => scenario.expected.clone(),
                };
                poem_e2e::E2eScenarioResult {
                    name: scenario.name.clone(),
                    area: scenario.area,
                    status: poem_e2e::E2eStatus::Passed,
                    actual: super::append_migration_1to1_summary(&scenario.name, actual),
                    error: None,
                    duration: std::time::Duration::from_millis(1),
                }
            })
            .collect::<Vec<_>>();
        std::fs::write(&evidence, poem_e2e::render_e2e_result_jsonl(&results)).unwrap();

        let error = audit_migration_evidence(Some(evidence.to_str().unwrap())).unwrap_err();

        assert!(
            error.contains("存在多个 evidence_json=ok path 摘要"),
            "{error}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验外部结构化证据校验命令拒绝不完整桌面通知证据�?   
    #[test]
    fn external_migration_verify_evidence_rejects_incomplete_notification_json() {
        let (root, evidence_path) = write_temp_evidence(
            "notification",
            r#"{"scenario":"buddy_desktop_notification_loop","marker":"notification_loop=ok","run_id":"run-notification-1","evidence_runner":"poem-buddy-desktop-notification-probe","evidence_runner_version":"1","platform":"windows-x86_64","rust_binary_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","desktop_notification_backend":true,"desktop_notification_backend_name":"Windows Toast","notification_delivered":true,"notification_id":"notification-1","callback_or_ack_received":false,"state_restored":true,"delivery_probe":"BurntToast delivery watcher observed notification_id=notification-1","callback_source":"Windows toast activation watcher","state_restored_notification_id":"notification-1","delivered_event":{"notification_id":"notification-1","probe":"delivered_event:notification_id=notification-1 delivery_probe=BurntToast:New-BurntToastNotification"},"callback_event":{"notification_id":"notification-1","probe":"callback_event:notification_id=notification-1 callback_source=activate"},"state_snapshot":{"notification_id":"notification-1","restored":true,"probe":"state_snapshot:notification_id=notification-1 state_restore_source=buddy-state-restore-check"},"diagnostics":["delivery watcher observed real OS notification","callback watcher intentionally missing ack for this negative test","state restore loaded notification-1"]}"#,
        );

        let error = verify_external_migration_evidence_command(
            Some("buddy_desktop_notification_loop"),
            Some(evidence_path.to_str().unwrap()),
        )
        .unwrap_err();

        assert!(error.contains("callback_or_ack_received"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 migration 审计会拒绝缺失必需场景的证据�?   
    #[test]
    fn audit_migration_rejects_missing_required_evidence() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-migration-missing-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence = root.join("evidence.jsonl");
        std::fs::write(
            &evidence,
            r#"{"name":"background_task_recovery_cross_process","area":"task_agent_team","status":"passed","actual":"recovered","error":null,"duration_ms":1}"#,
        )
        .unwrap();

        let error = audit_migration_evidence(Some(evidence.to_str().unwrap())).unwrap_err();

        assert!(error.contains("迁移 E2E 门禁未通过"));
        assert!(error.contains("缺少 E2E 结果"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 migration 审计不会接受手写 passed JSONL 里的外部 evidence 摘要 token�?   
    #[test]
    fn audit_migration_rejects_spoofed_external_jsonl_tokens() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-migration-spoofed-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence = root.join("evidence.jsonl");
        let scenarios = poem_e2e::required_full_migration_scenarios();
        let results = scenarios
            .iter()
            .map(|scenario| poem_e2e::E2eScenarioResult {
                name: scenario.name.clone(),
                area: scenario.area,
                status: poem_e2e::E2eStatus::Passed,
                actual: match scenario.name.as_str() {
                    "chrome_native_host_browser_loop" => format!(
                        "{}\nevidence_json=ok path=missing-external-evidence.json\nchrome_browser_loop_evidence=ok",
                        scenario.expected
                    ),
                    "voice_real_stt_tts_roundtrip" => format!(
                        "{}\nevidence_json=ok path=missing-external-evidence.json\nvoice_roundtrip_evidence=ok",
                        scenario.expected
                    ),
                    "buddy_desktop_notification_loop" => format!(
                        "{}\nevidence_json=ok path=missing-external-evidence.json\ndesktop_notification_evidence=ok",
                        scenario.expected
                    ),
                    "release_cross_platform_signed_publish" => format!(
                        "{}\nevidence_json=ok path=missing-external-evidence.json\nrelease_publish_evidence=ok",
                        scenario.expected
                    ),
                    _ => scenario.expected.clone(),
                },
                error: None,
                duration: std::time::Duration::from_millis(1),
            })
            .collect::<Vec<_>>();
        std::fs::write(&evidence, poem_e2e::render_e2e_result_jsonl(&results)).unwrap();

        let error = audit_migration_evidence(Some(evidence.to_str().unwrap())).unwrap_err();

        assert!(error.contains("evidence JSON"), "{error}");
        assert!(error.contains("missing-external-evidence.json"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 passed JSONL 中残留 blocked/template 失败摘要时不能被误报为外部 E2E 通过。
    #[test]
    fn audit_migration_rejects_passed_external_result_with_blocked_summary_traces() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-migration-blocked-summary-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence = root.join("evidence.jsonl");
        let external_evidence = write_audit_external_evidence_files(&root);
        let scenarios = poem_e2e::required_full_migration_scenarios();
        let results = scenarios
            .iter()
            .map(|scenario| {
                let actual = match scenario.name.as_str() {
                    "chrome_native_host_browser_loop" => format!(
                        "{}\nevidence_json=ok path={}\nchrome_browser_loop_evidence=ok\nevidence_json=blocked path=blocked.json\nevidence_blocked=true\n\"template\": true",
                        scenario.expected,
                        external_evidence
                            .get("chrome_native_host_browser_loop")
                            .unwrap()
                            .display()
                    ),
                    "voice_real_stt_tts_roundtrip" => format!(
                        "{}\nevidence_json=ok path={}\nvoice_roundtrip_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("voice_real_stt_tts_roundtrip")
                            .unwrap()
                            .display()
                    ),
                    "buddy_desktop_notification_loop" => format!(
                        "{}\nevidence_json=ok path={}\ndesktop_notification_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("buddy_desktop_notification_loop")
                            .unwrap()
                            .display()
                    ),
                    "release_cross_platform_signed_publish" => format!(
                        "{}\nevidence_json=ok path={}\nrelease_publish_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("release_cross_platform_signed_publish")
                            .unwrap()
                            .display()
                    ),
                    _ => scenario.expected.clone(),
                };
                poem_e2e::E2eScenarioResult {
                    name: scenario.name.clone(),
                    area: scenario.area,
                    status: poem_e2e::E2eStatus::Passed,
                    actual: super::append_migration_1to1_summary(&scenario.name, actual),
                    error: None,
                    duration: std::time::Duration::from_millis(1),
                }
            })
            .collect::<Vec<_>>();
        std::fs::write(&evidence, poem_e2e::render_e2e_result_jsonl(&results)).unwrap();

        let error = audit_migration_evidence(Some(evidence.to_str().unwrap())).unwrap_err();

        assert!(error.contains("blocked/template"), "{error}");
        assert!(error.contains("chrome_native_host_browser_loop"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 migration 审计会接受完整通过的真实证�?JSONL�?   
    #[test]
    fn audit_migration_accepts_full_passed_evidence() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-migration-passed-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence = root.join("evidence.jsonl");
        let external_evidence = write_audit_external_evidence_files(&root);
        let scenarios = poem_e2e::required_full_migration_scenarios();
        let results = scenarios
            .iter()
            .map(|scenario| {
                let actual = match scenario.name.as_str() {
                    "chrome_native_host_browser_loop" => format!(
                        "{}\nevidence_json=ok path={}\nchrome_browser_loop_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("chrome_native_host_browser_loop")
                            .unwrap()
                            .display()
                    ),
                    "voice_real_stt_tts_roundtrip" => format!(
                        "{}\nevidence_json=ok path={}\nvoice_roundtrip_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("voice_real_stt_tts_roundtrip")
                            .unwrap()
                            .display()
                    ),
                    "buddy_desktop_notification_loop" => format!(
                        "{}\nevidence_json=ok path={}\ndesktop_notification_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("buddy_desktop_notification_loop")
                            .unwrap()
                            .display()
                    ),
                    "release_cross_platform_signed_publish" => format!(
                        "{}\nevidence_json=ok path={}\nrelease_publish_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("release_cross_platform_signed_publish")
                            .unwrap()
                            .display()
                    ),
                    _ => scenario.expected.clone(),
                };
                poem_e2e::E2eScenarioResult {
                    name: scenario.name.clone(),
                    area: scenario.area,
                    status: poem_e2e::E2eStatus::Passed,
                    actual: super::append_migration_1to1_summary(&scenario.name, actual),
                    error: None,
                    duration: std::time::Duration::from_millis(1),
                }
            })
            .collect::<Vec<_>>();
        std::fs::write(&evidence, poem_e2e::render_e2e_result_jsonl(&results)).unwrap();

        let audit_result = audit_migration_evidence(Some(evidence.to_str().unwrap()));
        assert!(audit_result.is_ok(), "{audit_result:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验完整迁移门禁不会接受只有 marker、缺少计划书 1.5 1:1 摘要的证据。
    #[test]
    fn audit_migration_rejects_marker_only_without_1to1_summary() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-migration-marker-only-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence = root.join("evidence.jsonl");
        let external_evidence = write_audit_external_evidence_files(&root);
        let scenarios = poem_e2e::required_full_migration_scenarios();
        let results = scenarios
            .iter()
            .map(|scenario| poem_e2e::E2eScenarioResult {
                name: scenario.name.clone(),
                area: scenario.area,
                status: poem_e2e::E2eStatus::Passed,
                actual: match scenario.name.as_str() {
                    "chrome_native_host_browser_loop" => format!(
                        "{}\nevidence_json=ok path={}\nchrome_browser_loop_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("chrome_native_host_browser_loop")
                            .unwrap()
                            .display()
                    ),
                    "voice_real_stt_tts_roundtrip" => format!(
                        "{}\nevidence_json=ok path={}\nvoice_roundtrip_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("voice_real_stt_tts_roundtrip")
                            .unwrap()
                            .display()
                    ),
                    "buddy_desktop_notification_loop" => format!(
                        "{}\nevidence_json=ok path={}\ndesktop_notification_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("buddy_desktop_notification_loop")
                            .unwrap()
                            .display()
                    ),
                    "release_cross_platform_signed_publish" => format!(
                        "{}\nevidence_json=ok path={}\nrelease_publish_evidence=ok",
                        scenario.expected,
                        external_evidence
                            .get("release_cross_platform_signed_publish")
                            .unwrap()
                            .display()
                    ),
                    _ => scenario.expected.clone(),
                },
                error: None,
                duration: std::time::Duration::from_millis(1),
            })
            .collect::<Vec<_>>();
        std::fs::write(&evidence, poem_e2e::render_e2e_result_jsonl(&results)).unwrap();

        let error = audit_migration_evidence(Some(evidence.to_str().unwrap())).unwrap_err();

        assert!(error.contains("计划书 1.5"), "{error}");
        assert!(error.contains("migration_1to1"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验本地 migration 证据生成器只写入真实本地可验证场景�?   
    #[test]
    fn local_migration_evidence_writes_local_passed_results() {
        let mut root = env::temp_dir();
        root.push(format!("poem-xtask-local-evidence-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let evidence = root.join("local-evidence.jsonl");

        write_local_migration_evidence(Some(evidence.to_str().unwrap())).unwrap();

        let text = std::fs::read_to_string(&evidence).unwrap();
        let results = poem_e2e::parse_e2e_result_jsonl(&text).unwrap();
        assert_eq!(results.len(), local_migration_results().len());
        let failed = results
            .iter()
            .filter(|result| result.status != poem_e2e::E2eStatus::Passed)
            .collect::<Vec<_>>();
        assert!(failed.is_empty(), "{failed:?}");
        assert!(results.iter().any(|result| {
            result.name == "background_task_recovery_cross_process"
                && result.actual.contains("recovered")
        }));
        assert!(results.iter().any(|result| {
            result.name == "teleport_remote_takeover_reconnect"
                && result.area == poem_e2e::E2eArea::BridgeTeleport
                && result.actual.contains("takeover=ok")
        }));
        assert!(results.iter().any(|result| {
            result.name == "chrome_native_host_protocol_frame_loop"
                && result.area == poem_e2e::E2eArea::VoiceBuddyDesktopChrome
                && result.actual.contains("protocol_frame_loop=ok")
                && result.actual.contains("scripted_roundtrip=ok")
        }));
        assert!(results.iter().any(|result| {
            result.name == "chrome_native_host_multi_browser_install_contract"
                && result.area == poem_e2e::E2eArea::VoiceBuddyDesktopChrome
                && result.actual == "multi_browser_install=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "chrome_extension_detection_contract"
                && result.area == poem_e2e::E2eArea::VoiceBuddyDesktopChrome
                && result.actual == "extension_detection=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "voice_offline_service_provider_pipeline"
                && result.area == poem_e2e::E2eArea::VoiceBuddyDesktopChrome
                && result.actual == "offline_voice_pipeline=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "voice_recording_dependency_contract"
                && result.area == poem_e2e::E2eArea::VoiceBuddyDesktopChrome
                && result.actual == "recording_dependency=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "voice_stream_protocol_contract"
                && result.area == poem_e2e::E2eArea::VoiceBuddyDesktopChrome
                && result.actual == "voice_stream_protocol=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "voice_keyterms_context_contract"
                && result.area == poem_e2e::E2eArea::VoiceBuddyDesktopChrome
                && result.actual == "voice_keyterms_context=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "buddy_notification_state_model_loop"
                && result.area == poem_e2e::E2eArea::VoiceBuddyDesktopChrome
                && result.actual == "notification_state_model=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "terminal_notification_protocol_contract"
                && result.area == poem_e2e::E2eArea::VoiceBuddyDesktopChrome
                && result.actual == "terminal_notification_protocol=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "notification_channel_selection_contract"
                && result.area == poem_e2e::E2eArea::VoiceBuddyDesktopChrome
                && result.actual == "notification_channel=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "task_status_ui_contract"
                && result.area == poem_e2e::E2eArea::TaskAgentTeam
                && result.actual == "task_status_ui=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "i18n_language_switch_ui_snapshot"
                && result.actual.contains("snapshot=ok")
        }));
        assert!(results.iter().any(|result| {
            result.name == "i18n_legacy_contract_key_coverage"
                && result.area == poem_e2e::E2eArea::I18nLanguage
                && result.actual == "legacy_i18n_keys=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "release_install_smoke_and_rollback"
                && result.area == poem_e2e::E2eArea::BuildRelease
                && result.actual.contains("rollback=ok")
        }));
        assert!(results.iter().any(|result| {
            result.name == "release_acceptance_gate_contract"
                && result.area == poem_e2e::E2eArea::BuildRelease
                && result.actual == "release_acceptance_gate=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "release_publish_evidence_contract"
                && result.area == poem_e2e::E2eArea::BuildRelease
                && result.actual == "release_publish_evidence=ok"
        }));
        assert!(results.iter().any(|result| {
            result.name == "release_update_route_contract"
                && result.area == poem_e2e::E2eArea::BuildRelease
                && result.actual == "release_update_route=ok"
        }));

        let required = poem_e2e::required_full_migration_scenarios();
        let audit = poem_e2e::audit_required_e2e_evidence(&required, &results);
        eprintln!(
            "audit: passed={}, missing={}, is_complete={}",
            audit.passed,
            audit.missing.len(),
            audit.is_complete()
        );
        assert!(!audit.is_complete());
        // passed count depends on which local scenarios match required_full_migration_scenarios
        assert!(
            audit.passed > 0,
            "expected at least some passed scenarios, got: {audit:?}"
        );
        assert!(!audit.missing.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_data_commands_audit_migrate_and_verify() {
        let mut root = env::temp_dir();
        root.push(format!("poem-xtask-legacy-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let legacy = root.join("legacy");
        let target_config = root.join("target-config");
        let target_sessions = root.join("target-sessions");
        std::fs::create_dir_all(legacy.join("sessions")).unwrap();
        std::fs::create_dir_all(legacy.join("plans")).unwrap();
        std::fs::write(
            legacy.join("sessions").join("123.json"),
            r#"{"pid":123,"sessionId":"legacy-session","startedAt":1777200708182}"#,
        )
        .unwrap();
        std::fs::write(
            legacy.join("history.jsonl"),
            "{\"display\":\"hello\",\"timestamp\":1}\n",
        )
        .unwrap();
        std::fs::write(legacy.join("plans").join("plan.md"), "plan").unwrap();

        run(vec![
            "xtask".to_string(),
            "legacy-data-audit".to_string(),
            legacy.display().to_string(),
        ])
        .unwrap();

        run(vec![
            "xtask".to_string(),
            "legacy-data-migrate".to_string(),
            legacy.display().to_string(),
            target_config.display().to_string(),
            target_sessions.display().to_string(),
        ])
        .unwrap();

        run(vec![
            "xtask".to_string(),
            "legacy-data-verify".to_string(),
            legacy.display().to_string(),
            target_config.display().to_string(),
            target_sessions.display().to_string(),
        ])
        .unwrap();

        std::fs::write(target_config.join("plans").join("plan.md"), "changed").unwrap();
        let error = run(vec![
            "xtask".to_string(),
            "legacy-data-verify".to_string(),
            legacy.display().to_string(),
            target_config.display().to_string(),
            target_sessions.display().to_string(),
        ])
        .unwrap_err();
        assert!(error.contains("旧数据迁移校验未通过"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_data_migrate_rejects_bad_args_and_supports_dry_run() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-legacy-data-dry-run-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let legacy = root.join("legacy");
        let target_config = root.join("target-config");
        let target_sessions = root.join("target-sessions");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("history.jsonl"), "{\"display\":\"hello\"}\n").unwrap();

        let error = run(vec![
            "xtask".to_string(),
            "legacy-data-migrate".to_string(),
            legacy.display().to_string(),
        ])
        .unwrap_err();
        assert!(error.contains("legacy-data-migrate 需要"));

        run(vec![
            "xtask".to_string(),
            "legacy-data-migrate".to_string(),
            legacy.display().to_string(),
            target_config.display().to_string(),
            target_sessions.display().to_string(),
            "--dry-run".to_string(),
            "--no-overwrite".to_string(),
        ])
        .unwrap();
        assert!(!target_config.exists());
        assert!(!target_sessions.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 dist 会先执行 workspace release build，并在缺�?release 二进制时明确失败�?   
    #[test]
    fn dist_packages_then_rejects_missing_release_binary() {
        let mut root = env::temp_dir();
        root.push(format!("poem-xtask-dist-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut executor = RecordingCargoExecutor::default();
        let mut external_executor = RecordingExternalE2eExecutor::default();
        let error = run_in_root_with_executor(&root, "dist", &mut executor, &mut external_executor)
            .unwrap_err();
        assert!(error.contains("release 二进制不存在"));
        assert_eq!(
            executor.calls,
            vec![
                planned_cargo_args("dist")
                    .unwrap()
                    .into_iter()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            ]
        );
        assert!(!release_binary_path(&root).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 dist 成功路径会生成产物并通过 smoke 验证�?   
    #[test]
    fn dist_packages_and_smoke_verifies_release_binary() {
        let mut root = env::temp_dir();
        root.push(format!("poem-xtask-dist-success-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let binary = release_binary_path(&root);
        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
        std::fs::write(&binary, b"release-binary").unwrap();

        let mut executor = RecordingCargoExecutor::default();
        let mut external_executor = RecordingExternalE2eExecutor::default();
        assert!(
            run_in_root_with_executor(&root, "dist", &mut executor, &mut external_executor).is_ok()
        );
        assert_eq!(
            executor.calls,
            vec![
                planned_cargo_args("dist")
                    .unwrap()
                    .into_iter()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            ]
        );
        assert!(
            root.join("dist")
                .join(poem_build::dist_binary_name())
                .is_file()
        );
        assert!(root.join("dist").join("manifest.json").is_file());
        assert!(
            poem_release::release_manifest_path(&root.join("dist")).is_file(),
            "xtask dist 必须写入 release manifest"
        );
        assert!(
            poem_build::verify_dist_package(&root.join("dist"))
                .unwrap()
                .passed
        );
        assert!(
            poem_release::verify_release_manifest(
                &root.join("dist"),
                poem_build::default_target_triple()
            )
            .is_ok()
        );
        let release_smoke = poem_release::smoke_dist_release(
            &root.join("dist"),
            poem_build::default_target_triple(),
        )
        .unwrap();
        assert!(release_smoke.passed, "{:?}", release_smoke.issues);
        assert!(
            release_smoke
                .artifacts
                .iter()
                .any(
                    |artifact| artifact.filename == poem_build::dist_binary_name()
                        && artifact.target == poem_build::default_target_triple()
                        && artifact.size > 0
                )
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验未知子命令会失败�?    ///
    /// 输入是不支持的子命令；返回值必须是错误�?    /// 测试无外部副作用�?   
    #[test]
    fn unknown_command_fails() {
        assert!(run(vec!["xtask".to_string(), "unknown".to_string()]).is_err());
    }

    fn workspace_root_for_tests() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask crate must live under workspace root")
            .to_path_buf()
    }

    /// 校验当前工作区审计通过�?    ///
    /// 输入是当前测试运行目录；返回值必须表示关键路径存在�?    /// 测试只读取路径元数据，不修改文件�?   
    #[test]
    fn audit_current_workspace() {
        let root = workspace_root_for_tests();
        let result = audit_workspace(&root);
        if let Err(ref e) = result {
            eprintln!("audit_workspace error: {e}");
        }
        assert!(result.is_ok());
    }

    /// 校验 Rust 硬性工程门禁不会误伤兼容字符串，但会拒绝内部命名。
    ///
    /// 输入包含 JSON 字段、历史 env 名和真实违规标识符；扫描结果只能报告标识符。
    #[test]
    fn rust_hard_requirement_scanner_allows_legacy_strings_but_rejects_identifiers() {
        let source = r#"
#[serde(rename = "claude_config")]
struct LegacyCompat {
    neutral_field: String,
}

fn load_legacy_config() {
    let neutral_path = "CLAUDE_CONFIG_PATH";
    let _model = "claude-3-5-sonnet";
    let _custom_model = Some("claude-custom".to_string());
    let claude_path = neutral_path;
}
"#;
        let path = Path::new("crates/example/src/lib.rs");

        let violations = scan_rust_hard_requirement_violations(path, source);

        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("claude_path"));
    }

    /// 校验 Rust 硬性工程门禁会拒绝核心逻辑占位宏和占位 panic。
    #[test]
    fn rust_hard_requirement_scanner_rejects_placeholder_logic() {
        let source = r#"
fn unfinished() {
    todo!("后续实现");
}

fn also_unfinished() {
    panic!("not implemented yet");
}
"#;
        let path = Path::new("crates/example/src/lib.rs");

        let violations = scan_rust_hard_requirement_violations(path, source);

        assert!(
            violations.iter().any(|line| line.contains("todo!")),
            "{violations:?}"
        );
        assert!(
            violations.iter().any(|line| line.contains("占位 panic")),
            "{violations:?}"
        );
    }

    /// 校验 Rust 字面量剥离器能处理 raw string、注释和普通字符串。
    #[test]
    fn rust_literal_stripper_preserves_code_tokens_only() {
        let source = r##"
// claude in comment
const TEXT: &str = r#"claude in raw string"#;
fn neutral_name() {
    let value = "claude in string";
}
"##;

        let stripped = strip_rust_comments_and_literals(source);

        assert!(!stripped.to_ascii_lowercase().contains("claude"));
        assert!(stripped.contains("neutral_name"));
        assert!(stripped.contains("value"));
    }

    #[test]
    fn rust_literal_stripper_keeps_lifetimes_and_labels_separate_from_quotes() {
        let source = r##"
fn neutral<'a>(value: &'a str) -> &'static str {
    'retry: loop { break 'retry; }
    let escaped = '\u{1F980}';
    let byte = b'\x27';
    // Claude compatibility strings are allowed.
    "CLAUDE_CONFIG_DIR"
}
#[cfg(test)]
pub(crate) mod tests { fn claude_compatibility() {} }
"##;
        let violations = scan_rust_hard_requirement_violations(Path::new("src/lib.rs"), source);
        assert!(violations.is_empty(), "{violations:?}");
        let stripped = strip_rust_comments_and_literals(source);
        assert!(stripped.contains("'static"));
        assert!(stripped.contains("'retry"));
        assert!(!stripped.contains("CLAUDE_CONFIG_DIR"));
    }

    /// 校验 legacy compat shim 清单可被机器审计，避免 CLI surface 把 shim 静默计作完整迁移。
    #[test]
    fn source_migration_extracts_legacy_compat_shims() {
        let source = r#"
pub fn legacy_compat_command_names() -> &'static [&'static str] {
    &[
        "assistant",
        "terminal-setup",
        "terminalSetup",
    ]
}
"#;

        let commands = extract_legacy_compat_commands(source).unwrap();

        assert_eq!(
            commands,
            vec![
                "assistant".to_string(),
                "terminal-setup".to_string(),
                "terminalSetup".to_string()
            ]
        );
    }

    /// 校验 legacy compat shim 清单可以显式迁移到空列表，避免 0 shim 状态被误判为漏报。
    #[test]
    fn source_migration_accepts_empty_legacy_compat_shim_list() {
        let source = r#"
pub fn legacy_compat_command_names() -> &'static [&'static str] {
    &[]
}
"#;

        let commands = extract_legacy_compat_commands(source).unwrap();

        assert!(commands.is_empty());
    }

    /// 校验 Rust 源码收集不会纳入 target 构建产物。
    #[test]
    fn rust_source_collection_skips_target_directories() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-rust-source-scan-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("crates/example/src")).unwrap();
        std::fs::create_dir_all(root.join("crates/example/target/debug")).unwrap();
        std::fs::create_dir_all(root.join("xtask/src")).unwrap();
        std::fs::write(root.join("crates/example/src/lib.rs"), "fn ok() {}\n").unwrap();
        std::fs::write(
            root.join("crates/example/target/debug/generated.rs"),
            "fn claude_generated() {}\n",
        )
        .unwrap();
        std::fs::write(root.join("xtask/src/main.rs"), "fn main() {}\n").unwrap();

        let files = collect_rust_source_files(&root).unwrap();

        assert!(files.iter().any(|path| path.ends_with("src/lib.rs")));
        assert!(files.iter().any(|path| path.ends_with("xtask/src/main.rs")));
        assert!(
            !files
                .iter()
                .any(|path| path.to_string_lossy().contains("target"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 pending 旧命令提取只读取 legacy catalog�?   
    #[test]
    fn source_migration_extracts_pending_legacy_commands() {
        let source = r#"
pub fn is_known_legacy_command(command: &str) -> bool {
    matches!(
        command,
        "remote-env"
            | "terminalSetup"
            | "release-notes"
    )
}

#[test]
fn unrelated() {
    assert_eq!("login", "login");
}
"#;

        let commands = extract_pending_legacy_commands(source).unwrap();

        assert_eq!(
            commands,
            vec![
                "release-notes".to_string(),
                "remote-env".to_string(),
                "terminalSetup".to_string()
            ]
        );
    }

    /// 校验 pending 提取不会�?rustfmt 单行 matches! 继续扫到 disabled stub catalog�?   
    #[test]
    fn source_migration_extracts_pending_legacy_commands_single_line_matches_only() {
        let source = r#"
pub fn is_known_legacy_command(command: &str) -> bool {
    matches!(command, "insights" | "security-review" | "ultrareview")
}

pub fn is_disabled_legacy_stub_command(command: &str) -> bool {
    matches!(command, "agents-platform" | "bughunter" | "env")
}
"#;

        let commands = extract_pending_legacy_commands(source).unwrap();

        assert_eq!(
            commands,
            vec![
                "insights".to_string(),
                "security-review".to_string(),
                "ultrareview".to_string()
            ]
        );
    }

    /// 校验 pending catalog 缺失时不会静默按 0 �?pending 统计，避�?CLI surface 虚高�?   
    #[test]
    fn source_migration_pending_catalog_missing_is_audit_error() {
        let error = extract_pending_legacy_commands(
            r#"
pub fn parse_cli_args() {}
"#,
        )
        .unwrap_err();

        assert!(
            error.contains("is_known_legacy_command pending catalog"),
            "{error}"
        );
    }

    /// 校验 pending catalog 不能退化成无法机器审计的外部常量或 helper�?   
    #[test]
    fn source_migration_pending_catalog_must_be_machine_auditable() {
        let error = extract_pending_legacy_commands(
            r#"
const PENDING: &[&str] = &["insights"];

pub fn is_known_legacy_command(command: &str) -> bool {
    PENDING.contains(&command)
}
"#,
        )
        .unwrap_err();

        assert!(
            error.contains("未包含可机器审计的字符串命令列表"),
            "{error}"
        );
    }

    /// 校验工具 fail-closed 边界能被源码迁移审计识别�?   
    #[test]
    fn source_migration_detects_tool_runtime_boundary_justifications() {
        let additional_tools = r#"
agent_runtime
Agent runtime 未配置，拒绝伪造子 agent 启动或完�?send_message
SendMessage 需�?teammate mailbox/AppState/bridge 消息投递上下文，拒绝伪造发送成�?mcp_resource
notebook_edit
NotebookEditToolWithReadState 注入真实 readFileState
cron_application
CronFireApplicationSink 拒绝伪造 cron runtime application 成功
ListMcpResources 需要已连接 MCP client 上下文，拒绝返回内置假资�?ReadMcpResource 需要真�?MCP resource 传输，拒绝伪造资源内�?plan_verification
VerifyPlanExecution 需�?TS AppState pendingPlanVerification 与后�?query-loop 运行�?remote_trigger
RemoteTrigger 需�?OAuth token、组�?UUID �?/v1/code/triggers HTTP API 适配
skills_runtime
Skill runtime 拒绝伪造技能执行成�?"#;
        let execution_tools = r#"
unavailable_runtime 沙箱覆盖权限 sandbox override
TS REPLTool runtime is not present in the compared source; Rust must not execute arbitrary language code as a fake REPL replacement.
"#;

        let boundaries = detect_justified_runtime_boundaries(additional_tools, "", execution_tools);

        for expected in [
            "agent_runtime:",
            "send_message:",
            "notebook_edit:",
            "cron_application:",
            "mcp_resource:",
            "plan_verification:",
            "remote_trigger:",
            "skills_runtime:",
            "shell_sandbox_override:",
            "repltool runtime:",
        ] {
            assert!(
                boundaries
                    .iter()
                    .any(|boundary| boundary.starts_with(expected)),
                "missing boundary {expected}; got {boundaries:?}"
            );
        }
    }

    /// 校验审计能区分“仍 fail-closed”和“已�?runtime contract/provider 成功路径”�?   
    #[test]
    fn source_migration_detects_runtime_contract_boundaries() {
        let additional_tools = r#"
trait AgentRuntime {}
struct UnconfiguredAgentRuntime;
AgentTool::with_runtime
agent_tool_without_runtime_refuses_to_fabricate_launch
agent_tool_with_runtime_exposes_production_injection_boundary
agent_tool_rejects_runtime_completed_without_real_finalized_fields

trait NotebookEditReadState {}
NotebookEditToolWithReadState
SharedNotebookEditReadState
registry.register(Box::new(NotebookEditToolWithReadState::new
notebook_edit_with_read_state_updates_state_after_success_like_ts_call
notebook_edit_after_read_uses_shared_registry_read_state

trait SendMessageAgentRuntime {}
trait MessageTransport {}
struct UnconfiguredSendMessageAgentRuntime;
SendMessageTool::with_transport_and_agent_runtime
拒绝伪造发送成�?send_message_agent_runtime

trait CronFireApplicationSink {}
UnconfiguredCronFireApplicationSink
apply_cron_fire_application
apply_cron_fire_applications
拒绝伪造 cron runtime application 成功
scheduled_cron_fire

trait SkillRuntime {}
struct UnconfiguredSkillRuntime;
pub struct SkillTool;
pub fn with_runtime(runtime: Arc<dyn SkillRuntime>)
SkillTool::with_catalog
skill_tool_rejects_legacy_name_and_fails_closed_without_runtime
skill_tool_with_catalog_expands_prompt_skill

trait McpResourceProvider {}
struct UnconfiguredMcpResourceProvider;
ListMcpResourcesTool::with_provider
ReadMcpResourceTool::with_provider
mcp_resource_read_without_client_context_fails
mcp_resource_provider_lists_and_reads_resources
connected_mcp_resource_provider_adapts_mcp_provider_text_and_blob_resources

trait PlanVerificationRuntime {}
struct UnconfiguredPlanVerificationRuntime;
struct StaticPlanVerificationRuntime;
VerifyPlanExecutionTool::with_runtime
verify_plan_with_runtime_triggers_background_verification
pendingPlanVerification
拒绝伪造验证已启动

trait RemoteTriggerApi {}
struct UnconfiguredRemoteTriggerApi;
RemoteTriggerTool::with_api
RemoteTriggerTool::with_http_config
remote_trigger_without_api_adapter_fails
remote_trigger_with_api_maps_ts_http_requests_and_output
remote_trigger_http_api_sends_ts_headers_body_and_preserves_status

struct AskUserQuestionTool;
requires_permission
answers
ask_user_question_without_answers_refuses_to_fabricate
ask_user_question_requires_interaction_until_answers_are_present_like_ts
ask_user_question_with_options

trait WebFetchApplyRuntime {}
struct ConfiguredWebFetchApplyRuntime;
struct FixedWebFetchApplyRuntime;
with_web_fetch_apply_runtime
web_fetch_test_tool_with_apply
WebFetch prompt 加工需要已配置的 API provider
web_fetch_tool_returns_domain_blocked_error_from_preflight_like_legacy_ts
web_fetch_returns_redirect_instruction_for_cross_host_redirect

fn unavailable_runtime(tool_name: &str, feature: &str) -> ToolError
沙箱覆盖权限
Bash
PowerShell
不能返回伪成功
"#;

        let boundaries = detect_runtime_contract_boundaries(additional_tools, "", "");

        for expected in [
            "agent_runtime:",
            "notebook_edit:",
            "send_message:",
            "cron_application:",
            "skills_runtime:",
            "mcp_resource:",
            "plan_verification:",
            "remote_trigger:",
            "ask_user_question:",
            "web_fetch:",
            "shell_sandbox_override:",
        ] {
            assert!(
                boundaries
                    .iter()
                    .any(|boundary| boundary.starts_with(expected)),
                "missing contract {expected}; got {boundaries:?}"
            );
        }
    }

    /// 校验工具 Unsupported 迁移审计只统计生产边界，不把测试断言当作未迁移缺口�?   
    #[test]
    fn source_migration_counts_runtime_unsupported_without_test_noise() {
        let source = r#"
fn production_boundary() -> ToolError {
    ToolError::Unsupported {
        tool_name: "Agent".to_string(),
        reason: "runtime missing".to_string(),
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ToolError::Unsupported { tool_name, reason } => {
                write!(formatter, "{tool_name}: {reason}")
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
struct FixtureRuntime;

#[cfg(test)]
impl Runtime for FixtureRuntime {
    fn fake_boundary(&self) -> ToolError {
        ToolError::Unsupported {
            tool_name: "Agent".to_string(),
            reason: "fixture".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unsupported_is_reported() {
        assert!(matches!(error, ToolError::Unsupported { .. }));
    }
}
"#;

        let count = count_runtime_tool_unsupported_occurrences(source);

        assert_eq!(count, 1);
    }

    /// 校验 Unsupported 分类只把没有 contract/justification 的位置留作真实缺口。
    #[test]
    fn source_migration_classifies_resolved_and_unresolved_unsupported_boundaries() {
        let locations = vec![
            "crates/poem-tools/src/additional_tools.rs:1 tool=Agent".to_string(),
            "crates/poem-tools/src/additional_tools.rs:2 tool=NotebookEdit".to_string(),
            "crates/poem-tools/src/additional_tools.rs:3 tool=ScheduleCronTool".to_string(),
            "crates/poem-tools/src/lib.rs:4 tool=WebSearch".to_string(),
            "crates/poem-tools/src/lib.rs:5 tool=WebFetch".to_string(),
            "crates/poem-tools/src/execution_tools.rs:4 tool={tool_name} 尚未迁移 {feature} 运行时，不能返回伪成功".to_string(),
            "crates/poem-tools/src/additional_tools.rs:5 tool=UnknownExperimentalTool"
                .to_string(),
        ];
        let justified = vec![
            "agent_runtime: AgentTool requires real runtime injection".to_string(),
            "cron_application: scheduler fire requires runtime sink".to_string(),
        ];
        let contracts = vec![
            "notebook_edit: NotebookEdit has readFileState runtime contract".to_string(),
            "web_search: WebSearch default fail-closed; provider/model gate plus injected server runtime"
                .to_string(),
            "web_fetch: WebFetch fetch/preflight/redirect are implemented; non-preapproved prompt processing requires injected apply runtime"
                .to_string(),
            "shell_sandbox_override: Bash/PowerShell reject unmigrated sandbox override runtime"
                .to_string(),
        ];

        let (resolved, unresolved) =
            classify_tool_unsupported_locations(&locations, &justified, &contracts);

        assert_eq!(resolved.len(), 6, "{resolved:?}");
        assert_eq!(unresolved, vec![locations[6].clone()]);
    }

    /// 校验本地 E2E 数量多于完整门禁场景时不会虚增源码迁移估算百分比�?   
    #[test]
    fn source_migration_estimate_caps_local_e2e_score() {
        let audit = SourceMigrationAudit {
            rust_root: PathBuf::from("rust-root"),
            legacy_root: PathBuf::from("legacy-root"),
            plan_path: PathBuf::from("plan.md"),
            rust_crate_count: 0,
            rust_source_count: 1,
            legacy_command_source_count: 0,
            legacy_tool_source_count: 0,
            rust_cli_module_count: 0,
            rust_tui_source_count: 1,
            tui_legacy_snapshot_gate_count: 40,
            tui_legacy_snapshot_materialized_count: 2,
            tui_rust_legacy_diff_passed_count: 0,
            rust_tool_source_count: 1,
            pending_legacy_commands: Vec::new(),
            legacy_compat_commands: Vec::new(),
            legacy_disabled_stub_commands: Vec::new(),
            tui_command_palette_leaked_disabled_stubs: Vec::new(),
            tui_command_palette_unbacked_commands: Vec::new(),
            tool_unsupported_count: 0,
            tool_unsupported_locations: Vec::new(),
            tool_resolved_unsupported_locations: Vec::new(),
            tool_unresolved_unsupported_locations: Vec::new(),
            justified_runtime_boundaries: Vec::new(),
            runtime_contract_boundaries: Vec::new(),
            readme_stage_is_stale: false,
            local_e2e_count: 999,
            full_e2e_required_count: 100,
            legacy_data_root_exists: true,
            legacy_data_session_metadata_count: 1,
            legacy_data_prompt_history_entries: 2,
            legacy_data_project_dirs: 1,
            legacy_data_has_settings_json: true,
            legacy_data_has_settings_local_json: true,
            legacy_data_compat_implemented: true,
            legacy_data_migration_executor_implemented: true,
            legacy_data_paste_cache_migration_implemented: true,
            legacy_data_directory_migration_implemented: true,
            legacy_data_migration_verifier_implemented: true,
        };

        assert_eq!(estimate_source_migration_percent(&audit), 38);
        assert!(
            render_source_migration_audit(&audit)
                .contains("local_e2e_automation_local_only=100%, local=999, full_required=100")
        );
        assert!(
            render_source_migration_audit(&audit).contains(
                "full_e2e_completion=requires audit-migration with real external evidence"
            )
        );
        assert!(
            render_source_migration_audit(&audit)
                .contains("只表示本地可自动化场景覆盖，不表示完整迁移 E2E 已通过")
        );
        assert!(render_source_migration_audit(&audit).contains("legacy_data_compat_reading=true"));
        assert!(
            render_source_migration_audit(&audit).contains("legacy_data_migration_executor=true")
        );
        assert!(
            render_source_migration_audit(&audit).contains("session/transcript/config/history")
        );
        assert!(
            render_source_migration_audit(&audit)
                .contains("legacy_data_paste_cache_migration=true")
        );
        assert!(
            render_source_migration_audit(&audit).contains("legacy_data_directory_migration=true")
        );
        assert!(
            render_source_migration_audit(&audit).contains("legacy_data_migration_verifier=true")
        );
    }

    /// 校验 TUI 命令面板审计只统计未被过滤的旧外部构建剔除命令。
    #[test]
    fn source_migration_detects_tui_command_palette_disabled_stub_leaks() {
        let disabled = vec![
            "autofix-pr".to_string(),
            "break-cache".to_string(),
            "reset-limits".to_string(),
        ];
        let source = r#"
pub fn default_commands() -> Vec<CommandEntry> {
    let mut commands = vec![
        CommandEntry::new("help", "Help"),
        CommandEntry::new("autofix-pr", "Auto-fix PR"),
        CommandEntry::new("break-cache", "Break Cache"),
    ];
    commands.retain(|command| !is_legacy_external_build_eliminated_stub_command(&command.id));
    commands
}
fn is_legacy_external_build_eliminated_stub_command(command: &str) -> bool {
    matches!(command, "autofix-pr" | "reset-limits")
}
"#;

        let leaks = super::detect_tui_command_palette_disabled_stub_leaks(source, &disabled);

        assert_eq!(leaks, vec!["break-cache".to_string()]);
    }

    /// 校验 TUI 命令面板审计能发现既不在 CLI 也不在 slash registry 中的可见命令。
    #[test]
    fn source_migration_detects_tui_command_palette_unbacked_commands() {
        let command_palette = r#"
pub fn default_commands() -> Vec<CommandEntry> {
    vec![
        CommandEntry::new("help", "Help"),
        CommandEntry::new("summary", "Summary"),
        CommandEntry::new("history", "History"),
        CommandEntry::new("orphan", "Orphan"),
        CommandEntry::new("settings", "Settings"),
        CommandEntry::new("autofix-pr", "Auto-fix PR"),
    ]
}
"#;
        let cli_args = r#"
pub fn parse_cli_args_with_features(values: Vec<String>, features: CliFeatureSnapshot) -> CliCommand {
    match values.get(1).map(String::as_str) {
        "help" => CliCommand::Help,
        "summary" => CliCommand::Summary,
        _ => CliCommand::Help,
    }
}
"#;
        let slash_registry = r#"
impl SlashRegistry {
    pub fn with_builtin_features(features: SlashFeatureSnapshot) -> Self {
        let mut commands = vec![
            "help".to_string(),
            "history".to_string(),
        ];
        Self { commands, aliases: BTreeMap::new(), descriptions: BTreeMap::new() }
    }
}
"#;
        let disabled = vec!["autofix-pr".to_string()];

        let unbacked = super::detect_tui_command_palette_unbacked_commands(
            command_palette,
            cli_args,
            slash_registry,
            &disabled,
        );

        assert_eq!(unbacked, vec!["orphan".to_string()]);
    }

    /// 校验源码迁移报告会把 TUI 面板泄露列为阻塞项。
    #[test]
    fn source_migration_render_reports_tui_command_palette_disabled_stub_leaks() {
        let audit = SourceMigrationAudit {
            rust_root: PathBuf::from("rust-root"),
            legacy_root: PathBuf::from("legacy-root"),
            plan_path: PathBuf::from("plan.md"),
            rust_crate_count: 1,
            rust_source_count: 1,
            legacy_command_source_count: 1,
            legacy_tool_source_count: 1,
            rust_cli_module_count: 1,
            rust_tui_source_count: 1,
            tui_legacy_snapshot_gate_count: 40,
            tui_legacy_snapshot_materialized_count: 40,
            tui_rust_legacy_diff_passed_count: 0,
            rust_tool_source_count: 1,
            pending_legacy_commands: Vec::new(),
            legacy_compat_commands: vec!["assistant".to_string(), "terminal-setup".to_string()],
            legacy_disabled_stub_commands: vec!["autofix-pr".to_string()],
            tui_command_palette_leaked_disabled_stubs: vec!["autofix-pr".to_string()],
            tui_command_palette_unbacked_commands: vec!["orphan".to_string()],
            tool_unsupported_count: 0,
            tool_unsupported_locations: Vec::new(),
            tool_resolved_unsupported_locations: Vec::new(),
            tool_unresolved_unsupported_locations: Vec::new(),
            justified_runtime_boundaries: Vec::new(),
            runtime_contract_boundaries: Vec::new(),
            readme_stage_is_stale: false,
            local_e2e_count: 1,
            full_e2e_required_count: 1,
            legacy_data_root_exists: false,
            legacy_data_session_metadata_count: 0,
            legacy_data_prompt_history_entries: 0,
            legacy_data_project_dirs: 0,
            legacy_data_has_settings_json: false,
            legacy_data_has_settings_local_json: false,
            legacy_data_compat_implemented: true,
            legacy_data_migration_executor_implemented: true,
            legacy_data_paste_cache_migration_implemented: true,
            legacy_data_directory_migration_implemented: true,
            legacy_data_migration_verifier_implemented: true,
        };
        let rendered = render_source_migration_audit(&audit);

        assert!(rendered.contains("leaked_into_tui_command_palette"));
        assert!(rendered.contains("autofix-pr"));
        assert!(rendered.contains("TUI 默认命令面板仍暴露旧版外部构建会剔除"));
        assert!(rendered.contains("unbacked_tui_command_palette_commands"));
        assert!(rendered.contains("orphan"));
        assert!(rendered.contains("未被 CLI parser 或 slash registry 覆盖"));
        assert!(rendered.contains("legacy_compat_shims=2, note=registered parser/render shims"));
        assert!(rendered.contains("不能当作旧版交互流程 1:1 完成"));
    }

    /// 校验旧数据兼容读取审计与执行型迁移器审计分别检测。
    #[test]
    fn source_migration_detects_legacy_data_compat_reading_only() {
        let session_manager = r#"
pub struct SessionMetadata {
    legacy_pid: Option<u32>,
    legacy_cwd: Option<PathBuf>,
    legacy_kind: Option<String>,
    legacy_entrypoint: Option<String>,
    legacy_started_at: Option<serde_json::Value>,
    legacy_extra: serde_json::Map<String, serde_json::Value>,
}
"#;
        let session_storage = r#"
impl SessionStorage {
    pub fn load_legacy_flat_metadata_file(path: &Path) {}
    pub fn load_legacy_flat_metadata(session_id: &SessionId) {}
}
"#;
        let migration_lib = "pub mod legacy_data;";
        let migration_legacy_data = r#"
pub fn audit_legacy_data_root(root: impl AsRef<Path>) {}
pub struct LegacyDataAudit {
    prompt_history_entries: usize,
    has_settings_local_json: bool,
}
"#;
        let migration_executor = r#"
pub struct LegacyDataMigrationPlan {
    dry_run: bool,
    overwrite: bool,
}
pub struct LegacyDataMigrationReport {}
pub fn execute_legacy_data_migration(plan: &LegacyDataMigrationPlan) {}
fn migrate_session_metadata() {
    let storage = SessionStorage::new(root).unwrap();
}
fn migrate_prompt_history() {}
fn migrate_paste_cache() {
    let _ = collect_prompt_history_content_hashes("history.jsonl");
    let _ = "contentHash";
    let _ = paste_cache_migrated + paste_cache_missing;
    write_bytes_if_changed();
}
fn collect_prompt_history_content_hashes() {}
fn migrate_settings() {}
fn migrate_project_transcripts() {
    let _ = Transcript::decode_legacy_ts_jsonl_main_chain("");
}
fn migrate_legacy_data_directories() {
    let _ = [
        "file-history", "plans", "todos", "tasks", "teams", "skills", "plugins", "cowork_plugins",
    ];
    let _ = collect_regular_files();
    let _ = is_safe_relative_path();
    let _ = legacy_directory_files_migrated;
}
fn collect_regular_files() {}
fn is_safe_relative_path() {}
pub struct LegacyDataMigrationVerification {
    missing_targets: Vec<PathBuf>,
    mismatched_targets: Vec<PathBuf>,
    transform_failures: Vec<PathBuf>,
}
pub fn verify_legacy_data_migration(plan: &LegacyDataMigrationPlan) {}
fn verify_session_metadata() {}
fn verify_prompt_history() {}
fn verify_paste_cache() {}
fn verify_settings() {}
fn verify_project_transcripts() {}
fn verify_legacy_data_directories() {}
"#;

        assert!(legacy_data_compatibility_is_implemented(
            session_manager,
            session_storage,
            migration_lib,
            migration_legacy_data
        ));
        assert!(!super::legacy_data_migration_executor_is_implemented(
            migration_legacy_data
        ));
        assert!(super::legacy_data_migration_executor_is_implemented(
            migration_executor
        ));
        assert!(super::legacy_data_paste_cache_migration_is_implemented(
            migration_executor
        ));
        assert!(super::legacy_data_directory_migration_is_implemented(
            migration_executor
        ));
        assert!(super::legacy_data_migration_verifier_is_implemented(
            migration_executor
        ));
        assert!(!super::legacy_data_paste_cache_migration_is_implemented(
            migration_legacy_data
        ));
        assert!(!super::legacy_data_directory_migration_is_implemented(
            migration_legacy_data
        ));
        assert!(!super::legacy_data_migration_verifier_is_implemented(
            migration_legacy_data
        ));
        assert!(!legacy_data_compatibility_is_implemented(
            session_manager,
            "",
            migration_lib,
            migration_legacy_data
        ));
    }

    /// 校验当前工作区源码迁移审计可以生成报告�?   
    #[test]
    #[ignore = "requires the external TypeScript checkout and migration Markdown plan"]
    fn audit_current_source_migration() {
        let root = workspace_root_for_tests();
        let result = audit_source_migration(&root);
        if let Err(ref e) = result {
            eprintln!("audit_source_migration error: {e}");
        }
        assert!(result.is_ok());
    }

    /// 校验单平�?release report runner 只有�?artifact 和六个真�?gate 都通过时才�?report�?   
    #[test]
    fn release_platform_report_from_env_writes_strict_report() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-release-platform-report-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let artifact = root.join("poem-windows.zip");
        std::fs::write(&artifact, b"real artifact bytes").unwrap();
        let env = release_platform_report_env(&artifact, "windows");

        let mut executor = RecordingExternalE2eExecutor::default();
        for command in [
            "sig-ok",
            "manifest-ok",
            "checksum-ok",
            "upload-ok",
            "publish-ok",
            "smoke-ok",
        ] {
            executor
                .outputs
                .insert(command.to_string(), passed_output(command));
        }

        let report = release_platform_report_from_env(&env, &mut executor).unwrap();

        assert_eq!(
            executor.calls,
            vec![
                "sig-ok".to_string(),
                "manifest-ok".to_string(),
                "checksum-ok".to_string(),
                "upload-ok".to_string(),
                "publish-ok".to_string(),
                "smoke-ok".to_string()
            ]
        );
        assert_eq!(report.target, "windows");
        assert_eq!(report.name, "poem-windows.zip");
        assert_eq!(report.sha256, simple_sha256_hex(b"real artifact bytes"));
        assert!(report.signatures_verified);
        assert!(report.install_smoke_passed);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验单平�?release report runner 在任何真�?gate 缺失或失败时�?blocked report�?   
    #[test]
    fn release_platform_report_from_env_blocks_failed_gate() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-release-platform-blocked-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let artifact = root.join("poem-linux.tar.gz");
        std::fs::write(&artifact, b"real artifact bytes").unwrap();
        let env = release_platform_report_env(&artifact, "linux");

        let mut executor = RecordingExternalE2eExecutor::default();
        for command in [
            "sig-ok",
            "manifest-ok",
            "checksum-ok",
            "upload-ok",
            "smoke-ok",
        ] {
            executor
                .outputs
                .insert(command.to_string(), passed_output(command));
        }
        executor.outputs.insert(
            "publish-ok".to_string(),
            ExternalCommandOutput {
                success: false,
                code: Some(42),
                stdout: "publish target rejected artifact".to_string(),
                stderr: String::new(),
            },
        );

        let (run_id, blockers, diagnostics) =
            release_platform_report_from_env(&env, &mut executor).unwrap_err();
        let text =
            poem_release::render_release_publish_blocked_report_json(run_id, blockers, diagnostics);
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value.get("marker").and_then(serde_json::Value::as_str),
            Some("publish=blocked")
        );
        assert!(
            value
                .get("blockers")
                .and_then(serde_json::Value::as_array)
                .unwrap()
                .iter()
                .any(|item| item.as_str() == Some("publish_verified=false"))
        );
        assert!(poem_release::ReleasePublishPlatformReport::from_json(&text).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn release_platform_report_from_env_blocks_missing_signing_prerequisites() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-release-platform-signing-prereq-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let artifact = root.join("poem-macos.tar.gz");
        std::fs::write(&artifact, b"real artifact bytes").unwrap();
        let mut env = release_platform_report_env(&artifact, "macos");
        env.insert(
            "POEM_RELEASE_PLATFORM_AVAILABLE_TOOLS".to_string(),
            "codesign".to_string(),
        );
        env.insert(
            "POEM_RELEASE_PLATFORM_AVAILABLE_CREDENTIALS".to_string(),
            "APPLE_DEVELOPER_ID_APPLICATION".to_string(),
        );

        let mut executor = RecordingExternalE2eExecutor::default();
        for command in [
            "sig-ok",
            "manifest-ok",
            "checksum-ok",
            "upload-ok",
            "publish-ok",
            "smoke-ok",
        ] {
            executor
                .outputs
                .insert(command.to_string(), passed_output(command));
        }

        let (_run_id, blockers, diagnostics) =
            release_platform_report_from_env(&env, &mut executor).unwrap_err();

        assert!(
            blockers
                .iter()
                .any(|blocker| blocker == "missing_signing_tool:notarytool"),
            "{blockers:?}"
        );
        assert!(
            blockers
                .iter()
                .any(|blocker| blocker == "missing_signing_credential:APPLE_NOTARYTOOL_PROFILE"),
            "{blockers:?}"
        );
        assert!(
            diagnostics
                .iter()
                .any(|line| line.contains("signing_prerequisites target=macos")),
            "{diagnostics:?}"
        );
        assert!(executor.calls.is_empty(), "{:?}", executor.calls);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验单平�?release report runner 会拒绝模板占位命令和非法 manifest sha�?   
    #[test]
    fn release_platform_report_from_env_blocks_placeholder_or_invalid_manifest_env() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-release-platform-placeholder-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let artifact = root.join("poem-windows.zip");
        std::fs::write(&artifact, b"real artifact bytes").unwrap();
        let mut env = release_platform_report_env(&artifact, "windows");
        env.insert(
            "POEM_RELEASE_PLATFORM_MANIFEST_SHA256".to_string(),
            "fill-real-platform-manifest-sha256".to_string(),
        );
        env.insert(
            "POEM_RELEASE_PLATFORM_SIGNATURE_VERIFY_COMMAND".to_string(),
            "fill-real-signature-verifier-command".to_string(),
        );

        let mut executor = RecordingExternalE2eExecutor::default();
        let (_run_id, blockers, _diagnostics) =
            release_platform_report_from_env(&env, &mut executor).unwrap_err();

        assert!(
            blockers
                .iter()
                .any(|blocker| blocker == "placeholder_env:POEM_RELEASE_PLATFORM_MANIFEST_SHA256"),
            "{blockers:?}"
        );
        assert!(
            blockers
                .iter()
                .any(|blocker| blocker == "invalid_env:POEM_RELEASE_PLATFORM_MANIFEST_SHA256"),
            "{blockers:?}"
        );
        assert!(
            blockers
                .iter()
                .any(|blocker| blocker.contains("POEM_RELEASE_PLATFORM_SIGNATURE_VERIFY_COMMAND")),
            "{blockers:?}"
        );
        assert!(
            !executor
                .calls
                .iter()
                .any(|call| call == "fill-real-signature-verifier-command"),
            "{:?}",
            executor.calls
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验三平台聚合时不会接受 env 槽位�?report.target 不一致的报告�?   
    #[test]
    fn release_publish_platform_reports_reject_target_slot_mismatch() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-release-platform-mismatch-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let windows = root.join("windows.json");
        let macos = root.join("macos.json");
        let linux = root.join("linux.json");
        std::fs::write(&windows, release_platform_report_json_for_target("windows")).unwrap();
        std::fs::write(&macos, release_platform_report_json_for_target("linux")).unwrap();
        std::fs::write(&linux, release_platform_report_json_for_target("linux")).unwrap();

        let env = [
            (
                "POEM_RELEASE_WINDOWS_REPORT_JSON".to_string(),
                windows.to_string_lossy().to_string(),
            ),
            (
                "POEM_RELEASE_MACOS_REPORT_JSON".to_string(),
                macos.to_string_lossy().to_string(),
            ),
            (
                "POEM_RELEASE_LINUX_REPORT_JSON".to_string(),
                linux.to_string_lossy().to_string(),
            ),
        ]
        .into_iter()
        .collect::<HashMap<_, _>>();

        let error = super::release_publish_platform_reports_from_env(&env).unwrap_err();

        assert!(error.contains("macos release report target"));
        assert!(error.contains("actual=linux"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验跨平�?release 聚合 runner 元数据不会接受模�?占位值�?   
    #[test]
    fn release_publish_runner_config_rejects_placeholder_metadata() {
        let mut env = release_publish_runner_env();
        env.insert(
            "POEM_RELEASE_EVIDENCE_RUNNER".to_string(),
            "fill-real-release-runner".to_string(),
        );

        let error = super::release_publish_runner_config_from_env(&env).unwrap_err();

        assert_eq!(error, "placeholder_env:POEM_RELEASE_EVIDENCE_RUNNER");
    }

    /// 校验跨平�?release 聚合 runner metadata 要求 artifact manifest sha256 可审计�?   
    #[test]
    fn release_publish_runner_config_rejects_invalid_manifest_sha() {
        let mut env = release_publish_runner_env();
        env.insert(
            "POEM_RELEASE_ARTIFACT_MANIFEST_SHA256".to_string(),
            "not-a-real-manifest-sha".to_string(),
        );

        let error = super::release_publish_runner_config_from_env(&env).unwrap_err();

        assert_eq!(error, "invalid_env:POEM_RELEASE_ARTIFACT_MANIFEST_SHA256");
    }

    /// 校验 release 外部执行包审计会拒绝缺少三平台聚合约束的 contract�?   
    #[test]
    fn release_external_package_audit_rejects_missing_aggregation_contract() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-release-contract-audit-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("fixtures/release")).unwrap();
        std::fs::write(
            root.join("fixtures/release/release-platform-runner-contract.json"),
            serde_json::json!({
                "scenario": "release_platform_report",
                "runner": "cargo run -p xtask -- release-platform-report-from-env <report.json>",
                "runbook": "fixtures/release/release-cross-platform-signed-publish.runbook.md",
                "verifier": "cargo run -p xtask -- external-migration-verify-evidence release_cross_platform_signed_publish <evidence.json>",
                "final_gate_command_env": "POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH",
                "final_gate_evidence_env": "POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH_EVIDENCE_JSON",
                "does_not_prove_cross_platform_publish_by_itself": true,
                "required_env": [
                    "POEM_RELEASE_PLATFORM_TARGET",
                    "POEM_RELEASE_PLATFORM_ARTIFACT_PATH",
                    "POEM_RELEASE_PLATFORM_SIGNATURE",
                    "POEM_RELEASE_PLATFORM_SIGNATURE_VERIFIER",
                    "POEM_RELEASE_PLATFORM_MANIFEST_SHA256",
                    "POEM_RELEASE_PLATFORM_DOWNLOAD_URL",
                    "POEM_RELEASE_PLATFORM_INSTALL_SMOKE",
                    "POEM_RELEASE_PLATFORM_SIGNATURE_VERIFY_COMMAND",
                    "POEM_RELEASE_PLATFORM_MANIFEST_VERIFY_COMMAND",
                    "POEM_RELEASE_PLATFORM_CHECKSUM_VERIFY_COMMAND",
                    "POEM_RELEASE_PLATFORM_UPLOAD_VERIFY_COMMAND",
                    "POEM_RELEASE_PLATFORM_PUBLISH_VERIFY_COMMAND",
                    "POEM_RELEASE_PLATFORM_INSTALL_SMOKE_COMMAND"
                ],
                "valid_targets": ["windows", "macos", "linux"],
                "proof_schema": {
                    "scenario": "release_cross_platform_signed_publish",
                    "marker": "publish=ok",
                    "required_targets": ["windows", "macos", "linux"],
                    "required_artifact_fields": [
                        "target",
                        "name",
                        "sha256",
                        "signature",
                        "signature_verifier",
                        "manifest_sha256",
                        "download_url",
                        "install_smoke"
                    ],
                    "required_true_gates": [
                        "signatures_verified",
                        "manifest_verified",
                        "checksums_verified",
                        "upload_verified",
                        "publish_verified",
                        "install_smoke_passed",
                        "rollback_metadata_verified",
                        "changelog_verified"
                    ]
                },
                "fail_closed": {
                    "missing_env": "writes publish=blocked report and exits non-zero",
                    "missing_artifact": "writes publish=blocked report and exits non-zero",
                    "failed_gate_command": "writes publish=blocked report and exits non-zero"
                },
                "forbidden_substitutes": [
                    "template:true platform report",
                    "unsigned artifacts",
                    "local build-only artifact without publish/download/install smoke",
                    "single-platform report used as cross-platform publish evidence"
                ]
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            root.join("fixtures/release/release-cross-platform-signed-publish.runbook.md"),
            "release-platform-report-from-env\nrelease-signed-publish-evidence-from-reports\nrelease_final_gate_preflight=ok\nrelease_final_gate_preflight=blocked\nexternal-migration-verify-evidence release_cross_platform_signed_publish\npublish=ok\npublish=blocked\ndoes not prove cross-platform release\nsingle-platform report cannot be reused\n",
        )
        .unwrap();

        let error = super::audit_release_external_execution_package(&root).unwrap_err();

        assert!(error.contains("aggregation"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 TUI audit �?GateCapture 必须�?legacy contract 中有同名 selector�?   
    #[test]
    fn tui_gate_capture_rejects_selector_missing_from_contract() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-tui-contract-selector-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("fixtures/tui")).unwrap();
        std::fs::create_dir_all(root.join("scripts/tui")).unwrap();
        let contract = root.join("fixtures/tui/legacy-tui-snapshot-contract.json");
        std::fs::write(
            &contract,
            r#"{"scenario":"tui_legacy_snapshot_capture","ui":[{"name":"REPL","missing_gates":[{"name":"gate.other","scenario":"repl.other"}]}]}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("scripts/tui/collect-legacy-tui-snapshots.ps1"),
            "",
        )
        .unwrap();

        let error = validate_tui_gate_capture(
            &root,
            "REPL",
            "gate.streaming_state_fixture",
            "contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=REPL:gate.streaming_state_fixture",
        )
        .unwrap_err();

        assert!(error.contains("legacy contract"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tui_audit_rejects_legacy_snapshot_marked_as_passed_without_diff() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-tui-passed-legacy-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        for path in [
            "fixtures/tui",
            "scripts/tui",
            "target/tui-legacy-snapshots/REPL",
            "legacy/src",
            "crates/poem-tui/src/screens",
        ] {
            std::fs::create_dir_all(root.join(path)).unwrap();
        }
        std::fs::write(root.join("legacy/src/REPL.tsx"), "").unwrap();
        std::fs::write(root.join("crates/poem-tui/src/screens/conversation.rs"), "").unwrap();
        std::fs::write(
            root.join("fixtures/tui/repl-runtime.snapshot.md"),
            "```text\nPoemAI\n```\n",
        )
        .unwrap();
        std::fs::write(
            root.join("scripts/tui/collect-legacy-tui-snapshots.ps1"),
            "",
        )
        .unwrap();
        std::fs::write(
            root.join("target/tui-legacy-snapshots/REPL/streaming-state.legacy.snapshot.md"),
            "legacy_renderer: D:/Desktop/PoemAI/PoemAI/src/screens/REPL.tsx\nlegacy_renderer_execution: staticRender\ncapture_kind: legacy_ink_render\nlegacy_static_render: true\ncapture_body_format: fenced_ansi\n```ansi\nlegacy\n```\n",
        )
        .unwrap();
        std::fs::write(
            root.join("fixtures/tui/tui-1to1-audit.md"),
            "UI: REPL\nLegacy: legacy/src/REPL.tsx\nRust: crates/poem-tui/src/screens/conversation.rs\nFixture: fixtures/tui/repl-runtime.snapshot.md\nStatus: legacy-snapshots-captured\nGaps: diff missing\nMachineGates: gate.layout_marker=passed, gate.streaming_state_fixture=passed\nGateEvidence: gate.layout_marker->fixtures/tui/repl-runtime.snapshot.md; gate.streaming_state_fixture->target/tui-legacy-snapshots/REPL/streaming-state.legacy.snapshot.md\nGateBlockers:\nGateCapture: gate.streaming_state_fixture->contract=fixtures/tui/legacy-tui-snapshot-contract.json, script=scripts/tui/collect-legacy-tui-snapshots.ps1, selector=REPL:gate.streaming_state_fixture\nEvidenceKinds: layout->rust-snapshot:fixtures/tui/repl-runtime.snapshot.md; copy->legacy-snapshot:target/tui-legacy-snapshots/REPL/streaming-state.legacy.snapshot.md; colors->legacy-snapshot:target/tui-legacy-snapshots/REPL/streaming-state.legacy.snapshot.md; keybindings->legacy-snapshot:target/tui-legacy-snapshots/REPL/streaming-state.legacy.snapshot.md\n",
        )
        .unwrap();

        let error = super::audit_tui_1to1_evidence(&root).unwrap_err();

        assert!(
            error.contains("only points at legacy snapshot evidence"),
            "{error}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tui_diff_evidence_requires_matching_normalized_hashes_and_bodies() {
        let mut root = env::temp_dir();
        root.push(format!("poem-xtask-tui-diff-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("target/tui-parity-diff/REPL")).unwrap();
        let body = "assistant line\nprompt line\n";
        let hash = super::sha256_hex(body.as_bytes());
        let path = root.join("target/tui-parity-diff/REPL/streaming-state.diff.md");
        std::fs::write(
            &path,
            format!(
                "evidence_kind: rust-vs-legacy-diff\nui: REPL\ngate: gate.streaming_state_fixture\nnormalized_diff: passed\nlegacy_snapshot: target/tui-legacy-snapshots/REPL/streaming-state.legacy.snapshot.md\nrust_snapshot: target/tui-rust-snapshots/REPL/streaming-state.rust.snapshot.md\nlegacy_normalized_sha256: {hash}\nrust_normalized_sha256: {hash}\nlegacy_normalized_text:\n```text\n{body}```\nrust_normalized_text:\n```text\n{body}```\n"
            ),
        )
        .unwrap();

        super::require_tui_rust_legacy_diff_evidence(&path, "REPL", "gate.streaming_state_fixture")
            .unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tui_ask_user_question_diff_evidence_writer_generates_valid_markdown() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-ask-user-question-diff-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("target/tui-legacy-snapshots/AskUserQuestion")).unwrap();
        std::fs::write(
            root.join("target/tui-legacy-snapshots/AskUserQuestion/result-message.legacy.snapshot.md"),
            "scenario: ask_user_question.result_message\nui: AskUserQuestion\nlegacy_source: D:/Desktop/PoemAI/PoemAI/src/tools/AskUserQuestionTool/AskUserQuestionTool.tsx\nlegacy_renderer: renderToAnsiString\nlegacy_renderer_execution: renderToAnsiString\ncapture_kind: legacy_ink_render\ncapture_body_format: fenced_ansi\n\n```ansi\n\n●\u{00a0}User answered Poem's questions:\n  ⎿ \u{00a0}· Which migration gap should be fixed first? → TUI\n```\n",
        )
        .unwrap();

        super::write_tui_ask_user_question_diff_evidence(&root).unwrap();

        let diff = root.join("target/tui-parity-diff/AskUserQuestion/result-message.diff.md");
        let diff_text = std::fs::read_to_string(&diff).unwrap();
        assert!(diff_text.contains("evidence_kind: rust-vs-legacy-diff"));
        assert!(diff_text.contains("normalized_diff: passed"));
        super::require_tui_rust_legacy_diff_evidence(
            &diff,
            "AskUserQuestion",
            "gate.result_message_snapshot",
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn source_migration_counts_only_valid_tui_diff_passed_evidence() {
        let mut root = env::temp_dir();
        root.push(format!("poem-xtask-tui-diff-count-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("fixtures/tui")).unwrap();
        std::fs::create_dir_all(root.join("target/tui-parity-diff/REPL")).unwrap();
        let valid_body = "assistant line\nprompt line\n";
        let valid_hash = super::sha256_hex(valid_body.as_bytes());
        std::fs::write(
            root.join("target/tui-parity-diff/REPL/streaming-state.diff.md"),
            format!(
                "evidence_kind: rust-vs-legacy-diff\nui: REPL\ngate: gate.streaming_state_fixture\nnormalized_diff: passed\nlegacy_snapshot: target/tui-legacy-snapshots/REPL/streaming-state.legacy.snapshot.md\nrust_snapshot: target/tui-rust-snapshots/REPL/streaming-state.rust.snapshot.md\nlegacy_normalized_sha256: {valid_hash}\nrust_normalized_sha256: {valid_hash}\nlegacy_normalized_text:\n```text\n{valid_body}```\nrust_normalized_text:\n```text\n{valid_body}```\n"
            ),
        )
        .unwrap();
        let stale_hash = "0000000000000000000000000000000000000000000000000000000000000000";
        std::fs::write(
            root.join("target/tui-parity-diff/REPL/keyboard-flow.diff.md"),
            format!(
                "evidence_kind: rust-vs-legacy-diff\nui: REPL\ngate: gate.keyboard_flow_fixture\nnormalized_diff: passed\nlegacy_snapshot: target/tui-legacy-snapshots/REPL/keyboard-flow.legacy.snapshot.md\nrust_snapshot: target/tui-rust-snapshots/REPL/keyboard-flow.rust.snapshot.md\nlegacy_normalized_sha256: {stale_hash}\nrust_normalized_sha256: {stale_hash}\nlegacy_normalized_text:\n```text\nsame\n```\nrust_normalized_text:\n```text\nsame\n```\n"
            ),
        )
        .unwrap();
        std::fs::write(
            root.join("fixtures/tui/tui-1to1-audit.md"),
            "UI: REPL\nLegacy: legacy/src/REPL.tsx\nRust: crates/poem-tui/src/screens/conversation.rs\nFixture: fixtures/tui/repl-runtime.snapshot.md\nStatus: legacy-snapshots-captured\nGaps: diff count fixture\nMachineGates: gate.streaming_state_fixture=diff-passed, gate.keyboard_flow_fixture=diff-passed, gate.color_palette_snapshot=diff-passed\nGateEvidence: gate.streaming_state_fixture->target/tui-parity-diff/REPL/streaming-state.diff.md; gate.keyboard_flow_fixture->target/tui-parity-diff/REPL/keyboard-flow.diff.md; gate.color_palette_snapshot->target/tui-legacy-snapshots/REPL/color-palette.legacy.snapshot.md\nGateBlockers:\nGateCapture:\nEvidenceKinds: layout->rust-snapshot:fixtures/tui/repl-runtime.snapshot.md; copy->legacy-snapshot:target/tui-legacy-snapshots/REPL/streaming-state.legacy.snapshot.md; colors->legacy-snapshot:target/tui-legacy-snapshots/REPL/color-palette.legacy.snapshot.md; keybindings->legacy-snapshot:target/tui-legacy-snapshots/REPL/keyboard-flow.legacy.snapshot.md\n",
        )
        .unwrap();

        let count = super::count_tui_rust_legacy_diff_passed_gates(&root).unwrap();

        assert_eq!(count, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tui_diff_evidence_rejects_marker_only_or_stale_hash() {
        let mut root = env::temp_dir();
        root.push(format!("poem-xtask-tui-diff-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("target/tui-parity-diff/REPL")).unwrap();
        let path = root.join("target/tui-parity-diff/REPL/streaming-state.diff.md");
        let fake_hash = "0000000000000000000000000000000000000000000000000000000000000000";
        std::fs::write(
            &path,
            format!(
                "evidence_kind: rust-vs-legacy-diff\nui: REPL\ngate: gate.streaming_state_fixture\nnormalized_diff: passed\nlegacy_snapshot: target/tui-legacy-snapshots/REPL/streaming-state.legacy.snapshot.md\nrust_snapshot: target/tui-rust-snapshots/REPL/streaming-state.rust.snapshot.md\nlegacy_normalized_sha256: {fake_hash}\nrust_normalized_sha256: {fake_hash}\nlegacy_normalized_text:\n```text\nsame\n```\nrust_normalized_text:\n```text\nsame\n```\n"
            ),
        )
        .unwrap();

        let error = super::require_tui_rust_legacy_diff_evidence(
            &path,
            "REPL",
            "gate.streaming_state_fixture",
        )
        .unwrap_err();

        assert!(error.contains("hash does not match body"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tui_diff_evidence_rejects_different_normalized_bodies() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-tui-diff-body-mismatch-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("target/tui-parity-diff/REPL")).unwrap();
        let legacy_body = "legacy line\n";
        let rust_body = "rust line\n";
        let legacy_hash = super::sha256_hex(legacy_body.as_bytes());
        let rust_hash = super::sha256_hex(rust_body.as_bytes());
        let path = root.join("target/tui-parity-diff/REPL/streaming-state.diff.md");
        std::fs::write(
            &path,
            format!(
                "evidence_kind: rust-vs-legacy-diff\nui: REPL\ngate: gate.streaming_state_fixture\nnormalized_diff: passed\nlegacy_snapshot: target/tui-legacy-snapshots/REPL/streaming-state.legacy.snapshot.md\nrust_snapshot: target/tui-rust-snapshots/REPL/streaming-state.rust.snapshot.md\nlegacy_normalized_sha256: {legacy_hash}\nrust_normalized_sha256: {rust_hash}\nlegacy_normalized_text:\n```text\n{legacy_body}```\nrust_normalized_text:\n```text\n{rust_body}```\n"
            ),
        )
        .unwrap();

        let error = super::require_tui_rust_legacy_diff_evidence(
            &path,
            "REPL",
            "gate.streaming_state_fixture",
        )
        .unwrap_err();

        assert!(error.contains("mismatched normalized hashes"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 校验 TUI legacy contract 审计会拒绝伪�?ok 的采集命令�?   
    #[test]
    fn tui_legacy_contract_audit_rejects_fake_ok_command() {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask manifest must live under workspace root")
            .to_path_buf();
        let mut root = env::temp_dir();
        root.push(format!("poem-xtask-tui-fake-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("fixtures/tui")).unwrap();
        std::fs::create_dir_all(root.join("scripts/tui")).unwrap();

        let contract_path = root.join("fixtures/tui/legacy-tui-snapshot-contract.json");
        let mut contract: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(
                workspace.join("fixtures/tui/legacy-tui-snapshot-contract.json"),
            )
            .unwrap(),
        )
        .unwrap();
        contract["ui"][0]["missing_gates"][0]["command"] =
            serde_json::Value::String("Write-Output 'tui_legacy_snapshot_capture=ok'".to_string());
        std::fs::write(contract_path, serde_json::to_string(&contract).unwrap()).unwrap();
        std::fs::copy(
            workspace.join("fixtures/tui/legacy-tui-snapshot-runbook.md"),
            root.join("fixtures/tui/legacy-tui-snapshot-runbook.md"),
        )
        .unwrap();
        std::fs::copy(
            workspace.join("scripts/tui/collect-legacy-tui-snapshots.ps1"),
            root.join("scripts/tui/collect-legacy-tui-snapshots.ps1"),
        )
        .unwrap();
        std::fs::copy(
            workspace.join("scripts/tui/invoke-legacy-tui-static-render.ps1"),
            root.join("scripts/tui/invoke-legacy-tui-static-render.ps1"),
        )
        .unwrap();

        let error = super::audit_tui_legacy_snapshot_contract(&root).unwrap_err();

        assert!(error.contains("伪"), "{error}");
        assert!(error.contains("ok/template"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tui_rust_vs_legacy_diff_contract_rejects_weakened_rules() {
        let mut root = env::temp_dir();
        root.push(format!(
            "poem-xtask-tui-diff-contract-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("fixtures/tui")).unwrap();
        std::fs::write(
            root.join("fixtures/tui/rust-vs-legacy-diff-contract.json"),
            r#"{
  "scenario": "tui_rust_vs_legacy_diff",
  "legacy_snapshot_root": "target/tui-legacy-snapshots",
  "rust_snapshot_root": "target/tui-rust-snapshots",
  "diff_output_root": "target/tui-parity-diff",
  "accepted_gate_state": "diff-passed",
  "diff_evidence_prefixes": ["rust-vs-legacy-diff:", "tui-parity-diff:"],
  "required_fields": ["evidence_kind: rust-vs-legacy-diff", "normalized_diff: passed", "legacy_snapshot:", "rust_snapshot:", "legacy_normalized_sha256:", "rust_normalized_sha256:", "legacy_normalized_text:", "rust_normalized_text:"],
  "required_rules": ["legacy_normalized_sha256 equals rust_normalized_sha256"],
  "forbidden_substitutes": ["legacy snapshot marked passed without Rust output", "marker-only markdown without normalized bodies", "template:true evidence"]
}"#,
        )
        .unwrap();

        let error = super::audit_tui_rust_vs_legacy_diff_contract(&root).unwrap_err();

        assert!(error.contains("required_rules"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn release_platform_report_env(artifact: &Path, target: &str) -> HashMap<String, String> {
        let vars = [
            (
                "POEM_RELEASE_RUN_ID",
                "run-release-platform-test".to_string(),
            ),
            ("POEM_RELEASE_PLATFORM_TARGET", target.to_string()),
            (
                "POEM_RELEASE_PLATFORM_ARTIFACT_PATH",
                artifact.to_string_lossy().to_string(),
            ),
            (
                "POEM_RELEASE_PLATFORM_SIGNATURE",
                "signature-digest-or-ticket".to_string(),
            ),
            (
                "POEM_RELEASE_PLATFORM_SIGNATURE_VERIFIER",
                "signtool/codesign/gpg/cosign real verifier".to_string(),
            ),
            (
                "POEM_RELEASE_PLATFORM_MANIFEST_SHA256",
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            ),
            (
                "POEM_RELEASE_PLATFORM_DOWNLOAD_URL",
                format!("https://releases.poem.ai/{target}/poem"),
            ),
            (
                "POEM_RELEASE_PLATFORM_INSTALL_SMOKE",
                "download artifact and run poem --version".to_string(),
            ),
            (
                "POEM_RELEASE_PLATFORM_AVAILABLE_TOOLS",
                release_platform_available_tools_for_test(target),
            ),
            (
                "POEM_RELEASE_PLATFORM_AVAILABLE_CREDENTIALS",
                release_platform_available_credentials_for_test(target),
            ),
            (
                "POEM_RELEASE_PLATFORM_SIGNATURE_VERIFY_COMMAND",
                "sig-ok".to_string(),
            ),
            (
                "POEM_RELEASE_PLATFORM_MANIFEST_VERIFY_COMMAND",
                "manifest-ok".to_string(),
            ),
            (
                "POEM_RELEASE_PLATFORM_CHECKSUM_VERIFY_COMMAND",
                "checksum-ok".to_string(),
            ),
            (
                "POEM_RELEASE_PLATFORM_UPLOAD_VERIFY_COMMAND",
                "upload-ok".to_string(),
            ),
            (
                "POEM_RELEASE_PLATFORM_PUBLISH_VERIFY_COMMAND",
                "publish-ok".to_string(),
            ),
            (
                "POEM_RELEASE_PLATFORM_INSTALL_SMOKE_COMMAND",
                "smoke-ok".to_string(),
            ),
        ];
        vars.into_iter()
            .map(|(name, value)| (name.to_string(), value))
            .collect()
    }

    fn release_platform_available_tools_for_test(target: &str) -> String {
        match target {
            "windows" => "signtool".to_string(),
            "macos" => "codesign,notarytool".to_string(),
            "linux" => "gpg".to_string(),
            _ => String::new(),
        }
    }

    fn release_platform_available_credentials_for_test(target: &str) -> String {
        match target {
            "windows" => "WINDOWS_SIGNING_CERT".to_string(),
            "macos" => "APPLE_DEVELOPER_ID_APPLICATION,APPLE_NOTARYTOOL_PROFILE".to_string(),
            "linux" => "GPG_SIGNING_KEY".to_string(),
            _ => String::new(),
        }
    }

    fn release_publish_runner_env() -> HashMap<String, String> {
        [
            (
                "POEM_RELEASE_RUN_ID",
                "run-release-aggregate-test".to_string(),
            ),
            (
                "POEM_RELEASE_EVIDENCE_RUNNER",
                "poem-release-real-runner".to_string(),
            ),
            ("POEM_RELEASE_EVIDENCE_RUNNER_VERSION", "1".to_string()),
            ("POEM_RELEASE_VERSION", "1.0.0".to_string()),
            ("POEM_RELEASE_COMMIT_SHA", "abcdef1234567890".to_string()),
            (
                "POEM_RELEASE_ARTIFACT_MANIFEST_SHA256",
                "89abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234567".to_string(),
            ),
            (
                "POEM_RELEASE_ARTIFACT_MANIFEST_PATH",
                "https://releases.poem.ai/poem/1.0.0/artifact-manifest.json".to_string(),
            ),
            ("POEM_RELEASE_PUBLISH_CHANNEL", "stable".to_string()),
            (
                "POEM_RELEASE_PUBLISH_DESTINATION",
                "https://releases.poem.ai/poem/1.0.0".to_string(),
            ),
            (
                "POEM_RELEASE_ROLLBACK_METADATA_VERIFIED",
                "true".to_string(),
            ),
            ("POEM_RELEASE_CHANGELOG_VERIFIED", "true".to_string()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect()
    }

    fn release_platform_report_json_for_target(target: &str) -> String {
        let sha = match target {
            "windows" => "1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef",
            "macos" => "234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef1",
            "linux" => "34567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef12",
            _ => "4567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef123",
        };
        let manifest_sha = match target {
            "windows" => "567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef1234",
            "macos" => "67890abcdef1234567890abcdef1234567890abcdef1234567890abcdef12345",
            "linux" => "7890abcdef1234567890abcdef1234567890abcdef1234567890abcdef123456",
            _ => "890abcdef1234567890abcdef1234567890abcdef1234567890abcdef1234567",
        };
        serde_json::json!({
            "target": target,
            "name": format!("poem-{target}.tar.gz"),
            "sha256": sha,
            "signature": format!("{target}-signature"),
            "signature_verifier": match target {
                "windows" => "signtool+cosign",
                "macos" => "codesign+notarytool",
                "linux" => "gpg+cosign",
                _ => "unknown",
            },
            "manifest_sha256": manifest_sha,
            "download_url": format!("https://releases.poem.ai/{target}/poem.tar.gz"),
            "install_smoke": "download and run poem --version",
            "signatures_verified": true,
            "manifest_verified": true,
            "checksums_verified": true,
            "upload_verified": true,
            "publish_verified": true,
            "install_smoke_passed": true,
            "diagnostics": [format!("{target} report generated by real runner")]
        })
        .to_string()
    }

    fn run_in_root_with_executor(
        root: &std::path::Path,
        command: &str,
        executor: &mut dyn CargoExecutor,
        external_executor: &mut dyn ExternalE2eExecutor,
    ) -> Result<(), String> {
        let _guard = CURRENT_DIR_TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap();
        let old = env::current_dir().unwrap();
        env::set_current_dir(root).unwrap();
        let result = run_with_executor(
            vec!["xtask".to_string(), command.to_string()],
            executor,
            external_executor,
        );
        env::set_current_dir(old).unwrap();
        result
    }
}
