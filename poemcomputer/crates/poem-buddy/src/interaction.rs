//! 伙伴交互系统。
//!
//! 管理伙伴的心情、经验值、等级和互动行为。

use std::collections::BTreeMap;

/// 伙伴心情。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mood {
    /// 悲伤。
    Sad,
    /// 平静。
    Neutral,
    /// 开心。
    Happy,
    /// 兴奋。
    Excited,
    /// 疲惫。
    Tired,
}

impl Mood {
    /// 心情名称。
    pub fn name(self) -> &'static str {
        match self {
            Mood::Sad => "sad",
            Mood::Neutral => "neutral",
            Mood::Happy => "happy",
            Mood::Excited => "excited",
            Mood::Tired => "tired",
        }
    }

    /// 心情表情。
    pub fn emoji(self) -> &'static str {
        match self {
            Mood::Sad => ":(",
            Mood::Neutral => ":|",
            Mood::Happy => ":)",
            Mood::Excited => ":D",
            Mood::Tired => "zzz",
        }
    }
}

/// 交互类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Interaction {
    /// 喂食。
    Feed,
    /// 玩耍。
    Play,
    /// 休息。
    Rest,
    /// 训练（调试）。
    Train,
    /// 表扬。
    Praise,
}

impl Interaction {
    /// 交互名称。
    pub fn name(self) -> &'static str {
        match self {
            Interaction::Feed => "feed",
            Interaction::Play => "play",
            Interaction::Rest => "rest",
            Interaction::Train => "train",
            Interaction::Praise => "praise",
        }
    }
}

/// 伙伴状态。
#[derive(Debug, Clone, PartialEq)]
pub struct CompanionState {
    /// 伙伴引用（用户 ID）。
    pub user_id: String,
    /// 当前心情。
    pub mood: Mood,
    /// 幸福度 (0-100)。
    pub happiness: u32,
    /// 饱食度 (0-100)。
    pub fullness: u32,
    /// 精力值 (0-100)。
    pub energy: u32,
    /// 经验值。
    pub experience: u64,
    /// 等级。
    pub level: u32,
    /// 交互历史。
    pub interaction_log: Vec<InteractionRecord>,
    /// 总交互次数。
    pub total_interactions: u64,
}

/// 交互记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InteractionRecord {
    /// 交互类型。
    pub interaction: Interaction,
    /// 交互时间（毫秒时间戳）。
    pub timestamp_ms: u64,
    /// 获得的经验值。
    pub xp_gained: u64,
}

impl CompanionState {
    /// 创建伙伴状态。
    pub fn new(user_id: impl Into<String>) -> Self {
        Self {
            user_id: user_id.into(),
            mood: Mood::Neutral,
            happiness: 50,
            fullness: 50,
            energy: 50,
            experience: 0,
            level: 1,
            interaction_log: Vec::new(),
            total_interactions: 0,
        }
    }

    /// 执行交互。
    pub fn interact(&mut self, interaction: Interaction) -> InteractionResult {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        let (happiness_delta, fullness_delta, energy_delta, xp) = match interaction {
            Interaction::Feed => (5, 30, 0, 10),
            Interaction::Play => (20, -5, -15, 20),
            Interaction::Rest => (5, 0, 30, 5),
            Interaction::Train => (10, -10, -20, 50),
            Interaction::Praise => (25, 0, 0, 15),
        };

        self.happiness = (self.happiness as i32 + happiness_delta).clamp(0, 100) as u32;
        self.fullness = (self.fullness as i32 + fullness_delta).clamp(0, 100) as u32;
        self.energy = (self.energy as i32 + energy_delta).clamp(0, 100) as u32;
        self.experience += xp;
        self.total_interactions += 1;

        // 检查升级
        let leveled_up = self.check_level_up();

        // 更新心情
        self.update_mood();

        self.interaction_log.push(InteractionRecord {
            interaction,
            timestamp_ms: now_ms,
            xp_gained: xp,
        });

        InteractionResult {
            happiness_delta,
            fullness_delta,
            energy_delta,
            xp_gained: xp,
            leveled_up,
            new_level: self.level,
            new_mood: self.mood,
        }
    }

    /// 检查并处理升级。
    fn check_level_up(&mut self) -> bool {
        let required = xp_for_level(self.level + 1);
        if self.experience >= required {
            self.level += 1;
            true
        } else {
            false
        }
    }

    /// 更新心情。
    fn update_mood(&mut self) {
        self.mood = if self.energy < 20 {
            Mood::Tired
        } else if self.happiness < 30 {
            Mood::Sad
        } else if self.happiness >= 80 && self.energy >= 60 {
            Mood::Excited
        } else if self.happiness >= 50 {
            Mood::Happy
        } else {
            Mood::Neutral
        };
    }

