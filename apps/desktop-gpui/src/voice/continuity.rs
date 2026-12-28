use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Cancel,
    Status,
    Replay,
    Choice(usize),
    Steer,
    Aside,
    Private,
    Request,
}

pub fn intent(text: &str) -> Intent {
    let text = text
        .trim()
        .trim_end_matches(['.', '!', '?', ','])
        .to_lowercase();
    let text = text.strip_prefix("please ").unwrap_or(&text);
    let text = text
        .strip_suffix(", please")
        .or_else(|| text.strip_suffix(" please"))
        .unwrap_or(text);
    if private_text(text) {
        return Intent::Private;
    }
    if status_question(text) {
        return Intent::Status;
    }
    if stop_words(text) {
        return Intent::Cancel;
    }
    match text {
        "repeat the result" | "what was the result" | "read the result" => Intent::Replay,
        "wait" | "okay" | "ok" | "thanks" | "thank you" | "yes" | "no" | "go ahead"
        | "yes, go ahead" | "approve" | "deny" | "allow once" => Intent::Aside,
        _ => {
            if let Some(choice) = text
                .strip_prefix("answer option ")
                .and_then(|option| match option {
                    "one" => Some(1),
                    "two" => Some(2),
                    "three" => Some(3),
                    "four" => Some(4),
                    _ => option.parse::<usize>().ok(),
                })
                .and_then(|number| number.checked_sub(1))
            {
                Intent::Choice(choice)
            } else if [
                "actually, ",
                "actually ",
                "correction: ",
                "instead, ",
                "instead ",
                "stop. actually",
                "no, use ",
            ]
            .iter()
            .any(|prefix| text.starts_with(prefix))
            {
                Intent::Steer
            } else {
                Intent::Request
            }
        }
    }
}

/// The whole utterance tells the agent to stop. It may be moving the pointer, so a bare "Stop"
/// counts; "Stop the music" and "How do I stop a process?" are requests.
fn stop_words(text: &str) -> bool {
    let words: Vec<_> = text
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let words = match words.as_slice() {
        ["hermes" | "hey" | "okay" | "ok" | "no" | "wait", rest @ ..] => rest,
        all => all,
    };
    !words.is_empty() && words.iter().all(|word| *word == "stop")
        || matches!(
            words.join(" ").as_str(),
            "stop it"
                | "stop that"
                | "stop this"
                | "stop now"
                | "stop right now"
                | "stop everything"
                | "stop working"
                | "stop the task"
                | "stop that task"
                | "stop this task"
                | "cancel"
                | "cancel it"
                | "cancel that"
                | "cancel that task"
                | "cancel this task"
                | "cancel the task"
        )
}

/// Said while a task runs, these ask how it is going: the voice answers them from the task's
/// state, they never become work. Whole utterance (or sentence) only, after punctuation becomes
/// spaces ("how's" is "how s"); a leading reaction ("Okay.", "Thanks.") does not make one a
/// request. English only, like the other spoken commands (upstream #168903).
static STATUS_QUESTION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"^(?:(?:so|and|um|uh|okay|ok|hey|hermes|thanks|thank you|great|cool|nice|alright|all right|got it|perfect) )*",
        r"(?:how far(?: along| on| in)? (?:are you|are we|is it|have you got)(?: with (?:it|that|this))?",
        r"|how (?:s|is) (?:it|that|this) (?:going|coming|coming along)",
        r"|(?:are you|is it) (?:done|finished|ready)",
        r"|(?:any|got any) (?:update|updates|news|progress)",
        r"|what (?:s|is) the (?:status|update|progress)",
        r"|status(?: update| check)?",
        r"|(?:are you )?still (?:working|on it|working on it)",
        r"|how much longer",
        r"|what s taking so long",
        r"|where are you (?:at|with (?:it|that)))",
        r"(?: (?:yet|now|so far|there))?$",
    ))
    .expect("status question pattern")
});

pub fn status_question(text: &str) -> bool {
    let normalized = text
        .to_lowercase()
        .split(|ch: char| ch.is_whitespace() || ch.is_ascii_punctuation() || ch == '\u{2019}')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    STATUS_QUESTION.is_match(&normalized)
}

/// `text` without its sentences that only ask how the task is going. GPT-Live's utterance settle
/// joins "Actually, swap Paris for Rome." and "How's it going?" said just after into one: a change
/// for Hermes and a status question for the voice. Empty when every sentence is a status question.
pub fn without_status_questions(text: &str) -> String {
    let mut kept = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        let end = index + ch.len_utf8();
        let boundary = matches!(ch, '.' | '?' | '!')
            && chars.peek().is_none_or(|(_, next)| next.is_whitespace());
        if boundary {
            kept.push(&text[start..end]);
            start = end;
        }
    }
    kept.push(&text[start..]);
    kept.into_iter()
        .map(str::trim)
        .filter(|sentence| !sentence.is_empty() && !status_question(sentence))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Words the live voice answered itself without opening a delegation, said while the agent is
