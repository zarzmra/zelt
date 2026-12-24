//! Result merging: built-in providers, the plugin index and plugin answers are
//! combined, de-duplicated, re-scored and ranked before they reach the UI.

pub mod index;
pub mod provider;
pub mod scorer;

use crate::apps::AppCatalog;
use crate::clipboard::{self, ClipboardHistory};
use crate::plugin::protocol::Item;
use crate::plugin::QueryOutcome;
use index::Index;
use scorer::Scorer;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;

/// Upper bound on results sent to the frontend per query.
pub const MAX_RESULTS: usize = 30;
/// Score given to a plugin item that has none and does not fuzzy-match the
/// query (plugins decide relevance for the queries routed to them).
const DEFAULT_PLUGIN_SCORE: f64 = 0.5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Builtin,
    Plugin { id: String, name: String },
}

impl Source {
    pub fn label(&self) -> &str {
        match self {
            Source::Builtin => "launcher",
            Source::Plugin { name, .. } => name,
        }
    }
}

/// A ranked result as the host sees it. `id` is unique across sources; the
/// plugin's own item id is kept in `item.id` for `launcher.execute`.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: String,
    pub source: Source,
    pub score: f64,
    pub item: Item,
}

/// What the frontend receives. It never gets the action payload: activation
/// is looked up host-side by `id`, so the webview cannot forge an action.
#[derive(Debug, Clone, Serialize)]
pub struct ItemView {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: Option<String>,
    pub preview: Option<String>,
    pub score: f64,
    pub valid: bool,
    pub source: String,
    pub action: &'static str,
}

impl Candidate {
    pub fn view(&self) -> ItemView {
        ItemView {
            id: self.id.clone(),
            title: self.item.title.clone(),
            subtitle: self.item.subtitle.clone(),
            icon: self.item.icon.clone(),
            preview: self.item.preview.clone(),
            score: self.score,
            valid: self.item.is_valid(),
            source: self.source.label().to_owned(),
            action: self.item.action.kind(),
        }
    }
}

pub struct SearchEngine {
    index: Index,
    scorer: Scorer,
    apps: Arc<AppCatalog>,
    /// `None` when the user turned clipboard history off.
    history: Option<Arc<ClipboardHistory>>,
}

impl SearchEngine {
    /// An engine with no applications and no clipboard history.
    pub fn new(index: Index) -> Self {
        Self::with_builtins(index, Arc::default(), None)
    }

    pub fn with_builtins(
        index: Index,
        apps: Arc<AppCatalog>,
        history: Option<Arc<ClipboardHistory>>,
    ) -> Self {
        Self {
            index,
            scorer: Scorer::default(),
            apps,
            history,
        }
    }

    pub fn apps(&self) -> &Arc<AppCatalog> {
        &self.apps
    }

    /// True when a built-in answers `raw` alone. Such queries must not be sent
    /// to plugins.
    pub fn is_exclusive(&self, raw: &str) -> bool {
        self.history.is_some() && clipboard::parse_query(raw).is_some()
    }

    pub fn search(&self, raw: &str, plugin_results: Vec<QueryOutcome>) -> Vec<Candidate> {
        let query = raw.trim();
        if query.is_empty() {
            return Vec::new();
        }

        if let (Some(history), Some(filter)) = (&self.history, clipboard::parse_query(query)) {
            // Already ordered newest first.
            return history.search(filter);
        }

        let mut candidates = provider::candidates(query);
        candidates.extend(self.apps.search(query, &self.scorer));
        candidates.extend(self.index.search(query, &self.scorer));
        for outcome in plugin_results {
            let source = Source::Plugin {
                id: outcome.plugin_id.clone(),
                name: outcome.plugin_name,
            };
            for item in outcome.items {
                let score = item
                    .score
                    .map(|s| s.clamp(0.0, 1.0))
                    .or_else(|| self.scorer.score(query, &item.title))
                    .unwrap_or(DEFAULT_PLUGIN_SCORE);
                candidates.push(Candidate {
                    id: format!("{}::{}", outcome.plugin_id, item.id),
                    source: source.clone(),
                    score,
                    item,
                });
            }
        }

        let mut ranked = dedupe(candidates);
        ranked.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.item.title.cmp(&b.item.title))
                .then_with(|| a.id.cmp(&b.id))
        });
        ranked.truncate(MAX_RESULTS);
        ranked
    }
}

