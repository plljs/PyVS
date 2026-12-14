//! 伙伴生成系统。
//!
//! 使用 Mulberry32 PRNG 确定性生成伙伴属性。

use crate::types::*;
use std::collections::HashMap;
use std::sync::Mutex;

/// CompanionBones — 确定性部分，从 hash(userId) 派生。
#[derive(Debug, Clone, PartialEq)]
pub struct CompanionBones {
    pub rarity: Rarity,
    pub species: Species,
    pub eye: String,
    pub hat: Hat,
    pub shiny: bool,
    pub stats: HashMap<String, u32>,
}

/// CompanionSoul — 模型生成的灵魂，首次孵化后存储。
#[derive(Debug, Clone, PartialEq)]
pub struct CompanionSoul {
    pub name: String,
    pub personality: String,
}

/// Companion — Bones + Soul + 孵化时间。
#[derive(Debug, Clone, PartialEq)]
pub struct Companion {
    pub bones: CompanionBones,
    pub soul: CompanionSoul,
    pub hatched_at: u64,
}

/// Roll 结果。
#[derive(Debug, Clone)]
pub struct Roll {
    pub bones: CompanionBones,
    pub inspiration_seed: u32,
}

/// Mulberry32 PRNG。
fn mulberry32(seed: u32) -> impl FnMut() -> f64 {
    let mut a = seed;
    move || {
        a = a.wrapping_add(0x6d2b79f5);
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        t ^= t >> 14;
        (t as f64) / 4294967296.0
    }
}

/// Bun.hash 兼容哈希。
///
/// Bun 的 `Bun.hash()` 走 Zig `std.hash.Wyhash.hash(0, input)`；这里保留完整
/// 64-bit 输出，再在调用点按 TS 现有用法截取低 32 位作为 seed。
fn hash_string(s: &str) -> u32 {
    wyhash(0, s.as_bytes()) as u32
}

const WYHASH_SECRET: [u64; 4] = [
    0xa076_1d64_78bd_642f,
    0xe703_7ed1_a0b4_28db,
    0x8ebc_6af0_9c88_c6e3,
    0x5899_65cc_7537_4cc3,
];

#[inline]
fn read<const N: usize>(data: &[u8]) -> u64 {
    debug_assert!(N <= 8);
    let mut bytes = [0u8; N];
    bytes.copy_from_slice(&data[..N]);
    let mut wide = [0u8; 8];
    wide[..N].copy_from_slice(&bytes);
    u64::from_le_bytes(wide)
}

#[inline]
fn mum(a: &mut u64, b: &mut u64) {
    let x = (*a as u128).wrapping_mul(*b as u128);
    *a = x as u64;
    *b = (x >> 64) as u64;
}

#[inline]
fn mix(a: u64, b: u64) -> u64 {
    let mut a = a;
    let mut b = b;
    mum(&mut a, &mut b);
    a ^ b
}

struct Wyhash {
    a: u64,
    b: u64,
    state: [u64; 3],
    total_len: usize,
}

impl Wyhash {
    fn init(seed: u64) -> Self {
        let state0 = seed ^ mix(seed ^ WYHASH_SECRET[0], WYHASH_SECRET[1]);
        Self {
            a: 0,
            b: 0,
            state: [state0, state0, state0],
            total_len: 0,
        }
    }

    fn small_key(&mut self, input: &[u8]) {
        debug_assert!(input.len() <= 16);
        if input.len() >= 4 {
            let end = input.len() - 4;
            let quarter = (input.len() >> 3) << 2;
            self.a = (read::<4>(&input[0..]) << 32) | read::<4>(&input[quarter..]);
            self.b = (read::<4>(&input[end..]) << 32) | read::<4>(&input[end - quarter..]);
        } else if !input.is_empty() {
            self.a = ((input[0] as u64) << 16)
                | ((input[input.len() >> 1] as u64) << 8)
                | input[input.len() - 1] as u64;
            self.b = 0;
        } else {
            self.a = 0;
            self.b = 0;
        }
    }

