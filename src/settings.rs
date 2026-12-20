//! The in-memory settings: formats, the active preset, and every rule's checkbox state with its preset membership.
//! They live in a variable of the page for the whole session and can be saved to and loaded from a JSON file.
//!
//! Example of the JSON:
//! ```json
//! { "input_format": "plain", "output_format": "html", "preset": "proof",
//!   "rules": [ { "name": "nbsp_ne_ni", "enabled": true, "presets": ["spaces", "punct", "proof", "strict"] } ] }
//! ```
//! A rule may carry an optional `params` object for future extra values (lists of suspicious characters and so on).

use crate::{
    formats::{Format, Preamble},
    rules::{AMERICAN_RULES, AUTO_RULES, Auto, BRITISH_RULES, DEFAULT_PRESET, NOT_IN_LATEX_OUTPUT, PRESETS, RULES},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// One checkbox: its rule name, whether it is ticked, which presets tick it, and optional extra parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RuleSetting {
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub presets: Vec<String>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, Value>,
}

/// What the rules may do with spaces: the three radio buttons at the top of the «Пробелы» group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceMode {
    /// «Удалить лишние пробелы»: the rules work as usual (presets 1–5).
    #[default]
    Clean,
    /// «Не трогать существующие продвинутые пробелы»: no replacement may remove or change a no-break, narrow, thin, or
    /// any other special space already in the text; ordinary spaces are processed and new no-break spaces are put.
    KeepSpecial,
    /// «Не трогать любые пробелы»: no replacement may remove, add, or change any whitespace at all (preset 0); the
    /// rules of the space class are skipped altogether.
    KeepAll,
}

impl SpaceMode {
    /// All modes in radio-button order.
    pub const ALL: [Self; 3] = [Self::Clean, Self::KeepSpecial, Self::KeepAll];

    /// The key used in the JSON and in the radio buttons' `value`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::KeepSpecial => "keep_special",
            Self::KeepAll => "keep_all",
        }
    }

    /// The label of the radio button.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Clean => "Удалить лишние пробелы",
            Self::KeepSpecial => "Не трогать существующие продвинутые пробелы",
            Self::KeepAll => "Не трогать любые пробелы",
        }
    }

    /// Parse a key; unknown keys give `None`.
    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str() == key)
    }

    /// The mode a preset selects: preset 0 (conversion only) touches no spaces, all others clean them.
    pub fn of_preset(preset: &str) -> Self {
        if preset == "convert" { Self::KeepAll } else { Self::Clean }
    }

    /// Whether this mode switches a rule off entirely, whatever its checkbox says (the page greys such checkboxes
    /// out): with `KeepAll` every replacing rule of the space class, with `KeepSpecial` the rule that resets the
    /// special spaces. Flags change nothing and always stay.
    pub fn disables(self, rule: &crate::rules::Rule) -> bool {
        use crate::rules::{ChangeClass, Kind};
        match self {
            Self::Clean => false,
            Self::KeepSpecial => rule.id == "reset_special_spaces",
            Self::KeepAll => rule.class == ChangeClass::Space && matches!(rule.kind, Kind::Replace | Kind::Ambiguous),
        }
    }
}

/// The variety of English whose conventions the English rules follow: the two radio buttons above the presets on
/// the English page. British: a spaced en dash («word – word», LaTeX `word~-- word`) and logical punctuation at a
/// closing quotation mark (offered, since only the author knows what belongs to the quotation); American: a closed em
/// dash («word—word», LaTeX `word---word`) and full stops and commas always inside the quotation marks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnglishVariety {
    #[default]
    British,
    American,
}

impl EnglishVariety {
    /// The key used in the JSON and in the radio buttons' `value`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::British => "british",
            Self::American => "american",
        }
    }

    /// Parse a key; unknown keys give `None`.
    pub fn parse(key: &str) -> Option<Self> {
        [Self::British, Self::American].into_iter().find(|v| v.as_str() == key)
    }

    /// Whether this variety switches a rule off entirely: the rules written for the other variety (see
    /// `rules::BRITISH_RULES` and `rules::AMERICAN_RULES`). The page greys them out, keeping their ticks.
    pub fn disables(self, rule: &crate::rules::Rule) -> bool {
        match self {
            Self::British => AMERICAN_RULES.contains(&rule.id),
            Self::American => BRITISH_RULES.contains(&rule.id),
        }
    }
}

