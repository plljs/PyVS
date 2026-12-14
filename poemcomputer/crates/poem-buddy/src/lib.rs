//! PoemAI AI 伙伴系统。
//!
//! 本 crate 重建 companion 生成、PRNG、sprite 渲染、observer quip 和交互系统。

pub mod companion;
pub mod interaction;
pub mod notification;
pub mod observer;
pub mod prompt;
pub mod sprites;
pub mod types;

pub use companion::{
    Companion, CompanionBones, CompanionSoul, Roll, get_companion, roll, roll_with_seed,
};
pub use interaction::{
    CompanionState, Interaction, InteractionRecord, InteractionResult, Mood, level_title,
    xp_for_level,
};
pub use notification::{
    BUDDY_DESKTOP_NOTIFICATION_MARKER, BUDDY_DESKTOP_NOTIFICATION_SCENARIO,
    DesktopNotificationEvidenceSummary, DesktopNotificationProbeBlockedReport,
    DesktopNotificationProbeConfig, DesktopNotificationProbeEnv, DesktopNotificationProbeEnvHint,
    DesktopNotificationProbePlan, WindowsToastRunnerKit,
    desktop_notification_probe_config_from_env, desktop_notification_probe_plan,
    render_desktop_notification_blocked_report_json,
    render_desktop_notification_evidence_template_json,
    render_desktop_notification_probe_plan_json, render_windows_toast_callback_proof_schema_json,
    render_windows_toast_callback_script, render_windows_toast_deliver_script,
    render_windows_toast_env_template, render_windows_toast_runner_contract_json,
    render_windows_toast_state_restore_proof_schema_json,
    render_windows_toast_state_restore_script, run_desktop_notification_probe,
    run_desktop_notification_probe_from_env, verify_desktop_notification_evidence_json,
    windows_toast_runner_kit,
};
pub use observer::{fire_companion_observer, pick_quip};
pub use prompt::{CompanionIntroAttachment, companion_intro_attachment, companion_intro_text};
pub use sprites::{render_face, render_sprite, sprite_frame_count};
pub use types::{
    EYES, HATS, RARITIES, RARITY_STARS, RARITY_WEIGHTS, Rarity, SPECIES, STAT_NAMES,
    StoredCompanion, StoredCompanionDraft,
};
