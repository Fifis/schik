//! Conversion between the four formats: plain text, Markdown, HTML, and LaTeX. Internally the text is always plain
//! Unicode: every typographic distinction that Unicode can express (U+00A0, U+202F, «», —, …) is stored as the
//! character itself, so import and export are simple, almost lossless character mappings. Markdown is read and written
//! like plain text; its markup is kept from the rules by `protect_markdown`, not converted. The ellipsis «…» is the one
//! exception to «the character itself»: by the owner's choice, plain text, Markdown, and HTML write it as three full
//! stops, and only LaTeX writes a command for it.

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use std::{str::FromStr, sync::LazyLock};

/// The input or output format selected by the radio buttons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Plain,
    Markdown,
    Latex,
    Html,
}

impl Format {
    /// The value used in the radio buttons and in JSON.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Markdown => "markdown",
            Self::Latex => "latex",
            Self::Html => "html",
        }
    }
}

impl FromStr for Format {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "plain" => Ok(Self::Plain),
            "markdown" => Ok(Self::Markdown),
            "latex" => Ok(Self::Latex),
            "html" => Ok(Self::Html),
            other => Err(format!("неизвестный формат «{other}»")),
        }
    }
}

// ── Semantic markers (a light form of KASchA) ────────────────────────────────────────────────────────────────────
// Some distinctions exist only in LaTeX (babel-russian shorthands, custom ellipsis macros) and have no Unicode
// character of their own. Rules mark them with characters from the Private Use Area (U+E000…U+F8FF), which never
// occur in real texts. Each marker is a single character, so regexes treat it like any other; the exporter expands
// it into its plain-text form or its LaTeX command. Markers never leave the program: what the user sees and copies
// is always the exported text.

/// «слово — слово»: a dash with a no-break space before and a space after; LaTeX ` "--- `.
pub const DASH_RU: char = '\u{E000}';
/// A dialogue dash at the start of a line; LaTeX `"--* `.
pub const DASH_DIALOGUE: char = '\u{E001}';
/// A dash in joint names («закон Бойля—Мариотта»); LaTeX `"--~`.
pub const DASH_JOINT: char = '\u{E002}';
/// A text ellipsis; LaTeX `\ldotst{}` (a custom macro).
pub const ELLIPSIS_T: char = '\u{E003}';
/// A question ellipsis «?..»; LaTeX `\ldotsq{}` (a custom macro).
pub const ELLIPSIS_Q: char = '\u{E004}';
/// An exclamation ellipsis «!..»; LaTeX `\ldotse{}` (a custom macro).
pub const ELLIPSIS_E: char = '\u{E005}';
/// A hyphen in a compound word allowing hyphenation of both parts; LaTeX `"=`.
pub const HYPHEN_BREAKABLE: char = '\u{E006}';
/// An omission inside a quotation, «<…>»; LaTeX `\skipped{}` (a custom macro).
pub const SKIPPED: char = '\u{E007}';
/// The TeX opening quotes ``` `` ``` read from LaTeX input. They print “ (U+201C), the same glyph as `\grqq`, so the
/// plain character would come back as “; the marker lets them return as ``` `` ```. The closing `''` needs no
/// marker: it is decoded to ” (U+201D), which no other command prints.
pub const QUOTE_TEX_OPEN: char = '\u{E008}';
/// The start and the end of an unbreakable range such as «55–67» or «1991–1999»: LaTeX `\mbox{…}`, HTML
/// `<nobr>…</nobr>`, nothing in plain text.
pub const RANGE_OPEN: char = '\u{E009}';
pub const RANGE_CLOSE: char = '\u{E00A}';
/// The start and the end of a word with a hard hyphen, «3-й», «XX-го»: HTML `<nobr>…</nobr>`; nothing in LaTeX, where
/// the hyphen itself becomes unbreakable (`HYPHEN_HARD`), and nothing in plain text.
pub const WORD_OPEN: char = '\u{E00B}';
pub const WORD_CLOSE: char = '\u{E00C}';
/// A hyphen at which the line must not break: LaTeX `"~` (babel-russian), a plain hyphen elsewhere.
pub const HYPHEN_HARD: char = '\u{E00D}';
/// The space between two English sentences: two spaces in plain text, Markdown, and LaTeX (where TeX reads them as one
/// and widens it by itself; the two are kept for ease of editing), a no-break space and a space in HTML (where two
/// spaces would collapse into one).
pub const SENTENCE_SPACE: char = '\u{E00E}';
/// LaTeX `\@` before a full stop that ends a sentence after a capital («NASA\@.»), which TeX would otherwise take for
/// an abbreviation and follow with an ordinary space; nothing in the other formats.
pub const SENTENCE_END_AFTER_CAPITAL: char = '\u{E00F}';
/// An ordinary space after an abbreviation inside a sentence («e.g.\ the»): LaTeX `\ `, which keeps TeX from
/// widening it as a space between sentences; a plain space elsewhere.
pub const INTERWORD_SPACE: char = '\u{E010}';