    /// 距下一级所需经验值。
    pub fn xp_to_next_level(&self) -> u64 {
        let required = xp_for_level(self.level + 1);
        required.saturating_sub(self.experience)
    }

    /// 当前等级进度百分比 (0-100)。
    pub fn level_progress(&self) -> u8 {
        let current_floor = xp_for_level(self.level);
        let next = xp_for_level(self.level + 1);
        if next == current_floor {
            return 100;
        }
        let progress = self.experience - current_floor;
        let total = next - current_floor;
        ((progress as f64 / total as f64) * 100.0).min(100.0) as u8
    }

    /// 最近 N 条交互记录。
    pub fn recent_interactions(&self, n: usize) -> &[InteractionRecord] {
        let start = self.interaction_log.len().saturating_sub(n);
        &self.interaction_log[start..]
    }

    /// 按类型统计交互次数。
    pub fn interaction_counts(&self) -> BTreeMap<Interaction, u64> {
        let mut counts = BTreeMap::new();
        for record in &self.interaction_log {
            *counts.entry(record.interaction).or_insert(0) += 1;
        }
        counts
    }
}

/// 交互结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InteractionResult {
    /// 幸福度变化。
    pub happiness_delta: i32,
    /// 饱食度变化。
    pub fullness_delta: i32,
    /// 精力值变化。
    pub energy_delta: i32,
    /// 获得的经验值。
    pub xp_gained: u64,
    /// 是否升级。
    pub leveled_up: bool,
    /// 新等级。
    pub new_level: u32,
    /// 新心情。
    pub new_mood: Mood,
}

/// 计算指定等级所需经验值。
pub fn xp_for_level(level: u32) -> u64 {
    // 每级需要 level^2 * 100 经验
    (level as u64).pow(2) * 100
}

/// 获取等级称号。
pub fn level_title(level: u32) -> &'static str {
    match level {
        0..=4 => "newcomer",
        5..=9 => "apprentice",
        10..=19 => "journeyman",
        20..=29 => "expert",
        30..=49 => "master",
        _ => "legend",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn companion_state_new() {
        let state = CompanionState::new("user-1");
        assert_eq!(state.mood, Mood::Neutral);
        assert_eq!(state.level, 1);
        assert_eq!(state.experience, 0);
    }

    #[test]
    fn companion_interact_feed() {
        let mut state = CompanionState::new("user-1");
        let result = state.interact(Interaction::Feed);
        assert_eq!(result.fullness_delta, 30);
        assert_eq!(result.xp_gained, 10);
        assert_eq!(state.fullness, 80);
    }

    #[test]
    fn companion_interact_play() {
        let mut state = CompanionState::new("user-1");
        let result = state.interact(Interaction::Play);
        assert_eq!(result.happiness_delta, 20);
        assert!(result.energy_delta < 0);
    }

    #[test]
    fn companion_level_up() {
        let mut state = CompanionState::new("user-1");
        // 1 级升至 2 级需要 400 点经验值（2^2 * 100）
        state.experience = 0;
        let result = state.interact(Interaction::Train);
        assert_eq!(result.xp_gained, 50);
        // 还需要更多经验值才能升级
        while state.level == 1 {
            state.interact(Interaction::Train);
        }
        assert_eq!(state.level, 2);
    }

    #[test]
    fn companion_mood_tired() {
        let mut state = CompanionState::new("user-1");
        state.energy = 10;
        state.update_mood();
        assert_eq!(state.mood, Mood::Tired);
    }

    #[test]
    fn companion_mood_excited() {
        let mut state = CompanionState::new("user-1");
        state.happiness = 90;
        state.energy = 70;
        state.update_mood();
        assert_eq!(state.mood, Mood::Excited);
    }

    #[test]
    fn xp_for_level_formula() {
        assert_eq!(xp_for_level(1), 100);
        assert_eq!(xp_for_level(2), 400);
        assert_eq!(xp_for_level(3), 900);
    }

    #[test]
    fn level_title_returns_correct() {
        assert_eq!(level_title(1), "newcomer");
        assert_eq!(level_title(10), "journeyman");
        assert_eq!(level_title(50), "legend");
    }

    #[test]
    fn interaction_counts() {
        let mut state = CompanionState::new("user-1");
        state.interact(Interaction::Feed);
        state.interact(Interaction::Feed);
        state.interact(Interaction::Play);
        let counts = state.interaction_counts();
        assert_eq!(counts.get(&Interaction::Feed), Some(&2));
        assert_eq!(counts.get(&Interaction::Play), Some(&1));
    }

    #[test]
    fn mood_emoji() {
        assert_eq!(Mood::Happy.emoji(), ":)");
        assert_eq!(Mood::Sad.emoji(), ":(");
    }
}
