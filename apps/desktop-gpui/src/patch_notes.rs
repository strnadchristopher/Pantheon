//! Patch notes for the Updates page: the commits between the installed build and the one an
//! update would bring, read from the fork's public commit list. Releases carry install
//! instructions rather than notes, so the commit subjects are the changelog.
use serde::Deserialize;
use std::time::Duration;

const COMMITS: &str = "https://api.github.com/repos/strnadchristopher/Pantheon/commits";
/// One page is plenty for a changelog; older history stays on GitHub.
const PAGE: usize = 100;
/// Shown when nothing newer is offered: what the installed build itself recently shipped.
const RECENT: usize = 20;
const MAX_BODY: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Feature,
    Fix,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Feature => "New",
            Kind::Fix => "Fix",
            Kind::Other => "Change",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub sha: String,
    pub kind: Kind,
    pub text: String,
    /// `YYYY-MM-DD` of the commit.
    pub date: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PatchNotes {
    pub notes: Vec<Note>,
    /// The page ended before reaching the installed build: there are older changes too.
    pub truncated: bool,
}

#[derive(Deserialize)]
struct Commit {
    sha: String,
    commit: Detail,
    #[serde(default)]
    parents: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Detail {
    message: String,
    #[serde(default)]
    committer: Option<Signature>,
}

#[derive(Deserialize)]
struct Signature {
    #[serde(default)]
    date: String,
}

/// "feat(gpui): sidebar rows…" → (Feature, "Sidebar rows…"). Subjects without a
/// conventional prefix are kept whole.
pub fn note_text(subject: &str) -> (Kind, String) {
    let subject = subject.trim();
    let prefix = subject.split_once(':').and_then(|(prefix, rest)| {
        let word = prefix.split('(').next()?.trim_end_matches('!');
        (!prefix.contains(' ') && !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()))
            .then_some((word, rest))
    });
    let (kind, rest) = match prefix {
        Some(("feat", rest)) => (Kind::Feature, rest.trim()),
        Some(("fix", rest)) => (Kind::Fix, rest.trim()),
        Some((_, rest)) => (Kind::Other, rest.trim()),
        None => (Kind::Other, subject),
    };
    let mut chars = rest.chars();
    let text = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    };
    (kind, text)
}

/// The newest-first commit page, cut at `base` (the installed commit, exclusive). Merge commits
/// only repeat their branch's own commits, so they are left out.
pub fn parse(body: &[u8], base: Option<&str>) -> Result<PatchNotes, String> {
    let commits: Vec<Commit> =
        serde_json::from_slice(body).map_err(|_| "Unreadable commit list".to_owned())?;
    let page_full = commits.len() >= PAGE;
    let mut notes = Vec::new();
    let mut reached = base.is_none();
    for commit in commits {
        if base.is_some_and(|base| commit.sha.starts_with(base) || base.starts_with(&commit.sha)) {
            reached = true;
            break;
        }
        if commit.parents.len() > 1 {
            continue;
        }
        let subject = commit.commit.message.lines().next().unwrap_or_default();
        if subject.starts_with("Merge ") {
            continue;
        }
        let (kind, text) = note_text(subject);
        if text.is_empty() {
            continue;
        }
        let date = commit
            .commit
            .committer
            .map(|signature| signature.date.chars().take(10).collect())
            .unwrap_or_default();
        notes.push(Note {
            sha: commit.sha.chars().take(7).collect(),
            kind,
            text,
            date,
        });
        if base.is_none() && notes.len() >= RECENT {
            break;
        }
    }
    Ok(PatchNotes {
        notes,
        truncated: !reached && page_full,
    })
}

/// Commits reachable from `head` (a commit or branch) back to `base`. `endpoint` replaces the
/// GitHub commits URL (fixture runs serve it on loopback).
pub fn fetch(endpoint: Option<&str>, head: &str, base: Option<&str>) -> Result<PatchNotes, String> {
    let url = endpoint.unwrap_or(COMMITS);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into();
    let body = agent
        .get(url)
        .query("sha", head)
        .query("per_page", PAGE.to_string())
        .header("User-Agent", "Pantheon-GPUI")
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|error| match error {
            ureq::Error::StatusCode(403 | 429) => {
                "GitHub is rate limiting patch notes. Try again later.".to_owned()
            }
            _ => "Couldn't load patch notes.".to_owned(),
        })?
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_vec()
        .map_err(|_| "Couldn't read patch notes.".to_owned())?;
    parse(&body, base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(sha: &str, message: &str, parents: usize) -> serde_json::Value {
        serde_json::json!({
            "sha": sha,
            "commit": {"message": message, "committer": {"date": "2026-12-15T18:59:34Z"}},
            "parents": vec![serde_json::json!({}); parents],
        })
    }

    #[test]
    fn conventional_prefixes_become_kinds() {
        assert_eq!(
            note_text("feat(gpui): sidebar collapse button"),
            (Kind::Feature, "Sidebar collapse button".into())
        );
        assert_eq!(note_text("fix: a crash"), (Kind::Fix, "A crash".into()));
        assert_eq!(note_text("chore!: bump"), (Kind::Other, "Bump".into()));
        assert_eq!(
            note_text("Use OS-owned locks: release while ready"),
            (
                Kind::Other,
                "Use OS-owned locks: release while ready".into()
            )
        );
    }

    #[test]
    fn notes_stop_at_the_installed_commit_and_skip_merges() {
        let body = serde_json::to_vec(&serde_json::json!([
            commit("c".repeat(40).as_str(), "feat(gpui): newest\n\nbody", 1),
            commit("b".repeat(40).as_str(), "Merge pull request #9 from x/y", 2),
            commit("a".repeat(40).as_str(), "fix: older", 1),
            commit("9".repeat(40).as_str(), "fix: installed", 1),
            commit("8".repeat(40).as_str(), "fix: before", 1),
        ]))
        .unwrap();
        let notes = parse(&body, Some(&"9".repeat(40))).unwrap();
        let texts: Vec<_> = notes.notes.iter().map(|note| note.text.as_str()).collect();
        assert_eq!(texts, ["Newest", "Older"]);
        assert_eq!(notes.notes[0].sha, "ccccccc");
        assert_eq!(notes.notes[0].date, "2026-12-15");
        assert!(!notes.truncated);
    }

    #[test]
    fn a_full_page_without_the_base_is_truncated() {
        let page: Vec<_> = (0..PAGE)
            .map(|ix| commit(&format!("{ix:040x}"), "fix: thing", 1))
            .collect();
        let body = serde_json::to_vec(&page).unwrap();
        assert!(parse(&body, Some(&"f".repeat(40))).unwrap().truncated);
        // Without a base the recent list is capped and never says it was cut.
        let recent = parse(&body, None).unwrap();
        assert_eq!(recent.notes.len(), RECENT);
        assert!(!recent.truncated);
    }
}
