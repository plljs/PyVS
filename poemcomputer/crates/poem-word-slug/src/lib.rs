//! TS src/utils/words.ts 的 Rust 复刻。
//!
//! 本 crate 只负责随机词 slug。词表必须保留 TS 原始顺序和重复项，因为重复项会影响
//! `randomBytes(4).readUInt32BE(0) % len` 的抽样权重。

use poem_i18n::{t, t_with_params};
use std::error::Error;
use std::fmt::{Display, Formatter};

/// TS words.ts ADJECTIVES 原始词表，保留顺序和重复项。
pub const ADJECTIVES: &[&str] = &[
    "abundant",
    "ancient",
    "bright",
    "calm",
    "cheerful",
    "clever",
    "cozy",
    "curious",
    "dapper",
    "dazzling",
    "deep",
    "delightful",
    "eager",
    "elegant",
    "enchanted",
    "fancy",
    "fluffy",
    "gentle",
    "gleaming",
    "golden",
    "graceful",
    "happy",
    "hidden",
    "humble",
    "jolly",
    "joyful",
    "keen",
    "kind",
    "lively",
    "lovely",
    "lucky",
    "luminous",
    "magical",
    "majestic",
    "mellow",
    "merry",
    "mighty",
    "misty",
    "noble",
    "peaceful",
    "playful",
    "polished",
    "precious",
    "proud",
    "quiet",
    "quirky",
    "radiant",
    "rosy",
    "serene",
    "shiny",
    "silly",
    "sleepy",
    "smooth",
    "snazzy",
    "snug",
    "snuggly",
    "soft",
    "sparkling",
    "spicy",
    "splendid",
    "sprightly",
    "starry",
    "steady",
    "sunny",
    "swift",
    "tender",
    "tidy",
    "toasty",
    "tranquil",
    "twinkly",
    "valiant",
    "vast",
    "velvet",
    "vivid",
    "warm",
    "whimsical",
    "wild",
    "wise",
    "witty",
    "wondrous",
    "zany",
    "zesty",
    "zippy",
    "breezy",
    "bubbly",
    "buzzing",
    "cheeky",
    "cosmic",
    "cozy",
    "crispy",
    "crystalline",
    "cuddly",
    "drifting",
    "dreamy",
    "effervescent",
    "ethereal",
    "fizzy",
    "flickering",
    "floating",
    "floofy",
    "fluttering",
    "foamy",
    "frolicking",
    "fuzzy",
    "giggly",
    "glimmering",
    "glistening",
    "glittery",
    "glowing",
    "goofy",
    "groovy",
    "harmonic",
    "hazy",
    "humming",
    "iridescent",
    "jaunty",
    "jazzy",
    "jiggly",
    "melodic",
    "moonlit",
    "mossy",
    "nifty",
    "peppy",
    "prancy",
    "purrfect",
    "purring",
    "quizzical",
    "rippling",
    "rustling",
    "shimmering",
    "shimmying",
    "snappy",
    "snoopy",
    "squishy",
    "swirling",
    "ticklish",
    "tingly",
    "twinkling",
    "velvety",
    "wiggly",
    "wobbly",
    "woolly",
    "zazzy",
    "abstract",
    "adaptive",
    "agile",
    "async",
    "atomic",
    "binary",
    "cached",
    "compiled",
    "composed",
    "compressed",
    "concurrent",
    "cryptic",
    "curried",
    "declarative",
    "delegated",
    "distributed",
    "dynamic",
    "eager",
    "elegant",
    "encapsulated",
    "enumerated",
    "eventual",
    "expressive",
    "federated",
    "functional",
    "generic",
    "greedy",
    "hashed",
    "idempotent",
    "immutable",
    "imperative",
    "indexed",
    "inherited",
    "iterative",
    "lazy",
    "lexical",
    "linear",
    "linked",
    "logical",
    "memoized",
    "modular",
    "mutable",
    "nested",
    "optimized",
    "parallel",
    "parsed",
    "partitioned",
    "piped",
    "polymorphic",
    "pure",
    "reactive",
    "recursive",
    "refactored",
    "reflective",
    "replicated",
    "resilient",
    "robust",
    "scalable",
    "sequential",
    "serialized",
    "sharded",
    "sorted",
    "staged",
    "stateful",
    "stateless",
    "streamed",
    "structured",
    "synchronous",
    "synthetic",
    "temporal",
    "transient",
    "typed",
    "unified",
    "validated",
    "vectorized",
    "virtual",
];

