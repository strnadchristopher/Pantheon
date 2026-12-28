//! An agent's look, worked out from its name alone: a colour and a tiny horror in that colour.
//! Nothing is stored until someone picks another (`avatar_choice`). The same name gives the same look
//! on every machine and every run, so the hash, the tables and their order are a contract: changing
//! any of them changes agents people already know (`names_keep_their_look` pins it).

/// Cells along each side of a creature.
pub const GRID: usize = 16;

/// One creature's cells, `0xRRGGBB` or clear, row by row.
pub type Pixels = [[Option<u32>; GRID]; GRID];

pub const HUES: usize = 16;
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
/// Name text on light surfaces; also what a creature's flesh is mixed from.
const INK_LIGHT: [u32; HUES] = [
    0xaf2843, 0xac3402, 0x925003, 0x805d03, 0x6d6600, 0x4e7004, 0x057836, 0x02755d, 0x067272,
    0x076f84, 0x026a9d, 0x2a5cc2, 0x5d4dbe, 0x7e40ac, 0x953490, 0xa62b6c,
];
/// Name text on dark surfaces.
const INK_DARK: [u32; HUES] = [
    0xfe9fa6, 0xfea387, 0xf6ab6b, 0xe4b65c, 0xc9c261, 0xa8cc76, 0x83d494, 0x5dd7b6, 0x44d6d6,
    0x4fd0f0, 0x76c7ff, 0x9bbeff, 0xb6b4fe, 0xd3a9fa, 0xe9a1e3, 0xf99dc5,
];
const VOID: u32 = 0x120d18;
const BONE: u32 = 0xe9e2c8;
/// What drains the candy out of the hues: silt for flesh, mould where light catches it.
const SILT: u32 = 0x55524c;
const MOULD: u32 = 0x8a8674;

