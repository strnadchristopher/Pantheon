//! Does a live voice reply promise work only the agent can do ("Sure, I'll check that.")?
//!
//! GPT-Live sometimes says its hand-off line and never opens the delegation, which leaves the
//! call silent. Its event stream carries no turn signal for that, so the reply's words are the
//! signal, kept narrow: a short first-person promise to check / look up / get something, or a
//! "one moment"-style hold. An answer, an offer ("I can look that up") or a question back
//! ("Which city should I check?") is not a promise. Port of upstream voice-live-promise.ts; the
//! `regex` crate has no lookaround, so those checks are spelled out.
use regex::Regex;
use std::sync::LazyLock;

/// The persona caps the hand-off line at twelve words; a reply much longer than that answered.
const PROMISE_MAX_WORDS: usize = 16;

/// "Sure, " / "Okay. " openers.
static LEAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:sure|okay|ok|alright|all right|yes|yeah|yep|got it|great|right|of course)\b[\s,.!-]*)*")
        .expect("lead")
});
/// "I'll check", "let me look that up", "I'm going to pull it up": looking something up or doing
/// the asked-for work with a tool, what only the agent can do. Not "switch to Spanish",
/// "remember that" or "make it simpler", which the voice does itself.
static PROMISED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:i'?ll|i will|let me|let's|i'?m going to|i'?m gonna)\s+(?:just\s+|quickly\s+|go\s+(?:and\s+)?)?",
        r"(check|look|find|search|pull|grab|fetch|dig|take a look|compare|add|save|send|schedule|book|",
        r"write|draft|create|set up|run|get)\b",
    ))
    .expect("promised")
});
/// What may follow the openers: "Checking that now", "On it.", "Looking it up", "One moment",
/// "Hang on".
static UNDER_WAY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:(?P<checking>checking|comparing)\b|(?P<on>on it)\b|(?:looking|pulling) (?:it|that|this|them|those) up\b|",
        r"looking (?:into|for)\b|(?:searching|grabbing|fetching)\b|",
        r"(?P<moment>(?:one|just a|give me a)\s+(?:moment|sec|second|minute))\b|(?P<hold>hang on|hold on)\b)",
    ))
    .expect("under way")
});
/// A question back, or a promise followed by its own answer ("Let me check: 7 x 8 is 56.").
static NOT_WAITING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\?|:\s*\S").expect("not waiting"));
static GET_STRAIGHT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ (?:this|that|it) (?:straight|right)\b").expect("get"));
static NEXT_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s+(\w+)").expect("next word"));

fn next_word(rest: &str) -> Option<&str> {
    NEXT_WORD
        .captures(rest)
        .and_then(|caps| caps.get(1))
        .map(|word| word.as_str())
}

pub fn promises_work(reply: &str) -> bool {
    let text = reply
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(['’', '‘'], "'")
        .to_lowercase();
    if text.is_empty() || text.split(' ').count() > PROMISE_MAX_WORDS || NOT_WAITING.is_match(&text)
    {
        return false;
    }
    let promised = PROMISED.captures_iter(&text).any(|caps| {
        let work = caps.get(1).expect("work verb");
        let rest = &text[work.end()..];
        match work.as_str() {
            // "Let me run you through it" explains; it runs nothing.
            "run" => !matches!(next_word(rest), Some("you" | "through")),
            // "Let me get this straight" asks.
            "get" => !GET_STRAIGHT.is_match(rest),
            _ => true,
        }
    });
    if promised {
        return true;
    }
    let lead = LEAD.find(&text).map_or(0, |found| found.end());
    let Some(caps) = UNDER_WAY.captures(&text[lead..]) else {
        return false;
    };
    let rest = &text[lead + caps.get(0).expect("match").end()..];
    if caps.name("checking").is_some() {
        // "Checking Rome" / "Checking." but not "Checking is ..." or "Checking in on you".
        return match next_word(rest) {
            Some(word) => !matches!(word, "is" | "means" | "was" | "in"),
            None => rest.chars().all(|ch| !ch.is_alphanumeric() && ch != '_'),
        };
    }
    if caps.name("on").is_some() {
        return !rest.starts_with('\'');
    }
    if caps.name("moment").is_some() {
        // "One moment means ...", "Just a moment ago ..." are not holds.
        return !matches!(next_word(rest), Some("is" | "means" | "was" | "ago"));
    }
    if caps.name("hold").is_some() {
        // "Hold on to that thought."
        return !(rest.starts_with(' ') && next_word(rest) == Some("to"));
    }
    true
}

/// A reply that only acknowledges ("Mm.", "Mm-hmm.", "Uh-huh, okay."): the voice is listening,
/// so the user is not done and the words it acknowledged start the request still being said.
pub fn backchannel(reply: &str) -> bool {
    let words: Vec<String> = reply
        .split(|ch: char| ch.is_whitespace() || matches!(ch, ',' | '.' | '!' | '…' | ';'))
        .filter(|word| !word.is_empty())
        .map(|word| word.replace(['’', '‘'], "'").to_lowercase())
        .collect();
    // "On it." is made of the same words but promises work.
    !words.is_empty()
        && words.len() <= 4
        && !promises_work(reply)
        && words.iter().all(|word| {
            word.trim_end_matches('-')
                .split('-')
                .all(|part| BACKCHANNEL.contains(&part))
        })
}