/// TS words.ts VERBS 原始词表，保留顺序和重复项。
pub const VERBS: &[&str] = &[
    "baking",
    "beaming",
    "booping",
    "bouncing",
    "brewing",
    "bubbling",
    "chasing",
    "churning",
    "coalescing",
    "conjuring",
    "cooking",
    "crafting",
    "crunching",
    "cuddling",
    "dancing",
    "dazzling",
    "discovering",
    "doodling",
    "dreaming",
    "drifting",
    "enchanting",
    "exploring",
    "finding",
    "floating",
    "fluttering",
    "foraging",
    "forging",
    "frolicking",
    "gathering",
    "giggling",
    "gliding",
    "greeting",
    "growing",
    "hatching",
    "herding",
    "honking",
    "hopping",
    "hugging",
    "humming",
    "imagining",
    "inventing",
    "jingling",
    "juggling",
    "jumping",
    "kindling",
    "knitting",
    "launching",
    "leaping",
    "mapping",
    "marinating",
    "meandering",
    "mixing",
    "moseying",
    "munching",
    "napping",
    "nibbling",
    "noodling",
    "orbiting",
    "painting",
    "percolating",
    "petting",
    "plotting",
    "pondering",
    "popping",
    "prancing",
    "purring",
    "puzzling",
    "questing",
    "riding",
    "roaming",
    "rolling",
    "sauteeing",
    "scribbling",
    "seeking",
    "shimmying",
    "singing",
    "skipping",
    "sleeping",
    "snacking",
    "sniffing",
    "snuggling",
    "soaring",
    "sparking",
    "spinning",
    "splashing",
    "sprouting",
    "squishing",
    "stargazing",
    "stirring",
    "strolling",
    "swimming",
    "swinging",
    "tickling",
    "tinkering",
    "toasting",
    "tumbling",
    "twirling",
    "waddling",
    "wandering",
    "watching",
    "weaving",
    "whistling",
    "wibbling",
    "wiggling",
    "wishing",
    "wobbling",
    "wondering",
    "yawning",
    "zooming",
];