/// still on the task the call gave it. GPT-Live often replies "Okay, I'll compare Lisbon, Madrid
/// and Rome" to "Actually, swap Paris for Rome" and never hands the change off, so the task never
/// hears it. A correction, or any request long enough not to be a reaction, joins the task as a
/// spoken aside (the gateway frames it: apply a change, ignore what the voice already answered).
pub fn steers_task(intent: Intent, text: &str) -> bool {
    match intent {
        Intent::Steer => true,
        Intent::Request => super::promise::request_words(text),
        _ => false,
    }
}

pub fn private_text(text: &str) -> bool {
    let lowercase = text.to_ascii_lowercase();
    [
        "password",
        "passphrase",
        "api key",
        "api_key",
        "apikey",
        "access token",
        "access_token",
        "refresh token",
        "private key",
        "private_key",
        "secret key",
        "client_secret",
        "authorization:",
        "bearer ",
        "one-time code",
        "verification code",
        "recovery phrase",
        "credit card",
        "social security",
    ]
    .iter()
    .any(|phrase| lowercase.contains(phrase))
        || lowercase
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-' && ch != '_')
            .any(|word| {
                [
                    "sk-",
                    "ghp_",
                    "gho_",
                    "github_pat_",
                    "xoxb-",
                    "akia",
                    "aiza",
                    "eyj",
                ]
                .iter()
                .any(|prefix| word.starts_with(prefix) && word.len() >= 16)
            })
}

/// Read a short prefix of complete prose. Keep the complete source in chat.
pub fn spoken_result(text: &str) -> String {
    const IN_CHAT: &str = "The full result is in the chat.";
    const LIMIT: usize = 300;
    if private_text(text) {
        return "The result is in the chat.".into();
    }
    let mut fenced = false;
    let mut omitted = false;
    let mut prose = String::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            omitted = true;
        } else if fenced
            || line.contains(['`', '|', '[', '<'])
            || line.contains("://")
            || line.starts_with("MEDIA:")
        {
            omitted = true;
        } else if !line.is_empty() {
            if !prose.is_empty() {
                prose.push('\n');
            }
            prose.push_str(line.trim_start_matches(['#', '>', '-', '*', ' ']));
        }
    }
    let mut sentences = Vec::new();
    let mut start = 0;
    let mut bytes = 0;
    for (i, ch) in prose.char_indices() {
        let end = i + ch.len_utf8();
        // Punctuation inside numbers, URLs and abbreviations without a trailing space stays intact.
        if !matches!(ch, '.' | '!' | '?' | '。' | '！' | '？')
            || ch.is_ascii() && prose[end..].starts_with(|next: char| !next.is_whitespace())
        {
            continue;
        }
        let sentence = prose[start..end].trim();
        if ch == '.'
            && ["e.g.", "i.e.", "Mr.", "Ms.", "Dr.", "vs.", "etc."]
                .iter()
                .any(|abbr| sentence.ends_with(abbr))
            && end < prose.len()
        {
            continue;
        }
        if sentences.len() == 2 || bytes + sentence.len() > LIMIT {
            omitted = true;
            break;
        }
        sentences.push(sentence);
        bytes += sentence.len();
        start = end;
    }
    let tail = prose[start..].trim();
    if !tail.is_empty() {
        if sentences.is_empty() && !omitted && tail.len() <= LIMIT && !tail.contains('\n') {
            return tail.to_owned();
        }
        omitted = true;
    }
    if sentences.is_empty() {
        return "The result is in the chat.".into();
    }
    if omitted {
        sentences.push(IN_CHAT);
    }
    sentences.join(" ")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub stream: u64,
    pub target: ReplyTarget,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplyTarget {
    Delegation(String),
    Transcript(u64),
}

impl Route {
    pub fn new(stream: u64, id: &str) -> Self {
        Self {
            stream,
            target: ReplyTarget::Delegation(id.to_owned()),
        }
    }
}

#[derive(Default)]
pub struct Replies {
    queue: VecDeque<Unheard>,
}

struct Unheard {
    route: Option<Route>,
    text: String,
    sent: Option<Instant>,
    last_audio: Option<Instant>,
    /// A newer request superseded this answer before it was heard: it is not read while that
    /// request runs, and only if the request ends with nothing to say.
    held: bool,
}

impl Unheard {
    fn has_route(&self, stream: u64) -> bool {
        self.route
            .as_ref()
            .is_some_and(|route| route.stream == stream)
    }
}