/// A semantic marker in each output format: its plain-text form, its LaTeX form, and its HTML form, where `None`
/// means «the plain form, entity-encoded». `None` for ordinary characters.
const fn semantic(ch: char) -> Option<(&'static str, &'static str, Option<&'static str>)> {
    match ch {
        DASH_RU => Some(("\u{A0}— ", " \"--- ", None)),
        DASH_DIALOGUE => Some(("—\u{A0}", "\"--* ", None)),
        DASH_JOINT => Some(("—", "\"--~", None)),
        ELLIPSIS_T => Some(("...", "\\ldotst{}", None)),
        ELLIPSIS_Q => Some(("?..", "\\ldotsq{}", None)),
        ELLIPSIS_E => Some(("!..", "\\ldotse{}", None)),
        HYPHEN_BREAKABLE => Some(("-", "\"=", None)),
        SKIPPED => Some(("<...>", "\\skipped{}", None)),
        QUOTE_TEX_OPEN => Some(("“", "``", None)),
        RANGE_OPEN => Some(("", "\\mbox{", Some("<nobr>"))),
        RANGE_CLOSE => Some(("", "}", Some("</nobr>"))),
        WORD_OPEN => Some(("", "", Some("<nobr>"))),
        WORD_CLOSE => Some(("", "", Some("</nobr>"))),
        HYPHEN_HARD => Some(("-", "\"~", None)),
        SENTENCE_SPACE => Some(("  ", "  ", Some("&nbsp; "))),
        SENTENCE_END_AFTER_CAPITAL => Some(("", "\\@", None)),
        INTERWORD_SPACE => Some((" ", "\\ ", None)),
        _ => None,
    }
}

/// Typographic characters and their HTML entities.
const HTML_ENTITIES: &[(char, &str)] = &[
    ('\u{A0}', "&nbsp;"), ('\u{202F}', "&#8239;"), ('\u{2011}', "&#8209;"), ('\u{2009}', "&thinsp;"), ('—', "&mdash;"), ('–', "&ndash;"),
    ('«', "&laquo;"), ('»', "&raquo;"), ('„', "&bdquo;"), ('“', "&ldquo;"), ('”', "&rdquo;"), ('‘', "&lsquo;"),
    ('’', "&rsquo;"), ('\u{AD}', "&shy;"), ('©', "&copy;"), ('®', "&reg;"), ('™', "&trade;"),
    ('±', "&plusmn;"), ('×', "&times;"), ('−', "&minus;"), ('°', "&deg;"), ('№', "&#8470;"), ('§', "&sect;"),
    ('²', "&sup2;"), ('³', "&sup3;"), ('≈', "&asymp;"), ('≠', "&ne;"), ('≤', "&le;"), ('≥', "&ge;"), ('←', "&larr;"),
    ('→', "&rarr;"), ('•', "&bull;"), ('′', "&prime;"), ('″', "&Prime;"), ('½', "&frac12;"), ('¼', "&frac14;"),
    ('¾', "&frac34;"), ('€', "&euro;"), ('\u{301}', "&#x301;"),
];
/// Named entities that are decoded on import but never produced on export (the characters are written as they are).
const HTML_DECODE_ONLY: &[(char, &str)] = &[
    ('"', "&quot;"), ('\'', "&apos;"), ('\u{2002}', "&ensp;"), ('\u{2003}', "&emsp;"), ('\u{200A}', "&hairsp;"),
    ('‚', "&sbquo;"), ('·', "&middot;"), ('¶', "&para;"), ('‹', "&lsaquo;"), ('›', "&rsaquo;"), ('…', "&hellip;"),
];
/// Characters that are markup in HTML; escaped only when the text did not come from HTML.
const HTML_MARKUP: &[(char, &str)] = &[('&', "&amp;"), ('<', "&lt;"), ('>', "&gt;")];

/// Typographic characters and their LaTeX (babel-russian) commands.
const LATEX_COMMANDS: &[(char, &str)] = &[
    // «», „, and “ are not here: LaTeX with utf8 input and T2A fonts reads them as they are (owner's rule).
    ('\u{A0}', "~"), ('\u{202F}', "\\,"), ('\u{2009}', "\\,"), ('\u{2011}', "\"~"), ('—', "---"), ('–', "--"),
    ('”', "''"), ('…', "\\ldots{}"), ('\u{AD}', "\\-"), ('©', "\\copyright{}"), ('°', "\\textdegree{}"),
    ('№', "\\No{}"), ('§', "\\S{}"), ('±', "$\\pm$"), ('×', "$\\times$"), ('−', "$-$"),
    ('²', "\\textsuperscript{2}"), ('³', "\\textsuperscript{3}"), ('≈', "$\\approx$"), ('≠', "$\\neq$"), ('≤', "$\\leq$"),
    ('≥', "$\\geq$"), ('←', "$\\leftarrow$"), ('→', "$\\rightarrow$"), ('•', "\\textbullet{}"), ('′', "$'$"), ('″', "$''$"),
    // The three common fractions have text commands (textcomp, built into LaTeX); the rest are set as formulae.
    ('½', "\\textonehalf{}"), ('¼', "\\textonequarter{}"), ('¾', "\\textthreequarters{}"), ('⅓', "$\\frac{1}{3}$"),
    ('⅔', "$\\frac{2}{3}$"), ('⅕', "$\\frac{1}{5}$"), ('⅖', "$\\frac{2}{5}$"), ('⅗', "$\\frac{3}{5}$"), ('⅘', "$\\frac{4}{5}$"),
    ('⅙', "$\\frac{1}{6}$"), ('⅚', "$\\frac{5}{6}$"), ('⅐', "$\\frac{1}{7}$"), ('⅛', "$\\frac{1}{8}$"), ('⅜', "$\\frac{3}{8}$"),
    ('⅝', "$\\frac{5}{8}$"), ('⅞', "$\\frac{7}{8}$"), ('⅑', "$\\frac{1}{9}$"), ('⅒', "$\\frac{1}{10}$"),
    ('€', "\\texteuro{}"), ('£', "\\pounds{}"), ('¥', "\\textyen{}"), ('¢', "\\textcent{}"),
];
/// Characters that are special in LaTeX; escaped only when the text did not come from LaTeX.
const LATEX_MARKUP: &[(char, &str)] = &[
    ('\\', "\\textbackslash{}"), ('%', "\\%"), ('$', "\\$"), ('&', "\\&"), ('#', "\\#"), ('_', "\\_"), ('{', "\\{"),
    ('}', "\\}"), ('~', "\\textasciitilde{}"), ('^', "\\textasciicircum{}"),
];

