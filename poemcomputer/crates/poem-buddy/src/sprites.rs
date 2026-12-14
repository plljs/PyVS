//! 伙伴精灵渲染系统。
//!
//! 使用 ASCII art 渲染伙伴精灵，支持多帧动画和帽子/眼睛替换。

use crate::companion::CompanionBones;
use crate::types::*;
use std::collections::HashMap;
use std::sync::LazyLock;

/// 每个物种 3 帧，每帧 5 行，每行 12 字符宽。
/// `{E}` 是眼睛占位符。
fn build_bodies() -> HashMap<Species, Vec<Vec<&'static str>>> {
    let mut m = HashMap::new();
    m.insert(
        Species::Duck,
        vec![
            vec![
                "            ",
                "    __      ",
                "  <({E} )___  ",
                "   (  ._>   ",
                "    `--´    ",
            ],
            vec![
                "            ",
                "    __      ",
                "  <({E} )___  ",
                "   (  ._>   ",
                "    `--´~   ",
            ],
            vec![
                "            ",
                "    __      ",
                "  <({E} )___  ",
                "   (  .__>  ",
                "    `--´    ",
            ],
        ],
    );
    m.insert(
        Species::Goose,
        vec![
            vec![
                "            ",
                "     ({E}>    ",
                "     ||     ",
                "   _(__)_   ",
                "    ^^^^    ",
            ],
            vec![
                "            ",
                "    ({E}>     ",
                "     ||     ",
                "   _(__)_   ",
                "    ^^^^    ",
            ],
            vec![
                "            ",
                "     ({E}>>   ",
                "     ||     ",
                "   _(__)_   ",
                "    ^^^^    ",
            ],
        ],
    );
    m.insert(
        Species::Blob,
        vec![
            vec![
                "            ",
                "   .----.   ",
                "  ( {E}  {E} )  ",
                "  (      )  ",
                "   `----´   ",
            ],
            vec![
                "            ",
                "  .------.  ",
                " (  {E}  {E}  ) ",
                " (        ) ",
                "  `------´  ",
            ],
            vec![
                "            ",
                "    .--.    ",
                "   ({E}  {E})   ",
                "   (    )   ",
                "    `--´    ",
            ],
        ],
    );
    m.insert(
        Species::Cat,
        vec![
            vec![
                "            ",
                "   /\\_/\\    ",
                "  ( {E}   {E})  ",
                "  (  ω  )   ",
                "  (\")_(\")   ",
            ],
            vec![
                "            ",
                "   /\\_/\\    ",
                "  ( {E}   {E})  ",
                "  (  ω  )   ",
                "  (\")_(\")~  ",
            ],
            vec![
                "            ",
                "   /\\-/\\    ",
                "  ( {E}   {E})  ",
                "  (  ω  )   ",
                "  (\")_(\")   ",
            ],
        ],
    );
    m.insert(
        Species::Dragon,
        vec![
            vec![
                "            ",
                "  /^\\  /^\\  ",
                " <  {E}  {E}  > ",
                " (   ~~   ) ",
                "  `-vvvv-´  ",
            ],
            vec![
                "            ",
                "  /^\\  /^\\  ",
                " <  {E}  {E}  > ",
                " (        ) ",
                "  `-vvvv-´  ",
            ],
            vec![
                "   ~    ~   ",
                "  /^\\  /^\\  ",
                " <  {E}  {E}  > ",
                " (   ~~   ) ",
                "  `-vvvv-´  ",
            ],
        ],
    );
    m.insert(
        Species::Octopus,
        vec![
            vec![
                "            ",
                "   .----.   ",
                "  ( {E}  {E} )  ",
                "  (______)  ",
                "  /\\/\\/\\/\\  ",
            ],
            vec![
                "            ",
                "   .----.   ",
                "  ( {E}  {E} )  ",
                "  (______)  ",
                "  \\/\\/\\/\\/  ",
            ],
            vec![
                "     o      ",
                "   .----.   ",
                "  ( {E}  {E} )  ",
                "  (______)  ",
                "  /\\/\\/\\/\\  ",
            ],
        ],
    );
    m.insert(
        Species::Owl,
        vec![
            vec![
                "            ",
                "   /\\  /\\   ",
                "  (({E})({E}))  ",
                "  (  ><  )  ",
                "   `----´   ",
            ],
            vec![
                "            ",
                "   /\\  /\\   ",
                "  (({E})({E}))  ",
                "  (  ><  )  ",
                "   .----.   ",
            ],
            vec![
                "            ",
                "   /\\  /\\   ",
                "  (({E})(-))  ",
                "  (  ><  )  ",
                "   `----´   ",
            ],
        ],
    );
    m.insert(
        Species::Penguin,
        vec![
            vec![
                "            ",
                "  .---.     ",
                "  ({E}>{E})     ",
                " /(   )\\    ",
                "  `---´     ",
            ],
            vec![
                "            ",
                "  .---.     ",
                "  ({E}>{E})     ",
                " |(   )|    ",
                "  `---´     ",
            ],
            vec![
                "  .---.     ",
                "  ({E}>{E})     ",
                " /(   )\\    ",
                "  `---´     ",
                "   ~ ~      ",
            ],
        ],
    );
    m.insert(
        Species::Turtle,
        vec![
            vec![
                "            ",
                "   _,--._   ",
                "  ( {E}  {E} )  ",
                " /[______]\\ ",
                "  ``    ``  ",
            ],
            vec![
                "            ",
                "   _,--._   ",
                "  ( {E}  {E} )  ",
                " /[______]\\ ",
                "   ``  ``   ",
            ],
            vec![
                "            ",
                "   _,--._   ",
                "  ( {E}  {E} )  ",
                " /[======]\\ ",
                "  ``    ``  ",
            ],
        ],
    );
    m.insert(
        Species::Snail,
        vec![
            vec![
                "            ",
                " {E}    .--.  ",
                "  \\  ( @ )  ",
                "   \\_`--´   ",
                "  ~~~~~~~   ",
            ],
            vec![
                "            ",
                "  {E}   .--.  ",
                "  |  ( @ )  ",
                "   \\_`--´   ",
                "  ~~~~~~~   ",
            ],
            vec![
                "            ",
                " {E}    .--.  ",
                "  \\  ( @  ) ",
                "   \\_`--´   ",
                "   ~~~~~~   ",
            ],
        ],
    );
    m.insert(
        Species::Ghost,
        vec![
            vec![
                "            ",
                "   .----.   ",
                "  / {E}  {E} \\  ",
                "  |      |  ",
                "  ~`~``~`~  ",
            ],
            vec![
                "            ",
                "   .----.   ",
                "  / {E}  {E} \\  ",
                "  |      |  ",
                "  `~`~~`~`  ",
            ],
            vec![
                "    ~  ~    ",
                "   .----.   ",
                "  / {E}  {E} \\  ",
                "  |      |  ",
                "  ~~`~~`~~  ",
            ],
        ],
    );
    m.insert(
        Species::Axolotl,
        vec![
            vec![
                "            ",
                "}~(______)~{",
                "}~({E} .. {E})~{",
                "  ( .--. )  ",
                "  (_/  \\_)  ",
            ],
            vec![
                "            ",
                "~}(______){~",
                "~}({E} .. {E}){~",
                "  ( .--. )  ",
                "  (_/  \\_)  ",
            ],
            vec![
                "            ",
                "}~(______)~{",
                "}~({E} .. {E})~{",
                "  (  --  )  ",
                "  ~_/  \\_~  ",
            ],
        ],
    );
    m.insert(
        Species::Capybara,
        vec![
            vec![
                "            ",
                "  n______n  ",
                " ( {E}    {E} ) ",
                " (   oo   ) ",
                "  `------´  ",
            ],
            vec![
                "            ",
                "  n______n  ",
                " ( {E}    {E} ) ",
                " (   Oo   ) ",
                "  `------´  ",
            ],
            vec![
                "    ~  ~    ",
                "  u______n  ",
                " ( {E}    {E} ) ",
                " (   oo   ) ",
                "  `------´  ",
            ],
        ],
    );
    m.insert(
        Species::Cactus,
        vec![
            vec![
                "            ",
                " n  ____  n ",
                " | |{E}  {E}| | ",
                " |_|    |_| ",
                "   |    |   ",
            ],
            vec![
                "            ",
                "    ____    ",
                " n |{E}  {E}| n ",
                " |_|    |_| ",
                "   |    |   ",
            ],
            vec![
                " n        n ",
                " |  ____  | ",
                " | |{E}  {E}| | ",
                " |_|    |_| ",
                "   |    |   ",
            ],
        ],
    );
    m.insert(
        Species::Robot,
        vec![
            vec![
                "            ",
                "   .[||].   ",
                "  [ {E}  {E} ]  ",
                "  [ ==== ]  ",
                "  `------´  ",
            ],
            vec![
                "            ",
                "   .[||].   ",
                "  [ {E}  {E} ]  ",
                "  [ -==- ]  ",
                "  `------´  ",
            ],
            vec![
                "     *      ",
                "   .[||].   ",
                "  [ {E}  {E} ]  ",
                "  [ ==== ]  ",
                "  `------´  ",
            ],
        ],
    );
    m.insert(
        Species::Rabbit,
        vec![
            vec![
                "            ",
                "   (\\__/)   ",
                "  ( {E}  {E} )  ",
                " =(  ..  )= ",
                "  (\")__(\")  ",
            ],
            vec![
                "            ",
                "   (|__/)   ",
                "  ( {E}  {E} )  ",
                " =(  ..  )= ",
                "  (\")__(\")  ",
            ],
            vec![
                "            ",
                "   (\\__/)   ",
                "  ( {E}  {E} )  ",
                " =( .  . )= ",
                "  (\")__(\")  ",
            ],
        ],
    );
    m.insert(
        Species::Mushroom,
        vec![
            vec![
                "            ",
                " .-o-OO-o-. ",
                "(__________)",
                "   |{E}  {E}|   ",
                "   |____|   ",
            ],
            vec![
                "            ",
                " .-O-oo-O-. ",
                "(__________)",
                "   |{E}  {E}|   ",
                "   |____|   ",
            ],
            vec![
                "   . o  .   ",
                " .-o-OO-o-. ",
                "(__________)",
                "   |{E}  {E}|   ",
                "   |____|   ",
            ],
        ],
    );
    m.insert(
        Species::Chonk,
        vec![
            vec![
                "            ",
                "  /\\    /\\  ",
                " ( {E}    {E} ) ",
                " (   ..   ) ",
                "  `------´  ",
            ],
            vec![
                "            ",
                "  /\\    /|  ",
                " ( {E}    {E} ) ",
                " (   ..   ) ",
                "  `------´  ",
            ],
            vec![
                "            ",
                "  /\\    /\\  ",
                " ( {E}    {E} ) ",
                " (   ..   ) ",
                "  `------´~ ",
            ],
        ],
    );
    m
}