impl Replies {
    pub fn push(&mut self, route: Route, text: &str) {
        if self.queue.len() == 8 {
            // Complete results remain in chat even when the replay buffer fills.
            if let Some(index) = self
                .queue
                .iter()
                .enumerate()
                .skip(1)
                .find_map(|(index, reply)| reply.sent.is_none().then_some(index))
            {
                self.queue.remove(index);
            }
        }
        self.queue.push_back(Unheard {
            route: Some(route),
            text: spoken_result(text),
            sent: None,
            last_audio: None,
            held: false,
        });
    }

    /// A new request starts while earlier answers are still unheard: the voice never reads them
    /// out ahead of the new answer (a correction GPT-Live delegated as a new request).
    pub fn hold_unheard(&mut self) {
        for reply in self.queue.iter_mut().filter(|reply| reply.sent.is_none()) {
            reply.held = true;
        }
    }

    /// The superseding request settled: its answer replaces the held ones; with nothing to say
    /// (stopped, failed, no reply) they are heard after all.
    pub fn release_held(&mut self, answered: bool) {
        if answered {
            self.queue.retain(|reply| !reply.held);
        } else {
            for reply in &mut self.queue {
                reply.held = false;
            }
        }
    }

    pub fn next(&self, stream: u64) -> Option<(&Route, &str)> {
        if self.airing() {
            return None;
        }
        let reply = self
            .queue
            .iter()
            .find(|reply| !reply.held && reply.has_route(stream))?;
        Some((reply.route.as_ref()?, &reply.text))
    }

    pub fn waiting(&self) -> bool {
        self.queue.iter().any(|reply| reply.sent.is_none())
    }

    pub fn airing(&self) -> bool {
        self.queue.iter().any(|reply| reply.sent.is_some())
    }

    pub fn waiting_for_route(&self, stream: u64) -> bool {
        self.queue
            .iter()
            .any(|reply| !reply.held && !reply.has_route(stream))
    }

    pub fn bind_unheard(&mut self, route: Route) -> bool {
        if let Some(reply) = self
            .queue
            .iter_mut()
            .find(|reply| !reply.held && !reply.has_route(route.stream))
        {
            reply.route = Some(route);
            return true;
        }
        false
    }

    pub fn sent(&mut self, stream: u64, now: Instant) {
        if let Some(reply) = self
            .queue
            .iter_mut()
            .find(|reply| !reply.held && reply.has_route(stream))
        {
            reply.sent = Some(now);
        }
    }

    pub fn audio(&mut self, now: Instant) {
        if let Some(reply) = self.queue.iter_mut().find(|reply| reply.sent.is_some()) {
            reply.last_audio = Some(now);
        }
    }

    pub fn quiet(&mut self, now: Instant) -> bool {
        let Some(index) = self.queue.iter().position(|reply| reply.sent.is_some()) else {
            return false;
        };
        let reply = &mut self.queue[index];
        if let Some(last) = reply.last_audio {
            if now.duration_since(last) >= Duration::from_millis(650) {
                self.queue.remove(index);
                return true;
            }
            return false;
        }
        if reply
            .sent
            .is_some_and(|sent| now.duration_since(sent) >= Duration::from_secs(8))
        {
            reply.sent = None;
            reply.route = None;
            return true;
        }
        false
    }

