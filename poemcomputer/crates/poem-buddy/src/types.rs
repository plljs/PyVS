//! 伙伴类型定义。

use std::collections::HashMap;

/// 稀有度。
pub const RARITIES: &[Rarity] = &[
    Rarity::Common,
    Rarity::Uncommon,
    Rarity::Rare,
    Rarity::Epic,
    Rarity::Legendary,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rarity {
    Common,
    Uncommon,
    Rare,
    Epic,
    Legendary,
}

impl Rarity {
    pub fn name(self) -> &'static str {
        match self {
            Rarity::Common => "common",
            Rarity::Uncommon => "uncommon",
            Rarity::Rare => "rare",
            Rarity::Epic => "epic",
            Rarity::Legendary => "legendary",
        }
    }
}

/// 物种。
pub const SPECIES: &[Species] = &[
    Species::Duck,
    Species::Goose,
    Species::Blob,
    Species::Cat,
    Species::Dragon,
    Species::Octopus,
    Species::Owl,
    Species::Penguin,
    Species::Turtle,
    Species::Snail,
    Species::Ghost,
    Species::Axolotl,
    Species::Capybara,
    Species::Cactus,
    Species::Robot,
    Species::Rabbit,
    Species::Mushroom,
    Species::Chonk,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Species {
    Duck,
    Goose,
    Blob,
    Cat,
    Dragon,
    Octopus,
    Owl,
    Penguin,
    Turtle,
    Snail,
    Ghost,
    Axolotl,
    Capybara,
    Cactus,
    Robot,
    Rabbit,
    Mushroom,
    Chonk,
}

impl Species {
    pub fn name(self) -> &'static str {
        match self {
            Species::Duck => "duck",
            Species::Goose => "goose",
            Species::Blob => "blob",
            Species::Cat => "cat",
            Species::Dragon => "dragon",
            Species::Octopus => "octopus",
            Species::Owl => "owl",
            Species::Penguin => "penguin",
            Species::Turtle => "turtle",
            Species::Snail => "snail",
            Species::Ghost => "ghost",
            Species::Axolotl => "axolotl",
            Species::Capybara => "capybara",
            Species::Cactus => "cactus",
            Species::Robot => "robot",
            Species::Rabbit => "rabbit",
            Species::Mushroom => "mushroom",
            Species::Chonk => "chonk",
        }
    }
}

/// 眼睛样式。
pub const EYES: &[&str] = &["·", "✦", "×", "◉", "@", "°"];

/// 帽子样式。
pub const HATS: &[Hat] = &[
    Hat::None,
    Hat::Crown,
    Hat::Tophat,
    Hat::Propeller,
    Hat::Halo,
    Hat::Wizard,
    Hat::Beanie,
    Hat::Tinyduck,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hat {
    None,
    Crown,
    Tophat,
    Propeller,
    Halo,
    Wizard,
    Beanie,
    Tinyduck,
}

impl Hat {
    pub fn name(self) -> &'static str {
        match self {
            Hat::None => "none",
            Hat::Crown => "crown",
            Hat::Tophat => "tophat",
            Hat::Propeller => "propeller",
            Hat::Halo => "halo",
            Hat::Wizard => "wizard",
            Hat::Beanie => "beanie",
            Hat::Tinyduck => "tinyduck",
        }
    }
}

/// 属性名称。
pub const STAT_NAMES: &[StatName] = &[
    StatName::Debugging,
    StatName::Patience,
    StatName::Chaos,
    StatName::Wisdom,
    StatName::Snark,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatName {
    Debugging,
    Patience,
    Chaos,
    Wisdom,
    Snark,
}

impl StatName {
    pub fn name(self) -> &'static str {
        match self {
            StatName::Debugging => "DEBUGGING",
            StatName::Patience => "PATIENCE",
            StatName::Chaos => "CHAOS",
            StatName::Wisdom => "WISDOM",
            StatName::Snark => "SNARK",
        }
    }
}

/// 持久化配置中实际保存的伙伴数据。
///
/// TS 版不会持久化 bones，读取时会按 user id 重新掷出，避免用户通过编辑配置伪造稀有度。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCompanion {
    pub name: String,
    pub personality: String,
    pub hatched_at: u64,
}

/// 旧格式配置可能保存了 bones 字段；迁移时只保留 soul 与 hatch 时间。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCompanionDraft {
    pub name: String,
    pub personality: String,
    pub hatched_at: u64,
    pub stale_bones: HashMap<String, String>,
}

impl StoredCompanion {
    pub fn new(name: impl Into<String>, personality: impl Into<String>, hatched_at: u64) -> Self {
        Self {
            name: name.into(),
            personality: personality.into(),
            hatched_at,
        }
    }
}

/// 稀有度权重。
pub const RARITY_WEIGHTS: &[(Rarity, u32)] = &[
    (Rarity::Common, 60),
    (Rarity::Uncommon, 25),
    (Rarity::Rare, 10),
    (Rarity::Epic, 4),
    (Rarity::Legendary, 1),
];

/// 稀有度星级显示。
pub const RARITY_STARS: &[(Rarity, &str)] = &[
    (Rarity::Common, "★"),
    (Rarity::Uncommon, "★★"),
    (Rarity::Rare, "★★★"),
    (Rarity::Epic, "★★★★"),
    (Rarity::Legendary, "★★★★★"),
];

/// 稀有度属性下限。
pub const RARITY_FLOOR: &[(Rarity, u32)] = &[
    (Rarity::Common, 5),
    (Rarity::Uncommon, 15),
    (Rarity::Rare, 25),
    (Rarity::Epic, 35),
    (Rarity::Legendary, 50),
];
