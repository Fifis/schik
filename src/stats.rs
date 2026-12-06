//! Usage statistics of one session (the page stays open, nothing is stored or sent anywhere): how many texts and
//! sentences were processed, how many changes each rule made, and which preset was used most.

use crate::{engine::Outcome, rules::PRESETS};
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

    /// The `n` rules that fired most often, most frequent first (ties in rule order of their ids).
    pub fn top_rules(&self, n: usize) -> Vec<(&'static str, usize)> {
        let mut all: Vec<(&'static str, usize)> = self.rules.values().copied().collect();
        all.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        all.truncate(n);
        all
    }

    /// The preset used most often, by its button label («3. Корректура и пунктуация»), or «свой набор флажков».
    pub fn favourite_preset(&self) -> Option<String> {
        let (preset, _) = self.presets.iter().max_by_key(|(_, uses)| **uses)?;
        Some(match preset.as_deref().and_then(|id| PRESETS.iter().find(|p| p.id == id)) {
            Some(p) => format!("{}. {}", p.number, p.label),
            None => "свой набор флажков".to_owned(),
        })
    }

    /// One line for the report: texts, sentences, changes, the three most frequent rules, the favourite preset.
    pub fn summary(&self) -> String {
        let changes: usize = self.rules.values().map(|(_, n)| n).sum();
        let top: Vec<String> = self.top_rules(3).iter().map(|(title, n)| format!("{title} ×{n}")).collect();
        let mut line = format!(
            "За сессию: текстов — {}, предложений — {}, замен и пометок — {changes}.",
            self.texts, self.sentences
        );
        if !top.is_empty() {
            line.push_str(&format!(" Чаще всего: {}.", top.join("; ")));
        }
        if let Some(preset) = self.favourite_preset() {
            line.push_str(&format!(" Любимая предустановка: {preset}."));
        }
        line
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
        assert!(stats.top_rules(1)[0].1 >= 6);
        assert_eq!(stats.favourite_preset().as_deref(), Some("3. Корректура и пунктуация"));
        let summary = stats.summary();
        assert!(summary.starts_with("За сессию: текстов — 3, предложений — 6"), "{summary}");
        assert!(summary.contains("Любимая предустановка: 3."), "{summary}");
        // A hand-made combination used most is named as such.
        let mut own = SessionStats::default();
        own.record("а", &typograph("а", &settings), None);
        assert_eq!(own.favourite_preset().as_deref(), Some("свой набор флажков"));
    }
}