/// The serde default of the options that are on unless a settings file says otherwise (`sentence_double_space`).
const fn enabled_by_default() -> bool {
    true
}

/// The locale assumed when none is set (the command-line filter, the tests): Russian, the language whose texts the
/// golden fixtures and the filter's users have. Without it the rules of every language would run on one text.
pub const DEFAULT_LOCALE: &str = "ru";

/// Everything the user can set on the page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub input_format: Format,
    #[serde(default)]
    pub output_format: Format,
    #[serde(default)]
    pub preset: Option<String>,
    /// How ambiguous rules behave: `false` shows the original and only marks the place, `true` applies the
    /// replacement and still marks it, so that the user can revert it with a click.
    #[serde(default)]
    pub aggressive: bool,
    /// What to do with the preamble of a LaTeX document when the output is LaTeX.
    #[serde(default)]
    pub latex_preamble: Preamble,
    /// What the rules may do with spaces (see `SpaceMode`).
    #[serde(default)]
    pub space_mode: SpaceMode,
    /// LaTeX environments whose content no rule may touch, as the user typed them: names separated by commas or
    /// spaces, e.g. «tabular, array, longtable» (see `rules::latex_environments_step`).
    #[serde(default)]
    pub latex_protected_envs: String,
    /// British or American conventions for the English rules (see `EnglishVariety`).
    #[serde(default)]
    pub english_variety: EnglishVariety,
    /// Two spaces between English sentences: the checkbox under the variety of English. Unticked, it switches the
    /// rule `sentence_spacing` off whatever the rule's own checkbox says, and the spaces between sentences are merged
    /// into one like any others (Bringhurst 2.1.4). A file written before the option existed loads with it on.
    #[serde(default = "enabled_by_default")]
    pub sentence_double_space: bool,
    #[serde(default)]
    pub rules: Vec<RuleSetting>,
    /// The interface locale of the page («ru», «uk», «en», «fr», or «int»): rules that do not serve it (see
    /// `rules::Scope`) are neither shown nor run, whatever a preset or a settings file ticks. `None`, as in the
    /// command-line filter (unless `--lang` is given) and the tests, stands for `DEFAULT_LOCALE`. The page sets it;
    /// it is not saved with the settings.
    #[serde(skip)]
    pub locale: Option<String>,
}

impl Default for Settings {
    /// All rules of the registry, with their built-in preset lists, and the default preset applied.
    fn default() -> Self {
        let rules = RULES
            .iter()
            .map(|r| RuleSetting {
                name: r.id.to_owned(),
                enabled: false,
                presets: r.presets.iter().map(|p| (*p).to_owned()).collect(),
                params: Map::new(),
            })
            .collect();
        let mut settings = Self {
            input_format: Format::Plain,
            output_format: Format::Plain,
            preset: None,
            aggressive: false,
            latex_preamble: Preamble::Keep,
            space_mode: SpaceMode::Clean,
            latex_protected_envs: String::new(),
            english_variety: EnglishVariety::British,
            sentence_double_space: true,
            rules,
            locale: None,
        };
        settings.apply_preset(DEFAULT_PRESET);
        settings.sync_auto_rules();
        settings
    }
}

impl Settings {
    /// Tick exactly the rules whose preset list contains `preset`, and select the preset's space mode. Automatic
    /// rules (`AUTO_RULES`) depend on the input format, not on the preset, and are left as they are.
    pub fn apply_preset(&mut self, preset: &str) {
        for rule in self.rules.iter_mut().filter(|r| !is_auto(&r.name)) {
            rule.enabled = rule.presets.iter().any(|p| p == preset);
        }
        self.space_mode = SpaceMode::of_preset(preset);
        self.preset = Some(preset.to_owned());
    }

    /// The preset whose checkbox combination and space mode coincide with the current ones, if any (automatic rules
    /// ignored).
    pub fn matching_preset(&self) -> Option<String> {
        PRESETS
            .iter()
            .find(|p| {
                self.space_mode == SpaceMode::of_preset(p.id)
                    && self.rules.iter().filter(|r| !is_auto(&r.name)).all(|r| r.enabled == r.presets.iter().any(|x| x == p.id))
            })
            .map(|p| p.id.to_owned())
    }

