//! 后台任务药丸标签生成。
//!
//! 本模块复刻 TS `tasks/pillLabel.ts` 的 `getPillLabel()` 和 `pillNeedsCta()` 函数，
//! 为一组后台任务生成紧凑的页脚标签。

use crate::task::TaskKind;

/// 菱形填充符号（Unicode）。
pub const DIAMOND_FILLED: &str = "◆";

/// 菱形空心符号（Unicode）。
pub const DIAMOND_OPEN: &str = "◇";

/// 后台任务摘要信息，用于生成 pill label。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundTaskSummary {
    /// 任务类型。
    pub kind: TaskKind,
    /// 是否是 monitor 类型（仅 Shell 任务有意义）。
    pub is_monitor: bool,
    /// 是否被后台化。
    pub is_backgrounded: bool,
    /// 队伍名称（仅 InProcessTeammate 有意义）。
    pub team_name: Option<String>,
    /// 是否是 ultraplan（仅 RemoteAgent 有意义）。
    pub is_ultraplan: bool,
    /// ultraplan 阶段（仅 RemoteAgent ultraplan 有意义）。
    pub ultraplan_phase: Option<UltraplanPhase>,
}

/// Ultraplan 阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UltraplanPhase {
    /// 计划已就绪，等待审批。
    PlanReady,
    /// 需要用户输入。
    NeedsInput,
    /// 其他阶段。
    Other,
}

/// 为一组后台任务生成紧凑的页脚标签。
///
/// 对齐 TS `getPillLabel()`：当所有任务类型相同时，按类型生成特殊标签；
/// 否则生成通用的 "N background tasks" 标签。
pub fn get_pill_label(tasks: &[BackgroundTaskSummary]) -> String {
    let n = tasks.len();
    if n == 0 {
        return String::new();
    }

    let all_same_type = tasks.iter().all(|t| t.kind == tasks[0].kind);

    if all_same_type {
        match tasks[0].kind {
            TaskKind::Shell => {
                let monitors = tasks.iter().filter(|t| t.is_monitor).count();
                let shells = n - monitors;
                let mut parts = Vec::new();
                if shells > 0 {
                    parts.push(if shells == 1 {
                        "1 shell".to_string()
                    } else {
                        format!("{shells} shells")
                    });
                }
                if monitors > 0 {
                    parts.push(if monitors == 1 {
                        "1 monitor".to_string()
                    } else {
                        format!("{monitors} monitors")
                    });
                }
                parts.join(", ")
            }
            TaskKind::InProcessTeammate => {
                let team_count = tasks
                    .iter()
                    .filter_map(|t| t.team_name.as_deref())
                    .collect::<std::collections::HashSet<_>>()
                    .len();
                if team_count <= 1 {
                    "1 team".to_string()
                } else {
                    format!("{team_count} teams")
                }
            }
            TaskKind::Agent => {
                if n == 1 {
                    "1 local agent".to_string()
                } else {
                    format!("{n} local agents")
                }
            }
            TaskKind::RemoteAgent => {
                let first = &tasks[0];
                if first.is_ultraplan {
                    match first.ultraplan_phase {
                        Some(UltraplanPhase::PlanReady) => {
                            format!("{DIAMOND_FILLED} ultraplan ready")
                        }
                        Some(UltraplanPhase::NeedsInput) => {
                            format!("{DIAMOND_OPEN} ultraplan needs your input")
                        }
                        Some(UltraplanPhase::Other) | None => {
                            format!("{DIAMOND_OPEN} ultraplan")
                        }
                    }
                } else if n == 1 {
                    format!("{DIAMOND_OPEN} 1 cloud session")
                } else {
                    format!("{DIAMOND_OPEN} {n} cloud sessions")
                }
            }
            TaskKind::Workflow => {
                if n == 1 {
                    "1 background workflow".to_string()
                } else {
                    format!("{n} background workflows")
                }
            }
            TaskKind::MonitorMcp => {
                if n == 1 {
                    "1 monitor".to_string()
                } else {
                    format!("{n} monitors")
                }
            }
            TaskKind::Dream => "dreaming".to_string(),
        }
    } else {
        if n == 1 {
            "1 background task".to_string()
        } else {
            format!("{n} background tasks")
        }
    }
}

