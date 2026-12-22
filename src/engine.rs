//! The replacement engine: applies rules to the text while remembering, byte by byte, which characters were changed
//! and by what class of rule, so that the output pane can colour exactly those characters.
//!
//! Besides ordinary replacements, the engine knows two more kinds of rule (see `rules::Kind`):
//! * **ambiguous** rules do not decide on their own: each place becomes a `Choice` between the original and the
//!   replacement, which the user settles in the output pane;
//! * **flagging** rules change nothing and only draw the user's attention to a place (an abbreviation, a capital in
//!   the middle of a sentence); such a place is a choice whose two variants coincide, shown exactly like any other
//!   ambiguous place, so that the user meets one kind of red mark only;
//! * **protecting** rules mark text (babel macros, LaTeX formulae and commands) that no subsequent rule may touch.
//!
//! A flagging or protecting pattern with capture groups acts on group 1 only, and a match in which group 1 did not
//! take part is ignored: `\d–\d|(–)` flags only the en dashes that stand outside numeric ranges.
//!
//! Text inside a choice is protected as well, so that later rules cannot alter a place the user has yet to judge.

use crate::{
    formats::{self, Format, FragmentEnd, Preamble},
    rules::{
        AMBIGUOUS_IN_LATEX, ChangeClass, Ctx, Kind, RULES, Rep, Rule, Step, URL_PATTERN, VARIANT_SEPARATOR,
        latex_environments_step,
    },
    settings::{Settings, SpaceMode},
};

/// What one byte of the text is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Untouched (`ChangeClass::None`) or changed by a rule of the given class.
    Class(ChangeClass),
    /// Part of the ambiguous place number `n` (an index into `Marked::choices`).
    Choice(u32),
    /// Protected from every later rule, and opaque to them: a babel `",`, a comment, an HTML tag or entity.
    Protected,
    /// Protected as well, but behaving as a word towards its neighbours: a web address or a formula. A later
    /// replacement may touch it (as the `\S` in «См. https://…») as long as it changes none of its bytes.
    Word,
}

impl Mark {
    /// Whether the byte is protected in either way.
    pub fn is_protected(self) -> bool {
        matches!(self, Self::Protected | Self::Word)
    }
}

const UNTOUCHED: Mark = Mark::Class(ChangeClass::None);

/// An ambiguous place: its variants, the one currently shown, and whether the user has decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub rule_id: &'static str,
    pub title: &'static str,
    pub class: ChangeClass,
    /// `variants[0]` is the original text, the rest are the proposed replacements: usually one, several for a
    /// homograph (one per possible stress).
    pub variants: Vec<String>,
    pub chosen: usize,
    pub resolved: bool,
    /// The class of the changes earlier rules made inside the place, or `ChangeClass::None` if it was untouched. The
    /// place is red until the user decides; if the original is kept, it then takes this colour, so that «—» put by
    /// the dash rule and flagged afterwards turns back into a coloured dash once acknowledged.
    pub base: ChangeClass,
}

impl Choice {
    /// The variant currently in force.
    pub fn current(&self) -> &str {
        &self.variants[self.chosen]
    }

    /// A flag (a place to check) has two identical variants: there is nothing to replace, only to keep.
    pub fn is_flag(&self) -> bool {
        self.variants.windows(2).all(|pair| pair[0] == pair[1])
    }
}

/// How `run_step` treats the matches of a step.
#[derive(Clone, Copy)]
enum Mode {
    Replace(ChangeClass),
    Propose { rule: &'static Rule, apply: bool },
    Flag(&'static Rule),
    /// Protect the target; `true` protects it as a word (`Mark::Word`).
    Protect(bool),
}

/// The class of the earlier changes within some marks: the first changed byte decides (a place rarely mixes classes,
/// and one colour per place is all the output pane can show anyway).
fn base_class(marks: &[Mark]) -> ChangeClass {
    marks.iter().find_map(|k| match k { Mark::Class(c) if *c != ChangeClass::None => Some(*c), _ => None }).unwrap_or_default()
}

/// The part of a match a flag or a protection applies to: group 1 if the pattern has groups (`None` if group 1 did
/// not take part in this match), otherwise the whole match.
fn target(caps: &regex::Captures<'_>) -> Option<std::ops::Range<usize>> {
    let range = if caps.len() > 1 { caps.get(1)?.range() } else { caps.get(0)?.range() };
    (!range.is_empty()).then_some(range)
}

/// Text together with one mark per byte. Invariant: marks change only on UTF-8 character boundaries.
#[derive(Clone, Debug, Default)]
pub struct Marked {
    text: String,
    marks: Vec<Mark>,
    choices: Vec<Choice>,
    /// Wrap the protected web addresses into links on export to HTML or LaTeX (the `url_links` rule).
    pub links: bool,
    /// What to do with the preamble of a LaTeX document on export to LaTeX.
    pub preamble: Preamble,
    /// The preamble of the LaTeX input (up to `\begin{document}`) and its ending, cut off before processing.
    pub latex_head: String,
    pub latex_tail: String,
    /// Which spaces replacements must leave alone (see `SpaceMode` and `space_violation`).
    pub space_mode: SpaceMode,
}

/// A whole web address, for recognising the protected runs that `url_links` wraps.
static URL_WHOLE: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(&format!("^(?:{URL_PATTERN})$")).expect("valid regex"));
/// The custom macros of the LaTeX output, defined by `formats::ellipsis_macros!` in the full and minimal preambles.
const CUSTOM_MACROS: [&str; 4] = ["ldotst", "ldotsq", "ldotse", "skipped"];
/// A use of one of them (group 1), not followed by another letter: `\ldotst{}`, but not `\ldotstx`.
static MACRO_USE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"\\(ldotst|ldotsq|ldotse|skipped)(?:[^A-Za-z@]|$)").expect("valid regex")
});
/// A definition of one of them (group 1): `\newcommand{\ldotst}`, `\providecommand\skipped`, `\def\ldotse`, and the
/// starred and robust relatives.
static MACRO_DEFINITION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"\\(?:newcommand|renewcommand|providecommand|DeclareRobustCommand|def)\*?\s*\{?\s*",
        r"\\(ldotst|ldotsq|ldotse|skipped)(?:[^A-Za-z@]|$)"
    ))
    .expect("valid regex")
});
/// A web address anywhere in a run: an ellipsis inside an address is part of it (see `spell_out_ellipses`).
static URL_ANY: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(URL_PATTERN).expect("valid regex"));
/// An ellipsis written as an HTML entity, `&hellip;`, `&#8230;`, or `&#x2026;`, which a browser shows as «…».
static ELLIPSIS_ENTITY: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"&(?:hellip|#0*8230|#[xX]0*2026);").expect("valid regex"));