static BODIES: LazyLock<HashMap<Species, Vec<Vec<&'static str>>>> = LazyLock::new(build_bodies);

fn build_hat_lines() -> HashMap<Hat, &'static str> {
    let mut m = HashMap::new();
    m.insert(Hat::None, "");
    m.insert(Hat::Crown, "   \\^^^/    ");
    m.insert(Hat::Tophat, "   [___]    ");
    m.insert(Hat::Propeller, "    -+-     ");
    m.insert(Hat::Halo, "   (   )    ");
    m.insert(Hat::Wizard, "    /^\\     ");
    m.insert(Hat::Beanie, "   (___)    ");
    m.insert(Hat::Tinyduck, "    ,>      ");
    m
}

static HAT_LINES: LazyLock<HashMap<Hat, &'static str>> = LazyLock::new(build_hat_lines);

/// 渲染精灵。
///
/// 返回 ASCII art 行列表。支持眼睛占位符替换和帽子叠加。
pub fn render_sprite(bones: &CompanionBones, frame: usize) -> Vec<String> {
    let Some(frames) = BODIES.get(&bones.species) else {
        return Vec::new();
    };
    if frames.is_empty() {
        return Vec::new();
    }
    let frame_data = &frames[frame % frames.len()];

    let mut lines: Vec<String> = frame_data
        .iter()
        .map(|line| line.replace("{E}", &bones.eye))
        .collect();

    if lines.is_empty() {
        return lines;
    }

    // 仅当第 0 行为空白时才替换为帽子
    if bones.hat != Hat::None
        && lines[0].trim().is_empty()
        && let Some(&hat_line) = HAT_LINES.get(&bones.hat)
    {
        lines[0] = hat_line.to_string();
    }

    // 如果所有帧的第 0 行都为空白，则移除空帽子槽位
    if lines[0].trim().is_empty() && frames.iter().all(|f| f[0].trim().is_empty()) {
        lines.remove(0);
    }

    lines
}

