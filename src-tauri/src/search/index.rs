//! In-memory index of installed plugins, so typing a plugin's name or keyword
//! tells the user which trigger to use. Built once at startup from the
//! validated manifests (SPEC 10: no preloading of plugin processes).

use super::scorer::Scorer;
use super::{Candidate, Source};
use crate::plugin::manifest::LoadedPlugin;
use crate::plugin::protocol::{Action, Item};

struct IndexEntry {
    plugin_id: String,
    name: String,
    subtitle: String,
    /// Texts the query is matched against: name first, then keywords.
    haystack: Vec<String>,
}

#[derive(Default)]
pub struct Index {
    entries: Vec<IndexEntry>,
}

impl Index {
    pub fn from_plugins(plugins: &[LoadedPlugin]) -> Self {
        let entries = plugins
            .iter()
            .map(|plugin| {
                let manifest = &plugin.manifest;
                let usage = if manifest.triggers.is_empty() {
                    "answers every query".to_owned()
                } else {
                    format!("type {} to use", manifest.triggers.join(" or "))
                };
                let subtitle = match &manifest.description {
                    Some(description) => format!("Plugin · {usage} · {description}"),
                    None => format!("Plugin · {usage}"),
                };
                let mut haystack = vec![manifest.name.clone()];
                haystack.extend(manifest.keywords.iter().cloned());
                haystack.extend(manifest.triggers.iter().cloned());
                IndexEntry {
                    plugin_id: manifest.id.clone(),
                    name: manifest.name.clone(),
                    subtitle,
                    haystack,
                }
            })
            .collect();
        Self { entries }
    }

    pub fn search(&self, query: &str, scorer: &Scorer) -> Vec<Candidate> {
        self.entries
            .iter()
            .filter_map(|entry| {
                let score = scorer.best(query, entry.haystack.iter().map(String::as_str))?;
                Some(Candidate {
                    id: format!("index:{}", entry.plugin_id),
                    source: Source::Builtin,
                    score,
                    item: Item {
                        id: format!("index:{}", entry.plugin_id),
                        title: entry.name.clone(),
                        subtitle: Some(entry.subtitle.clone()),
                        icon: None,
                        preview: None,
                        score: Some(score),
                        keywords: Vec::new(),
                        action: Action::None,
                        valid: None,
                    },
                    command: None,
                    wrap: false,
                })
            })
            .collect()
    }
}