/// Convert internal Unicode text to the output format. Markup characters are escaped only for a cross-format
/// conversion: HTML → HTML must keep its tags, plain → HTML must not let «<» become a tag. Markdown output is plain
/// text: nothing is escaped, since Markdown input keeps its markup and plain text is taken to be Markdown already.
pub fn export(text: &str, to: Format, from: Format) -> String {
    let (commands, markup): (&[(char, &str)], &[(char, &str)]) = match to {
        Format::Plain | Format::Markdown => (&[], &[]),
        Format::Html => (HTML_ENTITIES, HTML_MARKUP),
        Format::Latex => (LATEX_COMMANDS, LATEX_MARKUP),
    };
    let escape_markup = to != from;
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for ch in text.chars() {
        // Semantic markers expand into their plain form (entity-encoded for HTML) or their LaTeX command.
        if let Some((plain, latex, html)) = semantic(ch) {
            match to {
                Format::Plain | Format::Markdown => out.push_str(plain),
                Format::Latex => out.push_str(latex),
                // A marker with markup of its own (`<nobr>`) writes it as it is.
                Format::Html if html.is_some() => out.push_str(html.unwrap_or_default()),
                Format::Html => {
                    // The plain form was produced by a rule, not taken from HTML, so its «<» is always escaped.
                    for c in plain.chars() {
                        match HTML_ENTITIES.iter().chain(HTML_MARKUP).find(|(e, _)| *e == c) {
                            Some((_, entity)) => out.push_str(entity),
                            None => out.push(c),
                        }
                    }
                }
            }
            continue;
        }
        // A combining stress mark follows its vowel; LaTeX wants the accent command around the vowel: «о́» → `\'{о}`.
        // ChkTeX Rule 7: an accent over a Latin «i» or «j» goes over the dotless `\i` or `\j`, «í» → `\'{\i}`, or the
        // OT1 fonts print the dot under the accent.
        if ch == '\u{301}' && to == Format::Latex {
            let vowel = match out.pop() {
                Some('i') => String::from("\\i"),
                Some('j') => String::from("\\j"),
                Some(other) => String::from(other),
                None => String::new(),
            };
            out.push_str(&format!("\\'{{{vowel}}}"));
            continue;
        }
        // The ellipsis is written out as three full stops everywhere but in LaTeX (see the module description).
        if ch == '…' && to != Format::Latex {
            out.push_str("...");
            continue;
        }
        let mapped = commands.iter().chain(markup.iter().filter(|_| escape_markup)).find(|(c, _)| *c == ch);
        match mapped {
            Some((_, s)) => out.push_str(s),
            None => out.push(ch),
        }
    }
    out
}

/// The mark in a sample template (`web/static/test-xx.md`, `.tex`, `.html`) where the plain-text sample goes.
pub const SAMPLE_PLACEHOLDER: &str = "!!!HERE!!!";

/// A sample in a format other than plain text: the template of that format, with the plain-text sample in place of
/// `SAMPLE_PLACEHOLDER`, converted by the ordinary export from plain text (entities in HTML, commands and escapes in
/// LaTeX, nothing in Markdown). No paragraph or line-break markup is added, so the lines and the blank lines between the
/// examples stay as they are; the final line breaks of the sample are dropped, the template having its own.
pub fn fill_sample_template(template: &str, plain: &str, format: Format) -> String {
    let converted = export(plain, format, Format::Plain);
    template.replacen(SAMPLE_PLACEHOLDER, converted.trim_end_matches('\n'), 1)
}

/// Parts of HTML that are not text and keep their entities as they are: comments, scripts and styles with their
/// content (lazy, may span lines), and any tag with its attributes (an `&quot;` inside `title="…"` must stay encoded).
static HTML_MARKUP_PARTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<!--[\s\S]*?-->|<(?:script|style)\b[^>]*>[\s\S]*?</(?:script|style)\s*>|<[^>]*>").expect("valid regex")
});

/// HTML entities: `&name;`, `&#123;`, `&#x1F;`.
static HTML_IN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"&(#[0-9]+|#[xX][0-9a-fA-F]+|[a-zA-Z]+);").expect("valid regex"));

/// LaTeX constructs, longest first:
///   `"(?:---|--\*|--~|=|,|~)`   babel-russian shorthands: dashes, breakable hyphen, thin space, unbreakable hyphen;
///   `\\(name)\b(?:\{\}|[ \t]*)` a known command with its terminating `{}` or the spaces TeX would swallow;
///   `\\'\{(\p{L})\}|\\'(\p{L})` an acute accent, `\'{о}` or `\'о`: the letter with a combining stress mark;
///   `\\,` `\\-`                 thin space and soft hyphen;
///   `\\.`                       any other escaped character (`\%`, `\~`), kept verbatim so that `~` is not a tie;
///   `---|--|~|<<|>>`            dashes, the tie, and guillemets;
///   ``` ``|'' ```                 the TeX quotes, decoded so that `apostrophe` cannot take the first `'` of `''`
///                               for an apostrophe (``` ``x'' ``` used to become ``` ``x’' ```).
static LATEX_IN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#""(?:---|--\*|--~|=|,|~)|\\(ldotst|ldotsq|ldotse|ldots|dots|textellipsis|glqq|grqq|textdegree|No|copyright|skipped|S)\b(?:\{\}|[ \t]*)|\\'\{(\p{L})\}|\\'(\p{L})|\\,|\\-|\\.|---|--|~|<<|>>|``|''"#,
    )
    .expect("valid regex")
});