/// TS words.ts NOUNS 原始词表，保留顺序和重复项。
pub const NOUNS: &[&str] = &[
    "aurora",
    "avalanche",
    "blossom",
    "breeze",
    "brook",
    "bubble",
    "canyon",
    "cascade",
    "cloud",
    "clover",
    "comet",
    "coral",
    "cosmos",
    "creek",
    "crescent",
    "crystal",
    "dawn",
    "dewdrop",
    "dusk",
    "eclipse",
    "ember",
    "feather",
    "fern",
    "firefly",
    "flame",
    "flurry",
    "fog",
    "forest",
    "frost",
    "galaxy",
    "garden",
    "glacier",
    "glade",
    "grove",
    "harbor",
    "horizon",
    "island",
    "lagoon",
    "lake",
    "leaf",
    "lightning",
    "meadow",
    "meteor",
    "mist",
    "moon",
    "moonbeam",
    "mountain",
    "nebula",
    "nova",
    "ocean",
    "orbit",
    "pebble",
    "petal",
    "pine",
    "planet",
    "pond",
    "puddle",
    "quasar",
    "rain",
    "rainbow",
    "reef",
    "ripple",
    "river",
    "shore",
    "sky",
    "snowflake",
    "spark",
    "spring",
    "star",
    "stardust",
    "starlight",
    "storm",
    "stream",
    "summit",
    "sun",
    "sunbeam",
    "sunrise",
    "sunset",
    "thunder",
    "tide",
    "twilight",
    "valley",
    "volcano",
    "waterfall",
    "wave",
    "willow",
    "wind",
    "alpaca",
    "axolotl",
    "badger",
    "bear",
    "beaver",
    "bee",
    "bird",
    "bumblebee",
    "bunny",
    "cat",
    "chipmunk",
    "crab",
    "crane",
    "deer",
    "dolphin",
    "dove",
    "dragon",
    "dragonfly",
    "duckling",
    "eagle",
    "elephant",
    "falcon",
    "finch",
    "flamingo",
    "fox",
    "frog",
    "giraffe",
    "goose",
    "hamster",
    "hare",
    "hedgehog",
    "hippo",
    "hummingbird",
    "jellyfish",
    "kitten",
    "koala",
    "ladybug",
    "lark",
    "lemur",
    "llama",
    "lobster",
    "lynx",
    "manatee",
    "meerkat",
    "moth",
    "narwhal",
    "newt",
    "octopus",
    "otter",
    "owl",
    "panda",
    "parrot",
    "peacock",
    "pelican",
    "penguin",
    "phoenix",
    "piglet",
    "platypus",
    "pony",
    "porcupine",
    "puffin",
    "puppy",
    "quail",
    "quokka",
    "rabbit",
    "raccoon",
    "raven",
    "robin",
    "salamander",
    "seahorse",
    "seal",
    "sloth",
    "snail",
    "sparrow",
    "sphinx",
    "squid",
    "squirrel",
    "starfish",
    "swan",
    "tiger",
    "toucan",
    "turtle",
    "unicorn",
    "walrus",
    "whale",
    "wolf",
    "wombat",
    "wren",
    "yeti",
    "zebra",
    "acorn",
    "anchor",
    "balloon",
    "beacon",
    "biscuit",
    "blanket",
    "bonbon",
    "book",
    "boot",
    "cake",
    "candle",
    "candy",
    "castle",
    "charm",
    "clock",
    "cocoa",
    "cookie",
    "crayon",
    "crown",
    "cupcake",
    "donut",
    "dream",
    "fairy",
    "fiddle",
    "flask",
    "flute",
    "fountain",
    "gadget",
    "gem",
    "gizmo",
    "globe",
    "goblet",
    "hammock",
    "harp",
    "haven",
    "hearth",
    "honey",
    "journal",
    "kazoo",
    "kettle",
    "key",
    "kite",
    "lantern",
    "lemon",
    "lighthouse",
    "locket",
    "lollipop",
    "mango",
    "map",
    "marble",
    "marshmallow",
    "melody",
    "mitten",
    "mochi",
    "muffin",
    "music",
    "nest",
    "noodle",
    "oasis",
    "origami",
    "pancake",
    "parasol",
    "peach",
    "pearl",
    "pebble",
    "pie",
    "pillow",
    "pinwheel",
    "pixel",
    "pizza",
    "plum",
    "popcorn",
    "pretzel",
    "prism",
    "pudding",
    "pumpkin",
    "puzzle",
    "quiche",
    "quill",
    "quilt",
    "riddle",
    "rocket",
    "rose",
    "scone",
    "scroll",
    "shell",
    "sketch",
    "snowglobe",
    "sonnet",
    "sparkle",
    "spindle",
    "sprout",
    "sundae",
    "swing",
    "taco",
    "teacup",
    "teapot",
    "thimble",
    "toast",
    "token",
    "tome",
    "tower",
    "treasure",
    "treehouse",
    "trinket",
    "truffle",
    "tulip",
    "umbrella",
    "waffle",
    "wand",
    "whisper",
    "whistle",
    "widget",
    "wreath",
    "zephyr",
    "abelson",
    "adleman",
    "aho",
    "allen",
    "babbage",
    "bachman",
    "backus",
    "barto",
    "bengio",
    "bentley",
    "blum",
    "boole",
    "brooks",
    "catmull",
    "cerf",
    "cherny",
    "church",
    "clarke",
    "cocke",
    "codd",
    "conway",
    "cook",
    "corbato",
    "cray",
    "curry",
    "dahl",
    "diffie",
    "dijkstra",
    "dongarra",
    "eich",
    "emerson",
    "engelbart",
    "feigenbaum",
    "floyd",
    "gosling",
    "graham",
    "gray",
    "hamming",
    "hanrahan",
    "hartmanis",
    "hejlsberg",
    "hellman",
    "hennessy",
    "hickey",
    "hinton",
    "hoare",
    "hollerith",
    "hopcroft",
    "hopper",
    "iverson",
    "kahan",
    "kahn",
    "karp",
    "kay",
    "kernighan",
    "knuth",
    "kurzweil",
    "lamport",
    "lampson",
    "lecun",
    "lerdorf",
    "liskov",
    "lovelace",
    "matsumoto",
    "mccarthy",
    "metcalfe",
    "micali",
    "milner",
    "minsky",
    "moler",
    "moore",
    "naur",
    "neumann",
    "newell",
    "nygaard",
    "papert",
    "parnas",
    "pascal",
    "patterson",
    "pearl",
    "perlis",
    "pike",
    "pnueli",
    "rabin",
    "reddy",
    "ritchie",
    "rivest",
    "rossum",
    "russell",
    "scott",
    "sedgewick",
    "shamir",
    "shannon",
    "sifakis",
    "simon",
    "stallman",
    "stearns",
    "steele",
    "stonebraker",
    "stroustrup",
    "sutherland",
    "sutton",
    "tarjan",
    "thacker",
    "thompson",
    "torvalds",
    "turing",
    "ullman",
    "valiant",
    "wadler",
    "wall",
    "wigderson",
    "wilkes",
    "wilkinson",
    "wirth",
    "wozniak",
    "yao",
];

