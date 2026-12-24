//! Built-in clipboard history: the last copied texts, kept in memory only.
//! Nothing is written to disk or sent to plugins.

use crate::plugin::protocol::{Action, Item};
use crate::search::{Candidate, Source};
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

pub const MAX_ENTRIES: usize = 25;
/// Larger texts are not recorded, to bound memory use.
pub const MAX_ENTRY_BYTES: usize = 64 * 1024;
const TRIGGERS: [&str; 2] = ["clip", "cb"];
const MAX_TITLE_CHARS: usize = 100;

/// The filter text if `query` asks for the history (`clip`, `cb`, `cb foo`).
pub fn parse_query(query: &str) -> Option<&str> {
    let query = query.trim();
    let (word, rest) = query.split_once(char::is_whitespace).unwrap_or((query, ""));
    TRIGGERS
        .iter()
        .any(|t| word.eq_ignore_ascii_case(t))
        .then(|| rest.trim())
}

/// Newest first.
#[derive(Default)]
pub struct ClipboardHistory {
    entries: Mutex<VecDeque<String>>,
}

impl ClipboardHistory {
    fn lock(&self) -> MutexGuard<'_, VecDeque<String>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Remembers `text`, moving it to the front if already present.
    pub fn record(&self, text: String) {
        if text.trim().is_empty() || text.len() > MAX_ENTRY_BYTES {
            return;
        }
        let mut entries = self.lock();
        if entries.front() == Some(&text) {
            return;
        }
        entries.retain(|entry| *entry != text);
        entries.push_front(text);
        entries.truncate(MAX_ENTRIES);
    }

    /// Entries containing `filter`, ignoring case. When there are none, a
    /// single row that says so.
    pub fn search(&self, filter: &str) -> Vec<Candidate> {
        let needle = filter.to_lowercase();
        let found: Vec<Candidate> = self
            .lock()
            .iter()
            .filter(|text| text.to_lowercase().contains(&needle))
            .enumerate()
            .map(|(index, text)| {
                let action = Action::CopyText {
                    value: text.clone(),
                };
                // Descending scores keep the newest first.
                let score = 0.99 - index as f64 * 0.001;
                candidate(index, title(text), describe(text), score, action)
            })
            .collect();
        if !found.is_empty() {
            return found;
        }
        let message = if needle.is_empty() {
            "Clipboard history is empty"
        } else {
            "No matching clipboard entries"
        };
        let hint = "Text you copy while Zelt runs appears here";
        vec![candidate(0, message.into(), hint.into(), 0.99, Action::None)]
    }
}

fn candidate(index: usize, title: String, subtitle: String, score: f64, action: Action) -> Candidate {
    let id = format!("clipboard:{index}");
    Candidate {
        id: id.clone(),
        source: Source::Builtin,
        score,
        item: Item {
            id,
            title,
            subtitle: Some(subtitle),
            icon: None,
            preview: None,
            score: Some(score),
            keywords: Vec::new(),
            action,
            valid: None,
        },
        command: None,
        wrap: false,
    }
}

/// The first non-blank line with runs of whitespace collapsed.
fn title(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    let words: Vec<&str> = line.split_whitespace().collect();
    words.join(" ").chars().take(MAX_TITLE_CHARS).collect()
}

fn describe(text: &str) -> String {
    let lines = text.lines().count();
    let chars = text.chars().count();
    let size = match (lines, chars) {
        (0 | 1, 1) => "1 character".to_owned(),
        (0 | 1, n) => format!("{n} characters"),
        (lines, n) => format!("{lines} lines, {n} characters"),
    };
    format!("{size} · press Enter to copy")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(history: &ClipboardHistory, filter: &str) -> Vec<String> {
        history
            .search(filter)
            .into_iter()
            .filter_map(|c| match c.item.action {
                Action::CopyText { value } => Some(value),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn only_the_trigger_words_ask_for_history() {
        assert_eq!(parse_query("clip"), Some(""));
        assert_eq!(parse_query(" CB  foo bar "), Some("foo bar"));
        for other in ["cli", "clipboard", "cbfoo", "my cb", ""] {
            assert_eq!(parse_query(other), None, "{other:?}");
        }
    }

    #[test]
    fn keeps_the_newest_25_without_duplicates() {
        let history = ClipboardHistory::default();
        for i in 0..30 {
            history.record(format!("entry {i}"));
        }
        history.record("entry 10".into());
        let all = values(&history, "");
        assert_eq!(all.len(), MAX_ENTRIES);
        assert_eq!(all[..2], ["entry 10", "entry 29"]);
        assert_eq!(all.iter().filter(|v| *v == "entry 10").count(), 1);
    }

    #[test]
    fn blank_and_oversized_texts_are_ignored() {
        let history = ClipboardHistory::default();
        history.record("  \n ".into());
        history.record("x".repeat(MAX_ENTRY_BYTES + 1));
        assert!(values(&history, "").is_empty());
        let empty = history.search("");
        assert_eq!(empty[0].item.title, "Clipboard history is empty");
        assert_eq!(empty[0].item.action, Action::None);
    }

    #[test]
    fn filtering_keeps_full_text_and_summarizes_it() {
        let history = ClipboardHistory::default();
        history.record("\n  Hello   World \nsecond".into());
        history.record("other".into());
        assert_eq!(values(&history, "hello"), ["\n  Hello   World \nsecond"]);
        let item = &history.search("world")[0].item;
        assert_eq!(item.title, "Hello World");
        assert!(item.subtitle.as_deref().unwrap().starts_with("3 lines"));
    }
}