/// Math environments: their content is a formula, never typographed.
const LATEX_MATH_ENVS: &str = "equation|align|alignat|gather|multline|flalign|eqnarray|displaymath|math";
/// Environments whose content is typeset verbatim (or, for `comment`, not at all).
const LATEX_VERBATIM_ENVS: &str = "verbatim|Verbatim|BVerbatim|lstlisting|minted|alltt|comment";

/// An escaped special character, `\\`, `\$`, or `\%`: never the start of a formula or a comment. Listed first among
/// the alternatives, it makes the scanner step over the pair, so that `\$` is a dollar and `\\[2pt]` is no formula.
pub const LATEX_ESCAPE: &str = r"\\[\\$%]";
/// A comment: an unescaped `%` and the rest of its line.
pub const LATEX_COMMENT: &str = r"%[^\n]*";

/// Formulae, as regex alternatives without capture groups, in this order:
///   `\$\$(?:[^$\\]|\\[\s\S])*?\$\$`        display math `$$…$$` (an escaped character inside is skipped as a pair);
///   `\\\[[\s\S]*?\\\]`, `\\\([\s\S]*?\\\)`  display `\[…\]` and inline `\(…\)` math, lazily, across lines;
///   `\\begin\{(?:equation|…)\*?\}[\s\S]*?\\end\{(?:equation|…)\*?\}`   a math environment, starred or not;
///   `\$(?:[^$\\]|\\[\s\S])+\$`              inline math `$…$`.
pub fn latex_math_pattern() -> String {
    format!(
        r"\$\$(?:[^$\\]|\\[\s\S])*?\$\$|\\\[[\s\S]*?\\\]|\\\([\s\S]*?\\\)|\\begin\{{(?:{envs})\*?\}}[\s\S]*?\\end\{{(?:{envs})\*?\}}|\$(?:[^$\\]|\\[\s\S])+\$",
        envs = LATEX_MATH_ENVS,
    )
}

/// Verbatim text, as regex alternatives without capture groups: a verbatim environment with its content, or
/// `\verb` (or `\verb*`) with its argument. `\verb` takes any character other than a letter, a space, or `*` as its
/// delimiter and ends at the next occurrence of the same character on the same line: `\verb|x|`, `\verb+x+`,
/// `\verb!x!`. The `regex` crate has no back-references, so every delimiter gets its own alternative
/// `D[^D\n]*D`, with `D` escaped by `regex::escape`.
pub fn latex_verbatim_pattern() -> String {
    const DELIMITERS: &str = r##"!"#$%&'()+,-./:;<=>?@[]^_`|~"##;
    let verb: Vec<String> = DELIMITERS
        .chars()
        .map(|d| {
            let e = regex::escape(&d.to_string());
            format!(r"{e}[^{e}\n]*{e}")
        })
        .collect();
    format!(
        r"\\begin\{{(?:{envs})\*?\}}[\s\S]*?\\end\{{(?:{envs})\*?\}}|\\verb\*?(?:{verb})",
        envs = LATEX_VERBATIM_ENVS,
        verb = verb.join("|"),
    )
}

/// Parts of a LaTeX source that the import leaves exactly as they are: escapes, verbatim text, formulae, comments.
/// The order matters: at the same position the first alternative wins, and verbatim text may contain `$` or `%`.
static LATEX_RAW_PARTS: LazyLock<Regex> = LazyLock::new(|| {
    let pattern = format!("{LATEX_ESCAPE}|{}|{}|{LATEX_COMMENT}", latex_verbatim_pattern(), latex_math_pattern());
    Regex::new(&pattern).expect("valid regex")
});

/// Convert input text to internal Unicode and collect warnings about what is not yet supported.
pub fn import(text: &str, from: Format) -> (String, Vec<String>) {
    // Nothing is unsupported at the moment; the list stays for future formats and constructs.
    let warnings = Vec::new();
    let out = match from {
        // Markdown is plain text whose markup `protect_markdown` keeps from the rules; entities stay as written.
        Format::Plain | Format::Markdown => text.to_owned(),
        // Entities are decoded in the text only, between the markup parts; the markup itself is then protected from
        // the rules by `protect_html`, switched on for HTML input.
        Format::Html => {
            let mut out = String::with_capacity(text.len());
            let mut last = 0;
            for part in HTML_MARKUP_PARTS.find_iter(text) {
                out.push_str(&HTML_IN.replace_all(&text[last..part.start()], decode_html_entity));
                out.push_str(part.as_str());
                last = part.end();
            }
            out.push_str(&HTML_IN.replace_all(&text[last..], decode_html_entity));
            out
        }
        // LaTeX constructs are decoded in the text only: formulae, verbatim text, and comments are copied as they
        // are, and then protected from the rules by `protect_latex_math` and `protect_latex`.
        Format::Latex => {
            let mut out = String::with_capacity(text.len());
            let mut last = 0;
            for part in LATEX_RAW_PARTS.find_iter(text) {
                out.push_str(&LATEX_IN.replace_all(&text[last..part.start()], decode_latex));
                out.push_str(part.as_str());
                last = part.end();
            }
            out.push_str(&LATEX_IN.replace_all(&text[last..], decode_latex));
            out
        }
    };
    (out, warnings)
}