/// word slug 生成错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WordSlugError {
    /// 随机源不可用。
    RandomSource {
        /// 底层随机源错误文案。
        reason: String,
    },
    /// 候选词表为空。
    EmptyTable,
}

impl WordSlugError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-word-slug 子范围 0xP0019001–0xP0019002。
    pub fn error_code(&self) -> &'static str {
        match self {
            WordSlugError::RandomSource { .. } => "0xP0019001",
            WordSlugError::EmptyTable => "0xP0019002",
        }
    }
}

impl Display for WordSlugError {
    /// 将错误转换为稳定诊断文案。
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            WordSlugError::RandomSource { reason } => {
                write!(
                    formatter,
                    "[{code}] {}",
                    t_with_params("wordSlug.generationFailed", &[("reason", reason)])
                )
            }
            WordSlugError::EmptyTable => {
                write!(formatter, "[{code}] {}", t("wordSlug.emptyTable"))
            }
        }
    }
}

impl Error for WordSlugError {}

/// 提供 4 字节随机数的抽象。
///
/// TS 每次选词都会调用一次 `randomBytes(4)`；该 trait 让测试可以注入确定性字节序列。
pub trait RandomBytes4 {
    /// 填充一组 4 字节随机数。
    fn fill_bytes4(&mut self) -> Result<[u8; 4], WordSlugError>;
}

/// 操作系统随机源。
#[derive(Debug, Default, Clone, Copy)]
pub struct OsRandomBytes;

impl RandomBytes4 for OsRandomBytes {
    /// 使用 `getrandom` 填充 4 字节随机数。
    fn fill_bytes4(&mut self) -> Result<[u8; 4], WordSlugError> {
        let mut bytes = [0_u8; 4];
        getrandom::fill(&mut bytes).map_err(|error| WordSlugError::RandomSource {
            reason: error.to_string(),
        })?;
        Ok(bytes)
    }
}

/// 按 TS `readUInt32BE(0) % max` 规则把 4 字节转换为索引。
pub fn random_index_from_bytes(bytes: [u8; 4], max: usize) -> Result<usize, WordSlugError> {
    if max == 0 {
        return Err(WordSlugError::EmptyTable);
    }
    Ok(u32::from_be_bytes(bytes) as usize % max)
}

/// 使用指定随机源生成 [0, max) 范围内的索引。
pub fn random_index_with(
    max: usize,
    random: &mut impl RandomBytes4,
) -> Result<usize, WordSlugError> {
    random_index_from_bytes(random.fill_bytes4()?, max)
}

/// 从候选词表中随机取一个元素。
fn pick_random<'a>(
    table: &'a [&'a str],
    random: &mut impl RandomBytes4,
) -> Result<&'a str, WordSlugError> {
    let index = random_index_with(table.len(), random)?;
    Ok(table[index])
}

/// 生成 `adjective-verb-noun` 格式的随机词 slug。
///
/// 该函数对应 TS `generateWordSlug()`。
pub fn generate_word_slug() -> Result<String, WordSlugError> {
    generate_word_slug_with(&mut OsRandomBytes)
}

/// 使用指定随机源生成 `adjective-verb-noun` 格式的随机词 slug。
pub fn generate_word_slug_with(random: &mut impl RandomBytes4) -> Result<String, WordSlugError> {
    let adjective = pick_random(ADJECTIVES, random)?;
    let verb = pick_random(VERBS, random)?;
    let noun = pick_random(NOUNS, random)?;
    Ok(format!("{adjective}-{verb}-{noun}"))
}

