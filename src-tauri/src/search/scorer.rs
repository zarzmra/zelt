//! Fuzzy scoring. Raw matcher scores are mapped into (0, 1) so they can be
//! compared with the 0.0–1.0 scores plugins report.

use fuzzy_matcher::skim::SkimMatcherV2;
use fuzzy_matcher::FuzzyMatcher;

pub struct Scorer {
    matcher: SkimMatcherV2,
}

impl Default for Scorer {
    fn default() -> Self {
        Self {
            matcher: SkimMatcherV2::default().smart_case(),
        }
    }
}

impl Scorer {
    /// Scores how well `query` matches `text`, or `None` if it does not match.
    pub fn score(&self, query: &str, text: &str) -> Option<f64> {
        let raw = self.matcher.fuzzy_match(text, query)?;
        let raw = raw.max(0) as f64;
        Some(raw / (raw + 50.0))
    }

    /// Best score of `query` against any of `texts`.
    pub fn best<'a>(&self, query: &str, texts: impl IntoIterator<Item = &'a str>) -> Option<f64> {
        texts
            .into_iter()
            .filter_map(|text| self.score(query, text))
            .max_by(f64::total_cmp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_subsequences_and_ranks_tighter_matches_higher() {
        let scorer = Scorer::default();
        let exact = scorer.score("calc", "Calculator").unwrap();
        let loose = scorer.score("clr", "Calculator").unwrap();
        assert!(exact > loose);
        assert!(scorer.score("xyz", "Calculator").is_none());
        assert!((0.0..1.0).contains(&exact));
    }

    #[test]
    fn best_picks_the_highest() {
        let scorer = Scorer::default();
        let best = scorer.best("math", ["Calculator", "math", "evaluate"]).unwrap();
        assert_eq!(Some(best), scorer.score("math", "math"));
        assert!(scorer.best("zzz", ["a", "b"]).is_none());
    }
}