/// The character an entity body stands for: `#x2014`, `#8212`, or a name from the tables (`mdash`, `lt`, …).
fn entity_char(body: &str) -> Option<char> {
    if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
        u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
    } else if let Some(dec) = body.strip_prefix('#') {
        dec.parse().ok().and_then(char::from_u32)
    } else {
        // The names in the tables are stored with their «&» and «;», which are cut off for the comparison.
        HTML_ENTITIES.iter().chain(HTML_DECODE_ONLY).chain(HTML_MARKUP).find(|(_, e)| &e[1..e.len() - 1] == body)
            .map(|(c, _)| *c)
    }
}

/// Decode one HTML entity; markup entities (`&lt;` etc.) and unknown names are kept as they are.
fn decode_html_entity(caps: &Captures<'_>) -> String {
    match entity_char(&caps[1]) {
        Some(c) if !matches!(c, '&' | '<' | '>') => c.to_string(),
        _ => caps[0].to_owned(),
    }
}

/// Decode every known entity, the markup ones included: for plain text, where «<» is no longer special.
fn decode_html_fully(text: &str) -> String {
    HTML_IN.replace_all(text, |caps: &Captures<'_>| entity_char(&caps[1]).map_or_else(|| caps[0].to_owned(), String::from))
        .into_owned()
}

/// How a protected piece of HTML ends, for the conversion of HTML to plain text (see `html_fragment_to_plain`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FragmentEnd {
    /// Entities only: nothing follows from it.
    Text,
    /// A tag, comment, script, or style: its closing «>» is not protected, stands in the next run, and is dropped.
    Tag,
    /// A line break or the end of a block (`<br`, `</p`, `</li`, `<pre>…</pre`): as `Tag`, and a line break is due
    /// unless the text after it already begins with one.
    Block,
}

/// The start of a tag that breaks the line: `<br`, or the closing tag of a block-level element. `\b` stops at the
/// end of the name, so that `</pre` is not taken for `</p` and `<bR/` is still a line break (case is ignored).
static HTML_BLOCK_END: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:<br\b|</(?:p|div|li|h[1-6]|tr|blockquote|pre|table|ul|ol|dl|dt|dd|section|article|header|footer|figure|figcaption)\b)",
    )
    .expect("valid regex")
});

/// A protected block whose content is text: `<pre …>` (or `code`, `kbd`, `samp`, `textarea`), its content (group 2,
/// lazy, may span lines), and its closing tag without the final «>», which `protect_html` leaves unprotected.
static HTML_VERBATIM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^<(pre|code|kbd|samp|textarea)\b[^>]*>([\s\S]*?)</(?:pre|code|kbd|samp|textarea)\s*$")
        .expect("valid regex")
});

/// Convert one protected run of HTML into plain text. The `protect_html` rule protects tags, comments, scripts,
/// styles, code blocks, and entities, each without its closing «>»; neighbouring ones merge into one run, so a run
/// is a few entities, optionally followed by one element that reaches its end. The entities are decoded; the element
/// vanishes, except for the text inside `<pre>`, `<code>` and their kin, which is kept.
pub fn html_fragment_to_plain(fragment: &str) -> (String, FragmentEnd) {
    let (entities, element) = fragment.split_at(fragment.find('<').unwrap_or(fragment.len()));
    let mut plain = decode_html_fully(entities);
    if element.is_empty() {
        return (plain, FragmentEnd::Text);
    }
    if let Some(caps) = HTML_VERBATIM.captures(element) {
        plain.push_str(&decode_html_fully(&caps[2]));
        let end = if caps[1].eq_ignore_ascii_case("pre") { FragmentEnd::Block } else { FragmentEnd::Tag };
        return (plain, end);
    }
    let end = if HTML_BLOCK_END.is_match(element) { FragmentEnd::Block } else { FragmentEnd::Tag };
    (plain, end)
}

/// What to do with the preamble of a LaTeX document when the output is LaTeX.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preamble {
    /// Keep the preamble of the input (everything up to `\begin{document}`) and its ending, if it has them.
    #[default]
    Keep,
    /// Put the body into the full template (`FULL_PREAMBLE`), replacing the input's preamble if it has one.
    Add,
    /// Put the body into the minimal template (`MINIMAL_PREAMBLE`), replacing the input's preamble.
    Minimal,
    /// Output the body alone.
    Remove,
}

impl Preamble {
    /// All variants in the order of the drop-down list.
    pub const ALL: [Self; 4] = [Self::Keep, Self::Add, Self::Minimal, Self::Remove];

    /// The name used in the JSON settings and as the value of the drop-down option.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Add => "add",
            Self::Minimal => "minimal",
            Self::Remove => "remove",
        }
    }
}

impl FromStr for Preamble {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL.into_iter().find(|p| p.as_str() == s).ok_or_else(|| format!("неизвестный вариант преамбулы: {s}"))
    }
}

/// The ellipsis macros that the LaTeX output uses for Cyrillic texts: `\ldotst` is «...», `\ldotse` is «!..»,
/// `\ldotsq` is «?..». The dots are spread by `\elkern`; after «?» the first kern is pulled back by .11em, since the
/// question mark is wider at the top. English texts will get macros of their own later. `\skipped` is an omission
/// in a quotation, «<…>»: defined with `\providecommand`, so that a document may give it a look of its own.
/// A macro rather than a `const`, because `concat!` below accepts literals and macros expanding to them only.
macro_rules! ellipsis_macros {
    () => {
        "\\newdimen\\elkern\n\\setlength{\\elkern}{.1em}\n\
         \\newcommand{\\ldotst}{.\\kern\\elkern.\\kern\\elkern.}\n\
         \\newcommand{\\ldotse}{!\\kern\\elkern.\\kern\\elkern.}\n\
         \\newcommand{\\ldotsq}{?\\kern\\elkern\\kern-.11em.\\kern\\elkern.}\n\
         \\providecommand{\\skipped}{\\mbox{<...>}}\n"
    };
}

