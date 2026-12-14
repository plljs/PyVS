use crate::{CliContext, CliError};
use poem_i18n::t;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubscriptionType {
    Free,
    Pro,
    Max,
    Team,
    Enterprise,
    Other,
}

impl SubscriptionType {
    fn from_context(context: &CliContext) -> Self {
        match context.config.get("subscriptionType").map(String::as_str) {
            Some("max") => Self::Max,
            Some("team") => Self::Team,
            Some("enterprise") => Self::Enterprise,
            Some("pro") => Self::Pro,
            Some("free") | None => Self::Free,
            Some(_) => Self::Other,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::Pro => "pro",
            Self::Max => "max",
            Self::Team => "team",
            Self::Enterprise => "enterprise",
            Self::Other => "other",
        }
    }

    fn is_team_or_enterprise(self) -> bool {
        matches!(self, Self::Team | Self::Enterprise)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RateLimitOption {
    label: String,
    value: &'static str,
}

/// 渲染旧版的 `/rate-limit-options` 菜单模型。  
/// TS 从订阅状态、计费访问权限、  
/// GrowthBook 订单标志、升级可用性和额外使用量可用性构建一个 React 对话框。  
/// Rust 可以从注入的配置快照重现该选项决策树，但如果没有产品账户/UI运行时，它无法执行嵌套的升级/额外使用量 JSX 流程。
/// 无头命令将计算出的选项作为数据返回；选择其中一个仍是一个明确的后续命令。
pub fn render_rate_limit_options(context: &CliContext) -> Result<String, CliError> {
    let subscription = SubscriptionType::from_context(context);
    let rate_limit_tier = context
        .config
        .get("rateLimitTier")
        .map(String::as_str)
        .unwrap_or("unknown");
    let overage_status = context
        .config
        .get("overageStatus")
        .map(String::as_str)
        .unwrap_or("unknown");
    let overage_disabled_reason = context
        .config
        .get("overageDisabledReason")
        .map(String::as_str)
        .unwrap_or("none");
    let buy_first = bool_config(context, "tengu_jade_anvil_4", false);
    let extra_usage_enabled = bool_config(context, "extraUsageCommandEnabled", false);
    let upgrade_enabled = bool_config(context, "upgradeCommandEnabled", true);
    let has_extra_usage_enabled = bool_config(context, "hasExtraUsageEnabled", false);
    let has_billing_access = bool_config(context, "hasPoemAiBillingAccess", true);

    let options = build_options(
        subscription,
        rate_limit_tier,
        overage_status,
        overage_disabled_reason,
        buy_first,
        extra_usage_enabled,
        upgrade_enabled,
        has_extra_usage_enabled,
        has_billing_access,
    );

    let option_lines = options
        .iter()
        .enumerate()
        .map(|(index, option)| format!("option_{}={}:{}", index + 1, option.value, option.label))
        .collect::<Vec<_>>();

    let mut lines = vec![
        "rate-limit-options".to_string(),
        "legacy_type=local-jsx".to_string(),
        "view=headless-menu".to_string(),
        format!("subscriptionType={}", subscription.as_str()),
        format!("rateLimitTier={rate_limit_tier}"),
        format!("overageStatus={overage_status}"),
        format!("overageDisabledReason={overage_disabled_reason}"),
        format!("buyFirst={buy_first}"),
        format!("extraUsageCommandEnabled={extra_usage_enabled}"),
        format!("upgradeCommandEnabled={upgrade_enabled}"),
        format!("hasExtraUsageEnabled={has_extra_usage_enabled}"),
        format!("hasPoemAiBillingAccess={has_billing_access}"),
        "dialog_title=What do you want to do?".to_string(),
    ];
    lines.extend(option_lines);
    lines.push("result=ok".to_string());
    lines.push(format!("next={}", t("cli.rateLimitOptions.next")));

    Ok(lines.join("\n"))
}

fn build_options(
    subscription: SubscriptionType,
    rate_limit_tier: &str,
    overage_status: &str,
    overage_disabled_reason: &str,
    buy_first: bool,
    extra_usage_enabled: bool,
    upgrade_enabled: bool,
    has_extra_usage_enabled: bool,
    has_billing_access: bool,
) -> Vec<RateLimitOption> {
    let is_max20x =
        subscription == SubscriptionType::Max && rate_limit_tier == "default_poemai_max_20x";
    let is_team_or_enterprise = subscription.is_team_or_enterprise();
    let needs_admin = is_team_or_enterprise && !has_billing_access;
    let org_spend_cap_depleted = matches!(
        overage_disabled_reason,
        "out_of_credits" | "org_level_disabled_until" | "org_service_zero_credit_limit"
    );

    let mut action_options = Vec::new();
    if extra_usage_enabled && !(needs_admin && org_spend_cap_depleted) {
        let overage_state = matches!(overage_status, "rejected" | "allowed_warning");
        let label = if needs_admin {
            if overage_state {
                "Request more"
            } else {
                "Request extra usage"
            }
        } else if has_extra_usage_enabled {
            "Add funds to continue with extra usage"
        } else {
            "Switch to extra usage"
        };
        action_options.push(RateLimitOption {
            label: label.to_string(),
            value: "extra-usage",
        });
    }

    if !is_max20x && !is_team_or_enterprise && upgrade_enabled {
        action_options.push(RateLimitOption {
            label: t("cli.rateLimitOptions.upgradePlan"),
            value: "upgrade",
        });
    }

    let cancel = RateLimitOption {
        label: t("cli.rateLimitOptions.waitForReset"),
        value: "cancel",
    };
    if buy_first {
        action_options.push(cancel);
        action_options
    } else {
        let mut options = vec![cancel];
        options.extend(action_options);
        options
    }
}

fn bool_config(context: &CliContext, key: &str, default: bool) -> bool {
    context
        .config
        .get(key)
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::render_rate_limit_options;
    use crate::CliContext;

    #[test]
    fn rate_limit_options_default_cancel_then_upgrade_like_ts() {
        let context = CliContext::snapshot();

        let message = render_rate_limit_options(&context).unwrap();

        assert!(message.contains("dialog_title=What do you want to do?"));
        assert!(message.contains("option_1=cancel:Stop and wait for limit to reset"));
        assert!(message.contains("option_2=upgrade:Upgrade your plan"));
        assert!(message.contains("result=ok"));
        assert!(message.contains("run /upgrade or /extra-usage explicitly"));
    }

    #[test]
    fn rate_limit_options_buy_first_orders_actions_before_cancel() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("tengu_jade_anvil_4".to_string(), "true".to_string());
        context
            .config
            .insert("extraUsageCommandEnabled".to_string(), "true".to_string());
        context
            .config
            .insert("hasExtraUsageEnabled".to_string(), "true".to_string());

        let message = render_rate_limit_options(&context).unwrap();

        assert!(message.contains("option_1=extra-usage:Add funds to continue with extra usage"));
        assert!(message.contains("option_2=upgrade:Upgrade your plan"));
        assert!(message.contains("option_3=cancel:Stop and wait for limit to reset"));
    }

    #[test]
    fn rate_limit_options_hides_extra_usage_for_non_admin_depleted_org() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("subscriptionType".to_string(), "team".to_string());
        context
            .config
            .insert("extraUsageCommandEnabled".to_string(), "true".to_string());
        context
            .config
            .insert("hasPoemAiBillingAccess".to_string(), "false".to_string());
        context.config.insert(
            "overageDisabledReason".to_string(),
            "out_of_credits".to_string(),
        );

        let message = render_rate_limit_options(&context).unwrap();

        assert!(message.contains("option_1=cancel:Stop and wait for limit to reset"));
        assert!(!message.contains("option_2=extra-usage"));
        assert!(!message.contains("option_2=upgrade"));
    }
}
