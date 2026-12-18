//! Usage statistics of one session (the page stays open, nothing is stored or sent anywhere): how many texts and
//! sentences were processed, how many changes each rule made, and which preset was used most.

use crate::engine::Outcome;
use regex::Regex;
use std::{collections::BTreeMap, sync::LazyLock};

/// The end of a sentence: one or more of «.», «!», «?», «…» (a closing quote or bracket may follow), then a space,
/// a line break, or the end of the text. Abbreviations such as «т. е.» are counted too: an estimate, not a parse.
static SENTENCE_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.!?…]+[»“”)]*(?:\s|$)").expect("valid regex"));

/// The number of sentences in a text, estimated by its sentence ends; a text without a final full stop still has one.
pub fn count_sentences(text: &str) -> usize {
    let ends = SENTENCE_END.find_iter(text).count();
    // A trailing piece of text after the last sentence end (or a text with none) is one more sentence.
    let tail = SENTENCE_END.find_iter(text).last().map_or(text, |m| &text[m.end()..]);
    ends + usize::from(tail.chars().any(char::is_alphanumeric))
}

/// The statistics gathered since the page was opened.
#[derive(Clone, Debug, Default)]
pub struct SessionStats {
    pub texts: u64,
    pub sentences: usize,
    /// Changes and flagged places per rule: (title, count), by rule id.
    pub rules: BTreeMap<&'static str, (&'static str, usize)>,
    /// How often each preset was in force when a text was processed (`None`: a hand-made combination).
    pub presets: BTreeMap<Option<String>, u64>,
}

impl SessionStats {
    /// Take one processed text into account.
    pub fn record(&mut self, input: &str, outcome: &Outcome, preset: Option<&str>) {
        self.texts += 1;
        self.sentences += count_sentences(input);
        for count in &outcome.counts {
            self.rules.entry(count.id).or_insert((count.title, 0)).1 += count.n;
        }
        *self.presets.entry(preset.map(str::to_owned)).or_default() += 1;
    }

    /// The `n` rules that fired most often, most frequent first (ties in rule order of their ids): (id, Russian title,
    /// count). The page shows the title of its own language, found by the id.
    pub fn top_rules(&self, n: usize) -> Vec<(&'static str, &'static str, usize)> {
        let mut all: Vec<(&'static str, &'static str, usize)> =
            self.rules.iter().map(|(&id, &(title, count))| (id, title, count)).collect();
        all.sort_by_key(|&(_, _, count)| std::cmp::Reverse(count));
        all.truncate(n);
        all
    }

    /// The total of changes and flagged places of all rules.
    pub fn changes(&self) -> usize {
        self.rules.values().map(|(_, n)| n).sum()
    }

    /// The preset used most often: `None` before the first text, `Some(None)` for a hand-made combination of
    /// checkboxes, otherwise `Some(Some(id))`. The wording of the summary line belongs to the page (`msg.stats*`).
    pub fn favourite_preset(&self) -> Option<Option<&str>> {
        let (preset, _) = self.presets.iter().max_by_key(|(_, uses)| **uses)?;
        Some(preset.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::typograph, settings::Settings};

    #[test]
    fn sentences_are_counted_by_their_ends() {
        assert_eq!(count_sentences("Раз. Два! Три?.. Четыре…"), 4);
        assert_eq!(count_sentences("Без точки в конце"), 1);
        assert_eq!(count_sentences("«Цитата.» Потом (скобка.) И всё"), 3);
        assert_eq!(count_sentences(""), 0);
        assert_eq!(count_sentences("Версия 1.5 вышла."), 1);
    }

    #[test]
    fn session_statistics_accumulate() {
        let mut stats = SessionStats::default();
        assert_eq!(stats.favourite_preset(), None);
        let settings = Settings::default();
        let text = "Он - врач. Она - тоже \"врач\".";
        stats.record(text, &typograph(text, &settings), settings.preset.as_deref());
        stats.record(text, &typograph(text, &settings), None);
        stats.record(text, &typograph(text, &settings), settings.preset.as_deref());
        assert_eq!((stats.texts, stats.sentences), (3, 6));
        // The quotes rule replaced two quotes in each of the three texts.
        assert!(stats.rules.get("quotes").is_some_and(|(_, n)| *n == 6));
        assert!(stats.top_rules(1)[0].2 >= 6);
        assert_eq!(stats.changes(), stats.rules.values().map(|(_, n)| n).sum::<usize>());
        assert_eq!(stats.favourite_preset(), Some(Some("proof")));
        // A hand-made combination used most is reported as such.
        let mut own = SessionStats::default();
        own.record("а", &typograph("а", &settings), None);
        assert_eq!(own.favourite_preset(), Some(None));
    }
}