/// The full document template: the typographed body replaces its placeholder line «% The output of Schik goes HERE!».
pub const FULL_PREAMBLE: (&str, &str) = (
    concat!(
        "% !TeX spellcheck = ru_RU\n% !TeX program = pdflatex\n\\documentclass[12pt, a4paper]{article}\n\
         \\usepackage[utf8]{inputenc}\n\\usepackage[T2A]{fontenc}\n\\usepackage[textwidth=17cm, textheight=26cm]{geometry}\n\
         \\usepackage{amsmath, amssymb}\n\\usepackage[russian]{babel}\n\\usepackage{indentfirst}\n\\usepackage{microtype}\n\
         \\usepackage{hyperref}\n\\righthyphenmin=2\n",
        ellipsis_macros!(),
        "\n\\title{Заголовок статьи об устранении жёстких переносов}\n\
         \\author{Велипоп Ультрамаринович \\textsc{Эквиблажайский}}\n\\date{\\today}\n\n\\begin{document}\n\n\\maketitle\n\n\
         \\section{Раздел (туши быка)}\n\n",
    ),
    "\n\n\\end{document}\n",
);

/// The minimal template: the encoding, the Cyrillic fonts, the Russian babel (whose shorthands `"---`, `"=` the
/// output uses), `hyperref` for the `\url` links, and the ellipsis macros, without the title page and the geometry.
/// In both templates `hyperref` is the last package loaded, as its documentation asks.
pub const MINIMAL_PREAMBLE: (&str, &str) = (
    concat!(
        "% !TeX spellcheck = ru_RU\n% !TeX program = pdflatex\n\\documentclass[12pt, a4paper]{article}\n\
         \\usepackage[utf8]{inputenc}\n\\usepackage[T2A]{fontenc}\n\\usepackage[russian]{babel}\n\
         \\usepackage{hyperref}\n",
        ellipsis_macros!(),
        "\n\\begin{document}\n\n",
    ),
    "\n\n\\end{document}\n",
);

/// Split a LaTeX document into its head (up to and including `\begin{document}`), its body, and its tail (from
/// `\end{document}` to the end). A fragment without `\begin{document}` is all body.
pub fn split_latex_document(text: &str) -> (&str, &str, &str) {
    const BEGIN: &str = "\\begin{document}";
    const END: &str = "\\end{document}";
    let Some(begin) = text.find(BEGIN) else { return ("", text, "") };
    let body_start = begin + BEGIN.len();
    let body_end = text[body_start..].rfind(END).map_or(text.len(), |i| body_start + i);
    (&text[..body_start], &text[body_start..body_end], &text[body_end..])
}