    fn round(&mut self, input: &[u8; 48]) {
        for i in 0..3 {
            let a = read::<8>(&input[8 * (2 * i)..]);
            let b = read::<8>(&input[8 * (2 * i + 1)..]);
            self.state[i] = mix(a ^ WYHASH_SECRET[i + 1], b ^ self.state[i]);
        }
    }

    fn final0(&mut self) {
        self.state[0] ^= self.state[1] ^ self.state[2];
    }

    fn final1(&mut self, input_lb: &[u8], start_pos: usize) {
        debug_assert!(input_lb.len() >= 16);
        debug_assert!(input_lb.len() - start_pos <= 48);
        let input = &input_lb[start_pos..];
        let mut i = 0;
        while i + 16 < input.len() {
            self.state[0] = mix(
                read::<8>(&input[i..]) ^ WYHASH_SECRET[1],
                read::<8>(&input[i + 8..]) ^ self.state[0],
            );
            i += 16;
        }
        self.a = read::<8>(&input_lb[input_lb.len() - 16..][0..8]);
        self.b = read::<8>(&input_lb[input_lb.len() - 8..][0..8]);
    }

    fn final2(&mut self) -> u64 {
        self.a ^= WYHASH_SECRET[1];
        self.b ^= self.state[0];
        mum(&mut self.a, &mut self.b);
        mix(
            self.a ^ WYHASH_SECRET[0] ^ self.total_len as u64,
            self.b ^ WYHASH_SECRET[1],
        )
    }

    fn hash(seed: u64, input: &[u8]) -> u64 {
        let mut self_ = Self::init(seed);
        if input.len() <= 16 {
            self_.small_key(input);
        } else {
            let mut i = 0;
            if input.len() >= 48 {
                while i + 48 < input.len() {
                    let mut block = [0u8; 48];
                    block.copy_from_slice(&input[i..i + 48]);
                    self_.round(&block);
                    i += 48;
                }
                self_.final0();
            }
            self_.final1(input, i);
        }
        self_.total_len = input.len();
        self_.final2()
    }
}

fn wyhash(seed: u64, input: &[u8]) -> u64 {
    Wyhash::hash(seed, input)
}

/// 从数组中随机选择。
fn pick<T: Clone>(rng: &mut impl FnMut() -> f64, arr: &[T]) -> T {
    let idx = (rng() * arr.len() as f64).floor() as usize;
    arr[idx.min(arr.len() - 1)].clone()
}

/// 按权重随机选择稀有度。
fn roll_rarity(rng: &mut impl FnMut() -> f64) -> Rarity {
    let total: u32 = RARITY_WEIGHTS.iter().map(|(_, w)| w).sum();
    let mut roll = rng() * total as f64;
    for (rarity, weight) in RARITY_WEIGHTS {
        roll -= *weight as f64;
        if roll < 0.0 {
            return *rarity;
        }
    }
    Rarity::Common
}

/// 掷属性。
fn roll_stats(rng: &mut impl FnMut() -> f64, rarity: Rarity) -> HashMap<String, u32> {
    let floor = RARITY_FLOOR
        .iter()
        .find(|(r, _)| *r == rarity)
        .map(|(_, f)| *f)
        .unwrap_or(5);
    let peak = pick(rng, STAT_NAMES);
    let mut dump = pick(rng, STAT_NAMES);
    while dump == peak {
        dump = pick(rng, STAT_NAMES);
    }

    let mut stats = HashMap::new();
    for name in STAT_NAMES {
        let val = if *name == peak {
            (floor + 50 + (rng() * 30.0).floor() as u32).min(100)
        } else if *name == dump {
            (floor as i32 - 10 + (rng() * 15.0).floor() as i32).max(1) as u32
        } else {
            floor + (rng() * 40.0).floor() as u32
        };
        stats.insert(name.name().to_string(), val);
    }
    stats
}