impl Marked {
    /// Wrap pristine text: every byte is marked as unchanged.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let marks = vec![UNTOUCHED; text.len()];
        Self { text, marks, ..Self::default() }
    }

    /// The current text without any marks, with every choice in its *default* variant.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Apply an unambiguous replacement step; returns the number of matches that changed something.
    pub fn apply(&mut self, step: &Step, class: ChangeClass) -> usize {
        self.run_step(step, Mode::Replace(class))
    }

    /// Record every change the step would make as a choice; `apply` decides which variant is shown by default.
    pub fn propose(&mut self, step: &Step, rule: &'static Rule, apply: bool) -> usize {
        self.run_step(step, Mode::Propose { rule, apply })
    }

    /// Flag every match of the step for the user's attention without changing it; returns the number of flags.
    pub fn flag(&mut self, step: &Step, rule: &'static Rule) -> usize {
        self.run_step(step, Mode::Flag(rule))
    }

    /// Protect every match of the step from all later rules; returns the number of protected places.
    pub fn protect(&mut self, step: &Step) -> usize {
        self.run_step(step, Mode::Protect(false))
    }

    /// Protect every match of the step as a word: later replacements may touch it but not change it.
    pub fn protect_word(&mut self, step: &Step) -> usize {
        self.run_step(step, Mode::Protect(true))
    }

    /// The common loop of `apply`, `propose`, and `protect`.
    ///
    /// For a replacement, the replacement is compared with the original: their common prefix and suffix keep their
    /// old marks, and only the differing middle receives the class. Thus «не знаю» → «не\u{A0}знаю» highlights the
    /// single no-break space, and a pure deletion (merged spaces) highlights nothing.
    fn run_step(&mut self, step: &Step, mode: Mode) -> usize {
        let mut replacer = step.rep.replacer();
        let (src, src_marks) = (&self.text, &self.marks);
        // A contextual replacer (the quotes of a line) may look around its match; it is told which bytes are protected.
        let protected: Vec<u8> = if matches!(step.rep, Rep::Contextual(_)) {
            src_marks.iter().map(|m| match m { Mark::Protected => 2, Mark::Word => 1, _ => 0 }).collect()
        } else {
            Vec::new()
        };
        let ctx = Ctx { text: src, protected: &protected };
        let mut out = String::with_capacity(src.len());
        let mut marks = Vec::with_capacity(src.len());
        let mut new_choices = Vec::new();
        let mut buf = String::new();
        let (mut last, mut changes) = (0, 0);
        let space_mode = self.space_mode;
        for caps in step.re.captures_iter(src) {
            let m = caps.get(0).expect("group 0 always exists");
            // A match starting inside a word already swallowed by the previous choice (see below) is skipped.
            if m.start() < last {
                continue;
            }
            // Copy the untouched gap before the match together with its marks.
            let gap_start = last;
            out.push_str(&src[last..m.start()]);
            marks.extend_from_slice(&src_marks[last..m.start()]);
            last = m.end();
            let old = m.as_str();

            // A match touching protected text or an undecided place is left exactly as it is. Inside a choice the text
            // is still real text, so a stateful replacer (the quote counter) is told about the match all the same;
            // protected text (a babel `",`) is not a quotation and is hidden from it.
            //
            // One exception: a plain replacement (a template or a pure function) may *touch* text protected as a word
            // (a web address, a formula) as long as it does not *change* it. «См. https://…» must get its no-break
            // space after «См.» even though the regex sees the first letter of the address, and «$x$ - y» its dash.
            // Whether only unprotected bytes change is checked once the replacement is known (`changes_protected`).
            // Strictly protected text stays untouchable: the comma of a babel `",` or the `;` of `&lt;` is no comma
            // to put a space after. Stateful replacers keep the strict rule, since merely showing them a protected
            // quote would upset their count, and so do choices, flags, and protection.
            let protected = src_marks[m.range()].iter().any(|k| k.is_protected());
            let in_choice = src_marks[m.range()].iter().any(|k| matches!(k, Mark::Choice(_)));
            let touches_only = protected
                && !in_choice
                && !src_marks[m.range()].contains(&Mark::Protected)
                && matches!(mode, Mode::Replace(_))
                && matches!(step.rep, Rep::Template(_) | Rep::Func(_));
            if (protected && !touches_only) || in_choice {
                if !protected {
                    buf.clear();
                    replacer(&ctx, &caps, &mut buf);
                }
                out.push_str(old);
                marks.extend_from_slice(&src_marks[m.range()]);
                continue;
            }

            // Protection changes no text, only the marks of its target.
            if let Mode::Protect(word) = mode {
                out.push_str(old);
                match target(&caps) {
                    Some(r) => {
                        changes += 1;
                        marks.extend_from_slice(&src_marks[m.start()..r.start]);
                        marks.extend(std::iter::repeat_n(if word { Mark::Word } else { Mark::Protected }, r.len()));
                        marks.extend_from_slice(&src_marks[r.end..m.end()]);
                    }
                    None => marks.extend_from_slice(&src_marks[m.range()]),
                }
                continue;
            }

            // Compute the replacement; an identical one is no change at all.
            buf.clear();
            replacer(&ctx, &caps, &mut buf);

            // A flag changes no text either: its target becomes a choice between two identical variants, which the
            // user can only acknowledge. An empty replacement (from a deciding function) vetoes the flag.
            if let Mode::Flag(rule) = mode {
                out.push_str(old);
                match target(&caps).filter(|_| !buf.is_empty()) {
                    Some(r) => {
                        changes += 1;
                        let id = u32::try_from(self.choices.len() + new_choices.len()).expect("fewer than 4e9 choices");
                        let text = src[r.clone()].to_owned();
                        new_choices.push(Choice {
                            rule_id: rule.id,
                            title: rule.title,
                            class: rule.class,
                            variants: vec![text.clone(), text],
                            chosen: 0,
                            resolved: false,
                            base: base_class(&src_marks[r.clone()]),
                        });
                        marks.extend_from_slice(&src_marks[m.start()..r.start]);
                        marks.extend(std::iter::repeat_n(Mark::Choice(id), r.len()));
                        marks.extend_from_slice(&src_marks[r.end..m.end()]);
                    }
                    None => marks.extend_from_slice(&src_marks[m.range()]),
                }
                continue;
            }
            // No change, a change of protected text, or a change of spaces the space mode protects: the match stays.
            // Each alternative of a proposal is checked; one offending alternative vetoes the whole place.
            if buf == old
                || (touches_only && changes_protected(&src_marks[m.range()], old, &buf))
                || buf.split(VARIANT_SEPARATOR).any(|alt| space_violation(space_mode, old, alt))
            {
                out.push_str(old);
                marks.extend_from_slice(&src_marks[m.range()]);
                continue;
            }
            changes += 1;

            match mode {
                Mode::Replace(class) => {
                    let pre = common_prefix_len(old, &buf);
                    let suf = common_suffix_len(&old[pre..], &buf[pre..]);
                    out.push_str(&buf[..pre]);
                    marks.extend_from_slice(&src_marks[m.start()..m.start() + pre]);
                    let mid = &buf[pre..buf.len() - suf];
                    let old_mid = &old[pre..old.len() - suf];
                    // A wrap: the replacement puts something on both sides of the original, as «55–67» →
                    // «\u{E009}55–67\u{E00A}» does. Then there is neither a common prefix nor a common suffix, yet
                    // the original is intact inside: it keeps its marks (the orange of its dash, say), and only what
                    // was put around it gets this rule's class. Only content counts as a wrap, not a lone space.
                    let wrap = mid.find(old_mid).filter(|_| old_mid.chars().any(char::is_alphanumeric));
                    if let Some(at) = wrap {
                        let inner = m.start() + pre..m.end() - suf;
                        out.push_str(mid);
                        marks.extend(std::iter::repeat_n(Mark::Class(class), at));
                        marks.extend_from_slice(&src_marks[inner]);
                        marks.extend(std::iter::repeat_n(Mark::Class(class), mid.len() - at - old_mid.len()));
                    } else {
                        out.push_str(mid);
                        marks.extend(std::iter::repeat_n(Mark::Class(class), mid.len()));
                    }
                    out.push_str(&buf[buf.len() - suf..]);
                    marks.extend_from_slice(&src_marks[m.end() - suf..m.end()]);
                }
                Mode::Propose { rule, apply } => {
                    // The clickable place should be whole words: «Сирано де», not the bare space, and not «о де»
                    // with the single context letter the regex captured. So the part both variants share is trimmed
                    // first, and then the place is widened back to the word boundaries on either side.
                    //
                    // A replacer may offer several alternatives at once, separated by `VARIANT_SEPARATOR` (the stresses
                    // of a homograph); the shared part is then what the original shares with all of them.
                    let alternatives: Vec<&str> = buf.split(VARIANT_SEPARATOR).collect();
                    let is_word = |c: &char| c.is_alphanumeric() || *c == '\u{301}';
                    let mut pre = alternatives.iter().map(|alt| common_prefix_len(old, alt)).min().unwrap_or(0);
                    let mut suf = alternatives.iter().map(|alt| common_suffix_len(&old[pre..], &alt[pre..])).min().unwrap_or(0);
                    while let Some(c) = old[..pre].chars().next_back().filter(is_word) {
                        pre -= c.len_utf8();
                    }
                    while let Some(c) = old[old.len() - suf..].chars().next().filter(is_word) {
                        suf -= c.len_utf8();
                    }
                    // Widening may reach beyond the match: take back the end of the word from the gap just copied,
                    // and swallow the rest of the word after the match, provided no byte there is protected.
                    let free = |range: std::ops::Range<usize>| src_marks[range].iter().all(|k| matches!(k, Mark::Class(_)));
                    let mut left = String::new();
                    if pre == 0 {
                        let n: usize = src[gap_start..m.start()].chars().rev().take_while(is_word).map(char::len_utf8).sum();
                        if free(m.start() - n..m.start()) {
                            left = out.split_off(out.len() - n);
                            marks.truncate(marks.len() - n);
                        }
                    }
                    let mut right = "";
                    if suf == 0 {
                        let n: usize = src[m.end()..].chars().take_while(is_word).map(char::len_utf8).sum();
                        if free(m.end()..m.end() + n) {
                            right = &src[m.end()..m.end() + n];
                            last = m.end() + n;
                        }
                    }
                    // The shared prefix keeps its marks, then comes the choice, then the shared suffix.
                    out.push_str(&old[..pre]);
                    marks.extend_from_slice(&src_marks[m.start()..m.start() + pre]);
                    let id = u32::try_from(self.choices.len() + new_choices.len()).expect("fewer than 4e9 choices");
                    let variant = |v: &str| format!("{left}{}{right}", &v[pre..v.len() - suf]);
                    let variants: Vec<String> = std::iter::once(old).chain(alternatives.iter().copied()).map(variant).collect();
                    // With several alternatives there is no single replacement to apply by default: the original stays.
                    let chosen = if variants.len() > 2 { 0 } else { usize::from(apply) };
                    // The earlier changes inside the place: the shared parts trimmed off keep their own marks, so only
                    // the middle of the match and the word pieces taken in on either side count.
                    let base = base_class(&src_marks[m.start() + pre - left.len()..m.end() - suf + right.len()]);
                    let choice =
                        Choice { rule_id: rule.id, title: rule.title, class: rule.class, variants, chosen, resolved: false, base };
                    out.push_str(choice.current());
                    marks.extend(std::iter::repeat_n(Mark::Choice(id), choice.current().len()));
                    new_choices.push(choice);
                    out.push_str(&old[old.len() - suf..]);
                    marks.extend_from_slice(&src_marks[m.end() - suf..m.end()]);
                }
                Mode::Flag(_) | Mode::Protect(_) => unreachable!("handled above"),
            }
        }
        // Nothing changed: keep the old buffers and skip copying the tail.
        if changes == 0 {
            return 0;
        }
        out.push_str(&src[last..]);
        marks.extend_from_slice(&src_marks[last..]);
        self.text = out;
        self.marks = marks;
        self.choices.extend(new_choices);
        changes
    }

    /// Split the text into maximal runs of equally marked characters.
    pub fn runs(&self) -> Vec<(Mark, &str)> {
        let mut runs = Vec::new();
        let mut start = 0;
        for i in 1..=self.marks.len() {
            if i == self.marks.len() || self.marks[i] != self.marks[start] {
                runs.push((self.marks[start], &self.text[start..i]));
                start = i;
            }
        }
        runs
    }

    /// All ambiguous places, in the order of their creation.
    pub fn choices(&self) -> &[Choice] {
        &self.choices
    }

    /// The number of places the user has not yet decided, flags included: every red mark counts.
    pub fn pending(&self) -> usize {
        self.choices.iter().filter(|c| !c.resolved).count()
    }

    /// Take over the user's decisions from an earlier run on the same text (after a change of settings or of the output
    /// format). Choices are matched by rule, variants, and their order among equal ones, so that a choice that exists
    /// in both runs keeps its decision even if other choices appeared or vanished around it.
    pub fn adopt_decisions(&mut self, earlier: &Self) {
        let key = |c: &Choice| (c.rule_id, c.variants.clone());
        let mut used = vec![false; earlier.choices.len()];
        for choice in &mut self.choices {
            let found = earlier.choices.iter().enumerate().find(|(i, old)| !used[*i] && key(old) == key(choice));
            if let Some((i, old)) = found {
                used[i] = true;
                choice.chosen = old.chosen;
                choice.resolved = old.resolved;
            }
        }
    }

    /// Settle one place: `variant` 0 keeps the original, 1 (2, …) takes a replacement. Unknown ids are ignored.
    pub fn choose(&mut self, id: usize, variant: usize) {
        if let Some(choice) = self.choices.get_mut(id) {
            choice.chosen = variant.min(choice.variants.len() - 1);
            choice.resolved = true;
        }
    }

    /// Settle every undecided place in the same way. A place with several replacements (the stresses of a homograph)
    /// has no «the» replacement, so «replace all» keeps its original; only the user's own click chooses a stress.
    pub fn resolve_all(&mut self, variant: usize) {
        for id in 0..self.choices.len() {
            if !self.choices[id].resolved {
                let variant = if self.choices[id].variants.len() > 2 { 0 } else { variant };
                self.choose(id, variant);
            }
        }
    }

    /// The text of a run: for a choice, its current variant; otherwise the run itself.
    fn run_text<'a>(&'a self, mark: Mark, run: &'a str) -> &'a str {
        match mark {
            Mark::Choice(id) => self.choices[id as usize].current(),
            _ => run,
        }
    }

    /// One run converted to the output format. Protected text is copied verbatim within its own format: HTML tags,
    /// scripts, and code from HTML to HTML (inside `<script>` an entity such as `&mdash;` would not even be decoded by
    /// the browser), and LaTeX formulae, verbatim text, commands, and comments from LaTeX to LaTeX, where a «×» in a
    /// formula must not become `$\times$` again. A protected web address becomes a link if `links` is set.
    fn export_run(&self, mark: Mark, run: &str, to: Format, from: Format) -> String {
        if mark.is_protected() {
            if self.links && URL_WHOLE.is_match(run) && let Some(link) = formats::link_markup(run, to) {
                return link;
            }
            // Markdown included: its code, addresses, and markup are copied exactly, a «…» in a code span too.
            if to == from && to != Format::Plain {
                return run.to_owned();
            }
        }
        formats::export(self.run_text(mark, run), to, from)
    }

    /// The text put before and after the body on export to LaTeX: the input's own preamble and ending, a template,
    /// or nothing (see `Preamble`). For other output formats the body stands alone.
    fn latex_frame(&self, to: Format) -> (&str, &str) {
        if to != Format::Latex {
            return ("", "");
        }
        match self.preamble {
            Preamble::Keep => (&self.latex_head, &self.latex_tail),
            Preamble::Add => formats::FULL_PREAMBLE,
            Preamble::Minimal => formats::MINIMAL_PREAMBLE,
            Preamble::Remove => ("", ""),
        }
    }

    /// The text converted to the output format run by run, so that the output pane can colour each run.
    ///
    /// From HTML to plain text or Markdown the markup is stripped: tags, comments, scripts, and styles vanish, the text of
    /// `<pre>` and `<code>` stays, the remaining entities (`&lt;`, `&amp;`) are decoded, and `<br>` or the end of a
    /// block (`</p>`, `</li>`, …) becomes a line break unless one already follows it in the source.
    fn exported_runs(&self, to: Format, from: Format) -> Vec<(Mark, String)> {
        let strip = from == Format::Html && matches!(to, Format::Plain | Format::Markdown);
        let mut out = Vec::new();
        // The previous run was an element, whose unprotected closing «>» opens this run and must go.
        let mut drop_gt = false;
        // A line break is owed by a block end and is paid by the first non-empty text after it.
        let mut owed_newline = false;
        for (mark, run) in self.runs() {
            let (mut text, end) = if strip && mark.is_protected() {
                formats::html_fragment_to_plain(run)
            } else {
                (self.export_run(mark, run, to, from), FragmentEnd::Text)
            };
            // By the owner's rule, «…» reaches no output but LaTeX: `formats::export` writes it as three full stops,
            // and this catches what it does not see, protected text copied as it is (Markdown code, HTML attributes,
            // scripts, `<pre>` and `<code>`, also when HTML is stripped to plain text).
            if to != Format::Latex {
                text = spell_out_ellipses(&text, to == Format::Html);
            }
            if drop_gt && let Some(rest) = text.strip_prefix('>') {
                text = rest.to_owned();
            }
            drop_gt = end != FragmentEnd::Text;
            if owed_newline && !text.is_empty() {
                if !text.starts_with(['\n', '\r']) {
                    text.insert(0, '\n');
                }
                owed_newline = false;
            }
            owed_newline |= end == FragmentEnd::Block;
            out.push((mark, text));
        }
        out
    }

    /// The text converted to the output format, with no highlighting: this is what gets copied.
    pub fn export(&self, to: Format, from: Format) -> String {
        let (head, tail) = self.latex_frame(to);
        let body: String = self.exported_runs(to, from).into_iter().map(|(_, text)| text).collect();
        format!("{head}{body}{tail}")
    }

    /// The custom macros of ШиК (`\ldotst`, `\ldotsq`, `\ldotse`, `\skipped`) that the body of the LaTeX output
    /// uses, whether ШиК wrote them or the author did, but whose definition is in neither the preamble nor the ending
    /// put around it (see `Preamble`): such an output does not compile until the macros are defined. A name inside
    /// verbatim text or a comment counts as a use too, an advisory false alarm. Empty for other output formats.
    pub fn undefined_macros(&self, to: Format, from: Format) -> Vec<&'static str> {
        if to != Format::Latex {
            return Vec::new();
        }
        let (head, tail) = self.latex_frame(to);
        let body: String = self.exported_runs(to, from).into_iter().map(|(_, text)| text).collect();
        // The names the frame defines, then those the body uses, in the order of the table.
        let defined: Vec<&str> = MACRO_DEFINITION
            .captures_iter(head)
            .chain(MACRO_DEFINITION.captures_iter(tail))
            .filter_map(|caps| caps.get(1).map(|name| name.as_str()))
            .collect();
        let mut undefined = Vec::new();
        for name in CUSTOM_MACROS {
            let used = MACRO_USE.captures_iter(&body).any(|caps| &caps[1] == name);
            if used && !defined.contains(&name) {
                undefined.push(name);
            }
        }
        undefined
    }

    /// The converted text as HTML for the output pane.
    ///
    /// Everything is coloured at once, in a single pass: every certain change by its class, and every undecided place
    /// (a choice or a flag alike) in red. A place loses its red as soon as the user decides it and takes the colour it
    /// deserves: the class of its rule if a replacement was taken, the class of the earlier changes inside it if the
    /// original was kept, or none. The conversion is done run by run, so the colours survive the change of format.
    pub fn to_html(&self, to: Format, from: Format) -> String {
        let mut html = String::with_capacity(self.text.len() * 2);
        // The LaTeX preamble and ending are shown uncoloured around the body.
        let (head, tail) = self.latex_frame(to);
        html.push_str(&html_escape(head));
        for (mark, text) in self.exported_runs(to, from) {
            let escaped = html_escape(&text);
            match mark {
                Mark::Class(class) if class != ChangeClass::None => {
                    html.push_str(&format!(r#"<span class="chg c-{}">{escaped}</span>"#, class.css()));
                }
                Mark::Choice(id) => {
                    let choice = &self.choices[id as usize];
                    // A replacement really taken shows its rule's class; a kept original (or an acknowledged flag,
                    // whose variants coincide) shows what earlier rules did there, if anything.
                    let replaced = choice.current() != choice.variants[0];
                    let state = match (choice.resolved, replaced, choice.base) {
                        (false, _, _) => "amb amb-pending".to_owned(),
                        (true, true, _) => format!("amb chg c-{}", choice.class.css()),
                        (true, false, ChangeClass::None) => "amb".to_owned(),
                        (true, false, base) => format!("amb chg c-{}", base.css()),
                    };
                    html.push_str(&format!(r#"<span class="{state}" data-choice="{id}">{escaped}</span>"#));
                }
                _ => html.push_str(&escaped),
            }
        }
        html.push_str(&html_escape(tail));
        html
    }
}

/// Whether replacing `old` (whose marks are `marks`) by `new` would alter protected text. The part that changes is
/// what lies between the common prefix and suffix of the two strings. It alters protected text if it contains a
/// protected byte, or, when nothing is removed and something is only inserted, if the insertion point lies inside a
/// protected run (protected bytes on both sides): «сайт.Рф» within an address must not become «сайт. Рф».
fn changes_protected(marks: &[Mark], old: &str, new: &str) -> bool {
    let pre = common_prefix_len(old, new);
    let suf = common_suffix_len(&old[pre..], &new[pre..]);
    let (start, end) = (pre, old.len() - suf);
    let is_protected = |i: usize| marks.get(i).is_some_and(|k| k.is_protected());
    if start < end {
        (start..end).any(is_protected)
    } else {
        start > 0 && is_protected(start - 1) && is_protected(start)
    }
}

/// Whether replacing `old` by `new` would touch spaces that the space mode protects. Only the part that changes counts
/// (what lies between the common prefix and suffix): «не знаю» → «не⍽знаю» changes « » into «⍽».
/// * `KeepAll`: no whitespace may be removed, added, or changed, line breaks included;
/// * `KeepSpecial`: no special space (anything but an ordinary space, a tab, or a line break) may be removed or changed;
///   ordinary spaces may still become no-break ones, and new spaces may be inserted.
fn space_violation(mode: SpaceMode, old: &str, new: &str) -> bool {
    let pre = common_prefix_len(old, new);
    let suf = common_suffix_len(&old[pre..], &new[pre..]);
    let old_mid = &old[pre..old.len() - suf];
    // A semantic marker stands for the spaces it will print (U+E000 is «⍽— »), so the new part is judged in its plain
    // form: «Москва⍽— столица» → «Москва\u{E000}столица» keeps its no-break space and is no violation.
    let new_mid = formats::export(&new[pre..new.len() - suf], Format::Plain, Format::Plain);
    let spaces = |s: &str, special_only: bool| -> Vec<char> {
        s.chars().filter(|c| c.is_whitespace() && !(special_only && matches!(c, ' ' | '\t' | '\n' | '\r'))).collect()
    };
    match mode {
        SpaceMode::Clean => false,
        // The sequence of whitespace characters must stay exactly the same.
        SpaceMode::KeepAll => spaces(old_mid, false) != spaces(&new_mid, false),
        // Every special space of the old part must survive, each kind at least as many times as before.
        SpaceMode::KeepSpecial => {
            let new_special = spaces(&new_mid, true);
            let old_special = spaces(old_mid, true);
            old_special.iter().any(|c| {
                old_special.iter().filter(|x| *x == c).count() > new_special.iter().filter(|x| *x == c).count()
            })
        }
    }
}

/// Length in bytes of the common prefix of two strings, counted in whole characters.
fn common_prefix_len(a: &str, b: &str) -> usize {
    a.chars().zip(b.chars()).take_while(|(x, y)| x == y).map(|(c, _)| c.len_utf8()).sum()
}

/// Length in bytes of the common suffix of two strings, counted in whole characters.
fn common_suffix_len(a: &str, b: &str) -> usize {
    a.chars().rev().zip(b.chars().rev()).take_while(|(x, y)| x == y).map(|(c, _)| c.len_utf8()).sum()
}

/// Escape text for insertion into HTML.
/// `text` with every «…» written as three full stops, and in HTML output every ellipsis entity too, except inside
/// web addresses, which the change would break (an ellipsis right after an address lies outside it, see
/// `URL_PATTERN`). Text without an ellipsis is returned as it is.
fn spell_out_ellipses(text: &str, html: bool) -> String {
    let has_entity = html && ELLIPSIS_ENTITY.is_match(text);
    if !text.contains('…') && !has_entity {
        return text.to_owned();
    }
    let spell_out = |piece: &str| {
        let dots = piece.replace('…', "...");
        if has_entity { ELLIPSIS_ENTITY.replace_all(&dots, "...").into_owned() } else { dots }
    };
    let mut out = String::with_capacity(text.len() + 8);
    let mut last = 0;
    for address in URL_ANY.find_iter(text) {
        out.push_str(&spell_out(&text[last..address.start()]));
        out.push_str(address.as_str());
        last = address.end();
    }
    out.push_str(&spell_out(&text[last..]));
    out
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Make invisible spaces visible for menus and tooltips: «⍽» for a no-break space, «·» for a narrow one.
pub fn visible_spaces(s: &str) -> String {
    s.replace('\u{A0}', "⍽").replace(['\u{202F}', '\u{2009}'], "·")
}

/// How many changes one rule made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleCount {
    pub id: &'static str,
    pub title: &'static str,
    pub class: ChangeClass,
    pub kind: Kind,
    pub n: usize,
}

/// The result of one press of the «Оттипографить» button.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub marked: Marked,
    pub counts: Vec<RuleCount>,
    pub warnings: Vec<String>,
}

impl Outcome {
    /// Total number of unambiguous changes of a given class.
    pub fn total(&self, class: ChangeClass) -> usize {
        self.counts.iter().filter(|c| c.class == class && c.kind == Kind::Replace).map(|c| c.n).sum()
    }
}

/// The whole pipeline: import from the input format, normalise line endings, run the enabled rules in order.
pub fn typograph(input: &str, settings: &Settings) -> Outcome {
    // A LaTeX document is split into its preamble, body, and ending; only the body is typographed, and the export
    // puts back the preamble or a template, as the settings say.
    let input = input.replace("\r\n", "\n");
    let (head, body, tail) =
        if settings.input_format == Format::Latex { formats::split_latex_document(&input) } else { ("", input.as_str(), "") };
    let (text, warnings) = formats::import(body, settings.input_format);
    let mut marked = Marked::new(text);
    marked.links = settings.is_enabled("url_links") && settings.input_format != Format::Html;
    marked.preamble = settings.latex_preamble;
    marked.latex_head = head.to_owned();
    marked.latex_tail = tail.to_owned();
    marked.space_mode = settings.space_mode;
    // The LaTeX environments the user listed are protected before any rule runs, so that even the protections of
    // formulae and commands find them taken.
    if settings.input_format == Format::Latex && let Some(step) = latex_environments_step(&settings.latex_protected_envs) {
        marked.protect(&step);
    }
    let mut counts = Vec::new();
    for rule in RULES.iter().filter(|r| settings.is_active(r)) {
        // Some replacements only ask when the output is LaTeX (the ruble sign has no glyph in the standard fonts).
        let kind = if settings.output_format == Format::Latex && AMBIGUOUS_IN_LATEX.contains(&rule.id) {
            Kind::Ambiguous
        } else {
            rule.kind
        };
        // Each kind of rule goes through its own entry point of the engine.
        let n: usize = rule
            .steps
            .iter()
            .map(|step| match kind {
                Kind::Replace => marked.apply(step, rule.class),
                Kind::Ambiguous => marked.propose(step, rule, settings.aggressive),
                Kind::Flag => marked.flag(step, rule),
                Kind::Protect => marked.protect(step),
                Kind::ProtectWord => marked.protect_word(step),
            })
            .sum();
        if n > 0 {
            counts.push(RuleCount { id: rule.id, title: rule.title, class: rule.class, kind, n });
        }
    }
    Outcome { marked, counts, warnings }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{Rep, Scope, Step, rule_by_id};
    use regex::Regex;

    /// By the owner's rule «…» reaches no output but LaTeX, protected text included: Markdown code, HTML attributes,
    /// `<code>`, `<pre>`, scripts, and ellipsis entities, also when HTML is stripped to plain text. Inside a web
    /// address it stays; LaTeX output keeps its macro, and LaTeX verbatim text and formulae their «…».
    #[test]
    fn the_ellipsis_character_reaches_only_latex_output() {
        let cases: [(Format, &str); 4] = [
            (Format::Plain, "Так… и `код…`"),
            (Format::Markdown, "Так… и `код…` и [ссылка…](https://a.ru/x…y)"),
            (
                Format::Html,
                "<p title=\"Так&hellip;\">Так… &#8230;</p><code>а…</code><pre>б&#x2026;</pre><script>x='…'</script>",
            ),
            (Format::Latex, "Так… \\verb|а…| $б…$ % в…\n"),
        ];
        for preset in ["convert", "proof"] {
            for (from, text) in cases {
                for to in [Format::Plain, Format::Markdown, Format::Html] {
                    let mut settings = Settings { input_format: from, output_format: to, ..Settings::default() };
                    settings.apply_preset(preset);
                    settings.sync_auto_rules();
                    let marked = typograph(text, &settings).marked;
                    let output = marked.export(to, from);
                    let without_address = output.replace("https://a.ru/x…y", "");
                    let forms = ["…", "&hellip;", "&#8230;", "&#x2026;"];
                    let leak = forms.iter().any(|form| without_address.contains(form));
                    assert!(!leak, "{preset} {from:?}→{to:?}: {output:?}");
                    assert!(!marked.to_html(to, from).replace("https://a.ru/x…y", "").contains('…'));
                }
            }
        }
        let markdown =
            Settings { input_format: Format::Markdown, output_format: Format::Markdown, ..Settings::default() };
        let marked = typograph(cases[1].1, &markdown).marked;
        let expected = "Так... и\u{A0}`код...` и\u{A0}[ссылка...](https://a.ru/x…y)";
        assert_eq!(marked.export(Format::Markdown, Format::Markdown), expected);
        let mut latex = Settings { input_format: Format::Latex, output_format: Format::Latex, ..Settings::default() };
        latex.sync_auto_rules();
        let marked = typograph(cases[3].1, &latex).marked;
        assert_eq!(marked.export(Format::Latex, Format::Latex), "Так\\ldotst{} \\verb|а…| $б…$ % в…\n");
    }

    /// The custom macros are reported while the preamble that would define them is missing: kept from a plain input
    /// (none), removed, or the input's own without them; not with the full or minimal preamble, a preamble of the input
    /// that defines them, or for another output format.
    #[test]
    fn custom_macros_without_a_definition_are_reported() {
        let mut settings = Settings { output_format: Format::Latex, ..Settings::default() };
        settings.sync_auto_rules();
        let mut marked = typograph("Так... Кто?..", &settings).marked;
        assert_eq!(marked.undefined_macros(Format::Latex, Format::Plain), ["ldotst", "ldotsq"]);
        assert!(marked.undefined_macros(Format::Plain, Format::Plain).is_empty());
        for (preamble, expected) in [(Preamble::Remove, 2), (Preamble::Minimal, 0), (Preamble::Add, 0)] {
            marked.preamble = preamble;
            assert_eq!(marked.undefined_macros(Format::Latex, Format::Plain).len(), expected, "{preamble:?}");
        }

        let mut latex = Settings { input_format: Format::Latex, output_format: Format::Latex, ..Settings::default() };
        latex.sync_auto_rules();
        let body = "\\begin{document}\nТак... конец\n\\end{document}\n";
        let bare = typograph(&format!("\\documentclass{{article}}\n{body}"), &latex).marked;
        assert_eq!(bare.undefined_macros(Format::Latex, Format::Latex), ["ldotst"]);
        let defined = format!("\\documentclass{{article}}\n\\newcommand{{\\ldotst}}{{...}}\n{body}");
        assert!(typograph(&defined, &latex).marked.undefined_macros(Format::Latex, Format::Latex).is_empty());

        // `\skipped` comes from an accepted `latex_skipped` (strict preset).
        let mut strict = Settings { output_format: Format::Latex, ..Settings::default() };
        strict.apply_preset("strict");
        strict.sync_auto_rules();
        let mut quoted = typograph("Он писал: «Так <...> и было».", &strict).marked;
        quoted.resolve_all(1);
        assert_eq!(quoted.undefined_macros(Format::Latex, Format::Plain), ["skipped"]);
    }

    fn step(pattern: &str, template: &'static str) -> Step {
        Step { re: Regex::new(pattern).unwrap(), rep: Rep::Template(template) }
    }

    const fn class(c: ChangeClass) -> Mark {
        Mark::Class(c)
    }

    /// Markdown through the whole pipeline: the prose is typographed as plain text, but code, link addresses, list
    /// markers, the front matter, a hard line break, and every backtick are kept. The same text read as plain text
    /// shows what the protection holds back: a dialogue dash for the list hyphen, dashes and quotation marks in the
    /// code, and the hard line break lost.
    #[test]
    fn markdown_input_keeps_its_markup_and_typographs_its_prose() {
        let source = "---\ntitle: a - b\n---\n- пункт - один...\n\nКод `a -- b` и [ссылка](http://x.ru/a--b) - всё.  \n\
            ```\nx = \"a - b\"...\n```\n";
        let mut settings = crate::settings::Settings::default();
        settings.input_format = Format::Markdown;
        settings.output_format = Format::Markdown;
        settings.sync_auto_rules();
        assert!(settings.is_enabled("protect_markdown"));
        let markdown = typograph(source, &settings).marked.export(Format::Markdown, Format::Markdown);
        assert_eq!(
            markdown,
            "---\ntitle: a - b\n---\n- пункт\u{A0}— один...\n\nКод `a -- b` и\u{A0}[ссылка](http://x.ru/a--b)\u{A0}— всё.  \n\
             ```\nx = \"a - b\"...\n```\n"
        );
        // Plain text input, the same options otherwise: no protection, so the markup is treated as prose.
        settings.input_format = Format::Plain;
        settings.sync_auto_rules();
        assert!(!settings.is_enabled("protect_markdown"));
        let plain = typograph(source, &settings).marked.export(Format::Markdown, Format::Plain);
        assert_eq!(
            plain,
            "---\ntitle: a\u{A0}— b\n---\n—\u{A0}пункт\u{A0}— один...\n\nКод `a — b` и\u{A0}[ссылка](http://x.ru/a--b)\u{A0}— \
             всё.\n```\nx = «a\u{A0}— b»...\n```\n"
        );
    }

    /// Step D2 through the whole pipeline: on each page, with every rule ticked (paranoia), a Russian passage is
    /// changed only by rules whose scope serves that page; on the Russian page some Russian-only rules do act, and on
    /// the others some International rules do, so that neither half of the assertion holds vacuously.
    #[test]
    fn a_page_runs_only_the_rules_of_its_language() {
        let passage = "Он сказал: \"Привет - мир\" в 1991-1999 гг... А.С.Пушкин , 5000 руб. 3x4 (c) и т.д.";
        for locale in ["ru", "uk", "en", "fr", "int"] {
            let mut settings = crate::settings::Settings::default();
            settings.apply_preset("paranoia");
            settings.locale = Some(locale.to_owned());
            let outcome = typograph(passage, &settings);
            let scope_of = |count: &RuleCount| rule_by_id(count.id).unwrap().scope;
            let foreign: Vec<&str> =
                outcome.counts.iter().filter(|c| !scope_of(c).serves(locale)).map(|c| c.id).collect();
            assert!(foreign.is_empty(), "on the {locale} page: {foreign:?}");
            let expected = if locale == "ru" { Scope::Russian } else { Scope::International };
            assert!(outcome.counts.iter().any(|c| scope_of(c) == expected), "{locale}: none of {expected:?}");
        }
    }

    #[test]
    fn only_the_differing_middle_is_marked() {
        let mut m = Marked::new("не знаю");
        assert_eq!(m.apply(&step(r"(не) ", "${1}\u{A0}"), ChangeClass::Space), 1);
        assert_eq!(m.runs(), vec![(UNTOUCHED, "не"), (class(ChangeClass::Space), "\u{A0}"), (UNTOUCHED, "знаю")]);
    }

    #[test]
    fn deletions_and_no_ops_are_not_highlighted() {
        let mut m = Marked::new("а  б");
        assert_eq!(m.apply(&step(r" {2,}", " "), ChangeClass::Space), 1);
        assert_eq!(m.runs(), vec![(UNTOUCHED, "а б")]);
        assert_eq!(m.apply(&step(r"а", "а"), ChangeClass::Other), 0);
        assert!(Marked::new("").runs().is_empty());
    }

    #[test]
    fn earlier_marks_survive_later_steps() {
        let mut m = Marked::new("a-b");
        m.apply(&step("-", "—"), ChangeClass::Punct);
        m.apply(&step("b", "c"), ChangeClass::Other);
        assert_eq!(
            m.runs(),
            vec![(UNTOUCHED, "a"), (class(ChangeClass::Punct), "—"), (class(ChangeClass::Other), "c")]
        );
    }

    #[test]
    fn html_rendering_escapes_and_colours() {
        let mut m = Marked::new("<a> - b");
        m.apply(&step(" - ", " — "), ChangeClass::Punct);
        assert_eq!(m.to_html(Format::Plain, Format::Plain), r#"&lt;a&gt; <span class="chg c-punct">—</span> b"#);
        assert_eq!(m.export(Format::Html, Format::Plain), "&lt;a&gt; &mdash; b");
        assert_eq!(visible_spaces("a\u{A0}b\u{202F}c"), "a⍽b·c");
    }

    #[test]
    fn protected_text_is_skipped_by_later_rules() {
        let mut m = Marked::new("А.\",Б. и,В");
        assert_eq!(m.protect(&step(r#"","#, "")), 1);
        assert_eq!(m.apply(&step(r"([,])([А-Яа-я])", "${1} ${2}"), ChangeClass::Space), 1);
        assert_eq!(m.text(), "А.\",Б. и, В");
        assert_eq!(m.to_html(Format::Plain, Format::Plain), r#"А.&quot;,Б. и,<span class="chg c-space"> </span>В"#);
    }

    #[test]
    fn ambiguous_places_become_choices_in_both_modes() {
        let rule = rule_by_id("hyphen_de").unwrap();
        // Cautious mode: the original stays, but the place is pending and shown in red.
        let mut cautious = Marked::new("Сирано де Бержерак");
        assert_eq!(cautious.propose(&rule.steps[0], rule, false), 1);
        assert_eq!(cautious.export(Format::Plain, Format::Plain), "Сирано де Бержерак");
        assert_eq!(cautious.pending(), 1);
        assert_eq!(
            cautious.to_html(Format::Plain, Format::Plain),
            r#"<span class="amb amb-pending" data-choice="0">Сирано де</span> Бержерак"#
        );
        // A later rule cannot reach inside the undecided place.
        assert_eq!(cautious.apply(&step(r"о д", "о-д"), ChangeClass::Other), 0);
        // Aggressive mode: the replacement is shown by default.
        let mut aggressive = Marked::new("шлю де поклон");
        aggressive.propose(&rule.steps[0], rule, true);
        assert_eq!(aggressive.export(Format::Plain, Format::Plain), "шлю-де поклон");
        assert_eq!(aggressive.choices()[0].variants, ["шлю де".to_owned(), "шлю-де".to_owned()]);
        // One-sided hyphens: the place is widened to whole words, but a shared space with the next word stays out.
        let orphan = rule_by_id("orphan_hyphen").unwrap();
        let mut m = Marked::new("красно- белый, сине -зелёный");
        let n: usize = orphan.steps.iter().map(|s| m.propose(s, orphan, false)).sum();
        assert_eq!(n, 2);
        assert_eq!(m.choices()[0].variants, ["красно-".to_owned(), "красно\u{A0}—".to_owned()]);
        assert_eq!(m.choices()[1].variants, ["сине -зелёный".to_owned(), "сине\u{A0}— зелёный".to_owned()]);
    }

    #[test]
    fn flags_change_nothing_and_target_group_one() {
        let rule = rule_by_id("odd_dashes").unwrap();
        // `\d[ \t\u{A0}]*–[ \t\u{A0}]*\d|…|(–)`: the range «5–10» is matched without group 1 and is not flagged.
        let mut m = Marked::new("стр. 5–10, Москва–Петербург");
        assert_eq!(m.flag(&rule.steps[0], rule), 1);
        assert_eq!(m.text(), "стр. 5–10, Москва–Петербург");
        assert_eq!(m.choices()[0].variants, ["–".to_owned(), "–".to_owned()]);
        assert!(m.choices()[0].is_flag());
        // A flag is an undecided place like any other: red, and counted among the pending ones.
        assert_eq!(m.pending(), 1);
        assert!(m.to_html(Format::Plain, Format::Plain).contains(r#"<span class="amb amb-pending" data-choice="0">–</span>"#));
        m.resolve_all(1);
        assert_eq!(m.pending(), 0);
        // Acknowledged, it changed nothing and nothing changed it before: no colour at all.
        assert!(m.to_html(Format::Plain, Format::Plain).contains(r#"<span class="amb" data-choice="0">–</span>"#));
        assert_eq!(m.export(Format::Plain, Format::Plain), "стр. 5–10, Москва–Петербург");
        // An empty replacement from a deciding function is a veto.
        let marks = rule_by_id("repeated_marks").unwrap();
        let mut m = Marked::new("Что?! Ура!!! Да??");
        assert_eq!(m.flag(&marks.steps[0], marks), 1);
        assert_eq!(m.choices()[0].variants[0], "??");
    }

    #[test]
    fn red_comes_first_and_the_earlier_colour_after_the_decision() {
        // The dash rule changes «-» into «–» (punctuation), and a flag then lands on that very dash.
        let rule = rule_by_id("odd_dashes").unwrap();
        let mut m = Marked::new("а - б, в");
        m.apply(&step(" - ", " – "), ChangeClass::Punct);
        m.apply(&step(", ", ",\u{A0}"), ChangeClass::Space);
        assert_eq!(m.flag(&rule.steps[0], rule), 1);
        assert_eq!(m.choices()[0].base, ChangeClass::Punct);
        // One pass: the certain change is coloured at once, beside the red undecided place.
        let html = m.to_html(Format::Plain, Format::Plain);
        assert!(html.contains(r#"<span class="amb amb-pending" data-choice="0">–</span>"#), "{html}");
        assert!(html.contains(r#"<span class="chg c-space">"#), "{html}");
        // Once kept, the place loses its red and takes the colour of the dash rule.
        m.choose(0, 0);
        assert!(m.to_html(Format::Plain, Format::Plain).contains(r#"<span class="amb chg c-punct" data-choice="0">–</span>"#));

        // A proposal over an earlier change behaves alike: the capital «Ш», put by a rule of class «прочее», lies
        // inside the place «Шлю де» once the place is widened to whole words.
        let de = rule_by_id("hyphen_de").unwrap();
        let mut p = Marked::new("шлю де поклон");
        p.apply(&step("ш", "Ш"), ChangeClass::Other);
        assert_eq!(p.propose(&de.steps[0], de, false), 1);
        assert_eq!(p.choices()[0].base, ChangeClass::Other);
        p.choose(0, 0);
        assert!(p.to_html(Format::Plain, Format::Plain).contains(r#"<span class="amb chg c-other" data-choice="0">Шлю де</span>"#));
    }

    #[test]
    fn protection_targets_group_one() {
        // `\\%|(…|%[^\n]*)`: an escaped percent is matched but not protected, a comment is protected; the formula is
        // protected by its own rule, whose escapes and comments likewise protect nothing.
        let math = rule_by_id("protect_latex_math").unwrap();
        let comments = rule_by_id("protect_latex_comments").unwrap();
        let mut m = Marked::new("5 \\% и $a - b$ % комментарий - тут");
        assert_eq!(m.protect_word(&math.steps[0]), 1);
        assert_eq!(m.protect(&comments.steps[0]), 1);
        assert_eq!(m.apply(&step(r" - ", " — "), ChangeClass::Punct), 0);
        assert_eq!(m.apply(&step(r"(\d) \\%", "${1}\u{202F}\\%"), ChangeClass::Space), 1);
        assert_eq!(m.text(), "5\u{202F}\\% и $a - b$ % комментарий - тут");
    }

    #[test]
    fn protected_html_is_exported_verbatim() {
        let rule = rule_by_id("protect_html").unwrap();
        let mut m = Marked::new("<script>x = \"a — b\";</script> a — b <a title=\"в — г\">");
        m.protect(&rule.steps[0]);
        assert_eq!(
            m.export(Format::Html, Format::Html),
            "<script>x = \"a — b\";</script> a &mdash; b <a title=\"в — г\">"
        );
    }

    #[test]
    fn html_is_stripped_when_converted_to_plain_text() {
        // Tags, comments, and scripts vanish, the text of <pre> stays with its entities decoded, <br> and the ends of
        // paragraphs become line breaks (but are not doubled when the source already breaks the line there).
        let mut settings = Settings::default();
        settings.input_format = Format::Html;
        settings.output_format = Format::Plain;
        settings.sync_auto_rules();
        let html = "<p class=\"x\">Один &mdash; два</p><p>Три<br/>четыре &lt;пять&gt; &amp; шесть</p>\n\
                    <!-- комментарий --><script>if (a<b) x();</script><pre>a &lt; b</pre>конец <b>жирно</b>";
        let outcome = typograph(html, &settings);
        let plain = outcome.marked.export(Format::Plain, Format::Html);
        assert_eq!(plain, "Один\u{A0}— два\nТри\nчетыре <пять> & шесть\na < b\nконец жирно");
        // The output pane shows the same text, escaped for HTML and without any tags of the source.
        let shown = outcome.marked.to_html(Format::Plain, Format::Html);
        assert!(!shown.contains("&lt;p") && !shown.contains("script") && shown.contains("&lt;пять&gt;"));
    }

    #[test]
    fn html_input_is_typographed_around_its_markup() {
        // Entities in the text become punctuation, quotes right after a tag open a quotation, attributes and
        // scripts stay as they are, and the result is valid HTML again.
        let mut settings = Settings::default();
        settings.input_format = Format::Html;
        settings.output_format = Format::Html;
        settings.sync_auto_rules();
        let input = "<p class=\"x - y\">Он - врач, &quot;друг&quot; в <b>\"доме\"</b></p><script>s = \"a - b\";</script>";
        let out = typograph(input, &settings);
        assert_eq!(
            out.marked.export(Format::Html, Format::Html),
            "<p class=\"x - y\">Он&nbsp;&mdash; врач, &laquo;друг&raquo; в&nbsp;<b>&laquo;доме&raquo;</b></p><script>s = \"a - b\";</script>"
        );
    }

    #[test]
    fn decisions_carry_over_to_a_new_run_of_the_same_text() {
        let rule = rule_by_id("hyphen_de").unwrap();
        let mut first = Marked::new("он де ушёл, она де пришла");
        first.propose(&rule.steps[0], rule, false);
        first.choose(1, 1);
        let mut second = Marked::new("он де ушёл, она де пришла");
        second.propose(&rule.steps[0], rule, false);
        second.adopt_decisions(&first);
        assert_eq!(second.export(Format::Plain, Format::Plain), "он де ушёл, она-де пришла");
        assert_eq!(second.pending(), 1);
    }

    #[test]
    fn replacements_may_touch_protected_text_but_never_change_it() {
        let urls = rule_by_id("protect_urls").unwrap();
        let mut m = Marked::new("См. https://сайт.Рф/a - b и $x$ - y");
        m.protect_word(&urls.steps[0]);
        m.protect_word(&rule_by_id("protect_latex_math").unwrap().steps[0]);
        // The space after «См.» touches the address and changes: allowed.
        assert_eq!(m.apply(&step(r"(См\.)[ \t]*(\S)", "${1}\u{A0}${2}"), ChangeClass::Space), 1);
        // An insertion inside the address («сайт. Рф») and a change of its own characters («/a - b») are refused.
        assert_eq!(m.apply(&step(r"([а-яё]{2})\.([А-ЯЁ])", "${1}. ${2}"), ChangeClass::Space), 0);
        assert_eq!(m.apply(&step(r"/a", "/A"), ChangeClass::Other), 0);
        // A dash between the address and the next word is outside it and is placed.
        assert_eq!(m.apply(&step(r"(\S) - ", "${1} — "), ChangeClass::Punct), 2);
        assert_eq!(m.text(), "См.\u{A0}https://сайт.Рф/a — b и $x$ — y");
        // Pure deletions next to protected text are fine as well; a stateful replacer still never sees protected text.
        assert!(!changes_protected(&[Mark::Word, UNTOUCHED], "a ", "a"));
        assert!(changes_protected(&[Mark::Word, Mark::Word], "ab", "a b"));
        assert!(!changes_protected(&[UNTOUCHED, Mark::Word], " b", "\u{A0}b"));
        // Strictly protected text is not even touched: the comma of a babel `",` gets no space after it.
        let babel = rule_by_id("protect_babel_quotes").unwrap();
        let mut m = Marked::new("А.\",Б.");
        m.protect(&babel.steps[0]);
        assert_eq!(m.apply(&step(r"([,;!?])([А-ЯЁа-яё])", "${1} ${2}"), ChangeClass::Space), 0);
    }

    /// A replacement that wraps the original keeps the original's marks inside and colours only the wrapping.
    #[test]
    fn a_wrapping_replacement_keeps_the_marks_inside() {
        let mut m = Marked::new("стр. 55-67");
        m.apply(&step(r"(\d)-(\d)", "${1}–${2}"), ChangeClass::Dash);
        m.apply(&step(r"(\d+–\d+)", "\u{E009}${1}\u{E00A}"), ChangeClass::Space);
        assert_eq!(
            m.runs(),
            vec![
                (UNTOUCHED, "стр. "),
                (class(ChangeClass::Space), "\u{E009}"),
                (UNTOUCHED, "55"),
                (class(ChangeClass::Dash), "–"),
                (UNTOUCHED, "67"),
                (class(ChangeClass::Space), "\u{E00A}"),
            ]
        );
        // A lone space found inside the replacement is no wrap: the whole new part takes the class.
        let mut s = Marked::new("а б");
        s.apply(&step(r"а б", "а\u{A0}— б"), ChangeClass::Dash);
        assert_eq!(s.runs(), vec![(UNTOUCHED, "а"), (class(ChangeClass::Dash), "\u{A0}—"), (UNTOUCHED, " б")]);
    }

    /// The guard of the space modes looks only at the changed middle and through semantic markers.
    #[test]
    fn space_violations_are_judged_by_the_changed_part() {
        use SpaceMode::*;
        assert!(!space_violation(Clean, "а  б", "а б"));
        assert!(space_violation(KeepAll, "а  б", "а б"));
        assert!(space_violation(KeepAll, "не знаю", "не\u{A0}знаю"));
        assert!(!space_violation(KeepAll, "а - б", "а — б"));
        assert!(!space_violation(KeepAll, "Москва\u{A0}— столица", "Москва\u{E000}столица"));
        assert!(space_violation(KeepSpecial, "а\u{A0}б", "а б"));
        assert!(space_violation(KeepSpecial, "5\u{202F}000", "5\u{A0}000"));
        assert!(!space_violation(KeepSpecial, "не знаю", "не\u{A0}знаю"));
        assert!(!space_violation(KeepSpecial, "а  б", "а б"));
        assert!(!space_violation(KeepSpecial, "Москва\u{A0}— столица", "Москва\u{E000}столица"));
    }

    /// The three space modes on a whole text: clean everything, keep the special spaces, keep every space.
    #[test]
    fn space_modes_shape_the_whole_run() {
        let text = "Он  пришёл\u{202F}вчера в 5 часов. А\u{A0}он - нет";
        let run = |mode: SpaceMode| {
            // The reset of special spaces is in no preset: it is ticked here to show what each mode does with it.
            let mut settings = Settings::default();
            settings.set_enabled("reset_special_spaces", true);
            settings.space_mode = mode;
            typograph(text, &settings).marked.export(Format::Plain, Format::Plain)
        };
        let whitespace = |s: &str| s.chars().filter(|c| c.is_whitespace()).collect::<String>();
        // Clean: the double space is merged and the narrow no-break space reset.
        let clean = run(SpaceMode::Clean);
        assert!(clean.contains("пришёл вчера") && !clean.contains("  "), "{clean:?}");
        assert!(clean.ends_with("он\u{A0}— нет"), "{clean:?}");
        // KeepSpecial: the reset is switched off and ordinary spaces are cleaned, so the narrow space stays; the dash
        // still gets its no-break space.
        let special = run(SpaceMode::KeepSpecial);
        assert!(special.contains("пришёл\u{202F}вчера") && !special.contains("  "), "{special:?}");
        assert!(special.ends_with("он\u{A0}— нет"), "{special:?}");
        // KeepAll: not one whitespace character is added, removed, or changed; the hyphen still becomes a dash.
        let all = run(SpaceMode::KeepAll);
        assert_eq!(whitespace(&all), whitespace(text), "{all}");
        assert!(all.ends_with("он — нет"), "{all:?}");
    }

    /// «Сохранять табуляцию»: with the rule on, tabs survive the trimming and merging of spaces.
    #[test]
    fn tabs_are_kept_on_request() {
        let mut settings = Settings::default();
        assert_eq!(typograph("один\tдва  три", &settings).marked.text(), "один два три");
        settings.set_enabled("keep_tabs", true);
        assert_eq!(typograph("один\tдва  три", &settings).marked.text(), "один\tдва три");
    }

    /// The no-break ranges and the hard hyphen: invisible in plain text, `\\mbox` and `"~` in LaTeX, `<nobr>` in HTML.
    #[test]
    fn nobr_markers_export_per_format() {
        let mut settings = Settings::default();
        let text = "Стр. 55–67, 3-й раз";
        let latex = |s: &Settings| typograph(text, s).marked.export(Format::Latex, Format::Plain);
        settings.output_format = Format::Latex;
        assert_eq!(latex(&settings), "Стр.~\\mbox{55--67}, 3\"~й раз");
        let out = typograph(text, &settings).marked;
        assert_eq!(out.export(Format::Plain, Format::Plain), "Стр.\u{A0}55–67, 3-й раз");
        assert_eq!(out.export(Format::Html, Format::Plain), "Стр.&nbsp;<nobr>55&ndash;67</nobr>, <nobr>3-й</nobr> раз");
    }

    /// English sentences keep their two spaces in LaTeX output (for ease of editing; TeX reads them as one), and the
    /// LaTeX corrections still apply: `\@` after a capital at a sentence end, `\ ` after an abbreviation. With the
    /// option of double spacing off, one space remains.
    #[test]
    fn english_sentence_spaces_are_kept_in_latex_output() {
        let mut settings = Settings { locale: Some("en".to_owned()), output_format: Format::Latex, ..Settings::default() };
        settings.sync_auto_rules();
        let latex = |s: &Settings| typograph("Ask NASA. Then go. It works, e.g. here.", s).marked.export(Format::Latex, Format::Plain);
        assert_eq!(latex(&settings), "Ask NASA\\@.  Then go.  It works, e.g.\\ here.");
        settings.sentence_double_space = false;
        assert_eq!(latex(&settings), "Ask NASA\\@. Then go. It works, e.g.\\ here.");
    }

    #[test]
    fn latex_formulae_and_verbatim_text_survive_untouched() {
        // Dashes, quotes, and spaces inside formulae and verbatim text stay exactly as in the source, while the text
        // around them is typographed; a comment with a dollar sign opens no formula.
        let mut settings = Settings::default();
        settings.apply_preset("proof");
        settings.input_format = Format::Latex;
        settings.output_format = Format::Latex;
        settings.sync_auto_rules();
        let src = "Он - врач, $a - b = 3 x 4$, \\[x  -  y\\], \\verb|a - \"b\"| и \\verb+ - + \
                   \\begin{verbatim}\n5 - 9 \"q\"\n\\end{verbatim} % цена $5 - 6\n5 - 9 \"ок\"";
        let out = typograph(src, &settings).marked.export(Format::Latex, Format::Latex);
        assert_eq!(
            out,
            "Он \"--- врач, $a - b = 3 x 4$, \\[x  -  y\\], \\verb|a - \"b\"| и~\\verb+ - + \
             \\begin{verbatim}\n5 - 9 \"q\"\n\\end{verbatim} % цена $5 - 6\n\\mbox{5--9} «ок»"
        );
    }

    #[test]
    fn latex_preamble_is_kept_replaced_or_removed() {
        let mut settings = Settings::default();
        settings.input_format = Format::Latex;
        settings.output_format = Format::Latex;
        settings.sync_auto_rules();
        let doc = "\\documentclass{article}\n\\usepackage[a4paper]{geometry}\n\\begin{document}\nОн - врач\n\\end{document}\n";
        // Commands are protected as words: «см. \url{…}» and «рис. \ref{…}» are tied, the commands stay intact.
        let mut proof = settings.clone();
        proof.apply_preset("proof");
        let refs = typograph("см. \\url{https://ya.ru}, рис. \\ref{f-1} и \\verb|a - b| - да", &proof).marked;
        assert_eq!(refs.export(Format::Latex, Format::Latex), "см.~\\url{https://ya.ru}, рис.~\\ref{f-1} и~\\verb|a - b| \"--- да");
        let mut marked = typograph(doc, &settings).marked;
        // The preamble is not typographed: «a4paper» and the commands stay; the body is.
        assert_eq!(
            marked.export(Format::Latex, Format::Latex),
            "\\documentclass{article}\n\\usepackage[a4paper]{geometry}\n\\begin{document}\nОн \"--- врач\n\\end{document}\n"
        );
        assert_eq!(marked.export(Format::Plain, Format::Latex), "\nОн\u{A0}— врач\n");
        marked.preamble = Preamble::Remove;
        assert_eq!(marked.export(Format::Latex, Format::Latex), "\nОн \"--- врач\n");
        marked.preamble = Preamble::Minimal;
        assert!(marked.export(Format::Latex, Format::Latex).starts_with(formats::MINIMAL_PREAMBLE.0));
        marked.preamble = Preamble::Add;
        let full = marked.export(Format::Latex, Format::Latex);
        assert!(full.contains("\\maketitle") && full.ends_with("\\end{document}\n") && !full.contains("geometry}\n\\begin{document}\nОн"));
        assert!(marked.to_html(Format::Latex, Format::Latex).contains("\\maketitle"));
    }

    #[test]
    fn web_addresses_are_kept_and_become_links_on_request() {
        let mut settings = Settings::default();
        settings.apply_preset("proof");
        let text = "См.: https://ru.wikipedia.org/wiki/Ёж_(значения)?a=1&b=2-3. Или www.ya.ru, - так";
        let mut marked = typograph(text, &settings).marked;
        assert_eq!(
            marked.export(Format::Plain, Format::Plain),
            "См.: https://ru.wikipedia.org/wiki/Ёж_(значения)?a=1&b=2-3. Или\u{A0}www.ya.ru,\u{A0}— так"
        );
        assert!(marked.export(Format::Html, Format::Plain).contains(
            r#"<a href="https://ru.wikipedia.org/wiki/Ёж_(значения)?a=1&amp;b=2-3">https://ru.wikipedia.org/wiki/Ёж_(значения)?a=1&amp;b=2-3</a>."#
        ));
        assert!(marked.export(Format::Latex, Format::Plain).contains("\\url{www.ya.ru}"));
        marked.links = false;
        assert!(marked.export(Format::Latex, Format::Plain).contains("Ёж\\_(значения)"));
    }

    #[test]
    fn unresolved_quotes_become_choices_and_resolved_ones_do_not() {
        let mut settings = Settings::default();
        settings.apply_preset("punct");
        let outcome = typograph("отель \"Броненосец \"Потёмкин\"\nэкран 5\" и \"цитата", &settings);
        assert_eq!(outcome.marked.text(), "отель «Броненосец „Потёмкин“»\nэкран 5\" и\u{A0}\"цитата");
        assert_eq!(outcome.marked.pending(), 2);
        assert!(outcome.marked.choices().iter().all(|c| c.rule_id == "quotes_unresolved"));
    }

    #[test]
    fn tex_quotes_survive_the_apostrophe_and_become_russian_quotes() {
        // The bug found against ChkTeX Rules 32, 33, 34: `apostrophe` took the first `'` of `''` for an apostrophe.
        let mut settings = Settings { input_format: Format::Latex, output_format: Format::Latex, ..Settings::default() };
        settings.sync_auto_rules();
        // Preset 0 converts only: the quotes come back exactly as they were.
        settings.apply_preset("convert");
        let text = "Это ``пример'' и it's.";
        assert_eq!(typograph(text, &settings).marked.export(Format::Latex, Format::Latex), text);
        // From preset 2 on, the English pair becomes Russian quotes and the real apostrophe still gets its «’».
        settings.apply_preset("punct");
        let out = typograph(text, &settings).marked;
        assert_eq!(out.export(Format::Latex, Format::Latex), "Это «пример» и~it’s.");
        assert_eq!(out.export(Format::Plain, Format::Latex), "Это «пример» и\u{A0}it’s.");
    }

    #[test]
    fn ruble_sign_is_replaced_but_only_offered_in_latex_output() {
        let mut settings = Settings::default();
        settings.set_enabled("ruble_sign", true);
        let plain = typograph("5 руб.", &settings);
        assert_eq!(plain.marked.export(Format::Plain, Format::Plain), "5\u{A0}₽");
        settings.output_format = Format::Latex;
        settings.sync_auto_rules();
        let latex = typograph("5 руб. и 3\u{A0}₽", &settings);
        assert_eq!(latex.marked.export(Format::Latex, Format::Plain), "5~руб. и~3~₽");
        assert_eq!(latex.marked.choices()[0].variants, ["руб.".to_owned(), "₽".to_owned()]);
        assert_eq!(latex.marked.pending(), 2, "a choice and a flag on «₽»");
        assert!(latex.marked.choices()[1].is_flag());
    }

    #[test]
    fn choosing_settles_places_and_gives_them_their_colour() {
        let rule = rule_by_id("hyphen_de").unwrap();
        let mut m = Marked::new("он де ушёл, она де пришла");
        assert_eq!(m.propose(&rule.steps[0], rule, false), 2);
        m.choose(0, 1);
        m.choose(99, 1); // ignored
        assert_eq!(m.pending(), 1);
        assert_eq!(m.export(Format::Plain, Format::Plain), "он-де ушёл, она де пришла");
        m.resolve_all(0);
        assert_eq!(m.pending(), 0);
        assert!(m.choices()[1].resolved && m.choices()[1].chosen == 0);
        let html = m.to_html(Format::Plain, Format::Plain);
        assert!(html.contains(r#"<span class="amb chg c-dash" data-choice="0">он-де</span>"#), "{html}");
        assert!(html.contains(r#"<span class="amb" data-choice="1">она де</span>"#), "{html}");
    }

    #[test]
    fn pipeline_counts_changes_per_rule_and_class() {
        let mut settings = Settings::default();
        settings.apply_preset("proof");
        let out = typograph("Он - врач\r\nи \"друг\"", &settings);
        assert_eq!(out.marked.text(), "Он\u{A0}— врач\nи\u{A0}«друг»");
        assert!(out.total(ChangeClass::Space) >= 2);
        // The dash counts as a dash, the two quotes as punctuation, and no word was changed.
        assert_eq!((out.total(ChangeClass::Dash), out.total(ChangeClass::Punct), out.total(ChangeClass::Word)), (1, 2, 0));
        assert!(out.counts.iter().any(|c| c.id == "quotes" && c.n == 2));
    }

    #[test]
    fn pipeline_proposes_in_cautious_and_applies_in_aggressive_mode() {
        let mut settings = Settings::default();
        settings.apply_preset("strict");
        let cautious = typograph("Кто то пришёл", &settings);
        assert_eq!(cautious.marked.export(Format::Plain, Format::Plain), "Кто то пришёл");
        assert_eq!(cautious.marked.pending(), 1);
        settings.aggressive = true;
        let aggressive = typograph("Кто то пришёл", &settings);
        assert_eq!(aggressive.marked.export(Format::Plain, Format::Plain), "Кто-то пришёл");
        assert_eq!(aggressive.total(ChangeClass::Other), 0, "choices are not counted as certain changes");
    }

    #[test]
    fn latex_babel_chain_runs_after_spacing_rules() {
        // Strict preset plus the opt-in LaTeX group: the dash, ellipsis, and hyphen markers must see the text after
        // the no-break spaces are placed, and must leave no stray `~` before `"---`.
        let mut settings = Settings::default();
        settings.apply_preset("strict");
        for id in ["dash_dialogue", "dash_russian", "dash_joint", "ellipsis_macros", "ellipsis_unicode_macro", "latex_hyphens"] {
            settings.set_enabled(id, true);
        }
        let input = "- Это 1-ый раз, - сказал А.С.Пушкин... Северо-западный ветер, закон Бойля—Мариотта?.. Кто-то!..";
        let out = typograph(input, &settings);
        assert_eq!(
            out.marked.export(Format::Latex, Format::Plain),
            r#""--* Это 1"~й раз, "--- сказал А.\,С.\,Пушкин\ldotst{} Северо"=западный ветер, закон Бойля"--~Мариотта\ldotsq{} Кто"=то\ldotse{}"#
        );
        // The same result in plain text looks exactly as without the LaTeX group.
        assert!(out.marked.export(Format::Plain, Format::Plain).starts_with("—\u{A0}Это 1-й раз,\u{A0}— сказал"));
    }
}