/// The markup of a link for HTML or LaTeX output; `None` for plain text and Markdown (where an address is a link as
/// it stands). An address without a scheme (`www.…`)
/// gets `https://` in the HTML `href`. LaTeX's `\url` (package `url` or `hyperref`) reads its argument verbatim, so
/// `%`, `#`, and `_` need no escaping there.
pub fn link_markup(url: &str, to: Format) -> Option<String> {
    match to {
        Format::Plain | Format::Markdown => None,
        Format::Latex => Some(format!("\\url{{{url}}}")),
        Format::Html => {
            let href = if url.contains("://") { url.to_owned() } else { format!("https://{url}") };
            let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
            Some(format!(r#"<a href="{}">{}</a>"#, escape(&href), escape(url)))
        }
    }
}

/// Decode one LaTeX construct matched by `LATEX_IN`.
fn decode_latex(caps: &Captures<'_>) -> String {
    // An accented letter: the letter followed by U+0301, as the homograph rule writes stresses.
    if let Some(letter) = caps.get(2).or_else(|| caps.get(3)) {
        return format!("{}\u{301}", letter.as_str());
    }
    if let Some(name) = caps.get(1) {
        return match name.as_str() {
            "ldotst" | "ldots" | "dots" | "textellipsis" => "…",
            "ldotsq" => "?..",
            "ldotse" => "!..",
            "glqq" => "„",
            "grqq" => "“",
            "textdegree" => "°",
            "No" => "№",
            "copyright" => "©",
            "skipped" => "<…>",
            _ => "§",
        }
        .to_owned();
    }
    match &caps[0] {
        // babel-russian shorthands become plain Unicode; the LaTeX-group rules may turn them into markers again.
        "\"---" | "\"--*" | "\"--~" | "---" => "—",
        "\"=" => "-",
        "\"," => "\u{202F}",
        "\"~" => "\u{2011}",
        "--" => "–",
        "~" => "\u{A0}",
        "<<" => "«",
        ">>" => "»",
        "``" => return QUOTE_TEX_OPEN.to_string(),
        "''" => "”",
        "\\," => "\u{202F}",
        "\\-" => "\u{AD}",
        other => other,
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stress mark is written as an entity in HTML and as an accent command around its vowel in LaTeX, and LaTeX
    /// accents come back as stress marks on import.
    #[test]
    fn stress_marks_are_exported_and_imported() {
        let text = "в\u{301}о\u{301}т за\u{301}мок";
        assert_eq!(export(text, Format::Html, Format::Plain), "в&#x301;о&#x301;т за&#x301;мок");
        assert_eq!(export("во\u{301}т та\u{301}к", Format::Latex, Format::Plain), "в\\'{о}т т\\'{а}к");
        assert_eq!(import("в\\'{о}т т\\'ак", Format::Latex).0, "во\u{301}т та\u{301}к");
        assert_eq!(export("½ ⅓ ≤ → • 5″ 7\u{A0}€", Format::Latex, Format::Plain), "\\textonehalf{} $\\frac{1}{3}$ $\\leq$ $\\rightarrow$ \\textbullet{} 5$''$ 7~\\texteuro{}");
        assert_eq!(export("½ ≥ ″", Format::Html, Format::Plain), "&frac12; &ge; &Prime;");
    }

    /// The TeX quotes ``` `` ``` and `''` are decoded on import: the opening ones to a marker that returns to LaTeX as
    /// ``` `` ``` (not as “, the same glyph), the closing ones to ”, which returns as `''`. «», „, and “ are written
    /// as they are, also when an author's `\glqq` and `\grqq` are read.
    #[test]
    fn tex_quotes_are_decoded_and_round_trip() {
        let (text, _) = import("``пример'' и <<ёлочки>>, $f''(x)$", Format::Latex);
        assert_eq!(text, "\u{E008}пример” и «ёлочки», $f''(x)$");
        // The guillemets are read from «<<…>>» but written as they are: T2A fonts with utf8 input have them.
        assert_eq!(export(&text, Format::Latex, Format::Latex), "``пример'' и «ёлочки», $f''(x)$");
        assert_eq!(export("«Он сказал: „да“»", Format::Latex, Format::Plain), "«Он сказал: „да“»");
        assert_eq!(export(&text, Format::Plain, Format::Latex), "“пример” и «ёлочки», $f''(x)$");
        assert_eq!(export("“пример”", Format::Html, Format::Plain), "&ldquo;пример&rdquo;");
        assert_eq!(export(&text[..text.find(' ').unwrap()], Format::Html, Format::Latex), "&ldquo;пример&rdquo;");
    }

    #[test]
    fn format_names_round_trip() {
        for f in [Format::Plain, Format::Latex, Format::Html] {
            assert_eq!(f.as_str().parse::<Format>(), Ok(f));
        }
        assert!("rtf".parse::<Format>().is_err());
    }

    #[test]
    fn html_export_escapes_markup_only_across_formats() {
        assert_eq!(export("a\u{A0}— <b>", Format::Html, Format::Plain), "a&nbsp;&mdash; &lt;b&gt;");
        assert_eq!(export("a\u{A0}— <b>", Format::Html, Format::Html), "a&nbsp;&mdash; <b>");
        assert_eq!(export("x", Format::Plain, Format::Html), "x");
    }

    #[test]
    fn html_import_decodes_entities_but_keeps_markup() {
        let (text, warnings) = import("<p>a&nbsp;&mdash; &#8470;&#x41; &lt; &foo;</p>", Format::Html);
        assert_eq!(text, "<p>a\u{A0}— №A &lt; &foo;</p>");
        assert!(warnings.is_empty(), "the markup is protected by a rule now");
        // Entities in the text become punctuation; inside tags, comments, and scripts they stay as they are.
        let (text, _) = import(
            "<a title=\"&quot;x&quot;\">&quot;y&quot; &laquo;z&raquo;</a><!-- &mdash; --><script>s=\"&nbsp;\"</script>",
            Format::Html,
        );
        assert_eq!(text, "<a title=\"&quot;x&quot;\">\"y\" «z»</a><!-- &mdash; --><script>s=\"&nbsp;\"</script>");
    }

    #[test]
    fn latex_round_trip_and_escaping() {
        let src = "в~доме --- и т.\\,д. <<цитата>> \\ldots{} 5\\% \\glqq x\\grqq{} \\dotsc";
        let (text, warnings) = import(src, Format::Latex);
        assert_eq!(text, "в\u{A0}доме — и т.\u{202F}д. «цитата» … 5\\% „x“ \\dotsc");
        assert!(warnings.is_empty());
        assert_eq!(export(&text, Format::Latex, Format::Latex), "в~доме --- и т.\\,д. «цитата» \\ldots{} 5\\% „x“ \\dotsc");
        assert_eq!(export("50% ~", Format::Latex, Format::Plain), "50\\% \\textasciitilde{}");
        assert!(import("$x$ \\skipped{}", Format::Latex).1.is_empty(), "formulae are protected by a rule now");
        assert_eq!(import("\\skipped{}", Format::Latex).0, "<…>");
    }

    #[test]
    fn latex_import_leaves_formulae_verbatim_and_comments_alone() {
        // Outside: «~» is a tie and «---» a dash. Inside a formula, verbatim text, or a comment nothing is decoded.
        let src = "a~b $x~y$ $$--$$ \\[a<<b\\] \\verb|~|, \\verb+---+ \\begin{verbatim}~ --\\end{verbatim} % c~d\n\\$5~";
        let (text, _) = import(src, Format::Latex);
        assert_eq!(
            text,
            "a\u{A0}b $x~y$ $$--$$ \\[a<<b\\] \\verb|~|, \\verb+---+ \\begin{verbatim}~ --\\end{verbatim} % c~d\n\\$5\u{A0}"
        );
    }

    #[test]
    fn latex_documents_split_and_preambles_parse() {
        assert_eq!(split_latex_document("x"), ("", "x", ""));
        let doc = "\\documentclass{article}\n\\begin{document}\nТекст\n\\end{document}\n";
        assert_eq!(split_latex_document(doc), ("\\documentclass{article}\n\\begin{document}", "\nТекст\n", "\\end{document}\n"));
        for p in Preamble::ALL {
            assert_eq!(p.as_str().parse::<Preamble>(), Ok(p));
        }
        assert!("other".parse::<Preamble>().is_err());
        assert!(FULL_PREAMBLE.0.ends_with("\\section{Раздел (туши быка)}\n\n") && MINIMAL_PREAMBLE.1.contains("\\end{document}"));
        for template in [FULL_PREAMBLE.0, MINIMAL_PREAMBLE.0] {
            for name in ["ldotst", "ldotse", "ldotsq"] {
                assert!(template.contains(&format!("\\newcommand{{\\{name}}}")), "{name} is not defined");
            }
            assert!(template.contains("\\providecommand{\\skipped}{\\mbox{<...>}}"));
            assert_eq!(template.matches('{').count(), template.matches('}').count(), "unbalanced braces");
            assert!(template.find("\\newcommand").unwrap() < template.find("\\begin{document}").unwrap());
            // hyperref is the last package loaded.
            assert!(template.rfind("\\usepackage").unwrap() == template.find("\\usepackage{hyperref}").unwrap());
        }
    }

    #[test]
    fn links_are_marked_up_per_format() {
        assert_eq!(link_markup("https://ya.ru/a_b?x=1&y=2", Format::Plain), None);
        assert_eq!(link_markup("https://ya.ru/a_b", Format::Latex).unwrap(), "\\url{https://ya.ru/a_b}");
        assert_eq!(
            link_markup("www.ya.ru/?a=1&b=2", Format::Html).unwrap(),
            r#"<a href="https://www.ya.ru/?a=1&amp;b=2">www.ya.ru/?a=1&amp;b=2</a>"#
        );
    }

    /// The owner's rule: no «…» in plain text, Markdown, or HTML output, only three full stops; LaTeX keeps its
    /// command. An ellipsis in the input, typed or as `&hellip;`, is written the same way; Markdown is not escaped.
    #[test]
    fn the_ellipsis_is_three_full_stops_except_in_latex() {
        for to in [Format::Plain, Format::Markdown, Format::Html] {
            assert_eq!(export("Ну… и что", to, Format::Plain), "Ну... и что", "{to:?}");
        }
        assert_eq!(export("Ну… и что", Format::Latex, Format::Plain), "Ну\\ldots{} и что");
        assert_eq!(import("Ну&hellip; и&nbsp;что", Format::Html).0, "Ну… и\u{A0}что");
        assert_eq!(export("a <b> *c* `d`", Format::Markdown, Format::Plain), "a <b> *c* `d`");
        assert_eq!(import("a &mdash; `b`", Format::Markdown).0, "a &mdash; `b`");
        assert_eq!("markdown".parse::<Format>(), Ok(Format::Markdown));
        assert_eq!(Format::Markdown.as_str(), "markdown");
    }

    #[test]
    fn semantic_markers_expand_per_format() {
        let text: String =
            [DASH_RU, DASH_DIALOGUE, DASH_JOINT, ELLIPSIS_T, ELLIPSIS_Q, ELLIPSIS_E, HYPHEN_BREAKABLE, SKIPPED].iter().collect();
        assert_eq!(export(&text, Format::Plain, Format::Plain), "\u{A0}— —\u{A0}—...?..!..-<...>");
        assert_eq!(export(&text, Format::Markdown, Format::Markdown), "\u{A0}— —\u{A0}—...?..!..-<...>");
        assert_eq!(
            export(&text, Format::Latex, Format::Plain),
            " \"--- \"--* \"--~\\ldotst{}\\ldotsq{}\\ldotse{}\"=\\skipped{}"
        );
        // HTML → HTML: even without cross-format escaping, the «<» of a marker's plain form is escaped.
        assert_eq!(
            export(&text, Format::Html, Format::Html),
            "&nbsp;&mdash; &mdash;&nbsp;&mdash;...?..!..-&lt;...&gt;"
        );
        assert_eq!(export("a\u{2011}b\u{2009}c", Format::Latex, Format::Latex), "a\"~b\\,c");
    }

    /// The English sentence markers (ChkTeX Rules 12, 13): two spaces between sentences in every format but HTML, LaTeX
    /// included for ease of editing; `\@` after a capital and `\ ` after an abbreviation in LaTeX only. An accent over a Latin «i» goes
    /// over the dotless `\i` (ChkTeX Rule 7); a Cyrillic stressed vowel keeps its letter.
    #[test]
    fn english_sentence_markers_and_dotless_accents_expand_per_format() {
        let text = format!("Go.{SENTENCE_SPACE}NASA{SENTENCE_END_AFTER_CAPITAL}.{SENTENCE_SPACE}See e.g.{INTERWORD_SPACE}this.");
        assert_eq!(export(&text, Format::Plain, Format::Plain), "Go.  NASA.  See e.g. this.");
        assert_eq!(export(&text, Format::Markdown, Format::Markdown), "Go.  NASA.  See e.g. this.");
        assert_eq!(export(&text, Format::Html, Format::Plain), "Go.&nbsp; NASA.&nbsp; See e.g. this.");
        assert_eq!(export(&text, Format::Latex, Format::Plain), "Go.  NASA\\@.  See e.g.\\ this.");
        assert_eq!(export("Mari\u{301}a, j\u{301}, мо\u{301}ре", Format::Latex, Format::Plain), "Mar\\'{\\i}a, \\'{\\j}, м\\'{о}ре");
        assert_eq!(import("Mar\\'ia", Format::Latex).0, "Mari\u{301}a");
    }

    #[test]
    fn babel_shorthands_and_custom_macros_are_imported() {
        let (text, _) = import("а \"--- б \"--~в \"=г А.\",Б. \"~ \\ldotst{} \\ldotsq{} \\ldotse{}", Format::Latex);
        assert_eq!(text, "а — б —в -г А.\u{202F}Б. \u{2011} … ?.. !..");
    }
}