/// Collapses results that look the same to the user (same title and action),
/// keeping the highest-scored one.
fn dedupe(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut best: HashMap<(String, String), Candidate> = HashMap::new();
    for candidate in candidates {
        let action = serde_json::to_string(&candidate.item.action).unwrap_or_default();
        let key = (candidate.item.title.to_lowercase(), action);
        match best.get(&key) {
            Some(existing) if existing.score >= candidate.score => {}
            _ => {
                best.insert(key, candidate);
            }
        }
    }
    best.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::protocol::Action;

    fn item(id: &str, title: &str, score: Option<f64>, action: Action) -> Item {
        Item {
            id: id.into(),
            title: title.into(),
            subtitle: None,
            icon: None,
            preview: None,
            score,
            keywords: Vec::new(),
            action,
            valid: None,
        }
    }

    fn outcome(plugin: &str, items: Vec<Item>) -> QueryOutcome {
        QueryOutcome { plugin_id: plugin.into(), plugin_name: plugin.into(), items }
    }

    fn engine() -> SearchEngine {
        SearchEngine::new(Index::default())
    }

    #[test]
    fn empty_query_yields_nothing() {
        assert!(engine().search("   ", Vec::new()).is_empty());
    }

    #[test]
    fn results_are_ranked_by_score_and_ids_are_namespaced() {
        let results = engine().search(
            "= 1",
            vec![outcome(
                "calc",
                vec![
                    item("a", "low", Some(0.2), Action::None),
                    item("b", "high", Some(0.9), Action::None),
                ],
            )],
        );
        let titles: Vec<_> = results.iter().map(|c| c.item.title.as_str()).collect();
        assert_eq!(titles, ["high", "low"]);
        assert_eq!(results[0].id, "calc::b");
    }

    #[test]
    fn duplicates_keep_the_best_score() {
        let copy = Action::CopyText { value: "4".into() };
        let results = engine().search(
            "2+2",
            vec![
                outcome("one", vec![item("x", "2 + 2 = 4", Some(0.4), copy.clone())]),
                outcome("two", vec![item("y", "2 + 2 = 4", Some(0.8), copy)]),
            ],
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, "two::y");
    }

    #[test]
    fn missing_scores_are_filled_in_and_out_of_range_scores_clamped() {
        let results = engine().search(
            "zzz",
            vec![outcome(
                "p",
                vec![
                    item("a", "unrelated title", None, Action::None),
                    item("b", "huge", Some(7.0), Action::None),
                ],
            )],
        );
        let by_title = |t: &str| results.iter().find(|c| c.item.title == t).unwrap().score;
        assert_eq!(by_title("unrelated title"), DEFAULT_PLUGIN_SCORE);
        assert_eq!(by_title("huge"), 1.0);
    }

    #[test]
    fn clipboard_queries_are_exclusive_and_newest_first() {
        let history = Arc::new(ClipboardHistory::default());
        history.record("older".into());
        history.record("newer".into());
        let engine = SearchEngine::with_builtins(Index::default(), Arc::default(), Some(history));
        assert!(engine.is_exclusive("cb"));
        assert!(!engine.is_exclusive("cbx"));
        let other = vec![outcome("p", vec![item("a", "plugin row", Some(1.0), Action::None)])];
        let titles: Vec<_> = engine.search("clip", other).into_iter().map(|c| c.item.title).collect();
        assert_eq!(titles, ["newer", "older"]);
        assert!(!super::tests::engine().is_exclusive("cb"), "disabled history claims nothing");
    }

    #[test]
    fn view_hides_the_action_payload() {
        let candidate = Candidate {
            id: "p::a".into(),
            source: Source::Builtin,
            score: 0.5,
            item: item("a", "t", None, Action::CopyText { value: "secret".into() }),
        };
        let json = serde_json::to_string(&candidate.view()).unwrap();
        assert!(!json.contains("secret"));
        assert!(json.contains(r#""action":"copy_text""#));
    }
}
