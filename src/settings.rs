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
    rules::{AUTO_RULES, Auto, DEFAULT_PRESET, PRESETS, RULES},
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
    #[serde(default)]
    pub rules: Vec<RuleSetting>,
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
            rules,
        };
        settings.apply_preset(DEFAULT_PRESET);
        settings.sync_auto_rules();
        settings
    }
}

impl Settings {
    /// Tick exactly the rules whose preset list contains `preset`. Automatic rules (`AUTO_RULES`) depend on the
    /// input format, not on the preset, and are left as they are.
    pub fn apply_preset(&mut self, preset: &str) {
        for rule in self.rules.iter_mut().filter(|r| !is_auto(&r.name)) {
            rule.enabled = rule.presets.iter().any(|p| p == preset);
        }
        self.preset = Some(preset.to_owned());
    }

    /// The preset whose checkbox combination coincides with the current one, if any (automatic rules ignored).
    pub fn matching_preset(&self) -> Option<String> {
        PRESETS
            .iter()
            .find(|p| {
                self.rules.iter().filter(|r| !is_auto(&r.name)).all(|r| r.enabled == r.presets.iter().any(|x| x == p.id))
            })
            .map(|p| p.id.to_owned())
    }

    /// Set the automatic rules from the formats:
    /// * LaTeX input: the protection of babel macros (`",`, `"=`, `"---` …), formulae, commands, and comments, which
    ///   exist only in LaTeX (in plain text `"Привет",мир` is an ordinary quotation needing a space after the comma);
    /// * HTML input: the protection of tags, comments, scripts, and code;
    /// * LaTeX output: the babel dashes, ellipsis macros, breakable hyphens, and the warning about «₽».
    pub fn sync_auto_rules(&mut self) {
        for (id, condition) in AUTO_RULES {
            let on = match condition {
                Auto::LatexInput => self.input_format == Format::Latex,
                Auto::HtmlInput => self.input_format == Format::Html,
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
    pub fn from_json(json: &str) -> Result<(Self, Vec<String>), String> {
        let imported: Self = serde_json::from_str(json).map_err(|e| format!("Ошибка JSON: {e}"))?;
        let mut merged = Self::default();
        let mut warnings = Vec::new();
        merged.input_format = imported.input_format;
        merged.output_format = imported.output_format;
        merged.aggressive = imported.aggressive;
        merged.sync_auto_rules();

        // Without rules the file is just a preset choice.
        if imported.rules.is_empty() {
            if let Some(preset) = &imported.preset {
                merged.apply_preset(preset);
            }
            return Ok((merged, warnings));
        }

        // Replace the default entry of every known rule by the imported one.
        for rule in imported.rules {
            for preset in rule.presets.iter().filter(|p| !PRESETS.iter().any(|k| k.id == p.as_str())) {
                warnings.push(format!("Правило «{}»: неизвестная предустановка «{preset}»", rule.name));
            }
            match merged.rules.iter_mut().find(|m| m.name == rule.name) {
                Some(slot) => *slot = rule,
                None => warnings.push(format!("Неизвестное правило «{}» пропущено", rule.name)),
            }
        }
        merged.preset = merged.matching_preset();
        Ok((merged, warnings))
    }
}

/// Whether a rule is switched by the input format rather than by presets.
fn is_auto(name: &str) -> bool {
    AUTO_RULES.iter().any(|(id, _)| *id == name)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        s.apply_preset("debug");
        assert!(s.rules.iter().all(|r| !r.enabled));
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
        assert_eq!(warnings.len(), 2);

        let (s, _) = Settings::from_json(r#"{"preset":"spaces","output_format":"html"}"#).unwrap();
        assert_eq!(s.preset.as_deref(), Some("spaces"));
        assert_eq!(s.output_format, Format::Html);
        assert!(!s.is_enabled("quotes"));

        assert!(Settings::from_json("{не json").is_err());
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
