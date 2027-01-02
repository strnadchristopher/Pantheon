//! What the work amounted to, day by day (`results.days`).
//!
//! The gateway answers with what it has at once and writes the summaries behind the read, so a
//! page holding a `pending` day is read again until it settles. Pages are keyed by their cursor.
use crate::wire::Method;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
pub struct ReadDays {
    /// Only days before this one (a page's `next`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// Each day as what was asked and what came of it (`work::FEATURE`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub work: bool,
}
impl Method for ReadDays {
    const NAME: &'static str = "results.days";
    type Reply = Page;
}

#[derive(Debug, Deserialize)]
pub struct Page {
    pub days: Vec<Day>,
    #[serde(default)]
    pub next: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Day {
    pub label: String,
    pub summary: String,
    /// The gateway is still writing this day.
    pub pending: bool,
    pub projects: Vec<Project>,
    /// Asked for that day and not finished yet.
    #[serde(default)]
    pub open: Vec<OpenAsk>,
    #[serde(default)]
    pub asked: usize,
    #[serde(default)]
    pub shipped: usize,
}

impl Day {
    /// The day's own account of what was asked and what shipped.
    pub fn tally(&self) -> Option<String> {
        let parts = [
            (self.asked, "asked for"),
            (self.shipped, "finished"),
            (self.open.len(), "still open"),
        ];
        let said: Vec<String> = (parts.iter())
            .filter(|(count, _)| *count > 0)
            .map(|(count, word)| format!("{count} {word}"))
            .collect();
        (!said.is_empty()).then(|| said.join(" · "))
    }
}

/// One thing the person asked for that finished that day, with its threads.
#[derive(Debug, Deserialize)]
pub struct Ask {
    pub title: String,
    #[serde(default)]
    pub asked: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    pub line: String,
    #[serde(default)]
    pub how: String,
    pub results: Vec<Outcome>,
}

#[derive(Debug, Deserialize)]
pub struct OpenAsk {
    pub title: String,
    #[serde(default)]
    pub asked: Option<String>,
    pub session_id: String,
    #[serde(default)]
    pub project_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Project {
    pub name: String,
    pub results: Vec<Outcome>,
    /// In place of `results` when the days are read as asks.
    #[serde(default)]
    pub asks: Vec<Ask>,
}

#[derive(Debug, Deserialize)]
pub struct Outcome {
    pub session_id: String,
    pub title: String,
    /// The agent who owns the thread; `title` never contains it.
    #[serde(default)]
    pub agent_name: Option<String>,
    pub outcome: String,
    #[serde(default)]
    pub pr: Option<u64>,
}

#[derive(Debug, Default)]
pub struct Results {
    /// Days are read as asks.
    pub work: bool,
    /// Newest first, each with the cursor it was read at.
    pages: Vec<(Option<String>, Page)>,
    reading: Option<ReadDays>,
    /// The last read failed. What was shown stays; nothing is read until the page is opened again.
    pub failed: bool,
}

impl Results {
    pub fn read(&self, before: Option<String>) -> ReadDays {
        ReadDays {
            before,
            work: self.work,
        }
    }

    /// Days with something to show.
    pub fn days(&self) -> impl Iterator<Item = &Day> {
        self.pages
            .iter()
            .flat_map(|(_, page)| &page.days)
            .filter(|day| !day.projects.is_empty() || !day.open.is_empty())
    }

    pub fn loaded(&self) -> bool {
        !self.failed && !self.pages.is_empty()
    }

    /// More may still appear without anyone asking.
    pub fn settling(&self) -> bool {
        self.reading.is_some() || self.stale().is_some()
    }

    /// The first page with a day still being written.
    pub fn stale(&self) -> Option<ReadDays> {
        self.pages
            .iter()
            .find(|(_, page)| page.days.iter().any(|day| day.pending))
            .map(|(before, _)| self.read(before.clone()))
    }

    /// The page after the last one. Waits while a loaded day has nothing to show yet: its rows may
    /// be all the room there is.
    pub fn older(&self) -> Option<ReadDays> {
        let blank = |day: &Day| day.pending && day.projects.is_empty() && day.open.is_empty();
        if self
            .pages
            .iter()
            .any(|(_, page)| page.days.iter().any(blank))
        {
            return None;
        }
        let (_, last) = self.pages.last()?;
        last.next.clone().map(|next| self.read(Some(next)))
    }

