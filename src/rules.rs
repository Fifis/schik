//! The registry of replacement rules.
//!
//! Every rule has a stable identifier (used in the JSON settings and as the checkbox key), a group (a heading in the
//! settings panel), a human-readable title, a highlight class (one of four colours in the output pane), the list of
//! presets that switch it on, and one or more regex steps executed in order.
//!
//! Rules run in the order in which they are listed here, irrespective of their group. The order matters: hyphens in
//! «кто - то» must be glued before stray hyphens become dashes, punctuation must be tidied before non-breaking spaces
//! are placed, and so forth.
//!
//! Rust's `regex` crate guarantees linear-time matching and therefore has no look-around and no back-references.
//! Where a rule needs to "look" at its context, the context is captured and put back, or a small function decides.

use crate::formats::{LATEX_COMMENT, LATEX_ESCAPE, latex_math_pattern, latex_verbatim_pattern};
use regex::{Captures, Regex};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// The highlight category of a rule: it decides the colour of the characters that the rule inserted. A rule belongs to
/// the category of what it is about, not of every character it touches: «он — врач» inserts a no-break space with the
/// dash, yet it is a dash rule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ChangeClass {
    /// Untouched text.
    #[default]
    None,
    /// Spaces and unbreakable constructions: ordinary, no-break, and thin spaces, `\mbox`, `<nobr>`, the hard hyphen.
    Space,
    /// Dashes and hyphens: em and en dashes, ranges, minus signs, hyphens in particles, the babel dashes of LaTeX.
    Dash,
    /// Quotation marks and punctuation: quotes of both levels, apostrophes, ellipses, commas, and full stops.
    Punct,
    /// Letters and words, that is proofreading proper: spelling, numeral endings, capitals, «ё», stresses.
    Word,
    /// Everything else: symbols (© × ° ½ ≤), currencies, numbers, list markers, links.
    Other,
}

impl ChangeClass {
    /// All classes that denote a change, in the order used by the report.
    pub const CHANGES: [Self; 5] = [Self::Space, Self::Dash, Self::Punct, Self::Word, Self::Other];

    /// The CSS suffix: a class is rendered as `<span class="c-space">` and so on.
    pub const fn css(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Space => "space",
            Self::Dash => "dash",
            Self::Punct => "punct",
            Self::Word => "word",
            Self::Other => "other",
        }
    }

    /// The Russian label shown in the report and the colour legend.
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "без изменений",
            Self::Space => "пробелы и неразрывность",
            Self::Dash => "тире и дефисы",
            Self::Punct => "кавычки и знаки препинания",
            Self::Word => "буквы и слова",
            Self::Other => "прочее",
        }
    }
}

/// How a rule treats its matches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// An unambiguous replacement: applied silently and coloured by class.
    #[default]
    Replace,
    /// An ambiguous replacement: offered to the user as a choice between the original and the replacement. In the
    /// aggressive mode the replacement is applied by default, in the cautious mode the original is kept; either way
    /// the place is shown in red until the user decides.
    Ambiguous,
    /// No replacement possible: the matched text (or its group 1) becomes an undecided place, red like an ambiguous
    /// one, whose menu offers only «Оставить». An empty replacement or a match without group 1 means «nothing to flag
    /// here».
    Flag,
    /// No replacement at all: the matched text (or its group 1) is protected from every later rule.
    Protect,
    /// As `Protect`, but the protected text behaves as a word towards its neighbours: later replacements may touch
    /// it without changing it, so that «См. https://…» gets its no-break space and «$x$ - y» its dash.
    ProtectWord,
}

/// The languages whose texts a rule serves. A rule of one language never runs on another's page; a script group
/// covers the languages written in that script; an international rule (spaces, protections, dashes in ranges, the
/// minus, mathematical signs) serves every page, the International one included. The four languages exclude one
/// another, and so do the two scripts. A rule is classified by what its patterns and replacements assume, not by
/// the language of its title: when in doubt it stays Russian, the only language whose rules have been written.
/// `Pages` names the pages of a rule that suits several languages but not a script or every language: removing the
/// space before «;:!?» serves Russian, Ukrainian, and English, whereas French typography wants a space there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Russian,
    Ukrainian,
    English,
    French,
    Cyrillic,
    Latin,
    International,
    /// The interface locales listed, such as `&["ru", "uk", "fr"]`.
    Pages(&'static [&'static str]),
}

impl Scope {
    /// Whether the rule belongs on the page of an interface locale: «ru», «uk», «en», «fr», or «int» (the
    /// International page, which keeps only the international rules).
    pub fn serves(self, locale: &str) -> bool {
        match self {
            Scope::International => true,
            Scope::Cyrillic => locale == "ru" || locale == "uk",
            Scope::Latin => locale == "en" || locale == "fr",
            Scope::Russian => locale == "ru",
            Scope::Ukrainian => locale == "uk",
            Scope::English => locale == "en",
            Scope::French => locale == "fr",
            Scope::Pages(pages) => pages.contains(&locale),
        }
    }
}

/// Rules whose checkbox the page sets automatically from the input or output format; presets neither set nor compare
/// them (the user may still tick or untick them by hand until the format changes again).
pub const AUTO_RULES: [(&str, Auto); 16] = [
    ("protect_babel_quotes", Auto::LatexInput),
    ("protect_latex_math", Auto::LatexInput),
    ("protect_latex_comments", Auto::LatexInput),
    ("protect_latex", Auto::LatexInput),
    ("protect_html", Auto::HtmlInput),
    ("protect_markdown", Auto::MarkdownInput),
    ("protect_markdown_inline", Auto::MarkdownInput),
    ("dash_dialogue", Auto::LatexOutput),
    ("dash_russian", Auto::LatexOutput),
    ("dash_joint", Auto::LatexOutput),
    ("ellipsis_macros", Auto::LatexOutput),
    ("ellipsis_unicode_macro", Auto::LatexOutput),
    ("latex_hyphens", Auto::LatexOutput),
    ("ruble_sign_latex", Auto::LatexOutput),
    ("latex_sentence_capital", Auto::LatexOutput),
    ("latex_interword_space", Auto::LatexOutput),
];

/// The condition under which an automatic rule is ticked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Auto {
    LatexInput,
    HtmlInput,
    MarkdownInput,
    LatexOutput,
}

/// Replacing rules that turn into ambiguous ones when the output is LaTeX: the ruble sign «₽» has no glyph in the
/// standard Cyrillic LaTeX fonts, so there the user is asked each time.
pub const AMBIGUOUS_IN_LATEX: [&str; 1] = ["ruble_sign"];

/// Rules switched off when the output is LaTeX, where TeX does their work itself. None at present: the two spaces
/// between English sentences (`sentence_spacing`) used to be here, since TeX widens the space after a full stop unless
/// `\frenchspacing` is on, but they are kept in LaTeX output too at the owner's request, for ease of editing the
/// source; TeX reads them as one space.
pub const NOT_IN_LATEX_OUTPUT: [&str; 0] = [];

/// The English rules written for one variety only; the other variety switches them off (see
/// `settings::EnglishVariety`).
pub const BRITISH_RULES: [&str; 6] = [
    "dash_british", "quote_punct_british", "quotes_british", "quote_levels_british", "title_stops_british",
    "spelling_ize_british",
];
pub const AMERICAN_RULES: [&str; 6] = [
    "dash_american", "quote_punct_american", "quotes_american", "quote_levels_american", "title_stops_american",
    "spelling_ise_american",
];

/// A preset is a named combination of checkboxes. Which rules belong to which preset is stored in the rules themselves
/// (and may be redefined by the user through the JSON settings).
#[derive(Clone, Copy, Debug)]
pub struct Preset {
    pub id: &'static str,
    pub number: u8,
    pub label: &'static str,
}

/// The presets in button order: from mere conversion (0) to full paranoia (5).
pub const PRESETS: [Preset; 6] = [
    Preset { id: "convert", number: 0, label: "Только конвертация формата" },
    Preset { id: "spaces", number: 1, label: "Только пробелы и неразрывные конструкции" },
    Preset { id: "punct", number: 2, label: "Пунктуация без корректуры" },
    Preset { id: "proof", number: 3, label: "Корректура и пунктуация" },
    Preset { id: "strict", number: 4, label: "Строгая корректура" },
    Preset { id: "paranoia", number: 5, label: "Полная паранойя" },
];

/// The preset selected when the page opens.
pub const DEFAULT_PRESET: &str = "proof";

// Shorthands for preset membership: each preset includes everything the previous one does (preset 0, «convert», has
// no rules of its own: only the automatic ones that the formats require).
const FROM_SPACES: &[&str] = &["spaces", "punct", "proof", "strict", "paranoia"];
const FROM_PUNCT: &[&str] = &["punct", "proof", "strict", "paranoia"];
const FROM_PROOF: &[&str] = &["proof", "strict", "paranoia"];
/// Modes 4 and 5: the strict proofreading, which the paranoia includes.
const STRICT_ONLY: &[&str] = &["strict", "paranoia"];
/// Mode 5 only: checks so thorough (homographs, every capital) that they would swamp an ordinary text with red.
const PARANOIA_ONLY: &[&str] = &["paranoia"];
/// Mode 3 only: for rules whose mode-4 twin acts without asking (a proposal here, a replacement there).
const PROOF_ONLY: &[&str] = &["proof"];
/// Rules that no preset switches on: opt-in only (for instance, LaTeX-specific output).
const NO_PRESET: &[&str] = &[];

/// How a match is turned into its replacement.
pub enum Rep {
    /// A `regex` template such as `"${1}\u{A0}${2}"`. Always write `${1}` rather than `$1`: in `$1а` the letter would
    /// be read as part of the group name.
    Template(&'static str),
    /// A pure function of the captures, for decisions that a template cannot express.
    Func(fn(&Captures<'_>) -> String),
    /// A factory of a stateful closure, created afresh for every run (for example, a quotation-depth counter).
    Stateful(fn() -> StatefulReplacer),
    /// A factory of a stateful closure that also sees the whole text and which bytes are protected, for decisions
    /// that need to look ahead (the quotes of a whole line are weighed before the first one is replaced).
    Contextual(fn() -> ContextualReplacer),
}

/// Separates several alternative replacements in the string a replacer returns for an ambiguous rule: each becomes a
/// variant of the same choice (the possible stresses of a homograph). Never produced by replacing rules.
pub const VARIANT_SEPARATOR: char = '\u{1F}';

/// A replacement closure that remembers what it has seen (see `Rep::Stateful`).
pub type StatefulReplacer = Box<dyn FnMut(&Captures<'_>) -> String>;
/// A replacement closure that also sees the text around its match (see `Rep::Contextual`).
pub type ContextualReplacer = Box<dyn FnMut(&Ctx<'_>, &Captures<'_>) -> String>;

/// What a contextual replacer sees besides its match: the text the step runs on and, byte by byte, its protection:
/// 0 free, 1 protected as a word (an address, a formula), 2 strictly protected (a tag, a babel macro). `protected` is
/// filled only for `Rep::Contextual` steps; for others it is empty.
pub struct Ctx<'a> {
    pub text: &'a str,
    pub protected: &'a [u8],
}

impl Ctx<'_> {
    /// Whether the byte at `i` is protected in either way (text past the end is not).
    pub fn is_protected(&self, i: usize) -> bool {
        self.protected.get(i).is_some_and(|&p| p > 0)
    }

    /// Whether the byte at `i` is strictly protected: markup that is transparent to the text around it.
    pub fn is_opaque(&self, i: usize) -> bool {
        self.protected.get(i).is_some_and(|&p| p == 2)
    }
}

/// The closure that appends the replacement for one match to a buffer.
pub type Replacer<'a> = Box<dyn FnMut(&Ctx<'_>, &Captures<'_>, &mut String) + 'a>;

impl Rep {
    /// Produce a closure that appends the replacement for one match to `dst`.
    pub fn replacer(&self) -> Replacer<'_> {
        match self {
            Self::Template(template) => Box::new(move |_: &Ctx<'_>, caps: &Captures<'_>, dst: &mut String| caps.expand(template, dst)),
            Self::Func(func) => Box::new(move |_: &Ctx<'_>, caps: &Captures<'_>, dst: &mut String| dst.push_str(&func(caps))),
            Self::Stateful(make) => {
                let mut func = make();
                Box::new(move |_: &Ctx<'_>, caps: &Captures<'_>, dst: &mut String| dst.push_str(&func(caps)))
            }
            Self::Contextual(make) => {
                let mut func = make();
                Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>, dst: &mut String| dst.push_str(&func(ctx, caps)))
            }
        }
    }
}

/// One regex pass of a rule.
pub struct Step {
    pub re: Regex,
    pub rep: Rep,
}

/// A rule as shown in the settings panel.
pub struct Rule {
    pub id: &'static str,
    /// A short explanation with an example, shown as the tooltip of the rule's row: a lower-case infinitive phrase
    /// that reads on after «id: », such as «hyphen_to_dash: конвертировать конструкции вроде « - » в « — ».».
    /// In examples, «~» stands for a no-break space and «\,» for a narrow one, as a LaTeX user would write them.
    pub hint: &'static str,
    pub group: &'static str,
    pub title: &'static str,
    pub class: ChangeClass,
    pub presets: &'static [&'static str],
    /// The language pages on which the rule is offered and run (see `Scope`).
    pub scope: Scope,
    pub kind: Kind,
    pub steps: Vec<Step>,
}

impl Rule {
    /// The tooltip of the rule's row in the settings panel: the identifier, a colon, and the hint.
    pub fn tooltip(&self) -> String {
        format!("{}: {}", self.id, self.hint)
    }
}

/// The rules are compiled once, on first use, and live for the whole session.
pub static RULES: LazyLock<Vec<Rule>> = LazyLock::new(build_rules);

/// Look a rule up by its identifier.
pub fn rule_by_id(id: &str) -> Option<&'static Rule> {
    RULES.iter().find(|rule| rule.id == id)
}

/// Compile a template step; a broken pattern is a programming error caught by the `all_rules_compile` test.
fn tpl(pattern: &str, template: &'static str) -> Step {
    Step { re: Regex::new(pattern).unwrap_or_else(|e| panic!("bad regex {pattern}: {e}")), rep: Rep::Template(template) }
}

/// Compile a step whose replacement is computed by a function.
fn func(pattern: &str, func: fn(&Captures<'_>) -> String) -> Step {
    Step { re: Regex::new(pattern).unwrap_or_else(|e| panic!("bad regex {pattern}: {e}")), rep: Rep::Func(func) }
}

/// Compile a step with a stateful replacer.
fn stateful(pattern: &str, make: fn() -> StatefulReplacer) -> Step {
    Step { re: Regex::new(pattern).unwrap_or_else(|e| panic!("bad regex {pattern}: {e}")), rep: Rep::Stateful(make) }
}

/// Compile a step with a contextual replacer (see `Rep::Contextual`).
fn contextual(pattern: &str, make: fn() -> ContextualReplacer) -> Step {
    Step { re: Regex::new(pattern).unwrap_or_else(|e| panic!("bad regex {pattern}: {e}")), rep: Rep::Contextual(make) }
}

/// Compile a flagging step: the whole match (or its group 1) is flagged as it is.
fn flag(pattern: &str) -> Step {
    tpl(pattern, "${0}")
}

/// The protection step for the LaTeX environments the user listed (`Settings::latex_protected_envs`), or `None` if
/// the list holds no valid name. Names are separated by commas or spaces; a valid name is letters (and `@`), with an
/// optional trailing `*`, and anything else is dropped, so that the user's text can never break the regex. Each name
/// gets its own alternative, because the `regex` crate has no back-reference to tie an `\end` to its `\begin`:
///   `\\begin\{tabular\*?\}`   the opening, starred or not («tabular» covers «tabular*» too);
///   `[\s\S]*?`                 the content, lazily, across lines;
///   `\\end\{tabular\*?\}`     the closing.
/// The regex is compiled at run time, in the browser, like every other regex of the program.
pub fn latex_environments_step(names: &str) -> Option<Step> {
    let alternatives: Vec<String> = names
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter_map(|name| {
            // A trailing star is the user's explicit choice of the starred form only.
            let (base, star) = name.strip_suffix('*').map_or((name, r"\*?"), |base| (base, r"\*"));
            let valid = !base.is_empty() && base.chars().all(|c| c.is_ascii_alphabetic() || c == '@');
            valid.then(|| format!(r"\\begin\{{{base}{star}\}}[\s\S]*?\\end\{{{base}{star}\}}"))
        })
        .collect();
    if alternatives.is_empty() {
        return None;
    }
    let re = Regex::new(&alternatives.join("|")).ok()?;
    Some(Step { re, rep: Rep::Template("${0}") })
}

// Group headings.
const G_SPACES: &str = "Пробелы";
const G_SYMBOLS: &str = "Дефисы, тире и символы";
const G_PUNCT: &str = "Пунктуация и кавычки";
const G_PROOF: &str = "Корректура";
const G_NBSP: &str = "Неразрывные пробелы";
const G_STRICT_AMB: &str = "Строгая корректура: спорные места (выбор за вами)";
const G_STRICT_FLAG: &str = "Строгая корректура: подозрительные места (только «Оставить»)";
const G_LATEX: &str = "LaTeX: защита, тире, многоточия, дефисы";
/// The checks of LaTeX syntax after ChkTeX: they work on LaTeX input only, and the page gives the group a master
/// checkbox that ticks or unticks all of them.
pub const G_LATEX_SYNTAX: &str = "Проверять базовый синтаксис LaTeX";
const G_LINKS: &str = "Ссылки";

/// The order of the groups in the settings panel (independent of the order in which the rules run).
pub const GROUPS: [&str; 10] =
    [G_SPACES, G_SYMBOLS, G_PUNCT, G_PROOF, G_NBSP, G_STRICT_AMB, G_STRICT_FLAG, G_LATEX, G_LATEX_SYNTAX, G_LINKS];

/// The catalogue keys of the group headings, in the order of `GROUPS`: the page shows `msg.group.<key>` of its language
/// and falls back to the Russian heading above when the catalogue lacks it.
pub const GROUP_KEYS: [&str; 10] =
    ["spaces", "symbols", "punct", "proof", "nbsp", "strict_ambiguous", "strict_flag", "latex", "latex_syntax", "links"];

/// A web address, simple and permissive, on one line:
///   `\b(?i:(?:https?|ftp)://|www\.)`   a scheme (any case) or a bare «www.» at a word boundary;
///   `(?:[^\s<>"«»„“”()]|\([^\s()<>]*\))*`   any characters but spaces, angle brackets, quotes, and brackets, where a
///                                       bracketed piece without spaces is allowed («…/wiki/Ёж_(значения)»);
///   `(?:[^\s<>"«»„“”().,;:!?'’…\]}]|\([^\s()<>]*\))`   a last character that is not punctuation, so that the
///                                       full stop or comma after an address stays outside it.
pub const URL_PATTERN: &str = r#"\b(?i:(?:https?|ftp)://|www\.)(?:[^\s<>"«»„“”()]|\([^\s()<>]*\))*(?:[^\s<>"«»„“”().,;:!?'’…\]}]|\([^\s()<>]*\))"#;

#[allow(clippy::too_many_lines)]
fn build_rules() -> Vec<Rule> {
    use ChangeClass::{Dash, Other, Punct, Space, Word};
    vec![
        // ── −1. The pairing of LaTeX environments (ChkTeX Rules 9, 10, 15, 17) ───────────────────────────────────────
        // It runs before the protections, since `\begin{…}` and `\end{…}` are protected as commands later on and a
        // flag cannot be put on protected text; the scan itself steps over comments and verbatim text.
        Rule {
            id: "unpaired_environments", group: G_STRICT_FLAG, title: "Непарное окружение \\begin…\\end",
            hint: "подсветить \\begin{…} без своего \\end{…} и наоборот: «\\begin{itemize} … \\end{enumerate}».",
            class: Other, presets: STRICT_ONLY,
            // ChkTeX Rules 9, 10, 15, 17: `\begin` and `\end` without a partner or of another name.
            scope: Scope::International,
            kind: Kind::Flag,
            steps: vec![contextual(r"\\(?:begin|end)\{[^{}\n]*\}", unpaired_environment_checker)],
        },
        // ── −½. Basic LaTeX syntax (ChkTeX Rules 1, 4–7, 16, 23, 24, 28, 42, 45), LaTeX input only ───────────────────
        // These run before the protections too, since they mark commands and formulae, which are protected later;
        // comments, verbatim text, and (where it matters) formulae are stepped over by `outside_latex_code`.
        Rule {
            id: "latex_command_space", group: G_LATEX_SYNTAX, title: "Пробел после команды съедается: «\\LaTeX is» → «\\LaTeX{} is»?",
            hint: "предложить защитить пробел после команды, который LaTeX иначе съест: «\\LaTeX is» → «\\LaTeX{} is» \
                или «\\LaTeX\\ is».",
            class: Space, presets: FROM_PROOF,
            // ChkTeX Rule 1: a command name followed by spaces and a letter: TeX swallows the spaces, and the words run
            // together. `\\([a-zA-Z]+)` is the command (group 1), `[ \t]+` the swallowed spaces, `(\p{L})` the
            // next letter (group 2). Offered: `{}` or a control space `\ `. Commands that print nothing (`\item`,
            // `\noindent`, font switches; see `SILENT_COMMANDS`) and a line break `\\` followed by a word are left alone.
            scope: Scope::International,
            kind: Kind::Ambiguous,
            steps: vec![contextual(r"\\([a-zA-Z]+)[ \t]+(\p{L})", command_space_resolver)],
        },
        Rule {
            id: "latex_unclosed_math", group: G_LATEX_SYNTAX, title: "Незакрытая формула: «$», «$$», «\\(», «\\[» без пары",
            hint: "подсветить знак формулы без пары: «$x + y» без закрывающего «$», лишний «\\)» или «\\[», не \
                закрытый до пустой строки.",
            class: Other, presets: FROM_PROOF,
            // ChkTeX Rule 16: the math switches are paired by `unclosed_math`: a formula still open at a blank line or
            // at the end of the text, a closing switch with nothing to close, and a switch inside a formula of another
            // kind are flagged. The regex only proposes the candidates; the scan decides.
            scope: Scope::International,
            kind: Kind::Flag,
            steps: vec![contextual(r"\$\$|\$|\\[()\[\]]", unclosed_math_checker)],
        },
        Rule {
            id: "latex_space_before_label", group: G_LATEX_SYNTAX, title: "Пробел перед \\label, \\index: «текст \\label{x}» → «текст\\label{x}»?",
            hint: "предложить убрать пробел перед \\label и \\index, чтобы метка не отрывалась от текста: «Раздел \
                \\label{s1}» → «Раздел\\label{s1}».",
            class: Space, presets: FROM_PROOF,
            // ChkTeX Rule 24: a space before `\label` or `\index` may let the word and its label or index entry fall on
            // different pages. `(\S)` is the character before (group 1), `[ \t]+` the spaces to remove, and the
            // command (group 2) ends at a word boundary, so that `\labelsep` is not taken for `\label`.
            scope: Scope::International,
            kind: Kind::Ambiguous,
            steps: vec![contextual(r"(\S)[ \t]+(\\(?:label|index)\b)", space_removal_resolver)],
        },
        Rule {
            id: "latex_space_before_footnote", group: G_LATEX_SYNTAX, title: "Пробел перед сноской: «слово \\footnote{…}» → «слово\\footnote{…}»?",
            hint: "предложить убрать пробел перед \\footnote, \\footnotemark и \\/: «слово \\footnote{…}» → \
                «слово\\footnote{…}».",
            class: Space, presets: FROM_PROOF,
            // ChkTeX Rule 42: no space before `\footnote`, `\footnotemark`, or the italic correction `\/`: the mark
            // would stand apart from its word. The groups are as in `latex_space_before_label`.
            scope: Scope::International,
            kind: Kind::Ambiguous,
            steps: vec![contextual(r"(\S)[ \t]+(\\(?:footnote|footnotemark)\b|\\/)", space_removal_resolver)],
        },
        Rule {
            id: "latex_display_dollars", group: G_LATEX_SYNTAX, title: "Выключная формула $$…$$ → \\[…\\]?",
            hint: "предложить заменить устаревшее «$$…$$» на «\\[…\\]»: «$$x+y$$» → «\\[x+y\\]».",
            class: Other, presets: FROM_PROOF,
            // ChkTeX Rule 45: `$$…$$` is plain TeX and spoils the vertical spacing in LaTeX. The formula (group 1) is
            // `(?:[^$\\]|\\[\s\S])*?`: lazily, any characters but a dollar or a backslash, or an escaped pair.
            scope: Scope::International,
            kind: Kind::Ambiguous,
            steps: vec![contextual(r"\$\$((?:[^$\\]|\\[\s\S])*?)\$\$", display_dollars_resolver)],
        },
        Rule {
            id: "latex_dotless_accents", group: G_LATEX_SYNTAX, title: "Акцент над «i», «j» → бесточечные \\i, \\j: «\\\"i» → «\\\"{\\i}»?",
            hint: "предложить поставить акцент над бесточечной «i» или «j»: «na\\\"ive» → «na\\\"{\\i}ve».",
            class: Other, presets: FROM_PROOF,
            // ChkTeX Rule 7: an accent over «i» or «j» needs the dotless `\i` or `\j`, or the OT1 fonts print the dot
            // under the accent. The accents are those of ChkTeX's `IJAccent` list: a symbol accent (group 1) followed
            // by the letter in braces (group 2) or bare (group 3), or a letter accent `\u`, `\v`, `\H` (group 4)
            // followed by the letter in braces (group 5) or after spaces (group 6). The acute `\'i` is decoded on
            // import into «í» and comes back from the exporter as `\'{\i}` (see `formats::export`). Comments,
            // verbatim text, and formulae (with their own `\hat`, `\imath`) are stepped over.
            scope: Scope::Latin,
            kind: Kind::Ambiguous,
            steps: vec![contextual(
                r#"\\([`^"~=.])[ \t]*(?:\{[ \t]*([ij])[ \t]*\}|([ij]))|\\([uvH])(?:[ \t]*\{[ \t]*([ij])[ \t]*\}|[ \t]+([ij]))"#,
                dotless_accent_resolver,
            )],
        },
        Rule {
            id: "latex_italic_correction", group: G_LATEX_SYNTAX, title: "Курсивная поправка \\/: нет, лишняя, двойная, перед точкой или запятой",
            hint: "предложить поставить или убрать курсивную поправку «\\/»: «{\\it word} and» → «{\\it word\\/} and», \
                «{\\it word\\/}.» → «{\\it word}.».",
            class: Other, presets: FROM_PROOF,
            // The italic correction `\/` adds the small space an italic letter leans into. `\textit`, `\textsl`, and
            // `\emph` add it themselves; the switches `\it`, `\itshape`, `\sl`, `\slshape`, `\em` (ChkTeX's `Italic`
            // list) do not. The checks concern markup, not language, and serve every page. All four steps share
            // `italic_correction_resolver`, which tells them apart by the name of the group that matched, and skips
            // comments, verbatim text, formulae, and an escaped backslash (`\\/` is a line break and a slash).
            scope: Scope::International,
            kind: Kind::Ambiguous,
            steps: vec![
                // ChkTeX Rule 5: the correction twice, `\/\/` or `\/ \/`: one is enough.
                contextual(r"(?P<double>\\/(?:[ \t]*\\/)+)", italic_correction_resolver),
                // ChkTeX Rule 28: no correction before a full stop or a comma, which tuck under the italic letter;
                // closing braces may stand between (`{\it word\/}.`). Offered: the braces and the mark without `\/`.
                contextual(r"\\/(?P<punct>\}*[.,])", italic_correction_resolver),
                // ChkTeX Rule 6: a group opened by an italic switch, `{\it …}`, ends without the correction before
                // anything but a full stop, a comma, another closing brace, or a command (the resolver looks at the
                // next character without consuming it, so that `{\it a}{\it b}` is checked twice). The group's content
                // `[^{}]*` holds no braces: a nested group is left alone.
                contextual(r"(?P<italic>\{\\(?:itshape|slshape|it|sl|em)\b[^{}]*)\}", italic_correction_resolver),
                // ChkTeX Rule 4: a correction in upright text, where it does nothing (`\textit{word}\/`). The shape at
                // the `\/` is followed through the groups by `italic_at`; the character before it (group `before`)
                // keeps the offered variant from being empty and is never a backslash.
                contextual(r"(?P<before>[^\\\s])\\/", italic_correction_resolver),
            ],
        },
        Rule {
            id: "latex_triple_quotes", group: G_LATEX_SYNTAX, title: "Три кавычки TeX подряд: «'''» → «''\\,'» или «'\\,''»?",
            hint: "предложить разделить три кавычки TeX подряд узким пробелом: «```word' text''» → «``\\,`word' text''».",
            class: Space, presets: FROM_PROOF,
            // ChkTeX Rule 23: three TeX quotation characters in a row run together, and only the author knows which
            // pair belongs to the outer quotation, so both ways are offered with a thin space `\,` between them.
            // The import decodes ``` `` ``` into `formats::QUOTE_TEX_OPEN` and `''` into «”» from the left, so
            // ``` ``` ``` arrives as the marker and «`», and `'''` as «”'». Unicode quotation marks in plain text are
            // spaced by `nested_quotes_space`, which needs no choice.
            scope: Scope::Latin,
            kind: Kind::Ambiguous,
            steps: vec![contextual(r"\u{E008}`|”'", triple_quotes_resolver)],
        },
        // ── 0. Protection (must run first: protected text is skipped by every later rule) ─────────────────────────
        // The LaTeX protections come first, the babel macros after them: the `"|` closing `\verb|a "b"|` is verbatim
        // text, not a babel shorthand, and a protected shorthand would hide the `\verb` from its own rule.
        Rule {
            id: "protect_latex_math", group: G_LATEX,
            hint: "не менять ничего внутри формул: «$a - b$», «\\[x...y\\]», окружения equation, align и подобные \
                остаются как есть.",
            title: "Игнорировать математические формулы ($, $$, \\(, \\[, \\begin{equation}…)", class: Other,
            presets: NO_PRESET,
            // Switched on automatically for LaTeX input, and run before every other rule except the babel macros,
            // so that a formula is protected whole: if a command inside it were protected first, the formula would
            // overlap protected text and be skipped. Group 1 is a formula (see `latex_math_pattern`); escapes such
            // as `\$`, verbatim text, and comments are matched without group 1, which protects nothing but makes
            // the scanner step over them: a `$` inside `\verb|$|` or after `%` opens no formula.
            scope: Scope::International,
            kind: Kind::ProtectWord,
            steps: vec![tpl(
                &format!("{LATEX_ESCAPE}|{}|{LATEX_COMMENT}|({})", latex_verbatim_pattern(), latex_math_pattern()),
                "",
            )],
        },
        Rule {
            id: "protect_latex_comments", group: G_LATEX, title: "Не трогать комментарии LaTeX (% …)", class: Other,
            hint: "не менять текст после «%» до конца строки: «% черновик - потом» остаётся как есть.",
            presets: NO_PRESET,
            // Strictly protected: the «%» opening a comment is no percent sign to put a thin space before. Group 1 is
            // the comment; an escape (`\%` is a percent sign) and verbatim text (`\verb|%|`) are stepped over.
            scope: Scope::International,
            kind: Kind::Protect,
            steps: vec![tpl(&format!("{LATEX_ESCAPE}|{}|({LATEX_COMMENT})", latex_verbatim_pattern()), "")],
        },
        Rule {
            id: "protect_latex", group: G_LATEX, title: "Не трогать verbatim, \\verb и команды LaTeX", class: Other,
            hint: "не менять \\verb|…|, окружения verbatim, lstlisting, minted, а также ключи команд: «\\ref{fig - \
                1}», «\\url{…}».",
            presets: NO_PRESET,
            // Switched on automatically for LaTeX input; see `protect_latex_pattern` for the regex explained.
            // Protected as words: «рис. \ref{f1}» and «см. \url{…}» get their no-break space, «\verb|x| - y» its dash.
            scope: Scope::International,
            kind: Kind::ProtectWord,
            steps: vec![tpl(&protect_latex_pattern(), "")],
        },
        Rule {
            id: "protect_babel_quotes", group: G_LATEX, title: "Не трогать макросы babel с кавычкой (\",, \"=, \"--- …)",
            hint: "не трогать макросы babel-russian, уже стоящие в тексте: «\"---», «\"~», «\"=», «\",» остаются как \
                есть.",
            class: Other, presets: NO_PRESET,
            // A straight quote followed by a babel-russian shorthand: `"---`, `"--*`, `"--~`, or one of the single
            // characters , = ~ - | / ' < > `. Switched on automatically for LaTeX input, off for plain text and
            // HTML, where `"Привет",мир` is an ordinary quotation that needs a space after the comma.
            // ChkTeX Rule 18: the babel shorthands with «"» are no quotation marks and are kept from `quotes`.
            scope: Scope::International,
            kind: Kind::Protect,
            steps: vec![tpl(r#""(?:---|--\*|--~|[,=~|/'<>`-])"#, "")],
        },
        Rule {
            id: "protect_html", group: G_LATEX, title: "Не трогать теги, комментарии, скрипты и код HTML", class: Other,
            hint: "не менять теги, атрибуты, комментарии, <script>, <style> и <code>: «<a href=\"a - b.html\">» \
                остаётся как есть.",
            presets: NO_PRESET,
            // Switched on automatically for HTML input. Group 1 is protected, in this order:
            //   <!--[\s\S]*?--                       a comment;
            //   <(script|style|pre|code|kbd|samp|textarea)\b…>[\s\S]*?</…\s*   an element whose content is code or
            //                                         preformatted text, with its content (lazy, may span lines);
            //   <[^>]*                                any other tag with its attributes;
            //   &(?:[a-zA-Z]+|#\d+|#[xX][0-9a-fA-F]+);   an entity left encoded by the import (&lt;, &gt;, &amp;).
            // The closing «>» of a tag stays outside the group and unprotected: no rule alters it, but the `quotes`
            // rule must be able to see it, so that the quote in `<b>"слово"</b>` opens a quotation.
            scope: Scope::International,
            kind: Kind::Protect,
            steps: vec![tpl(
                r"(<!--[\s\S]*?--|<(?:script|style|pre|code|kbd|samp|textarea)\b[^>]*>[\s\S]*?</(?:script|style|pre|code|kbd|samp|textarea)\s*|<[^>]*|&(?:[a-zA-Z]+|#\d+|#[xX][0-9a-fA-F]+);)>?",
                "",
            )],
        },
        Rule {
            id: "protect_markdown", group: G_LATEX,
            title: "Не трогать разметку Markdown: блоки кода, списки, заголовки", class: Other,
            hint: "не менять блоки кода ``` и с отступом, заголовок YAML, маркеры списков, заголовков и цитат, строки \
                таблиц и разделители, отступы и два пробела в конце строки: «- пункт» остаётся пунктом списка.",
            presets: NO_PRESET,
            // Switched on automatically for Markdown input, with `protect_markdown_inline` after it. Markdown is
            // otherwise typographed as plain text; this rule keeps its block structure strictly untouchable, from the
            // largest constructs to the markers at a line start, because a protection overlapping text that an earlier
            // step protected is skipped. Each step protects its whole match. Without back-references a closing fence
            // is matched by its kind, not by its exact length: a nearly balanced construct is protected a little too
            // far, which only leaves some text uncorrected.
            scope: Scope::International,
            kind: Kind::Protect,
            steps: vec![
                // YAML front matter: «---» on the first line, up to a line «---» or «...».
                tpl(r"\A---[ \t]*\n[\s\S]*?\n(?:---|\.\.\.)[ \t]*(?:\n|\z)", ""),
                // Fenced code, ``` or ~~~ with an optional info string, up to a closing fence or the end of the text.
                tpl(r"(?m)^[ \t]{0,3}`{3,}[^`\n]*\n[\s\S]*?(?:^[ \t]{0,3}`{3,}[ \t]*$|\z)", ""),
                tpl(r"(?m)^[ \t]{0,3}~{3,}[^\n]*\n[\s\S]*?(?:^[ \t]{0,3}~{3,}[ \t]*$|\z)", ""),
                // Indented code: after a blank line (or at the start), lines indented by four spaces or a tab, with
                // the blank lines between them (group 1). A paragraph of a list item indented so is protected too.
                tpl(r"(?:\A|\n[ \t]*\n)((?:(?: {4}|\t)[^\n]*\n|[ \t]*\n)*(?: {4}|\t)[^\n]*)", ""),
                // A hard line break: a backslash or two spaces at a line end.
                tpl(r"(?m)(?:\\| {2,})$", ""),
                // A table's delimiter row «| --- | :-: |», a thematic break «***», «- - -», and a setext underline.
                tpl(r"(?m)^[ \t]*\|?(?:[ \t]*:?-+:?[ \t]*\|)+(?:[ \t]*:?-+:?[ \t]*)?$", ""),
                tpl(r"(?m)^[ \t]{0,3}(?:(?:[-*_][ \t]*){3,}|=+[ \t]*|-+[ \t]*)$", ""),
                // A reference definition «[label]: address "title"», a line of its own.
                tpl(r#"(?m)^[ \t]{0,3}\[[^\]\n]+\]:[ \t]*\S+(?:[ \t]+(?:"[^"\n]*"|'[^'\n]*'|\([^()\n]*\)))?[ \t]*$"#, ""),
                // The markers at a line start, quotation markers included: a list item (with a task box), a heading,
                // and a quotation alone. A dialogue «- Привет» is a list item in Markdown, so it keeps its hyphen.
                tpl(r"(?m)^[ \t]*(?:>[ \t]?)*[ \t]*(?:[-+*]|\d{1,9}[.)])[ \t]+(?:\[[ xX]\][ \t]+)?", ""),
                tpl(r"(?m)^[ \t]{0,3}(?:>[ \t]?)*#{1,6}(?:[ \t]+|$)", ""),
                tpl(r"(?m)^[ \t]{0,3}(?:>[ \t]?)+", ""),
                // The indentation of every other line, which Markdown reads as structure.
                tpl(r"(?m)^[ \t]+", ""),
            ],
        },
        Rule {
            id: "protect_markdown_inline", group: G_LATEX,
            title: "Не трогать код, ссылки и знаки разметки Markdown в тексте", class: Other,
            hint: "не менять код в обратных апострофах, адреса ссылок, HTML, формулы $…$, экранирование и знаки \
                * _ ~~ | `: «`a -- b`» и «[текст](a--b.html)» остаются как есть, а рядом с ними текст исправляется.",
            presets: NO_PRESET,
            // Switched on automatically for Markdown input, after `protect_markdown`. Inline constructs are
            // protected as words: a rule may see them as context but never change them, so that «`код` - текст» and
            // «[ссылка](адрес) - текст» still get their dash. Whole matches, except the HTML step (group 1).
            scope: Scope::International,
            kind: Kind::ProtectWord,
            steps: vec![
                // Code spans, ``…`` then `…`; neither crosses a blank line, so a stray backtick protects little.
                tpl(r"``(?:[^`\n]|\n[^`\n]|`[^`\n])+?``", ""),
                tpl(r"`(?:[^`\n]|\n[^`\n])+`", ""),
                // Inline HTML: a comment, or a tag (an autolink <https://…> is one); its closing «>» stays outside,
                // visible to the stateful `quotes` rule, as in `protect_html`. A lone «<» before a space is no tag.
                tpl(r"(<!--[\s\S]*?--|</?[A-Za-z][^<>\n]*)>", ""),
                tpl(r"&(?:[a-zA-Z][a-zA-Z0-9]*|#\d+|#[xX][0-9a-fA-F]+);", ""),
                // A link or image destination with its optional title, from «](» to «)», one level of parentheses
                // allowed in the address; a reference «][label]»; a footnote mark «[^1]».
                tpl(r#"\]\((?:<[^>\n]*>|[^()\s]*(?:\([^()\s]*\)[^()\s]*)*)(?:[ \t]+(?:"[^"\n]*"|'[^'\n]*'|\([^()\n]*\)))?[ \t]*\)"#, ""),
                tpl(r"\]\[[^\]\n]*\]", ""),
                tpl(r"\[\^[^\]\n]+\]", ""),
                // Mathematics: $$…$$, then $…$ opening and closing next to a non-space, so that «$5 и $10» is no
                // formula.
                tpl(r"\$\$[\s\S]+?\$\$", ""),
                tpl(r"\$[^\s$](?:[^$\n]*[^\s$])?\$", ""),
                // A backslash escape: \*, \_, \#, …
                tpl(r"\\[!-/:-@\[-`{-~]", ""),
                // Single characters: table pipes, emphasis and strikethrough markers, and any backtick left, which is
                // never a quotation mark here.
                tpl(r"\||\*+|_+|~~|`+", ""),
            ],
        },
        Rule {
            id: "protect_urls", group: G_LINKS, title: "Не трогать веб-адреса (http://, https://, ftp://, www.)",
            hint: "не менять веб-адреса: «https://example.com/a--b», «www.site.ru/x - y» остаются как есть.",
            class: Other, presets: FROM_SPACES,
            // See `URL_PATTERN`: no rule may put a space after the «?» or a dash into the «-» of an address.
            scope: Scope::International,
            kind: Kind::ProtectWord,
            steps: vec![tpl(URL_PATTERN, "")],
        },
        Rule {
            id: "url_links", group: G_LINKS, title: "Веб-адреса → ссылки в выводе HTML (<a href>) и LaTeX (\\url)",
            hint: "превращать веб-адреса в ссылки при выводе: HTML «<a href=\"https://…\">https://…</a>», LaTeX \
                «\\url{https://…}».",
            class: Other, presets: FROM_PROOF,
            // No step of its own: the addresses protected by `protect_urls` are wrapped when the text is exported to
            // HTML or LaTeX (see `Marked::exported_runs`). Not for HTML input, whose links are already marked up.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![],
        },
        // ── 1. Cleaning up the whitespace ────────────────────────────────────────────────────────────────────────
        Rule {
            id: "keep_tabs", group: G_SPACES, title: "Сохранять табуляцию (для тех, кому важны табы)", class: Space,
            hint: "не трогать табуляцию: «один⇥два» остаётся с табуляцией, а не превращается в пробел.",
            presets: NO_PRESET,
            // Every run of tabs is protected before the whitespace rules run: no rule may merge, trim, or replace it,
            // and a match that touches it is left alone («слово \tслово» keeps both its space and its tab).
            scope: Scope::International,
            kind: Kind::Protect,
            steps: vec![flag(r"\t+")],
        },
        Rule {
            id: "reset_special_spaces", group: G_SPACES, title: "Сбросить существующие неразрывные и тонкие пробелы",
            hint: "заменить все неразрывные и тонкие пробелы обычными, чтобы расставить их заново: «в~лесу» → «в \
                лесу» → «в~лесу».",
            class: Space, presets: NO_PRESET,
            // Any run of spaces containing a no-break (U+00A0), narrow no-break (U+202F), or thin (U+2009) space
            // becomes one ordinary space, so that the text is typographed from scratch. Off by default: a text that
            // has already been through a typographer keeps its refined spaces.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![tpl(r"[ \t]*[\u{2009}\u{202F}\u{A0}][\u{2009}\u{202F}\u{A0} \t]*", " ")],
        },
        Rule {
            id: "trim_line_spaces", group: G_SPACES, title: "Удалить пробелы в начале и в конце строк", class: Space,
            hint: "удалить пробелы и табуляции в начале и в конце строк: «  текст  » → «текст».",
            presets: FROM_SPACES,
            // (?m) makes `^` and `$` match at every line break. A human text needs no indentation by spaces, so any
            // spaces, tabs, or special spaces at the start of a line go, and likewise at its end.
            // ChkTeX Rule 30: spaces at the ends of lines print as nothing.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![tpl(r"(?m)^[ \t\u{A0}\u{202F}\u{2009}]+", ""), tpl(r"(?m)[ \t\u{A0}\u{202F}\u{2009}]+$", "")],
        },
        Rule {
            id: "merge_spaces", group: G_SPACES,
            hint: "схлопнуть несколько пробелов подряд в один: «слово   слово» → «слово слово».",
            title: "Схлопнуть повторные пробелы и табуляции (не для текста, выровненного пробелами)", class: Space,
            presets: FROM_SPACES,
            // Any run of spaces and tabs (two or more characters, or a single tab) becomes one ordinary space.
            // ChkTeX Rule 30: several spaces print as one.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![tpl(r"[ \t]{2,}|\t", " ")],
        },
        Rule {
            id: "collapse_blank_lines", group: G_SPACES, title: "Несколько пустых строк подряд → одна", class: Space,
            hint: "оставить одну пустую строку там, где их несколько подряд.",
            presets: FROM_SPACES,
            // \n                              the line break that ends a line of text;
            // (?:[ \t\u{A0}\u{202F}\u{2009}]*\n){2,}   two or more lines that are empty or hold only spaces.
            // One blank line is enough to separate paragraphs (LaTeX treats any number of them as one anyway).
            // ChkTeX Rule 30: several blank lines make one paragraph break.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![tpl(r"\n(?:[ \t\u{A0}\u{202F}\u{2009}]*\n){2,}", "\n\n")],
        },
        Rule {
            id: "compose_yo", group: G_SYMBOLS, title: "Составные «е\u{308}», «и\u{306}» (буква + знак) → «ё», «й»", class: Word,
            hint: "собрать букву со знаком в одну букву: «е» + «◌̈» → «ё», «и» + «◌̆» → «й» (так бывает после \
                копирования из PDF).",
            presets: FROM_PUNCT,
            // «е» or «Е» followed by a combining diaeresis (U+0308) or a spacing diaeresis «¨», and «и»/«И» followed by a
            // combining breve (U+0306), as left by decomposed (NFD) text from macOS or by a typist: one letter each.
            scope: Scope::Cyrillic,
            kind: Kind::Replace,
            steps: vec![func(r"([еЕ])[\u{308}¨]|([иИ])\u{306}", compose_letter)],
        },
        Rule {
            id: "remove_soft_hyphens", group: G_SYMBOLS, title: "Удалить мягкие переносы (U+00AD) и «¬» внутри слов",
            hint: "удалить невидимые мягкие переносы и «¬» внутри слов: «пере¬нос» → «перенос».",
            class: Other, presets: FROM_PROOF,
            // Soft hyphens inserted by word processors are removed everywhere; a «¬» (how editors display them, and how
            // they survive copying) only between two letters.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![tpl(r"\u{AD}", ""), tpl(r"(\p{L})¬(\p{L})", "${1}${2}")],
        },
        Rule {
            id: "fix_dash_altgr", group: G_SPACES, title: "Исправить «—\u{A0}» (AltGr) на «\u{A0}— »", class: Dash,
            hint: "исправить неразрывный пробел, ошибочно поставленный после тире (зажатый AltGr): «слово —~слово» → \
                «слово~— слово».",
            presets: FROM_SPACES,
            // A typo made with AltGr held down: the non-breaking space lands after the dash instead of before it.
            // `(\S)[ \t]+—\u{A0}` — a word, ordinary space(s), a dash, a non-breaking space. A dialogue dash at the
            // start of a line is legitimately followed by a non-breaking space and is therefore not touched.
            scope: Scope::Cyrillic,
            kind: Kind::Replace,
            steps: vec![tpl(r"(\S)[ \t]+—\u{A0}", "${1}\u{A0}— ")],
        },
        // ── 2. Hyphens, dashes, and symbols (before punctuation spacing) ─────────────────────────────────────────
        Rule {
            id: "ellipsis", group: G_SYMBOLS, title: "Многоточие и пробел после него: «ушла....и» → «ушла... и»",
            hint: "привести многоточие к трём точкам («?..», «!..» — к двум) и добавить пробел после него: «ушла....и» \
                → «ушла... и». В LaTeX выводится \\ldots, в остальных форматах — три точки.",
            class: Punct, presets: FROM_PUNCT,
            // ChkTeX Rule 11: three full stops become an ellipsis.
            scope: Scope::Cyrillic,
            kind: Kind::Replace,
            steps: vec![
                // «?...», «?…», «!....» → «?..», «!..»: after a question or exclamation mark come exactly two dots.
                tpl(r"([?!])(?:\.{2,}|…)", "${1}.."),
                // «...?», «…!», «..?» → «?..», «!..»: the dots were typed before the mark instead of after it.
                tpl(r"(?:\.{2,}|…)([?!])", "${1}.."),
                // Three or more dots become «…»; «?..» and «!..» have two dots and stay as they are.
                tpl(r"\.{3,}", "…"),
                // An ellipsis (or «?..», «!..») glued between a word and the next word, number, or opening
                // quote/bracket gets a space after it: «ушла…и не вернулась» → «ушла… и не вернулась». A leading
                // ellipsis («…и тогда») has no word before it and is not touched.
                tpl(r"(\p{L})(…|[?!]\.\.)([\p{L}\d«„(])", "${1}${2} ${3}"),
            ],
        },
        Rule {
            id: "etc_ellipsis", group: G_PUNCT, title: "«etc...» → «etc.»", class: Punct, presets: FROM_PUNCT,
            hint: "убрать многоточие после «etc»: «etc...», «etc…» → «etc.».",
            // Jacques André, table 2: one writes «etc.», never «etc…» nor «etc.…»; English usage agrees (the
            // abbreviation already says that the list goes on).
            scope: Scope::Latin,
            kind: Kind::Replace,
            steps: vec![tpl(r"\b(etc)(?:\.{2,}|\.?…)", "${1}.")],
        },
        Rule {
            id: "hyphen_nibud", group: G_SYMBOLS, title: "Дефис перед «-нибудь»", class: Dash, presets: FROM_PROOF,
            hint: "поставить дефис перед «нибудь»: «кто нибудь» → «кто-нибудь».",
            // A letter, then either a hyphen with optional spaces around it or plain spaces, then «нибудь» as a whole
            // word. «нибудь» is never a separate word, so the hyphen is always right.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // The Ukrainian-looking misspelling «-небудь» is corrected first, in both cases, keeping whatever
                // separator stands between the word and the particle: a letter, a spaced or bare hyphen or plain
                // spaces (captured as group 1), and «небудь» as a whole word.
                tpl(r"(\p{L}(?:[ \t]*-[ \t]*|[ \t]+))небудь\b", "${1}нибудь"),
                tpl(r"(\p{L}(?:[ \t]*-[ \t]*|[ \t]+))НЕБУДЬ\b", "${1}НИБУДЬ"),
                tpl(r"(?i)(\p{L})(?:[ \t]*-[ \t]*|[ \t]+)(нибудь)\b", "${1}-${2}"),
            ],
        },
        Rule {
            id: "hyphen_ka", group: G_SYMBOLS, title: "Дефис перед «-ка», «-кась»: «пошли-ка»", class: Dash,
            hint: "поставить дефис перед частицами «ка» и «кась»: «пошли ка» → «пошли-ка».",
            presets: FROM_PROOF,
            // A letter, spaces, and the particle «ка»/«кась»/«кася» as a whole word. «-де» is deliberately absent:
            // «Сирано де Бержерак» would suffer.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(r"(?i)(\p{L})[ \t]+(ка|кась|кася)\b", "${1}-${2}")],
        },
        Rule {
            id: "hyphen_de", group: G_SYMBOLS, title: "Дефис перед «-де»? («шлю-де поклон», но «Сирано де Бержерак»)",
            hint: "предложить дефис перед частицей «де»: «шлю де поклон» → «шлю-де поклон», но не в «Сирано де \
                Бержерак».",
            class: Dash, presets: STRICT_ONLY,
            // A letter, spaces, and «де» as a whole word. Ambiguous: the particle «-де» («он-де не виноват») and the
            // French particle in names look the same, so the user decides each time.
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"(?i)(\p{L})[ \t]+(де)\b", "${1}-${2}")],
        },
        Rule {
            id: "hyphen_koe", group: G_SYMBOLS, title: "«Кое-кто», «кое\u{A0}с\u{A0}кем», «кое-о-чём» → «кое\u{A0}о\u{A0}чём»",
            hint: "расставить дефисы после «кое» и «кой»: «кое кто» → «кое-кто»; с предлогом — раздельно: «кое-о-чём» \
                → «кое~о~чём».",
            class: Dash, presets: FROM_PROOF,
            // «кое»/«кой», a hyphen or spaces, the next word, and an optional hyphen after it. The function hyphenates
            // only before pronouns («кое-кто», «кой-куда»), ties prepositions with no-break spaces («кое с кем»,
            // «кое-о-чём» → «кое о чём»), and leaves everything else alone («на кой чёрт»).
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![func(r"(?i)\b(кое|кой)(?:[ \t\u{A0}]*-[ \t\u{A0}]*|[ \t\u{A0}]+)(\p{L}+)(-)?", koe_replacement)],
        },
        Rule {
            id: "hyphen_to_libo_spaced", group: G_SYMBOLS, title: "Дефис с пробелами: «кто - то», «как -либо» → «кто-то»?",
            hint: "предложить убрать пробелы вокруг дефиса перед «то», «либо»: «кто - то» → «кто-то».",
            class: Dash, presets: FROM_PROOF,
            // An interrogative pronoun or adverb (see `PRONOUNS_TO_LIBO`), a hyphen with spaces on either side or
            // both, and «то»/«либо» as a whole word. Runs before `hyphen_to_dash`, which would otherwise turn
            // «как - то» into «как — то». Ambiguous: «Кто - то чудовище?» may be a dash typed as a hyphen.
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![tpl(&format!(r"(?i)\b({PRONOUNS_TO_LIBO})[ \t]*-[ \t]*(то|либо)\b"), "${1}-${2}")],
        },
        Rule {
            id: "hyphen_to_libo", group: G_SYMBOLS, title: "Нет дефиса: «кто то», «как либо» → «кто-то»?",
            hint: "предложить дефис перед «то», «либо»: «кто то» → «кто-то», «как либо» → «как-либо».",
            class: Dash, presets: STRICT_ONLY,
            // The same pronouns followed by «то»/«либо» after plain spaces. Ambiguous: «Кто то дивное чудовище?» is a
            // perfectly correct sentence without a hyphen, so every place is offered to the user.
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![tpl(&format!(r"(?i)\b({PRONOUNS_TO_LIBO})[ \t]+(то|либо)\b"), "${1}-${2}")],
        },
        Rule {
            id: "hyphen_iz_za", group: G_SYMBOLS, title: "«из за», «из под», «по над» → «из-за», «из-под», «по-над»",
            hint: "поставить дефис в составных предлогах: «из за» → «из-за», «из под» → «из-под», «по над» → \
                «по-над».",
            class: Dash,
            presets: FROM_PROOF,
            // «из» as a whole word, then either a hyphen with optional spaces around it or plain spaces, then «за» or
            // «под» as a whole word. The compound prepositions are never written apart, and a spaced hyphen here must
            // be settled before `hyphen_to_dash` turns «из - за» into a dash.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"(?i)\b(из)(?:[ \t]*[-–][ \t]*|[ \t]+)(за|под)\b", "${1}-${2}"),
                // The same for the rarer, poetic «по-над» and «по-за» («по-над рекой», «по-за домом»); the closing `\b`
                // keeps «по надписи» and «по заявке» intact.
                tpl(r"(?i)\b(по)(?:[ \t]*[-–][ \t]*|[ \t]+)(над|за)\b", "${1}-${2}"),
            ],
        },
        Rule {
            id: "hyphen_compounds_uk", group: G_PROOF, title: "«з за», «з під», «хто небудь», «все таки» → «з-за», «з-під», «хто-небудь», «все-таки»",
            hint: "поставить дефис в украинских составных предлогах и частицах: «з за» → «з-за», «із під» → «із-під», \
                «хто небудь» → «хто-небудь», «все таки» → «все-таки».",
            class: Dash, presets: FROM_PROOF,
            // Ukrainian orthography (Український правопис, 2019): the compound prepositions «з-за», «з-під», «з-над»,
            // «з-поміж», «з-понад», «з-посеред» (also with «із»), the particle «-небудь», and «-таки» after «все»,
            // «так», «знову», «досить» are hyphenated; none of the spaced forms is a word of its own. («Будь-»
            // and «казна-» are left out: «будь що» may be an imperative.)
            scope: Scope::Ukrainian,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"(?i)\b(з|із)[ \t]+(за|під|над|поміж|понад|посеред)\b", "${1}-${2}"),
                tpl(r"(?i)\b(хто|кого|кому|ким|кім|що|чого|чому|чим|чім|який|яка|яке|які|якого|якої|якому|якій|яким|якими|яких|чий|чия|чиє|чиї|чийого|чиєї|де|куди|коли|звідки|як|скільки)[ \t]+(небудь)\b", "${1}-${2}"),
                tpl(r"(?i)\b(все|так|знову|досить)[ \t]+(таки)\b", "${1}-${2}"),
            ],
        },
        Rule {
            id: "hyphen_one_sided", group: G_SYMBOLS,
            hint: "исправить дефис, прилипший с одной стороны: «когда- то» → «когда-то»; «двух- и трёхосновные» — с \
                неразрывным пробелом.",
            title: "Однобокий дефис: «двух-\u{A0}и трёх…», «когда- то» → «когда-то»", class: Dash, presets: FROM_PROOF,
            // Runs before `hyphen_to_dash` and `orphan_hyphen`, so that the certain cases are settled first.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // 1. A hanging hyphen before «и», «или», «либо» («двух- и трёхколёсные») stays a hyphen and is tied
                //    to the conjunction with a no-break space, so that the line never breaks right after «двух-».
                tpl(r"([а-яА-ЯёЁ])-[ \t]+((?i:и|или|либо)\b)", "${1}-\u{A0}${2}"),
                // 2. A one-sided hyphen before a particle is glued: «когда- то», «зачем -то», «всё- таки».
                tpl(r"([а-яА-ЯёЁ])(?:-[ \t]+|[ \t]+-)((?i:то|либо|нибудь|ка|кась|таки)\b)", "${1}-${2}"),
            ],
        },
        Rule {
            id: "hyphen_spaced_latin", group: G_PROOF, title: "Дефис с пробелами: «so- called», «well -known», «self - made» → «so-called»?",
            hint: "предложить убрать пробелы вокруг дефиса в составном слове: «so- called» → «so-called», «well \
                -known» → «well-known», «self - made» → «self-made»; «two- and three-year» остаётся.",
            class: Dash, presets: FROM_PROOF,
            // Three forms, all only offered, since a spaced hyphen may also be a dash typed carelessly:
            //   a hyphen spaced on both sides after a common first element (self, well, so, half, non, semi…, and
            //   French demi, mi, sous, arrière…): «self - made»; it must run before the dash rules, which would
            //   otherwise make it a dash;
            //   a hyphen glued to the first word only: «so- called», unless the next word is «and», «or», «to», «et»,
            //   «ou», or «à»: a suspended hyphen, «two- and three-year» (`suspended_hyphen`);
            //   a hyphen glued to the second word only, before at least three lower-case letters: «well -known»
            //   (two letters, as in «ls -la», are more likely a command-line option).
            scope: Scope::Latin,
            kind: Kind::Ambiguous,
            steps: vec![
                tpl(
                    r"(?i)\b(self|well|so|half|ill|ex|non|co|semi|anti|quasi|cross|mid|multi|vice|demi|mi|sous|néo|arrière|avant|après|contre)[ \t]+-[ \t]+(\p{L})",
                    "${1}-${2}",
                ),
                // The French pronoun and demonstrative suffixes, «lui - même», «celui - ci».
                tpl(r"(\p{L})[ \t]+-[ \t]+((?i:même|mêmes|ci|là))\b", "${1}-${2}"),
                func(r"(\p{L})-[ \t]+(\p{L}+)", suspended_hyphen),
                tpl(r"(\p{L}{2})[ \t]+-(\p{Ll}{3})", "${1}-${2}"),
            ],
        },
        Rule {
            id: "hyphen_taki", group: G_SYMBOLS, title: "«-таки»: «всё-таки», «опять-таки», но «он таки пришёл»",
            hint: "поставить дефис перед «таки» после наречий и частиц: «всё таки», «все таки» → «всё-таки», \
                «все-таки», но «он таки пришёл» без дефиса.",
            class: Dash, presets: FROM_PROOF,
            // The particle takes a hyphen after adverbs, particles, and verbs («добился-таки»), but is written apart
            // after pronouns and nouns («он таки пришёл»). Verbs cannot be recognised by a regex, so the hyphen is
            // only added after the adverbs that form fixed compounds with «-таки», «всё» included in its spelling
            // without «ё» («все таки» is almost always «всё-таки» typed without the dots).
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"(?i)\b(всё|все|так|опять|довольно|прямо|вновь|снова|наконец)[ \t]+(таки)\b", "${1}-${2}"),
                // A personal pronoun in any case (я, меня, мне, мной, мною, ты, тебя, тебе, тобой, он, его, него, ему,
                // нему, им, ним, нём, она, её, неё, ей, ней, ею, нею, оно, мы, нас, нам, нами, вы, вас, вам, вами,
                // они, их, них, ими, ними), a hyphen with optional spaces, and «таки»: the hyphen goes.
                tpl(
                    r"(?i)\b(я|меня|мне|мной|мною|ты|тебя|тебе|тобой|тобою|он|она|оно|они|н?его|н?ему|н?им|нём|н?её|н?ей|н?ею|мы|вы|нас|вас|нам|вам|нами|вами|н?их|н?ими)[ \t]*-[ \t]*(таки)\b",
                    "${1} ${2}",
                ),
            ],
        },
        Rule {
            id: "orphan_hyphen", group: G_SYMBOLS, title: "Прочие однобокие дефисы «слово- слово» → тире?", class: Dash,
            hint: "предложить считать тире оставшиеся однобокие дефисы: «слово- слово» → «слово — слово».",
            presets: FROM_PROOF,
            // A hyphen touching one word and separated from the other by spaces, after the certain cases above are
            // settled. Ambiguous: by default (CLAUDE.md) it is a dash, but it may be a hyphen with a typo.
            // ChkTeX Rule 8: a hyphen glued to one word only is offered as a dash.
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            // Any dash-like character counts: hyphen, en dash, figure dash (U+2012), minus (U+2212).
            steps: vec![
                tpl(r"([а-яА-ЯёЁ])[-–‒−][ \t]+([а-яА-ЯёЁ])", "${1}\u{A0}— ${2}"),
                tpl(r"([а-яА-ЯёЁ])[ \t]+[-–‒−]([а-яА-ЯёЁ])", "${1}\u{A0}— ${2}"),
            ],
        },
        Rule {
            id: "dash_between_letters", group: G_STRICT_AMB, title: "Тире или минус между строчными буквами → дефис?",
            hint: "предложить дефис вместо тире или минуса между строчными буквами: «красно—белый» → «красно-белый».",
            class: Dash, presets: STRICT_ONLY,
            // «чёрно—белый», «что–то»: a dash-like character glued between two lower-case letters is most likely a
            // hyphen. A capital after it («Бойля—Мариотта») is a joint name and is not matched.
            // ChkTeX Rule 8: a dash between two lower-case letters is offered as a hyphen.
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"([а-яё])[–‒—−]([а-яё])", "${1}-${2}")],
        },
        Rule {
            id: "month_range", group: G_SYMBOLS, title: "Диапазон месяцев: «апреле-мае» → «апреле—мае»", class: Dash,
            hint: "поставить тире без пробелов между названиями месяцев: «в апреле-мае» → «в апреле—мае», \
                «ноября - декабря» → «ноября—декабря».",
            presets: FROM_PUNCT,
            // (?i)\b(MONTHS)                  a month in any case form (see `MONTHS`) as a whole word, any letter case;
            // [ \t\u{A0}]*[-–—‒][ \t\u{A0}]*  a hyphen or any dash, with or without spaces around it;
            // (MONTHS)\b                      another month.
            // The limits of a period are joined by an em dash without spaces, as in «Москва—Пекин». The rule runs
            // before `hyphen_to_dash`, which would otherwise turn «апрель - май» into a spaced dash.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(&format!(r"(?i)\b({MONTHS})[ \t\u{{A0}}]*[-–—‒][ \t\u{{A0}}]*({MONTHS})\b"), "${1}—${2}")],
        },
        Rule {
            id: "gost", group: G_SYMBOLS,
            title: "ГОСТ: «Гост 5773-90» → «ГОСТ\u{A0}5773-90», неразрывно, с дефисом, а не тире",
            hint: "писать «ГОСТ» прописными и привязывать к номеру, не превращая дефис номера в тире: «Гост 5773-90» → \
                «ГОСТ~5773-90», «гост р 52289-2004» → «ГОСТ~Р~52289-2004».",
            class: Other, presets: FROM_PUNCT,
            // \b(?i:гост)\b[ \t\u{A0}]*        the word «ГОСТ» in any letter case and the spaces after it;
            // ((?i:р)[ \t\u{A0}]+)?            an optional «Р» (a national standard), group 1;
            // ((?:ISO|ИСО|IEC|МЭК|EN)(?:/(?:IEC|МЭК))?[ \t\u{A0}]+)?   an optional international prefix, group 2;
            // (\d+(?:\.\d+)*)                  the number, possibly dotted: «5773», «7.1», «2.105», group 3;
            // (?:[ \t]*[-–—‒‑][ \t]*(\d{2,4}))?\b   an optional year after a hyphen or any dash, group 4.
            // See `gost_fix`: the parts are tied by no-break spaces, and the year follows a non-breaking hyphen
            // (U+2011), which no range rule takes for a dash and which LaTeX gets as `"~`.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![func(
                r"\b(?i:гост)\b[ \t\u{A0}]*((?i:р)[ \t\u{A0}]+)?((?:ISO|ИСО|IEC|МЭК|EN)(?:/(?:IEC|МЭК))?[ \t\u{A0}]+)?(\d+(?:\.\d+)*)(?:[ \t]*[-–—‒‑][ \t]*(\d{2,4}))?\b",
                gost_fix,
            )],
        },
        Rule {
            id: "phone_numbers", group: G_SYMBOLS, title: "Телефоны: «+7 (495) 123-45-67», «+380 44 123-45-67», «8 029 123-45-67»",
            hint: "сделать номер телефона неразрывным, чтобы он не переносился: «+7 (495) 123-45-67».",
            class: Other, presets: FROM_PUNCT,
            // Russian, Ukrainian, and Belarusian numbers, with the country code or the national prefix (see
            // `phone_pattern`), and local numbers «123-45-67», «12-34-56» joined by hyphens or dashes. The grouping
            // chosen by the author is kept; dashes inside become hyphens, spaces become no-break, and brackets
            // around the area code get spaces: «+7(495)123–45–67» → «+7 (495) 123-45-67», unbreakable.
            // Runs before the ranges, so that «555–35–35» is no range and «495 123» no thousands.
            scope: Scope::Cyrillic,
            kind: Kind::Replace,
            steps: vec![
                func(&phone_pattern(), phone_fix),
                // A local number: two or three digits and two pairs, joined by hyphens or dashes (spaces around them
                // allowed). The guard before it (captured and put back) must not be a digit, a no-break space, «+»,
                // «)», a dash, «.», «,», or «/», so that the tail of a number handled above is not matched again.
                func(
                    r"(^|[^\d\u{A0}+)\-–‒−—.,/])(\d{2,3}[ \t]*[-–‒−—][ \t]*\d{2}[ \t]*[-–‒−—][ \t]*\d{2})\b",
                    local_phone_fix,
                ),
            ],
        },
        Rule {
            id: "minus_in_formula", group: G_SYMBOLS,
            title: "Минус в выражении со знаком «=»: «5 - 3 = 2» → «5 − 3 = 2»",
            hint: "поставить знак минуса между числами, если рядом стоит знак равенства: «5 - 3 = 2» → «5 − 3 = 2», \
                «x = 10-4» → «x = 10−4»; без «=» остаётся тире диапазона: «5-10» → «5–10».",
            class: Dash, presets: FROM_PUNCT,
            // (=[ \t\u{A0}]*)?   an optional equals sign before the expression, group 1;
            // (\d+(?:[.,]\d+)?(?:[ \t\u{A0}]*[-–—‒−+×*/:·][ \t\u{A0}]*\d+(?:[.,]\d+)?)+)   group 2: two or more numbers
            //                    (each with an optional fraction) joined by arithmetic signs or dashes;
            // ([ \t\u{A0}]*=)?   an optional equals sign after it, group 3.
            // Only an expression standing next to «=» is taken for arithmetic (see `minus_fix`); elsewhere «5-10» and
            // «5 - 10» stay ranges for `number_range` and `hyphen_to_dash`, which run later and never touch «−».
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![func(
                r"(=[ \t\u{A0}]*)?(\d+(?:[.,]\d+)?(?:[ \t\u{A0}]*[-–—‒−+×*/:·][ \t\u{A0}]*\d+(?:[.,]\d+)?)+)([ \t\u{A0}]*=)?",
                minus_fix,
            )],
        },
        Rule {
            id: "year_range", group: G_SYMBOLS, title: "Диапазон лет «1991–1999» через короткое тире", class: Dash,
            hint: "поставить короткое тире в диапазоне лет: «1991-1999» → «1991–1999».",
            presets: FROM_PUNCT,
            // Two four-digit numbers joined by a hyphen or any dash, with optional spaces: an en dash without spaces.
            // ChkTeX Rule 8: an en dash between the years of a range.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![tpl(r"\b(\d{4})[ \t]*[-–—][ \t]*(\d{4})\b", "${1}–${2}")],
        },
        Rule {
            id: "roman_range", group: G_SYMBOLS, title: "Диапазон веков «XIX–XX\u{A0}вв.» через короткое тире", class: Dash,
            hint: "поставить короткое тире в диапазоне римских чисел: «XIX-XX вв.» → «XIX–XX~вв.».",
            presets: FROM_PUNCT,
            // Two Roman numerals (Latin I, V, X, L, C as whole words) joined by a hyphen or any dash with optional
            // spaces, followed by «в.», «вв.», «вв» without its dot, «век…», or «столет…» (captured as group 3 with
            // its spaces), or by a glued «в» («XX-XXIв»), which cannot be the preposition. The trailing word is
            // required: without it «C - D» or «I - V» in an English text would be caught too.
            // ChkTeX Rule 8: an en dash between the Roman numerals of a range.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(
                r"\b([IVXLC]+)[ \t]*[-–—][ \t]*([IVXLC]+)([ \t\u{A0}]*(?:вв?\.|вв\b|век|столет)|в\b)",
                "${1}–${2}${3}",
            )],
        },
        Rule {
            id: "number_range", group: G_SYMBOLS, title: "Диапазон чисел «5-10» → «5–10» (не телефоны и даты)",
            hint: "поставить короткое тире в диапазоне чисел: «5-10» → «5–10» (не трогая телефоны и даты).",
            class: Dash, presets: FROM_PROOF,
            // (^|[^\d\-])   a start or a character that is neither a digit nor a hyphen (captured and put back);
            // ([1-9]\d*)-([1-9]\d*)   two numbers without leading zeros joined by a hyphen;
            // ($|[^\d\-])   an end or, again, neither a digit nor a hyphen.
            // The guards exclude chains such as phone numbers «555-35-35» and ISO dates «2024-12-05». The step is
            // repeated because the trailing guard character is consumed: «1-2,3-4» needs a second pass for «3-4».
            // ChkTeX Rule 8: an en dash, not a hyphen, between the numbers of a range.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"(^|[^\d\-])([1-9]\d*)-([1-9]\d*)($|[^\d\-])", "${1}${2}–${3}${4}"),
                tpl(r"(^|[^\d\-])([1-9]\d*)-([1-9]\d*)($|[^\d\-])", "${1}${2}–${3}${4}"),
            ],
        },
        Rule {
            id: "hyphen_to_dash", group: G_SYMBOLS, title: "Дефис между пробелами → тире", class: Dash,
            hint: "конвертировать конструкции вроде « - » в « — »: «Москва - столица» → «Москва~— столица».",
            presets: FROM_PUNCT,
            // ChkTeX Rule 8: the length of a dash depends on its place; Russian usage wants a spaced em dash between
            // words and a closed en dash between numbers.
            scope: Scope::Pages(&["ru", "uk", "fr"]),
            kind: Kind::Replace,
            steps: vec![
                // A dash-like sign opening a line is a dialogue dash, followed by a no-break space: one to three
                // hyphens need a space after them («-то» from a broken line is not dialogue), an en dash, figure dash,
                // minus, or em dash may be glued to the word. A digit after it («−5 °C») is a number, not dialogue.
                tpl(r"(?m)^[ \t]*(?:-{1,3}[ \t]+|[–‒−—][ \t]*)([^\s\d\-–‒−—])", "—\u{A0}${1}"),
                // Between two numbers only an en dash without spaces is right: «5 - 9», «5 — 9», «5–9», «5 –9» →
                // «5–9». A spaced hyphen or any dash counts (an unspaced hyphen «5-9» is left to `number_range`);
                // the minus sign «−» is meant as a minus and is left alone. In LaTeX formulae are protected.
                tpl(r"(\d)(?:[ \t]+-{1,3}[ \t]+|[ \t]*[–‒—][ \t]*)(\d)", "${1}–${2}"),
                // One to three hyphens, an en dash, or a figure dash surrounded by spaces after a word: an em dash.
                tpl(r"(\S)[ \t]+(?:-{1,3}|[–‒])[ \t]+", "${1} — "),
                // The same at the end of a line (the verse form, «Тире в конце строки»): a hyphen at a line end that
                // is separated from the word by a space cannot be a word-break hyphen, which is always glued.
                tpl(r"(?m)(\S)[ \t]+(?:-{1,3}|[–‒])[ \t]*$", "${1} —"),
                // A minus surrounded by spaces is a dash only between letters; between numbers it is a minus.
                tpl(r"(\p{L})[ \t]+−[ \t]+(\p{L})", "${1} — ${2}"),
                // An em dash glued to one word only: «слово— слово», «слово —слово» get their missing space.
                tpl(r"(\S)—[ \t]+", "${1} — "),
                tpl(r"(\S)[ \t]+—(\S)", "${1} — ${2}"),
            ],
        },
        Rule {
            id: "dash_british", group: G_SYMBOLS, title: "Тире между словами по-британски: «word – word»", class: Dash,
            hint: "поставить между словами короткое тире с пробелами, как принято в британском английском: «word - word», \
                «word—word» → «word~– word».",
            presets: FROM_PUNCT,
            // ChkTeX Rule 8 in its English form: the length of a dash depends on its place. British usage puts a
            // spaced en dash between words; the space before it is a no-break one, so that no line begins with the
            // dash (LaTeX `word~-- word`). A closed em dash between words, «word—word», becomes one as well. Only
            // for British English (see `BRITISH_RULES`); `dash_american` is its counterpart.
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![
                // Between two numbers only a closed en dash is right: «5 - 9», «5 — 9» → «5–9».
                tpl(SPACED_DASH_BETWEEN_NUMBERS, "${1}–${2}"),
                // One to three hyphens, an en dash, a figure dash, or an em dash, spaced, after a word. The next word
                // is not captured, so that «a - b - c» is caught in one pass.
                tpl(r"(\S)[ \t\u{A0}]+(?:-{1,3}|[–‒—])[ \t]+", "${1}\u{A0}– "),
                // A closed em dash between two letters: «word—word» → «word~– word».
                tpl(r"(\p{L})—(\p{L})", "${1}\u{A0}– ${2}"),
                // The same at the end of a line.
                tpl(r"(?m)(\S)[ \t\u{A0}]+(?:-{1,3}|[–‒—])[ \t]*$", "${1}\u{A0}–"),
                // An em dash spaced on one side only: «word— word», «word —word».
                tpl(r"(\S)—[ \t]+", "${1}\u{A0}– "),
                tpl(r"(\S)[ \t\u{A0}]+—(\S)", "${1}\u{A0}– ${2}"),
            ],
        },
        Rule {
            id: "dash_american", group: G_SYMBOLS, title: "Тире между словами по-американски: «word—word»", class: Dash,
            hint: "поставить между словами длинное тире без пробелов, как принято в американском английском: «word - \
                word» → «word—word».",
            presets: FROM_PUNCT,
            // ChkTeX Rule 8 in its American form: a closed em dash between words (LaTeX `word---word`). The patterns
            // are those of `dash_british`; only the replacements differ. Only for American English (see
            // `AMERICAN_RULES`).
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![
                tpl(SPACED_DASH_BETWEEN_NUMBERS, "${1}–${2}"),
                tpl(r"(\S)[ \t\u{A0}]+(?:-{1,3}|[–‒—])[ \t]+", "${1}—"),
                tpl(r"(?m)(\S)[ \t\u{A0}]+(?:-{1,3}|[–‒—])[ \t]*$", "${1}—"),
                tpl(r"(\S)—[ \t]+", "${1}—"),
                tpl(r"(\S)[ \t\u{A0}]+—(\S)", "${1}—${2}"),
            ],
        },
        Rule {
            id: "symbols", group: G_SYMBOLS, title: "Символы: (c) и (с) ©, (r) ®, (tm) ™, +- и -+ ±", class: Other,
            hint: "заменить буквенные заменители символами: «(c)» → «©», «(r)» → «®», «(tm)» → «™», «+-» → «±».",
            presets: FROM_PROOF,
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![
                // «(c)», the Cyrillic «(с)» typed by mistake, either case, with an optional space inside: «( c )».
                tpl(r"(?i)\([ \t]?[cс][ \t]?\)", "©"),
                tpl(r"(?i)\(r\)", "®"),
                tpl(r"(?i)\(tm\)", "™"),
                // «+-» or «-+» before a number, with an optional space between: «-+ 3» → «±3». The reversed form is
                // accepted only before a digit, lest an ASCII frame «--+--» be spoilt.
                tpl(r"(?:\+-|-\+)[ \t]?(\d)", "±${1}"),
                // Any other «+-» is a plus-minus too (alone in a table cell), unless another «+», «-», or «>» is
                // glued to it: «--+--» is an ASCII frame and «+->» an arrow.
                tpl(r"(?m)(^|[^+\-])\+-($|[^+\->])", "${1}±${2}"),
            ],
        },
        Rule {
            id: "smileys_proposed", group: G_SYMBOLS, title: "Смайлики «:)», «;-(», «:D», «))», «(((» — удалить?",
            hint: "предложить удалить смайлики: «Привет :)» → «Привет», «Ура)))» → «Ура».",
            class: Other, presets: PROOF_ONLY,
            // [ \t]*                      the spaces before the face, which go with it;
            // [:;]-?(?:[()\[\]]+|[DРP]\b) eyes, an optional nose, and a mouth of brackets or a letter D, Р, P;
            // \){2,}|\({2,}               or a bare run of brackets, the Runet's «))» and «(((».
            // `smiley_remover` keeps the brackets a run may close (or open) on its line, «(см. (рис. 1))», and a face
            // glued to a letter, «Внимание:(см. ниже)». In mode 3 each place is only offered; in mode 4 see below.
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![contextual(r"[ \t]*(?:[:;]-?(?:[()\[\]]+|[DРP]\b)|\){2,}|\({2,})", smiley_remover)],
        },
        Rule {
            id: "smileys_removed", group: G_SYMBOLS, title: "Смайлики «:)», «;-(», «:D», «))», «(((» — удалить без вопросов",
            hint: "удалить смайлики без вопросов: «Привет :)» → «Привет», «Ура)))» → «Ура».",
            class: Other, presets: STRICT_ONLY,
            // The same pattern and the same decisions as `smileys_proposed`, applied at once.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![contextual(r"[ \t]*(?:[:;]-?(?:[()\[\]]+|[DРP]\b)|\){2,}|\({2,})", smiley_remover)],
        },
        Rule {
            id: "multiplication", group: G_SYMBOLS, title: "Знак умножения: «3x4», «3 * 4», «3 Х 4» → «3\u{202F}×\u{202F}4»",
            hint: "поставить знак умножения: «3x4», «3 * 4» → «3\\,×\\,4».",
            class: Other, presets: FROM_PUNCT,
            // (^|[^\p{L}\d.,])            a guard: no letter or number glued on the left («SP2 x64» is no product);
            // (\d+(?:[.,]\d+)?)          the left factor, possibly a decimal fraction;
            // ([ \t\u{A0}]*)([xхXХ*×])([ \t\u{A0}]*)   the sign — Latin or Cyrillic «x», «*», or «×» — with spaces;
            // (\d+(?:[.,]\d+)?)          the right factor;
            // ([^A-WYZa-wyz\d]|$)        no Latin letter but «x» after it (a Cyrillic unit «10x20см» is welcome),
            //                            so that the hexadecimal «0x1F» is no product either.
            // The sign becomes «×» between two narrow no-break spaces. The step runs twice, because the guard after
            // the right factor is consumed: «3x4x5» needs a second pass for «4x5».
            // ChkTeX Rule 29: the multiplication sign, not a letter x, between numbers.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![
                func(r"(^|[^\p{L}\d.,])(\d+(?:[.,]\d+)?)([ \t\u{A0}]*)([xхXХ*×])([ \t\u{A0}]*)(\d+(?:[.,]\d+)?)([^A-WYZa-wyz\d]|$)", multiplication),
                func(r"(^|[^\p{L}\d.,])(\d+(?:[.,]\d+)?)([ \t\u{A0}]*)([xхXХ*×])([ \t\u{A0}]*)(\d+(?:[.,]\d+)?)([^A-WYZa-wyz\d]|$)", multiplication),
            ],
        },
        Rule {
            id: "unit_powers", group: G_SYMBOLS, title: "Квадратные и кубические единицы: «5 м2» → «5 м²», «см^3» → «см³»",
            hint: "поставить надстрочные степени у единиц: «5 м2» → «5~м²», «см^3» → «см³».",
            class: Other, presets: FROM_PROOF,
            // A digit, optional spaces, an optional metric prefix (мк, м, с, д, к) and «м» (captured together as
            // group 1), an optional caret, and the power 2 or 3 standing alone (`\b` stops at «м23» and «м2а»).
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"(\d[ \t\u{A0}]*(?:мк|м|с|д|к)?м)\^?2\b", "${1}²"),
                tpl(r"(\d[ \t\u{A0}]*(?:мк|м|с|д|к)?м)\^?3\b", "${1}³"),
                // The same with Latin unit symbols: «5 m2», «cm^3», «µm2».
                tpl(r"(\d[ \t\u{A0}]*(?:µ|m|c|d|k)?m)\^?2\b", "${1}²"),
                tpl(r"(\d[ \t\u{A0}]*(?:µ|m|c|d|k)?m)\^?3\b", "${1}³"),
            ],
        },
        Rule {
            id: "degrees", group: G_SYMBOLS, title: "Градусы: «20°С», «20 ° c» → «20\u{202F}°C» (латинская C), «°F»",
            hint: "исправить знак градуса: «20°С» (кириллическая С) → «20\\,°C», «20 ° c» → «20\\,°C».",
            class: Other, presets: FROM_PUNCT,
            // (\d)                       the last digit of the temperature;
            // [ \t\u{A0}\u{202F}]*       any spaces, ordinary or special, between it and the sign;
            // °[ \t]*                    the degree sign, possibly with a space typed after it;
            // ([CcСсFf])\b               the scale as a whole word: the Latin «C», the Cyrillic «С» (a frequent slip),
            //                            or Fahrenheit. «45°» (an angle) has no letter and is not touched.
            // The replacement puts a narrow no-break space before «°» and the Latin capital after it.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![func(r"(\d)[ \t\u{A0}\u{202F}]*°[ \t]*([CcСсFf])\b", degrees_replacement)],
        },
        Rule {
            id: "math_signs", group: G_SYMBOLS, title: "«<=» ≤, «>=» ≥, «!=» ≠, «~=» ≈, «->» →, «<-» ←", class: Other,
            hint: "заменить сочетания знаков символами: «<=» → «≤», «>=» → «≥», «!=» → «≠», «~=» → «≈», «->» → «→».",
            presets: FROM_PROOF,
            // Each sign between two non-space characters, with optional spaces around it, becomes the proper symbol
            // with a no-break space before it and an ordinary one after it, as in the original Python typographer.
            // ([^\s<>=!~])   the character before is no part of a longer operator («<=>», «==»);
            // ([^\s<>=])     nor is the character after. Formulae in LaTeX are protected and never reach this rule.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"([^\s<>=!~])[ \t]*<=[ \t]*([^\s<>=])", "${1}\u{A0}≤ ${2}"),
                tpl(r"([^\s<>=!~])[ \t]*>=[ \t]*([^\s<>=])", "${1}\u{A0}≥ ${2}"),
                tpl(r"([^\s<>=!~])[ \t]*!=[ \t]*([^\s<>=])", "${1}\u{A0}≠ ${2}"),
                tpl(r"([^\s<>=!~])[ \t]*~=[ \t]*([^\s<>=])", "${1}\u{A0}≈ ${2}"),
                // «<-» or «<--», not part of «<->» or «<-->» (the character after is no «-» or «>»).
                tpl(r"([^\s<>\-])[ \t]*<--?[ \t]*([^\s\->])", "${1}\u{A0}← ${2}"),
                // «->» or «-->», not preceded by another «-» or «<» and not followed by «<» or «>».
                tpl(r"([^\s<>\-])[ \t]*-?->[ \t]*([^\s<>])", "${1}\u{A0}→ ${2}"),
            ],
        },
        Rule {
            id: "bullet_lines", group: G_SYMBOLS, title: "«* » в начале строки → маркер списка «• »", class: Other,
            hint: "заменить «* » в начале строки маркером списка: «* пункт» → «• пункт».",
            presets: FROM_PROOF,
            // (?m)^\*[ \t]+   an asterisk opening a line and followed by a space; «**жирный**» and a footnote
            // «слово*» are not matched.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![tpl(r"(?m)^\*[ \t]+", "• ")],
        },
        Rule {
            id: "primes", group: G_SYMBOLS, title: "Штрихи после чисел: «12''» → «12″», «5'30''» → «5′30″»", class: Other,
            hint: "заменить кавычки после чисел штрихами: «12''» → «12″», «5'30''» → «5′30″».",
            presets: FROM_PROOF,
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![
                // (\d)''   two apostrophes after a digit: a double prime (inches, seconds). `double_prime_replacer`
                // spares the closing quote of a LaTeX-style quotation «``в 1995''».
                contextual(r"(\d)''", double_prime_replacer),
                // (\d)'([ \t]?\d+″)   an apostrophe between a number and seconds already turned into «″»: a prime.
                tpl(r"(\d)'([ \t]?\d+″)", "${1}′${2}"),
            ],
        },
        Rule {
            id: "fractions", group: G_SYMBOLS, title: "Дроби со своим знаком в Юникоде: «1/2» → «½», «3/4» → «¾», «1/3» → «⅓»…",
            hint: "заменить простые дроби готовыми знаками: «1/2» → «½», «3/4» → «¾», «1/3» → «⅓».",
            class: Other, presets: FROM_PROOF,
            // (\d{1,2})/(\d{1,2})   a numerator and a denominator; `fraction_replacer` takes only those with a Unicode
            // vulgar fraction (½ ⅓ ⅔ ¼ ¾ ⅕ ⅖ ⅗ ⅘ ⅙ ⅚ ⅐ ⅛ ⅜ ⅝ ⅞ ⅑ ⅒) standing on their own: not in «1/2/2024», «11/2»,
            // «1,1/2», or «1/2.5».
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![contextual(r"(\d{1,2})/(\d{1,2})", fraction_replacer)],
        },
        Rule {
            id: "single_quotes", group: G_PUNCT, title: "Одинарные или смешанные кавычки: 'так', `так', ``так' → «так»?",
            hint: "предложить «ёлочки» вместо одинарных или смешанных кавычек: «'так'», «`так'» → ««так»».",
            class: Punct, presets: FROM_PUNCT,
            // ChkTeX Rules 32, 33, 34: a quotation opened by «'» instead of «`», closed by «`» instead of «'», or
            // opened and closed by marks of different kinds. In a Russian text any of them is most likely meant as «…»,
            // but linguists write glosses in single quotes, so it is only offered. The regex:
            //   `(^|[\s(\[«„“—\u{E000}\u{E001}])`   group 1: the start of a line or what may stand before a quotation;
            //   `([`'‘‚\u{E008}])`              group 2: the opening mark (`\u{E008}` is a decoded TeX ``);
            //   `([^\s`'‘’‚\u{E008}”]…)`        group 3: the quoted text, starting with no space; inside it, a quote
            //                                    mark is allowed only as an apostrophe followed by a letter («Bill's»);
            //   `([`'’‘”])`                      group 4: the closing mark.
            // The replacer refuses a plain ``…'' pair (that is `english_quotes`), a quotation ending in a space, and
            // a closing mark glued to a letter; it chooses «…» or, inside guillemets, „…“.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Ambiguous,
            steps: vec![contextual(
                r"(^|[\s(\[«„“—\u{E000}\u{E001}])([`'‘‚\u{E008}])((?:[^\s`'‘’‚\u{E008}”]|['’]\p{L})(?:[^`'‘’‚\u{E008}”\n]|['’]\p{L})*)([`'’‘”])",
                single_quote_resolver,
            )],
        },
        Rule {
            id: "apostrophe", group: G_PUNCT, title: "Машинописный апостроф ' → ’", class: Punct, presets: FROM_PUNCT,
            hint: "заменить машинописный апостроф типографским: «д'Артаньян» → «д’Артаньян», «Bill's» → «Bill’s».",
            // Only the letter before the apostrophe is captured, so that «rock'n'roll» is fixed in one pass: a
            // pattern capturing the letter after it too would swallow the «n» and miss the second apostrophe.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"(\p{L})'", "${1}’"),
                // ChkTeX Rule 19: the acute accent «´» (U+00B4) or a backtick between two letters is an apostrophe too:
                // «it´s», «д`Артаньян». At a word start a backtick opens a TeX quotation and is left alone.
                tpl(r"(\p{L})[´`](\p{L})", "${1}’${2}"),
            ],
        },
        Rule {
            id: "english_single_quotes", group: G_PUNCT, title: "Одинарные кавычки и апостроф в начале слова: 'word' → ‘word’, '90s → ’90s",
            hint: "заменить машинописные одинарные кавычки английскими, а машинописный апостроф в начале слова — типографским: \
                «'word'» → «‘word’», «'90s» → «’90s», «rock 'n' roll» → «rock ’n’ roll».",
            class: Punct, presets: FROM_PUNCT,
            // After `apostrophe`, which has turned every «'» after a letter into «’»; what is left of the straight
            // single quotes stands at a word start or after punctuation. The elisions are taken first, so that they
            // are not mistaken for opening quotes (Butterick, «Apostrophes»):
            //   `'(\d\d(?:s)?)\b`              two digits of a year, «'90s», «'21» → «’»;
            //   `'(n’|n'|(?:em|tis|…)\b)`     «'n'», «'em», «'tis», «'twas», «'til», «'cause» → «’»;
            //   `(^|[\s(\[“—–])'([\p{L}\d])`  after a line start, a space, a bracket, a quote, or a dash and before
            //                                 a letter or digit: an opening quote «‘» (its level, single or double, is
            //                                 then set by `quote_levels_british` or `quote_levels_american`);
            //   `([.,;:!?…)\]])'`              after punctuation: a closing «’».
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"(^|[^\p{L}\d’'])'(\d\d(?:s)?)\b", "${1}’${2}"),
                tpl(r"(?i)(^|[\s(\[“—–])'(n’|n'|(?:em|tis|twas|til|cause)\b)", "${1}’${2}"),
                tpl(r"(?m)(^|[\s(\[“—–])'([\p{L}\d])", "${1}‘${2}"),
                tpl(r"([.,;:!?…)\]])'", "${1}’"),
            ],
        },
        Rule {
            id: "english_quotes", group: G_PUNCT, title: "Английские кавычки “…” и ”…” → по русским правилам",
            hint: "заменить английские кавычки русскими: «“так”» → ««так»».",
            class: Punct, presets: FROM_PUNCT,
            // An opening “ or ” (InDesign) or the TeX opening quotes ``` `` ``` from LaTeX input (U+E008, see
            // `formats::QUOTE_TEX_OPEN`), any text without other quotes or a line break, and a closing ” (which is
            // also what the TeX `''` is decoded to). The pair becomes straight quotes, and the `quotes` rule right
            // after it chooses «» or „“ by the nesting depth.
            // ChkTeX Rule 34: English quotation marks are set the Russian way, each on its own side.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Replace,
            steps: vec![tpl(r#"[“”\u{E008}]([^“”„"«»\u{E008}\n]*)”"#, r#""${1}""#)],
        },
        Rule {
            id: "quotes", group: G_PUNCT, title: "Прямые кавычки → «ёлочки и „лапки“» по уровню", class: Punct,
            hint: "заменить прямые кавычки «ёлочками», а вложенные — „лапками“: «\"он \"так\"сказал\"» → ««он „так“ \
                сказал»».",
            presets: FROM_PUNCT,
            // Every straight quote; the replacer weighs all quotes of its line at once (see `quotes_resolver`) and
            // replaces them only if the line resolves unambiguously. The others are left to `quotes_unresolved`.
            // ChkTeX Rule 18: straight quotation marks become typographic ones.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Replace,
            steps: vec![contextual(r#"""#, quotes_resolver)],
        },
        Rule {
            id: "quote_levels", group: G_PUNCT, title: "Кавычки не того уровня: „такая «странная» вещь“ → «такая „странная“ вещь»",
            hint: "исправить уровни кавычек: «„такая «странная» вещь“» → ««такая „странная“ вещь»».",
            class: Punct, presets: FROM_PUNCT,
            // Every typographic quote; the paragraph is weighed as a whole by `relevel_quote_paragraph`, and the
            // quotes at the wrong level are replaced, provided the paragraph balances. After `quotes`, so that the
            // straight quotes it resolved count too.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Replace,
            steps: vec![contextual(r"[«»„“]", quote_levels_resolver)],
        },
        Rule {
            id: "quotes_unresolved", group: G_PUNCT, title: "Прямые кавычки, которые не удалось расставить: «» или „“?",
            hint: "подсветить прямые кавычки, уровень которых определить не удалось, и предложить варианты: «» или \
                „“.",
            class: Punct, presets: FROM_PUNCT,
            // The straight quotes that `quotes` left (an odd number in a line, quotes between spaces, a quotation
            // spanning lines) are offered one by one with the best guess of a simple depth counter:
            //   (?P<pre>^|[\s(\[«„/—–>-])?" a straight quote; after a line start, a space, an opening bracket, a
            //                               dash, or the end of an HTML tag it opens a quotation, otherwise closes;
            //   (?P<open>[«„]), (?P<close>[»“])   existing typographic quotes, counted to keep the depth right.
            // ChkTeX Rule 18: straight quotation marks that `quotes` could not place are offered.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Ambiguous,
            steps: vec![stateful(r#"(?m)(?P<pre>^|[\s(\[«„/—–>-])?"|(?P<open>[«„])|(?P<close>[»“])"#, quotes_replacer)],
        },
        Rule {
            id: "quotes_british", group: G_PUNCT, title: "Прямые кавычки по-британски: ‘…’, внутри “…”", class: Punct,
            hint: "заменить прямые кавычки британскими: снаружи одинарные, внутри двойные: «\"yes\"» → «‘yes’», \
                «\"a \"b\" c\"» → «‘a “b” c’».",
            presets: FROM_PUNCT,
            // The line-by-line resolver of `quotes` with the British marks (`BRITISH_QUOTES`). Existing double quotes
            // count as levels; single ones cannot be told from apostrophes at a glance and are set right afterwards
            // by `quote_levels_british`. Only for British English (see `BRITISH_RULES`).
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![contextual(r#"""#, british_quotes_resolver)],
        },
        Rule {
            id: "quotes_american", group: G_PUNCT, title: "Прямые кавычки по-американски: “…”, внутри ‘…’", class: Punct,
            hint: "заменить прямые кавычки американскими: снаружи двойные, внутри одинарные: «\"yes\"» → «“yes”», \
                «\"a \"b\" c\"» → «“a ‘b’ c”».",
            presets: FROM_PUNCT,
            // The same with the American marks (`AMERICAN_QUOTES`). Only for American English (`AMERICAN_RULES`).
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![contextual(r#"""#, american_quotes_resolver)],
        },
        Rule {
            id: "quote_levels_british", group: G_PUNCT, title: "Кавычки по-британски: “word” → ‘word’, внутри “…”",
            hint: "предложить британский порядок кавычек: снаружи одинарные, внутри двойные: «“a ‘b’ c”» → \
                «‘a “b” c’».",
            class: Punct, presets: FROM_PUNCT,
            // Every curly quote of a line is read by `relevel_quote_line` with a stack, and the marks at the wrong
            // level for British English are proposed: an American quotation pasted into a British text. A «’»
            // closes a level only after a «‘» and before no letter or digit, else it is an apostrophe («don’t»,
            // «’90s»); a plural possessive at the end of a quotation («‘the students’ books’») can still deceive
            // it, which is why the change is only offered. Only for British English (see `BRITISH_RULES`).
            scope: Scope::English,
            kind: Kind::Ambiguous,
            steps: vec![contextual(r"[“”‘’]", british_quote_levels)],
        },
        Rule {
            id: "quote_levels_american", group: G_PUNCT, title: "Кавычки по-американски: ‘word’ → “word”, внутри ‘…’",
            hint: "предложить американский порядок кавычек: снаружи двойные, внутри одинарные: «‘a “b” c’» → \
                «“a ‘b’ c”».",
            class: Punct, presets: FROM_PUNCT,
            // The same with the American marks. Only for American English (see `AMERICAN_RULES`).
            scope: Scope::English,
            kind: Kind::Ambiguous,
            steps: vec![contextual(r"[“”‘’]", american_quote_levels)],
        },
        Rule {
            id: "french_quotes", group: G_PUNCT, title: "Кавычки по-французски: «…», внутри “…”", class: Punct,
            hint: "заменить прямые кавычки французскими «ёлочками», вложенные — английскими, и исправить уровни: \
                «\"a \"b\" c\"» → ««a “b” c»», «“a”» → ««a»».",
            presets: FROM_PUNCT,
            // Imprimerie nationale and Jacques André: « guillemets » outside, “anglais” inside. First the straight
            // quotes, by the resolver of `quotes` with the French marks (`FRENCH_QUOTES`); then every « » “ ” of a
            // line is read with a stack and the marks at the wrong level are replaced (`relevel_quote_line`): an
            // English “citation” at the top level becomes « citation ». French has no apostrophe among these marks,
            // so the levels need not be offered.
            scope: Scope::French,
            kind: Kind::Replace,
            steps: vec![contextual(r#"""#, french_quotes_resolver), contextual(r"[«»“”]", french_quote_levels)],
        },
        Rule {
            id: "space_around_brackets", group: G_PUNCT, title: "Пробел перед «(», «« » и после «)», «» »: оценка«отл.» → оценка «отл.»",
            hint: "поставить пробел перед открывающей скобкой и кавычкой и после закрывающей: «оценка«отл.»» → \
                «оценка «отл.»».",
            class: Space, presets: FROM_PUNCT,
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![
                // A letter or digit glued to an opening guillemet or low quote, and a closing guillemet glued to a
                // letter or digit: the missing space is inserted. The quotes rule has already decided which is which.
                tpl(r"([\p{L}\d])([«„])", "${1} ${2}"),
                tpl(r"(»)([\p{L}\d])", "${1} ${2}"),
                // ChkTeX Rule 36: a Cyrillic letter glued to a bracket whose content contains a space: «текст(см.
                // выше)». A content without spaces is left alone, since «студент(ка)» and «f(x)» are written so on
                // purpose (the strict modes offer it: `space_around_brackets_tight`). The content, on one line, is
                //   `(?:[^()\n]|\([^()\n]*\))*`   characters other than brackets, or a nested bracketed piece;
                //   `[ \t]`                       with at least one space or tab somewhere,
                // so that «Это(пример (вложенный))и» becomes «Это (пример (вложенный)) и».
                tpl(
                    r"([А-ЯЁЄІЇҐа-яёєіїґ])\(((?:[^()\n]|\([^()\n]*\))*[ \t](?:[^()\n]|\([^()\n]*\))*)\)",
                    "${1} (${2})",
                ),
                tpl(
                    r"\(((?:[^()\n]|\([^()\n]*\))*[ \t](?:[^()\n]|\([^()\n]*\))*)\)([А-ЯЁЄІЇҐа-яёєіїґ])",
                    "(${1}) ${2}",
                ),
                // The same after or before a Latin word of two letters at least, so that «f(x, y)» stays a function.
                tpl(
                    r"(\p{Latin}{2})\(((?:[^()\n]|\([^()\n]*\))*[ \t](?:[^()\n]|\([^()\n]*\))*)\)",
                    "${1} (${2})",
                ),
                tpl(
                    r"\(((?:[^()\n]|\([^()\n]*\))*[ \t](?:[^()\n]|\([^()\n]*\))*)\)(\p{Latin}{2})",
                    "(${1}) ${2}",
                ),
                // A list number or letter at a line start, glued to the text after its bracket: «1)Текст», «а)текст».
                tpl(r"(?m)^([0-9]{1,2}|[а-яa-z])\)(\p{L})", "${1}) ${2}"),
            ],
        },
        Rule {
            id: "period_before_quote", group: G_PUNCT, title: "Точка после кавычки: «Привет.» → «Привет».", class: Punct,
            hint: "вынести точку за кавычку: «Он сказал «Привет.»» → «Он сказал «Привет»».",
            presets: FROM_PUNCT,
            // A word (or a digit), a full stop, closing quotes, and possibly a full stop already after them. In Russian
            // the full stop goes after the closing quote. The function keeps abbreviations such as «т. д.» and «др.»,
            // whose dot belongs to the word.
            // ChkTeX Rule 38 in its Russian form: the full stop goes after the closing quotation mark.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Replace,
            steps: vec![func(r"(\p{L}+|\d)\.([»“]+)\.?", period_quote_replacement)],
        },
        Rule {
            id: "nested_quotes_space", group: G_PUNCT, title: "Узкий пробел между вложенными кавычками: “‘word’” → “\u{202F}‘word’\u{202F}”",
            hint: "отделить узким неразрывным пробелом кавычку внутренней цитаты от внешней: «“‘Yes’ he said”» → \
                «“\\,‘Yes’ he said”».",
            class: Space, presets: FROM_PUNCT,
            // ChkTeX Rule 23 for Unicode quotation marks: a single and a double mark side by side run together, and a
            // narrow no-break space (LaTeX `\,`) parts them. Unlike the TeX characters of `latex_triple_quotes`, the
            // marks show which is which, so nothing is asked. The TeX opening quotes (`formats::QUOTE_TEX_OPEN`)
            // count as «“». A closing «’» may be an apostrophe («the boys’”»); the space looks right there too.
            scope: Scope::Latin,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"([“\u{E008}])‘", "${1}\u{202F}‘"),
                tpl(r"‘([“\u{E008}])", "‘\u{202F}${1}"),
                tpl(r"’”", "’\u{202F}”"),
                tpl(r"”’", "”\u{202F}’"),
            ],
        },
        Rule {
            id: "quote_punct_american", group: G_PUNCT, title: "Точка и запятая внутри кавычек по-американски: “word”. → “word.”",
            hint: "внести точку или запятую внутрь закрывающей кавычки, как принято в американском английском: \
                «“word”.» → «“word.”».",
            class: Punct, presets: FROM_PUNCT,
            // ChkTeX Rule 38, American usage: a full stop or a comma always goes inside the closing double quotation
            // mark, whatever belongs to the quotation. `([^\s])` is the last character quoted (group 1), so that a
            // lone mark is not taken for a closing one; a straight «"» after a digit is an inch or a ditto mark
            // («5".»), not a quotation mark, and is left alone. A closing «’» may be an apostrophe («the boys’.»)
            // and is left alone too. Only for American English (see `AMERICAN_RULES`).
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![tpl(r"([^\s])(”)([.,])", "${1}${3}${2}"), tpl(r#"([^\s\d])(")([.,])"#, "${1}${3}${2}")],
        },
        Rule {
            id: "dedupe_punct", group: G_PUNCT, title: "Удвоенные «,,», «;;», «::» и «?», «!», «…» по обе стороны кавычки",
            hint: "убрать повторённые знаки: «,,» → «,», «;;» → «;» и «?», «!», «…» по обе стороны кавычки.",
            class: Punct, presets: FROM_PUNCT,
            // ChkTeX Rule 38: doubled marks on both sides of a closing quotation mark.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![
                tpl(r",{2,}", ","),
                tpl(r";{2,}", ";"),
                // A doubled colon after a word, before a space or the end of a line: «Итак:: начнём». Code such as
                // «std::vector» or the IPv6 «fe80::1» has no space after the colons and stays as it is.
                tpl(r"(?m)([\p{L}\d]):{2,}([ \t]|$)", "${1}:${2}"),
                // The same «?», «!», or «…» both before and after closing quotes: the outer one goes, «Он спросил:
                // «Ты придёшь?»?» → «…придёшь?»». The `regex` crate has no back-references (`([?!…])[»“]+\1`), so each
                // sign is written out. Different signs («Я приду!»?) are both kept, as the rules prescribe.
                tpl(r"\?([»“]+)\?", "?${1}"),
                tpl(r"!([»“]+)!", "!${1}"),
                tpl(r"…([»“]+)…", "…${1}"),
            ],
        },
        Rule {
            id: "ampersand_spaces", group: G_PUNCT, title: "Пробелы вокруг «&»: «Smith&Wesson» → «Smith & Wesson», но «AT&T»",
            hint: "поставить пробелы вокруг «&» между словами: «Smith&Wesson» → «Smith & Wesson», но «AT&T» без \
                пробелов.",
            class: Space, presets: FROM_PUNCT,
            // (\p{L}{3,})[ \t]*&[ \t]*(\p{L}{3,})   three or more letters on either side of the ampersand, so that
            //                                       «AT&T» and «M&M’s» keep their glued form;
            // ([^;\p{L}]|$)                         and no «;» after them: «&nbsp;» in a plain text is an entity.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![tpl(r"(?m)(\p{L}{3,})[ \t]*&[ \t]*(\p{L}{3,})([^;\p{L}]|$)", "${1} & ${2}${3}")],
        },
        Rule {
            id: "space_before_punct", group: G_PUNCT, title: "Убрать пробелы перед знаками и внутри скобок",
            hint: "убрать пробелы перед знаками препинания и внутри скобок: «слово , ( так )» → «слово, (так)».",
            class: Space, presets: FROM_PUNCT,
            // ChkTeX Rules 26 and 37: no space before punctuation or inside brackets.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Replace,
            steps: vec![
                // Spaces before a comma, full stop, semicolon, colon, !, ?, ellipsis, or a closing bracket/quote.
                tpl(r"[ \t]+([,.;:!?…)\]»“])", "${1}"),
                // Spaces after an opening bracket or quote.
                tpl(r"([(\[«„])[ \t]+", "${1}"),
            ],
        },
        Rule {
            id: "space_before_punct_english", group: G_PUNCT, title: "Убрать пробелы перед знаками и внутри скобок (английский)",
            hint: "убрать пробелы перед знаками препинания и внутри скобок и кавычек: «word , ( so )» → «word, (so)», \
                «“ yes ”» → «“yes”».",
            class: Space, presets: FROM_PUNCT,
            // The English form of `space_before_punct`, whose «“» is a Russian closing quote but an English opening
            // one. A full stop, comma, or other sign loses the space before it only if a space, a closing mark, or
            // the line end follows, so that «.NET» and «:-)» keep theirs.
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![
                // A comma or semicolon spaced before and glued after, between two words: «youth ,fervour».
                tpl(r"(\p{L})[ \t]+([,;])(\p{L})", "${1}${2} ${3}"),
                tpl(r"(?m)[ \t]+([,.;:!?]+)([\s”’)\]]|$)", "${1}${2}"),
                tpl(r"[ \t]+([)\]”])", "${1}"),
                tpl(r"([(\[“])[ \t]+", "${1}"),
            ],
        },
        Rule {
            id: "space_after_punct", group: G_PUNCT, title: "Добавить пробел после знаков препинания", class: Space,
            hint: "добавить пробел после знака препинания: «слово,слово» → «слово, слово».",
            presets: FROM_PUNCT,
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![
                // A comma, semicolon, !, or ? glued to a Cyrillic letter: «"Привет",мир» → «"Привет", мир». Latin
                // letters are left alone so that URLs such as «page?id=1» survive. Babel macros such as `",` are
                // safe when `protect_babel_quotes` is on: protected text is skipped by every rule.
                tpl(r"([,;!?])([А-ЯЁЄІЇҐа-яёєіїґ])", "${1} ${2}"),
                // The same before a Latin word, more cautiously: two letters on either side, and «?» only before
                // a capitalised word, so that «page?id=1» and «AT&T,Inc» typed without spaces stay as they are.
                tpl(r"(\p{L}{2})([,;!])(\p{Latin}{2})", "${1}${2} ${3}"),
                tpl(r"(\p{L}{2}\?)(\p{Lu}\p{Ll})", "${1} ${2}"),
                // A colon between a letter or digit and a Cyrillic letter («Шурупчики:начало»), but not «12:30».
                tpl(r"([\p{L}\d]):([А-ЯЁЄІЇҐа-яёєіїґ])", "${1}: ${2}"),
                // A colon between two Latin words, «Screws:the beginning»; «localhost:8080» and «std::vector»
                // have no letters on both sides.
                tpl(r"(\p{L}{2}):(\p{Latin}{2})", "${1}: ${2}"),
                // A full stop after two lower-case letters glued to a capital: a missing space between sentences.
                // Two letters are required so that initials («А.С.») are not split here.
                tpl(r"([а-яёєіїґ]{2})\.([А-ЯЁЄІЇҐ])", "${1}. ${2}"),
                tpl(r"(\p{Latin}\p{Ll})\.(\p{Lu}\p{Ll})", "${1}. ${2}"),
                // A full stop, comma, semicolon, colon, «!», or «?» after two lower-case Cyrillic letters, glued to a
                // digit: «Всё.453-им» → «Всё. 453-им», «рис.3» → «рис. 3». Digits on both sides («1,5», «12:30»)
                // are never touched, and two letters again spare single-letter abbreviations.
                tpl(r"([а-яёєіїґ]{2}[.,;:!?])(\d)", "${1} ${2}"),
                // The same after a Latin word, without the colon: «localhost:8080» is an address.
                tpl(r"(\p{Latin}\p{Ll}[.,;!?])(\d)", "${1} ${2}"),
            ],
        },
        Rule {
            id: "percent_thin_space", group: G_PUNCT, title: "Тонкий неразрывный пробел перед «%»: «69\u{202F}%»",
            hint: "поставить узкий неразрывный пробел перед «%»: «69%» → «69\\,%».",
            class: Space, presets: FROM_SPACES,
            scope: Scope::Pages(&["ru", "uk", "fr"]),
            kind: Kind::Replace,
            steps: vec![
                // A digit, any ordinary or no-break spaces (possibly none), and «%».
                tpl(r"(\d)[ \t\u{A0}]*%", "${1}\u{202F}%"),
                // Spaces before «%» elsewhere.
                tpl(r"[ \t\u{A0}]+%", "\u{202F}%"),
                // LaTeX input keeps the escaped percent `\%`: «5 \%» → «5\,\%».
                tpl(r"(\d)[ \t\u{A0}]*\\%", "${1}\u{202F}\\%"),
            ],
        },
        Rule {
            id: "percent_english", group: G_PUNCT, title: "Без пробела перед «%» (английский): «69 %» → «69%»",
            hint: "убрать пробел перед знаком процента, как принято в английском: «69 %» → «69%».",
            class: Space, presets: FROM_SPACES,
            // English sets the percent sign close up to the number (Chicago, GOV.UK), unlike French and Russian.
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![tpl(r"(\d)[ \t\u{A0}\u{2009}\u{202F}]+(%)", "${1}${2}")],
        },
        Rule {
            id: "french_punct_spaces", group: G_PUNCT, title: "Пробелы у знаков по-французски: «mot ; mot», «mot : mot», « mot »",
            hint: "расставить пробелы по французским правилам: узкий неразрывный перед «;», «!», «?», обычный \
                неразрывный перед «:» и внутри «ёлочек», никакого — перед «,» и «.»: «Quoi?» → «Quoi\\,?», «« oui »» → \
                ««~oui~»», «note :» → «note~:».",
            class: Space, presets: FROM_PUNCT,
            // The Lexique of the Imprimerie nationale (table «Espaces et signes de ponctuation»): «;», «!», «?» take a
            // fine (narrow) no-break space before them; the colon and the closing guillemet a word-wide no-break
            // space before, the opening guillemet one after; the comma, the full stop, and the brackets none.
            // Jacques André (table 1) has a fine space inside the guillemets «en première approximation», the Belgian
            // Idelux guide a word-wide one before all four double signs; the Lexique is followed here. Each sign is
            // spaced only if a space, a closing mark, or the line end follows it, so that «page?id=1», «12:30», and
            // «http://» are left alone.
            scope: Scope::French,
            kind: Kind::Replace,
            steps: vec![
                // No space before a comma or full stop, after an opening bracket, or before a closing one; a comma
                // spaced before and glued after, between two words («jeunesse ,fougue»), is turned round.
                tpl(r"(\p{L})[ \t\u{A0}\u{202F}]+,(\p{L})", "${1}, ${2}"),
                tpl(r"(?m)[ \t\u{A0}\u{202F}]+([,.]+)([\s»”’)\]]|$)", "${1}${2}"),
                tpl(r"([(\[])[ \t\u{A0}\u{202F}]+", "${1}"),
                tpl(r"[ \t\u{A0}\u{202F}]+([)\]])", "${1}"),
                // A word-wide no-break space inside the guillemets.
                tpl(r"«[ \t\u{A0}\u{202F}]*([^\s»])", "«\u{A0}${1}"),
                tpl(r"([^\s«])[ \t\u{A0}\u{202F}]*»", "${1}\u{A0}»"),
                // A narrow no-break space before «;», «!», «?» (and their runs, «?!»). The semicolon of a character
                // entity typed as text, «&quot;», is no punctuation: the first alternative takes the entity whole, so
                // that `french_spaced_mark` can leave it be.
                func(
                    r"(?m)(&[A-Za-z]+|&#\d+)?([^\s;!?])[ \t\u{A0}\u{202F}]*([;!?]+)([\s»”’)\].,…]|$)",
                    french_spaced_mark,
                ),
                // A word-wide no-break space before the colon, except in a time typed with a space, «23: 58», which
                // is the business of the time rules rather than a colon of the sentence.
                func(r"(?m)([^\s:])[ \t\u{A0}\u{202F}]*:([\s»”’)\]]|$)(\d?)", french_spaced_colon),
            ],
        },
        // ── 3. Proofreading ──────────────────────────────────────────────────────────────────────────────────────
        Rule {
            id: "numeral_endings", group: G_PROOF, title: "Окончания числительных: «1-ый» → «1-й»", class: Word,
            hint: "исправить наращения числительных: «1-ый» → «1-й», «2-ой» → «2-й».",
            presets: FROM_PROOF,
            // A digit, an optional hyphen, an optional consonant from the stem, the ending, and a word boundary.
            // The endings follow Zaliznyak's declension types; each pair maps a full ending to its short form.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // Type 1a: 1, 4, 1000 (первый, четвёртый, тысячный).
                tpl(r"(?i)([0-9])-?[твн]?ый\b", "${1}-й"),
                tpl(r"(?i)([0-9])-?[твн]?ого\b", "${1}-го"),
                tpl(r"(?i)([0-9])-?[твн]?ому\b", "${1}-му"),
                tpl(r"(?i)([0-9])-?[твн]?[ыо]м\b", "${1}-м"),
                tpl(r"(?i)([0-9])-?[твн]?ая\b", "${1}-я"),
                tpl(r"(?i)([0-9])-?[твн]?ой\b", "${1}-й"),
                tpl(r"(?i)([0-9])-?[твн]?[оу]ю\b", "${1}-ю"),
                tpl(r"(?i)([0-9])-?[твн]?ое\b", "${1}-е"),
                tpl(r"(?i)([0-9])-?[твн]?ые\b", "${1}-е"),
                tpl(r"(?i)([0-9])-?[твн]?ых\b", "${1}-х"),
                tpl(r"(?i)([0-9])-?[твн]?ым(и?)\b", "${1}-м${2}"),
                // Type 1b: 2, 6, 7 (второй, шестой, седьмой).
                tpl(r"(?i)([0-9])-?[ртм]?ой\b", "${1}-й"),
                tpl(r"(?i)([0-9])-?[ртм]?ого\b", "${1}-го"),
                tpl(r"(?i)([0-9])-?[ртм]?ому\b", "${1}-му"),
                tpl(r"(?i)([0-9])-?[ртм]?[ыо]м\b", "${1}-м"),
                tpl(r"(?i)([0-9])-?[ртм]?ая\b", "${1}-я"),
                tpl(r"(?i)([0-9])-?[ртм]?[оу]ю\b", "${1}-ю"),
                tpl(r"(?i)([0-9])-?[ртм]?ое\b", "${1}-е"),
                tpl(r"(?i)([0-9])-?[ртм]?ые\b", "${1}-е"),
                tpl(r"(?i)([0-9])-?[ртм]?ых\b", "${1}-х"),
                tpl(r"(?i)([0-9])-?[ртм]?ым(и?)\b", "${1}-м${2}"),
                // Type 6*a: 3 (третий).
                tpl(r"(?i)([0-9])-?т?ий\b", "${1}-й"),
                tpl(r"(?i)([0-9])-?т?ь?е?го\b", "${1}-го"),
                tpl(r"(?i)([0-9])-?т?ь?ему\b", "${1}-му"),
                tpl(r"(?i)([0-9])-?т?ь?[еи]м\b", "${1}-м"),
                tpl(r"(?i)([0-9])-?т?ья\b", "${1}-я"),
                tpl(r"(?i)([0-9])-?т?ь?ей\b", "${1}-й"),
                tpl(r"(?i)([0-9])-?т?ь?е?ю\b", "${1}-ю"),
                tpl(r"(?i)([0-9])-?т?ье\b", "${1}-е"),
                tpl(r"(?i)([0-9])-?т?ьи\b", "${1}-и"),
                tpl(r"(?i)([0-9])-?т?ь?их\b", "${1}-х"),
                tpl(r"(?i)([0-9])-?т?ь?им\b", "${1}-м"),
                tpl(r"(?i)([0-9])-?т?ь?и?ми\b", "${1}-ми"),
                // Blunders: doubled vowels that no declension type has: «3-яя», «3-тьюю», «3-ее», «3-ии».
                tpl(r"(?i)([0-9])-?т?ь?яя\b", "${1}-я"),
                tpl(r"(?i)([0-9])-?т?ь?юю\b", "${1}-ю"),
                tpl(r"(?i)([0-9])-?т?ь?ее\b", "${1}-е"),
                tpl(r"(?i)([0-9])-?т?ии\b", "${1}-и"),
            ],
        },
        Rule {
            id: "english_ordinals", group: G_PROOF, title: "Английские порядковые: «6-th» → «6th», «21th» → «21st»",
            hint: "исправить окончание английского порядкового числительного и убрать дефис: «6-th» → «6th», «21th» → \
                «21st», «12nd» → «12th».",
            class: Word, presets: FROM_PROOF,
            // The suffix follows the last digits: 1 → st, 2 → nd, 3 → rd, except 11, 12, 13 → th; all others → th.
            // Butterick («Ordinals»): no superscript, so the suffix stays on the line.
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![func(r"\b(\d+)[-\u{2011}]?((?i:st|nd|rd|th))\b", english_ordinal)],
        },
        Rule {
            id: "french_ordinals", group: G_PROOF, title: "Французские порядковые: «2ème» → «2e», «1ère» → «1re», «XIXème» → «XIXe»",
            hint: "исправить сокращение французского порядкового числительного: «2ème», «2è», «2ième» → «2e», «1ère» → \
                «1re», «1ier» → «1er», «XIXème» → «XIXe».",
            class: Word, presets: FROM_PROOF,
            // Jacques André, «Abréviations», and the Idelux guide: 1er, 1re, 2e, XIXe, never 1ère, 2ème, 2è, 2ième.
            // «1ème» is left alone: «1er» or «1re» depends on the gender of the noun.
            scope: Scope::French,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"\b1-?(?:ère|ere|ière|iere)(s?)\b", "1re${1}"),
                tpl(r"\b1-?(?:ier)(s?)\b", "1er${1}"),
                func(r"\b(\d+|[IVXLCDM]+)-?(?:ème|eme|ième|ieme|è)(s?)\b", french_ordinal),
            ],
        },
        Rule {
            id: "third_blunders", group: G_PROOF, title: "«третия», «третею», «третеей» → «третья», «третью», «третьей»",
            hint: "исправить формы слова «третий»: «третия» → «третья», «третею» → «третью».",
            class: Word, presets: FROM_PROOF,
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // «трет» without the soft sign, a wrong «е» or «и», and an ending of «третий»: the soft sign replaces
                // the vowel. Every correct form has «ь» right after «трет», so it never matches; «третий» itself
                // ends in «й», which is not in the list, and «трети», «третей» (forms of «треть») have no extra vowel.
                tpl(r"\b([тТ]рет)[еи](я|ю|е|и|его|ему|ей|ем|им|их|ими)\b", "${1}ь${2}"),
                // «трет» with the soft sign and a superfluous vowel before «я», «е», «и»: «третьея» → «третья».
                // «ю» is not in the list, since «третьею» is a correct instrumental form.
                tpl(r"\b([тТ]реть)[еи](я|е|и)\b", "${1}${2}"),
            ],
        },
        Rule {
            id: "abbreviation_dots", group: G_PROOF, title: "Точки в сокращениях: «шт.», но «млн», «млрд»",
            hint: "поставить или убрать точки в сокращениях: «5 шт» → «5 шт.», «3 млн.» → «3 млн».",
            class: Word, presets: FROM_PROOF,
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // «шт» not preceded or followed by a Cyrillic letter (or followed by a dot) receives its dot.
                // `(?i:…)` makes only the abbreviation case-insensitive («ШТ», «Шт»), not the guards around it.
                tpl(r"(^|[^а-яА-ЯёЁ])((?i:шт))([^.а-яА-ЯёЁ]|$)", "${1}${2}.${3}"),
                // «млн.»/«млрд.» followed by a lower-case word lose the dot; before a capital it ends the sentence.
                tpl(r"\b((?i:млн|млрд))\.([ \t\u{A0}]+[а-яё])", "${1}${2}"),
            ],
        },
        Rule {
            id: "year_century_abbreviations", group: G_PROOF,
            title: "Сокращения лет и веков: «1999-2001г.г.» → «1999–2001\u{A0}гг.», «VIвв» → «VI\u{A0}вв.»",
            hint: "исправить сокращения годов и веков: «г.г.» → «гг.», «XIXв» → «XIX~в.», «V-VIвв» → «V–VI~вв.»; \
                у диапазона — множественное число: «2019–2021 г.» → «2019–2021~гг.».",
            class: Punct, presets: FROM_PUNCT,
            // Runs after `year_range` and `roman_range`, which have already put the en dashes into the ranges.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // A number and a glued «г.г.» → «гг.»; a Roman numeral and «в.в.» → «вв.». Only the glued pair: in
                // «в 1991 г. г. Ленинград» the second «г.» is a city.
                tpl(r"(\d)[ \t\u{A0}]*г\.г\.", "${1}\u{A0}гг."),
                tpl(r"([IVXLC])[ \t\u{A0}]*в\.в\.", "${1}\u{A0}вв."),
                // A Roman numeral glued to «в» or «вв», with or without the dot: «XIXв.», «VIвв» → «XIX в.», «VI вв.».
                // Glued to a numeral, the letter cannot be the preposition «в».
                tpl(r"\b([IVXLC]+)(вв?)\b\.?", "${1}\u{A0}${2}."),
                // A Roman numeral, spaces, and «вв» without its dot: «XIV вв до» → «XIV вв. до». A single spaced «в»
                // may be the preposition («глава V в книге») and is left alone.
                tpl(r"\b([IVXLC]+)[ \t\u{A0}]+вв\b\.?", "${1}\u{A0}вв."),
                // A range takes the plural: «XIX–XX в.» → «XIX–XX вв.», «2019–2021 г.» → «2019–2021 гг.».
                tpl(r"\b([IVXLC]+–[IVXLC]+)[ \t\u{A0}]*в\.", "${1}\u{A0}вв."),
                tpl(r"\b(\d{3,4}–\d{3,4})[ \t\u{A0}]*г\.", "${1}\u{A0}гг."),
            ],
        },
        Rule {
            id: "era_abbreviation", group: G_PROOF, title: "«н.э», «нэ.», «до нэ» после года или века → «н.\u{202F}э.»",
            hint: "исправить сокращение «нашей эры» после года или века: «5 г нэ» → «5~г.~н.\\,э.», «IX в до н.э» → \
                «IX~в. до~н.\\,э.».",
            class: Punct, presets: FROM_PUNCT,
            // (\d+(?:-[а-яё]{1,3})?|\b[IVXLC]+)   a year (with an ordinal ending: «5-м») or a Roman century, group 1;
            // [ \t\u{A0}]*                           spaces;
            // (?:(гг?|вв?)\.?[ \t\u{A0}]*)?          an optional «г», «гг», «в», «вв» with or without its dot, group 2;
            // (до[ \t\u{A0}]+)?                       an optional «до», group 3;
            // н\.?[ \t\u{A0}\u{202F}]*э\b\.?         «н. э.» written in any way: «н.э», «нэ», «н. э», «нэ.».
            // The number in front keeps any other «нэ» out. See `era_fix` for the spaces of the result.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![func(
                r"(\d+(?:-[а-яё]{1,3})?|\b[IVXLC]+)[ \t\u{A0}]*(?:(гг?|вв?)\.?[ \t\u{A0}]*)?(до[ \t\u{A0}]+)?н\.?[ \t\u{A0}\u{202F}]*э\b\.?",
                era_fix,
            )],
        },
        Rule {
            id: "money_abbreviations", group: G_PROOF,
            title: "Денежные сокращения: «тыс.долл.», «млн.евро», «уе» → «тыс.\u{A0}долл.», «млн\u{A0}евро», \
                «у.\u{202F}е.»",
            hint: "исправить денежные сокращения: «45тыс.долл.» → «45тыс.~долл.», «млн.евро» → «млн~евро», \
                «3,65уе» → «3,65~у.\\,е.».",
            class: Punct, presets: FROM_PUNCT,
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // (^|[^\p{L}])   no letter before the multiplier (put back). Not `\b`: in «45тыс.» a digit and a letter
                //                are both word characters, so there is no boundary between them.
                // «тыс» (its dot optional) glued or spaced to a currency word: «тыс.долл.» → «тыс. долл.», tied.
                tpl(
                    r"(^|[^\p{L}])([Тт]ыс)\.?[ \t\u{A0}]*(долл|руб|евро|грн|фунт|франк|юан|иен|у\.|уе\b)",
                    "${1}${2}.\u{A0}${3}",
                ),
                // «млн», «млрд», «трлн» take no dot before a currency word: «млн.евро» → «млн евро», tied.
                tpl(
                    r"(^|[^\p{L}])((?i:млн|млрд|трлн))\.?[ \t\u{A0}]*(долл|руб|евро|грн|фунт|франк|юан|иен|у\.|уе\b)",
                    "${1}${2}\u{A0}${3}",
                ),
                // (\d|[Тт]ыс\.|млн|млрд|трлн)   a number or a multiplier, group 1;
                // [ \t\u{A0}]*(?:у\.?[ \t\u{A0}\u{202F}]*е\b\.?|уе\b\.?)   «у. е.» (условные единицы) in any spelling:
                // «у.е», «у. е.», «уе». The `\b` after «е» keeps out «уехал» and «у её».
                tpl(
                    r"(\d|[Тт]ыс\.|млн|млрд|трлн)[ \t\u{A0}]*(?:у\.?[ \t\u{A0}\u{202F}]*е\b\.?|уе\b\.?)",
                    "${1}\u{A0}у.\u{202F}е.",
                ),
            ],
        },
        Rule {
            id: "etc_abbreviations", group: G_PROOF,
            title: "«и тд.», «и т.п..», «в тч.», «и др» → «и т.\u{202F}д.», «и т.\u{202F}п.», «в т.\u{202F}ч.», \
                «и др.»",
            hint: "починить сокращения: «и тд.» → «и т.\\,д.», «и т.п..» → «и т.\\,п.», «в тч.» → «в т.\\,ч.», \
                «и др» → «и др.».",
            class: Punct, presets: FROM_PUNCT,
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // ([иИ][ \t\u{A0}]+)   «и» and its space (kept as it is), group 1;
                // т\.?[ \t\u{A0}\u{202F}]*([дп])\b\.{0,2}   «т» with or without its dot, «д» or «п» (group 2), and
                // up to two dots: the doubled one of «и т.п..» is the full stop merged into the abbreviation.
                tpl(r"\b([иИ][ \t\u{A0}]+)т\.?[ \t\u{A0}\u{202F}]*([дп])\b\.{0,2}", "${1}т.\u{202F}${2}."),
                // «в т. ч.» written as «в тч.» or «в т ч».
                tpl(r"\b([вВ][ \t\u{A0}]+)т\.?[ \t\u{A0}\u{202F}]*ч\b\.?", "${1}т.\u{202F}ч."),
                // «и др.», «и пр.» that lost their dot.
                tpl(r"\b([иИ][ \t\u{A0}]+)(др|пр)\b\.?", "${1}${2}."),
            ],
        },
        Rule {
            id: "etc_abbreviations_uk", group: G_PROOF, title: "«і тд.», «і т.ін», «та ін» → «і т. д.», «і т. ін.», «та ін.»",
            hint: "исправить украинские сокращения: «і тд.» → «і т. д.», «і т.ін» → «і т. ін.», «та ін» → «та ін.».",
            class: Word, presets: FROM_PROOF,
            // The Ukrainian counterparts of `etc_abbreviations`, with the same narrow space inside.
            scope: Scope::Ukrainian,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"\b([іІ][ \t\u{A0}]+)т\.?[ \t\u{A0}\u{202F}]*(д|п|ін)\b\.{0,2}", "${1}т.\u{202F}${2}."),
                tpl(r"\b([тТ]а[ \t\u{A0}]+)ін\b\.?", "${1}ін."),
            ],
        },
        Rule {
            id: "french_abbreviations", group: G_PROOF, title: "Французские сокращения: «c.a.d.» → «c.-à-d.», «Mme.» → «Mme»",
            hint: "исправить французские сокращения: «c.a.d.», «c-à-d» → «c.-à-d.»; «Mme.», «Mlle.» перед именем → \
                «Mme», «Mlle» (сокращения по последней букве пишутся без точки).",
            class: Word, presets: FROM_PROOF,
            // Jacques André, «Abréviations»: «c.-à-d.» (not «c.a.d»); «Mme», «Mlle», «Mmes», «Mlles» end with the
            // last letter of the word and take no full stop. The full stop is removed only before a capital, so that
            // a sentence ending with the abbreviation keeps its stop.
            scope: Scope::French,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"\b([cC])(?:\.-|\.|-)[ \t]?[aà](?:\.|-)[ \t]?d\b\.?", "${1}.-à-d."),
                tpl(r"\b(Mmes?|Mlles?)\.([ \t\u{A0}]+\p{Lu})", "${1}${2}"),
            ],
        },
        Rule {
            id: "title_stops_british", group: G_PROOF, title: "«Mr.», «Dr.» → «Mr», «Dr» (британский)",
            hint: "предложить убрать точку после сокращения, оканчивающегося последней буквой слова, как принято в \
                британском английском: «Mr. Smith» → «Mr Smith», «Dr. Jones» → «Dr Jones».",
            class: Word, presets: FROM_PROOF,
            // Oxford (Hart's Rules): a contraction that ends with the last letter of the word takes no full stop
            // (Mr, Mrs, Dr, St), a truncation does (Prof., Rev.). Only before a capitalised word, so that a
            // sentence ending with «Dr.» is spared. Only for British English (see `BRITISH_RULES`).
            scope: Scope::English,
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"\b(Mr|Mrs|Ms|Mx|Dr|St|Revd)\.([ \t\u{A0}]+\p{Lu})", "${1}${2}")],
        },
        Rule {
            id: "title_stops_american", group: G_PROOF, title: "«Mr», «Dr» → «Mr.», «Dr.» (американский)",
            hint: "предложить точку после сокращённых обращений, как принято в американском английском: «Mr Smith» → \
                «Mr. Smith», «Dr Jones» → «Dr. Jones».",
            class: Word, presets: FROM_PROOF,
            // American usage puts a full stop after every such abbreviation (Chicago). Only before a capitalised
            // word. Only for American English (see `AMERICAN_RULES`).
            scope: Scope::English,
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"\b(Mr|Mrs|Ms|Mx|Dr|St)([ \t\u{A0}]+\p{Lu})", "${1}.${2}")],
        },
        Rule {
            id: "internet_lowercase", group: G_PROOF, title: "«Интернет» → «интернет» в середине предложения", class: Word,
            hint: "писать «интернет» со строчной в середине предложения: «в Интернете» → «в интернете».",
            presets: STRICT_ONLY,
            // A letter, digit, or one of «,;:)»» and spaces before the word: the word is inside a sentence, where the
            // dictionary spelling is lower-case. After a full stop or at a line start the capital stays.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(r"([\p{L}\d,;:)»][ \t\u{A0}]+)Интернет", "${1}интернет")],
        },
        Rule {
            id: "navernoe", group: G_PROOF, title: "«наверное» → «наверно»", class: Word, presets: STRICT_ONLY,
            hint: "заменить «наверное» на «наверно».",
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(r"\b([Нн])аверное\b", "${1}аверно")],
        },
        Rule {
            id: "rubles", group: G_PROOF, title: "«5 р.» → «5\u{A0}руб.»", class: Word, presets: STRICT_ONLY,
            hint: "заменить «р.» после числа на «руб.»: «5 р.» → «5~руб.».",
            // Only after a number: «р. Волга» is a river.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(r"(\d)[ \t\u{A0}]*р\.", "${1}\u{A0}руб.")],
        },
        Rule {
            id: "currency_after_number", group: G_PROOF, title: "Знак валюты после числа: «$200» → «200\u{A0}$», «€5 млн» → «5\u{A0}млн\u{A0}€»",
            hint: "перенести знак валюты за число: «$200» → «200~$», «€5 млн» → «5~млн~€».",
            class: Other, presets: FROM_PROOF,
            // (^|[^\p{L}\d])        not glued to a word or number on the left («US$10» stays);
            // ([CURRENCY])          a currency sign (see `CURRENCY_SIGNS`);
            // [ \t\u{A0}\u{202F}]?  an optional space;
            // (\d+(?:[ \u{A0}\u{202F}]\d{3})*(?:[.,]\d+)?)   the amount, with groups of thousands and a fraction;
            // (?:[ \t\u{A0}]+(тыс\.|млн\b|млрд\b|трлн\b))?   an optional multiplier, which stays with the number;
            // ($|[^\d.,]|[.,](?:[^\d]|$))   and then no more digits: «$1,000,000» (American groups) is left alone.
            // Russian reads «двести долларов», so the sign follows the number, tied to it by a no-break space.
            scope: Scope::Russian,
            kind: Kind::Replace,
            // The tail guard may swallow the «, » before the next amount, so the step runs twice: «$1, $2».
            steps: vec![func(r"(^|[^\p{L}\d])([$€£¥₽₴₸₹₩₪₺₼₾₿¢₱₫₦₮])[ \t\u{A0}\u{202F}]?(\d+(?:[ \u{A0}\u{202F}]\d{3})*(?:[.,]\d+)?)(?:[ \t\u{A0}]+(тыс\.|млн\b|млрд\b|трлн\b))?($|[^\d.,]|[.,](?:[^\d]|$))", currency_replacement), func(r"(^|[^\p{L}\d])([$€£¥₽₴₸₹₩₪₺₼₾₿¢₱₫₦₮])[ \t\u{A0}\u{202F}]?(\d+(?:[ \u{A0}\u{202F}]\d{3})*(?:[.,]\d+)?)(?:[ \t\u{A0}]+(тыс\.|млн\b|млрд\b|трлн\b))?($|[^\d.,]|[.,](?:[^\d]|$))", currency_replacement)],
        },
        Rule {
            id: "nbsp_short_words", group: G_NBSP, title: "Привязка однобуквенных предлогов и союзов к словам и числам: в, к, с, у, и, а, во, со…",
            hint: "поставить неразрывный пробел после однобуквенных и двухбуквенных предлогов и союзов: «в лесу» → \
                «в~лесу», «и он» → «и~он».",
            class: Space, presets: FROM_SPACES,
            // The real one-letter words «а, в, и, к, о, с, у, я» and the vowel-extended prepositions «во», «со», «ко»,
            // «об», «обо», as whole words in any case, followed by spaces. Particles «б», «ж» are not here: they
            // attach to the previous word (see `nbsp_particles`). A letter after an apostrophe ends a word rather than
            // standing alone, although `\b` sees a boundary there: «прислів’я з», «д’Артаньян», so the optional first
            // group takes the apostrophe and `short_word_nbsp` then leaves the match be. It consumes nothing but the
            // apostrophe, so that «и в лесу» still binds both words.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Replace,
            steps: vec![func(r"(?i)([’'])?\b(а|в|и|к|о|с|у|я|во|со|ко|об|обо)[ \t]+", short_word_nbsp)],
        },
        Rule {
            id: "nbsp_prepositions", group: G_NBSP, title: "Привязка предлогов к словам и числам: на, до, за, по, от, из, но…",
            hint: "поставить неразрывный пробел после коротких предлогов: «на столе» → «на~столе», «до 5» → «до~5».",
            class: Space, presets: FROM_SPACES,
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // A short preposition or conjunction as a whole word in any case, then spaces. The alternatives are
                // tried in order, so «из» failing on «из-за» (a hyphen, not a space) falls through to «из-за».
                tpl(r"(?i)\b(от|до|по|за|на|из|изо|под|над|при|про|без|для|но|да|из-за|из-под)[ \t]+", "${1}\u{A0}"),
                // «то» only in fixed phrases: «то есть», «то ли», «то и дело» — not in «испытал то самое чувство».
                // It must follow a space or an opening bracket/quote, never a hyphen («кто-то есть»).
                tpl(r#"(^|[\s(«„"])((?i:то))[ \t]+((?i:есть|ли|и)\b)"#, "${1}${2}\u{A0}${3}"),
                // «то» after a comma opens the main clause: «Если он придёт, то мы уйдём».
                tpl(r"(,[ \t]+)((?i:то))[ \t]+", "${1}${2}\u{A0}"),
            ],
        },
        Rule {
            id: "nbsp_prepositions_uk", group: G_NBSP, title: "Привязка украинских предлогов и союзов: з, і, й, від, до, на, під, та, але…",
            hint: "поставить неразрывный пробел после коротких украинских предлогов и союзов: «від села» → \
                «від~села», «з тобою» → «з~тобою», «та він» → «та~він».",
            class: Space, presets: FROM_SPACES,
            // The Ukrainian counterpart of `nbsp_prepositions`; the one-letter words shared with Russian («в», «у»,
            // «а», «о», «я») are in `nbsp_short_words`.
            scope: Scope::Ukrainian,
            kind: Kind::Replace,
            steps: vec![
                tpl(
                    r"(?i)\b(від|до|по|за|на|під|над|при|про|без|для|між|але|та|чи|з-за|з-під|із-за|із-під|з-над|з-поміж|з-понад)[ \t]+",
                    "${1}\u{A0}",
                ),
                // The one-letter «з», «й», «і» and «зі», «із», only after a space, a line start, or an opening mark:
                // after a hyphen «й» is the ending of «3-й».
                tpl(r#"(?im)(^|[\s(«„"—])(з|й|і|зі|із)[ \t]+"#, "${1}${2}\u{A0}"),
            ],
        },
        Rule {
            id: "nbsp_function_words", group: G_NBSP, title: "Многобуквенные служебные части речи: через, между, около, или, что…; он, она, мы",
            hint: "поставить неразрывный пробел после длинных служебных слов и местоимений: «через лес» → \
                «через~лес», «он сказал» → «он~сказал».",
            class: Space, presets: FROM_PROOF,
            // (^|[^\p{L}\-\u{2011}\u{E006}])   the start of the word: not after a letter or a hyphen («кое-что сделал»);
            // (вне|…|они)                      the longer prepositions, the conjunctions «или», «как», «что», the
            //                                  particles «ну», «уж», «нет», and the personal pronouns (the list of the
            //                                  Python typographer, without «там» and «ещё», which are adverbs);
            // [ \t]+                           the spaces after it, which become one no-break space.
            // The guard character is consumed, so in «что он сказал» the first pass ties «что» and leaves «он»
            // without its guard; the second, identical step ties it.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(r"(?i)(^|[^\p{L}\-\u{2011}\u{E006}])(вне|ото|подо|пред|предо|безо|меж|между|перед|передо|около|через|сквозь|близ|вместо|кроме|ради|среди|чрез|по-над|по-за|или|как|что|ну|уж|нет|ты|вы|мы|он|она|оно|они)[ \t]+", "${1}${2}\u{A0}"), tpl(r"(?i)(^|[^\p{L}\-\u{2011}\u{E006}])(вне|ото|подо|пред|предо|безо|меж|между|перед|передо|около|через|сквозь|близ|вместо|кроме|ради|среди|чрез|по-над|по-за|или|как|что|ну|уж|нет|ты|вы|мы|он|она|оно|они)[ \t]+", "${1}${2}\u{A0}")],
        },
        Rule {
            id: "nbsp_ne_ni", group: G_NBSP, title: "Привязать «не», «ни» к следующему слову", class: Space,
            hint: "привязать «не» и «ни» к следующему слову: «не знаю» → «не~знаю».",
            presets: FROM_SPACES,
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Replace,
            steps: vec![tpl(r"(?i)\b(не|ни|ні)[ \t]+", "${1}\u{A0}")],
        },
        Rule {
            id: "nbsp_particles", group: G_NBSP, title: "Привязать «бы», «ли», «же» к предыдущему слову",
            hint: "привязать «бы», «ли», «же» к предыдущему слову: «он же» → «он~же», «знал ли» → «знал~ли».",
            class: Space, presets: FROM_SPACES,
            // A letter or digit, spaces, the particle as a whole word: the particle is attached to the word before
            // it. A hyphenated particle («он-то») has no space and is not matched.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Replace,
            steps: vec![tpl(r"([\p{L}\d])[ \t]+((?i:бы|би|б|ли|ль|же|ж))\b", "${1}\u{A0}${2}")],
        },
        Rule {
            id: "nbsp_dash", group: G_NBSP, title: "Неразрывный пробел перед тире", class: Space, presets: FROM_SPACES,
            hint: "поставить неразрывный пробел перед тире, чтобы оно не начинало строку: «Москва — столица» → \
                «Москва~— столица».",
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![
                // A non-space, ordinary spaces, an em dash: the space before the dash becomes non-breaking.
                tpl(r"(\S)[ \t]+—", "${1}\u{A0}—"),
                // A dialogue dash at the start of a line is tied to the first word of the reply.
                tpl(r"(?m)^—[ \t]+", "—\u{A0}"),
            ],
        },
        Rule {
            id: "nbsp_initials", group: G_NBSP, title: "Инициалы: «А.\u{202F}С.\u{202F}Пушкин», «Пушкин\u{A0}А.\u{202F}С.»",
            hint: "соединить инициалы и фамилию: «А. С. Пушкин» → «А.\\,С.~Пушкин».",
            class: Space, presets: FROM_SPACES,
            // ChkTeX Rule 12 in its Russian form (see `nbsp_abbreviations`).
            scope: Scope::Cyrillic,
            kind: Kind::Replace,
            steps: vec![
                // «А. С. Пушкин»: two narrow no-break spaces. `[ \t]*` also accepts «А.С.Пушкин» without spaces.
                tpl(r"\b([А-ЯЁЄІЇҐ]\.)[ \t]*([А-ЯЁЄІЇҐ]\.)[ \t]*([А-ЯЁЄІЇҐ][а-яёєіїґ]+)", "${1}\u{202F}${2}\u{202F}${3}"),
                // «Пушкин А. С.»: a no-break space after the surname, a narrow one between the initials.
                tpl(r"([А-ЯЁЄІЇҐ][а-яёєіїґ]+)[ \t]+([А-ЯЁЄІЇҐ]\.)[ \t]*([А-ЯЁЄІЇҐ]\.)", "${1}\u{A0}${2}\u{202F}${3}"),
                // «А. Пушкин»: a narrow no-break space.
                tpl(r"\b([А-ЯЁЄІЇҐ]\.)[ \t]*([А-ЯЁЄІЇҐ][а-яёєіїґ]+)", "${1}\u{202F}${2}"),
                // «Пушкин А.»: a no-break space.
                tpl(r"([А-ЯЁЄІЇҐ][а-яёєіїґ]+)[ \t]+([А-ЯЁЄІЇҐ]\.)", "${1}\u{A0}${2}"),
            ],
        },
        Rule {
            id: "nbsp_initials_latin", group: G_NBSP, title: "Инициалы латиницей: «D. E. Knuth»",
            hint: "соединить инициалы узким пробелом, а с фамилией — неразрывным: «D. E. Knuth» → «D.\\,E.~Knuth».",
            class: Space, presets: FROM_SPACES,
            // The Latin counterpart of `nbsp_initials`, more cautious: only an existing space after a single
            // capital and its full stop is changed, none is inserted into «U.S.». Bringhurst (2.1.5): «W.B. Yeats»
            // wants a hair space, a thin space, or none between the initials and a word space after the last; that
            // word space must not break (Jacques André: «D._Knuth»; the TeXbook: «D.~E. Knuth»). Between two
            // initials the space becomes narrow and unbreakable; before a capitalised word, a word-wide no-break
            // space. A sentence ending with a capital («the U.S. Then») is thus merely held to the next word. The
            // first step runs twice, since a match ending on the next initial («J. R. R.») hides its space.
            scope: Scope::Latin,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"\b(\p{Lu}\.)[ \t\u{A0}]+(\p{Lu}\.)", "${1}\u{202F}${2}"),
                tpl(r"\b(\p{Lu}\.)[ \t\u{A0}]+(\p{Lu}\.)", "${1}\u{202F}${2}"),
                tpl(r"\b(\p{Lu}\.)[ \t]+(\p{Lu}\p{Ll})", "${1}\u{A0}${2}"),
            ],
        },
        Rule {
            id: "thousands_separator", group: G_NBSP, title: "Разряды: «5 100 рублей», «1 000 000» → узкий неразрывный пробел",
            hint: "разделить разряды узким неразрывным пробелом: «1 000 000» → «1\\,000\\,000».",
            class: Space, presets: FROM_SPACES,
            // (^|[^\d\p{L}.,+\-])       a guard: not a part of a longer number, a word, a phone, or a negative number;
            // (\d{1,3})                 the leading group of one to three digits;
            // ((?:[ \t\u{A0}\u{2009}\u{202F}]\d{3})+)   one or more groups of exactly three digits after a space;
            // ($|[^\d \t\u{A0}\u{2009}\u{202F}\-]|[ \t\u{A0}\u{2009}\u{202F}](?:[^\d]|$))   after the last group: the
            //                           end, a character that is no digit, space, or hyphen, or a space followed by
            //                           no digit. So «495 123 45 67» (a phone) and «5 100-метровых» are left alone.
            // The spaces between the groups become narrow no-break spaces; see `spaced_numbers` for the doubtful rest.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![func(
                r"(^|[^\d\p{L}.,+\-])(\d{1,3})((?:[ \t\u{A0}\u{2009}\u{202F}]\d{3})+)($|[^\d \t\u{A0}\u{2009}\u{202F}\-]|[ \t\u{A0}\u{2009}\u{202F}](?:[^\d]|$))",
                thousands_replacement,
            )],
        },
        Rule {
            id: "glued_units", group: G_NBSP,
            title: "Единицы, слитые с числом: «25мм», «4м³», «300dpi», «12,1в» → «25\u{A0}мм», «12,1\u{A0}В»",
            hint: "отделить единицу измерения от числа неразрывным пробелом: «25мм» → «25~мм», «4м³» → «4~м³», \
                «300dpi» → «300~dpi», «45вт» → «45~Вт», «12,1в» → «12,1~В».",
            class: Space, presets: FROM_PUNCT,
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // (\d)     the last digit of a number;
                // (UNIT)   a unit that is nothing else when glued to a number: lengths and areas with an optional
                //          power (мм, см, км, м², см³…), masses (мкг, мг, кг; not «г», which is a year), millilitres,
                //          watts with prefixes, kilo- and millivolts, milliamperes, hertz, pascals, bits, bytes, «атм»,
                //          «мин», «сек», and the resolutions dpi, lpi, ppi;
                // ($|[^\p{L}\d])   no letter or digit after it (put back): «5мая» and «3минуты» stay as they are.
                // Bare «г», «т», «л», «с», «А», «В», «Б» are not here: «1999г» and «10Б» (a school class) are no units.
                tpl(
                    r"(\d)((?:мк|н|м|с|д|к)?м[²³]?|(?:мк|м|к)г|мл|(?:к|М|Г)?Вт|кВ|мВ|мА|(?:к|М|Г)?Гц|(?:к|М)?Па|атм|(?:к|М|Г)?бит|(?:К|М|Г|Т)Б|мин|сек|dpi|lpi|ppi)($|[^\p{L}\d])",
                    "${1}\u{A0}${2}${3}",
                ),
                // ((?:\b(?:д|дом|кв|корп|стр|оф|школ[а-я]*|класс[а-я]*)\.?|№)[ \t\u{A0}]*)?   an optional address or
                //          school word before the number (group 1), in whose presence «15в» is a house, not volts;
                // (\d+(?:[.,]\d+)?)   the number, group 2;
                // (ватт|…|в|В|А|A)    a glued volt, ampere, or watt in any spelling, group 3;
                // ($|[^\p{L}\d])      no letter or digit after it (put back), group 4.
                // See `volts_fix`: a lower-case «в» is the preposition only when spaced, so a glued one is a volt.
                func(
                    r"((?:\b(?:д|дом|кв|корп|стр|оф|школ[а-я]*|класс[а-я]*)\.?|№)[ \t\u{A0}]*)?(\d+(?:[.,]\d+)?)(ватт|Ватт|ват|Ват|вт|ВТ|квт|КВт|КВТ|в|В|А|A)($|[^\p{L}\d])",
                    volts_fix,
                ),
            ],
        },
        Rule {
            id: "nbsp_units", group: G_NBSP, title: "Физические величины: «5\u{A0}кг», «220\u{A0}В», «3\u{A0}см»",
            hint: "привязать единицы измерения к числу: «5 кг» → «5~кг», «220 В» → «220~В».",
            class: Space, presets: FROM_SPACES,
            // A digit, spaces, then a unit as a whole word: an optional SI prefix (мк, к, М, Г, Т, д, с, м, н)
            // followed by a base unit, or one of a few standalone units (мин, сек, ч, КБ). The alternatives are
            // tried in order and the closing `\b` makes the engine back off until a whole word matches, so «мм»,
            // «мкм», «кВт», and «ГБ» all decompose correctly. Only existing spaces are replaced: inserting a space
            // into «10Б» would spoil a school class name.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Replace,
            steps: vec![
                // «5 кв. м», «10 куб. см»: the number, the abbreviation, and the unit are tied together.
                tpl(r"(\d)[ \t\u{A0}]*((?i:кв|куб))\.[ \t]*(мм|см|дм|км|м)\b", "${1}\u{A0}${2}.\u{A0}${3}"),
                // «кв. м» without a number.
                tpl(r"\b((?i:кв|куб))\.[ \t]*(мм|см|дм|км|м)\b", "${1}.\u{A0}${2}"),
                tpl(
                    r"(\d)[ \t]+((?:мк|к|М|Г|Т|д|с|м|н)?(?:моль|атм|бит|пикс|dpi|lpi|ppi|Па|Дж|Гц|Кл|Вт|Зв|Ом|га|лм|лк|кд|пт|м|т|ц|с|г|л|Ф|А|В|Н|Б)|мин|сек|ч|хв|год|КБ)\b",
                    "${1}\u{A0}${2}",
                ),
            ],
        },
        Rule {
            id: "nbsp_units_latin", group: G_NBSP, title: "Единицы латиницей: «5 kg», «600dpi» → «600 dpi»",
            hint: "привязать обозначение единицы к числу неразрывным пробелом и отделить слитное: «5 kg» → «5~kg», \
                «600dpi» → «600~dpi», «14 h» → «14~h».",
            class: Space, presets: FROM_SPACES,
            // SI and Jacques André («2,34 kg», «1_A»): a space between the number and the unit symbol, which must
            // not break. A space already there becomes a no-break one for any of the symbols listed; a symbol glued
            // to the number gets one only if it has two letters or more and cannot be read otherwise («600dpi»,
            // «5GB», but not «1990s» or «3D»). Single capitals that are often not units (A, B, K, L, N) are left out.
            scope: Scope::Latin,
            kind: Kind::Replace,
            steps: vec![
                tpl(
                    r"\b(\d+(?:[.,]\d+)?)[ \t]+(km|cm|mm|µm|nm|m|kg|mg|g|t|ml|mL|cl|dl|l|s|ms|µs|ns|min|h|Hz|kHz|MHz|GHz|W|kW|MW|kWh|V|kV|mV|mA|Ω|kΩ|J|kJ|MJ|kcal|cal|kN|Pa|kPa|MPa|hPa|bar|mbar|mol|dB|kB|KB|MB|GB|TB|dpi|ppi|px|pt|mph|ha)\b",
                    "${1}\u{A0}${2}",
                ),
                tpl(
                    r"\b(\d+(?:[.,]\d+)?)(km|cm|mm|kg|mg|ml|mL|kHz|MHz|GHz|Hz|kW|kWh|MW|kV|mV|mA|kJ|kN|kPa|MPa|hPa|dB|kB|KB|MB|GB|TB|dpi|ppi|px|mph)\b",
                    "${1}\u{A0}${2}",
                ),
            ],
        },
        Rule {
            id: "nbsp_number_words", group: G_NBSP, title: "Числа со словами: «5\u{A0}раз», «3\u{A0}млн», «10\u{A0}руб.»",
            hint: "привязать к числу следующее слово-счётчик: «5 раз» → «5~раз», «3 млн» → «3~млн».",
            class: Space, presets: FROM_SPACES,
            // A digit, optional spaces, and a word beginning with «раз», «млн», «млрд», «трлн», «тыс», «коп», «руб»,
            // «шт», «долл», «евро», «грн»: «45долл.» → «45 долл.».
            // No closing `\b` on purpose: «5 рублей», «2 тысячи», «3 раза» are tied as well.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(r"(\d)[ \t]*((?i:раз|млн|млрд|трлн|тыс|коп|руб|шт|долл|евро|грн))", "${1}\u{A0}${2}")],
        },
        Rule {
            id: "nbsp_currency", group: G_NBSP, title: "Знак валюты привязан к числу: «300\u{A0}$», «5\u{A0}€»", class: Space,
            hint: "привязать знак валюты к числу: «300 $» → «300~$», «5 €» → «5~€».",
            presets: FROM_SPACES,
            // A digit, optional spaces, a currency sign: one no-break space between them.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![tpl(r"(\d)[ \t]*([$€£¥₽₴₸₹₩₪₺₼₾₿¢₱₫₦₮])", "${1}\u{A0}${2}")],
        },
        Rule {
            id: "ruble_sign", group: G_PROOF, title: "«5 руб.» → «5\u{A0}₽» (в выводе LaTeX — с подтверждением)",
            hint: "заменить «руб.» знаком рубля: «5 руб.» → «5~₽» (для вывода в LaTeX — с подтверждением).",
            class: Other, presets: NO_PRESET,
            // A number and «руб.», after `nbsp_number_words` has tied them, so that only «руб.» and «₽» differ.
            // Optional and off in every preset. With LaTeX output each place is only offered
            // (see `AMBIGUOUS_IN_LATEX`), because «₽» needs a font or package that has it.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(r"(\d)[ \t\u{A0}]*руб\.", "${1}\u{A0}₽")],
        },
        // ── 4. Non-breaking spaces (after all punctuation is in place) ───────────────────────────────────────────
        Rule {
            id: "nbsp_dates", group: G_NBSP, title: "Даты: «1999\u{A0}года», «1990–1999\u{A0}гг.», «XIX\u{A0}в.»",
            hint: "привязать «год», «г.», «в.» к числу: «1999 года» → «1999~года», «XIX в.» → «XIX~в.».",
            class: Space, presets: FROM_SPACES,
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // A digit and «год» in any form: «года», «году», «годом», «годах» (longer endings tried first).
                tpl(r"(\d)[ \t]*((?i:год(?:ами|ах|ам|ов|ом|а|у|е|ы)?)\b)", "${1}\u{A0}${2}"),
                // A digit and «г.» or «гг.».
                tpl(r"(\d)[ \t]*((?i:гг?)\.)", "${1}\u{A0}${2}"),
                // A Roman numeral's last letter and «в.» or «вв.».
                tpl(r"([XIV])[ \t]*(вв?\.)", "${1}\u{A0}${2}"),
            ],
        },
        Rule {
            id: "nbsp_abbreviations", group: G_NBSP, title: "Сокращения: «т.\u{202F}е.», «до\u{A0}н.\u{202F}э.», «с.\u{202F}г.»",
            hint: "соединить части сокращений: «т. е.» → «т.\\,е.», «до н. э.» → «до~н.\\,э.», «P.S.» → «P.\\,S.».",
            class: Space, presets: FROM_SPACES,
            // ChkTeX Rule 12 in its Russian form: babel-russian sets `\frenchspacing`, so the space after an
            // abbreviation needs no `\ `; what matters is that no line break parts the abbreviation from its word.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // «т. е.», «т. д.», «т. п.», «т. к.», «т. н.», «т. ч.» — joined by a narrow no-break space.
                tpl(r"\b([тТ])\.[ \t]*([едпкнч])\.", "${1}.\u{202F}${2}."),
                // «г.», «гг.», «в.», «вв.» directly before «н. э.», with or without spaces: «100 г.н.э.» → «100 г. н. э.».
                tpl(r"\b((?i:гг?|вв?))\.[ \t]*((?i:н))\.[ \t]*((?i:э))\.", "${1}.\u{A0}${2}.\u{202F}${3}."),
                // «н. э.» after a word or number: a no-break space before it, a narrow one inside.
                tpl(r"([\p{L}\d])[ \t]+((?i:н))\.[ \t]*((?i:э))\.", "${1}\u{A0}${2}.\u{202F}${3}."),
                // «н. э.» anywhere else (for instance, at the start of a line).
                tpl(r"\b((?i:н))\.[ \t]*((?i:э))\.", "${1}.\u{202F}${2}."),
                // «с. г.» (сего года); lower case only, since «С. Г.» are more likely initials.
                tpl(r"\b(с)\.[ \t]*(г)\.", "${1}.\u{202F}${2}."),
                // «P. P. S.» and «P. S.»: the letters joined by narrow no-break spaces, a lost final dot restored.
                // The first dot is required, so that «PS5» and a bare «PS» stay as they are.
                tpl(
                    r"\b([Pp])\.[ \t\u{A0}\u{202F}]*([Pp])\.[ \t\u{A0}\u{202F}]*([Ss])\b\.?",
                    "${1}.\u{202F}${2}.\u{202F}${3}.",
                ),
                tpl(r"\b([Pp])\.[ \t\u{A0}\u{202F}]*([Ss])\b\.?", "${1}.\u{202F}${2}."),
            ],
        },
        Rule {
            id: "nbsp_abbreviations_uk", group: G_NBSP, title: "Украинские сокращения: «1999 р.», «XIX ст.», «т. ін.», «див. вище»",
            hint: "поставить неразрывные пробелы в украинских сокращениях: «1999р.» → «1999~р.», «XIX ст.» → «XIX~ст.», \
                «т.ін.» → «т.\\,ін.», «до н. е.» → «до~н.\\,е.», «див. вище» → «див.~вище», «стор. 21» → «стор.~21», \
                «30 жовтня» → «30~жовтня».",
            class: Space, presets: FROM_SPACES,
            // The Ukrainian counterparts of `nbsp_dates`, `nbsp_abbreviations`, and `nbsp_references`, with their
            // spaces: a word-wide no-break space between a number and its abbreviation, a narrow one inside a
            // two-part abbreviation.
            scope: Scope::Ukrainian,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"(\d)[ \t]*((?i:рр|р)\.)", "${1}\u{A0}${2}"),
                tpl(r"(\d)[ \t]+((?i:рок(?:у|ів|ом|ами|ах|ам|и|і)?)\b)", "${1}\u{A0}${2}"),
                tpl(r"([XIV])[ \t]*(ст\.)", "${1}\u{A0}${2}"),
                tpl(r"\b([тТ])\.[ \t]*(д|п|ін|зв)\.", "${1}.\u{202F}${2}."),
                tpl(r"([\p{L}\d])[ \t\u{A0}]+((?i:н))\.[ \t]*((?i:е))\.", "${1}\u{A0}${2}.\u{202F}${3}."),
                // «див.» before any word; the numbering abbreviations («рис. 3», «с. 15», «ст. 5») before a number
                // only, so that «XIX ст.» is not tied to the word after it.
                tpl(r"\b(див)\.[ \t]+", "${1}.\u{A0}"),
                tpl(r"\b(рис|мал|табл|розд|стор|іл|ілл|с|п|пп|т|ч|вип|ст)\.[ \t]*(\d)", "${1}.\u{A0}${2}"),
                // A day and its month: «30 жовтня» → «30~жовтня».
                tpl(
                    r"\b(\d{1,2})[ \t]+(січня|лютого|березня|квітня|травня|червня|липня|серпня|вересня|жовтня|листопада|грудня)\b",
                    "${1}\u{A0}${2}",
                ),
            ],
        },
        Rule {
            id: "nbsp_addresses", group: G_NBSP, title: "Адреса: «ул.\u{A0}Ленина», «д.\u{A0}5», «корп.\u{A0}2», «оф.\u{A0}3»",
            hint: "привязать адресные сокращения: «ул. Ленина» → «ул.~Ленина», «д. 5» → «д.~5».",
            class: Space, presets: FROM_SPACES,
            // ChkTeX Rule 12 in its Russian form (see `nbsp_abbreviations`).
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // «ул.» is tied to whatever follows it on the line.
                // The abbreviations are case-insensitive through `(?i:…)` («Ул. Ленина» at the start of a sentence),
                // while the following character keeps its exact class.
                tpl(r"\b((?i:ул))\.[ \t]*([^\s.,;:!?)\]»])", "${1}.\u{A0}${2}"),
                // House, building, flat, office followed by a number (or a LaTeX command such as `\ref`).
                tpl(r"\b((?i:д|корп|кор|стр|кв|оф))\.[ \t]*([0-9\\])", "${1}.\u{A0}${2}"),
                // Other address words followed by a capitalised name or a number: «г. Москва», «пер. Тихий».
                tpl(r"\b((?i:пер|пр|просп|пл|наб|бул|ш|г|пос|дер))\.[ \t]*([А-ЯЁ\d])", "${1}.\u{A0}${2}"),
            ],
        },
        Rule {
            id: "nbsp_company_forms", group: G_NBSP,
            title: "Формы собственности: «ООО\u{A0}«Ромашка»», «ЗАО\u{A0}Альфа», «ИП\u{A0}Иванов»",
            hint: "привязать форму собственности к названию: «ООО «Ромашка»» → «ООО~«Ромашка»», «ИП Иванов» → \
                «ИП~Иванов».",
            class: Space, presets: FROM_SPACES,
            // \b(ООО|ОАО|…|НИИ)   an abbreviation of a form of ownership (or of a research institute) as a whole word;
            // [ \t]+               the spaces after it;
            // (["«„“A-ZА-ЯЁ])      the name, opening with a quotation mark or a capital.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(
                r#"\b(ООО|ОАО|ЗАО|ПАО|НАО|АО|ИП|ЧП|ТОО|ОДО|АНО|НКО|ГУП|МУП|ФГУП|ГБУ|МБУ|НИИ)[ \t]+(["«„“A-ZА-ЯЁ])"#,
                "${1}\u{A0}${2}",
            )],
        },
        Rule {
            id: "nbsp_numero_signs", group: G_NBSP, title: "Привязка знаков «№», «#», «§» к числу узким неразрывным пробелом",
            hint: "привязать «№», «#», «§» к числу: «№ 5» → «№\\,5», «§ 3» → «§\\,3», «§IV» → «§\\,IV».",
            class: Space, presets: FROM_SPACES,
            scope: Scope::Cyrillic,
            kind: Kind::Replace,
            steps: vec![
                // ([№§])[ \t\u{A0}]*(\d)   the numero or section sign, any spaces (or none), and a digit: «№5», «§ 3».
                tpl(r"([№§])[ \t\u{A0}]*(\d)", "${1}\u{202F}${2}"),
                // §[ \t\u{A0}]*([IVXLC]+)\b   the section sign before a Roman numeral as a whole word: «§IV» → «§ IV».
                tpl(r"(§)[ \t\u{A0}]*([IVXLC]+)\b", "${1}\u{202F}${2}"),
                // ([ \t\u{A0}(«„])#[ \t\u{A0}]*(\d)   a hash meaning a number. It must follow a space, a bracket, or an
                // opening quote, which keeps out «C#5», the entity «&#8212;», and a Markdown heading «# 1. …» at the
                // start of a line (no space before it there).
                tpl(r"([ \t\u{A0}(«„])#[ \t\u{A0}]*(\d)", "${1}#\u{202F}${2}"),
            ],
        },
        Rule {
            id: "hash_numero", group: G_PROOF, title: "Знак решётки перед числом → знак номера: «#\u{202F}5» → «№\u{202F}5»",
            hint: "предложить знак номера вместо решётки перед числом: «#5» → «№\\,5».",
            class: Other, presets: FROM_PROOF,
            // ([ \t\u{A0}(«„])#   a hash after a space, a bracket, or an opening quote, as in the rule above;
            // ([ \t\u{A0}\u{202F}]*\d)   whatever spaces follow, and a digit, both kept as they are.
            // Only the sign changes, so the place to decide is the bare «#»; the space is the business of
            // `nbsp_numero_signs`, which runs just before. Always asked: «#1» may be a hashtag or a rank in a list.
            scope: Scope::Cyrillic,
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"([ \t\u{A0}(«„])#([ \t\u{A0}\u{202F}]*\d)", "${1}№${2}")],
        },
        Rule {
            id: "nbsp_references", group: G_NBSP, title: "Ссылки: «см.\u{A0}выше», «рис.\u{A0}3», «с.\u{A0}15», «главе\u{A0}3»",
            hint: "привязать ссылку к слову перед ней: «см. выше» → «см.~выше», «рис. 3» → «рис.~3», «рис. \\ref{f1}» \
                → «рис.~\\ref{f1}».",
            class: Space, presets: FROM_SPACES,
            // ChkTeX Rules 2 and 12 (the latter in its Russian form, see `nbsp_abbreviations`).
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // References followed by a number or a LaTeX command: «рис. 3», «с. 15», «табл. \ref{t1}».
                tpl(r"\b((?i:п|пп|табл|рис|илл|стр|с|гл|ст|ч|кн|вып))\.[ \t]*([0-9\\])", "${1}.\u{A0}${2}"),
                // «глава», «том», «часть», «раздел» in any case form followed by an Arabic or Roman number: «главе 3»,
                // «в томе II». Longer endings come first in each alternation, and the closing `\b` keeps «главами»
                // from being read as «глава» + «ми».
                tpl(
                    r"\b((?i:глав(?:ами|ах|ам|ой|ою|а|ы|е|у)?|том(?:ами|ах|ам|ом|ов|а|е|у|ы)?|част(?:ями|ях|ям|ью|ей|и|ь)|раздел(?:ами|ах|ам|ом|ов|а|е|у|ы)?))[ \t]+(\d|[IVXLC]+\b)",
                    "${1}\u{A0}${2}",
                ),
                // «см.» is tied to whatever follows: «см. выше», «См. рис. 3».
                // Punctuation right after it («См.: выше») takes no space.
                tpl(r"\b((?i:см))\.[ \t]*([^\s.,;:!?)\]»])", "${1}.\u{A0}${2}"),
                // «тел.» is tied to the number after it, which may begin with «+» or a bracket: «тел. +7 495…».
                tpl(r"\b((?i:тел))\.[ \t]*([+(\d])", "${1}.\u{A0}${2}"),
                // «тов.» is tied to the surname or initial after it: «тов. Иванов».
                tpl(r"\b((?i:тов))\.[ \t]*([А-ЯЁ])", "${1}.\u{A0}${2}"),
                // ChkTeX Rule 2: a word before a LaTeX reference or citation command is tied to it, so that a line
                // break never parts «рисунок» from its number: «рисунок~\ref{f}», «работу~\cite{a}». The word has two
                // letters or more (shorter ones are tied by the preposition rules); the commands are ChkTeX's `Linker`
                // list with the common relatives: `\ref`, `\vref`, `\pageref`, `\eqref`, `\autoref`, `\cref`,
                // `\Cref`, `\nameref`, and `\cite` with its variants (`\citep`, `\citet`, …).
                tpl(
                    r"(\p{L}{2,})[ \t]+(\\(?:ref|vref|pageref|eqref|autoref|cref|Cref|nameref|cite[a-zA-Z]*)\b)",
                    "${1}\u{A0}${2}",
                ),
            ],
        },
        Rule {
            id: "nbsp_english", group: G_NBSP, title: "Неразрывные пробелы в английском: «Mr Smith», «Chapter 3», «p. 21», «© 2026», «Henry VIII»",
            hint: "поставить неразрывный пробел после обращения, перед номером главы, рисунка, страницы, после «©» и \
                перед порядковым римским числом: «Mr Smith» → «Mr~Smith», «Chapter 12» → «Chapter~12», «p. 21» → \
                «p.~21», «© 2026» → «©~2026», «Henry VIII» → «Henry~VIII».",
            class: Space, presets: FROM_SPACES,
            // The TeXbook, chapter 14 (ties: «Chapter~12», «Mr.~Smith», «Louis~XIV»), and Butterick («Nonbreaking
            // spaces»: after a reference mark, an honorific, «§», «¶», and «©»). The regnal numbers are II to XX,
            // so that the pronoun «I» is never tied to the word before it.
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"\b(Mr|Mrs|Ms|Mx|Dr|Prof|Rev|Revd|St|Capt|Col|Gen|Lt|Sgt|Sir|Dame|Lord|Lady)(\.?)[ \t]+(\p{Lu})", "${1}${2}\u{A0}${3}"),
                tpl(
                    r"(\b(?:Chapters?|Chap\.|Ch\.|ch\.|Sections?|Sect\.|Sec\.|Figures?|Figs?\.|figs?\.|Tables?|Tab\.|Equations?|Eqs?\.|eqs?\.|pages?|p\.|pp\.|Volumes?|Vols?\.|vols?\.|Nos?\.|nos?\.|Part|Appendix|Articles?|Art\.|art\.|lines?)|§§?|¶¶?)[ \t]+(\d|[IVXLC]+\b|[A-Z]\b)",
                    "${1}\u{A0}${2}",
                ),
                // The short references written solid: «p.21» → «p.~21» (the one-letter «p.» escapes `space_after_punct`).
                tpl(r"\b(p|pp|ch|Ch|fig|Fig|figs|Figs|eq|Eq|vol|Vol|no|No|sec|Sec)\.(\d)", "${1}.\u{A0}${2}"),
                tpl(r"©[ \t]+(\d)", "©\u{A0}${1}"),
                tpl(r"\b(\p{Lu}\p{Ll}+)[ \t]+(II|III|IV|V|VI|VII|VIII|IX|X|XI|XII|XIII|XIV|XV|XVI|XVII|XVIII|XIX|XX)\b", "${1}\u{A0}${2}"),
            ],
        },
        Rule {
            id: "nbsp_french", group: G_NBSP, title: "Неразрывные пробелы во французском: «M. Dupont», «p. 23», «XIXe siècle», «14 h 30»",
            hint: "поставить неразрывный пробел после обращения и сокращения перед номером, в датах, веках, часах и \
                перед порядковым римским числом: «M. Dupont» → «M.~Dupont», «fig. 3» → «fig.~3», «23 novembre 1990» → \
                «23~novembre~1990», «XIXe siècle» → «XIXe~siècle», «14 h 30» → «14~h~30», «Louis XIV» → «Louis~XIV».",
            class: Space, presets: FROM_SPACES,
            // Jacques André, § 5.1.3 («Mme_Hugo, D._Knuth, t._vii, art._237, fig._3, Louis_xiv, 23_novembre_1990»,
            // «9_h_14_min»), and the Idelux guide (a day and its month; a century and «siècle»). Spaces typed
            // between the parts are made unbreakable; none is inserted into «14h30», which Belgian usage allows.
            scope: Scope::French,
            kind: Kind::Replace,
            steps: vec![
                tpl(r"\b(M\.|MM\.|Mmes?|Mlles?|Dr|Pr|Me|Mgr)[ \t]+(\p{Lu})", "${1}\u{A0}${2}"),
                tpl(
                    r"(\b(?:p|pp|t|art|fig|chap|vol|éd|tab|ann|ch)\.|\bn°|\bnos?\b|§)[ \t]+([\dIVXLCDMivxlcdm])",
                    "${1}\u{A0}${2}",
                ),
                // The short references written solid: «p.15» → «p.~15».
                tpl(r"\b(p|pp|t|art|fig|chap|vol)\.(\d)", "${1}.\u{A0}${2}"),
                tpl(r"\b([IVXLCDM]+(?:e|er))[ \t]+(siècles?)\b", "${1}\u{A0}${2}"),
                tpl(
                    r"\b(\d{1,2}|1er)[ \t]+(janvier|février|mars|avril|mai|juin|juillet|août|septembre|octobre|novembre|décembre)\b",
                    "${1}\u{A0}${2}",
                ),
                tpl(
                    r"\b(janvier|février|mars|avril|mai|juin|juillet|août|septembre|octobre|novembre|décembre)[ \t]+(\d{4})\b",
                    "${1}\u{A0}${2}",
                ),
                tpl(r"\b(\d{1,2})[ \t]+h[ \t]+(\d{2})\b", "${1}\u{A0}h\u{A0}${2}"),
                tpl(r"\b(\p{Lu}\p{Ll}+)[ \t]+(II|III|IV|V|VI|VII|VIII|IX|X|XI|XII|XIII|XIV|XV|XVI|XVII|XVIII|XIX|XX)\b", "${1}\u{A0}${2}"),
            ],
        },
        // ── 5. Strict proofreading: ambiguous places, offered to the user as choices ─────────────────────────────────
        Rule {
            id: "merge_mixed_spaces", group: G_SPACES, title: "Несколько пробелов разного вида подряд → один",
            hint: "оставить один пробел там, где подряд стоят пробелы разного вида, например обычный и неразрывный.",
            class: Space, presets: FROM_PUNCT,
            // Two or more spaces of which at least one is no-break (U+00A0), narrow no-break (U+202F), or thin
            // (U+2009): «слово\u{A0} слово», «~ » in LaTeX. Two alternatives, because a regex cannot both demand
            // a special space and a length of two: ordinary spaces first and then a special one, or a special one
            // and then anything. The strongest space stays (see `strongest_space`). Runs after every rule that places
            // no-break spaces, so that their combinations with the spaces of the source are caught as well.
            // ChkTeX Rule 39: an ordinary space next to a no-break one (LaTeX `~`) prints as two.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![func(
                r"[ \t]+[\u{A0}\u{202F}\u{2009}][ \t\u{A0}\u{202F}\u{2009}]*|[\u{A0}\u{202F}\u{2009}][ \t\u{A0}\u{202F}\u{2009}]+",
                strongest_space,
            )],
        },
        Rule {
            id: "quote_punct_british", group: G_PROOF, title: "Точка или запятая перед кавычкой: “word.” → “word”.?",
            hint: "предложить вынести точку или запятую за закрывающую кавычку, если она не относится к цитате, как \
                принято в британском английском: «‘word,’» → «‘word’,».",
            class: Punct, presets: FROM_PROOF,
            // ChkTeX Rule 38, British (logical) usage: a full stop or a comma stands inside the quotation marks only
            // if it belongs to the quotation, and only the author knows whether it does (‘He said, “I am going.”’
            // keeps its full stop inside), so the move is offered, not made. Group 1 is the last character quoted,
            // not a mark itself; group 2 the mark; group 3 the closing quotation mark. Only for British English (see
            // `BRITISH_RULES`).
            scope: Scope::English,
            kind: Kind::Ambiguous,
            steps: vec![tpl(r#"([^\s.,])([.,])(["”’])"#, "${1}${3}${2}")],
        },
        Rule {
            id: "ellipsis_suspicious", group: G_PROOF, title: "Две точки «..» или «.?» — многоточие?", class: Punct,
            hint: "спросить, не многоточие ли две точки или «.?»: «Ну..» → «Ну…», «Что.?» → «Что?..».",
            // From preset 3 on: two dots are always doubtful, so the place is marked red and offered, never fixed.
            presets: FROM_PROOF,
            // ChkTeX Rule 11: two full stops are offered as an ellipsis.
            scope: Scope::International,
            kind: Kind::Ambiguous,
            steps: vec![
                // Exactly two dots after anything but «?», «!», a dot, or a space: an ellipsis with a dot missing, or a
                // full stop typed twice. `(?m)` lets `$` match at a line end.
                tpl(r"(?m)([^.?!\s])\.\.([^.?!]|$)", "${1}…${2}"),
                // A full stop right before «?» or «!»: «Что.?» is most likely «Что?..», but «и т. д.?» is correct.
                tpl(r"(\p{L})\.([?!])", "${1}${2}.."),
            ],
        },
        Rule {
            id: "mark_after_quote", group: G_STRICT_AMB, title: "«?» или «!» после кавычки — внести внутрь?", class: Punct,
            hint: "предложить внести «?» или «!» внутрь кавычек: «Он спросил «Кто там»?» → «Он спросил «Кто там?»».",
            presets: STRICT_ONLY,
            // «Ты читал «Войну и мир»?» is right as it is, «он крикнул «Стой»!» probably not: the user decides.
            // ChkTeX Rule 38 in its Russian form: «?» and «!» after a quotation mark are offered inside it.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"»([?!]+)", "${1}»")],
        },
        Rule {
            id: "sentence_in_brackets", group: G_STRICT_AMB, title: "Предложение в скобках: «(Так надо).» → «(Так надо.)»?",
            hint: "предложить внести точку внутрь скобок, если в них целое предложение: «(Так надо).» → «(Так \
                надо.)».",
            class: Punct, presets: STRICT_ONLY,
            // The end of a sentence, spaces, an opening bracket, a capital, text without brackets that does not end in
            // a sentence mark, the closing bracket, and a full stop after it: a whole sentence in brackets keeps its
            // full stop inside.
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"([.!?…][ \t\u{A0}]+)\(([А-ЯЁ][^()\n]*[^.!?…()\n])\)\.", "${1}(${2}.)")],
        },
        Rule {
            id: "ellipsis_after_bracket", group: G_STRICT_AMB, title: "Многоточие после скобки: «(так)…» → «(так…)»?",
            hint: "предложить внести многоточие внутрь скобок: «(так)…» → «(так…)».",
            class: Punct, presets: STRICT_ONLY,
            // \(([^()\n]*[^\s()…])\)…   an opening bracket, text without brackets or a line break that does not end
            // in a space or an ellipsis, the closing bracket, and an ellipsis right after it (`ellipsis` has turned
            // «...» into «…» already). The ellipsis may belong to the bracket or to the whole sentence: asked.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"\(([^()\n]*[^\s()…])\)…", "(${1}…)")],
        },
        Rule {
            id: "space_around_brackets_tight", group: G_STRICT_AMB, title: "Скобка вплотную к слову: «текст(пример)» → «текст (пример)»?",
            hint: "предложить пробел перед скобкой, прилипшей к слову: «текст(пример)» → «текст (пример)».",
            class: Space, presets: STRICT_ONLY,
            // ChkTeX Rule 36: for the cases `space_around_brackets` leaves alone, one word in brackets glued to a
            // Cyrillic word, «текст(пример)» or «(пример)текст». It may be a missing space or a deliberate
            // «студент(ка)».
            scope: Scope::International,
            kind: Kind::Ambiguous,
            steps: vec![
                tpl(r"([А-ЯЁЄІЇҐа-яёєіїґ])\(([^()\s]+)\)", "${1} (${2})"),
                tpl(r"\(([^()\s]+)\)([А-ЯЁЄІЇҐа-яёєіїґ])", "(${1}) ${2}"),
                // Latin words of two letters at least: «text(example)», but not «f(x)».
                tpl(r"(\p{Latin}{2})\(([^()\s]+)\)", "${1} (${2})"),
                tpl(r"\(([^()\s]+)\)(\p{Latin}{2})", "(${1}) ${2}"),
            ],
        },
        Rule {
            id: "vy_capital", group: G_STRICT_AMB, title: "«Вы», «Ваш» с прописной в середине предложения → строчная?",
            hint: "предложить строчную букву в «Вы», «Ваш» посреди предложения: «спасибо Вам» → «спасибо вам».",
            class: Word, presets: STRICT_ONLY,
            // A letter, digit, or «,;:)»» and spaces (that is, not a sentence start), then a form of «Вы» or «Ваш».
            // The capital is right only in a personal address to one person, so every place is offered.
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![tpl(
                r"([\p{L}\d,;:)»][ \t\u{A0}]+)В(ы|ас|ам|ами|аш|аша|аше|ашего|ашей|ашему|ашем|аши|аших|ашим|ашими|ашу|ашею)\b",
                "${1}в${2}",
            )],
        },
        Rule {
            id: "year_abbreviation", group: G_STRICT_AMB, title: "«1990 году» → «1990\u{A0}г.»?", class: Word,
            hint: "предложить сократить «году» до «г.»: «в 1990 году» → «в 1990~г.».",
            presets: STRICT_ONLY,
            // A four-digit number (most likely a year) and a singular form of «год». Not certain: «2000 год» may be a
            // count of years in some texts, and the full word may be wanted for style.
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"(\d{4})[ \t\u{A0}]+((?i:год(?:а|у|ом|е)?))\b", "${1}\u{A0}г.")],
        },
        Rule {
            id: "bind_numbers", group: G_STRICT_AMB, title: "Непривязанное число: к какому слову привязать?",
            hint: "спросить, к какому соседнему слову привязать число без пары: «получил 5 оценок» → «получил~5 \
                оценок» или «5~оценок».",
            class: Space, presets: STRICT_ONLY,
            // Numbers already tied by the rules above have a no-break space and are not matched.
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![
                // (\p{L}+)[ \t]+(\d+)[ \t]+(\p{L})   a word, a number, and the next word, all with ordinary spaces: two
                // proposals, the number tied to the next word («стоило 5⍽рублей») or to the previous one («глава⍽5 и»).
                func(r"(\p{L}+)[ \t]+(\d+)[ \t]+(\p{L})", bind_number_alternatives),
                // (^|[\s(«„])(\d+)[ \t]+(\p{L})   a number with no word before it (a line start, a bracket, a quote,
                // or punctuation and a space): only the next word is left to tie it to.
                tpl(r"(^|[\s(«„])(\d+)[ \t]+(\p{L})", "${1}${2}\u{A0}${3}"),
            ],
        },
        Rule {
            id: "letters_for_digits", group: G_STRICT_AMB, title: "Буквы О, O, З вместо цифр 0 и 3?", class: Word,
            hint: "подсветить буквы О, O, З, набранные в числах вместо цифр: «2О2З» вместо «2023».",
            presets: STRICT_ONLY,
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![
                // A whole token of digits and look-alike letters with at least one letter next to a digit: «2О24»,
                // «З0». `\b` on both sides keeps «СО2» (a letter before «О») out.
                func(r"\b[\dОOЗ]*(?:\d[ОOЗ]|[ОOЗ]\d)[\dОOЗ]*\b", letters_to_digits),
                // A Latin «O» or a Cyrillic «З» standing alone between spaces, ties, or hyphens.
                func(r"([ \t\u{A0}~-])([OЗ])([ \t\u{A0}~-])", letters_to_digits),
            ],
        },
        Rule {
            id: "nbsp_space_combo", group: G_STRICT_AMB, title: "Неразрывный пробел перед «»», «“» или «)»?",
            hint: "подсветить неразрывный пробел перед закрывающей кавычкой или скобкой: «слово~»» — скорее всего, \
                ошибка.",
            class: Space, presets: STRICT_ONLY,
            // Mixed runs of spaces are merged without asking by `merge_mixed_spaces`; here only the remaining doubt:
            // a no-break space before a closing quote or bracket ties nothing.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"\u{A0}([»“)])", "${1}")],
        },
        Rule {
            id: "minus_sign", group: G_STRICT_AMB, title: "Дефис перед числом → минус «−»: «-5 °C» → «−5 °C»?", class: Dash,
            hint: "предложить знак минуса вместо дефиса перед числом: «-5 °C» → «−5 °C».",
            presets: FROM_PROOF,
            // (^|[ \t\u{A0}(«„"])   the start of a line, a space, a bracket, or an opening quote before it (so «A-5» and
            //                       «5-3» are no negative numbers);
            // [-–‒](\d)             a hyphen, en dash, or figure dash glued to a digit.
            scope: Scope::International,
            kind: Kind::Ambiguous,
            steps: vec![tpl(r#"(?m)(^|[ \t\u{A0}(«„"])[-–‒](\d)"#, "${1}−${2}")],
        },
        Rule {
            id: "long_numbers", group: G_STRICT_AMB, title: "Длинное число без разрядов: «1234567» → «1\u{202F}234\u{202F}567»?",
            hint: "предложить разделить длинное число на разряды: «1234567» → «1\\,234\\,567».",
            class: Space, presets: FROM_PROOF,
            // \d+(?:[.,]\d+)?   a number with an optional fraction; `long_number_replacer` groups an integer part of
            // five digits or more from the right and a fraction of five digits or more from the left, unless the number
            // is a part of something else: «+7…», «№ 12345», «ГОСТ 12345-78», «12:30», «1.2.3». Postcodes and phones
            // look alike, so every place is only offered.
            scope: Scope::Pages(&["ru", "uk", "fr"]),
            kind: Kind::Ambiguous,
            steps: vec![contextual(r"\d+(?:[.,]\d+)?", long_number_replacer)],
        },
        Rule {
            id: "homographs", group: G_STRICT_AMB, title: "Омограф: поставить ударение? («за́мок» или «замо́к»)",
            hint: "спросить, поставить ли ударение в омографе: «замок» → «за́мок» или «замо́к».",
            class: Word, presets: PARANOIA_ONLY,
            // [\p{L}\p{M}]+(?:-[\p{L}\p{M}]+)*   every word, hyphenated parts and stress marks included; the words found
            // in `data/homographs-ru.txt` (Wiktionary, stihi.ru, accentonline.ru) become choices with one variant per
            // stress. The stress is the combining acute U+0301 in plain text, `&#x301;` in HTML, `\'{о}` in LaTeX.
            // A word that already has a stress mark or «ё» is settled and left alone.
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![func(r"[\p{L}\p{M}]+(?:-[\p{L}\p{M}]+)*", homograph_stresses)],
        },
        Rule {
            id: "exclamation_question", group: G_STRICT_AMB, title: "«!?» → «?!» (вопрос прежде восклицания)?",
            hint: "предложить порядок «?!» вместо «!?»: «Что!?» → «Что?!».",
            class: Punct, presets: STRICT_ONLY,
            // «!?» with no further «!» or «?» on either side (so that «!!?» and «?!» are left alone). The usual order is
            // «?!», but an author who stresses the exclamation may write «!?» on purpose: hence only a proposal.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"(?m)(^|[^!?])!\?($|[^!?])", "${1}?!${2}")],
        },
        Rule {
            id: "double_numero", group: G_STRICT_AMB, title: "«№№ 5, 6», «§§ 3–4» → «№ 5, 6», «§ 3–4»?", class: Other,
            hint: "предложить один знак вместо удвоенного: «№№ 5, 6» → «№ 5, 6», «§§ 3–4» → «§ 3–4».",
            presets: STRICT_ONLY,
            // The doubled sign for the plural is old-fashioned; modern handbooks write a single sign before a list.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"№№", "№"), tpl(r"§§", "§")],
        },
        Rule {
            id: "latex_skipped", group: G_STRICT_AMB, title: "Пропуск в цитате «<…>» → \\skipped{} (для LaTeX)?",
            hint: "предложить заменить пропуск в цитате макросом: «<…>» → «\\skipped{}» (для вывода в LaTeX).",
            class: Punct, presets: STRICT_ONLY,
            // Angle brackets around three dots or an ellipsis. Offered, not applied: the user decides whether the
            // omission becomes the custom macro `\skipped{}` (in plain text and HTML it still reads «<…>»).
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"<(?:\.\.\.|…)>", "\u{E007}")],
        },
        Rule {
            id: "comma_before_a_no", group: G_STRICT_AMB, title: "Нет запятой перед «а», «но»: поставить?", class: Punct,
            hint: "предложить запятую перед «а» и «но»: «Я пошёл а он остался» → «Я пошёл, а он остался».",
            presets: STRICT_ONLY,
            // ([\p{L}»“)])         the end of the previous word, quotation, or bracket (group 1): not a comma, and not
            //                      a digit, so that «5 А» (amperes) is spared;
            // ([ \t\u{A0}]+        group 2 opens: the space between, ordinary or no-break, kept as it is;
            // (?:а|но)             the conjunction in lower case (a capital «А» after a word is an abbreviation or a
            //                      name);
            // (?:[\s,.;:!?…]|$))   then a space or punctuation, so that «а-ля» is no conjunction; group 2 closes.
            // The comma goes between the two groups. Only offered: «не только… но и» and the like need no comma, and
            // the eye decides. The place shown is the word before the comma, since the conjunction itself is unchanged.
            scope: Scope::Russian,
            kind: Kind::Ambiguous,
            steps: vec![tpl(r"(?m)([\p{L}»“)])([ \t\u{A0}]+(?:а|но)(?:[\s,.;:!?…]|$))", "${1},${2}")],
        },
        Rule {
            id: "english_closed_compounds", group: G_STRICT_AMB, title: "«some one», «any body», «some where» → «someone», «anybody», «somewhere»?",
            hint: "предложить слитное написание: «some one» → «someone», «any body» → «anybody», «some where» → \
                «somewhere»; «any one of them» и «no body was found» бывают правильными, поэтому только предложение.",
            class: Word, presets: STRICT_ONLY,
            // The English counterpart of `hyphen_to_libo`: the compound pronouns and adverbs written in two words.
            // «No one» is correct in two words and is not offered; «some time» and «every one» are left out, being
            // as often right as wrong.
            scope: Scope::English,
            kind: Kind::Ambiguous,
            steps: vec![
                tpl(r"\b((?i:any|some|every|no))[ \t]+((?i:body|where|thing))\b", "${1}${2}"),
                tpl(r"\b((?i:any|some))[ \t]+((?i:one|how))\b", "${1}${2}"),
            ],
        },
        Rule {
            id: "leftover_double_hyphens", group: G_SYMBOLS,
            hint: "заменить оставшиеся «--»: между цифрами — коротким тире («5--7» → «5–7»), между буквами — длинным.",
            title: "Оставшиеся «--»: между цифрами → «–», между буквами → «—»", class: Dash, presets: FROM_PUNCT,
            // Whatever «--» (or «---») survived all the dash rules above: `hyphen_to_dash` takes the spaced ones and
            // `number_range` the single hyphens, so here are the glued or half-glued «5--7», «слово--слово»,
            // «слово-- слово». Runs before the LaTeX markers of section 6, so that its dashes get `"---` and `"--~`.
            // ChkTeX Rule 8: double hyphens left over become the dash their place calls for.
            scope: Scope::Pages(&["ru", "uk", "fr"]),
            kind: Kind::Replace,
            steps: vec![
                // (\d)[ \t]*--[ \t]*(\d)   two numbers: an en dash without spaces, as in any range («5--7» → «5–7»).
                tpl(r"(\d)[ \t]*--[ \t]*(\d)", "${1}–${2}"),
                // ([а-яёa-z])-{2,3}([А-ЯЁA-Z])   a lower-case letter glued to a capital: a joint name, «Бойля--Мариотта»,
                // which takes an em dash without spaces (`dash_joint` makes it `"--~` in LaTeX).
                tpl(r"([а-яёa-z])-{2,3}([А-ЯЁA-Z])", "${1}—${2}"),
                // (\p{L})[ \t]*-{2,3}[ \t]*(\p{L})   any other two letters: an em dash between words, tied to the word
                // before it and followed by a space, as `hyphen_to_dash` writes it. The second letter is consumed, so
                // the step runs twice for «а--б--в».
                tpl(r"(\p{L})[ \t]*-{2,3}[ \t]*(\p{L})", "${1}\u{A0}— ${2}"),
                tpl(r"(\p{L})[ \t]*-{2,3}[ \t]*(\p{L})", "${1}\u{A0}— ${2}"),
            ],
        },
        // ── 6. LaTeX-specific distinctions, stored as semantic markers (see `formats::semantic`) ──────────────────
        // In plain text and HTML these markers export to the very characters that were there before, so the rules
        // are useful only with LaTeX output; no preset includes them.
        Rule {
            id: "dash_dialogue", group: G_LATEX, title: "Диалоговое тире в начале строки → \"--*", class: Dash,
            hint: "записать тире в начале реплики диалога макросом babel: «— Привет» → «\"--*Привет».",
            presets: NO_PRESET,
            // A line start, optional spaces, a dash, and at least one space (ordinary or no-break).
            // ChkTeX Rule 8: the dialogue dash as babel-russian writes it in LaTeX output.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(r"(?m)^[ \t]*—[ \t\u{A0}]+", "\u{E001}")],
        },
        Rule {
            id: "dash_russian", group: G_LATEX, title: "Тире между словами → \"---", class: Dash, presets: NO_PRESET,
            hint: "записать тире между словами макросом babel, который сам ставит нужные пробелы: «Москва — столица» \
                → «Москва \"--- столица».",
            // A non-space, any spaces (ordinary or no-break), a dash, and spaces after it. The dash already carries
            // its no-break space before it in LaTeX, so no stray `~` is left in front of `"---`.
            // ChkTeX Rule 8: the dash between words as babel-russian writes it in LaTeX output.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(r"(\S)[ \t\u{A0}]*—[ \t]+", "${1}\u{E000}")],
        },
        Rule {
            id: "dash_joint", group: G_LATEX, title: "Тире в совместных названиях «Бойля—Мариотта» → \"--~",
            hint: "записать тире в совместных названиях макросом babel: «Бойля—Мариотта» → «Бойля\"--~Мариотта».",
            class: Dash, presets: NO_PRESET,
            // A lower-case letter, a dash without spaces, a capital letter.
            // ChkTeX Rule 8: the dash of joint names as babel-russian writes it in LaTeX output.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(r"([а-яё])—([А-ЯЁ])", "${1}\u{E002}${2}")],
        },
        Rule {
            id: "ellipsis_macros", group: G_LATEX, title: "Многоточия «...», «?..», «!..» → \\ldotst, \\ldotsq, \\ldotse",
            hint: "записать многоточия макросами: «...» → «\\ldotst», «?..» → «\\ldotsq», «!..» → «\\ldotse».",
            class: Punct, presets: NO_PRESET,
            // ChkTeX Rule 11: an ellipsis is written as a macro in LaTeX output.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                // Spaces before the sign are dropped; the macros need definitions in the preamble.
                tpl(r"[ \t]*\?\.\.", "\u{E004}"),
                tpl(r"[ \t]*!\.\.", "\u{E005}"),
                tpl(r"[ \t]*\.\.\.", "\u{E003}"),
            ],
        },
        Rule {
            id: "ellipsis_unicode_macro", group: G_LATEX, title: "Юникодное многоточие «…» → \\ldotst{}", class: Punct,
            hint: "записать юникодное многоточие макросом: «так…» → «так\\ldotst{}».",
            presets: NO_PRESET,
            // ChkTeX Rule 11: the Unicode ellipsis is written as a macro in LaTeX output.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(r"[ \t]*…", "\u{E003}")],
        },
        Rule {
            id: "latex_hyphens", group: G_LATEX, title: "Дефис в составных словах → \"= (перенос частей слова)",
            hint: "записать дефис в составных словах макросом babel, разрешающим перенос частей: «северо-западный» → \
                «северо\"=западный».",
            class: Dash, presets: NO_PRESET,
            // Two Cyrillic words joined by a hyphen or any dash-like sign (a dash before a capital was taken by
            // `dash_joint` already); `latex_hyphen_replacement` decides. The step runs twice because the right word
            // is consumed: «северо-западно-восточный» needs a second pass for its second hyphen.
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![
                func(r"([а-яА-ЯёЁ]+)[-–‒−—]([а-яА-ЯёЁ]+)", latex_hyphen_replacement),
                func(r"([а-яА-ЯёЁ]+)[-–‒−—]([а-яА-ЯёЁ]+)", latex_hyphen_replacement),
            ],
        },
        // ── 6½. Unbreakable constructions for export, after everything that reads ranges and numerals ───────────────
        Rule {
            id: "nobr_ranges", group: G_NBSP, title: "Неразрывные диапазоны: «стр.~\\mbox{55--67}», «<nobr>55–67</nobr>»",
            hint: "сделать диапазоны неразрывными: LaTeX «стр.~\\mbox{55--67}», HTML «<nobr>55–67</nobr>»; время \
                целиком: «<nobr>11:30–13:00</nobr>».",
            class: Space, presets: FROM_SPACES,
            // ([^\u{E009}IVXLCDM\d:]|^)  the start, or a character that is neither a digit, a Roman numeral, a colon,
            //                            nor the opening marker itself (so that a wrapped range is not wrapped twice);
            // ((?:\d+(?::\d{2}){0,2}|[IVXLCDM]+)–(?:…))   two Arabic numbers, times («11:30», «9:30:15»), or Roman
            //                            numbers joined by an en dash. A time is taken whole, so «11:30–13:00» is one
            //                            unbreakable unit and not «11:<nobr>30–13</nobr>:00».
            // The range is wrapped into markers: LaTeX `\mbox{55--67}`, HTML `<nobr>55&ndash;67</nobr>`, nothing in
            // plain text. TeX may otherwise break a line after the `--` of a range.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![tpl(
                r"([^\u{E009}IVXLCDM\d:]|^)((?:\d+(?::\d{2}){0,2}|[IVXLCDM]+)–(?:\d+(?::\d{2}){0,2}|[IVXLCDM]+))",
                "${1}\u{E009}${2}\u{E00A}",
            )],
        },
        Rule {
            id: "nobr_ip", group: G_NBSP, title: "Неразрывные IP-адреса: «\\mbox{127.0.0.1}», «<nobr>127.0.0.1</nobr>»",
            hint: "запретить разрыв IP-адреса при переносе строки: LaTeX «\\mbox{127.0.0.1}», HTML \
                «<nobr>127.0.0.1</nobr>».",
            class: Space, presets: FROM_SPACES,
            // (^|[^\d.\u{E009}])          the start or a character that is no digit, dot, or opening marker (put back);
            // (\d{1,3}(?:\.\d{1,3}){3})   four groups of one to three digits joined by dots;
            // ($|[^\d.]|\.(?:[^\d]|$))    no further digit or group after it: a full stop after the address is fine.
            // `ip_fix` checks that every group is at most 255 and wraps the address into the range markers (LaTeX
            // `\mbox{…}`, HTML `<nobr>…</nobr>`, nothing in plain text). A date «24.08.2022» has only three groups.
            // The trailing guard may swallow the space before the next address, hence the second pass.
            scope: Scope::International,
            kind: Kind::Replace,
            steps: vec![func(IP_ADDRESS, ip_fix), func(IP_ADDRESS, ip_fix)],
        },
        Rule {
            id: "hard_hyphen_numerals", group: G_NBSP, title: "Жёсткий дефис в «3-й», «XX-го»: LaTeX «3\"~й», HTML «<nobr>3-й</nobr>»",
            hint: "запретить перенос в наращениях числительных: LaTeX «3\"~й», HTML «<nobr>3-й</nobr>».",
            class: Space, presets: FROM_SPACES,
            // (\d+|\b[IVXLCDM]+)   an Arabic number or a Roman one (from a word boundary: «XX», not the tail of «MAX»);
            // -([а-яё]{1,3})\b    a hyphen and a short ending, as `numeral_endings` leaves it («-й», «-го», «-х»);
            // longer words («10-летний») are compounds and keep an ordinary hyphen.
            // The hyphen becomes unbreakable (LaTeX `"~`), and the word is wrapped for HTML (`<nobr>3-й</nobr>`).
            scope: Scope::Russian,
            kind: Kind::Replace,
            steps: vec![tpl(r"(\d+|\b[IVXLCDM]+)-([а-яё]{1,3})\b", "\u{E00B}${1}\u{E00D}${2}\u{E00C}")],
        },
        // ── 7. Strict proofreading: places to check, flagged last so that they block no replacement ─────────────
        Rule {
            id: "obscenities", group: G_STRICT_FLAG, title: "Обсценная лексика", class: Word, presets: STRICT_ONLY,
            hint: "подсветить обсценную лексику.",
            // A whole word containing one of the roots. `\b` before «ебан»/«ебат» and around «ёб» keeps «хлеб», «небо»,
            // and «себя» out; the function drops «страхую», «застрахуй» and the like.
            scope: Scope::Russian,
            kind: Kind::Flag,
            steps: vec![func(r"(?i)\b\p{L}*(?:ху[йяюеё]|гов[её]?н|пизд|\b[её]ба[нт]|\b[её]б\b)\p{L}*", obscenity_filter)],
        },
        Rule {
            id: "religious_words", group: G_STRICT_FLAG, title: "«Бог», «Господь»: прописная или строчная?", class: Word,
            hint: "подсветить «Бог», «Господь» и подобные: проверить прописную или строчную букву.",
            presets: STRICT_ONLY,
            // Forms of «бог»/«богиня» and «Господь» (but «господа» may mean «gentlemen»), as whole words.
            scope: Scope::Russian,
            kind: Kind::Flag,
            steps: vec![flag(
                r"\b(?:[бБ]ог(?:а|у|ом|е|и|ов|ам|ами|ах|иня|ини|иню|иней)?|[Гг]оспод(?:[ьиау]|[ое]м|еви))\b",
            )],
        },
        Rule {
            id: "brand_names", group: G_STRICT_FLAG, title: "Названия соцсетей: «Инстаграм», «Фейсбук»", class: Word,
            hint: "подсветить названия соцсетей, записанные кириллицей: «Инстаграм», «Фейсбук».",
            presets: STRICT_ONLY,
            scope: Scope::Russian,
            kind: Kind::Flag,
            steps: vec![flag(r"(?i)\b(?:инстагр|ф[эе]йсб)\p{L}*")],
        },
        Rule {
            id: "spelling_ize_british", group: G_STRICT_FLAG, title: "«-ize» в британском тексте: «realize» → «realise»?",
            hint: "подсветить слова на «-ize» («realize», «organization») в британском тексте: возможно, американское \
                написание (оксфордская норма, впрочем, допускает «-ize»); «size», «seize», «prize» не подсвечиваются.",
            class: Word, presets: FROM_PROOF,
            // A word ending in «-ize» or one of its derivatives («-izes», «-ized», «-izing», «-izer», «-ization»,
            // «-izable») is shown as a place to check, not changed: Oxford spelling, used by many British publishers,
            // keeps «-ize», so the user decides. `ize_or_ise_flag` drops the words whose «-ize» is no suffix: «size»
            // and its compounds, «seize», «prize», «maize». Only for British English (see `BRITISH_RULES`).
            scope: Scope::English,
            kind: Kind::Flag,
            steps: vec![func(r"(?i)\b((\p{L}+)(iz)(?:e|es|ed|ing|er|ers|ation|ations|able))\b", ize_or_ise_flag)],
        },
        Rule {
            id: "spelling_ise_american", group: G_STRICT_FLAG, title: "«-ise» в американском тексте: «realise» → «realize»?",
            hint: "подсветить слова на «-ise» («realise», «organisation») в американском тексте: это британское \
                написание; «paradise», «exercise», «advise», «surprise» не подсвечиваются.",
            class: Word, presets: FROM_PROOF,
            // The same for «-ise» in American English, which writes «-ize». Far more words end in an «-ise» that is
            // no suffix («paradise», «advise», «exercise», «promise», «likewise»); `ize_or_ise_flag` drops them by
            // their endings and by a list. Only for American English (see `AMERICAN_RULES`).
            scope: Scope::English,
            kind: Kind::Flag,
            steps: vec![func(r"(?i)\b((\p{L}+)(is)(?:e|es|ed|ing|er|ers|ation|ations|able))\b", ize_or_ise_flag)],
        },
        Rule {
            id: "roman_numerals", group: G_STRICT_FLAG, title: "Римские цифры (не кириллица ли вместо латиницы?)",
            hint: "подсветить римские числа, чтобы проверить, не набраны ли они кириллицей: «ХХ век» (кириллические \
                Х).",
            class: Word, presets: STRICT_ONLY,
            scope: Scope::Cyrillic,
            kind: Kind::Flag,
            steps: vec![flag(r"\b[IVXLCDM]+\b")],
        },
        Rule {
            id: "abbreviations_flag", group: G_STRICT_FLAG, title: "Аббревиатуры: «СССР», «ГОСТа»", class: Word,
            hint: "подсветить аббревиатуры для проверки склонения и написания: «СССР», «ГОСТа».",
            presets: STRICT_ONLY,
            // Two or more Cyrillic capitals, possibly with a lower-case ending.
            scope: Scope::Russian,
            kind: Kind::Flag,
            steps: vec![flag(r"\b[А-ЯЁ]{2,}[а-яё]*\b")],
        },
        Rule {
            id: "capital_mid_sentence", group: G_STRICT_FLAG,
            hint: "подсветить все прописные буквы посреди предложения (их может быть очень много!): «пришёл Петя» — \
                «Петя».",
            title: "Проверить все заглавные буквы в середине предложений (их может быть очень много!)", class: Word,
            presets: PARANOIA_ONLY,
            // A character that does not end a sentence (not «.?!…:*», a space, or a dialogue dash), spaces, and a
            // capitalised word (group 1, the flagged part). This includes the odd «, Слово».
            scope: Scope::Russian,
            kind: Kind::Flag,
            steps: vec![flag(r"[^.?!…:*\s\u{E001}][ \t\u{A0}\u{202F}]+([А-ЯЁA-Z]\p{L}*)")],
        },
        Rule {
            id: "triple_letters", group: G_STRICT_FLAG, title: "Три одинаковые буквы подряд", class: Word,
            hint: "подсветить три одинаковые буквы подряд: «длиннный» → опечатка.",
            presets: STRICT_ONLY,
            // The `regex` crate has no back-references, so «(.)\1\1» is spelt out for every Cyrillic letter.
            scope: Scope::International,
            kind: Kind::Flag,
            steps: vec![flag(&triple_letters_pattern())],
        },
        Rule {
            id: "repeated_marks", group: G_STRICT_FLAG, title: "Повторные «??», «!!» (кроме «?!» и «!!!»)", class: Punct,
            hint: "подсветить повторённые «??» и «!!», кроме «?!» и «!!!».",
            presets: STRICT_ONLY,
            scope: Scope::International,
            kind: Kind::Flag,
            steps: vec![func(r"[?!]{2,}", repeated_marks_filter)],
        },
        Rule {
            id: "missing_space_flag", group: G_STRICT_FLAG, title: "Нет пробела после «,;:!?» перед латиницей", class: Space,
            hint: "подсветить знаки «,;:!?» без пробела перед латиницей: «слово,word».",
            presets: STRICT_ONLY,
            // Cyrillic cases are fixed by `space_after_punct`; Latin ones may be URLs, so they are only shown.
            scope: Scope::International,
            kind: Kind::Flag,
            steps: vec![flag(r"[,;:!?]\p{L}")],
        },
        Rule {
            id: "quote_nesting", group: G_STRICT_FLAG, title: "Кавычки не того уровня или без пары: „такое «чудачество»“",
            hint: "подсветить кавычки не того уровня или без пары: «„такое «чудачество»“».",
            class: Punct, presets: STRICT_ONLY,
            // Every quotation mark, the TeX opening quotes from LaTeX input (U+E008) included, plus blank lines, at
            // which the nesting is reset; see `quote_nesting_checker`.
            // ChkTeX Rules 9, 10, 15, 17, 34: quotation marks without a partner or of the wrong level.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Flag,
            steps: vec![stateful(r"\n[ \t]*\n|[«»„“”\u{E008}]", quote_nesting_checker)],
        },
        Rule {
            id: "unpaired_brackets", group: G_STRICT_FLAG, title: "Непарная скобка", class: Punct, presets: STRICT_ONLY,
            hint: "подсветить скобку без пары: «(текст» или «текст]».",
            // ChkTeX Rules 9, 10, 15, 17: round, square, and curly brackets are paired over the whole text with a stack
            // (see `unmatched_brackets`); a closing bracket of the wrong kind, a closing one with no opening one, and
            // an opening one never closed are flagged. Protected text (formulae, commands with keys) is not looked at.
            scope: Scope::International,
            kind: Kind::Flag,
            steps: vec![contextual(r"[()\[\]{}]", unpaired_bracket_checker)],
        },
        Rule {
            id: "odd_dashes", group: G_STRICT_FLAG, title: "Короткое тире вне диапазонов, минус не перед числом, «‒»",
            hint: "подсветить короткое тире вне диапазонов, минус не перед числом и цифровое тире «‒».",
            class: Dash, presets: STRICT_ONLY,
            // The leading alternatives match the correct uses without group 1, so only the remaining signs are flagged.
            // ChkTeX Rule 8: dashes out of their usual places are flagged.
            scope: Scope::Cyrillic,
            kind: Kind::Flag,
            steps: vec![
                flag(r"\d[ \t\u{A0}]*–[ \t\u{A0}]*\d|[IVXLCDM]–[IVXLCDM]|(–)"),
                flag(r"−[ \t\u{A0}]*\d|(−)"),
                flag(r"(‒)"),
            ],
        },
        Rule {
            id: "hanging_at_line_end", group: G_STRICT_FLAG, title: "Висящие в конце строки «-», «–», «(», «« »",
            hint: "подсветить «-», «–», «(», «« » в конце строки: они повиснут без продолжения.",
            class: Punct, presets: STRICT_ONLY,
            // A hyphen-like sign, an opening bracket, or an opening quote at the end of a line: a broken line?
            scope: Scope::International,
            kind: Kind::Flag,
            steps: vec![flag(r"(?m)([«„(]|[-−–‒])[ \t]*$")],
        },
        Rule {
            id: "lone_numbering", group: G_STRICT_FLAG, title: "Нумерация «1)» посреди строки", class: Other,
            hint: "подсветить нумерацию «1)» посреди строки: возможно, это потерянный перевод строки.",
            presets: STRICT_ONLY,
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Flag,
            steps: vec![flag(r"[ \t\u{A0}](\d{1,2}\))")],
        },
        Rule {
            id: "line_start_lowercase", group: G_STRICT_FLAG, title: "Строчная буква или знак в начале строки", class: Word,
            hint: "подсветить строчную букву или знак в начале строки: «…и↵пошёл домой» — возможно, \
                строка разорвана.",
            presets: STRICT_ONLY,
            // Typical of a text broken into lines by hand.
            scope: Scope::Cyrillic,
            kind: Kind::Flag,
            steps: vec![flag(r"(?m)^([а-яёєіїґ.,?!;:])")],
        },
        Rule {
            id: "double_asterisk", group: G_STRICT_FLAG, title: "Две звёздочки подряд «**»", class: Other,
            hint: "подсветить «**»: возможно, остаток разметки Markdown.",
            presets: STRICT_ONLY,
            scope: Scope::International,
            kind: Kind::Flag,
            steps: vec![flag(r"\*[ \t]*\*")],
        },
        Rule {
            id: "slash", group: G_STRICT_FLAG, title: "Косая черта: нужны ли пробелы вокруг «/»?", class: Punct,
            hint: "подсветить косую черту: проверить, нужны ли пробелы вокруг «/».",
            presets: STRICT_ONLY,
            scope: Scope::International,
            kind: Kind::Flag,
            steps: vec![flag(r"[\p{L}\d]*/[\p{L}\d]*")],
        },
        Rule {
            id: "spaced_numbers", group: G_STRICT_FLAG, title: "Числа через пробел: «5 7-метровых шпал» — лучше словами",
            hint: "подсветить числа подряд через пробел: «5 7-метровых шпал» — лучше написать словами.",
            class: Other, presets: FROM_PROOF,
            // A number, ordinary spaces, and a second number that cannot be a group of thousands: one or two digits,
            // three digits glued to a hyphenated word («5 100-метровых»), or four and more digits. Group 1 is flagged;
            // the guard before it keeps out the tails of longer numbers. Numbers tied by `thousands_separator` or
            // `phone_numbers` have no-break spaces and are not matched.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Flag,
            steps: vec![flag(r"(?:^|[^\d\p{L}.,+\-])(\d+[ \t]+(?:\d{1,2}\b|\d{3}-\p{L}+|\d{4,}))")],
        },
        Rule {
            id: "double_hyphen", group: G_STRICT_FLAG, title: "Неразобранные «--»: тире, дефис или рамка?", class: Dash,
            hint: "подсветить неразобранные «--»: решить, тире это, дефис или рамка.",
            presets: FROM_PROOF,
            // Two or more hyphens that survived `hyphen_to_dash` (which handles them between spaces): «слово--слово»
            // may be a dash or a typo, «-----» a frame. Only shown, never changed.
            // ChkTeX Rule 8: double hyphens that no rule could resolve are flagged.
            scope: Scope::International,
            kind: Kind::Flag,
            steps: vec![flag(r"-{2,}")],
        },
        Rule {
            id: "nbsp_chains", group: G_STRICT_FLAG, title: "Цепочки из 4 и более слов через неразрывные пробелы",
            hint: "подсветить цепочки из четырёх и более слов через неразрывные пробелы: \
                «и~не~в~том~дело» — переноситься она не сможет.",
            class: Space, presets: STRICT_ONLY,
            // [\p{L}\d.\-]+                 a word with its dots and hyphens («т.\u{202F}е.», «из-за»);
            // (?:\u{A0}[\p{L}\d.\-]+){3,}   three or more times a no-break space and another word.
            // Such a chain cannot be broken at the end of a line and may leave a gaping line in a narrow column.
            scope: Scope::International,
            kind: Kind::Flag,
            steps: vec![flag(r"[\p{L}\d.\-]+(?:\u{A0}[\p{L}\d.\-]+){3,}")],
        },
        Rule {
            id: "repeated_particles", group: G_STRICT_FLAG, title: "Две однотипные частицы в предложении: «Я б испекла бы»",
            hint: "подсветить две однотипные частицы в предложении: «Я б испекла бы пирог».",
            class: Word, presets: STRICT_ONLY,
            // [.!?…]|\n                 the end of a sentence or a line, which resets the particles seen;
            // \bто[ \t\u{A0}]+ли\b       «то ли … то ли», a conjunction rather than two particles, skipped whole;
            // -?\b(бы|б|же|ж|ли|ль)\b-?   a particle (group 1, the flagged part); a hyphen glued to it («что-ж») means
            //                            it is part of a word. `repeated_particles_checker` flags the second «бы»/«б»,
            //                            «же»/«ж», or «ли»/«ль» of a sentence.
            scope: Scope::Russian,
            kind: Kind::Flag,
            steps: vec![stateful(r"(?i)[.!?…]|\n|\bто[ \t\u{A0}]+ли\b|-?\b(бы|б|же|ж|ли|ль)\b-?", repeated_particles_checker)],
        },
        Rule {
            id: "dash_before_particle", group: G_STRICT_FLAG, title: "Тире перед «то», «либо», «нибудь»: «как — то» — не частица ли?",
            hint: "подсветить тире перед «то», «либо», «нибудь»: в «как — то», возможно, частица с дефисом.",
            class: Dash, presets: FROM_PROOF,
            // A pronoun of `PRONOUNS_TO_LIBO`, a dash (with or without spaces, or the LaTeX dash marker U+E000), and
            // «то», «либо», «нибудь» as a whole word: what is left of «как - то» after the hyphen rules, typed with a
            // real dash or declined in the menu. The whole group 1 is flagged. After an ordinary noun the dash is
            // usually right («ощущение — то ощущение») and is not flagged.
            scope: Scope::Russian,
            kind: Kind::Flag,
            steps: vec![flag(&format!(r"(?i)\b((?:{PRONOUNS_TO_LIBO})(?:[ \t\u{{A0}}]*[—–][ \t]*|\u{{E000}})(?:то|либо|нибудь))\b"))],
        },
        Rule {
            id: "time_or_date", group: G_STRICT_FLAG, title: "Время или дата? «23.01»", class: Other, presets: STRICT_ONLY,
            hint: "подсветить «23.01»: непонятно, время это или дата.",
            // (?:^|[^\d.,:])                 not the tail of a longer number («1.2.10», «12.12.2020»);
            // ((?:0?[1-9]|1\d|2[0-3])\.(?:0[1-9]|1[0-2]))   group 1: 1–23 (an hour and a day alike), a dot, and 01–12
            //                                (a month, and minutes as well): only such numbers read both ways;
            // (?:$|[^\d.,:]|[.,:](?:$|\D))   then no more digits, though a comma or a full stop may end the sentence.
            // «3.14» (no month 14) and «1.5» (one digit) are not flagged.
            scope: Scope::Pages(&["ru", "uk"]),
            kind: Kind::Flag,
            steps: vec![flag(r"(?m)(?:^|[^\d.,:])((?:0?[1-9]|1\d|2[0-3])\.(?:0[1-9]|1[0-2]))(?:$|[^\d.,:]|[.,:](?:$|\D))")],
        },
        Rule {
            id: "repeated_words", group: G_STRICT_FLAG, title: "Повторённое слово: «не не», «в в», «Он он»", class: Word,
            hint: "подсветить повторённое слово: «не не», «в в», «Он он».",
            presets: FROM_PROOF,
            // [\p{L}\p{M}]+          a word, combining stress marks included («до́ма»);
            // (?:-[\p{L}\p{M}]+)*     with its hyphenated parts, so that «кто-то» is one word and «что что-то» no
            //                         repetition.
            // The `regex` crate has no back-references (`\b(\w+)\s+\1\b`), so every word is matched and
            // `repeated_word_checker` compares it with the previous one. Only flagged, never removed: «так так» or
            // «тук тук» may be meant.
            scope: Scope::International,
            kind: Kind::Flag,
            steps: vec![contextual(r"[\p{L}\p{M}]+(?:-[\p{L}\p{M}]+)*", repeated_word_checker)],
        },
        Rule {
            id: "mixed_scripts", group: G_STRICT_FLAG, title: "Латинская буква среди кириллических: «киpиллица»",
            hint: "подсветить латинскую букву среди кириллических: «киpиллица» (латинская «p»).",
            class: Word, presets: FROM_PROOF,
            // A whole word in which a Cyrillic letter touches a Latin one, in either order; `(?i)` covers capitals.
            // A hyphen ends a word, so «PDF-файл» is not flagged.
            scope: Scope::Cyrillic,
            kind: Kind::Flag,
            steps: vec![flag(r"(?i)\p{L}*(?:[а-яёєіїґ][a-z]|[a-z][а-яёєіїґ])\p{L}*")],
        },
        Rule {
            id: "ruble_sign_latex", group: G_LATEX, title: "Знак «₽» в выводе LaTeX: нужен шрифт или пакет", class: Other,
            hint: "подсветить «₽» в выводе LaTeX: для него нужен шрифт или пакет.",
            presets: NO_PRESET,
            // Switched on automatically for LaTeX output: every «₽» already in the text is shown for checking.
            scope: Scope::Russian,
            kind: Kind::Flag,
            steps: vec![flag(r"₽")],
        },
        Rule {
            id: "unusual_chars", group: G_STRICT_FLAG, title: "Нестандартные символы (не кириллица, латиница, знаки)",
            hint: "подсветить нестандартные символы — не кириллицу, не латиницу и не обычные знаки.",
            class: Other, presets: STRICT_ONLY,
            // Everything outside the expected repertoire: Latin and Cyrillic letters (plus «à», «é»), digits, spaces,
            // ASCII punctuation, the typographic signs this program produces, the soft hyphen, the no-break hyphen,
            // and the Private Use Area of the semantic markers.
            scope: Scope::Russian,
            kind: Kind::Flag,
            steps: vec![flag(
                r#"[^A-Za-zàéÀÉА-ЯЁа-яё0-9\s!?.,:;()\[\]{}"'’\-/+=*&%$#@_<>|~^«»„“—–…№§©®™°±×−₽²³\u{AD}\u{2011}\u{E000}-\u{F8FF}]+"#,
            )],
        },
        // ── English sentences, last: they read the spaces after all other rules have set them ─────────────────────
        Rule {
            id: "sentence_spacing", group: G_SPACES, title: "Два пробела между предложениями",
            hint: "поставить между английскими предложениями двойной пробел: «Done. Next» → «Done.␣␣Next».",
            class: Space, presets: FROM_SPACES,
            // ChkTeX Rule 13 outside TeX: English typing puts a wider space between sentences than between words,
            // and the house style of SchiK writes it as two spaces (`formats::SENTENCE_SPACE`: two spaces in plain
            // text, Markdown, and LaTeX, «&nbsp; » in HTML). TeX reads the two spaces as one and widens it itself;
            // they are kept for ease of editing the source, while `latex_sentence_capital` and
            // `latex_interword_space` correct TeX's guesses.
            //   `\b([\p{L}\d][\p{L}\d'’\-]*)`  the last word of the sentence (group 1);
            //   `([.!?]+)`                     its final marks (group 2);
            //   `([”’"»)\]]*)`                 closing quotation marks and brackets (group 3);
            //   `[ \t]+`                       the spaces, any number, to be replaced.
            // The resolver decides whether a sentence ends there (`ends_sentence`: not after an abbreviation from
            // `ENGLISH_ABBREVIATIONS`, an initial, or an ellipsis) and whether the next one begins (`starts_sentence`,
            // which looks at the following text without consuming it).
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![contextual(r#"\b([\p{L}\d][\p{L}\d'’\-]*)([.!?]+)([”’"»)\]]*)[ \t]+"#, sentence_space_resolver)],
        },
        Rule {
            id: "latex_sentence_capital", group: G_LATEX, title: "Конец предложения после прописной в выводе LaTeX: «NASA.» → «NASA\\@.»",
            hint: "поставить «\\@» перед точкой, которая кончает предложение после прописной буквы: «by NASA. The» → \
                «by NASA\\@. The».",
            class: Space, presets: NO_PRESET,
            // ChkTeX Rule 13 in LaTeX: TeX takes a full stop after a capital for an abbreviation («J. Smith») and
            // follows it with an ordinary space; at the end of a sentence `\@` before the stop restores the wider
            // space (`formats::SENTENCE_END_AFTER_CAPITAL`). Switched on automatically for LaTeX output. The groups
            // are those of `sentence_spacing`, except that the word ends in a capital (group 1, two characters at
            // least, so that an initial is left alone) and the spaces are kept (group 4). Running after
            // `sentence_spacing`, the rule finds those spaces already replaced by its marker `formats::SENTENCE_SPACE`
            // (U+E00E), which group 4 accepts as well.
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![contextual(r#"\b([\p{L}\d]*\p{Lu})([.!?]+)([”’"»)\]]*)([ \t\x{E00E}]+)"#, sentence_capital_resolver)],
        },
        Rule {
            id: "latex_interword_space", group: G_LATEX, title: "Пробел после сокращения в выводе LaTeX: «e.g. the» → «e.g.\\ the»",
            hint: "в выводе LaTeX защитить обычный пробел после сокращения внутри предложения: «e.g. the» → «e.g.\\ the», \
                «Mr. Smith» → «Mr.~Smith».",
            class: Space, presets: NO_PRESET,
            // ChkTeX Rule 12: TeX widens the space after a full stop that follows a lower-case letter, as between
            // sentences; after an abbreviation inside a sentence the space must stay ordinary. Switched on
            // automatically for LaTeX output: plain text and HTML know no such widening.
            scope: Scope::English,
            kind: Kind::Replace,
            steps: vec![
                // A title before a name, «Mr. Smith»: a tie, which also keeps the two on one line (LaTeX `Mr.~Smith`).
                tpl(r"\b(Mr|Mrs|Ms|Mx|Dr|Prof|St|Rev|Hon|Gen|Capt|Lt|Col|Sgt|Mt|Ft)\.[ \t]+(\p{Lu})", "${1}.\u{A0}${2}"),
                // A reference before its number, «Fig. 3», «pp. 5–7»: a tie as well (LaTeX `Fig.~3`).
                tpl(r"\b([Ff]igs?|[Ee]qs?|[Nn]os?|[Vv]ols?|[Cc]hs?|[Ss]ecs?|pp?)\.[ \t]+(\d)", "${1}.\u{A0}${2}"),
                // Any abbreviation of `ENGLISH_ABBREVIATIONS` or a dotted one («e.g.», «i.e.», «a.m.») before a
                // lower-case word, a digit, or a bracket: a control space (`formats::INTERWORD_SPACE`, LaTeX `\ `).
                tpl(
                    concat!(
                        r"\b((?:[Ee]\.g|[Ii]\.e|[Aa]\.m|[Pp]\.m|Mr|Mrs|Ms|Mx|Dr|Prof|St|Rev|Hon|Gen|Capt|Lt|Col|Sgt|Jr|Sr|Mt|Ft",
                        r"|vs|cf|viz|al|etc|approx|ca|resp|incl|esp|[Ii]nc|[Ll]td|[Cc]o|[Cc]orp|[Bb]ros|[Dd]ept))",
                        r"\.[ \t]+([\p{Ll}\d(])",
                    ),
                    "${1}.\u{E010}${2}",
                ),
            ],
        },
    ]
}

/// The protection regex for LaTeX input. Only group 1 is protected; the leading alternative `\\%` matches an escaped
/// percent sign first, so that it is neither taken for a comment nor protected (the percent rule still has to put a
/// thin space before it). Inside group 1, in this order:
///   `\$\$[\s\S]*?\$\$`              a display formula `$$…$$` (lazy, may span lines);
///   `\\\[[\s\S]*?\\\]`, `\\\(…\\\)` display `\[…\]` and inline `\(…\)` formulae;
///   `\\begin\{(?:ENVS)\*?\}[\s\S]*?\\end\{(?:ENVS)\*?\}`   mathematical and verbatim environments;
///   `\\[$\\]`                       an escaped dollar or a line break `\\`, so that `\$` opens no formula;
///   `\$[^$\n]+\$`                   an inline formula `$…$` within one line;
///   `\\(?:KEYS)\*?(?:\[[^\]]*\])*\{[^}]*\}`   commands whose argument is a key or a path (`\cite{a-b}`);
///   `\\[a-zA-Z@]+\*?`               any other command name (its text arguments are still typographed);
///   `%[^\n]*`                       a comment up to the end of the line.
fn protect_latex_pattern() -> String {
    const KEYS: &str = "cite[a-zA-Z]*|nocite|ref|eqref|pageref|autoref|cref|Cref|label|url|href|includegraphics|input|include|usepackage|documentclass|bibliography|bibliographystyle|begin|end";
    // \\%                 an escaped percent, outside group 1: left to `percent_thin_space`, and no comment;
    // verbatim text       an environment such as `verbatim` with its content, or `\verb|…|` (`latex_verbatim_pattern`),
    //                     listed before the commands, so that `\begin{verbatim}` is not taken for a mere `\begin{…}`;
    // \\[$\\]             an escaped dollar or a line break `\\`;
    // \\(?:KEYS)\*?(?:\[[^\]]*\])*\{[^}]*\}   a command whose argument is a key or a path, with the argument;
    // \\[a-zA-Z@]+\*?     any other command name.
    // A comment, outside group 1, is stepped over: it is protected strictly by `protect_latex_comments`, and formulae
    // by `protect_latex_math`, both of which run earlier.
    format!(r"\\%|{LATEX_COMMENT}|({}|\\[$\\]|\\(?:{KEYS})\*?(?:\[[^\]]*\])*\{{[^}}]*\}}|\\[a-zA-Z@]+\*?)", latex_verbatim_pattern())
}

/// The phone numbers of Russia (+7, 8), Ukraine (+380, +38 0…, 0…), and Belarus (+375, 8 0…). Between the groups a
/// separator `SEP` may stand: a hyphen or any dash with optional spaces, or spaces, or nothing. Alternatives:
///   `(?:\+3(?:80|75)|\+7|\b8)SEP(?:\(\d{2,3}\)|\d{2,3})SEP\d{3}SEP\d{2}SEP\d{2}\b`   a code, a two- or three-digit
///       operator or area code (in brackets or not), and seven digits as 3-2-2: «+7 495 123-45-67»,
///       «+380 (44) 123 45 67», «+375 29 123-45-67», «8 029 123-45-67»;
///   `(?:\+7|\b8)SEP(?:\(\d{4}\)|\d{4})SEP\d{2}SEP\d{2}SEP\d{2}\b`   a four-digit area code and six digits as 2-2-2:
///       «8 (8452) 12-34-56»;
///   `\+38SEP(?:\(0\d{2}\)|0\d{2})SEP…`   the Ukrainian «+38 (044) 123-45-67»;
///   `(?:\(0\d{2}\)|\b0\d{2})SEP…`        the Ukrainian national «(044) 123-45-67», «050 123 45 67».
fn phone_pattern() -> String {
    const SEP: &str = r"(?:[ \t\u{A0}]*[-–‒−—][ \t\u{A0}]*|[ \t\u{A0}]+)?";
    let seven = format!(r"{SEP}\d{{3}}{SEP}\d{{2}}{SEP}\d{{2}}\b");
    format!(
        r"(?:\+3(?:80|75)|\+7|\b8){SEP}(?:\(\d{{2,3}}\)|\d{{2,3}}){seven}|(?:\+7|\b8){SEP}(?:\(\d{{4}}\)|\d{{4}}){SEP}\d{{2}}{SEP}\d{{2}}{SEP}\d{{2}}\b|\+38{SEP}(?:\(0\d{{2}}\)|0\d{{2}}){seven}|(?:\(0\d{{2}}\)|\b0\d{{2}}){seven}"
    )
}

/// A hyphen or any dash inside a phone number, with the spaces around it.
static PHONE_DASH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t\u{A0}]*[-–‒−—][ \t\u{A0}]*").expect("valid regex"));
/// Spaces inside a phone number.
static PHONE_SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t\u{A0}]+").expect("valid regex"));
/// A digit glued to an opening bracket (group 1), or a closing bracket glued to a digit (group 2).
static PHONE_BRACKET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d)\(|\)(\d)").expect("valid regex"));

/// Normalise the separators of a phone number: dashes become hyphens without spaces, spaces become no-break, and
/// the brackets around the area code are set off by no-break spaces.
fn phone_normalised(phone: &str) -> String {
    let phone = PHONE_DASH.replace_all(phone, "-");
    let phone = PHONE_SPACE.replace_all(&phone, "\u{A0}");
    PHONE_BRACKET
        .replace_all(&phone, |caps: &Captures<'_>| match caps.get(1) {
            Some(digit) => format!("{}\u{A0}(", digit.as_str()),
            None => format!(")\u{A0}{}", &caps[2]),
        })
        .into_owned()
}

/// A phone number with its country code or national prefix (see `phone_numbers`).
fn phone_fix(caps: &Captures<'_>) -> String {
    phone_normalised(&caps[0])
}

/// A local phone number after its guard character (see `phone_numbers`).
fn local_phone_fix(caps: &Captures<'_>) -> String {
    format!("{}{}", &caps[1], phone_normalised(&caps[2]))
}

/// A month name in any case form, for `month_range`: «январь», «января», «январю», «январе», «январём»; «март»,
/// «марта», «марту», «марте», «мартом»; «май», «мая», «маю», «мае», «маем», and so on. Used inside `\b…\b`, so an
/// alternative that leaves letters behind («мае» before «маем») is abandoned for a longer one.
const MONTHS: &str = concat!(
    "январ(?:ь|я|ю|е|ём)|феврал(?:ь|я|ю|е|ём)|март(?:а|у|е|ом)?|апрел(?:ь|я|ю|е|ем)|ма(?:й|я|ю|е|ем)|",
    "июн(?:ь|я|ю|е|ем)|июл(?:ь|я|ю|е|ем)|август(?:а|у|е|ом)?|сентябр(?:ь|я|ю|е|ём)|октябр(?:ь|я|ю|е|ём)|",
    "ноябр(?:ь|я|ю|е|ём)|декабр(?:ь|я|ю|е|ём)",
);

/// An IPv4 address with its guards, for `nobr_ip` (see the rule for the parts).
const IP_ADDRESS: &str = r"(^|[^\d.\u{E009}])(\d{1,3}(?:\.\d{1,3}){3})($|[^\d.]|\.(?:[^\d]|$))";

/// «Гост р 52289–2004» → «ГОСТ Р 52289‑2004» (see `gost`): upper case, no-break spaces between the parts, and a
/// non-breaking hyphen (U+2011) before the year, which the range rules do not take for a dash.
fn gost_fix(caps: &Captures<'_>) -> String {
    let mut out = String::from("ГОСТ\u{A0}");
    if caps.get(1).is_some() {
        out.push_str("Р\u{A0}");
    }
    if let Some(prefix) = caps.get(2) {
        out.push_str(prefix.as_str().trim_end_matches([' ', '\t', '\u{A0}']));
        out.push('\u{A0}');
    }
    out.push_str(&caps[3]);
    if let Some(year) = caps.get(4) {
        out.push('\u{2011}');
        out.push_str(year.as_str());
    }
    out
}

/// The dashes of an arithmetic expression become minus signs, but only next to an equals sign (see
/// `minus_in_formula`); without one the expression is returned as it was, to be judged by the range rules.
fn minus_fix(caps: &Captures<'_>) -> String {
    let (before, after) = (caps.get(1), caps.get(3));
    if before.is_none() && after.is_none() {
        return caps[0].to_owned();
    }
    let minus = |c: char| if matches!(c, '-' | '–' | '—' | '‒') { '−' } else { c };
    let expression: String = caps[2].chars().map(minus).collect();
    format!("{}{expression}{}", before.map_or("", |m| m.as_str()), after.map_or("", |m| m.as_str()))
}

/// «IX в до н.э» → «IX в. до н. э.» (see `era_abbreviation`). The year or century is tied to its «г.» or «в.» and the
/// latter to «н. э.» by no-break spaces; with «до» a plain space precedes it, so that no chain of four tied words
/// forms, and «до» is tied to «н. э.». The two letters of «н. э.» are joined by a narrow no-break space.
fn era_fix(caps: &Captures<'_>) -> String {
    let mut out = caps[1].to_owned();
    let before_era = caps.get(3).is_some();
    if let Some(unit) = caps.get(2) {
        out.push('\u{A0}');
        out.push_str(unit.as_str());
        out.push('.');
    }
    out.push_str(if before_era { " до\u{A0}" } else { "\u{A0}" });
    out.push_str("н.\u{202F}э.");
    out
}

/// Volts, amperes, and watts glued to a number (see `glued_units`): «12,1в» → «12,1 В», «45вт» → «45 Вт». A single
/// letter after a whole number is taken for a unit only for the usual voltages (12, 24, 36, 48, or 100 and more):
/// «5В» and «10А» may be school classes, «15в» a house, and a whole number with «в.» a century. Amperes need a
/// fraction («2,4А»), since «12А» is as likely a flat. After an address word (group 1) nothing changes.
fn volts_fix(caps: &Captures<'_>) -> String {
    let (number, written, after) = (&caps[2], &caps[3], &caps[4]);
    let unit = match written {
        "в" | "В" => "В",
        "А" | "A" => "А",
        "квт" | "КВт" | "КВТ" => "кВт",
        _ => "Вт",
    };
    let fraction = number.contains([',', '.']);
    let usual_voltage = number.parse::<u32>().is_ok_and(|n| matches!(n, 12 | 24 | 36 | 48) || n >= 100);
    let letter_ok = match unit {
        "В" => fraction || (usual_voltage && !(written == "в" && after == ".")),
        "А" => fraction,
        _ => true,
    };
    if caps.get(1).is_some() || !letter_ok {
        return caps[0].to_owned();
    }
    format!("{number}\u{A0}{unit}{after}")
}

/// An IP address wrapped into the range markers (see `nobr_ip`), if every group is at most 255.
fn ip_fix(caps: &Captures<'_>) -> String {
    let address = &caps[2];
    if !address.split('.').all(|group| group.parse::<u16>().is_ok_and(|n| n <= 255)) {
        return caps[0].to_owned();
    }
    format!("{}\u{E009}{address}\u{E00A}{}", &caps[1], &caps[3])
}

/// «3x4» → «3 × 4» with narrow no-break spaces (see `multiplication`). A hexadecimal «0x10» (zero, a glued Latin
/// «x») is left as it is.
fn multiplication(caps: &Captures<'_>) -> String {
    let (left, sign, right) = (&caps[2], &caps[4], &caps[6]);
    if left == "0" && matches!(sign, "x" | "X") && caps[3].is_empty() && caps[5].is_empty() {
        return caps[0].to_owned();
    }
    format!("{}{left}\u{202F}×\u{202F}{right}{}", &caps[1], &caps[7])
}

/// The groups of a number joined by narrow no-break spaces (see `thousands_separator`).
fn thousands_replacement(caps: &Captures<'_>) -> String {
    let groups: String = caps[3].chars().map(|c| if c.is_ascii_digit() { c } else { '\u{202F}' }).collect();
    format!("{}{}{groups}{}", &caps[1], &caps[2], &caps[4])
}

/// The strongest space of a run: no-break, then narrow no-break, then thin (see `merge_mixed_spaces`).
fn strongest_space(caps: &Captures<'_>) -> String {
    let run = &caps[0];
    ['\u{A0}', '\u{202F}', '\u{2009}'].into_iter().find(|c| run.contains(*c)).unwrap_or(' ').to_string()
}

/// `(?:ааа|ббб|…)` for every Cyrillic letter in both cases and every Latin lower-case one, widened to the whole word.
fn triple_letters_pattern() -> String {
    // Ukrainian letters too, and Latin lower-case ones only: «III», «XXX», and «AAA» are written on purpose.
    const LETTERS: &str = "абвгдеёжзийклмнопрстуфхцчшщъыьэюяАБВГДЕЁЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯєіїґЄІЇҐ\
        abcdefghijklmnopqrstuvwxyz";
    let alternatives: Vec<String> = LETTERS.chars().map(|c| c.to_string().repeat(3)).collect();
    format!(r"\p{{L}}*(?:{})\p{{L}}*", alternatives.join("|"))
}

/// «е» + diaeresis → «ё», «и» + breve → «й», keeping the case (see the `compose_yo` rule).
fn compose_letter(caps: &Captures<'_>) -> String {
    match caps[0].chars().next() {
        Some('е') => "ё",
        Some('Е') => "Ё",
        Some('и') => "й",
        _ => "Й",
    }
    .to_owned()
}

/// Move the full stop after the closing quotes unless it ends an abbreviation (see `period_before_quote`).
fn period_quote_replacement(caps: &Captures<'_>) -> String {
    // Abbreviations whose own dot must stay inside the quotes: «и др.», «отл.» (a school mark), «англ.», «букв.».
    const ABBREVIATIONS: &[&str] = &[
        "др", "пр", "гг", "вв", "см", "ср", "им", "св", "руб", "коп", "тыс", "стр", "рис", "табл", "илл", "гл", "отл",
        "хор", "удовл", "неуд", "англ", "нем", "франц", "фр", "лат", "греч", "букв", "ед", "мн", "обл", "ул", "пер",
    ];
    let word = &caps[1];
    let lower = word.to_lowercase();
    let single_letter = word.chars().count() == 1 && word.chars().all(char::is_alphabetic);
    if single_letter || ABBREVIATIONS.contains(&lower.as_str()) {
        caps[0].to_owned()
    } else {
        format!("{word}{}.", &caps[2])
    }
}

/// Map look-alike letters to digits: «О», «O» → «0», «З» → «3» (see `letters_for_digits`).
fn letters_to_digits(caps: &Captures<'_>) -> String {
    caps[0].chars().map(|c| match c {
        'О' | 'O' => '0',
        'З' => '3',
        other => other,
    }).collect()
}

/// Veto words of the `страховать` family, which contain «ху» + vowel innocently.
fn obscenity_filter(caps: &Captures<'_>) -> String {
    if caps[0].to_lowercase().contains("страху") { String::new() } else { caps[0].to_owned() }
}

/// The homograph dictionary: a lower-case word and the variants it may be read as, each with a stress mark or «ё».
static HOMOGRAPHS: LazyLock<HashMap<String, Vec<String>>> =
    LazyLock::new(|| parse_homographs(include_str!("../data/homographs-ru.txt")));

/// Read `homographs-ru.txt`: tab-separated lines «word, variant, variant…», comments after «#». Entries differing only
/// in case («Августа», «августа») are merged. A word with fewer than two known variants is offered a stress on each of
/// its vowels; a word that still has fewer than two (a single vowel) is dropped. Phrases are not checked yet.
fn parse_homographs(text: &str) -> HashMap<String, Vec<String>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for line in text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let mut fields = line.split('\t');
        let Some(word) = fields.next().filter(|w| !w.contains(' ')) else { continue };
        let variants = map.entry(word.to_lowercase()).or_default();
        for variant in fields.map(str::to_lowercase) {
            if !variants.contains(&variant) {
                variants.push(variant);
            }
        }
    }
    for (word, variants) in &mut map {
        if variants.len() < 2 {
            for variant in vowel_stresses(word) {
                if !variants.contains(&variant) {
                    variants.push(variant);
                }
            }
        }
    }
    map.retain(|_, variants| variants.len() >= 2);
    map
}

/// The word with a stress mark after each of its vowels in turn: «замок» → «за́мок», «замо́к».
fn vowel_stresses(word: &str) -> Vec<String> {
    word.char_indices()
        .filter(|(_, c)| "аеиоуыэюя".contains(*c))
        .map(|(i, c)| format!("{}\u{301}{}", &word[..i + c.len_utf8()], &word[i + c.len_utf8()..]))
        .collect()
}

/// A dictionary variant written with the capitals of the word in the text: «Замок» + «замо́к» → «Замо́к».
fn with_case_of(model: &str, variant: &str) -> String {
    let mut letters = model.chars();
    let mut out = String::with_capacity(variant.len());
    for c in variant.chars() {
        if c == '\u{301}' {
            out.push(c);
        } else if letters.next().is_some_and(char::is_uppercase) {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The stressed variants of a homograph, joined by `VARIANT_SEPARATOR`, or the word itself when it is no homograph or
/// is already settled (a stress mark or «ё» in it).
fn homograph_stresses(caps: &Captures<'_>) -> String {
    let word = &caps[0];
    if word.contains(['\u{301}', 'ё', 'Ё']) {
        return word.to_owned();
    }
    match HOMOGRAPHS.get(&word.to_lowercase()) {
        Some(variants) => {
            variants.iter().map(|v| with_case_of(word, v)).collect::<Vec<_>>().join(&VARIANT_SEPARATOR.to_string())
        }
        None => word.to_owned(),
    }
}

/// The depth of round brackets at the end of `text`: each «(» opens, each «)» closes, never below zero.
fn bracket_depth(text: &str, open: char, close: char) -> usize {
    text.chars().fold(0, |depth: usize, c| if c == open { depth + 1 } else if c == close { depth.saturating_sub(1) } else { depth })
}

/// Remove an emoticon with the spaces before it, keeping the brackets that belong to the text. A mouth of «)» keeps as
/// many as are open on its line before it, a mouth of «(» as many as are closed after it: «(см. (рис. 1))» stays,
/// «(да))» → «(да)», «(вот :))» → «(вот)», «Ура))» → «Ура». A face glued to a letter or digit, «Внимание:(см. ниже)»,
/// is no face at all.
fn smiley_remover() -> ContextualReplacer {
    Box::new(|ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let whole = m.as_str();
        if ctx.text[m.end()..].chars().next().is_some_and(char::is_alphanumeric) {
            return whole.to_owned();
        }
        let face = whole.trim_start_matches([' ', '\t']);
        let mouth = face.trim_start_matches([':', ';']).trim_start_matches('-');
        let line_start = ctx.text[..m.start()].rfind('\n').map_or(0, |i| i + 1);
        let line_end = ctx.text[m.end()..].find('\n').map_or(ctx.text.len(), |i| m.end() + i);
        // Brackets open before the face on its line, and brackets closed after it (read backwards, «)» opens).
        let open_before = bracket_depth(&ctx.text[line_start..m.start()], '(', ')');
        let closed_after = bracket_depth(&ctx.text[m.end()..line_end].chars().rev().collect::<String>(), ')', '(');
        let kept = if mouth.chars().all(|c| c == ')') {
            mouth.len().min(open_before)
        } else if mouth.chars().all(|c| c == '(') {
            mouth.len().min(closed_after)
        } else {
            0
        };
        match kept {
            0 => String::new(),
            // A bare run of brackets keeps its spaces; a face with eyes loses them along with the eyes.
            n if face == mouth && n == mouth.len() => whole.to_owned(),
            n if face == mouth => format!("{}{}", &whole[..whole.len() - face.len()], &mouth[..n]),
            n => mouth[..n].to_owned(),
        }
    })
}

/// A double prime after a digit, unless the two apostrophes close a LaTeX-style quotation opened by «``» earlier in
/// the same paragraph and not yet closed.
fn double_prime_replacer() -> ContextualReplacer {
    Box::new(|ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let start = caps.get(0).expect("group 0 always exists").start();
        let paragraph = ctx.text[..start].rfind("\n\n").map_or(0, |i| i + 2);
        let before = &ctx.text[paragraph..start];
        let quoting = before.rfind("``").is_some_and(|open| before.rfind("''").is_none_or(|close| open > close));
        if quoting { caps[0].to_owned() } else { format!("{}″", &caps[1]) }
    })
}

/// The Unicode vulgar fraction for a numerator and a denominator, if there is one.
fn fraction_glyph(numerator: &str, denominator: &str) -> Option<char> {
    Some(match (numerator, denominator) {
        ("1", "2") => '½',
        ("1", "3") => '⅓',
        ("2", "3") => '⅔',
        ("1", "4") => '¼',
        ("3", "4") => '¾',
        ("1", "5") => '⅕',
        ("2", "5") => '⅖',
        ("3", "5") => '⅗',
        ("4", "5") => '⅘',
        ("1", "6") => '⅙',
        ("5", "6") => '⅚',
        ("1", "7") => '⅐',
        ("1", "8") => '⅛',
        ("3", "8") => '⅜',
        ("5", "8") => '⅝',
        ("7", "8") => '⅞',
        ("1", "9") => '⅑',
        ("1", "10") => '⅒',
        _ => return None,
    })
}

/// Replace a fraction by its Unicode sign when it stands on its own: no digit, «/», «.», or «,» glued before it, and
/// no digit, «/», or decimal part after it.
fn fraction_replacer() -> ContextualReplacer {
    Box::new(|ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let before = ctx.text[..m.start()].chars().next_back();
        let mut after = ctx.text[m.end()..].chars();
        let (next, next2) = (after.next(), after.next());
        let alone = !before.is_some_and(|c| c.is_ascii_digit() || "/.,".contains(c))
            && !next.is_some_and(|c| c.is_ascii_digit() || c == '/')
            && !(matches!(next, Some('.' | ',')) && next2.is_some_and(|c| c.is_ascii_digit()));
        match fraction_glyph(&caps[1], &caps[2]) {
            Some(glyph) if alone => glyph.to_string(),
            _ => caps[0].to_owned(),
        }
    })
}

/// «$200» → «200\u{A0}$», «€5 млн» → «5\u{A0}млн\u{A0}€»: the guard, the amount, the multiplier, the sign, the tail.
fn currency_replacement(caps: &Captures<'_>) -> String {
    let multiplier = caps.get(4).map_or(String::new(), |m| format!("\u{A0}{}", m.as_str()));
    format!("{}{}{multiplier}\u{A0}{}{}", &caps[1], &caps[3], &caps[2], &caps[5])
}

/// Digits in groups of three joined by narrow no-break spaces, counted from the right (an integer part) or from the
/// left (a fraction).
fn group_digits(digits: &str, from_right: bool) -> String {
    let chars: Vec<char> = digits.chars().collect();
    let first = if from_right { chars.len() % 3 } else { 3 };
    let mut out = String::new();
    for (i, c) in chars.iter().enumerate() {
        if i > 0 && (i + 3 - first) % 3 == 0 {
            out.push('\u{202F}');
        }
        out.push(*c);
    }
    out
}

/// Split a long number into groups of thousands, if it stands on its own (see `long_numbers`).
fn long_number_replacer() -> ContextualReplacer {
    Box::new(|ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let number = m.as_str();
        let left = &ctx.text[..m.start()];
        let glued_before = left.chars().next_back().is_some_and(|c| c.is_alphanumeric() || ".,+-/:\u{A0}\u{202F}".contains(c));
        let after_sign = left.trim_end_matches([' ', '\t', '\u{A0}', '\u{202F}']).ends_with(['№', '#']);
        let mut right = ctx.text[m.end()..].chars();
        let (next, next2) = (right.next(), right.next());
        let glued_after = next.is_some_and(|c| c.is_alphanumeric() || "-/:".contains(c))
            || (matches!(next, Some('.' | ',')) && next2.is_some_and(|c| c.is_ascii_digit()));
        if glued_before || after_sign || glued_after {
            return number.to_owned();
        }
        let (int, sep, frac) = match number.find(['.', ',']) {
            Some(i) => (&number[..i], &number[i..=i], &number[i + 1..]),
            None => (number, "", ""),
        };
        if int.len() < 5 && frac.len() < 5 {
            return number.to_owned();
        }
        let int = if int.len() >= 5 { group_digits(int, true) } else { int.to_owned() };
        let frac = if frac.len() >= 5 { group_digits(frac, false) } else { frac.to_owned() };
        format!("{int}{sep}{frac}")
    })
}

/// The temperature with a narrow no-break space and a Latin scale letter: «20°с» → «20\u{202F}°C».
fn degrees_replacement(caps: &Captures<'_>) -> String {
    let scale = if caps[2].eq_ignore_ascii_case("f") { 'F' } else { 'C' };
    format!("{}\u{202F}°{scale}", &caps[1])
}

/// Flag a word that repeats the previous one, case aside: «не не», «Он он». Between the two there may be only spaces
/// (ordinary, no-break, narrow, or thin), at most one line break (a repetition across a line end is the hardest to
/// see), and strictly protected markup such as HTML tags, which is invisible in the result: «<b>и</b> и». A protected
/// word (a formula, an address) is never shown to the closure, so it breaks the comparison as any other word would.
/// Returns the repeated word to flag it, or "" to let it pass.
fn repeated_word_checker() -> ContextualReplacer {
    let mut previous: Option<(usize, String)> = None;
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let word = caps.get(0).expect("group 0 always exists");
        let lower = word.as_str().to_lowercase();
        let repeated = previous.as_ref().is_some_and(|(end, prev)| {
            // Walk through the gap between the words, skipping markup and counting the spaces and line breaks.
            let (mut spaces, mut breaks) = (0, 0);
            for (i, c) in ctx.text[*end..word.start()].char_indices() {
                match c {
                    _ if ctx.is_opaque(end + i) => {}
                    // The closing «>» of a tag is left unprotected on purpose (see `protect_html`), yet is markup too.
                    '>' if end + i > 0 && ctx.is_opaque(end + i - 1) => {}
                    '\n' => breaks += 1,
                    ' ' | '\t' | '\u{A0}' | '\u{202F}' | '\u{2009}' => spaces += 1,
                    _ => return false,
                }
            }
            *prev == lower && spaces + breaks > 0 && breaks <= 1
        });
        previous = Some((word.end(), lower));
        if repeated { word.as_str().to_owned() } else { String::new() }
    })
}

/// Interrogative pronouns and adverbs that take «-то», «-либо», «-нибудь» (`hyphen_to_libo`, `hyphen_to_libo_spaced`,
/// `dash_before_particle`), as an alternation for a regex.
const PRONOUNS_TO_LIBO: &str = "кто|кого|кому|кем|ком|что|чего|чему|чем|как|какой|какая|какое|какие|какого|какому|каким|каком|какую|каких|какими|где|куда|когда|откуда|почему|зачем|чей|чья|чьё|чьи|чью|чьим|чьих|чьими|чьего|чьему|чьей|сколько";

/// The two ways to tie an unbound number (the `bind_numbers` rule), as alternatives of one choice: to the next word,
/// then to the previous one. The spaces between are normalised to one.
fn bind_number_alternatives(caps: &Captures<'_>) -> String {
    let (word, number, next) = (&caps[1], &caps[2], &caps[3]);
    format!("{word} {number}\u{A0}{next}{VARIANT_SEPARATOR}{word}\u{A0}{number} {next}")
}

/// Build the stateful replacer for `repeated_particles`: it remembers which kinds of particle («бы», «же», «ли») the
/// current sentence has had and flags a second one of the same kind. A sentence end or a line break forgets them.
fn repeated_particles_checker() -> StatefulReplacer {
    let mut seen: Vec<&'static str> = Vec::new();
    Box::new(move |caps: &Captures<'_>| {
        let whole = &caps[0];
        let Some(particle) = caps.get(1) else {
            // «то ли» is skipped without forgetting anything; a sentence end or a line break forgets everything.
            if !whole.to_lowercase().starts_with("то") {
                seen.clear();
            }
            return String::new();
        };
        // A hyphen glued to the particle makes it a part of a word.
        if whole.starts_with('-') || whole.ends_with('-') {
            return String::new();
        }
        let kind = match particle.as_str().to_lowercase().as_str() {
            "бы" | "б" => "бы",
            "же" | "ж" => "же",
            _ => "ли",
        };
        if seen.contains(&kind) {
            whole.to_owned()
        } else {
            seen.push(kind);
            String::new()
        }
    })
}

/// «?!» and «!!!» are accepted combinations; any other run of «?» and «!» is flagged.
fn repeated_marks_filter(caps: &Captures<'_>) -> String {
    if matches!(&caps[0], "?!" | "!!!") { String::new() } else { caps[0].to_owned() }
}

/// The byte positions of the brackets that have no partner in the text (ChkTeX Rules 9, 10, 15, 17). A stack of the
/// open brackets is kept: a closing bracket pops its partner; if its partner lies deeper, the brackets above it were
/// never closed; if there is no partner at all, it is a solo bracket. Skipped are protected bytes, escaped brackets
/// (`\{`), smileys («:)», «;-(»), list markers at a line start («1) пункт» never closes an earlier bracket), and solo
/// list markers after a space («пункты 1) и 2)»).
fn unmatched_brackets(text: &str, protected: impl Fn(usize) -> bool) -> HashSet<usize> {
    let mut stack: Vec<(usize, char)> = Vec::new();
    let mut lone = HashSet::new();
    for (i, c) in text.char_indices() {
        if !"()[]{}".contains(c) || protected(i) {
            continue;
        }
        // An odd number of backslashes before the bracket escapes it.
        let backslashes = text[..i].chars().rev().take_while(|&b| b == '\\').count();
        // A smiley: «:», «;», or «=», possibly followed by «-», right before a round bracket.
        let before = text[..i].trim_end_matches('-');
        let smiley = "()".contains(c) && before.ends_with([':', ';', '=']);
        let marker = if c == ')' { list_marker(text, i) } else { None };
        if backslashes % 2 == 1 || smiley || marker == Some(true) {
            continue;
        }
        let opening = match c {
            ')' => '(',
            ']' => '[',
            '}' => '{',
            _ => {
                stack.push((i, c));
                continue;
            }
        };
        match stack.iter().rposition(|&(_, open)| open == opening) {
            // The partner: everything opened after it was never closed.
            Some(at) => {
                lone.extend(stack.drain(at..).skip(1).map(|(pos, _)| pos));
            }
            // No partner: a solo bracket, unless it is a list marker.
            None if marker.is_some() => {}
            None => {
                lone.insert(i);
            }
        }
    }
    lone.extend(stack.into_iter().map(|(pos, _)| pos));
    lone
}

/// Whether the closing bracket at `i` ends a list marker: one or two digits or a single letter, standing at the start
/// of the line (`Some(true)`) or after a space (`Some(false)`); `None` if it is no marker. `lone_numbering` flags
/// markers in mid-line on its own.
fn list_marker(text: &str, i: usize) -> Option<bool> {
    let line = &text[text[..i].rfind('\n').map_or(0, |n| n + 1)..i];
    let token = line.rsplit(char::is_whitespace).next().unwrap_or_default();
    let count = token.chars().count();
    let digits = (1..=2).contains(&count) && token.chars().all(|c| c.is_ascii_digit());
    let letter = count == 1 && token.chars().all(char::is_alphabetic);
    (digits || letter).then(|| line.trim_start() == token)
}

/// Build the contextual replacer for `unpaired_brackets`: the unmatched brackets are found once per run, on the first
/// match, and every bracket is then flagged or let go by its position.
fn unpaired_bracket_checker() -> ContextualReplacer {
    let mut lone: Option<HashSet<usize>> = None;
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let lone = lone.get_or_insert_with(|| unmatched_brackets(ctx.text, |i| ctx.is_protected(i)));
        if lone.contains(&m.start()) { m.as_str().to_owned() } else { String::new() }
    })
}

/// Environments whose content is verbatim text: a `\begin{…}` inside them is no environment.
const VERBATIM_ENVIRONMENTS: [&str; 7] = ["verbatim", "verbatim*", "Verbatim", "lstlisting", "minted", "comment", "alltt"];

/// The scanner of `unmatched_environments`, one token at a time:
///   `\\\\`                  a line break `\\` (so that `\\begin` is not read as an escaped `\begin`);
///   `\\%`                   an escaped percent sign;
///   `%[^\n]*`                a comment up to the end of the line;
///   `\\verb\*?`             `\verb`, whose delimiter is found by hand (the regex crate has no back-references);
///   `\\(begin|end)\{([^{}\n]*)\}`   an environment's start or end with its name.
static ENVIRONMENT_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\\\\|\\%|%[^\n]*|\\verb\*?|\\(begin|end)\{([^{}\n]*)\}").expect("valid regex")
});

/// The byte positions of the `\begin{…}` and `\end{…}` that have no partner (ChkTeX Rules 9, 10, 15, 17), found with a
/// stack as for brackets. Comments, `\verb|…|`, verbatim environments, and protected bytes are stepped over.
fn unmatched_environments(text: &str, protected: impl Fn(usize) -> bool) -> HashSet<usize> {
    let mut stack: Vec<(usize, &str)> = Vec::new();
    let mut lone = HashSet::new();
    let mut pos = 0;
    while let Some(caps) = ENVIRONMENT_TOKEN.captures_at(text, pos) {
        let m = caps.get(0).expect("group 0 always exists");
        pos = m.end();
        if protected(m.start()) {
            continue;
        }
        // `\verb` is followed by its delimiter; the verbatim text runs to the next occurrence of it.
        if m.as_str().starts_with("\\verb") {
            if let Some(delimiter) = text[pos..].chars().next() {
                let body = pos + delimiter.len_utf8();
                pos = text[body..].find(delimiter).map_or(text.len(), |end| body + end + delimiter.len_utf8());
            }
            continue;
        }
        let (Some(kind), Some(name)) = (caps.get(1), caps.get(2)) else { continue };
        let name = name.as_str();
        if kind.as_str() == "begin" {
            // A verbatim environment is skipped whole; one never closed is itself unmatched.
            if VERBATIM_ENVIRONMENTS.contains(&name) {
                let end = format!("\\end{{{name}}}");
                match text[pos..].find(&end) {
                    Some(at) => pos += at + end.len(),
                    None => {
                        lone.insert(m.start());
                        pos = text.len();
                    }
                }
            } else {
                stack.push((m.start(), name));
            }
            continue;
        }
        match stack.iter().rposition(|&(_, open)| open == name) {
            Some(at) => lone.extend(stack.drain(at..).skip(1).map(|(start, _)| start)),
            None => {
                lone.insert(m.start());
            }
        }
    }
    lone.extend(stack.into_iter().map(|(start, _)| start));
    lone
}

/// Build the contextual replacer for `unpaired_environments` (see `unpaired_bracket_checker`).
fn unpaired_environment_checker() -> ContextualReplacer {
    let mut lone: Option<HashSet<usize>> = None;
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let lone = lone.get_or_insert_with(|| unmatched_environments(ctx.text, |i| ctx.is_protected(i)));
        if lone.contains(&m.start()) { m.as_str().to_owned() } else { String::new() }
    })
}

/// Commands that print nothing, so that the space after them is swallowed harmlessly (after ChkTeX's `Silent` list):
/// list items, paragraph and spacing commands, font switches and sizes, and structure commands without arguments.
const SILENT_COMMANDS: &[&str] = &[
    "item", "par", "noindent", "indent", "centering", "raggedright", "raggedleft", "newline", "linebreak", "newpage",
    "clearpage", "cleardoublepage", "pagebreak", "nopagebreak", "bigskip", "medskip", "smallskip", "vfill", "hfill",
    "hline", "toprule", "midrule", "bottomrule", "maketitle", "tableofcontents", "listoffigures", "listoftables",
    "appendix", "frontmatter", "mainmatter", "backmatter", "printindex", "makeindex", "selectfont", "normalfont",
    "rmfamily", "sffamily", "ttfamily", "bfseries", "mdseries", "itshape", "slshape", "scshape", "upshape", "em", "rm",
    "bf", "it", "sl", "sf", "sc", "tt", "tiny", "scriptsize", "footnotesize", "small", "normalsize", "large", "Large",
    "LARGE", "huge", "Huge", "relax", "protect", "leavevmode", "frenchspacing", "nonfrenchspacing", "sloppy", "fussy",
    "and", "quad", "qquad", "makeatletter", "makeatother", "begingroup", "endgroup",
];

/// The code zones of a LaTeX text that the syntax checks must not look into, with or without formulae:
///   `LATEX_ESCAPE`            `\\`, `\$`, `\%`, stepped over as pairs (outside group 1), so that `\$` opens nothing;
///   verbatim text             a verbatim environment or `\verb|…|`;
///   `LATEX_COMMENT`           a comment up to the end of the line;
///   the formulae              `$…$`, `$$…$$`, `\(…\)`, `\[…\]`, math environments (the first regex only).
static LATEX_CODE_ZONES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"{LATEX_ESCAPE}|({}|{LATEX_COMMENT}|{})", latex_verbatim_pattern(), latex_math_pattern())).expect("valid regex")
});
static LATEX_TEXT_ZONES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"{LATEX_ESCAPE}|({}|{LATEX_COMMENT})", latex_verbatim_pattern())).expect("valid regex"));

/// The byte ranges of the zones a regex of the two above finds (its group 1).
fn latex_zones(re: &Regex, text: &str) -> Vec<std::ops::Range<usize>> {
    re.captures_iter(text).filter_map(|caps| caps.get(1).map(|z| z.range())).collect()
}

/// Whether the byte at `i` follows an odd number of backslashes, i.e. is escaped.
fn escaped(text: &str, i: usize) -> bool {
    text[..i].chars().rev().take_while(|&c| c == '\\').count() % 2 == 1
}

/// Build the contextual replacer for `latex_command_space`: `\cmd{} x` or `\cmd\ x`, unless the command prints
/// nothing, is in fact a line break `\\` followed by a word, or stands in a comment, verbatim text, or a formula.
fn command_space_resolver() -> ContextualReplacer {
    let mut zones: Option<Vec<std::ops::Range<usize>>> = None;
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let zones = zones.get_or_insert_with(|| latex_zones(&LATEX_CODE_ZONES, ctx.text));
        let (command, letter) = (&caps[1], &caps[2]);
        if escaped(ctx.text, m.start()) || SILENT_COMMANDS.contains(&command) || zones.iter().any(|z| z.contains(&m.start())) {
            return m.as_str().to_owned();
        }
        format!("\\{command}{{}} {letter}{VARIANT_SEPARATOR}\\{command}\\ {letter}")
    })
}

/// Build the contextual replacer of `latex_space_before_label` and `latex_space_before_footnote`: the spaces before the
/// command (group 2) are removed, unless it stands in a comment, verbatim text, or a formula.
fn space_removal_resolver() -> ContextualReplacer {
    let mut zones: Option<Vec<std::ops::Range<usize>>> = None;
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let command = caps.get(2).expect("the command is group 2");
        let zones = zones.get_or_insert_with(|| latex_zones(&LATEX_CODE_ZONES, ctx.text));
        if escaped(ctx.text, command.start()) || zones.iter().any(|z| z.contains(&command.start())) {
            return caps[0].to_owned();
        }
        format!("{}{}", &caps[1], command.as_str())
    })
}

/// Build the contextual replacer for `latex_display_dollars`: `$$…$$` becomes `\[…\]`, unless its first dollar is
/// escaped (`\$$`) or it stands in a comment or verbatim text.
fn display_dollars_resolver() -> ContextualReplacer {
    let mut zones: Option<Vec<std::ops::Range<usize>>> = None;
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let zones = zones.get_or_insert_with(|| latex_zones(&LATEX_TEXT_ZONES, ctx.text));
        if escaped(ctx.text, m.start()) || zones.iter().any(|z| z.contains(&m.start())) {
            return m.as_str().to_owned();
        }
        format!("\\[{}\\]", &caps[1])
    })
}

/// Build the contextual replacer for `latex_dotless_accents`: the accent goes over `\i` or `\j` (see the rule for the
/// groups), unless the command is escaped or stands in a comment, verbatim text, or a formula.
fn dotless_accent_resolver() -> ContextualReplacer {
    let mut zones: Option<Vec<std::ops::Range<usize>>> = None;
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let zones = zones.get_or_insert_with(|| latex_zones(&LATEX_CODE_ZONES, ctx.text));
        if escaped(ctx.text, m.start()) || zones.iter().any(|z| z.contains(&m.start())) {
            return m.as_str().to_owned();
        }
        let accent = caps.get(1).or_else(|| caps.get(4)).map_or("", |g| g.as_str());
        let letter = [2, 3, 5, 6].iter().find_map(|&i| caps.get(i)).map_or("", |g| g.as_str());
        format!("\\{accent}{{\\{letter}}}")
    })
}

/// Font-shape switches after ChkTeX's `Italic` and `NonItalic` lists (`\em` toggles and is handled apart), and the
/// commands that set the shape of their argument only.
const ITALIC_SWITCHES: &[&str] = &["it", "itshape", "sl", "slshape"];
const UPRIGHT_SWITCHES: &[&str] = &["bf", "rm", "sf", "tt", "sc", "upshape", "normalfont"];
const ITALIC_ARGUMENTS: &[&str] = &["textit", "textsl"];
const UPRIGHT_ARGUMENTS: &[&str] = &["textup", "textnormal"];

/// The tokens `italic_at` follows: a command (a name of letters or one other character, so that `\{` is no brace)
/// or a brace.
static LATEX_SHAPE_TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\(?:[a-zA-Z]+|.)|[{}]").expect("valid regex"));

/// Whether the text at byte `end` is set in italics, as far as the markup before it shows. A forward scan keeps the
/// shape of every open group on a stack: a switch changes the shape of its group, a closing brace restores the shape of
/// the enclosing one, and `\textit{`, `\emph{` (which toggles, like `\em`) set the shape of the group that follows.
/// Tokens in comments, verbatim text, and formulae (`zones`) are skipped. Environments such as `\begin{itshape}` are
/// not followed: a correction there may be offered for removal by mistake, and the user keeps it.
fn italic_at(text: &str, end: usize, zones: &[std::ops::Range<usize>]) -> bool {
    let mut italic = false;
    let mut enclosing: Vec<bool> = Vec::new();
    // The shape that a command with an argument gives to the next group, if the next token opens one.
    let mut argument: Option<bool> = None;
    for token in LATEX_SHAPE_TOKEN.find_iter(&text[..end]) {
        if zones.iter().any(|z| z.contains(&token.start())) {
            continue;
        }
        match token.as_str() {
            "{" => {
                enclosing.push(italic);
                if let Some(shape) = argument.take() {
                    italic = shape;
                }
            }
            "}" => {
                italic = enclosing.pop().unwrap_or(false);
                argument = None;
            }
            command => {
                let name = &command[1..];
                argument = None;
                if ITALIC_SWITCHES.contains(&name) {
                    italic = true;
                } else if UPRIGHT_SWITCHES.contains(&name) {
                    italic = false;
                } else if name == "em" {
                    italic = !italic;
                } else if name == "emph" {
                    argument = Some(!italic);
                } else if ITALIC_ARGUMENTS.contains(&name) {
                    argument = Some(true);
                } else if UPRIGHT_ARGUMENTS.contains(&name) {
                    argument = Some(false);
                }
            }
        }
    }
    italic
}

/// Build the contextual replacer shared by the four steps of `latex_italic_correction`, which it tells apart by the
/// named group that matched: `double` (ChkTeX Rule 5) keeps one `\/`; `punct` (ChkTeX Rule 28) drops the `\/` before a
/// full stop or a comma; `italic` (ChkTeX Rule 6) adds `\/` at the end of an italic group, after its last visible
/// character, unless it is there already or the group is followed by a full stop, a comma, a brace, a command, or
/// nothing; `before` (ChkTeX Rule 4) drops a `\/` in upright text. Comments, verbatim text, formulae, and escaped
/// characters are skipped.
fn italic_correction_resolver() -> ContextualReplacer {
    let mut zones: Option<Vec<std::ops::Range<usize>>> = None;
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let zones = zones.get_or_insert_with(|| latex_zones(&LATEX_CODE_ZONES, ctx.text));
        if escaped(ctx.text, m.start()) || zones.iter().any(|z| z.contains(&m.start())) {
            return m.as_str().to_owned();
        }
        if caps.name("double").is_some() {
            return String::from("\\/");
        }
        if let Some(punct) = caps.name("punct") {
            return punct.as_str().to_owned();
        }
        if let Some(group) = caps.name("italic") {
            let next = ctx.text[m.end()..].chars().next();
            let content = group.as_str().trim_end();
            if content.ends_with("\\/") || next.is_none_or(|c| ".,}\\".contains(c)) {
                return m.as_str().to_owned();
            }
            return format!("{content}\\/{}}}", &group.as_str()[content.len()..]);
        }
        let before = caps.name("before").map_or("", |g| g.as_str());
        if italic_at(ctx.text, m.end() - 2, zones) { m.as_str().to_owned() } else { before.to_owned() }
    })
}

/// Build the contextual replacer for `latex_triple_quotes`: both ways of parting three TeX quotation characters with a
/// narrow space, the outer pair first or the inner one, as two variants of one choice.
fn triple_quotes_resolver() -> ContextualReplacer {
    let mut zones: Option<Vec<std::ops::Range<usize>>> = None;
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let zones = zones.get_or_insert_with(|| latex_zones(&LATEX_CODE_ZONES, ctx.text));
        if zones.iter().any(|z| z.contains(&m.start())) {
            return m.as_str().to_owned();
        }
        let open = crate::formats::QUOTE_TEX_OPEN;
        if m.as_str().starts_with(open) {
            format!("{open}\u{202F}`{VARIANT_SEPARATOR}`\u{202F}{open}")
        } else {
            format!("”\u{202F}'{VARIANT_SEPARATOR}'\u{202F}”")
        }
    })
}

/// Between two numbers, a spaced hyphen (one to three), a double or triple hyphen spaced or not (the TeX «1453--1460»),
/// or any dash, spaced or not: the numbers are groups 1 and 2.
const SPACED_DASH_BETWEEN_NUMBERS: &str = r"(\d)(?:[ \t]+-{1,3}[ \t]+|[ \t]*-{2,3}[ \t]*|[ \t]*[–‒—][ \t]*)(\d)";

/// English abbreviations, in lower case, after which a full stop does not end a sentence, or so seldom does that a
/// missing wide space is the lesser evil: titles before a name, «vs.», «cf.», «et al.», «etc.», company forms. After
/// the ones that also end sentences («etc.», «Inc.») the space is left single, which is never wrong.
const ENGLISH_ABBREVIATIONS: &[&str] = &[
    "mr", "mrs", "ms", "mx", "dr", "prof", "st", "rev", "hon", "gen", "capt", "lt", "col", "sgt", "jr", "sr", "mt", "ft",
    "vs", "cf", "viz", "al", "etc", "approx", "ca", "resp", "incl", "esp", "inc", "ltd", "co", "corp", "bros", "dept",
];

/// Whether the word followed by these final marks ends an English sentence: «?» and «!» always do; an ellipsis may
/// go on («I wonder... Perhaps»); a full stop does unless it follows a single letter (an initial, «U.S.», «e.g.») or
/// an abbreviation of `ENGLISH_ABBREVIATIONS`.
fn ends_sentence(word: &str, marks: &str) -> bool {
    if marks.contains("..") {
        return false;
    }
    if marks != "." {
        return true;
    }
    word.chars().count() > 1 && !ENGLISH_ABBREVIATIONS.contains(&word.to_lowercase().as_str())
}

/// Whether the text that follows a space begins a sentence: a capital, perhaps after opening quotation marks or
/// brackets.
fn starts_sentence(rest: &str) -> bool {
    let first = rest.chars().find(|&c| !"“‘\"'«([".contains(c) && c != crate::formats::QUOTE_TEX_OPEN);
    first.is_some_and(char::is_uppercase)
}

/// Build the contextual replacer for `sentence_spacing`: the spaces between two sentences become one
/// `formats::SENTENCE_SPACE` (see the rule for the groups).
fn sentence_space_resolver() -> ContextualReplacer {
    Box::new(|ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        if !ends_sentence(&caps[1], &caps[2]) || !starts_sentence(&ctx.text[m.end()..]) {
            return m.as_str().to_owned();
        }
        format!("{}{}{}{}", &caps[1], &caps[2], &caps[3], crate::formats::SENTENCE_SPACE)
    })
}

/// Build the contextual replacer for `latex_sentence_capital`: `formats::SENTENCE_END_AFTER_CAPITAL` (LaTeX `\@`)
/// before the final marks of a sentence whose last word ends in a capital (see the rule for the groups).
fn sentence_capital_resolver() -> ContextualReplacer {
    Box::new(|ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let word = &caps[1];
        if word.chars().count() < 2 || !ends_sentence(word, &caps[2]) || !starts_sentence(&ctx.text[m.end()..]) {
            return m.as_str().to_owned();
        }
        format!("{word}{}{}{}{}", crate::formats::SENTENCE_END_AFTER_CAPITAL, &caps[2], &caps[3], &caps[4])
    })
}

/// The scanner of `unclosed_math`, one token at a time: an escape (`\\`, `\$`, `\%`), a comment, verbatim text
/// (all three stepped over), a math switch (`$$`, `$`, `\(`, `\)`, `\[`, `\]`), or a blank line, which ends any formula.
static MATH_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"{LATEX_ESCAPE}|{LATEX_COMMENT}|{}|\$\$|\$|\\[()\[\]]|\n[ \t]*\n", latex_verbatim_pattern())).expect("valid regex")
});

/// The byte positions of the math switches that break the pairing (ChkTeX Rule 16): an opening switch whose formula is
/// still open at a blank line or at the end of the text, a closing switch with no formula to close, and any switch
/// inside a formula of another kind (`\(` within `$…$`).
fn unclosed_math(text: &str) -> HashSet<usize> {
    let mut lone = HashSet::new();
    let mut open: Option<(usize, &str)> = None;
    for m in MATH_TOKEN.find_iter(text) {
        let token = m.as_str();
        // The closing partner of each opening switch.
        let closer = match token {
            "$$" | "$" => token,
            "\\(" => "\\)",
            "\\[" => "\\]",
            "\\)" | "\\]" => {
                match open {
                    Some((_, expected)) if expected == token => open = None,
                    _ => {
                        lone.insert(m.start());
                    }
                }
                continue;
            }
            // A blank line ends any formula; escapes, comments, and verbatim text are stepped over.
            _ if token.trim().is_empty() => {
                lone.extend(open.take().map(|(start, _)| start));
                continue;
            }
            _ => continue,
        };
        match open {
            None => open = Some((m.start(), closer)),
            Some((_, expected)) if expected == token => open = None,
            Some(_) => {
                lone.insert(m.start());
            }
        }
    }
    lone.extend(open.map(|(start, _)| start));
    lone
}

/// Build the contextual replacer for `latex_unclosed_math` (see `unpaired_bracket_checker`).
fn unclosed_math_checker() -> ContextualReplacer {
    let mut lone: Option<HashSet<usize>> = None;
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let lone = lone.get_or_insert_with(|| unclosed_math(ctx.text));
        if lone.contains(&m.start()) { m.as_str().to_owned() } else { String::new() }
    })
}

/// Build the contextual replacer for `single_quotes`: a single or mixed pair of quotation marks becomes «…», or „…“
/// when an earlier guillemet of the paragraph is still open. Unchanged (no choice) are a plain ``…'' pair, which
/// `english_quotes` handles, a quoted text ending in a space, and a closing mark glued to a letter or digit.
fn single_quote_resolver() -> ContextualReplacer {
    Box::new(|ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let m = caps.get(0).expect("group 0 always exists");
        let (before, open, quoted, close) = (&caps[1], &caps[2], &caps[3], &caps[4]);
        let glued = ctx.text[m.end()..].chars().next().is_some_and(char::is_alphanumeric);
        if (open == "\u{E008}" && close == "”") || quoted.ends_with(char::is_whitespace) || glued {
            return m.as_str().to_owned();
        }
        // The depth of guillemets open before the match in its paragraph.
        let paragraph = ctx.text[..m.start()].rfind("\n\n").map_or(0, |i| i + 2);
        let preceding = &ctx.text[paragraph..m.start()];
        let inner = preceding.matches('«').count() > preceding.matches('»').count();
        let (left, right) = if inner { ('„', '“') } else { ('«', '»') };
        format!("{before}{left}{quoted}{right}")
    })
}

/// Check the nesting of quotation marks with a stack of the open ones: «ёлочки» belong outside, „лапки“ inside;
/// a closing mark must match the last opening one; «”» is not a Russian quotation mark at all. A blank line starts
/// afresh, so that one mistake does not spoil the whole text. Returns the mark to flag it, or "" when it is right.
fn quote_nesting_checker() -> StatefulReplacer {
    let mut stack: Vec<char> = Vec::new();
    Box::new(move |caps: &Captures<'_>| {
        let mark = &caps[0];
        let wrong = match mark.chars().next() {
            Some('«') => {
                let wrong = !stack.is_empty();
                stack.push('«');
                wrong
            }
            Some('„') => {
                let wrong = stack.is_empty();
                stack.push('„');
                wrong
            }
            Some('»') => stack.pop() != Some('«'),
            Some('“') => stack.pop() != Some('„'),
            // An English closing quote, or TeX opening quotes that `english_quotes` found no partner for (or that
            // stayed because the rule is off), have no place among Russian quotes.
            Some('”' | '\u{E008}') => true,
            _ => {
                stack.clear();
                false
            }
        };
        if wrong { mark.to_owned() } else { String::new() }
    })
}

/// Prepositions after which «кое» stays a separate word: «кое с кем», «кое о чём», «кое у кого».
const KOE_PREPOSITIONS: [&str; 20] =
    ["с", "со", "о", "об", "обо", "у", "к", "ко", "в", "во", "на", "за", "по", "про", "для", "от", "из", "до", "при", "без"];

/// Pronouns and adverbs that take a hyphen after «кое-», «кой-» (the list from AV.sh, both of its variants).
const KOE_PRONOUNS: [&str; 37] = [
    "где", "как", "когда", "куда", "кто", "кого", "кому", "кем", "ком", "что", "чего", "чему", "чем", "чём", "какой",
    "какого", "какому", "каким", "каком", "какая", "какую", "какое", "какие", "каких", "какими", "чей", "чьего",
    "чьему", "чьим", "чьём", "чьё", "чья", "чьей", "чью", "чьею", "чьи", "чьих",
];

/// Decide between «кое-кто», «кое с кем», and leaving the words alone (see the `hyphen_koe` rule).
fn koe_replacement(caps: &Captures<'_>) -> String {
    let (koe, word) = (&caps[1], &caps[2]);
    let trailing_hyphen = caps.get(3).is_some();
    let lower = word.to_lowercase();
    if KOE_PREPOSITIONS.contains(&lower.as_str()) {
        // «кое с кем» → «кое с кем» tied; «кое-о-чём» → «кое о чём»: the hyphen after the preposition goes too.
        format!("{koe}\u{A0}{word}{}", if trailing_hyphen { "\u{A0}" } else { "" })
    } else if KOE_PRONOUNS.contains(&lower.as_str()) {
        format!("{koe}-{word}{}", if trailing_hyphen { "-" } else { "" })
    } else {
        // «на кой чёрт» and other free combinations are not touched.
        caps[0].to_owned()
    }
}

/// Decide between the breakable babel hyphen `"=` and a plain hyphen in a compound word, in this order:
/// 1. before the particles «-то», «-либо», «-нибудь», «-таки»: always `"=` («кто"=то», «кто"=нибудь»);
/// 2. after the short prefixes and before the words of the AV.sh revert lists («из-за», «кое-кто», «ей-богу»): plain;
/// 3. otherwise `"=` only if one of the parts has at least two vowels, that is, could itself be hyphenated
///    («северо"=западный», but «Жан-Жак»). A dash-like sign that stays plain becomes an ordinary hyphen.
fn latex_hyphen_replacement(caps: &Captures<'_>) -> String {
    const PARTICLES: [&str; 4] = ["то", "либо", "нибудь", "таки"];
    const PLAIN_AFTER: [&str; 9] = ["когда", "кто", "что", "из", "оп", "по", "ей", "кое", "кой"];
    const PLAIN_BEFORE: [&str; 4] = ["за", "ка", "ля", "богу"];
    let vowels = |word: &str| word.chars().filter(|c| "аоуыэяёюиеАОУЫЭЯЁЮИЕ".contains(*c)).count();
    let (left, right) = (caps[1].to_lowercase(), caps[2].to_lowercase());
    let breakable = if PARTICLES.contains(&right.as_str()) {
        true
    } else if PLAIN_AFTER.contains(&left.as_str()) || PLAIN_BEFORE.contains(&right.as_str()) {
        false
    } else {
        vowels(&left) >= 2 || vowels(&right) >= 2
    };
    format!("{}{}{}", &caps[1], if breakable { "\u{E006}" } else { "-" }, &caps[2])
}

/// The role of a straight quote, judged by its neighbours (see `quote_role`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum QuoteRole {
    Open,
    Close,
    Unknown,
}

/// The quotation mark of a nesting level: «ёлочки» on odd levels (1, 3, …), „лапки“ on even ones.
const fn glyph(level: usize, opening: bool) -> char {
    match (level % 2 == 1, opening) {
        (true, true) => '«',
        (false, true) => '„',
        (true, false) => '»',
        (false, false) => '“',
    }
}

/// The nearest character to the left of `at` (`forward == false`) or from `at` on (`forward == true`) within
/// `[start, end)`, skipping straight quotes and strictly protected text, which is transparent: an HTML tag between a
/// space and a quote («в <b>"доме"</b>») does not hide the space. The unprotected «>» that closes a protected tag is
/// skipped as part of it. Text protected as a word (an address, a formula) counts as a letter: «"$x$"» is a quoted
/// formula. `None` is the line boundary.
fn quote_neighbour(ctx: &Ctx<'_>, start: usize, end: usize, at: usize, forward: bool) -> Option<char> {
    let skip = |i: usize, c: char| ctx.is_opaque(i) || c == '"' || (c == '>' && i > 0 && ctx.is_opaque(i - 1));
    let letter = |(i, c): (usize, char)| if ctx.is_protected(i) { 'a' } else { c };
    if forward {
        ctx.text[at..end].char_indices().map(|(i, c)| (at + i, c)).find(|&(i, c)| !skip(i, c)).map(letter)
    } else {
        ctx.text[start..at].char_indices().rev().map(|(i, c)| (start + i, c)).find(|&(i, c)| !skip(i, c)).map(letter)
    }
}

/// A straight quote opens a quotation if its left neighbour is a line start, a space, an opening bracket, quote, or
/// dash, and its right neighbour is not a space or punctuation; it closes one in the mirror case; otherwise (between
/// two spaces, or glued on both sides) its role is unknown.
fn quote_role(ctx: &Ctx<'_>, start: usize, end: usize, at: usize) -> QuoteRole {
    let open_left = quote_neighbour(ctx, start, end, at, false).is_none_or(|c| c.is_whitespace() || "([{«„—–-/>".contains(c));
    let close_right =
        quote_neighbour(ctx, start, end, at + 1, true).is_none_or(|c| c.is_whitespace() || ".,;:!?…)]}»“—–-/<".contains(c));
    match (open_left, close_right) {
        (true, false) => QuoteRole::Open,
        (false, true) => QuoteRole::Close,
        _ => QuoteRole::Unknown,
    }
}

/// The quotation marks of a language for `resolve_quote_line`: the pair of the odd nesting levels (1, 3, …) and that
/// of the even ones, and the typographic quotes already in a line that open or close a level. English counts only its
/// double quotes there: its closing single quote is also the apostrophe, so ‘…’ cannot be paired at a glance (that is
/// left to `english_quote_levels`).
struct QuoteStyle {
    odd: (char, char),
    even: (char, char),
    opening: &'static str,
    closing: &'static str,
}

impl QuoteStyle {
    /// The mark that opens or closes the given nesting level.
    const fn mark(&self, level: usize, opening: bool) -> char {
        let pair = if level % 2 == 1 { self.odd } else { self.even };
        if opening { pair.0 } else { pair.1 }
    }
}

/// Russian and Ukrainian: «ёлочки» outside, „лапки“ inside.
const RUSSIAN_QUOTES: QuoteStyle = QuoteStyle { odd: ('«', '»'), even: ('„', '“'), opening: "«„", closing: "»“" };
/// French (Imprimerie nationale, Jacques André): « guillemets » outside, “anglais” inside.
const FRENCH_QUOTES: QuoteStyle = QuoteStyle { odd: ('«', '»'), even: ('“', '”'), opening: "«“", closing: "»”" };
/// British English: ‘single’ outside, “double” inside.
const BRITISH_QUOTES: QuoteStyle = QuoteStyle { odd: ('‘', '’'), even: ('“', '”'), opening: "“", closing: "”" };
/// American English: “double” outside, ‘single’ inside.
const AMERICAN_QUOTES: QuoteStyle = QuoteStyle { odd: ('“', '”'), even: ('‘', '’'), opening: "“", closing: "”" };

/// Weigh all quotes of the line `[start, end)` and return the replacement of each straight quote by its byte
/// offset, or nothing if the line does not resolve unambiguously. The marks are those of `style`; the description
/// below names the Russian ones. The quotes are read left to right with a stack:
/// a straight opening quote pushes a level and becomes «» on odd levels, „“ on even ones; a closing quote pops one.
/// Existing typographic quotes push and pop as well, but stay as they are. The line resolves if no straight quote
/// has an unknown role, none closes an empty stack, and none stays open — with one exception after the author's
/// rule: the last straight quote of a line, if it closes a quotation, also closes every level still opened by
/// straight quotes of this line, so `"Броненосец "Потёмкин"` becomes «Броненосец „Потёмкин“» with a fused «“»».
/// Thus `a "b "c" d" e` is nested («b „c“ d»), and `a "b" c "d" e` is two quotations of the first level.
///
/// A line with exactly two straight quotes is a pair whatever their surroundings: a quote whose role is unknown (as
/// in `сказал " привет " и`, spaces on both sides) opens if it is the first and closes if it is the second. With four,
/// six, or more such quotes the pairing (one after another or nested?) cannot be told, and the line stays unresolved.
fn resolve_quote_line(ctx: &Ctx<'_>, start: usize, end: usize, style: &QuoteStyle) -> Vec<(usize, String)> {
    // The quotes of the line that are not protected: (byte offset, character).
    let quotes: Vec<(usize, char)> = ctx.text[start..end]
        .char_indices()
        .map(|(i, c)| (start + i, c))
        .filter(|&(i, c)| (c == '"' || style.opening.contains(c) || style.closing.contains(c)) && !ctx.is_protected(i))
        .collect();
    // A lone pair of straight quotes: the first of them opens, the second closes, unless their context says otherwise.
    let straight: Vec<usize> = quotes.iter().filter(|&&(_, c)| c == '"').map(|&(at, _)| at).collect();
    let role = |at: usize| match quote_role(ctx, start, end, at) {
        QuoteRole::Unknown if straight.len() == 2 && at == straight[0] => QuoteRole::Open,
        QuoteRole::Unknown if straight.len() == 2 && at == straight[1] => QuoteRole::Close,
        known => known,
    };
    // The stack holds, for each open level, whether a straight quote of this line opened it.
    let mut stack: Vec<bool> = Vec::new();
    let mut out = Vec::new();
    for (n, &(at, c)) in quotes.iter().enumerate() {
        match c {
            '"' => match role(at) {
                QuoteRole::Unknown => return Vec::new(),
                QuoteRole::Open => {
                    stack.push(true);
                    out.push((at, style.mark(stack.len(), true).to_string()));
                }
                QuoteRole::Close => {
                    let level = stack.len();
                    if stack.pop().is_none() {
                        return Vec::new();
                    }
                    let mut closing = style.mark(level, false).to_string();
                    let last_straight = quotes[n + 1..].iter().all(|&(_, c)| c != '"');
                    if last_straight && !stack.is_empty() && stack.iter().all(|&straight| straight) {
                        while !stack.is_empty() {
                            closing.push(style.mark(stack.len(), false));
                            stack.pop();
                        }
                    }
                    out.push((at, closing));
                }
            },
            c if style.opening.contains(c) => stack.push(false),
            _ => {
                stack.pop();
            }
        }
    }
    if stack.iter().any(|&straight| straight) { Vec::new() } else { out }
}

/// Build the contextual replacer for the `quotes` rule: on the first straight quote of each line the whole line is
/// weighed by `resolve_quote_line`; every quote then takes its replacement, or stays straight if the line did not
/// resolve (and goes to `quotes_unresolved`).
fn quotes_resolver() -> ContextualReplacer {
    quotes_resolver_in(&RUSSIAN_QUOTES)
}

/// The same for French (`french_quotes`): « » outside, “ ” inside.
fn french_quotes_resolver() -> ContextualReplacer {
    quotes_resolver_in(&FRENCH_QUOTES)
}

/// The same for British English (`quotes_british`): ‘ ’ outside, “ ” inside.
fn british_quotes_resolver() -> ContextualReplacer {
    quotes_resolver_in(&BRITISH_QUOTES)
}

/// The same for American English (`quotes_american`): “ ” outside, ‘ ’ inside.
fn american_quotes_resolver() -> ContextualReplacer {
    quotes_resolver_in(&AMERICAN_QUOTES)
}

/// The line-by-line replacer shared by the four rules above, with the marks of `style`.
fn quotes_resolver_in(style: &'static QuoteStyle) -> ContextualReplacer {
    let mut line_start = usize::MAX;
    let mut resolved: Vec<(usize, String)> = Vec::new();
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let at = caps.get(0).map_or(0, |m| m.start());
        let start = ctx.text[..at].rfind('\n').map_or(0, |i| i + 1);
        if start != line_start {
            line_start = start;
            let end = ctx.text[at..].find('\n').map_or(ctx.text.len(), |i| at + i);
            resolved = resolve_quote_line(ctx, start, end, style);
        }
        resolved.iter().find(|(pos, _)| *pos == at).map_or_else(|| caps[0].to_owned(), |(_, quote)| quote.clone())
    })
}

/// The typographic quotes of the paragraph `[start, end)` that stand at the wrong level, with the glyph they should
/// have, by byte offset. The quotes are read with a stack: «, „ open a level, », “ close one. Only a paragraph whose
/// quotes balance (no closing quote without an opening one, none left open) and that holds no straight or English
/// quote (those are the business of other rules) is corrected; anything else is left for `quote_nesting` to flag.
/// Thus „такая «чудачная» вещь“ becomes «такая „чудачная“ вещь», and a third level is «ёлочки» again.
fn relevel_quote_paragraph(ctx: &Ctx<'_>, start: usize, end: usize) -> Vec<(usize, char)> {
    let mut depth = 0_usize;
    let mut out = Vec::new();
    for (i, c) in ctx.text[start..end].char_indices() {
        let at = start + i;
        if ctx.is_protected(at) {
            continue;
        }
        let wanted = match c {
            '"' | '”' | '\u{E008}' => return Vec::new(),
            '«' | '„' => {
                depth += 1;
                glyph(depth, true)
            }
            '»' | '“' => {
                if depth == 0 {
                    return Vec::new();
                }
                depth -= 1;
                glyph(depth + 1, false)
            }
            _ => continue,
        };
        if wanted != c {
            out.push((at, wanted));
        }
    }
    if depth == 0 { out } else { Vec::new() }
}

/// Build the contextual replacer for the `quote_levels` rule: on the first quote of each paragraph (text between
/// blank lines) the whole paragraph is weighed by `relevel_quote_paragraph`; every quote then takes its glyph.
fn quote_levels_resolver() -> ContextualReplacer {
    let mut paragraph_start = usize::MAX;
    let mut wrong: Vec<(usize, char)> = Vec::new();
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let at = caps.get(0).map_or(0, |m| m.start());
        let start = BLANK_LINE.find_iter(&ctx.text[..at]).last().map_or(0, |m| m.end());
        if start != paragraph_start {
            paragraph_start = start;
            let end = BLANK_LINE.find(&ctx.text[at..]).map_or(ctx.text.len(), |m| at + m.start());
            wrong = relevel_quote_paragraph(ctx, start, end);
        }
        wrong.iter().find(|(pos, _)| *pos == at).map_or_else(|| caps[0].to_owned(), |(_, quote)| quote.to_string())
    })
}

/// The quotes of the line `[start, end)` that stand at the wrong level for `style`, with the mark they should have,
/// by byte offset, for `quote_levels_british`, `quote_levels_american`, and the second step of `french_quotes`. Only
/// the characters of `marks` are read. «“», «‘», «« » open a level; «”», «» » close one; «’» closes a level only if a
/// «‘» opened it and no letter or digit follows, for otherwise it is an apostrophe («don’t», «the ’90s»). A line
/// holding a straight double quote (the business of the `quotes_*` rules) or whose quotes do not balance is left alone.
fn relevel_quote_line(ctx: &Ctx<'_>, start: usize, end: usize, style: &QuoteStyle, marks: &str) -> Vec<(usize, char)> {
    let line = &ctx.text[start..end];
    let mut stack: Vec<char> = Vec::new();
    let mut out = Vec::new();
    for (i, c) in line.char_indices() {
        let at = start + i;
        if ctx.is_protected(at) || (c != '"' && !marks.contains(c)) {
            continue;
        }
        let next = line[i + c.len_utf8()..].chars().next();
        let (level, opening) = match c {
            '"' => return Vec::new(),
            '“' | '‘' | '«' => {
                stack.push(c);
                (stack.len(), true)
            }
            '’' if stack.last() == Some(&'‘') && !next.is_some_and(char::is_alphanumeric) => {
                stack.pop();
                (stack.len() + 1, false)
            }
            '’' => continue,
            _ => {
                if stack.pop().is_none() {
                    return Vec::new();
                }
                (stack.len() + 1, false)
            }
        };
        let wanted = style.mark(level, opening);
        if wanted != c {
            out.push((at, wanted));
        }
    }
    if stack.is_empty() { out } else { Vec::new() }
}

/// The contextual replacer around `relevel_quote_line`: each line is weighed on its first quote.
fn relevel_replacer(style: &'static QuoteStyle, marks: &'static str) -> ContextualReplacer {
    let mut line_start = usize::MAX;
    let mut wanted: Vec<(usize, char)> = Vec::new();
    Box::new(move |ctx: &Ctx<'_>, caps: &Captures<'_>| {
        let at = caps.get(0).map_or(0, |m| m.start());
        let start = ctx.text[..at].rfind('\n').map_or(0, |i| i + 1);
        if start != line_start {
            line_start = start;
            let end = ctx.text[at..].find('\n').map_or(ctx.text.len(), |i| at + i);
            wanted = relevel_quote_line(ctx, start, end, style, marks);
        }
        wanted.iter().find(|(pos, _)| *pos == at).map_or_else(|| caps[0].to_owned(), |(_, mark)| mark.to_string())
    })
}

/// `quote_levels_british`: ‘ ’ outside, “ ” inside.
fn british_quote_levels() -> ContextualReplacer {
    relevel_replacer(&BRITISH_QUOTES, "“”‘’")
}

/// `quote_levels_american`: “ ” outside, ‘ ’ inside.
fn american_quote_levels() -> ContextualReplacer {
    relevel_replacer(&AMERICAN_QUOTES, "“”‘’")
}

/// The second step of `french_quotes`: « » outside, “ ” inside.
fn french_quote_levels() -> ContextualReplacer {
    relevel_replacer(&FRENCH_QUOTES, "«»“”")
}

/// The English ordinal suffix of a number (`english_ordinals`): «1st», «2nd», «3rd», but «11th», «12th», «13th», and
/// «th» for the rest; the hyphen of «6-th» is dropped.
fn english_ordinal(caps: &Captures<'_>) -> String {
    let number = &caps[1];
    let last_two = number.len().checked_sub(2).map_or(number, |from| &number[from..]);
    let suffix = match (last_two, number.chars().last()) {
        ("11" | "12" | "13", _) => "th",
        (_, Some('1')) => "st",
        (_, Some('2')) => "nd",
        (_, Some('3')) => "rd",
        _ => "th",
    };
    format!("{number}{suffix}")
}

/// A no-break space after a short word (`nbsp_short_words`), unless an apostrophe (group 1) stands before it: then the
/// «я» of «прислів’я» is the end of a word, not the pronoun.
fn short_word_nbsp(caps: &Captures<'_>) -> String {
    if caps.get(1).is_some() { caps[0].to_owned() } else { format!("{}\u{A0}", &caps[2]) }
}

/// Words whose «-ize» is part of the root, not the Greek verbal suffix, in their base form (`spelling_ize_british`).
/// Compounds of «size» («resize», «capsize», «oversize») are recognised by their ending.
const IZE_ROOTS: [&str; 7] = ["seize", "prize", "maize", "baize", "assize", "bize", "belize"];

/// Words whose «-ise» is part of the root, not the British spelling of «-ize», in their base form
/// (`spelling_ise_american`); further ones are recognised by their endings in `ize_or_ise_flag`.
const ISE_ROOTS: [&str; 48] = [
    "advertise", "chemise", "cerise", "remise", "imprecise", "anise", "apprise", "arise", "chastise", "circumcise", "comprise", "compromise", "concise", "demise", "despise",
    "elise", "enterprise", "excise", "expertise", "incise", "louise", "denise", "malaise", "merchandise", "mortise",
    "paradise", "precise", "premise", "prise", "promise", "reprise", "rise", "sunrise", "moonrise", "uprise",
    "surmise", "surprise", "treatise", "valise", "vise", "liaise", "porpoise", "tortoise", "turquoise", "therese",
    "eloise", "highrise", "exorcise",
];

/// The flag of `spelling_ize_british` and `spelling_ise_american`: the word is shown (returned unchanged) unless its
/// base form, the stem (group 2) with «-iz» or «-is» (group 3) and «e», is a root rather than a suffixed verb; then an
/// empty string vetoes the flag. Group 1, the whole word, is what the flag marks. The base form is compared in lower
/// case: «Size» and «SIZE» are spared alike.
fn ize_or_ise_flag(caps: &Captures<'_>) -> String {
    let base = format!("{}{}e", &caps[2], &caps[3]).to_lowercase();
    let is_root = if base.ends_with("ize") {
        base.ends_with("size") || IZE_ROOTS.contains(&base.as_str())
    } else {
        // «-wise» (likewise), «-oise» (noise), «-aise» (raise, praise), «-uise» (cruise, guise), «-vise» (advise,
        // revise, improvise), «-rcise» (exercise), «-chise» (franchise): none of them is the suffix «-ise».
        const ENDINGS: [&str; 7] = ["wise", "oise", "aise", "uise", "vise", "rcise", "chise"];
        ENDINGS.iter().any(|ending| base.ends_with(ending)) || ISE_ROOTS.contains(&base.as_str())
    };
    if is_root { String::new() } else { caps[0].to_owned() }
}

/// The French ordinal abbreviation (`french_ordinals`): «2ème», «5-ième» → «2e», «5e», «XIXèmes» → «XIXes»; «1ème» is
/// left as it is, since only the noun tells «1er» from «1re».
fn french_ordinal(caps: &Captures<'_>) -> String {
    if &caps[1] == "1" { caps[0].to_owned() } else { format!("{}e{}", &caps[1], &caps[2]) }
}

/// A narrow no-break space before «;», «!», «?» (`french_punct_spaces`), unless the match begins with a character
/// entity typed as text (group 1), whose semicolon belongs to it.
fn french_spaced_mark(caps: &Captures<'_>) -> String {
    if caps.get(1).is_some() {
        return caps[0].to_owned();
    }
    format!("{}\u{202F}{}{}", &caps[2], &caps[3], &caps[4])
}

/// A no-break space before a colon (`french_punct_spaces`), unless a digit stands before it and, after a space, another
/// digit follows: «23: 58» is a time with a stray space.
fn french_spaced_colon(caps: &Captures<'_>) -> String {
    let before_is_digit = caps[1].chars().all(|c| c.is_ascii_digit());
    if before_is_digit && !caps[3].is_empty() {
        return caps[0].to_owned();
    }
    format!("{}\u{A0}:{}{}", &caps[1], &caps[2], &caps[3])
}

/// A hyphen glued to the first word only (`hyphen_spaced_latin`) is joined to the second, unless the second is a
/// conjunction or preposition that marks a suspended hyphen: «two- and three-year», «pré- et post-opératoire».
fn suspended_hyphen(caps: &Captures<'_>) -> String {
    const CONNECTIVES: [&str; 6] = ["and", "or", "to", "et", "ou", "à"];
    if CONNECTIVES.contains(&caps[2].to_lowercase().as_str()) {
        caps[0].to_owned()
    } else {
        format!("{}-{}", &caps[1], &caps[2])
    }
}

/// A blank line, which ends a paragraph: a line break, optional spaces or tabs, and another line break.
static BLANK_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n[ \t]*\n").expect("valid regex"));

/// Build the stateful replacer for the `quotes_unresolved` rule. It tracks the nesting depth: odd levels get
/// «ёлочки», even levels get „лапки“. Existing typographic quotes are passed through unchanged but update the depth.
fn quotes_replacer() -> StatefulReplacer {
    let mut depth = 0_usize;
    Box::new(move |caps: &Captures<'_>| {
        // Existing opening and closing quotes: keep them, adjust the depth.
        if caps.name("open").is_some() {
            depth += 1;
            return caps[0].to_owned();
        }
        if caps.name("close").is_some() {
            depth = depth.saturating_sub(1);
            return caps[0].to_owned();
        }
        // A straight quote. Its captured left context may itself be an opening quote, which must be counted.
        let pre = caps.name("pre").map(|m| m.as_str());
        if matches!(pre, Some("«" | "„")) {
            depth += 1;
        }
        match pre {
            // Preceded by a line start, a space, a bracket, or a dash: an opening quote one level deeper.
            Some(pre) => {
                depth += 1;
                let quote = if depth % 2 == 1 { '«' } else { '„' };
                format!("{pre}{quote}")
            }
            // Glued to the preceding text: a closing quote of the current level.
            None => {
                let quote = if depth > 0 && depth.is_multiple_of(2) { '“' } else { '»' };
                depth = depth.saturating_sub(1);
                quote.to_string()
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Marked;
    use crate::formats::Format;

    /// Run a single rule on a sample and return the text.
    fn run(id: &str, input: &str) -> String {
        let rule = rule_by_id(id).unwrap_or_else(|| panic!("no rule {id}"));
        let mut marked = Marked::new(input);
        // Each kind goes through its own entry point; ambiguous rules are run in the aggressive mode, so that the
        // sample shows the proposed replacement (the text holds each choice's default variant).
        for step in &rule.steps {
            match rule.kind {
                Kind::Replace => marked.apply(step, rule.class),
                Kind::Ambiguous => marked.propose(step, rule, true),
                Kind::Flag => marked.flag(step, rule),
                Kind::Protect => marked.protect(step),
                Kind::ProtectWord => marked.protect_word(step),
            };
        }
        marked.text().to_owned()
    }

    /// One sample per rule: (rule id, input, expected output).
    const CASES: &[(&str, &str, &str)] = &[
        ("trim_line_spaces", "  строка  \n\t\u{A0}ещё\t", "строка\nещё"),
        ("reset_special_spaces", "a\u{A0}b\u{202F}c\u{2009} d", "a b c d"),
        ("merge_spaces", "слова  и   пробелы\tи\tтаб", "слова и пробелы и таб"),
        ("collapse_blank_lines", "а\n\n\n\nб\n \n\t\nв\n\nг", "а\n\nб\n\nв\n\nг"),
        ("fix_dash_altgr", "слово —\u{A0}слово", "слово\u{A0}— слово"),
        (
            "ellipsis",
            "Ну.... и что... Ушла…и не вернулась?..Да Что...? Ну?... Ах!…",
            "Ну… и что… Ушла… и не вернулась?.. Да Что?.. Ну?.. Ах!..",
        ),
        ("compose_yo", "е\u{308}лка, Е\u{308}ж, и\u{306}од, Ко¨", "ёлка, Ёж, йод, Ко¨"),
        ("remove_soft_hyphens", "пере\u{AD}нос и пере¬нос, A¬", "перенос и перенос, A¬"),
        ("protect_latex", "$a - b$ \\cite{a-b} % x - y", "$a - b$ \\cite{a-b} % x - y"),
        ("protect_html", "<a title=\"a - b\">x</a> &amp;Б", "<a title=\"a - b\">x</a> &amp;Б"),
        ("protect_markdown", "- пункт\n```\na - b\n```", "- пункт\n```\na - b\n```"),
        ("protect_markdown_inline", "`a -- b` и [x](a--b)", "`a -- b` и [x](a--b)"),
        ("hyphen_nibud", "кто нибудь и что - нибудь", "кто-нибудь и что-нибудь"),
        ("hyphen_nibud", "кто-небудь, что небудь, КТО-НЕБУДЬ", "кто-нибудь, что-нибудь, КТО-НИБУДЬ"),
        ("hyphen_iz_za", "Из за угла, из - под стола, из под\nнего; изза", "Из-за угла, из-под стола, из-под\nнего; изза"),
        ("hyphen_iz_za", "по над рекой, по - за домом, по надписи, по заявке", "по-над рекой, по-за домом, по надписи, по заявке"),
        ("hyphen_taki", "всё таки, он-таки пришёл, Меня - таки позвали", "всё-таки, он таки пришёл, Меня таки позвали"),
        ("roman_range", "XIX - XX вв., XV—XVI века, но I - V и C-D", "XIX–XX вв., XV–XVI века, но I - V и C-D"),
        ("unit_powers", "5 м2, 10 км^2, 3 см3, но м23 и 2м2а", "5 м², 10 км², 3 см³, но м23 и 2м2а"),
        (
            "space_around_brackets",
            "оценка«отл.», «слово»бюджет, текст(см. выше)и студент(ка), f(x)\n1)Пункт",
            "оценка «отл.», «слово» бюджет, текст (см. выше) и студент(ка), f(x)\n1) Пункт",
        ),
        ("space_after_punct", "Всё.453-им, рис.3, но 1,5 и 12:30", "Всё. 453-им, рис. 3, но 1,5 и 12:30"),
        ("numeral_endings", "3-ья, 3-яя, 3-тьюю, 3-ее, 3-ии", "3-я, 3-я, 3-ю, 3-е, 3-и"),
        (
            "third_blunders",
            "третия, третею, третеей, третие, третьея, но третий, две трети, третей, третьею",
            "третья, третью, третьей, третье, третья, но третий, две трети, третей, третьею",
        ),
        ("nbsp_references", "в главе 3, том II, части 2, разделами 4", "в главе\u{A0}3, том\u{A0}II, части\u{A0}2, разделами\u{A0}4"),
        ("nbsp_abbreviations", "100 г.н.э., V в. н.э.", "100 г.\u{A0}н.\u{202F}э., V в.\u{A0}н.\u{202F}э."),
        ("hyphen_ka", "Пошли ка, гляди кась", "Пошли-ка, гляди-кась"),
        ("hyphen_de", "шлю де поклон", "шлю-де поклон"),
        ("protect_babel_quotes", "А.\",Б. и \"=то", "А.\",Б. и \"=то"),
        (
            "hyphen_koe",
            "кое кто, кое-о-чём, кое с кем, кой куда, на кой чёрт",
            "кое-кто, кое\u{A0}о\u{A0}чём, кое\u{A0}с кем, кой-куда, на кой чёрт",
        ),
        (
            "hyphen_one_sided",
            "когда- то, зачем -то, всё- таки, двух- и трёхкомнатные",
            "когда-то, зачем-то, всё-таки, двух-\u{A0}и трёхкомнатные",
        ),
        (
            "orphan_hyphen",
            "красно- белый, сине -зелёный, серо– голубой",
            "красно\u{A0}— белый, сине\u{A0}— зелёный, серо\u{A0}— голубой",
        ),
        ("hyphen_taki", "всё таки, Опять таки, он таки пришёл", "всё-таки, Опять-таки, он таки пришёл"),
        ("dash_between_letters", "чёрно—белый, что–то, Бойля—Мариотта", "чёрно-белый, что-то, Бойля—Мариотта"),
        ("number_range", "стр. 5-10, 1-2,3-4, тел. 555-35-35, 2024-12-05", "стр. 5–10, 1–2,3–4, тел. 555-35-35, 2024-12-05"),
        ("hyphen_to_libo", "Кто то пришёл, где либо там", "Кто-то пришёл, где-либо там"),
        ("hyphen_to_libo", "какими то, чьих либо", "какими-то, чьих-либо"),
        // Spaced hyphens around a particle are glued, but only after a pronoun: «ощущение - то ощущение» is a dash.
        (
            "hyphen_to_libo_spaced",
            "Кто - то пришёл, как -либо так, ощущение - то ощущение",
            "Кто-то пришёл, как-либо так, ощущение - то ощущение",
        ),
        ("keep_tabs", "a\tb\t\tc", "a\tb\t\tc"),
        ("quote_levels", "„такая «чудачная» вещь“ и «верно „да“»", "«такая „чудачная“ вещь» и «верно „да“»"),
        ("ellipsis_after_bracket", "Он (так)… ушёл, но (ну…)… и ()…", "Он (так…) ушёл, но (ну…)… и ()…"),
        (
            "nobr_ranges",
            "Стр. 55–67, XIX–XX вв., 1991–1999 гг.",
            "Стр. \u{E009}55–67\u{E00A}, \u{E009}XIX–XX\u{E00A} вв., \u{E009}1991–1999\u{E00A} гг.",
        ),
        (
            "hard_hyphen_numerals",
            "3-й и XX-го, но 10-летний и Т-34",
            "\u{E00B}3\u{E00D}й\u{E00C} и \u{E00B}XX\u{E00D}го\u{E00C}, но 10-летний и Т-34",
        ),
        ("hyphen_to_dash", "Я помню чудное мгновенье -\nПередо мной явилась ты, перене-\nсённый", "Я помню чудное мгновенье —\nПередо мной явилась ты, перене-\nсённый"),
        ("year_range", "в 1991 - 1999 годах", "в 1991–1999 годах"),
        // The additions after comparing with Spearance's typographer (typograf.ru).
        (
            "month_range",
            "в апреле-мае, ноября - декабря, Мая–июня; март - это месяц, мама-мае",
            "в апреле—мае, ноября—декабря, Мая—июня; март - это месяц, мама-мае",
        ),
        (
            "gost",
            "Гост 5773-90, гост р 52289–2004, ГОСТ ISO 9001-2011, ГОСТ 7.1-2003, ГОСТа",
            "ГОСТ\u{A0}5773\u{2011}90, ГОСТ\u{A0}Р\u{A0}52289\u{2011}2004, ГОСТ\u{A0}ISO\u{A0}9001\u{2011}2011, \
             ГОСТ\u{A0}7.1\u{2011}2003, ГОСТа",
        ),
        (
            "minus_in_formula",
            "5 - 3 = 2, x = 10-4, 7-2=5, 1,5–0,5 = 1, но стр. 5-10 и 5 - 9",
            "5 − 3 = 2, x = 10−4, 7−2=5, 1,5−0,5 = 1, но стр. 5-10 и 5 - 9",
        ),
        (
            "year_century_abbreviations",
            "1999–2001г.г., XIXв., V–VIвв до, XIV вв, XIX–XX в., 2019–2021 г., в 1991 г. г. Ленинград, глава V в книге",
            "1999–2001\u{A0}гг., XIX\u{A0}в., V–VI\u{A0}вв. до, XIV\u{A0}вв., XIX–XX\u{A0}вв., 2019–2021\u{A0}гг., \
             в 1991 г. г. Ленинград, глава V в книге",
        ),
        (
            "era_abbreviation",
            "в 5 г нэ, 5 г н.э было, IX в до н.э, 1453–1450 гг. до н. э., 5-м г. до нэ.",
            "в 5\u{A0}г.\u{A0}н.\u{202F}э., 5\u{A0}г.\u{A0}н.\u{202F}э. было, IX\u{A0}в. до\u{A0}н.\u{202F}э., \
             1453–1450\u{A0}гг. до\u{A0}н.\u{202F}э., 5-м\u{A0}г. до\u{A0}н.\u{202F}э.",
        ),
        (
            "money_abbreviations",
            "45тыс.долл., 64 млн.евро, 5млрд.руб., 3,65уе, 5 у.е, 2 тыс. у.е., уехал",
            "45тыс.\u{A0}долл., 64 млн\u{A0}евро, 5млрд\u{A0}руб., 3,65\u{A0}у.\u{202F}е., 5\u{A0}у.\u{202F}е., \
             2 тыс.\u{A0}у.\u{202F}е., уехал",
        ),
        (
            "etc_abbreviations",
            "и тд., и т.п.., в тч. и др, Иван и пр. и т. д.",
            "и т.\u{202F}д., и т.\u{202F}п., в т.\u{202F}ч. и др., Иван и пр. и т.\u{202F}д.",
        ),
        (
            "glued_units",
            "25мм, 4м³, 300dpi, 3,2ГГц, 350мА, 45вт, 60Ват, 2квт, 12,1в силы, 24В, 2,4А, 1990в., 5В класс, \
             д. 15в, 12А, 5мая, 3минуты",
            "25\u{A0}мм, 4\u{A0}м³, 300\u{A0}dpi, 3,2\u{A0}ГГц, 350\u{A0}мА, 45\u{A0}Вт, 60\u{A0}Вт, 2\u{A0}кВт, \
             12,1\u{A0}В силы, 24\u{A0}В, 2,4\u{A0}А, 1990в., 5В класс, д. 15в, 12А, 5мая, 3минуты",
        ),
        (
            "nbsp_company_forms",
            "ООО «Ромашка», ЗАО Альфа, ИП Иванов, НИИ \"Зелёный\", ПАО банк",
            "ООО\u{A0}«Ромашка», ЗАО\u{A0}Альфа, ИП\u{A0}Иванов, НИИ\u{A0}\"Зелёный\", ПАО банк",
        ),
        (
            "nobr_ip",
            "Адрес 127.0.0.1. Также 8.8.8.8 и 1.1.1.1, но не 24.08.2022, 300.1.1.1 и 1.2.3.4.5",
            "Адрес \u{E009}127.0.0.1\u{E00A}. Также \u{E009}8.8.8.8\u{E00A} и \u{E009}1.1.1.1\u{E00A}, \
             но не 24.08.2022, 300.1.1.1 и 1.2.3.4.5",
        ),
        (
            "hyphen_to_dash",
            "Он - врач.\n- Привет!\n–Да\n-то\nслово— слово и слово —слово, a − b, 5 − 3",
            "Он — врач.\n—\u{A0}Привет!\n—\u{A0}Да\n-то\nслово — слово и слово — слово, a — b, 5 − 3",
        ),
        ("english_quotes", "Он сказал “привет” и ”пока”", "Он сказал \"привет\" и \"пока\""),
        // The TeX opening quotes from LaTeX input (the marker U+E008) pair with ” like an English “.
        ("english_quotes", "Он сказал \u{E008}привет” и всё", "Он сказал \"привет\" и всё"),
        (
            "period_before_quote",
            "Он: «Привет.» Она: «Это др.» и «Конец.».",
            "Он: «Привет». Она: «Это др.» и «Конец».",
        ),
        ("period_before_quote", "оценка «отл.», язык «англ.», но «Конец.»", "оценка «отл.», язык «англ.», но «Конец»."),
        ("symbols", "(c) 2024, ( С ) 2025, (TM), +-5, -+ 3, --+--, +-", "© 2024, © 2025, ™, ±5, ±3, --+--, ±"),
        ("symbols", "+-", "±"),
        ("degrees", "Вода 100°С, мороз -5 ° c, жара 100 °F, угол 45°, 5°Сельсия", "Вода 100\u{202F}°C, мороз -5\u{202F}°C, жара 100\u{202F}°F, угол 45°, 5°Сельсия"),
        (
            "multiplication",
            "3x4, 10 х 20см, 2 * 3, 1,5Х2, 3x4x5, 3 × 4, но 0x1F, 0x10, SP2 x64",
            "3\u{202F}×\u{202F}4, 10\u{202F}×\u{202F}20см, 2\u{202F}×\u{202F}3, 1,5\u{202F}×\u{202F}2, \
             3\u{202F}×\u{202F}4\u{202F}×\u{202F}5, 3\u{202F}×\u{202F}4, но 0x1F, 0x10, SP2 x64",
        ),
        ("protect_urls", "https://ya.ru/a-b?x=1, www.ya.ru.", "https://ya.ru/a-b?x=1, www.ya.ru."),
        // `url_links` has no steps: the links appear on export (see the engine's tests).
        ("url_links", "https://ya.ru", "https://ya.ru"),
        (
            "phone_numbers",
            "+7(495)123–45–67, 8 800 555 35 35, +380 44 123 - 45 - 67, +38 (044) 1234567, +375 29 123-45-67, \
             8 (8452) 12-34-56, (044) 123 45 67, тел. 555–35–35",
            "+7\u{A0}(495)\u{A0}123-45-67, 8\u{A0}800\u{A0}555\u{A0}35\u{A0}35, +380\u{A0}44\u{A0}123-45-67, \
             +38\u{A0}(044)\u{A0}1234567, +375\u{A0}29\u{A0}123-45-67, 8\u{A0}(8452)\u{A0}12-34-56, \
             (044)\u{A0}123\u{A0}45\u{A0}67, тел. 555-35-35",
        ),
        ("hyphen_to_dash", "5 - 9, 5 — 9, 10 –20, но 5 − 3", "5–9, 5–9, 10–20, но 5 − 3"),
        (
            "thousands_separator",
            "5 100 рублей, 1 000 000 и 12 345,6; но 495 123 45 67, 5 100-метровых, 1999 200",
            "5\u{202F}100 рублей, 1\u{202F}000\u{202F}000 и 12\u{202F}345,6; но 495 123 45 67, 5 100-метровых, 1999 200",
        ),
        ("merge_mixed_spaces", "а\u{A0} б  \u{202F}в\u{2009}\u{2009}г д", "а\u{A0}б\u{202F}в\u{2009}г д"),
        ("apostrophe", "it´s и д`Артаньян", "it’s и д’Артаньян"),
        // Two alternatives ({} or a control space): even the aggressive mode applies neither; see the dedicated test.
        ("latex_command_space", "\\LaTeX is и \\noindent Текст", "\\LaTeX is и \\noindent Текст"),
        (
            "latex_space_before_label",
            "Раздел \\label{s1}, \\index{слово} и \\labelsep, % см. \\label{x}\n$a \\label{y}$",
            "Раздел\\label{s1},\\index{слово} и \\labelsep, % см. \\label{x}\n$a \\label{y}$",
        ),
        ("latex_space_before_footnote", "слово \\footnote{сноска} и \\footnotemark, {\\it курсив \\/}", "слово\\footnote{сноска} и\\footnotemark, {\\it курсив\\/}"),
        (
            "latex_display_dollars",
            "$$x+y$$ и $$\\$a$$, но \\$$5 и % $$z$$",
            "\\[x+y\\] и \\[\\$a\\], но \\$$5 и % $$z$$",
        ),
        (
            "single_quotes",
            "Это 'пример' и `второй' и `третий` и \u{E008}смешанный' и «внутри 'так'», 'Bill's book', д'Артаньян, \u{E008}пара”",
            "Это «пример» и «второй» и «третий» и «смешанный» и «внутри „так“», «Bill's book», д'Артаньян, \u{E008}пара”",
        ),
        ("space_around_brackets", "Это(пример (вложенный))и", "Это (пример (вложенный)) и"),
        ("space_around_brackets_tight", "текст(пример) и (пример)текст, f(x)", "текст (пример) и (пример) текст, f(x)"),
        (
            "nbsp_references",
            "рисунок \\ref{f1}, работу \\citep{a}, и \\ref{x}",
            "рисунок\u{A0}\\ref{f1}, работу\u{A0}\\citep{a}, и \\ref{x}",
        ),
        ("apostrophe", "rock'n'roll и O'Neil", "rock’n’roll и O’Neil"),
        ("quotes", "\"Он сказал: \"привет\" и ушёл\"", "«Он сказал: „привет“ и ушёл»"),
        (
            "quotes",
            "в отель \"Броненосец \"Потёмкин\" жив\" и\nв \"один\" и \"два\"\nотель \"Броненосец \"Потёмкин\"\n\"Он \"Потёмкин\"\"",
            "в отель «Броненосец „Потёмкин“ жив» и\nв «один» и «два»\nотель «Броненосец „Потёмкин“»\n«Он „Потёмкин“»",
        ),
        // Two quotes, one of them inches, stay unresolved; a lone pair on its line is a quotation whatever its spaces.
        ("quotes", "дисплей 5\" и \"цитата\nа \" б \" в", "дисплей 5\" и \"цитата\nа « б » в"),
        ("quotes_unresolved", "дисплей 5\" и \"цитата", "дисплей 5» и «цитата"),
        ("quotes", "<b>\"Жирно\"</b>", "<b>«Жирно»</b>"),
        ("dedupe_punct", "Да,, конечно;; ладно", "Да, конечно; ладно"),
        (
            "dedupe_punct",
            "Итак:: начнём; std::vector; «Ты придёшь?»? «Ура!»! «Ну…»… «Я приду!»?",
            "Итак: начнём; std::vector; «Ты придёшь?» «Ура!» «Ну…» «Я приду!»?",
        ),
        ("space_before_punct", "Привет , мир ! ( скобки ) « цитата »", "Привет, мир! (скобки) «цитата»"),
        (
            "space_after_punct",
            "Да,конечно!Нет:да. Ушёл.Пришёл в 12:30, \"Привет\",мир",
            "Да, конечно! Нет: да. Ушёл. Пришёл в 12:30, \"Привет\", мир",
        ),
        (
            "percent_thin_space",
            "69 %, 58% и рост %, 5 \\%",
            "69\u{202F}%, 58\u{202F}% и рост\u{202F}%, 5\u{202F}\\%",
        ),
        (
            "internet_lowercase",
            "Интернет есть. Нет в Интернете, но в\u{A0}Интернет-магазине",
            "Интернет есть. Нет в интернете, но в\u{A0}интернет-магазине",
        ),
        ("navernoe", "Наверное, да; наверное", "Наверно, да; наверно"),
        ("rubles", "5 р. и 10р., р. Волга", "5\u{A0}руб. и 10\u{A0}руб., р. Волга"),
        ("ruble_sign", "5 руб. и 10\u{A0}руб., руб.", "5\u{A0}₽ и 10\u{A0}₽, руб."),
        ("numeral_endings", "1-ый, 2-ой, 3-ий, 5-ая, 10ый", "1-й, 2-й, 3-й, 5-я, 10-й"),
        ("abbreviation_dots", "5 шт на складе, 3 млн. рублей", "5 шт. на складе, 3 млн рублей"),
        (
            "nbsp_short_words",
            "я и ты в доме, во сне, обо мне, б ещё",
            "я\u{A0}и\u{A0}ты в\u{A0}доме, во\u{A0}сне, обо\u{A0}мне, б ещё",
        ),
        (
            "nbsp_prepositions",
            "по дороге из-за угла, то есть кто-то пришёл, испытал то самое; раз так, то иди",
            "по\u{A0}дороге из-за\u{A0}угла, то\u{A0}есть кто-то пришёл, испытал то самое; раз так, то\u{A0}иди",
        ),
        ("nbsp_ne_ni", "не знаю, ни зги", "не\u{A0}знаю, ни\u{A0}зги"),
        ("nbsp_particles", "сказал бы, пришёл ли он же", "сказал\u{A0}бы, пришёл\u{A0}ли он\u{A0}же"),
        ("nbsp_dash", "Москва — столица\n— Да", "Москва\u{A0}— столица\n—\u{A0}Да"),
        (
            "nbsp_initials",
            "А. С. Пушкин, Толстой Л. Н., М. Горький и Чехов А.",
            "А.\u{202F}С.\u{202F}Пушкин, Толстой\u{A0}Л.\u{202F}Н., М.\u{202F}Горький и Чехов\u{A0}А.",
        ),
        (
            "nbsp_units",
            "5 кг, 10 мм, 3 см, 220 В, 2 мкм, 5 кВт, 4 ГБ, 10 мин и 1999 г., но 10Б и 5 мая; 5 кв. м, 2 куб.см, кв. км",
            "5\u{A0}кг, 10\u{A0}мм, 3\u{A0}см, 220\u{A0}В, 2\u{A0}мкм, 5\u{A0}кВт, 4\u{A0}ГБ, 10\u{A0}мин и 1999\u{A0}г., но 10Б и 5 мая; \
             5\u{A0}кв.\u{A0}м, 2\u{A0}куб.\u{A0}см, кв.\u{A0}км",
        ),
        ("nbsp_number_words", "5 раз, 3 млн и 10руб.", "5\u{A0}раз, 3\u{A0}млн и 10\u{A0}руб."),
        (
            "nbsp_dates",
            "к 2000 года, в 1990 году, в 1990–1999 гг. и XIX в., годовой",
            "к 2000\u{A0}года, в 1990\u{A0}году, в 1990–1999\u{A0}гг. и XIX\u{A0}в., годовой",
        ),
        (
            "nbsp_abbreviations",
            "т.е. и т. д., 100 н. э., н.э., с. г.",
            "т.\u{202F}е. и т.\u{202F}д., 100\u{A0}н.\u{202F}э., н.\u{202F}э., с.\u{202F}г.",
        ),
        (
            "nbsp_addresses",
            "ул.Ленина, д. 5, корп. 2, оф. 3, г. Москва",
            "ул.\u{A0}Ленина, д.\u{A0}5, корп.\u{A0}2, оф.\u{A0}3, г.\u{A0}Москва",
        ),
        ("nbsp_references", "см. выше, рис. 3, с. 15", "см.\u{A0}выше, рис.\u{A0}3, с.\u{A0}15"),
        ("nbsp_numero_signs", "№ 3, §5, дом # 5 и C#5\n# 1. Заголовок", "№\u{202F}3, §\u{202F}5, дом #\u{202F}5 и C#5\n# 1. Заголовок"),
        (
            "smileys_proposed",
            "Привет :) Как дела? Ура)) (см. (рис. 1)) и (да)) Внимание:(см. ниже) :-( :D Грусть(((",
            "Привет Как дела? Ура (см. (рис. 1)) и (да) Внимание:(см. ниже) Грусть",
        ),
        ("smileys_removed", "Ну ;) и (вот :)) и ладно)))", "Ну и (вот) и ладно"),
        (
            "math_signs",
            "a <= b, x>=5, y != z, p ~= 3, A -> B, B <-- C, <-->, a <=> b",
            "a\u{A0}≤ b, x\u{A0}≥ 5, y\u{A0}≠ z, p\u{A0}≈ 3, A\u{A0}→ B, B\u{A0}← C, <-->, a <=> b",
        ),
        ("bullet_lines", "* один\n*два\n**жирный** и * звезда", "• один\n*два\n**жирный** и * звезда"),
        ("primes", "5'30'' и 12'' и ``в 1995'' и 6''", "5′30″ и 12″ и ``в 1995'' и 6″"),
        (
            "fractions",
            "1/2 стакана, 3/4 часа, 1/3, 11/2, 1/2/2024, 2/7, 1,1/2, 1/2.5, 5/8.",
            "½ стакана, ¾ часа, ⅓, 11/2, 1/2/2024, 2/7, 1,1/2, 1/2.5, ⅝.",
        ),
        (
            "ampersand_spaces",
            "Smith&Wesson, AT&T, M&M’s, Johnson &Johnson, текст&nbsp;",
            "Smith & Wesson, AT&T, M&M’s, Johnson & Johnson, текст&nbsp;",
        ),
        (
            "comma_before_a_no",
            "Я пришёл а он ушёл, а она нет. Но всё же я но ты. Ток 5 А, ток а-ля, «да» а\u{A0}нет",
            "Я пришёл, а он ушёл, а она нет. Но всё же я, но ты. Ток 5 А, ток а-ля, «да», а\u{A0}нет",
        ),
        (
            "leftover_double_hyphens",
            "стр. 5--7, 10 -- 12, Бойля--Мариотта, слово--слово, слово-- дело, а--б--в, ---- и 5--слово",
            "стр. 5–7, 10–12, Бойля—Мариотта, слово\u{A0}— слово, слово\u{A0}— дело, а\u{A0}— б\u{A0}— в, ---- и 5--слово",
        ),
        // Only the sign changes; spaces are left to `nbsp_numero_signs`.
        ("hash_numero", "Дом #\u{202F}5 и C#5, (# 7), #5, #тег\n# 1. Заголовок", "Дом №\u{202F}5 и C#5, (№ 7), №5, #тег\n# 1. Заголовок"),
        (
            "currency_after_number",
            "$200, € 5 000, $1,5 млн, US$10, $1,000,000, 300 $, ¥7.",
            "200\u{A0}$, 5 000\u{A0}€, 1,5\u{A0}млн\u{A0}$, US$10, $1,000,000, 300 $, 7\u{A0}¥.",
        ),
        ("nbsp_currency", "300 $, 5€, 10  ₽", "300\u{A0}$, 5\u{A0}€, 10\u{A0}₽"),
        (
            "nbsp_function_words",
            "через лес, между нами, кое-что сделал, вне себя, или так; что он сказал",
            "через\u{A0}лес, между\u{A0}нами, кое-что сделал, вне\u{A0}себя, или\u{A0}так; что\u{A0}он\u{A0}сказал",
        ),
        ("nbsp_short_words", "в 1991 году и с 5 до 7", "в\u{A0}1991 году и\u{A0}с\u{A0}5 до 7"),
        ("homographs", "Замок на двери, за́мок и всё", "Замок на двери, за́мок и всё"),
        ("minus_sign", "Мороз -5 °C, (-3), 5-3, A-5, - 5 яблок, «-2»\n-7", "Мороз −5 °C, (−3), 5-3, A-5, - 5 яблок, «−2»\n−7"),
        (
            "long_numbers",
            "Индекс 119991, 1234567 рублей, 12345,67890, 1234, +79161234567, № 12345, 3,14159265, ГОСТ 12345-78.",
            "Индекс 119\u{202F}991, 1\u{202F}234\u{202F}567 рублей, 12\u{202F}345,678\u{202F}90, 1234, +79161234567, № 12345, \
             3,141\u{202F}592\u{202F}65, ГОСТ 12345-78.",
        ),
        ("nbsp_references", "тел. +7 495, тел.(495), тел.: нет, тов. Иванов, тов. по", "тел.\u{A0}+7 495, тел.\u{A0}(495), тел.: нет, тов.\u{A0}Иванов, тов. по"),
        ("exclamation_question", "Как!? Что?! Ну!!? Да!?\n!?", "Как?! Что?! Ну!!? Да?!\n?!"),
        ("double_numero", "№№ 5, 6 и §§ 3–4, № 7", "№ 5, 6 и § 3–4, № 7"),
        ("ellipsis_suspicious", "Ну.. ладно. Что.?", "Ну… ладно. Что?.."),
        ("mark_after_quote", "как «спаситель человечества»!", "как «спаситель человечества!»"),
        ("sentence_in_brackets", "Он ушёл. (Так было надо). Но (см. выше).", "Он ушёл. (Так было надо.) Но (см. выше)."),
        (
            "vy_capital",
            "Вы пришли. Я знаю Вас и Вашу семью, но Вашингтон далеко",
            "Вы пришли. Я знаю вас и вашу семью, но Вашингтон далеко",
        ),
        ("year_abbreviation", "в 1990\u{A0}году и 2000 год, но 5 лет", "в 1990\u{A0}г. и 2000\u{A0}г., но 5 лет"),
        // A number between two words has two ways to be tied, so even the aggressive mode applies neither; a number
        // after punctuation or at the line start can only be tied forward, and is.
        ("bind_numbers", "получил 5 яблок и 3\u{A0}кг", "получил 5 яблок и 3\u{A0}кг"),
        ("bind_numbers", "Глава 5 начинается тут; 7 гномов", "Глава 5 начинается тут; 7\u{A0}гномов"),
        ("letters_for_digits", "в 2О24 году, З0 км, СО2 и O больше", "в 2024 году, 30 км, СО2 и 0 больше"),
        ("nbsp_space_combo", "слово и «цитата\u{A0}» (да\u{A0})", "слово и «цитата» (да)"),
        (
            "protect_latex_math",
            "$a$ \\(b\\) \\[c\\] $$d$$ \\begin{align*}e\\end{align*} \\$ \\verb|$| % $",
            "$a$ \\(b\\) \\[c\\] $$d$$ \\begin{align*}e\\end{align*} \\$ \\verb|$| % $",
        ),
        ("protect_latex_comments", "5 \\% и \\verb|%| % комментарий", "5 \\% и \\verb|%| % комментарий"),
        ("latex_skipped", "Он сказал: «<…> и <...> всё»", "Он сказал: «\u{E007} и \u{E007} всё»"),
        ("dash_dialogue", "— Привет\n—\u{A0}Да", "\u{E001}Привет\n\u{E001}Да"),
        ("dash_russian", "Москва\u{A0}— столица, а он — врач", "Москва\u{E000}столица, а он\u{E000}врач"),
        ("dash_joint", "закон Бойля—Мариотта", "закон Бойля\u{E002}Мариотта"),
        ("ellipsis_macros", "Что?.. Ну!.. Так...", "Что\u{E004} Ну\u{E005} Так\u{E003}"),
        ("ellipsis_unicode_macro", "Так … и…", "Так\u{E003} и\u{E003}"),
        (
            "latex_hyphens",
            "северо-западно-восточный, кто-то, кто-нибудь, из-за, кое-кто, ей-богу, Жан-Жак, чёрно—белый, Жан–Жак",
            "северо\u{E006}западно\u{E006}восточный, кто\u{E006}то, кто\u{E006}нибудь, из-за, кое-кто, ей-богу, Жан-Жак, \
             чёрно\u{E006}белый, Жан-Жак",
        ),
        // The English, Latin-script, and LaTeX rules after ChkTeX Rules 4–8, 12, 13, 23, 28, 38.
        (
            "latex_dotless_accents",
            "na\\\"ive, \\^{i}le, \\u i, \\v{j}, na\\\"{\\i}ve, \\\\\"i, $\\\"i$",
            "na\\\"{\\i}ve, \\^{\\i}le, \\u{\\i}, \\v{\\j}, na\\\"{\\i}ve, \\\\\"i, $\\\"i$",
        ),
        (
            "latex_italic_correction",
            "{\\it word} and {\\it more\\/}, then \\textit{x}\\/ y and {\\sl a\\/\\/} b, {\\it end}.",
            "{\\it word\\/} and {\\it more}, then \\textit{x} y and {\\sl a\\/} b, {\\it end}.",
        ),
        // Two ways to part the characters: with several alternatives the original stays until the user chooses.
        ("latex_triple_quotes", "\u{E008}`Yes' he said”'", "\u{E008}`Yes' he said”'"),
        (
            "dash_british",
            "word - word, a -- b --- c, word — word, x—y, pages 5 - 9, end -\nnext",
            "word\u{A0}– word, a\u{A0}– b\u{A0}– c, word\u{A0}– word, x\u{A0}– y, pages 5–9, end\u{A0}–\nnext",
        ),
        (
            "dash_american",
            "word - word, a -- b --- c, word – word, x—y, pages 5 - 9, 1453--1460, end -\nnext",
            "word—word, a—b—c, word—word, x—y, pages 5–9, 1453–1460, end—\nnext",
        ),
        (
            "nested_quotes_space",
            "“‘Yes,’ he said” and ‘“No”’ and “the boys’”",
            "“\u{202F}‘Yes,’ he said” and ‘\u{202F}“No”\u{202F}’ and “the boys’\u{202F}”",
        ),
        ("quote_punct_american", "“word”. “a”, 5\". \"b\".", "“word.” “a,” 5\". \"b.\""),
        ("quote_punct_british", "‘word,’ and “end.”", "‘word’, and “end”."),
        (
            "sentence_spacing",
            "Done.   Next one! “Quoted.” Then Mr. Smith left. J. R. R. Tolkien wrote e.g. Hobbits... Maybe. Etc. etc. \
             The end. 3 cats.",
            "Done.\u{E00E}Next one!\u{E00E}“Quoted.”\u{E00E}Then Mr. Smith left.\u{E00E}J. R. R. Tolkien wrote e.g. \
             Hobbits... Maybe.\u{E00E}Etc. etc. The end. 3 cats.",
        ),
        (
            "latex_sentence_capital",
            "by NASA. The end of WWII! Then U.S. Army. Fine.",
            "by NASA\u{E00F}. The end of WWII\u{E00F}! Then U.S. Army. Fine.",
        ),
        (
            "latex_interword_space",
            "Mr. Smith and Dr. Who, e.g. the cat, see Fig. 3 and pp. 5–7, etc. and so on, vs. them, Mr. and Mrs. Jones.",
            "Mr.\u{A0}Smith and Dr.\u{A0}Who, e.g.\u{E010}the cat, see Fig.\u{A0}3 and pp.\u{A0}5–7, etc.\u{E010}and so on, \
             vs.\u{E010}them, Mr.\u{E010}and Mrs.\u{A0}Jones.",
        ),
        // REC-028: English, French, and Ukrainian rules, and the Latin and Ukrainian samples of the widened ones.
        ("english_single_quotes", "He said 'magic’ in the '90s, rock 'n’ roll. 'Yes.'", "He said ‘magic’ in the ’90s, rock ’n’ roll. ‘Yes.’"),
        ("quotes_british", "He said \"a \"b\" c\".", "He said ‘a “b” c’."),
        ("quotes_american", "He said \"a \"b\" c\".", "He said “a ‘b’ c”."),
        ("quote_levels_british", "He said “a ‘b’ c”, don’t.", "He said ‘a “b” c’, don’t."),
        ("quote_levels_american", "He said ‘a “b” c’, the ’90s.", "He said “a ‘b’ c”, the ’90s."),
        ("french_quotes", "Il dit \"a \"b\" c\" et “d”.", "Il dit «a “b” c» et «d»."),
        ("space_before_punct_english", "word , ( so ) and “ yes ” .NET, youth ,fervour", "word, (so) and “yes” .NET, youth, fervour"),
        ("percent_english", "69 % and 5\u{A0}%", "69% and 5%"),
        (
            "french_punct_spaces",
            "Quoi? Oui ; «mot» : fin , et . 12:30 page?id=1, jeunesse ,fougue, &quot; 23: 58",
            "Quoi\u{202F}? Oui\u{202F}; «\u{A0}mot\u{A0}»\u{A0}: fin, et. 12:30 page?id=1, jeunesse, fougue, &quot; 23: 58",
        ),
        ("etc_ellipsis", "a, b, etc... and c etc…", "a, b, etc. and c etc."),
        (
            "hyphen_spaced_latin",
            "a so- called giant, a well -known reason, self - made, two- and three-year",
            "a so-called giant, a well-known reason, self-made, two- and three-year",
        ),
        (
            "hyphen_spaced_latin",
            "une demi - heure, un sous -marin, l’arrière- pays, lui - même, pré- et post-opératoire",
            "une demi-heure, un sous-marin, l’arrière-pays, lui-même, pré- et post-opératoire",
        ),
        ("english_ordinals", "6-th time, 21th, 12nd, 3rd, 101st, 111th", "6th time, 21st, 12th, 3rd, 101st, 111th"),
        ("french_ordinals", "1ère, 2ème, 3è, XIXème, 1ier, 1ème, 5-ième, 13-ièmes", "1re, 2e, 3e, XIXe, 1er, 1ème, 5e, 13es"),
        ("etc_abbreviations_uk", "і тд. та ін і т.ін", "і т.\u{202F}д. та ін. і т.\u{202F}ін."),
        ("french_abbreviations", "c.a.d. Mme. Hugo, c-à-d", "c.-à-d. Mme Hugo, c.-à-d."),
        ("title_stops_british", "Mr. Smith and Dr. Jones. Dr.", "Mr Smith and Dr Jones. Dr."),
        ("title_stops_american", "Mr Smith and Dr Jones", "Mr. Smith and Dr. Jones"),
        ("hyphen_compounds_uk", "з за рогу, із під столу, хто небудь, з ким небудь, все таки", "з-за рогу, із-під столу, хто-небудь, з ким-небудь, все-таки"),
        ("nbsp_prepositions_uk", "від села та він", "від\u{A0}села та\u{A0}він"),
        (
            "nbsp_abbreviations_uk",
            "у 1999р. XIX ст. і т.ін. до н. е. див. вище, рис. 3, стор.21, 30 жовтня, до\u{A0}н. е.",
            "у 1999\u{A0}р. XIX\u{A0}ст. і т.\u{202F}ін. до\u{A0}н.\u{202F}е. див.\u{A0}вище, рис.\u{A0}3, стор.\u{A0}21, 30\u{A0}жовтня, до\u{A0}н.\u{202F}е.",
        ),
        (
            "nbsp_initials_latin",
            "J. R. R. Tolkien and D. E. Knuth, B.C. I was",
            "J.\u{202F}R.\u{202F}R.\u{A0}Tolkien and D.\u{202F}E.\u{A0}Knuth, B.C. I was",
        ),
        ("nbsp_units_latin", "5 kg, 600dpi, 14 h, the 1990s, 3D", "5\u{A0}kg, 600\u{A0}dpi, 14\u{A0}h, the 1990s, 3D"),
        (
            "nbsp_english",
            "Mr Smith, Chapter 12, p. 21, p.34, © 2026, Henry VIII, then I went, 1 l. A pressure",
            "Mr\u{A0}Smith, Chapter\u{A0}12, p.\u{A0}21, p.\u{A0}34, ©\u{A0}2026, Henry\u{A0}VIII, then I went, 1 l. A pressure",
        ),
        (
            "nbsp_french",
            "M. Dupont, Mme Hugo, fig. 3, p.15, t. VII, 23 novembre 1990, XIXe siècle, 14 h 30, Louis XIV",
            "M.\u{A0}Dupont, Mme\u{A0}Hugo, fig.\u{A0}3, p.\u{A0}15, t.\u{A0}VII, 23\u{A0}novembre\u{A0}1990, XIXe\u{A0}siècle, 14\u{A0}h\u{A0}30, Louis\u{A0}XIV",
        ),
        ("english_closed_compounds", "Some one told any body some where; no one knows", "Someone told anybody somewhere; no one knows"),
        ("space_after_punct", "sentence,written Screws:the end fig.2 name?Yes слово,їжак", "sentence, written Screws: the end fig. 2 name? Yes слово, їжак"),
        ("space_around_brackets", "layer(a strange thing)was", "layer (a strange thing) was"),
        ("space_around_brackets_tight", "text(example)", "text (example)"),
        ("unit_powers", "5 m2 and 2 cm^3", "5 m² and 2 cm³"),
        ("dash_british", "word—word, a—b", "word\u{A0}– word, a\u{A0}– b"),
        ("nbsp_short_words", "в лісі у хаті", "в\u{A0}лісі у\u{A0}хаті"),
        ("nbsp_short_words", "прислів’я з пам’яті, и в лесу", "прислів’я з пам’яті, и\u{A0}в\u{A0}лесу"),
        ("nbsp_prepositions_uk", "з тобою і він, 3-й раз", "з\u{A0}тобою і\u{A0}він, 3-й раз"),
        ("nbsp_ne_ni", "ні слова", "ні\u{A0}слова"),
        ("nbsp_particles", "він би пішов", "він\u{A0}би пішов"),
    ];

    /// Flagging rules: (rule id, text, the flagged fragments in order). The texts include innocent look-alikes that
    /// must not be flagged («хлеб», «застрахую», «Богдан», the range «5–10», the list marker «1)»).
    const FLAG_CASES: &[(&str, &str, &[&str])] = &[
        ("obscenities", "Хлеб, застрахую, небо, хуёвый день, ёб твою", &["хуёвый", "ёб"]),
        ("religious_words", "Бог знает, господа, Господи, богатый Богдан", &["Бог", "господа", "Господи"]),
        ("brand_names", "в Инстаграме и Фейсбуке", &["Инстаграме", "Фейсбуке"]),
        ("roman_numerals", "XIX век и I том, но не Xbox", &["XIX", "I"]),
        ("abbreviations_flag", "ГОСТа и СССР, но не А. или Я", &["ГОСТа", "СССР"]),
        ("capital_mid_sentence", "Я видел Ивана. Потом, Пётр: Нет", &["Ивана", "Пётр"]),
        ("triple_letters", "Ааа, длинношеее и шшшипение, ммм", &["длинношеее", "шшшипение", "ммм"]),
        ("repeated_marks", "Что?! Ура!!! Да?? Нет!!", &["??", "!!"]),
        ("missing_space_flag", "привет,world и 12:30", &[",w"]),
        ("quote_nesting", "«Книга «Война»» и „так“ и «верно „да“» и ”это”", &["«", "„", "”", "”"]),
        ("quote_nesting", "«верно» и \u{E008}одинокая", &["\u{E008}"]),
        // A crossing «[ … )» leaves «[» unclosed; list markers, an escaped brace, and a smiley are no brackets.
        ("unpaired_brackets", "Текст (без конца\n1) пункт\nа) пункт\n(норма), [квадратная) и {фигурная} и \\{ и :) и ]", &["[", "]"]),
        // A formula open at a blank line, a solo closing switch, one open at the end; escapes are no switches.
        ("latex_unclosed_math", "$a$ и $b\n\nи \\(c\\) и \\) и \\$5 и \\\\[2mm] и $$d$$ и % $\n\\[e", &["$", "\\)", "\\["]),
        (
            "unpaired_environments",
            "\\begin{itemize}\\item а\\end{itemize} \\begin{a}\\begin{b}\\end{a} \\end{c} % \\begin{x}\n\\verb|\\end{y}| \
             \\begin{verbatim}\\end{z}\\end{verbatim} \\begin{q}",
            &["\\begin{b}", "\\end{c}", "\\begin{q}"],
        ),
        ("odd_dashes", "5–10, Москва–Петербург, −5, a − b, ‒", &["–", "−", "‒"]),
        ("hanging_at_line_end", "перене-\nсённый «\nтекст", &["-", "«"]),
        ("lone_numbering", "Пункты 1) первый 2) второй", &["1)", "2)"]),
        ("line_start_lowercase", "Строка\nпродолжение\n, запятая", &["п", ","]),
        ("double_asterisk", "**жирный** и * *", &["**", "**", "* *"]),
        ("slash", "и/или и 1/2", &["и/или", "1/2"]),
        ("mixed_scripts", "киpиллица и Kиев, но iPhone и PDF-файл", &["киpиллица", "Kиев"]),
        ("double_hyphen", "слово--слово и ---- рамка, но «—» нет", &["--", "----"]),
        // The second particle of a kind in one sentence; «то ли», hyphenated «-то»-like forms, and a new sentence reset.
        ("repeated_particles", "Я б испекла бы пирог, ну же, ну же! То ли да, то ли нет. Бы-ло бы", &["бы", "же"]),
        (
            "dash_before_particle",
            "как — то, кто\u{E000}нибудь, Где–либо, но ощущение — то",
            &["как — то", "кто\u{E000}нибудь", "Где–либо"],
        ),
        ("time_or_date", "В 23.01 или 9.05, но 12.30, 1.5, 23.01.2024, 25.11 и 3.14159", &["23.01", "9.05"]),
        // What `leftover_double_hyphens` leaves: a frame and a hyphen pair between a number and a word.
        ("double_hyphen", "5--слово и ----", &["--", "----"]),
        ("nbsp_chains", "и\u{A0}не\u{A0}в\u{A0}доме, но\u{A0}в\u{A0}саду", &["и\u{A0}не\u{A0}в\u{A0}доме"]),
        (
            "repeated_words",
            "Я я думаю, что что-то не не так. В в\nдоме «Так так»; слово.\n\nСлово, кто-то кто-то, да\n\nда",
            &["я", "не", "в", "так", "кто-то"],
        ),
        (
            "spaced_numbers",
            "5 7-метровых шпал, 3 100-метровых, 2024 2025, но 5\u{202F}100 рублей, 10 км и 123\u{A0}45",
            &["5 7", "3 100-метровых", "2024 2025"],
        ),
        ("ruble_sign_latex", "Цена 5\u{A0}₽", &["₽"]),
        ("unusual_chars", "Обычный текст ☺ и ¨, «ёлочки» — №\u{A0}5", &["☺", "¨"]),
        ("triple_letters", "woooden III and AAA", &["woooden"]),
        (
            "spelling_ize_british",
            "We realized the organization of a capsize, seized a prize of oversized maize; Realize.",
            &["realized", "organization", "Realize"],
        ),
        (
            "spelling_ise_american",
            "We realised the organisation of paradise, advised, exercised, promised, likewise; noise, criticise rising, Advertising.",
            &["realised", "organisation", "criticise"],
        ),
    ];

    /// The fragments a flagging rule marks in a text.
    fn flagged(id: &str, input: &str) -> Vec<String> {
        let rule = rule_by_id(id).unwrap_or_else(|| panic!("no rule {id}"));
        let mut marked = Marked::new(input);
        for step in &rule.steps {
            marked.flag(step, rule);
        }
        assert_eq!(marked.text(), input, "a flag must not change the text");
        marked.choices().iter().map(|c| c.variants[0].clone()).collect()
    }

    #[test]
    fn flags_mark_exactly_the_expected_fragments() {
        for (id, input, expected) in FLAG_CASES {
            assert_eq!(rule_by_id(id).unwrap().kind, Kind::Flag, "rule {id}");
            assert_eq!(flagged(id, input), *expected, "rule {id}");
        }
    }

    /// A homograph becomes a choice with one variant per stress, written with the capitals of the text; the dictionary
    /// fills in vowel stresses where it knows fewer than two, and a settled word is left alone.
    #[test]
    fn homographs_offer_every_stress() {
        let rule = rule_by_id("homographs").unwrap();
        let mut marked = Marked::new("Замок на замке; за́мок; всё");
        marked.propose(&rule.steps[0], rule, true);
        let choices = marked.choices();
        assert_eq!(choices[0].variants, ["Замок", "За́мок", "Замо́к"]);
        assert_eq!(choices[0].chosen, 0, "several stresses: nothing is applied by default");
        assert!(choices.iter().all(|c| !c.variants[0].contains('\u{301}') && c.variants[0] != "всё"));
        marked.choose(0, 2);
        assert!(marked.export(Format::Plain, Format::Plain).starts_with("Замо́к"));
        assert!(marked.export(Format::Latex, Format::Plain).starts_with("Зам\\'{о}к"));
        let parsed = parse_homographs("# comment\nадов\tа́дов\nна пару\tна па́ру\nвот\nАвгуста\tа́вгуста\nавгуста\tавгу́ста\n");
        assert_eq!(parsed["адов"], ["а́дов", "адо́в"]);
        assert_eq!(parsed["августа"], ["а́вгуста", "авгу́ста"]);
        assert!(!parsed.contains_key("вот") && !parsed.contains_key("на пару"));
        assert!(HOMOGRAPHS.len() > 1500);
    }

    /// HTML tags between two equal words do not hide the repetition, whereas a protected word between them breaks it.
    #[test]
    fn repeated_words_see_through_markup_but_not_through_protected_words() {
        let mut marked = Marked::new("слово <b>слово</b> и <i>и</i>; см https://см.рф см");
        for id in ["protect_html", "protect_urls"] {
            let rule = rule_by_id(id).unwrap();
            for step in &rule.steps {
                match rule.kind {
                    Kind::ProtectWord => marked.protect_word(step),
                    _ => marked.protect(step),
                };
            }
        }
        let rule = rule_by_id("repeated_words").unwrap();
        for step in &rule.steps {
            marked.flag(step, rule);
        }
        let flagged: Vec<_> = marked.choices().iter().map(|c| c.variants[0].as_str()).collect();
        assert_eq!(flagged, ["слово", "и"]);
    }

    #[test]
    fn every_rule_belongs_to_a_listed_group() {
        for rule in RULES.iter() {
            assert!(GROUPS.contains(&rule.group), "rule {} has an unlisted group", rule.id);
        }
    }

    #[test]
    fn question_mark_after_quote_is_only_offered() {
        // The example from book-strict.txt: here «!» belongs to the whole sentence, so the text must stay as it is
        // in the cautious mode, while the place is offered as a choice.
        let rule = rule_by_id("mark_after_quote").unwrap();
        let text = "Он позиционировал себя как «спаситель человечества»!";
        let mut marked = Marked::new(text);
        assert_eq!(marked.propose(&rule.steps[0], rule, false), 1);
        assert_eq!(marked.text(), text);
        assert_eq!(marked.choices()[0].variants, ["человечества»!".to_owned(), "человечества!»".to_owned()]);
    }

    #[test]
    fn omission_in_quotation_is_offered_not_replaced() {
        // «<…>» stays as it is until the user chooses `\skipped{}`, which only LaTeX output distinguishes.
        let rule = rule_by_id("latex_skipped").unwrap();
        assert_eq!((rule.kind, rule.presets), (Kind::Ambiguous, STRICT_ONLY));
        let mut marked = Marked::new("«Он <...> ушёл»");
        assert_eq!(marked.propose(&rule.steps[0], rule, false), 1);
        assert_eq!(marked.text(), "«Он <...> ушёл»");
        marked.choose(0, 1);
        assert_eq!(marked.export(crate::formats::Format::Latex, crate::formats::Format::Latex), "«Он \\skipped{} ушёл»");
        assert_eq!(marked.export(crate::formats::Format::Plain, crate::formats::Format::Plain), "«Он <...> ушёл»");
    }

    #[test]
    fn latex_protection_keeps_formulae_commands_and_comments() {
        let math = rule_by_id("protect_latex_math").unwrap();
        let comments = rule_by_id("protect_latex_comments").unwrap();
        let rule = rule_by_id("protect_latex").unwrap();
        let text = "$$x - y$$ \\[a - b\\] \\(c - d\\) \\begin{equation}e - f\\end{equation} \\$5 - 6\\$ $g - h$ \
                    \\ref{s-1} \\textbf{и - так} % к - ом\n5\\% - конец";
        let mut marked = Marked::new(text);
        marked.protect_word(&math.steps[0]);
        marked.protect(&comments.steps[0]);
        marked.protect_word(&rule.steps[0]);
        marked.apply(&tpl(r"(\S) - ", "${1} — "), ChangeClass::Punct);
        assert_eq!(
            marked.text(),
            "$$x - y$$ \\[a - b\\] \\(c - d\\) \\begin{equation}e - f\\end{equation} \\$5 — 6\\$ $g - h$ \
             \\ref{s-1} \\textbf{и — так} % к - ом\n5\\% — конец"
        );
    }

    /// Both ways of tying an unbound number are offered, the next word first; a number at the start of a line or
    /// after a bracket has only one way and falls to the second step.
    #[test]
    fn unbound_number_offers_both_neighbours() {
        let rule = rule_by_id("bind_numbers").unwrap();
        let mut marked = Marked::new("Глава 5 начинается");
        for step in &rule.steps {
            marked.propose(step, rule, false);
        }
        assert_eq!(marked.text(), "Глава 5 начинается", "the cautious mode keeps the text");
        assert_eq!(marked.choices()[0].variants[1..], ["Глава 5\u{A0}начинается", "Глава\u{A0}5 начинается"]);
        marked.choose(0, 2);
        assert_eq!(marked.export(Format::Plain, Format::Plain), "Глава\u{A0}5 начинается");
    }

    /// The names typed in «LaTeX: не трогать окружения»: separators are commas, semicolons, and spaces; invalid names
    /// are dropped; a plain name also covers its starred form, a starred one only itself.
    #[test]
    fn latex_environments_are_protected_by_name() {
        assert!(latex_environments_step("").is_none());
        assert!(latex_environments_step(" , 1tab; ta-ble ").is_none());
        let step = latex_environments_step("tabular; align*, @x").unwrap();
        let matches: Vec<&str> = step
            .re
            .find_iter(r"\begin{tabular*}a\end{tabular*} \begin{align}b\end{align} \begin{align*}c\end{align*}")
            .map(|m| m.as_str())
            .collect();
        assert_eq!(matches, [r"\begin{tabular*}a\end{tabular*}", r"\begin{align*}c\end{align*}"]);
        // In a run, a protected table is left alone while the text around it is typographed.
        let mut marked = Marked::new("а - б \\begin{tabular}x - y\\end{tabular}");
        marked.protect(&step);
        marked.apply(&tpl(r"(\S) - ", "${1} — "), ChangeClass::Punct);
        assert_eq!(marked.text(), "а — б \\begin{tabular}x - y\\end{tabular}");
    }

    /// Brackets are paired over the whole text: protected bytes are not looked at, a crossing pair leaves both of its
    /// inner brackets alone, and a list marker after a space counts only when it would otherwise be solo.
    #[test]
    fn brackets_are_paired_over_the_whole_text() {
        let lone = |text: &str| {
            let mut v: Vec<usize> = unmatched_brackets(text, |_| false).into_iter().collect();
            v.sort_unstable();
            v.into_iter().map(|i| text[i..].chars().next().unwrap()).collect::<String>()
        };
        assert_eq!(lone("[a (b] слово)"), "()");
        // «c)» after a space looks like a list marker «в)», so a solo one is let go.
        assert_eq!(lone("[a (b] c)"), "(");
        assert_eq!(lone("(см.\nрис. 1) и пункты 1) и 2)"), "");
        assert_eq!(lone("(а\n1) пункт"), "(");
        assert_eq!(lone("{a [b} c"), "[");
        assert_eq!(lone(":-) и ;( и =)"), "");
        // A formula «$(a$» is protected: its bracket is not seen, so the closing one is solo.
        let protected: HashSet<usize> = HashSet::from_iter(0..4);
        assert_eq!(unmatched_brackets("$(a$ слово)", |i| protected.contains(&i)), HashSet::from(["$(a$ слово".len()]));
    }

    /// The pairing of environments in a whole LaTeX run: an unclosed one is flagged before the protections run, and
    /// the export leaves it exactly as it was.
    #[test]
    fn unpaired_environments_are_flagged_in_latex() {
        let mut settings = crate::settings::Settings {
            input_format: Format::Latex,
            output_format: Format::Latex,
            ..crate::settings::Settings::default()
        };
        settings.apply_preset("strict");
        settings.sync_auto_rules();
        let src = "\\begin{itemize}\n\\item \\textbf{жирный\n\\begin{equation}x\\end{equation}";
        let out = crate::engine::typograph(src, &settings);
        let titles: Vec<&str> = out.marked.choices().iter().map(|c| c.title).collect();
        assert!(titles.contains(&"Непарное окружение \\begin…\\end"), "{titles:?}");
        assert!(titles.contains(&"Непарная скобка"), "{titles:?}");
        assert_eq!(out.marked.export(Format::Latex, Format::Latex), src);
    }

    /// ChkTeX Rule 1: the swallowed space after a command is offered as `{}` or `\ `; silent commands, a line break
    /// `\\` before a word, comments, verbatim text, and formulae are left alone.
    #[test]
    fn swallowed_space_after_a_command_is_offered() {
        let rule = rule_by_id("latex_command_space").unwrap();
        let text = "\\LaTeX is и \\noindent Текст, \\\\Текст, $\\alpha x$, \\verb|\\TeX и| и % \\TeX и\n\\TeX и";
        let mut marked = Marked::new(text);
        assert_eq!(marked.propose(&rule.steps[0], rule, true), 2);
        assert_eq!(marked.text(), text, "two alternatives: nothing is applied by default");
        marked.choose(0, 1);
        marked.choose(1, 2);
        assert_eq!(
            marked.export(Format::Latex, Format::Latex),
            text.replacen("\\LaTeX is", "\\LaTeX{} is", 1).replace("\n\\TeX и", "\n\\TeX\\ и")
        );
    }

    /// ChkTeX Rules 16, 24, 42, 45 in a whole LaTeX run, and nothing of the kind for plain text, where the group is
    /// inert.
    #[test]
    fn latex_syntax_checks_run_on_latex_input_only() {
        let text = "Раздел \\label{s1} и слово \\footnote{сноска}.\n$$x+y$$ и $b";
        let titles = |input: Format| {
            let mut settings = crate::settings::Settings { input_format: input, output_format: input, ..Default::default() };
            settings.apply_preset("proof");
            settings.sync_auto_rules();
            let out = crate::engine::typograph(text, &settings);
            out.marked.choices().iter().map(|c| c.rule_id).collect::<Vec<_>>()
        };
        let latex = titles(Format::Latex);
        for id in ["latex_space_before_label", "latex_space_before_footnote", "latex_display_dollars", "latex_unclosed_math"] {
            assert!(latex.contains(&id), "{id} in {latex:?}");
        }
        assert!(titles(Format::Plain).iter().all(|id| !id.starts_with("latex_")));
    }

    /// A formula or a reference is never bound to the dash after it: babel's «"---» places its own spaces, so
    /// «$x$~"---» would be wrong. A preposition before a formula is still bound to it, as to any word («и~$y$»).
    #[test]
    fn formulae_are_not_bound_to_a_dash() {
        let text = "Пусть $x$ — это, \\(y\\) - то, \\ref{a} — это, и $y$ — тоже.";
        for preset in ["spaces", "punct", "proof", "strict", "paranoia"] {
            let mut settings =
                crate::settings::Settings { input_format: Format::Latex, output_format: Format::Latex, ..Default::default() };
            settings.apply_preset(preset);
            settings.sync_auto_rules();
            let out = crate::engine::typograph(text, &settings).marked.export(Format::Latex, Format::Latex);
            assert!(!out.contains("$~") && !out.contains(")~\"") && !out.contains("}~"), "{preset}: {out}");
            assert!(out.contains("$x$ \"--- это") && out.contains("и~$y$"), "{preset}: {out}");
        }
    }

    /// The extended rules from the comparison with Spearance's typographer, one by one, and the whole pipeline on
    /// his sample lines in all three output formats.
    #[test]
    fn spearance_gaps_are_filled() {
        // Rules extended rather than added: each new branch runs once.
        assert_eq!(run("roman_range", "XX-XXIв., XIV-XIвв до"), "XX–XXIв., XIV–XIвв до");
        assert_eq!(run("hyphen_taki", "все таки ушёл"), "все-таки ушёл");
        assert_eq!(run("nbsp_number_words", "45долл., 5 евро, 3 грн"), "45\u{A0}долл., 5\u{A0}евро, 3\u{A0}грн");
        assert_eq!(run("nbsp_units", "600 lpi, 72 ppi"), "600\u{A0}lpi, 72\u{A0}ppi");
        let ps = run("nbsp_abbreviations", "P.S. привет, P. P. S текст");
        assert_eq!(ps, "P.\u{202F}S. привет, P.\u{202F}P.\u{202F}S. текст");
        assert_eq!(run("nbsp_numero_signs", "§IV и § XXIII, но §Ivan"), "§\u{202F}IV и §\u{202F}XXIII, но §Ivan");
        // A time range is unbreakable as a whole, not between the minutes of one time and the hours of the other.
        assert_eq!(
            run("nobr_ranges", "с 11:30–13:00 и 9:30:15–10:00"),
            "с \u{E009}11:30–13:00\u{E00A} и \u{E009}9:30:15–10:00\u{E00A}"
        );
        // The whole pipeline: the strictest preset, plain input, each output format.
        let text = "Собеседования с 11:30-13:00, адрес 8.8.8.8. Гост 5773-90. 5 - 3 = 2, но стр. 5-10.";
        let export = |to: Format| {
            let mut settings =
                crate::settings::Settings { input_format: Format::Plain, output_format: to, ..Default::default() };
            settings.apply_preset("strict");
            settings.sync_auto_rules();
            crate::engine::typograph(text, &settings).marked.export(to, Format::Plain)
        };
        let html = export(Format::Html);
        assert!(html.contains("<nobr>11:30&ndash;13:00</nobr>") && html.contains("<nobr>8.8.8.8</nobr>"), "{html}");
        assert!(html.contains("ГОСТ&nbsp;5773&#8209;90") && html.contains("5 &minus; 3 = 2"), "{html}");
        let latex = export(Format::Latex);
        assert!(latex.contains(r"\mbox{11:30--13:00}") && latex.contains(r"\mbox{8.8.8.8}"), "{latex}");
        assert!(latex.contains("ГОСТ~5773\"~90") && latex.contains(r"\mbox{5--10}"), "{latex}");
        let plain = export(Format::Plain);
        assert!(plain.contains("11:30–13:00") && plain.contains("5 − 3 = 2") && plain.contains("5–10"), "{plain}");
    }

    /// Two dots are doubtful from preset 3 on: the place is offered (red), not fixed, and the earlier rules leave it
    /// for the question. Preset 2 does not ask.
    #[test]
    fn two_dots_are_asked_from_proofreading_on() {
        let asked = |preset: &str| {
            let mut settings = crate::settings::Settings::default();
            settings.apply_preset(preset);
            settings.sync_auto_rules();
            let out = crate::engine::typograph("Проехали.. Что.? Ну...", &settings).marked;
            out.choices().iter().filter(|c| c.rule_id == "ellipsis_suspicious").count()
        };
        for preset in ["proof", "strict", "paranoia"] {
            assert_eq!(asked(preset), 2, "{preset}");
        }
        assert_eq!(asked("punct"), 0);
    }

    /// The math switches are paired over the text: kinds must match, and a blank line closes nothing but resets.
    /// The English rules run on the English page only (the default locale is Russian), follow the chosen variety,
    /// and write the sentence spaces, `\@`, and `\ ` as each output format wants them; the triple TeX quotes are
    /// offered both ways (ChkTeX Rules 8, 12, 13, 23, 38).
    #[test]
    fn english_rules_follow_the_variety_and_the_output() {
        use crate::settings::{EnglishVariety, Settings};
        let typeset = |text: &str, locale: Option<&str>, variety: EnglishVariety, to: Format| {
            let mut settings =
                Settings { locale: locale.map(str::to_owned), english_variety: variety, output_format: to, ..Settings::default() };
            settings.sync_auto_rules();
            crate::engine::typograph(text, &settings).marked.export(to, Format::Plain)
        };
        let text = "He left - quickly. NASA. “Yes”, e.g. the cat.";
        assert!(!typeset(text, None, EnglishVariety::British, Format::Plain).contains("  "), "English rules on a Russian run");
        assert_eq!(
            typeset(text, Some("en"), EnglishVariety::British, Format::Plain),
            "He left\u{A0}– quickly.  NASA.  “Yes”, e.g. the cat."
        );
        assert_eq!(
            typeset(text, Some("en"), EnglishVariety::American, Format::Plain),
            "He left—quickly.  NASA.  “Yes,” e.g. the cat."
        );
        assert_eq!(
            typeset(text, Some("en"), EnglishVariety::British, Format::Html),
            "He left&nbsp;&ndash; quickly.&nbsp; NASA.&nbsp; &ldquo;Yes&rdquo;, e.g. the cat."
        );
        // In LaTeX output the two spaces stay for ease of editing (TeX reads them as one and widens it itself), with
        // `\@` after a capital and `\ ` after an abbreviation.
        let latex = typeset("He left - quickly. NASA. Then e.g. the cat.", Some("en"), EnglishVariety::American, Format::Latex);
        assert_eq!(latex, "He left---quickly.  NASA\\@.  Then e.g.\\ the cat.");
        // The variety greys out the rules of the other one.
        let mut settings = Settings { locale: Some("en".to_owned()), ..Settings::default() };
        assert!(settings.suppresses(rule_by_id("dash_american").unwrap()));
        settings.english_variety = EnglishVariety::American;
        assert!(settings.suppresses(rule_by_id("quote_punct_british").unwrap()));
        assert!(!settings.suppresses(rule_by_id("quote_punct_american").unwrap()));
        // Three TeX quotation characters: both partings are offered, the original kept until the user chooses.
        let rule = rule_by_id("latex_triple_quotes").unwrap();
        let mut marked = Marked::new("”'");
        for step in &rule.steps {
            marked.propose(step, rule, true);
        }
        assert_eq!(marked.choices()[0].variants, ["”'", "”\u{202F}'", "'\u{202F}”"]);
    }

    #[test]
    fn math_switches_are_paired() {
        let lone = |text: &str| {
            let mut v: Vec<usize> = unclosed_math(text).into_iter().collect();
            v.sort_unstable();
            v
        };
        assert_eq!(lone("$a$ \\(b\\) \\[c\\] $$d$$"), Vec::<usize>::new());
        assert_eq!(lone("$a \\(b$"), vec![3]);
        assert_eq!(lone("\\verb|$| и \\begin{verbatim}$\\end{verbatim}"), Vec::<usize>::new());
        assert_eq!(lone("$a\nb$"), Vec::<usize>::new(), "a formula may span lines within a paragraph");
    }

    /// Single quotes are only offered: the cautious mode keeps the text, the choice gives guillemets.
    #[test]
    fn single_quotes_are_offered_as_guillemets() {
        let rule = rule_by_id("single_quotes").unwrap();
        let mut marked = Marked::new("Он сказал 'да' и ушёл");
        assert_eq!(marked.propose(&rule.steps[0], rule, false), 1);
        assert_eq!(marked.text(), "Он сказал 'да' и ушёл");
        marked.choose(0, 1);
        assert_eq!(marked.export(Format::Plain, Format::Plain), "Он сказал «да» и ушёл");
    }

    /// The paragraph-wide relevelling of quotes: the outer pair becomes «», the inner one „“, at any depth.
    #[test]
    fn quote_levels_follow_the_nesting() {
        assert_eq!(run("quote_levels", "«а «б «в» б» а»"), "«а „б «в» б“ а»");
        assert_eq!(run("quote_levels", "„а“\n\n„б“"), "«а»\n\n«б»");
        // An unpaired quote leaves its paragraph alone, as the flag `quote_nesting` reports it.
        assert_eq!(run("quote_levels", "„а «б“"), "„а «б“");
    }

    /// A lone pair of straight quotes on a line is resolved even when the spaces around it do not say which is which.
    #[test]
    fn a_lone_pair_of_straight_quotes_is_resolved() {
        assert_eq!(run("quotes", "Он сказал \" привет \" и ушёл"), "Он сказал « привет » и ушёл");
    }

    #[test]
    fn all_rules_compile_and_ids_are_unique() {
        let mut ids: Vec<&str> = RULES.iter().map(|r| r.id).collect();
        let total = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), total, "duplicate rule identifiers");
    }

    #[test]
    fn every_rule_has_a_sample() {
        for rule in RULES.iter() {
            let sampled = CASES.iter().any(|(id, ..)| *id == rule.id) || FLAG_CASES.iter().any(|(id, ..)| *id == rule.id);
            assert!(sampled, "rule {} has no sample in CASES or FLAG_CASES", rule.id);
        }
    }

    #[test]
    fn every_rule_produces_its_expected_output() {
        for (id, input, expected) in CASES {
            assert_eq!(run(id, input), *expected, "rule {id}");
        }
    }

    #[test]
    fn rules_are_idempotent_on_their_own_output() {
        // Typographing an already typographed text must change nothing (the «повторное типографирование» test).
        for (id, _, expected) in CASES {
            assert_eq!(run(id, expected), *expected, "rule {id} is not idempotent");
        }
    }

    #[test]
    fn presets_reference_known_preset_ids() {
        for rule in RULES.iter() {
            for preset in rule.presets {
                assert!(PRESETS.iter().any(|p| p.id == *preset), "rule {} names unknown preset {preset}", rule.id);
            }
        }
    }

    #[test]
    fn presets_run_from_conversion_to_paranoia() {
        // The buttons are numbered 0 to 5 in order, and preset 0 switches on no rule of its own.
        assert!(PRESETS.iter().enumerate().all(|(i, p)| usize::from(p.number) == i));
        assert!(RULES.iter().all(|r| !r.presets.contains(&"convert")));
        // Each preset from 3 upwards contains everything of the previous one except the mode-3 proposals whose
        // mode-4 twins act without asking (the smileys); the paranoia contains all of the strict preset.
        let has = |r: &Rule, p: &str| r.presets.contains(&p);
        assert!(RULES.iter().filter(|r| has(r, "strict")).all(|r| has(r, "paranoia")), "paranoia ⊇ strict");
        // Homographs and the capitals in mid-sentence are for the paranoia alone.
        for id in ["homographs", "capital_mid_sentence"] {
            assert_eq!(rule_by_id(id).unwrap().presets, PARANOIA_ONLY, "rule {id}");
        }
        // The numero signs: one rule ties them, another (ambiguous) turns a hash into a numero sign.
        assert_eq!(rule_by_id("nbsp_numero_signs").unwrap().kind, Kind::Replace);
        assert_eq!(rule_by_id("hash_numero").unwrap().kind, Kind::Ambiguous);
        assert!(rule_by_id("hash_numero_proposed").is_none());
    }

    #[test]
    fn quotes_respect_existing_typographic_quotes() {
        assert_eq!(run("quotes", "«Книга \"Война\"»"), "«Книга „Война“»");
        assert_eq!(run("quotes", "Слово \"раз\" и \"два\""), "Слово «раз» и «два»");
    }

    #[test]
    fn protection_shields_babel_macros_from_spacing() {
        // With the protection in force (LaTeX input), `",` keeps its comma glued; without it, a space is added.
        let mut marked = Marked::new("А.\",Б. и \"Да\",нет");
        for step in &rule_by_id("protect_babel_quotes").unwrap().steps {
            marked.protect(step);
        }
        for step in &rule_by_id("space_after_punct").unwrap().steps {
            marked.apply(step, ChangeClass::Space);
        }
        assert_eq!(marked.text(), "А.\",Б. и \"Да\",нет");
        assert_eq!(run("space_after_punct", "А.\",Б."), "А.\", Б.");
    }

    #[test]
    fn ambiguous_rules_only_mark_in_the_cautious_mode() {
        let rule = rule_by_id("orphan_hyphen").unwrap();
        let mut marked = Marked::new("красно- белый");
        for step in &rule.steps {
            marked.propose(step, rule, false);
        }
        assert_eq!(marked.text(), "красно- белый");
        assert_eq!(marked.pending(), 1);
        assert!(RULES.iter().filter(|r| r.kind == Kind::Ambiguous).count() >= 3);
    }

    /// Every rule explains itself in its tooltip: a non-empty hint that starts in lower case (it continues «id: »),
    /// ends with a full stop, and carries an example in guillemets, apart from a few flags that need none.
    #[test]
    fn every_rule_has_a_hint_with_an_example() {
        // Hints that name a category rather than a pattern, or whose example would be invisible, gratuitous, or rude.
        let self_explanatory =
            ["obscenities", "collapse_blank_lines", "navernoe", "unusual_chars", "merge_mixed_spaces"];
        // The examples of these two show double spaces on purpose; anywhere else, a double space betrays a bad wrap.
        let double_spaced = ["trim_line_spaces", "merge_spaces"];
        for rule in RULES.iter() {
            let first = rule.hint.chars().next().unwrap_or_else(|| panic!("{}: the hint is empty", rule.id));
            assert!(first.is_lowercase(), "{}: the hint should start in lower case", rule.id);
            assert!(rule.hint.ends_with('.'), "{}: the hint should end with a full stop", rule.id);
            assert!(!rule.hint.contains("  ") || double_spaced.contains(&rule.id), "{}: a double space", rule.id);
            assert!(rule.hint.contains('«') || self_explanatory.contains(&rule.id), "{}: no example", rule.id);
        }
        // The tooltip of a row reads «id: hint».
        let dash = rule_by_id("hyphen_to_dash").unwrap().tooltip();
        let expected = "hyphen_to_dash: конвертировать конструкции вроде « - » в « — »: «Москва - столица» → \
                        «Москва~— столица».";
        assert_eq!(dash, expected);
    }

    #[test]
    fn change_class_names() {
        assert_eq!(ChangeClass::Space.css(), "space");
        assert_eq!(ChangeClass::None.css(), "none");
        // Five categories with distinct CSS names and labels, «прочее» last.
        let mut css: Vec<&str> = ChangeClass::CHANGES.iter().map(|c| c.css()).collect();
        let mut labels: Vec<&str> = ChangeClass::CHANGES.iter().map(|c| c.label()).collect();
        assert_eq!(css, ["space", "dash", "punct", "word", "other"]);
        assert_eq!(labels.last(), Some(&"прочее"));
        css.dedup();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!((css.len(), labels.len()), (5, 5));
        assert_eq!(ChangeClass::None.label(), "без изменений");
    }

    /// Every category is used, and the borderline rules belong where the table of categories puts them: a rule goes by
    /// what it is about, not by every character it inserts.
    #[test]
    fn rules_belong_to_their_categories() {
        use ChangeClass::*;
        let expected = [
            ("merge_mixed_spaces", Space), ("hard_hyphen_numerals", Space), ("nobr_ranges", Space),
            ("dash_russian", Dash), ("fix_dash_altgr", Dash), ("hyphen_koe", Dash), ("minus_sign", Dash),
            ("quotes", Punct), ("comma_before_a_no", Punct), ("ellipsis", Punct),
            ("abbreviation_dots", Word), ("rubles", Word), ("compose_yo", Word), ("homographs", Word),
            ("ruble_sign", Other), ("phone_numbers", Other), ("smileys_removed", Other), ("remove_soft_hyphens", Other),
        ];
        for (id, class) in expected {
            assert_eq!(rule_by_id(id).unwrap().class, class, "rule {id}");
        }
        for class in ChangeClass::CHANGES {
            let used = RULES.iter().filter(|r| r.class == class && matches!(r.kind, Kind::Replace | Kind::Ambiguous)).count();
            assert!(used >= 5, "category {} has only {used} replacing rules", class.label());
        }
    }
}