    pub fn interrupt(&mut self, stream: u64) {
        for reply in self
            .queue
            .iter_mut()
            .filter(|reply| reply.has_route(stream))
        {
            reply.sent = None;
            reply.route = None;
            reply.last_audio = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_controls_require_explicit_intent() {
        for (text, expected) in [
            ("Cancel that task.", Intent::Cancel),
            ("Stop. Actually, use the preview.", Intent::Steer),
            ("Stop", Intent::Cancel),
            ("Stop, stop, stop!", Intent::Cancel),
            ("Wait, stop.", Intent::Cancel),
            ("Stop that, please.", Intent::Cancel),
            ("Wait.", Intent::Aside),
            ("Stop the music.", Intent::Request),
            ("Don't stop.", Intent::Request),
            ("How far along are you?", Intent::Status),
            ("Repeat the result, please.", Intent::Replay),
            ("Answer option 2.", Intent::Choice(1)),
            ("Yes, go ahead.", Intent::Aside),
            ("My password is synthetic.", Intent::Private),
            ("Write a new summary.", Intent::Request),
        ] {
            assert_eq!(intent(text), expected, "{text}");
        }
    }

    #[test]
    fn a_status_question_said_with_a_change_stays_the_voices_and_only_the_change_steers() {
        // Upstream #168903: GPT-Live's settle joined the change and the status question said 1.4 s
        // later into one utterance, and Hermes answered "How's it going?" as work.
        for text in [
            "How's it going?",
            "How\u{2019}s it coming along?",
            "Thanks. How's it going?",
            "Okay, any updates yet?",
            "What's the status?",
            "Status",
        ] {
            assert_eq!(intent(text), Intent::Status, "{text}");
        }
        for text in [
            "How do I stop a running process?",
            "Is it done in Rust or Python?",
        ] {
            assert_eq!(intent(text), Intent::Request, "{text}");
        }
        for (said, change) in [
            (
                "Actually, swap Paris for Rome. How's it going?",
                "Actually, swap Paris for Rome.",
            ),
            ("Use Rome. How's it going?", "Use Rome."),
            ("Use Rome. Are you done yet? Thanks.", "Use Rome. Thanks."),
            ("Swap Paris for Rome.", "Swap Paris for Rome."),
            ("Version 1.5 please", "Version 1.5 please"),
            ("How's it going?", ""),
        ] {
            assert_eq!(without_status_questions(said), change, "{said}");
        }
        // Judged whole: the short change still joins the task.
        let said = "Use Rome. How's it going?";
        assert!(steers_task(intent(said), said));
    }

    #[test]
    fn undelegated_words_join_the_task_unless_they_are_a_reaction_or_a_control() {
        for (text, steers) in [
            ("Actually, swap Paris for Rome.", true),
            ("Swap Paris for Rome.", true),
            ("Okay.", false),
            ("Thanks a lot", true),
            ("Sounds good", false),
            ("How far along are you?", false),
            ("Cancel that task.", false),
            ("My password is synthetic.", false),
        ] {
            assert_eq!(steers_task(intent(text), text), steers, "{text}");
        }
    }

    #[test]
    fn spoken_result_uses_complete_sentences_and_leaves_verbose_material_in_chat() {
        let text = format!(
            "```sh\nfixture command\n```\nDone. Résumé saved! {}. Another result.",
            "🦀".repeat(1000)
        );
        assert_eq!(
            spoken_result(&text),
            "Done. Résumé saved! The full result is in the chat."
        );
        assert_eq!(
            spoken_result("API key: synthetic"),
            "The result is in the chat."
        );
        assert_eq!(
            spoken_result("A single short result"),
            "A single short result"
        );
        assert_eq!(
            spoken_result("Ready at 3.14 seconds. The test passed. The output is in the report."),
            "Ready at 3.14 seconds. The test passed. The full result is in the chat."
        );
    }

    #[test]
    fn an_answer_a_new_request_superseded_is_read_only_if_that_request_says_nothing() {
        let now = Instant::now();
        let paris = Route::new(4, "paris");
        let rome = Route::new(4, "rome");
        let mut replies = Replies::default();
        replies.push(paris.clone(), "Paris is warmest.");
        replies.hold_unheard();
        assert_eq!(replies.next(4), None);
        assert!(!replies.waiting_for_route(4));
        replies.release_held(true);
        replies.push(rome.clone(), "Lisbon is warmest.");
        assert_eq!(replies.next(4), Some((&rome, "Lisbon is warmest.")));
        replies.sent(4, now);
        replies.audio(now);
        assert!(replies.quiet(now + Duration::from_secs(1)));
        assert!(!replies.waiting());
        // The new request stopped with nothing to say: the earlier answer is heard after all.
        replies.push(paris.clone(), "Paris is warmest.");
        replies.hold_unheard();
        replies.release_held(false);
        assert_eq!(replies.next(4), Some((&paris, "Paris is warmest.")));
    }

    #[test]
    fn interrupted_or_unconfirmed_playback_keeps_the_result_for_a_new_delegation() {
        let now = Instant::now();
        let old = Route::new(4, "old");
        let new = Route::new(5, "new");
        let mut replies = Replies::default();
        replies.push(old.clone(), "Completed.");
        assert_eq!(replies.next(4), Some((&old, "Completed.")));
        replies.sent(4, now);
        replies.audio(now);
        replies.interrupt(4);
        assert!(replies.next(5).is_none());
        let later = Route::new(5, "later");
        replies.push(later.clone(), "Next task finished.");
        assert_eq!(replies.next(5), Some((&later, "Next task finished.")));
        replies.sent(5, now);
        replies.audio(now);
        assert!(replies.quiet(now + Duration::from_secs(1)));
        assert!(replies.waiting_for_route(5));
        assert!(replies.bind_unheard(new.clone()));
        assert_eq!(replies.next(5), Some((&new, "Completed.")));
        replies.sent(5, now);
        assert!(!replies.quiet(now + Duration::from_secs(1)));
        assert!(!replies.waiting_for_route(5));
        replies.audio(now + Duration::from_secs(1));
        replies.quiet(now + Duration::from_secs(2));
        assert!(!replies.bind_unheard(new));
        assert!(!replies.waiting());
    }
}