    /// Claim the one read in flight.
    pub fn begin(&mut self, read: &ReadDays) -> bool {
        if self.reading.is_some() {
            return false;
        }
        self.failed = false;
        self.reading = Some(ReadDays {
            before: read.before.clone(),
            work: read.work,
        });
        true
    }

    pub fn finish(&mut self, reply: Result<Page, String>) {
        let Some(ReadDays { before, .. }) = self.reading.take() else {
            return;
        };
        let Ok(page) = reply else {
            self.failed = true;
            return;
        };
        let index = self
            .pages
            .iter()
            .position(|(known, _)| *known == before)
            .unwrap_or(self.pages.len());
        // Later pages hold only while they still continue this one.
        if self
            .pages
            .get(index + 1)
            .is_some_and(|(cursor, _)| *cursor != page.next)
        {
            self.pages.truncate(index + 1);
        }
        self.pages
            .splice(index..self.pages.len().min(index + 1), [(before, page)]);
    }

    /// The connection is gone and the read with it.
    pub fn disconnect(&mut self) {
        self.reading = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(days: &[(&str, bool, bool)], next: Option<&str>) -> Page {
        let days = days
            .iter()
            .map(|(label, pending, shown)| Day {
                label: (*label).into(),
                summary: String::new(),
                pending: *pending,
                projects: shown
                    .then(|| Project {
                        name: "Other".into(),
                        results: Vec::new(),
                        asks: Vec::new(),
                    })
                    .into_iter()
                    .collect(),
                open: Vec::new(),
                asked: 0,
                shipped: 0,
            })
            .collect();
        Page {
            days,
            next: next.map(Into::into),
        }
    }

    fn read(results: &mut Results, before: Option<&str>, reply: Page) {
        let read = results.read(before.map(Into::into));
        assert!(results.begin(&read));
        results.finish(Ok(reply));
    }

    fn labels(results: &Results) -> Vec<&str> {
        results.days().map(|day| day.label.as_str()).collect()
    }

    #[test]
    fn a_pending_page_is_read_again_and_blank_days_hold_older_ones_back() {
        let mut results = Results::default();
        read(
            &mut results,
            None,
            page(
                &[("Today", true, false), ("Yesterday", false, true)],
                Some("d5"),
            ),
        );
        assert_eq!(labels(&results), ["Yesterday"]);
        assert!(results.older().is_none());
        assert_eq!(results.stale().unwrap().before, None);
        read(
            &mut results,
            None,
            page(
                &[("Today", false, true), ("Yesterday", false, true)],
                Some("d5"),
            ),
        );
        assert_eq!(labels(&results), ["Today", "Yesterday"]);
        assert!(!results.settling());
        assert_eq!(results.older().unwrap().before.as_deref(), Some("d5"));
    }

    #[test]
    fn older_pages_append_and_are_dropped_when_an_earlier_page_moves() {
        let mut results = Results::default();
        read(&mut results, None, page(&[("a", false, true)], Some("d5")));
        read(&mut results, Some("d5"), page(&[("b", false, true)], None));
        assert_eq!(labels(&results), ["a", "b"]);
        assert!(results.older().is_none());
        read(&mut results, None, page(&[("a2", false, true)], Some("d5")));
        assert_eq!(labels(&results), ["a2", "b"]);
        read(&mut results, None, page(&[("a3", false, true)], Some("d6")));
        assert_eq!(labels(&results), ["a3"]);
    }

    #[test]
    fn a_day_with_only_open_asks_shows_and_says_so() {
        let mut results = Results::default();
        let reply = serde_json::json!({"days": [{"label": "Today", "summary": "", "pending": false, "projects": [],
            "open": [{"title": "Maps", "asked": "Save maps offline", "session_id": "s", "project_name": null}],
            "asked": 2, "shipped": 0}]});
        read(&mut results, None, serde_json::from_value(reply).unwrap());
        assert_eq!(
            results.days().next().unwrap().tally().as_deref(),
            Some("2 asked for · 1 still open")
        );
    }

    #[test]
    fn a_failed_read_keeps_what_was_shown() {
        let mut results = Results::default();
        read(&mut results, None, page(&[("a", false, true)], None));
        let again = results.read(None);
        assert!(
            results.begin(&again) && !results.begin(&again),
            "one read at a time"
        );
        results.finish(Err("gateway closed".into()));
        assert!(results.failed);
        assert_eq!(labels(&results), ["a"]);
    }
}
