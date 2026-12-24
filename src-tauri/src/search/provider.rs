//! Built-in providers: results the host produces itself, with no plugin.

use super::{Candidate, Source};
use crate::plugin::protocol::{Action, Item};
use crate::security::validate_http_url;

/// Offers to open the query in the browser when it is an http/https URL.
pub fn open_url(raw: &str) -> Option<Candidate> {
    let url = raw.trim();
    validate_http_url(url).ok()?;
    let id = format!("builtin:open_url:{url}");
    Some(Candidate {
        id: id.clone(),
        source: Source::Builtin,
        score: 0.95,
        item: Item {
            id,
            title: url.chars().take(200).collect(),
            subtitle: Some("Open in default browser".into()),
            icon: None,
            preview: None,
            score: Some(0.95),
            keywords: Vec::new(),
            action: Action::OpenUrl { url: url.to_owned() },
            valid: None,
        },
        command: None,
        wrap: false,
    })
}

/// All built-in candidates for `raw`.
pub fn candidates(raw: &str) -> Vec<Candidate> {
    open_url(raw).into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_produce_an_open_action() {
        let candidate = open_url("  https://example.com/path ").expect("valid URL");
        assert_eq!(candidate.item.action, Action::OpenUrl { url: "https://example.com/path".into() });
    }

    #[test]
    fn non_urls_and_other_schemes_are_ignored() {
        for query in ["calc", "file:///etc/passwd", "javascript:alert(1)", ""] {
            assert!(open_url(query).is_none(), "{query:?}");
        }
    }
}