/// Each creature, out of the Cthulhu Mythos. A row of eight cells is the left half and the right
/// mirrors it; a row of sixteen is drawn as it stands. `b` flesh, `d` shade, `l` lit flesh, `a`
/// second colour, `w` bone, `k` the dark inside, `E`/`F` the top and bottom of an eye.
const CREATURES: [(&str, [&str; GRID]); 12] = [
    (
        "king-in-rags",
        [
            "...a...a", "...aa.aa", "...aaaaa", "..dbbbbb", ".dbbdddd", ".dbdkkkk", ".dbkkkkk",
            ".bbkEEkk", ".bbkkFFk", ".bbkkkkk", ".dbbkkkk", "dbbbdkkk", "dbbdbbda", "dblbdbbb",
            "db.bb.db", "b...b..b",
        ],
    ),
    (
        "black-goat",
        [
            ".ww.....", "ww.....d", "w...dbbb", "ww.dbbbb", ".wwdbbdE", "..wdbbdF", "bbddbbbb",
            ".bdEEdbb", "..dFFdbb", "..dbbdbb", "...dbbbl", "...adbkk", "..a.dbwk", "..aa.dkk",
            "...a.adb", "....a..a",
        ],
    ),
    (
        "shoggoth",
        [
            "................",
            "......bbb.......",
            "....bblbbbb.....",
            "...blbbbbEEb.b..",
            "..bbEEbbbFFbbbb.",
            "..bbFFbbbbbbbEb.",
            ".bbbbbbbEbbbbFbb",
            ".blbbbbbFbbdbbbb",
            "bbbkkkkkkkkkbbbb",
            "bEbkwkwkwkwkbblb",
            "bFbbkkkkkkkkbEbb",
            "bbbbbwkwkwkbbFbd",
            "dbbbbbkkkbbbbbbd",
            "dbab.bbbb.bbabbd",
            "ddb..dbb...bb.dd",
            ".d....d.....d...",
        ],
    ),
    (
        "watcher",
        [
            "b...b...", "bb..bb.b", ".bb..b.b", "..bddbbb", "b..dbbbb", "bbdbbwww", ".dbbwwaa",
            ".dbwwaEE", ".dbwwaFF", ".dbbwwaa", "bbdbbwww", "b..dbbbb", "..bbddbb", ".bb.b.bd",
            "bb..bb.b", "b....b..",
        ],
    ),
    (
        "yog-sothoth",
        [
            "....dd.....ddd..",
            "...daad...daaad.",
            "...daadddddaEad.",
            "....ddbbbbdaFad.",
            "..dddblbbbbdddd.",
            ".dblbdwwwwbbd...",
            "dblbddwaawwbbd..",
            "dbEbdwaEEawbbd..",
            "dbFbdwaFFawbdddd",
            "dbbbdwwaawwdblbd",
            ".dddbbwwwwbdbEbd",
            "..dbbbbbbbbdbFbd",
            "..ddbbbbbbddbbbd",
            ".daaddbbdd.dddd.",
            ".daEad.d........",
            "..ddd...........",
        ],
    ),
    (
        "elder-thing",
        [
            "......dE", "d.....bF", "E.d..dbb", "Fbd.dbbb", ".bbabbkk", "..dbbkkw", "...dbbkk",
            "....dddd", "dd..dbab", "dbddbbab", ".dbdbbab", "b.ddbbab", "bb..dbab", ".bbddbdd",
            "b.bbbdbb", "bbb.b.b.",
        ],
    ),
    (
        "mi-go",
        [
            ".a...a..", "..a..a.a", "a..a.aba", ".aabbbbb", "..bblbdb", ".bbdbbdb", ".bEdbdbb",
            ".bFdbblb", "..bbdbbd", "b..dbbbd", "bb..dbdk", ".bb.ddkk", "..bdd.dk", "b.bb...d",
            "bbb.....", ".b......",
        ],
    ),
    (
        "hound",
        [
            "b.......", "da......", ".da....d", ".dab..db", "..dbbddb", "..dbbbbd", ".ddddbbb",
            ".dEEEdbb", "..dkFFdb", "...ddbbl", "....dbbd", "...dbbkk", "...wkwkk", "..adkkkk",
            "...awkwk", "...aadbb",
        ],
    ),
    (
        "deep-one",
        [
            ".......a", "......ad", "....adbb", "...dbbbb", "..dbbbbb", ".dddbbbb", "adbEddbb",
            "addFdbbl", "aadbbbbl", ".adbbbbb", "aabdkkkk", "addkwkwk", "aadkkkkk", ".ddkwkkw",
            "..dbdddd", "...dbbbb",
        ],
    ),
    (
        "maw-wyrm",
        [
            "....dbbb", "..dbbbbb", ".dbEbblb", ".bbFbbbb", "dbbbwkwk", "dbbwkkkk", "dbbkkwkw",
            "dbwkkkaa", "dbbkkwka", "dbbwkkkk", ".bbbwkwk", ".dbbbbbb", "..dbbbdb", "a..dbdbb",
            "aa.adbba", ".aaa.daa",
        ],
    ),
    (
        "cthulhu",
        [
            "....dbbb", "..dbbbll", ".dbbblbb", ".dbbbbbd", "adbddbbb", "adbEEddb", "aadbFFdb",
            "aaddbbdd", "a.bdbbdb", "a.bddbdb", ".bbd.bdb", ".bd.bbdb", "bb..bd.b", "bd..b..b",
            ".b..bb.d", "....b..b",
        ],
    ),
    (
        "haunter",
        [
            "d.......", "dd.....b", "dbd...bb", "dbbd.dbb", "dbbbddbb", "dbabdbbE", "dbabdEbF",
            "dbabbFbb", "db.bdbbb", "d..ddbkk", "d...dbkw", "....ddbk", ".....dbb", ".....bdb",
            "....bb.d", "....b...",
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

    /// The look with these places in each table, or `None` outside them.
    pub fn from_parts([creature, hue, accent, eyes]: [usize; 4]) -> Option<Self> {
        (creature < CREATURES.len() && hue < HUES && accent < ACCENTS.len() && eyes < EYES)
            .then_some(Self {
                creature,
                hue,
                accent,
                eyes,
            })
    }

    /// Its place in each table: creature, colour, second colour, eyes.
    pub fn parts(self) -> [usize; 4] {
        [self.creature, self.hue, self.accent, self.eyes]
    }

    /// How many choices each of `parts` has.
    pub const fn choices() -> [usize; 4] {
        [CREATURES.len(), HUES, ACCENTS.len(), EYES]
    }

    pub fn named(creature: &str) -> Option<usize> {
        CREATURES.iter().position(|(name, _)| *name == creature)
    }

    pub fn creature(self) -> &'static str {
        CREATURES[self.creature].0
    }

    /// The flat colour a swatch of this look's `hue` shows, and of its second colour.
    pub fn swatches(self) -> (u32, u32) {
        (
            BODY[self.hue],
            ACCENT[(self.hue + ACCENTS[self.accent]) % HUES],
        )
    }

    /// The colour the agent's name is written in, readable on that kind of surface.
    pub fn ink(self, dark: bool) -> u32 {
        let inks = if dark { INK_DARK } else { INK_LIGHT };
        inks[self.hue]
    }

    fn flesh(self) -> u32 {
        mix(INK_LIGHT[self.hue], SILT, 22)
    }

    pub fn pixels(self) -> Pixels {
        let flesh = self.flesh();
        let shade = mix(flesh, VOID, 55);
        let lit = mix(BODY[self.hue], MOULD, 30);
        let glow = ACCENT[(self.hue + ACCENTS[self.accent]) % HUES];
        let accent = mix(glow, VOID, 42);
        // Burning, slit, blind, and rolled back.
        let (top, bottom) = [(glow, glow), (glow, VOID), (BONE, BONE), (VOID, glow)][self.eyes];
        let rows = CREATURES[self.creature].1;
        let mut out = [[None; GRID]; GRID];
        for (cells, half) in out.iter_mut().zip(rows) {
            for (x, cell) in cells.iter_mut().enumerate() {
                let from = if x < half.len() { x } else { GRID - 1 - x };
                *cell = match half.as_bytes()[from] {
                    b'b' => Some(flesh),
                    b'd' => Some(shade),
                    b'l' => Some(lit),
                    b'a' => Some(accent),
                    b'w' => Some(BONE),
                    b'k' => Some(VOID),
                    b'E' => Some(top),
                    b'F' => Some(bottom),
                    _ => None,
                };
            }
        }
        out
    }
}

/// The step of the colour wheel an agent wearing `rgba` pixels takes its name colour from: the
/// strongest hue in the picture, or `None` when it is grey. Vivid pixels count far more than dull
/// ones, so clothes outweigh skin and outlines.
pub fn hue_of(rgba: &[u8]) -> Option<usize> {
    let wheel = BODY.map(|color| oklab(color).1);
    let mut weight = [0_f32; HUES];
    let mut seen = 0_f32;
    for pixel in rgba.chunks_exact(4).filter(|pixel| pixel[3] > 127) {
        let color = u32::from_be_bytes([0, pixel[0], pixel[1], pixel[2]]);
        let (chroma, angle) = oklab(color);
        seen += 1.;
        if chroma < 0.04 {
            continue;
        }
        let away = |at: usize| {
            let turn = (wheel[at] - angle).abs();
            turn.min(std::f32::consts::TAU - turn)
        };
        let nearest = (0..HUES).min_by(|a, b| away(*a).total_cmp(&away(*b)))?;
        weight[nearest] += chroma * chroma;
    }
    let best = (0..HUES).max_by(|a, b| weight[*a].total_cmp(&weight[*b]))?;
    // A few stray coloured pixels do not make a grey pet that colour.
    (weight.iter().sum::<f32>() > seen * 0.0004).then_some(best)
}

/// A colour's chroma and hue angle in OKLab.
fn oklab(color: u32) -> (f32, f32) {
    let channel = |shift: u32| {
        let value = ((color >> shift) & 0xff) as f32 / 255.;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (channel(16), channel(8), channel(0));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
    let b = 0.025_904_04 * l + 0.782_771_77 * m - 0.808_675_77 * s;
    (a.hypot(b), b.atan2(a))
}

/// `from` with `percent` of `to` in it.
fn mix(from: u32, to: u32, percent: u32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |out, shift| {
        let part = |color: u32| (color >> shift) & 0xff;
        (out << 8) | ((part(from) * (100 - percent) + part(to) * percent) / 100)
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
            ("Gwen", "cthulhu", 9, 0, 3),
            ("Humphrey", "mi-go", 4, 0, 3),
            ("Jacqueline", "yog-sothoth", 15, 2, 1),
            ("Edmund", "haunter", 12, 2, 1),
            ("Stephen", "elder-thing", 12, 2, 3),
            ("Charlotte", "black-goat", 4, 3, 1),
            ("Flora", "king-in-rags", 8, 1, 1),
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
    fn a_pictures_strongest_hue_is_found_and_grey_has_none() {
        let picture = |colors: &[(u32, usize)]| -> Vec<u8> {
            colors
                .iter()
                .flat_map(|(color, count)| {
                    let [_, r, g, b] = color.to_be_bytes();
                    std::iter::repeat_n([r, g, b, 255], *count).flatten()
                })
                .collect()
        };
        for (hue, color) in BODY.into_iter().enumerate() {
            assert_eq!(hue_of(&picture(&[(color, 10), (0x202020, 90)])), Some(hue));
        }
        // A red shirt outweighs more skin.
        let person = picture(&[(0xe8c4a8, 60), (0xd01030, 40)]);
        assert_eq!(hue_of(&person), Some(0));
        assert_eq!(hue_of(&picture(&[(0x808080, 50), (0xffffff, 50)])), None);
        assert_eq!(hue_of(&[200, 0, 0, 0]), None, "clear pixels do not count");
        assert_eq!(hue_of(&[]), None);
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
            assert!(
                rows.iter().all(|row| [GRID / 2, GRID].contains(&row.len())),
                "{name}"
            );
            let cells = rows.concat();
            assert!(cells.bytes().all(|c| b".bdlawkEF".contains(&c)), "{name}");
            for eye in ["E", "F"] {
                assert!(cells.contains(eye), "{name}");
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
            // Flesh stands off either surface, so the outline never needs a backing.
            let flesh = Look {
                hue,
                ..Look::of("Gwen")
            }
            .flesh();
            assert!(contrast(flesh, 0xf8f8f8) >= 3., "light flesh {hue}");
            assert!(contrast(flesh, 0x1a1a1a) >= 2., "dark flesh {hue}");
        }
    }
}