    /// Whether a rule takes part in a run: ticked, and not switched off by the space mode.
    pub fn is_active(&self, rule: &crate::rules::Rule) -> bool {
        self.is_enabled(rule.id) && !self.suppresses(rule)
    }

    /// Whether the other settings switch a rule off whatever its checkbox says (the page greys it out, keeping the
    /// tick): the space mode (see `SpaceMode::disables`), the variety of English (see `EnglishVariety::disables`), the
    /// option of two spaces between sentences (`sentence_double_space`), an
    /// input other than LaTeX for the checks of LaTeX syntax, LaTeX output for the rules that have nothing to do there
    /// (`rules::NOT_IN_LATEX_OUTPUT`), and a locale the rule does not serve (such a rule has no checkbox at all).
    pub fn suppresses(&self, rule: &crate::rules::Rule) -> bool {
        self.space_mode.disables(rule)
            || self.english_variety.disables(rule)
            || (rule.id == "sentence_spacing" && !self.sentence_double_space)
            || (rule.group == crate::rules::G_LATEX_SYNTAX && self.input_format != Format::Latex)
            || (self.output_format == Format::Latex && NOT_IN_LATEX_OUTPUT.contains(&rule.id))
            || !self.serves(rule)
    }

    /// Whether the rule serves the page's locale, or `DEFAULT_LOCALE` when none is set.
    pub fn serves(&self, rule: &crate::rules::Rule) -> bool {
        rule.scope.serves(self.locale.as_deref().unwrap_or(DEFAULT_LOCALE))
    }

    /// Set the automatic rules from the formats:
    /// * LaTeX input: the protection of babel macros (`",`, `"=`, `"---` …), formulae, commands, and comments, which
    ///   exist only in LaTeX (in plain text `"Привет",мир` is an ordinary quotation needing a space after the comma);
    /// * HTML input: the protection of tags, comments, scripts, and code;
    /// * Markdown input: the protection of code, link addresses, inline HTML, formulae, and the markup characters;
    /// * LaTeX output: the babel dashes, ellipsis macros, breakable hyphens, and the warning about «₽».
    pub fn sync_auto_rules(&mut self) {
        for (id, condition) in AUTO_RULES {
            let on = match condition {
                Auto::LatexInput => self.input_format == Format::Latex,
                Auto::HtmlInput => self.input_format == Format::Html,
                Auto::MarkdownInput => self.input_format == Format::Markdown,
                Auto::LatexOutput => self.output_format == Format::Latex,
            };
            self.set_enabled(id, on);
        }
    }

    /// The setting of one rule.
    pub fn rule(&self, id: &str) -> Option<&RuleSetting> {
        self.rules.iter().find(|r| r.name == id)
    }

    /// Whether a rule is ticked.
    pub fn is_enabled(&self, id: &str) -> bool {
        self.rule(id).is_some_and(|r| r.enabled)
    }

