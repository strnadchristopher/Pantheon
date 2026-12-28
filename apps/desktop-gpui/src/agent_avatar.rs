//! An agent's look, worked out from its name alone: a colour and a tiny creature in that colour.
//! Nothing is stored. The same name gives the same look on every machine and every run, so the
//! hash, the tables and their order are a contract: changing any of them changes agents people
//! already know (`names_keep_their_look` pins it).

/// Cells along each side of a creature.
pub const GRID: usize = 16;

/// One creature's cells, `0xRRGGBB` or clear, row by row.
pub type Pixels = [[Option<u32>; GRID]; GRID];

const HUES: usize = 16;
/// How far round the hue wheel a creature's second colour sits from its first.
const ACCENTS: [usize; 4] = [4, 7, 9, 12];
const EYES: usize = 4;

/// Every distinct avatar a name can get.
pub const COMBINATIONS: usize = CREATURES.len() * HUES * ACCENTS.len() * EYES;

// Sixteen even steps round the OKLCH wheel, each table at one lightness.
const BODY: [u32; HUES] = [
    0xea6173, 0xea6840, 0xd97a05, 0xbe8c0a, 0xa39901, 0x78a710, 0x29b159, 0x09ae8d, 0x03abab,
    0x00a6c6, 0x089fe8, 0x5a91fc, 0x8d82f8, 0xb274e5, 0xcd69c6, 0xe1629f,
];
const ACCENT: [u32; HUES] = [
    0xffb8bc, 0xffbba7, 0xffbe8a, 0xf7c562, 0xdad267, 0xb6de7f, 0x8ce6a0, 0x62e9c5, 0x45e8e8,
    0x6ae0ff, 0x9cd6fe, 0xb5cefe, 0xc8c7fe, 0xdfbdff, 0xfeaef6, 0xffb5d4,
];
/// Name text on light surfaces; also a creature's shaded cells.
const INK_LIGHT: [u32; HUES] = [
    0xaf2843, 0xac3402, 0x925003, 0x805d03, 0x6d6600, 0x4e7004, 0x057836, 0x02755d, 0x067272,
    0x076f84, 0x026a9d, 0x2a5cc2, 0x5d4dbe, 0x7e40ac, 0x953490, 0xa62b6c,
];
/// Name text on dark surfaces.
const INK_DARK: [u32; HUES] = [
    0xfe9fa6, 0xfea387, 0xf6ab6b, 0xe4b65c, 0xc9c261, 0xa8cc76, 0x83d494, 0x5dd7b6, 0x44d6d6,
    0x4fd0f0, 0x76c7ff, 0x9bbeff, 0xb6b4fe, 0xd3a9fa, 0xe9a1e3, 0xf99dc5,
];
const PUPIL: u32 = 0x1b1722;
const WHITE: u32 = 0xfdfaf3;