/// 生成 `adjective-noun` 格式的短随机词 slug。
///
/// 该函数对应 TS `generateShortWordSlug()`。
pub fn generate_short_word_slug() -> Result<String, WordSlugError> {
    generate_short_word_slug_with(&mut OsRandomBytes)
}

/// 使用指定随机源生成 `adjective-noun` 格式的短随机词 slug。
pub fn generate_short_word_slug_with(
    random: &mut impl RandomBytes4,
) -> Result<String, WordSlugError> {
    let adjective = pick_random(ADJECTIVES, random)?;
    let noun = pick_random(NOUNS, random)?;
    Ok(format!("{adjective}-{noun}"))
}

#[cfg(test)]
mod tests {
    use super::{
        ADJECTIVES, NOUNS, RandomBytes4, VERBS, WordSlugError, generate_short_word_slug_with,
        generate_word_slug_with, random_index_from_bytes,
    };
    use poem_i18n::t;

    /// 确定性随机字节序列。
    struct FixedRandomBytes {
        /// 待返回的字节组。
        bytes: Vec<[u8; 4]>,
        /// 当前读取位置。
        index: usize,
    }

    impl FixedRandomBytes {
        /// 创建确定性随机源。
        fn new(bytes: Vec<[u8; 4]>) -> Self {
            Self { bytes, index: 0 }
        }
    }

    impl RandomBytes4 for FixedRandomBytes {
        /// 按顺序返回预置字节组。
        fn fill_bytes4(&mut self) -> Result<[u8; 4], WordSlugError> {
            let bytes =
                self.bytes
                    .get(self.index)
                    .copied()
                    .ok_or_else(|| WordSlugError::RandomSource {
                        reason: t("wordSlug.insufficientRandomBytes").to_string(),
                    })?;
            self.index += 1;
            Ok(bytes)
        }
    }

    /// 校验词表规模与 TS words.ts 一致。
    #[test]
    fn word_slug_uses_ts_table_sizes() {
        assert_eq!(ADJECTIVES.len(), 219);
        assert_eq!(VERBS.len(), 109);
        assert_eq!(NOUNS.len(), 409);
    }

    /// 校验词表顺序和重复项未被排序或去重。
    #[test]
    fn word_slug_preserves_ts_order_and_duplicates() {
        assert_eq!(ADJECTIVES.first().copied(), Some("abundant"));
        assert_eq!(ADJECTIVES.last().copied(), Some("virtual"));
        assert_eq!(VERBS.first().copied(), Some("baking"));
        assert_eq!(VERBS.last().copied(), Some("zooming"));
        assert_eq!(NOUNS.first().copied(), Some("aurora"));
        assert_eq!(NOUNS.last().copied(), Some("yao"));
        assert_eq!(ADJECTIVES.iter().filter(|word| **word == "cozy").count(), 2);
        assert_eq!(
            ADJECTIVES.iter().filter(|word| **word == "eager").count(),
            2
        );
        assert_eq!(NOUNS.iter().filter(|word| **word == "pebble").count(), 2);
        assert_eq!(NOUNS.iter().filter(|word| **word == "pearl").count(), 2);
    }

    /// 校验索引生成使用 TS 的 big-endian u32 和取模规则。
    #[test]
    fn random_index_matches_ts_big_endian_modulo() {
        assert_eq!(random_index_from_bytes([0, 0, 0, 5], 3).unwrap(), 2);
        assert_eq!(
            random_index_from_bytes([0x12, 0x34, 0x56, 0x78], 109).unwrap(),
            0x12345678_u32 as usize % 109
        );
    }

    /// 校验三段词分别独立消耗 4 字节随机数。
    #[test]
    fn generate_word_slug_picks_three_tables_independently() {
        let mut random = FixedRandomBytes::new(vec![[0, 0, 0, 2], [0, 0, 0, 3], [0, 0, 0, 4]]);
        let slug = generate_word_slug_with(&mut random).unwrap();
        assert_eq!(slug, "bright-bouncing-brook");
        assert_eq!(random.index, 3);
    }

    /// 校验短 slug 使用形容词和名词两段。
    #[test]
    fn generate_short_word_slug_matches_ts_shape() {
        let mut random = FixedRandomBytes::new(vec![[0, 0, 0, 3], [0, 0, 0, 5]]);
        let slug = generate_short_word_slug_with(&mut random).unwrap();
        assert_eq!(slug, "calm-bubble");
        assert_eq!(random.index, 2);
    }
}