    /// Tick or untick a rule; unknown names are ignored.
    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        if let Some(rule) = self.rules.iter_mut().find(|r| r.name == id) {
            rule.enabled = enabled;
        }
    }

    /// Pretty-printed JSON for saving.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("settings are always serialisable")
    }

    /// Load JSON and merge it over the defaults: rules missing from the file keep their defaults, unknown rules and
    /// presets are reported as warnings. A file holding only a preset (no rules) applies that preset.
    pub fn from_json(json: &str) -> Result<(Self, Vec<Notice>), Notice> {
        let imported: Self = serde_json::from_str(json).map_err(|e| {
            Notice::new("settings.invalid_json", vec![("error", e.to_string())], format!("Ошибка JSON: {e}"))
        })?;
        let mut merged = Self::default();
        let mut warnings = Vec::new();
        merged.input_format = imported.input_format;
        merged.output_format = imported.output_format;
        merged.aggressive = imported.aggressive;
        merged.latex_preamble = imported.latex_preamble;
        merged.latex_protected_envs = imported.latex_protected_envs;
        merged.english_variety = imported.english_variety;
        merged.sentence_double_space = imported.sentence_double_space;
        merged.sync_auto_rules();

        // Without rules the file is just a preset choice (which brings its own space mode).
        if imported.rules.is_empty() {
            if let Some(preset) = &imported.preset {
                merged.apply_preset(preset);
            }
            return Ok((merged, warnings));
        }
        merged.space_mode = imported.space_mode;

        // Replace the default entry of every known rule by the imported one.
        for rule in imported.rules {
            for preset in rule.presets.iter().filter(|p| !PRESETS.iter().any(|k| k.id == p.as_str())) {
                let text = format!("Правило «{}»: неизвестная предустановка «{preset}»", rule.name);
                let params = vec![("rule", rule.name.clone()), ("preset", preset.clone())];
                warnings.push(Notice::new("settings.unknown_preset", params, text));
            }
            match merged.rules.iter_mut().find(|m| m.name == rule.name) {
                Some(slot) => *slot = rule,
                None => {
                    let text = format!("Неизвестное правило «{}» пропущено", rule.name);
                    warnings.push(Notice::new("settings.unknown_rule", vec![("rule", rule.name.clone())], text));
                }
            }
        }
        merged.preset = merged.matching_preset();
        Ok((merged, warnings))
    }
}

/// A warning or error about a settings file: a stable code with its parameters, which the page words from its
/// catalogue (`msg.notice.<code>`), and the Russian text, shown where the catalogue has no wording. Every code is
/// listed in `NOTICE_CODES`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub code: &'static str,
    pub params: Vec<(&'static str, String)>,
    pub text: String,
}

/// Every notice code: `settings.invalid_json` (`error`, the parser's English message), `settings.unknown_preset`
/// (`rule`, `preset`), and `settings.unknown_rule` (`rule`).
pub const NOTICE_CODES: [&str; 3] = ["settings.invalid_json", "settings.unknown_preset", "settings.unknown_rule"];

impl Notice {
    fn new(code: &'static str, params: Vec<(&'static str, String)>, text: String) -> Self {
        Self { code, params, text }
    }
}