const BACKCHANNEL: &[&str] = &[
    "mm", "mmm", "mhm", "hmm", "hm", "uh", "huh", "um", "okay", "ok", "yeah", "yep", "right", "go",
    "on", "i", "see", "got", "it",
];

/// Words that can be a request of their own: not a reaction ("Okay.", "Thanks!").
pub fn request_words(text: &str) -> bool {
    text.split_whitespace().count() >= 3
}

#[cfg(test)]
mod tests {
    use super::*;

    // Upstream #168957's fixtures: replies GPT-Live gave (or plausibly gives) on live takes.
    const PROMISES: &[&str] = &[
        "Sure, I'll check that.",
        "Sure, checking this.",
        "Checking the weather at Mount Fuji now.",
        "I'll grab the top three stories from Hacker News.",
        "Let me look that up.",
        "Okay, I'll look into it.",
        "I'm going to pull up your calendar.",
        "On it.",
        "One moment.",
        "Give me a sec.",
        "Sure, looking it up now.",
        "Alright, I'll find the cheapest flights to Rome.",
        "Got it, I'll search for that.",
        "Let me check the forecast for Tokyo.",
        "Hang on, checking.",
        "I’ll fetch the latest scores.",
        "Sure thing, I'll get the time in Lisbon.",
        "Yeah, let me take a look.",
        "Looking into that now.",
        "Okay, I'll run the tests.",
        "Sure, I'll compare Lisbon, Madrid and Rome.",
        "Okay, checking Rome.",
        "Sure, I'll add Berlin and compare all four.",
        "I'll save that to a file.",
        "I'll schedule that.",
        "Okay, I'll send the invite to Sam.",
        "Sure, I'll book a table for two at seven.",
        "I'll write that up as a note.",
    ];

    const ANSWERS: &[&str] = &[
        "Mount Fuji.",
        "That's Mount Fuji, at about 3,776 meters.",
        "I'm doing well, thanks for asking. How about you?",
        "Octopuses have three hearts and blue blood.",
        "Sure, which city should I check?",
        "I can look that up if you want.",
        "Want me to check the weather there?",
        "It's going to get cold tonight in the mountains, so bring a jacket.",
        "Let me know if you need anything else.",
        "Looking good! Glad that worked out.",
        "You're welcome, anytime.",
        "Seven times eight is fifty-six.",
        "Paris is the capital of France, and it's known for the Eiffel Tower.",
        "Hey there! Nice to hear from you.",
        "Let me think... I'd say the second option is better.",
        "That's done: I'd pick the Aventon Level 3.",
        "Cancelled.",
        "Sounds like a plan.",
        "Of course. A haiku is a three-line poem with five, seven and five syllables, often about nature and the seasons, and it comes from Japan, so I'll check nothing.",
        "No problem.",
        "One moment means a short period of time.",
        "'Checking' is spelled with a c-k.",
        "Checking is what you do before you cash a check.",
        "Which one should I check first, Paris or Rome?",
        "Do you want me to look that up?",
        // The independent review's probe: questions back, promises kept, the voice's own work.
        "Hold on, are you asking about today or tomorrow?",
        "One second, did you mean Portland, Oregon?",
        "Let me get this straight: you want Rome first?",
        "Let me check: seven times eight is fifty-six.",
        "Sure, I'll make it simpler: a black hole is very dense.",
        "Checking in on you!",
        "Just a moment ago you said Rome.",
        "Searching for words? Take your time.",
        "Sure, I'll switch to Spanish.",
        "Got it, I'll remember that.",
        "Let me think... it's 3,776 m.",
        "I can check that for you if you like?",
        "Let me make sure I have this right.",
        "Let me get that right, you said Tuesday.",
        "Let me run you through it.",
        "One minute is sixty seconds.",
        "Hold on to that thought, it is a good one.",
        "Okay, I'll keep it short.",
        "Sure, I can look into that if you want?",
        "Let me check, is that the one in Oregon?",
        // English-only rule: other languages are not recognised (no recovery, as before).
        "Claro, lo reviso ahora.",
        "Je vais vérifier ça.",
        "Okay, ich schaue nach.",
    ];

    #[test]
    fn an_acknowledgement_is_listening_and_an_answer_is_not() {
        // The recorded GTA take: GPT-Live said "Mm." and "Mm-hmm." inside one spoken request.
        for reply in [
            "Mm.",
            "Mm-hmm.",
            "Mhm",
            "Uh-huh, okay.",
            "Yeah.",
            "Go on.",
            "I see.",
            "Okay…",
        ] {
            assert!(backchannel(reply), "listening: {reply}");
        }
        for reply in ANSWERS.iter().chain(PROMISES) {
            assert!(!backchannel(reply), "not listening: {reply}");
        }
        assert!(!backchannel(""));
        assert!(!backchannel("Okay, okay, sure, right, yeah."));
    }

    #[test]
    fn a_hand_off_line_is_a_promise_and_an_answer_is_not() {
        for reply in PROMISES {
            assert!(promises_work(reply), "promise: {reply}");
        }
        for reply in ANSWERS {
            assert!(!promises_work(reply), "answer: {reply}");
        }
    }
}