/// 从 PRNG 生成 Roll。
fn roll_from(rng: &mut impl FnMut() -> f64) -> Roll {
    let rarity = roll_rarity(rng);
    let species = pick(rng, SPECIES);
    let eye = pick(rng, EYES).to_string();
    let hat = if rarity == Rarity::Common {
        Hat::None
    } else {
        pick(rng, HATS)
    };
    let shiny = rng() < 0.01;
    let stats = roll_stats(rng, rarity);
    let inspiration_seed = (rng() * 1_000_000_000.0).floor() as u32;

    Roll {
        bones: CompanionBones {
            rarity,
            species,
            eye,
            hat,
            shiny,
            stats,
        },
        inspiration_seed,
    }
}

const SALT: &str = "friend-2026-401";

static ROLL_CACHE: Mutex<Option<(String, Roll)>> = Mutex::new(None);

/// 确定性生成 Roll（带缓存）。
pub fn roll(user_id: &str) -> Roll {
    let key = format!("{user_id}{SALT}");
    if let Ok(cache) = ROLL_CACHE.lock()
        && let Some((ref cached_key, ref cached_roll)) = *cache
        && *cached_key == key
    {
        return cached_roll.clone();
    }
    let seed = hash_string(&key);
    let mut rng = mulberry32(seed);
    let result = roll_from(&mut rng);
    if let Ok(mut cache) = ROLL_CACHE.lock() {
        *cache = Some((key, result.clone()));
    }
    result
}

/// 用自定义种子生成 Roll。
pub fn roll_with_seed(seed: &str) -> Roll {
    let hash = hash_string(seed);
    let mut rng = mulberry32(hash);
    roll_from(&mut rng)
}

/// 获取伙伴（从 Bones 重建）。
pub fn get_companion(user_id: &str, name: &str, personality: &str) -> Companion {
    let r = roll(user_id);
    Companion {
        bones: r.bones,
        soul: CompanionSoul {
            name: name.to_string(),
            personality: personality.to_string(),
        },
        hatched_at: 0,
    }
}

/// 从持久化 companion soul 重建完整 companion。
///
/// 与 TS `getCompanion()` 一致：bones 总是由 user id 派生，旧配置里伪造或过期的
/// bones 字段不会参与结果。
pub fn restore_companion(user_id: &str, stored: &StoredCompanion) -> Companion {
    let r = roll(user_id);
    Companion {
        bones: r.bones,
        soul: CompanionSoul {
            name: stored.name.clone(),
            personality: stored.personality.clone(),
        },
        hatched_at: stored.hatched_at,
    }
}

