//! The avatars someone picked, or an agent was given, instead of the one its name makes
//! (`agent_avatar`). They are kept in the profile's UI settings as short text by agent.
use crate::agent_avatar::{HUES, Look};
use std::{collections::HashSet, fmt};

/// The main agent's entry. It keeps its avatar when it is renamed.
pub const MAIN: &str = "@main";

/// Case and surrounding space do not make a different agent.
pub fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Look(Look),
    /// A PetDex pet. `hue` is the colour step found in its picture when it was chosen, so the
    /// agent's colour never waits for the picture.
    Pet {
        slug: String,
        hue: usize,
    },
}

impl Choice {
    /// `None` for anything this build cannot draw: the agent keeps the avatar its name makes.
    pub fn parse(text: &str) -> Option<Self> {
        let (kind, rest) = text.split_once(':')?;
        match kind {
            "look" => {
                let mut parts = rest.split(':');
                let creature = Look::named(parts.next()?)?;
                let mut number = || parts.next()?.parse().ok();
                Look::from_parts([creature, number()?, number()?, number()?]).map(Self::Look)
            }
            "pet" => {
                let (hue, slug) = rest.split_once(':')?;
                let hue = hue.parse().ok().filter(|hue| *hue < HUES)?;
                (!slug.is_empty()).then(|| Self::Pet {
                    slug: slug.to_owned(),
                    hue,
                })
            }
            _ => None,
        }
    }

    /// What is drawn from the tables: the look itself, or for a pet `name`'s own creature in the
    /// pet's colour, which stands in until the picture is here.
    pub fn look(&self, name: &str) -> Look {
        match self {
            Self::Look(look) => *look,
            Self::Pet { hue, .. } => {
                let [creature, _, accent, eyes] = Look::of(name).parts();
                Look::from_parts([creature, *hue, accent, eyes]).unwrap_or_else(|| Look::of(name))
            }
        }
    }
}

impl fmt::Display for Choice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Look(look) => {
                let [_, hue, accent, eyes] = look.parts();
                write!(f, "look:{}:{hue}:{accent}:{eyes}", look.creature())
            }
            Self::Pet { slug, hue } => write!(f, "pet:{hue}:{slug}"),
        }
    }
}

/// A pet for a new agent, at random but the same on every machine that asks, and one nobody in
/// `taken` has. `None` when none is left.
pub fn draw<'a>(name: &str, slugs: &[&'a str], taken: &HashSet<&str>) -> Option<&'a str> {
    let mut free: Vec<&str> = slugs
        .iter()
        .copied()
        .filter(|slug| !taken.contains(slug))
        .collect();
    free.sort_unstable();
    // Only the spread matters here, so the name's own look is seed enough with its letters.
    let seed = key(name)
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    let seed = (seed ^ (seed >> 32)).wrapping_mul(0xff51_afd7_ed55_8ccd);
    let at = (seed >> 16).checked_rem(free.len() as u64)?;
    Some(free[at as usize])
}

/// Whether an agent whose thread began at `started` gets a pet by itself: only when that was asked
/// for (`since`), only a thread begun after it, and never over a choice.
pub fn wants_pet(since: Option<f64>, started: Option<f64>, chosen: bool) -> bool {
    !chosen && matches!((since, started), (Some(since), Some(started)) if started >= since)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_round_trip_and_unknown_ones_are_left_alone() {
        let [creatures, hues, accents, eyes] = Look::choices();
        for parts in [[0; 4], [creatures - 1, hues - 1, accents - 1, eyes - 1]] {
            let choice = Choice::Look(Look::from_parts(parts).unwrap());
            assert_eq!(Choice::parse(&choice.to_string()), Some(choice));
        }
        let pet = Choice::Pet {
            slug: "homelander".into(),
            hue: 7,
        };
        assert_eq!(pet.to_string(), "pet:7:homelander");
        assert_eq!(Choice::parse("pet:7:homelander"), Some(pet));
        for bad in [
            "",
            "pet:",
            "pet:16:x",
            "pet:1:",
            "look:nobody:1:1:1",
            "look:mi-go:1",
            "gif:x",
        ] {
            assert_eq!(Choice::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_pet_lends_its_colour_to_the_creature_that_stands_in() {
        let pet = Choice::Pet {
            slug: "x".into(),
            hue: 2,
        };
        let [creature, hue, ..] = pet.look("Gwen").parts();
        assert_eq!((creature, hue), (Look::of("Gwen").parts()[0], 2));
    }

    #[test]
    fn only_agents_begun_after_the_switch_get_a_pet() {
        assert!(wants_pet(Some(100.), Some(101.), false));
        assert!(
            !wants_pet(Some(100.), Some(99.), false),
            "it was here before"
        );
        assert!(
            !wants_pet(Some(100.), None, false),
            "nobody knows when it began"
        );
        assert!(!wants_pet(Some(100.), Some(101.), true), "it has a choice");
        assert!(!wants_pet(None, Some(101.), false), "the switch is off");
    }

    #[test]
    fn draws_agree_across_machines_and_skip_taken_pets() {
        let slugs: Vec<String> = (0..50).map(|n| format!("pet-{n}")).collect();
        let mut order: Vec<&str> = slugs.iter().map(String::as_str).collect();
        let first = draw("Gwen", &order, &HashSet::new()).unwrap();
        order.reverse();
        assert_eq!(draw(" gwen ", &order, &HashSet::new()), Some(first));
        let mut taken = HashSet::new();
        for n in 0..50 {
            let slug = draw(&format!("Agent {n}"), &order, &taken).unwrap();
            assert!(taken.insert(slug));
        }
        assert_eq!(draw("Gwen", &order, &taken), None);
    }
}