/// The left half of each creature; the right half mirrors it. `b` body, `d` shade, `l` pale body,
/// `a` second colour, `w` white, `E`/`F` the top and bottom of an eye.
const CREATURES: [(&str, [&str; GRID]); 12] = [
    (
        "wizard",
        [
            ".......b", "......bb", "......bb", ".....bbb", ".....bba", "....bbaa", "....bbba",
            "...bbbbb", "..aaaaaa", "bbbbbbbb", "..llElll", "..wlFlll", "..wwwwll", "..wwwwww",
            "...wwwww", ".....www",
        ],
    ),
    (
        "dragon",
        [
            ".a......", ".aa....a", "..aa..aa", "..abbbbb", "..bbbbbb", "d.bbbbbb", "ddbbEbbb",
            ".dbbFbbb", "..bbbbbb", "..bbllll", "...bllll", "...bldll", "...bllll", "...wdddd",
            "....llll", "........",
        ],
    ),
    (
        "cthulhu",
        [
            "........", "....bbbb", "...bbbbb", "..bblbbb", "..blbbbb", "abbbbbbb", "abbbEbbb",
            "aabbFbbb", ".abbbbbb", "..dbbbbb", "..bdbbdb", "..bdbbdb", ".bb.bb.b", ".b..b..b",
            ".bb.bb.b", "..b..b.b",
        ],
    ),
    (
        "ghost",
        [
            "........", ".....bbb", "...bbbbb", "..bbbbbb", "..blbbbb", "..bbbbbb", ".bbbEbbb",
            ".bbbFbbb", ".bbbbbbb", ".baabbbb", ".bbbbbbd", ".bbbbbbd", ".bbbbbbb", ".bbbbbbb",
            ".bb.bbb.", ".b...b..",
        ],
    ),
    (
        "slime",
        [
            "........", ".......a", "....a.aa", "....aaaa", "....aaaa", "....bbbb", "...bbbbb",
            "..bblbbb", "..blbbbb", ".bbbEbbb", ".bbbFbbb", "bbbbbbbd", "bbbbbbbb", "bbbbbbbb",
            "dbbbbbbb", ".ddddddd",
        ],
    ),
    (
        "robot",
        [
            ".......a", ".......a", ".......d", "..bbbbbb", ".bbbbbbb", ".bllllll", "abllElll",
            "abllFlll", ".bllllll", ".bbbbbbb", "..bbbbbb", ".....ddd", "..bbbbbb", ".bbbbbaa",
            ".b.bbbbb", "...dd...",
        ],
    ),
    (
        "mushroom",
        [
            "........", "....bbbb", "..bbbbaa", ".bbbbbaa", ".baabbbb", "bbaabbbb", "bbbbbbaa",
            "bbbbbbaa", "dddddddd", "...lllll", "...lElll", "...lFlll", "...lllll", "...lllld",
            "...lllll", "....llll",
        ],
    ),
    (
        "cat",
        [
            "........", ".b......", ".bb.....", ".bab....", ".baabbbb", ".bbbbbdb", ".bbbbbdb",
            ".bbbEbbb", ".bbbFbbb", "dbbbbbbb", ".bbbblld", "dbbbllll", "..bbblll", "...bbbbb",
            "...aaaaa", ".......l",
        ],
    ),
    (
        "frog",
        [
            "........", "........", "..bbb...", ".bwwwb..", ".bwEwb..", ".bwFwbbb", ".bbbbbbb",
            "bbbbbbbb", "bbbbbbbd", "baabbbbb", "bdbbbbbb", "bbdddddd", ".bllllll", ".bllllll",
            "..bbllll", ".bbb....",
        ],
    ),
    (
        "owl",
        [
            "........", ".bb.....", ".bbb....", ".bbbbbbb", ".bbllbbb", ".bllllbb", ".bllEllb",
            ".bllFlla", ".bbllbaa", ".bbbbbba", "dbbbllll", "dbbbldll", "dbbblldl", ".dbbllll",
            "..dbbbbb", "....aa..",
        ],
    ),
    (
        "bunny",
        [
            "..bb....", ".bbab...", ".bbab...", ".bbab...", ".bbab...", "..bbb...", "..bbbbbb",
            ".bbbbbbb", ".bbbEbbb", ".bbbFbbb", ".bbbbbbb", ".baabbld", ".bbbblll", "..bbbblw",
            "...bbbbw", "....bbbb",
        ],
    ),
    (
        "imp",
        [
            "a.......", "aa......", "aaa.....", ".aabbbbb", ".abbbbbb", "..bbbbbb", "b.bbbbbb",
            "bbbbEbbb", ".bbbFbbb", "..bbbbbb", "..bdbbbb", "..bdwddd", "...bdddd", "....bbbb",
            "......bb", ".......a",
        ],
    ),
];

/// What a name picks from each table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    creature: usize,
    hue: usize,
    accent: usize,
    eyes: usize,
}