/// 将旧格式 draft 规范化为只持久化 soul + hatch 时间的新格式。
pub fn normalize_stored_companion(draft: StoredCompanionDraft) -> StoredCompanion {
    StoredCompanion {
        name: draft.name,
        personality: draft.personality,
        hatched_at: draft.hatched_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mulberry32_deterministic() {
        let mut rng1 = mulberry32(42);
        let mut rng2 = mulberry32(42);
        for _ in 0..100 {
            assert!((rng1() - rng2()).abs() < f64::EPSILON);
        }
    }

    #[test]
    fn mulberry32_matches_ts_reference_vector() {
        let mut rng = mulberry32(42);
        let expected = [
            0.6011037519201636,
            0.44829055899754167,
            0.8524657934904099,
            0.6697340414393693,
            0.17481389874592423,
        ];
        for expected in expected {
            assert!((rng() - expected).abs() < f64::EPSILON);
        }
    }

    #[test]
    fn hash_string_matches_bun_hash_low32_reference_vectors() {
        assert_eq!(hash_string(""), 3_804_095_577);
        assert_eq!(hash_string("test-user"), 303_436_824);
        assert_eq!(hash_string("test-seed"), 3_015_069_007);
        assert_eq!(hash_string("anonfriend-2026-401"), 3_162_460_961);
        assert_eq!(hash_string("user-123friend-2026-401"), 4_273_351_960);
        assert_eq!(hash_string("oauth-uuidfriend-2026-401"), 2_919_534_939);
    }

    #[test]
    fn roll_deterministic() {
        let r1 = roll("user-123");
        let r2 = roll("user-123");
        assert_eq!(r1.bones.rarity, r2.bones.rarity);
        assert_eq!(r1.bones.species, r2.bones.species);
        assert_eq!(r1.bones.eye, r2.bones.eye);
        assert_eq!(r1.bones.hat, r2.bones.hat);
    }

    #[test]
    fn roll_different_users() {
        let r1 = roll("user-aaa");
        let r2 = roll("user-bbb");
        // 不同用户很可能会得到不同的物种，但无法保证，因此这里只检查函数不会恐慌
        let _ = (r1.bones.species, r2.bones.species);
    }

    #[test]
    fn roll_with_seed_works() {
        let r = roll_with_seed("test-seed");
        assert!(SPECIES.contains(&r.bones.species));
        assert!(RARITIES.contains(&r.bones.rarity));
    }

    #[test]
    fn rarity_distribution() {
        let mut counts = HashMap::new();
        for i in 0..1000 {
            let r = roll_with_seed(&format!("seed-{i}"));
            *counts.entry(r.bones.rarity).or_insert(0u32) += 1;
        }
        // 普通稀有度应最常见
        let common = counts.get(&Rarity::Common).copied().unwrap_or(0);
        let legendary = counts.get(&Rarity::Legendary).copied().unwrap_or(0);
        assert!(
            common > legendary,
            "Common ({common}) should be > Legendary ({legendary})"
        );
    }

    #[test]
    fn stats_have_correct_count() {
        let r = roll("stats-test");
        assert_eq!(r.bones.stats.len(), 5);
    }

    #[test]
    fn shiny_is_rare() {
        let mut shiny_count = 0;
        for i in 0..1000 {
            let r = roll_with_seed(&format!("shiny-{i}"));
            if r.bones.shiny {
                shiny_count += 1;
            }
        }
        // 闪光类型应约占 1%
        assert!(
            shiny_count < 50,
            "Shiny count should be <50, got {shiny_count}"
        );
    }

    #[test]
    fn common_has_no_hat() {
        for i in 0..100 {
            let r = roll_with_seed(&format!("hat-{i}"));
            if r.bones.rarity == Rarity::Common {
                assert_eq!(r.bones.hat, Hat::None);
            }
        }
    }

    #[test]
    fn get_companion_creates_valid() {
        let c = get_companion("test", "Duck", "friendly");
        assert_eq!(c.soul.name, "Duck");
        assert_eq!(c.soul.personality, "friendly");
    }

    #[test]
    fn restore_companion_uses_stored_soul_and_generated_bones() {
        let stored = StoredCompanion::new("Mochi", "curious", 1234);
        let restored = restore_companion("restore-user", &stored);
        let rolled = roll("restore-user");
        assert_eq!(restored.soul.name, "Mochi");
        assert_eq!(restored.soul.personality, "curious");
        assert_eq!(restored.hatched_at, 1234);
        assert_eq!(restored.bones, rolled.bones);
    }

    #[test]
    fn normalize_stored_companion_drops_stale_bones() {
        let mut stale_bones = HashMap::new();
        stale_bones.insert("rarity".to_string(), "legendary".to_string());
        let normalized = normalize_stored_companion(StoredCompanionDraft {
            name: "Pip".to_string(),
            personality: "methodical".to_string(),
            hatched_at: 9,
            stale_bones,
        });
        assert_eq!(normalized, StoredCompanion::new("Pip", "methodical", 9));
    }
}