/// Whether a rule is switched by the input format rather than by presets.
fn is_auto(name: &str) -> bool {
    AUTO_RULES.iter().any(|(id, _)| *id == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page runs only the rules serving its locale, whatever the preset ticks; the settings file does not keep the
    /// locale, and without one (the command-line filter, the tests) the Russian rules run.
    #[test]
    fn the_page_locale_suppresses_the_rules_of_other_languages() {
        // (rule, scope, pages that run it): Russian lexis, a Cyrillic convention, and an international rule.
        let cases = [
            ("nbsp_prepositions", crate::rules::Scope::Russian, &["ru"][..]),
            ("space_after_punct", crate::rules::Scope::International, &["ru", "uk", "en", "fr", "int"][..]),
            ("space_before_punct", crate::rules::Scope::Pages(&["ru", "uk"]), &["ru", "uk"][..]),
            ("minus_sign", crate::rules::Scope::International, &["ru", "uk", "en", "fr", "int"][..]),
            ("sentence_spacing", crate::rules::Scope::English, &["en"][..]),
            ("nested_quotes_space", crate::rules::Scope::Latin, &["en", "fr"][..]),
        ];
        let mut s = Settings::default();
        s.apply_preset("paranoia");
        for (id, scope, pages) in cases {
            let rule = crate::rules::rule_by_id(id).unwrap();
            assert_eq!(rule.scope, scope, "{id}");
            s.locale = None;
            assert_eq!(s.is_active(rule), pages.contains(&DEFAULT_LOCALE), "{id} without a locale");
            for locale in ["ru", "uk", "en", "fr", "int"] {
                s.locale = Some(locale.to_owned());
                assert_eq!(s.is_active(rule), pages.contains(&locale), "{id} on the {locale} page");
                assert!(s.is_enabled(id), "{id} keeps its tick on the {locale} page");
            }
        }
        assert!(!s.to_json().contains("locale"));
        // The International page keeps the protections, so that no rule of its own touches a URL or a LaTeX command.
        let mut protections = crate::rules::RULES.iter().filter(|r| r.kind == crate::rules::Kind::Protect);
        assert!(protections.all(|r| r.scope.serves("int")));
    }

    /// The checks of LaTeX syntax work on LaTeX input only: for plain text and HTML they are suppressed, ticked or not.
    #[test]
    fn latex_syntax_rules_need_latex_input() {
        let rule = crate::rules::rule_by_id("latex_display_dollars").unwrap();
        let mut s = Settings::default();
        s.apply_preset("proof");
        assert!(s.is_enabled(rule.id) && s.suppresses(rule) && !s.is_active(rule));
        s.input_format = Format::Latex;
        assert!(!s.suppresses(rule) && s.is_active(rule));
        assert!(!s.suppresses(crate::rules::rule_by_id("quotes").unwrap()));
    }

    /// Space modes: keys, labels, the mode each preset selects, which rules a mode switches off, and the JSON.
    #[test]
    fn space_modes_follow_presets_and_switch_rules_off() {
        use crate::rules::rule_by_id;
        for mode in SpaceMode::ALL {
            assert_eq!(SpaceMode::parse(mode.as_str()), Some(mode));
            assert!(!mode.label().is_empty());
        }
        assert_eq!(SpaceMode::parse("nonsense"), None);
        assert_eq!(SpaceMode::of_preset("convert"), SpaceMode::KeepAll);
        assert_eq!(SpaceMode::of_preset("proof"), SpaceMode::Clean);
        let rule = |id| rule_by_id(id).unwrap();
        assert!(SpaceMode::KeepAll.disables(rule("merge_spaces")) && !SpaceMode::KeepAll.disables(rule("quotes")));
        assert!(!SpaceMode::KeepAll.disables(rule("mixed_scripts")), "flags change nothing and always stay");
        assert!(SpaceMode::KeepSpecial.disables(rule("reset_special_spaces")));
        assert!(!SpaceMode::KeepSpecial.disables(rule("merge_spaces")));
        assert!(!SpaceMode::Clean.disables(rule("merge_spaces")));
        // Presets set the mode; a ticked rule that the mode switches off is enabled but not active.
        let mut s = Settings::default();
        s.apply_preset("convert");
        assert_eq!((s.space_mode, s.matching_preset().as_deref()), (SpaceMode::KeepAll, Some("convert")));
        s.apply_preset("proof");
        assert_eq!(s.space_mode, SpaceMode::Clean);
        s.space_mode = SpaceMode::KeepAll;
        assert!(s.is_enabled("merge_spaces") && !s.is_active(rule("merge_spaces")));
        assert_eq!(s.matching_preset(), None, "the proof preset cleans spaces");
        // The mode, the protected LaTeX environments, and the variety of English survive saving and loading; a file
        // written before the variety existed loads as British.
        s.space_mode = SpaceMode::KeepSpecial;
        s.latex_protected_envs = "tabular, array".to_owned();
        s.english_variety = EnglishVariety::American;
        let (back, _) = Settings::from_json(&s.to_json()).unwrap();
        assert_eq!((back.space_mode, back.latex_protected_envs.as_str()), (SpaceMode::KeepSpecial, "tabular, array"));
        assert_eq!(back.english_variety, EnglishVariety::American);
        assert!(s.to_json().contains("\"english_variety\": \"american\""));
        let (old, _) = Settings::from_json(r#"{ "preset": "proof" }"#).unwrap();
        assert_eq!(old.english_variety, EnglishVariety::British);
        // Two spaces between sentences: on by default and in old files; off, the rule is switched off (greyed out)
        // but keeps its tick, and the choice survives saving and loading.
        assert!(old.sentence_double_space && Settings::default().sentence_double_space);
        s.locale = Some("en".to_owned());
        assert!(s.is_active(rule("sentence_spacing")));
        s.sentence_double_space = false;
        assert!(s.is_enabled("sentence_spacing") && !s.is_active(rule("sentence_spacing")));
        let (back, _) = Settings::from_json(&s.to_json()).unwrap();
        assert!(!back.sentence_double_space);
    }

    #[test]
    fn default_applies_default_preset() {
        let s = Settings::default();
        assert_eq!(s.preset.as_deref(), Some(DEFAULT_PRESET));
        assert_eq!(s.matching_preset().as_deref(), Some(DEFAULT_PRESET));
        assert!(s.is_enabled("quotes"));
        assert!(!s.is_enabled("hyphen_to_libo") && !s.is_enabled("dash_russian"));
        assert_eq!(s.rules.len(), RULES.len());
    }

    #[test]
    fn presets_and_manual_toggles() {
        let mut s = Settings::default();
        s.apply_preset("convert");
        assert!(s.rules.iter().all(|r| !r.enabled));
        s.apply_preset("paranoia");
        assert!(s.is_enabled("homographs") && s.is_enabled("capital_mid_sentence") && s.is_enabled("hyphen_to_libo"));
        s.apply_preset("strict");
        assert!(s.is_enabled("hyphen_to_libo"));
        s.set_enabled("quotes", false);
        s.set_enabled("no_such_rule", true);
        assert_eq!(s.matching_preset(), None);
        assert!(s.rule("no_such_rule").is_none());
    }

    #[test]
    fn json_round_trip() {
        let mut s = Settings::default();
        s.output_format = Format::Latex;
        s.rules[0].params.insert("chars".into(), Value::from("ѣі"));
        let (back, warnings) = Settings::from_json(&s.to_json()).unwrap();
        assert_eq!(back, s);
        assert!(warnings.is_empty());
    }

    #[test]
    fn json_merge_warns_and_handles_preset_only_files() {
        let json = r#"{"rules":[{"name":"quotes","enabled":false,"presets":["mine"]},{"name":"bogus","enabled":true}]}"#;
        let (s, warnings) = Settings::from_json(json).unwrap();
        assert!(!s.is_enabled("quotes"));
        assert_eq!(s.rule("quotes").unwrap().presets, vec!["mine".to_owned()]);
        // Each warning carries its code and parameters (C3) beside the unchanged Russian text.
        let codes: Vec<_> = warnings.iter().map(|w| (w.code, w.params.clone())).collect();
        assert_eq!(codes, [
            ("settings.unknown_preset", vec![("rule", "quotes".to_owned()), ("preset", "mine".to_owned())]),
            ("settings.unknown_rule", vec![("rule", "bogus".to_owned())]),
        ]);
        assert_eq!(warnings[1].text, "Неизвестное правило «bogus» пропущено");

        let (s, _) = Settings::from_json(r#"{"preset":"spaces","output_format":"html"}"#).unwrap();
        assert_eq!(s.preset.as_deref(), Some("spaces"));
        assert_eq!(s.output_format, Format::Html);
        assert!(!s.is_enabled("quotes"));

        let error = Settings::from_json("{не json").unwrap_err();
        assert_eq!((error.code, error.params[0].0), ("settings.invalid_json", "error"));
        assert!(error.text.starts_with("Ошибка JSON: "));
    }

    #[test]
    fn automatic_rules_follow_the_input_format_not_the_presets() {
        let mut s = Settings::default();
        assert!(!s.is_enabled("protect_babel_quotes") && !s.is_enabled("protect_latex"), "plain input: no protection");
        s.input_format = Format::Latex;
        s.sync_auto_rules();
        assert!(s.is_enabled("protect_babel_quotes") && s.is_enabled("protect_latex"));
        // A preset neither clears the protection nor is spoilt by it.
        s.apply_preset("spaces");
        assert!(s.is_enabled("protect_babel_quotes"));
        assert_eq!(s.matching_preset().as_deref(), Some("spaces"));
        // The aggressive flag and the format survive a JSON round trip, and the protection is re-derived.
        s.aggressive = true;
        let (back, _) = Settings::from_json(&s.to_json()).unwrap();
        assert!(back.aggressive && back.is_enabled("protect_babel_quotes"));
        // HTML input protects the markup instead; LaTeX output switches on the babel group and the «₽» warning.
        s.input_format = Format::Html;
        s.output_format = Format::Latex;
        s.sync_auto_rules();
        assert!(s.is_enabled("protect_html") && !s.is_enabled("protect_latex"));
        assert!(s.is_enabled("dash_russian") && s.is_enabled("latex_hyphens") && s.is_enabled("ruble_sign_latex"));
        assert_eq!(s.matching_preset().as_deref(), Some("spaces"), "automatic rules do not spoil the preset");
    }
}