impl Look {
    /// Case and surrounding space do not make a different agent.
    pub fn of(name: &str) -> Self {
        // FNV-1a, then a finalizer: short names alone leave its high bits nearly equal.
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in name.trim().to_lowercase().bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        hash = (hash ^ (hash >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
        hash = (hash ^ (hash >> 33)).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        hash ^= hash >> 33;
        let mut pick = |count: usize| {
            let at = (hash % count as u64) as usize;
            hash /= count as u64;
            at
        };
        Self {
            creature: pick(CREATURES.len()),
            hue: pick(HUES),
            accent: pick(ACCENTS.len()),
            eyes: pick(EYES),
        }
    }

    pub fn creature(self) -> &'static str {
        CREATURES[self.creature].0
    }

    /// The colour the agent's name is written in, readable on that kind of surface.
    pub fn ink(self, dark: bool) -> u32 {
        let inks = if dark { INK_DARK } else { INK_LIGHT };
        inks[self.hue]
    }

    pub fn pixels(self) -> Pixels {
        let body = BODY[self.hue];
        let shade = INK_LIGHT[self.hue];
        let accent = ACCENT[(self.hue + ACCENTS[self.accent]) % HUES];
        let rows = CREATURES[self.creature].1;
        let mut out = [[None; GRID]; GRID];
        for (cells, half) in out.iter_mut().zip(rows) {
            for (x, cell) in cells.iter_mut().enumerate() {
                let right = x >= GRID / 2;
                let from = if right { GRID - 1 - x } else { x };
                *cell = match half.as_bytes()[from] {
                    b'b' => Some(body),
                    b'd' => Some(shade),
                    b'l' => Some(pale(body)),
                    b'a' => Some(accent),
                    b'w' => Some(WHITE),
                    // Open, bright, half closed, and a wink.
                    b'E' => Some(match (self.eyes, right) {
                        (0, _) | (3, false) => PUPIL,
                        (1, _) => WHITE,
                        _ => shade,
                    }),
                    b'F' => Some(PUPIL),
                    _ => None,
                };
            }
        }
        out
    }
}

/// `color` most of the way to warm white.
fn pale(color: u32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |out, shift| {
        let from = (color >> shift) & 0xff;
        let to = (WHITE >> shift) & 0xff;
        (out << 8) | ((from * 3 + to * 7) / 10)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn luminance(color: u32) -> f32 {
        let [r, g, b] = [16, 8, 0].map(|shift| {
            let c = ((color >> shift) & 0xff) as f32 / 255.;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn contrast(a: u32, b: u32) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// The contract: these agents look like this everywhere, for good. A failure here means
    /// everyone's agents just changed face; fix the change, not the table.
    #[test]
    fn names_keep_their_look() {
        for (name, creature, hue, accent, eyes) in [
            ("Gwen", "bunny", 9, 0, 3),
            ("Humphrey", "mushroom", 4, 0, 3),
            ("Jacqueline", "slime", 15, 2, 1),
            ("Edmund", "imp", 12, 2, 1),
            ("Stephen", "robot", 12, 2, 3),
            ("Charlotte", "dragon", 4, 3, 1),
            ("Flora", "wizard", 8, 1, 1),
        ] {
            let look = Look::of(name);
            assert_eq!(
                (look.creature(), look.hue, look.accent, look.eyes),
                (creature, hue, accent, eyes),
                "{name}"
            );
        }
        assert_eq!(Look::of("Gwen").ink(false), 0x076f84);
        assert_eq!(Look::of("Gwen").ink(true), 0x4fd0f0);
    }

    #[test]
    fn case_and_space_are_the_same_agent() {
        assert_eq!(Look::of(" gwen "), Look::of("Gwen"));
        assert_ne!(Look::of("Gwen"), Look::of("Humphrey"));
    }

    #[test]
    fn every_combination_is_a_different_picture() {
        let mut seen = HashSet::new();
        for creature in 0..CREATURES.len() {
            for hue in 0..HUES {
                for accent in 0..ACCENTS.len() {
                    for eyes in 0..EYES {
                        let look = Look {
                            creature,
                            hue,
                            accent,
                            eyes,
                        };
                        assert!(seen.insert(look.pixels()), "{look:?}");
                    }
                }
            }
        }
        assert_eq!(seen.len(), COMBINATIONS);
        assert_eq!(COMBINATIONS, 3072);
    }

    #[test]
    fn creatures_are_whole() {
        for (name, rows) in CREATURES {
            assert!(rows.iter().all(|row| row.len() == GRID / 2), "{name}");
            let cells = rows.concat();
            assert!(cells.bytes().all(|c| b".bdlawEF".contains(&c)), "{name}");
            for eye in ["E", "F"] {
                assert_eq!(cells.matches(eye).count(), 1, "{name}");
            }
            // Without the second colour, two palettes would draw one picture.
            assert!(cells.contains('a'), "{name}");
        }
    }

    #[test]
    fn names_read_on_light_and_dark() {
        for hue in 0..HUES {
            assert!(contrast(INK_LIGHT[hue], 0xf8f8f8) >= 4.5, "light {hue}");
            assert!(contrast(INK_DARK[hue], 0x1a1a1a) >= 4.5, "dark {hue}");
        }
    }
}