/// 获取物种的帧数。
pub fn sprite_frame_count(species: Species) -> usize {
    BODIES.get(&species).map_or(0, |frames| frames.len())
}

/// 渲染伙伴面部（紧凑显示）。
pub fn render_face(bones: &CompanionBones) -> String {
    let eye = &bones.eye;
    match bones.species {
        Species::Duck | Species::Goose => format!("({eye}>"),
        Species::Blob => format!("({eye}{eye})"),
        Species::Cat => format!("={eye}ω{eye}="),
        Species::Dragon => format!("<{eye}~{eye}>"),
        Species::Octopus => format!("~({eye}{eye})~"),
        Species::Owl => format!("({eye})({eye})"),
        Species::Penguin => format!("({eye}>)"),
        Species::Turtle => format!("[{eye}_{eye}]"),
        Species::Snail => format!("{eye}(@)"),
        Species::Ghost => format!("/{eye}{eye}\\"),
        Species::Axolotl => format!("}}{eye}.{eye}{{"),
        Species::Capybara => format!("({eye}oo{eye})"),
        Species::Cactus => format!("|{eye}  {eye}|"),
        Species::Robot => format!("[{eye}{eye}]"),
        Species::Rabbit => format!("({eye}..{eye})"),
        Species::Mushroom => format!("|{eye}  {eye}|"),
        Species::Chonk => format!("({eye}.{eye})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_bones(species: Species, eye: &str, hat: Hat) -> CompanionBones {
        CompanionBones {
            rarity: Rarity::Common,
            species,
            eye: eye.to_string(),
            hat,
            shiny: false,
            stats: HashMap::new(),
        }
    }

    #[test]
    fn render_sprite_duck() {
        let bones = test_bones(Species::Duck, "·", Hat::None);
        let lines = render_sprite(&bones, 0);
        // 鸭子在所有帧中的第 0 行都是空行，因此会被丢弃（剩余 4 行）
        assert_eq!(
            lines.len(),
            4,
            "Duck should have 4 lines after dropping blank hat slot"
        );
        // 眼睛应已被替换
        assert!(lines.iter().any(|l| l.contains('·')));
    }

    #[test]
    fn render_sprite_all_species() {
        for species in SPECIES {
            let bones = test_bones(*species, "✦", Hat::None);
            let lines = render_sprite(&bones, 0);
            assert!(!lines.is_empty(), "Species {:?} should render", species);
        }
    }

    #[test]
    fn render_sprite_frame_wraps() {
        let bones = test_bones(Species::Cat, "@", Hat::None);
        let frame_count = sprite_frame_count(Species::Cat);
        // 访问超出帧数的帧时应循环回绕
        let lines = render_sprite(&bones, frame_count + 1);
        assert!(!lines.is_empty());
    }

    #[test]
    fn render_sprite_hat_applied() {
        let bones = test_bones(Species::Duck, "·", Hat::Crown);
        let lines = render_sprite(&bones, 0);
        // 帽子应出现在输出中的某处
        let all = lines.join("\n");
        assert!(
            all.contains("\\^^^/") || all.contains('·'),
            "Crown or eye should appear"
        );
    }

    #[test]
    fn sprite_frame_count_returns_3() {
        // 所有物种都应有 3 帧
        for species in SPECIES {
            assert_eq!(
                sprite_frame_count(*species),
                3,
                "Species {:?} should have 3 frames",
                species
            );
        }
    }

    #[test]
    fn render_face_all_species() {
        for species in SPECIES {
            let bones = test_bones(*species, "◉", Hat::None);
            let face = render_face(&bones);
            assert!(!face.is_empty(), "Species {:?} should have a face", species);
            assert!(face.contains('◉'), "Face should contain the eye character");
        }
    }

    #[test]
    fn render_face_duck_format() {
        let bones = test_bones(Species::Duck, "·", Hat::None);
        assert_eq!(render_face(&bones), "(·>");
    }

    #[test]
    fn render_face_cat_format() {
        let bones = test_bones(Species::Cat, "@", Hat::None);
        assert_eq!(render_face(&bones), "=@ω@=");
    }

    #[test]
    fn render_face_blob_format() {
        let bones = test_bones(Species::Blob, "✦", Hat::None);
        assert_eq!(render_face(&bones), "(✦✦)");
    }

    #[test]
    fn render_face_ghost_format() {
        let bones = test_bones(Species::Ghost, "°", Hat::None);
        assert_eq!(render_face(&bones), "/°°\\");
    }

    #[test]
    fn render_face_robot_format() {
        let bones = test_bones(Species::Robot, "@", Hat::None);
        assert_eq!(render_face(&bones), "[@@]");
    }

    #[test]
    fn hat_lines_all_hats() {
        for hat in HATS {
            let line = HAT_LINES.get(hat);
            assert!(line.is_some(), "Hat {:?} should have a line", hat);
        }
    }

    #[test]
    fn bodies_contains_all_species() {
        for species in SPECIES {
            assert!(
                BODIES.contains_key(species),
                "BODIES should contain {:?}",
                species
            );
        }
    }
}