/// 判断标签是否应显示 "·↓ 查看" 行动号召。
///
/// 对齐 TS `pillNeedsCta()`：只有 ultraplan 的 `needs_input` 和 `plan_ready` 状态
/// 显示 CTA；普通运行状态仅显示菱形 + 标签。
pub fn pill_needs_cta(tasks: &[BackgroundTaskSummary]) -> bool {
    if tasks.len() != 1 {
        return false;
    }
    let task = &tasks[0];
    task.kind == TaskKind::RemoteAgent && task.is_ultraplan && task.ultraplan_phase.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell_task(is_monitor: bool) -> BackgroundTaskSummary {
        BackgroundTaskSummary {
            kind: TaskKind::Shell,
            is_monitor,
            is_backgrounded: true,
            team_name: None,
            is_ultraplan: false,
            ultraplan_phase: None,
        }
    }

    fn agent_task() -> BackgroundTaskSummary {
        BackgroundTaskSummary {
            kind: TaskKind::Agent,
            is_monitor: false,
            is_backgrounded: true,
            team_name: None,
            is_ultraplan: false,
            ultraplan_phase: None,
        }
    }

    fn remote_task(is_ultraplan: bool, phase: Option<UltraplanPhase>) -> BackgroundTaskSummary {
        BackgroundTaskSummary {
            kind: TaskKind::RemoteAgent,
            is_monitor: false,
            is_backgrounded: true,
            team_name: None,
            is_ultraplan,
            ultraplan_phase: phase,
        }
    }

    fn teammate_task(team: &str) -> BackgroundTaskSummary {
        BackgroundTaskSummary {
            kind: TaskKind::InProcessTeammate,
            is_monitor: false,
            is_backgrounded: true,
            team_name: Some(team.to_string()),
            is_ultraplan: false,
            ultraplan_phase: None,
        }
    }

    fn workflow_task() -> BackgroundTaskSummary {
        BackgroundTaskSummary {
            kind: TaskKind::Workflow,
            is_monitor: false,
            is_backgrounded: true,
            team_name: None,
            is_ultraplan: false,
            ultraplan_phase: None,
        }
    }

    fn dream_task() -> BackgroundTaskSummary {
        BackgroundTaskSummary {
            kind: TaskKind::Dream,
            is_monitor: false,
            is_backgrounded: true,
            team_name: None,
            is_ultraplan: false,
            ultraplan_phase: None,
        }
    }

    fn monitor_mcp_task() -> BackgroundTaskSummary {
        BackgroundTaskSummary {
            kind: TaskKind::MonitorMcp,
            is_monitor: false,
            is_backgrounded: true,
            team_name: None,
            is_ultraplan: false,
            ultraplan_phase: None,
        }
    }

    #[test]
    fn pill_label_single_shell() {
        assert_eq!(get_pill_label(&[shell_task(false)]), "1 shell");
    }

    #[test]
    fn pill_label_multiple_shells() {
        assert_eq!(
            get_pill_label(&[shell_task(false), shell_task(false)]),
            "2 shells"
        );
    }

    #[test]
    fn pill_label_shell_and_monitor() {
        assert_eq!(
            get_pill_label(&[shell_task(false), shell_task(true)]),
            "1 shell, 1 monitor"
        );
    }

    #[test]
    fn pill_label_single_agent() {
        assert_eq!(get_pill_label(&[agent_task()]), "1 local agent");
    }

    #[test]
    fn pill_label_multiple_agents() {
        assert_eq!(
            get_pill_label(&[agent_task(), agent_task()]),
            "2 local agents"
        );
    }

    #[test]
    fn pill_label_single_remote() {
        assert_eq!(
            get_pill_label(&[remote_task(false, None)]),
            "◇ 1 cloud session"
        );
    }

    #[test]
    fn pill_label_ultraplan_ready() {
        assert_eq!(
            get_pill_label(&[remote_task(true, Some(UltraplanPhase::PlanReady))]),
            "◆ ultraplan ready"
        );
    }

    #[test]
    fn pill_label_ultraplan_needs_input() {
        assert_eq!(
            get_pill_label(&[remote_task(true, Some(UltraplanPhase::NeedsInput))]),
            "◇ ultraplan needs your input"
        );
    }

    #[test]
    fn pill_label_teammate_same_team() {
        assert_eq!(
            get_pill_label(&[teammate_task("alpha"), teammate_task("alpha")]),
            "1 team"
        );
    }

    #[test]
    fn pill_label_teammate_different_teams() {
        assert_eq!(
            get_pill_label(&[teammate_task("alpha"), teammate_task("beta")]),
            "2 teams"
        );
    }

    #[test]
    fn pill_label_workflow() {
        assert_eq!(get_pill_label(&[workflow_task()]), "1 background workflow");
    }

    #[test]
    fn pill_label_dream() {
        assert_eq!(get_pill_label(&[dream_task()]), "dreaming");
    }

    #[test]
    fn pill_label_monitor_mcp() {
        assert_eq!(get_pill_label(&[monitor_mcp_task()]), "1 monitor");
    }

    #[test]
    fn pill_label_mixed_types() {
        assert_eq!(
            get_pill_label(&[shell_task(false), agent_task()]),
            "2 background tasks"
        );
    }

    #[test]
    fn pill_needs_cta_ultraplan_ready() {
        assert!(pill_needs_cta(&[remote_task(
            true,
            Some(UltraplanPhase::PlanReady)
        )]));
    }

    #[test]
    fn pill_needs_cta_ultraplan_needs_input() {
        assert!(pill_needs_cta(&[remote_task(
            true,
            Some(UltraplanPhase::NeedsInput)
        )]));
    }

    #[test]
    fn pill_needs_cta_not_ultraplan() {
        assert!(!pill_needs_cta(&[remote_task(false, None)]));
    }

    #[test]
    fn pill_needs_cta_multiple_tasks() {
        assert!(!pill_needs_cta(&[
            remote_task(true, Some(UltraplanPhase::PlanReady)),
            remote_task(false, None)
        ]));
    }
}
