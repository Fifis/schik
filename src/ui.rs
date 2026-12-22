//! Browser glue: wires the static page in `web/index.html` to the engine. This is thin plumbing only; all logic lives
//! in the platform-independent modules, which are unit-tested natively.
//!
//! The page keeps one `State` in a thread-local cell (WebAssembly in the browser is single-threaded). Event handlers
//! are Rust closures handed to the browser and deliberately leaked with `forget()`: they must live as long as the page.

use crate::{
    engine::{self, Marked, html_escape, visible_spaces},
    formats::Format,
    rules::{ChangeClass, GROUPS, Kind, PRESETS, RULES},
    settings::{EnglishVariety, Notice, Settings, SpaceMode},
};
use std::{
    cell::RefCell,
    fmt::Write as _,
    hash::{DefaultHasher, Hash, Hasher},
};
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    ClipboardEvent, Document, Element, Event, EventTarget, HtmlAnchorElement, HtmlInputElement, HtmlSelectElement,
    HtmlTextAreaElement, KeyboardEvent,
};

/// The result of the last processing, kept so that switching the output format re-renders without re-processing.
struct LastRun {
    marked: Marked,
    input_format: Format,
    /// Hash of the input text and the settings: the same pair is not processed twice.
    key: u64,
    /// Hash of the input text alone: when only the settings changed, the user's decisions are carried over.
    text_key: u64,
}

/// A hash of anything hashable, for the duplicate-run guard.
fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Everything the page remembers during a session.
#[derive(Default)]
struct State {
    settings: Settings,
    last: Option<LastRun>,
    last_plain: String,
    stats: crate::stats::SessionStats,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

// ── Small DOM helpers ────────────────────────────────────────────────────────────────────────────────────────────

fn window() -> web_sys::Window {
    web_sys::window().expect("no window")
}

fn doc() -> Document {
    window().document().expect("no document")
}

fn by_id(id: &str) -> Element {
    doc().get_element_by_id(id).unwrap_or_else(|| panic!("#{id} is missing in index.html"))
}

/// All elements matching a CSS selector.
fn select_all(selector: &str) -> Vec<Element> {
    let list = doc().query_selector_all(selector).expect("valid selector");
    (0..list.length()).filter_map(|i| list.get(i)?.dyn_into::<Element>().ok()).collect()
}

/// Attach an event handler that lives for the lifetime of the page.
fn on(target: &EventTarget, event: &str, handler: impl FnMut(Event) + 'static) {
    let closure = Closure::<dyn FnMut(Event)>::new(handler);
    target.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref()).expect("add listener");
    closure.forget();
}

/// Milliseconds since the page was opened, for timing.
fn now() -> f64 {
    window().performance().map_or(0.0, |p| p.now())
}

/// Append a timestamped line to the log at the bottom of the page.
fn log(message: &str) {
    let el = by_id("log");
    let time = String::from(js_sys::Date::new_0().to_locale_time_string("ru-RU"));
    let _ = el.append_with_str_1(&format!("[{time}] {message}\n"));
    el.set_scroll_top(el.scroll_height());
}

// ── Interface messages ───────────────────────────────────────────────────────────────────────────────────────────

thread_local! {
    /// The runtime catalogue of the page's language: the `msg.*` keys of web/i18n/<locale>.json,
    /// which tools/shared/localise.py embeds as `<script type="application/json" id="messages">` (UNIFY §5.3). Read
    /// once; a page without it (or with a malformed one) shows the keys themselves rather than failing.
    static MESSAGES: serde_json::Map<String, serde_json::Value> = doc()
        .get_element_by_id("messages")
        .and_then(|element| element.text_content())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
}

/// The message `key` of the page's language with each `{name}` replaced by its value, as `t()` in shared/i18n.js
/// does. An unknown key yields the key itself. The messages here avoid plural agreement ("замен: 3"), so a plural
/// object, should one appear, is read in its "other" form. The texts that come from the engine (rule titles and hints,
/// group headings, preset names, space modes, and class labels) are read through `localised` instead; the session
/// statistics remain Russian.
fn msg(key: &str, params: &[(&str, &str)]) -> String {
    fill(lookup(key), params)
}

/// The same for insertion as HTML: the message's own text is escaped, the parameters are inserted as given, so the
/// caller passes them already escaped (or as deliberate markup, such as a bold count).
fn msg_html(key: &str, params: &[(&str, &str)]) -> String {
    fill(html_escape(&lookup(key)), params)
}

/// A settings-file notice in the page's language (`msg.notice.<code>`), or its Russian text if the catalogue lacks it.
fn notice_text(notice: &Notice) -> String {
    let key = format!("notice.{}", notice.code);
    let wording = lookup(&key);
    if wording == key {
        return notice.text.clone();
    }
    let params: Vec<(&str, &str)> = notice.params.iter().map(|(name, value)| (*name, value.as_str())).collect();
    fill(wording, &params)
}

/// The text of `key` in the page's catalogue, or `russian` (the engine's own wording) if the catalogue lacks it, as
/// for the rules that serve the Russian page only. Unlike `msg`, it fills no `{name}`: rule hints quote LaTeX braces.
fn localised(key: &str, russian: &str) -> String {
    let wording = lookup(key);
    if wording == key { russian.to_owned() } else { wording }
}

/// The title of a rule in the page's language (`msg.rule.<id>.title`).
fn rule_title(id: &str, russian: &str) -> String {
    localised(&format!("rule.{id}.title"), russian)
}

fn lookup(key: &str) -> String {
    MESSAGES.with(|messages| match messages.get(key) {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(serde_json::Value::Object(forms)) => {
            forms.get("other").and_then(|form| form.as_str()).unwrap_or(key).to_owned()
        }
        _ => key.to_owned(),
    })
}

fn fill(mut text: String, params: &[(&str, &str)]) -> String {
    for (name, value) in params {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

// ── Reading and writing the controls ─────────────────────────────────────────────────────────────────────────────

/// The checked radio button of a group, parsed as a format.
fn read_format(name: &str) -> Format {
    select_all(&format!("input[name='{name}']:checked"))
        .first()
        .and_then(|el| el.dyn_ref::<HtmlInputElement>()?.value().parse().ok())
        .unwrap_or_default()
}

fn write_format(name: &str, format: Format) {
    for el in select_all(&format!("input[name='{name}']")) {
        if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
            input.set_checked(input.value() == format.as_str());
        }
    }
}

/// The interface locale of the page, which the generator writes into `<html data-locale>`: «ru», «uk», «en», «fr»,
/// or «int» for the International page. A page without it (an ungenerated template) restricts no rule.
fn page_locale() -> Option<String> {
    doc().document_element().and_then(|root| root.get_attribute("data-locale"))
}

/// Copy the state of the radio buttons and checkboxes into the settings.
fn read_settings_from_dom(settings: &mut Settings) {
    settings.input_format = read_format("input-format");
    settings.output_format = read_format("output-format");
    settings.aggressive = select_all("input[name='ambiguity'][value='apply']:checked").first().is_some();
    if let Some(select) = by_id("latex-preamble").dyn_ref::<HtmlSelectElement>() {
        settings.latex_preamble = select.value().parse().unwrap_or_default();
    }
    // The space mode: the checked radio button at the top of the «Пробелы» group.
    let mode = select_all("input[name='space-mode']:checked").first().and_then(|el| el.dyn_ref::<HtmlInputElement>().map(HtmlInputElement::value));
    settings.space_mode = mode.as_deref().and_then(SpaceMode::parse).unwrap_or_default();
    // The variety of English: the checked radio button above the presets (shown on the English page only).
    let variety = select_all("input[name='english-variety']:checked").first().and_then(|el| el.dyn_ref::<HtmlInputElement>().map(HtmlInputElement::value));
    settings.english_variety = variety.as_deref().and_then(EnglishVariety::parse).unwrap_or_default();
    // Two spaces between English sentences: the checkbox under the variety (see `Settings::sentence_double_space`).
    if let Some(input) = by_id("sentence-double-space").dyn_ref::<HtmlInputElement>() {
        settings.sentence_double_space = input.checked();
    }
    if let Some(input) = by_id("latex-envs").dyn_ref::<HtmlInputElement>() {
        settings.latex_protected_envs = input.value();
    }
    for el in select_all("input[data-rule]") {
        if let (Some(input), Some(id)) = (el.dyn_ref::<HtmlInputElement>(), el.get_attribute("data-rule")) {
            settings.set_enabled(&id, input.checked());
        }
    }
    settings.preset = settings.matching_preset();
}

/// Show the settings on the page: formats, checkboxes, and the highlighted preset button.
fn write_settings_to_dom(settings: &Settings) {
    write_format("input-format", settings.input_format);
    write_format("output-format", settings.output_format);
    if let Some(select) = by_id("latex-preamble").dyn_ref::<HtmlSelectElement>() {
        select.set_value(settings.latex_preamble.as_str());
        select.set_disabled(settings.output_format != Format::Latex);
    }
    for el in select_all("input[name='ambiguity']") {
        if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
            input.set_checked((input.value() == "apply") == settings.aggressive);
        }
    }
    for el in select_all("input[data-rule]") {
        if let (Some(input), Some(id)) = (el.dyn_ref::<HtmlInputElement>(), el.get_attribute("data-rule")) {
            input.set_checked(settings.is_enabled(&id));
        }
    }
    for el in select_all("input[name='space-mode']") {
        if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
            input.set_checked(input.value() == settings.space_mode.as_str());
        }
    }
    for el in select_all("input[name='english-variety']") {
        if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
            input.set_checked(input.value() == settings.english_variety.as_str());
        }
    }
    if let Some(input) = by_id("sentence-double-space").dyn_ref::<HtmlInputElement>() {
        input.set_checked(settings.sentence_double_space);
    }
    if let Some(input) = by_id("latex-envs").dyn_ref::<HtmlInputElement>() {
        input.set_value(&settings.latex_protected_envs);
    }
    grey_out_rules(settings);
    highlight_preset(settings.preset.as_deref());
}

/// Grey out the checkboxes of the rules the other settings switch off (see `Settings::suppresses`): the space mode,
/// the variety of English, the formats. Their ticks stay, so that returning to «Удалить лишние пробелы» or to the
/// other variety restores everything as it was.
fn grey_out_rules(settings: &Settings) {
    for el in select_all("input[data-rule]") {
        let (Some(input), Some(id)) = (el.dyn_ref::<HtmlInputElement>(), el.get_attribute("data-rule")) else { continue };
        let off = crate::rules::rule_by_id(&id).is_some_and(|rule| settings.suppresses(rule));
        input.set_disabled(off);
        if let Some(label) = el.parent_element() {
            let _ = label.class_list().toggle_with_force("off", off);
        }
    }
    sync_group_toggle();
}

/// The master checkbox of «Проверять базовый синтаксис LaTeX» shows its rules at a glance: ticked if all are ticked,
/// half-ticked if some are, and greyed out with them when the input is not LaTeX.
fn sync_group_toggle() {
    let members: Vec<HtmlInputElement> =
        select_all("input[data-group-member]").into_iter().filter_map(|el| el.dyn_into::<HtmlInputElement>().ok()).collect();
    let ticked = members.iter().filter(|input| input.checked()).count();
    if let Some(master) = select_all("input[data-group-toggle]").into_iter().find_map(|el| el.dyn_into::<HtmlInputElement>().ok()) {
        master.set_checked(ticked == members.len() && ticked > 0);
        master.set_indeterminate(ticked > 0 && ticked < members.len());
        master.set_disabled(members.iter().all(HtmlInputElement::disabled));
    }
}

fn highlight_preset(active: Option<&str>) {
    for el in select_all("button[data-preset]") {
        let is_active = el.get_attribute("data-preset").as_deref() == active;
        let _ = el.class_list().toggle_with_force("active", is_active);
    }
}

/// Generate the grouped checkbox list from the rule registry; the small numbers show which presets include a rule,
/// a question mark a rule whose places the user decides (an ambiguous replacement or a place to check: both are
/// shown in red alike), and a padlock a protecting rule.
fn build_rule_list(settings: &Settings) {
    let mut html = String::new();
    // A page shows only the rules serving its locale (see `rules::Scope`); a group left without rules is left out.
    let served = |rule: &&crate::rules::Rule| settings.serves(rule);
    for (group, group_key) in GROUPS.into_iter().zip(crate::rules::GROUP_KEYS) {
        if !RULES.iter().filter(served).any(|r| r.group == group) {
            continue;
        }
        // The LaTeX syntax group has a master checkbox in its heading, which ticks or unticks all its rules.
        let master = group == crate::rules::G_LATEX_SYNTAX;
        let heading = localised(&format!("group.{group_key}"), group);
        if master {
            let _ = write!(html, r#"<fieldset><legend><label><input type="checkbox" data-group-toggle> {}</label></legend>"#, html_escape(&heading));
        } else {
            let _ = write!(html, "<fieldset><legend>{}</legend>", html_escape(&heading));
        }
        // The space mode opens the «Пробелы» group: three mutually exclusive radio buttons on one line.
        if group == GROUPS[0] {
            html.push_str(r#"<div class="space-mode" role="radiogroup">"#);
            for mode in SpaceMode::ALL {
                let label = localised(&format!("space-mode.{}", mode.as_str()), mode.label());
                let _ = write!(html, r#"<label><input type="radio" name="space-mode" value="{}"> {}</label>"#, mode.as_str(), html_escape(&label));
            }
            html.push_str("</div>");
        }
        for rule in RULES.iter().filter(served).filter(|r| r.group == group) {
            let badges: Vec<String> = settings
                .rule(rule.id)
                .map(|s| PRESETS.iter().filter(|p| s.presets.iter().any(|x| x == p.id)).map(|p| p.number.to_string()))
                .into_iter()
                .flatten()
                .chain(match rule.kind {
                    Kind::Replace => None,
                    Kind::Ambiguous | Kind::Flag => Some("?".to_owned()),
                    Kind::Protect | Kind::ProtectWord => Some("🔒".to_owned()),
                })
                .collect();
            let _ = write!(
                html,
                r#"<label class="rule" title="{tip}"><input type="checkbox" data-rule="{id}"{member}><span class="swatch c-{css}"></span>{title}<small>{badges}</small><span class="hint" aria-hidden="true">[?]</span></label>"#,
                // The tooltip of the whole row, «id: hint», shows on hovering over any part of it (as
                // `Rule::tooltip`); the hint is the page's translation, or the Russian one of the registry.
                tip = html_escape(&format!("{}: {}", rule.id, localised(&format!("rule.{}.hint", rule.id), rule.hint))),
                id = rule.id,
                member = if master { " data-group-member" } else { "" },
                css = rule.class.css(),
                title = html_escape(&rule_title(rule.id, rule.title)),
                badges = badges.join(" "),
            );
        }
        html.push_str("</fieldset>");
    }
    by_id("rules").set_inner_html(&html);
}

/// The name of a preset in the page's language (`msg.preset-name.<id>`), or its Russian label; an unknown identifier
/// is shown as it stands.
fn preset_name(id: &str) -> String {
    let russian = PRESETS.iter().find(|p| p.id == id).map_or(id, |p| p.label);
    localised(&format!("preset-name.{id}"), russian)
}

/// The session-statistics line under the report, in the page's language: the counts (`msg.stats`), the three rules that
/// fired most often (`msg.stats-top`), and the favourite preset with its button number (`msg.stats-preset`). Each
/// sentence is filled separately, so that a rule title quoting «{…}» cannot be mistaken for a placeholder of another.
fn session_summary(stats: &crate::stats::SessionStats) -> String {
    let (texts, sentences) = (stats.texts.to_string(), stats.sentences.to_string());
    let changes = stats.changes().to_string();
    let mut line = msg("stats", &[("texts", &texts), ("sentences", &sentences), ("changes", &changes)]);
    let top: Vec<String> =
        stats.top_rules(3).iter().map(|&(id, title, count)| format!("{} ×{count}", rule_title(id, title))).collect();
    if !top.is_empty() {
        line.push(' ');
        line.push_str(&msg("stats-top", &[("rules", &top.join("; "))]));
    }
    if let Some(favourite) = stats.favourite_preset() {
        let preset = match favourite.and_then(|id| PRESETS.iter().find(|p| p.id == id)) {
            Some(p) => format!("{}. {}", p.number, preset_name(p.id)),
            None => lookup("stats-own-preset"),
        };
        line.push(' ');
        line.push_str(&msg("stats-preset", &[("preset", &preset)]));
    }
    line
}

/// One button per preset.
fn build_preset_buttons() {
    let mut html = String::new();
    for p in PRESETS {
        let _ = write!(html, r#"<button type="button" data-preset="{}">{}. {}</button>"#, p.id, p.number, html_escape(&preset_name(p.id)));
    }
    by_id("presets").set_inner_html(&html);
}

// ── Actions ──────────────────────────────────────────────────────────────────────────────────────────────────────

/// The «Оттипографить» button: read the controls, typograph the left pane, show the result on the right.
fn process_clicked() {
    let input = by_id("input").dyn_into::<HtmlTextAreaElement>().expect("#input is a textarea").value();
    STATE.with_borrow_mut(|st| {
        read_settings_from_dom(&mut st.settings);
        highlight_preset(st.settings.preset.as_deref());

        // Skip the work if neither the text nor the settings changed since the last run (protects from double clicks).
        let key = hash_of((&input, st.settings.to_json()));
        let text_key = hash_of(&input);
        if st.last.as_ref().is_some_and(|last| last.key == key) {
            log(&msg("unchanged", &[]));
            clear_stale();
            return;
        }

        // Run the engine and time it.
        let started = now();
        let mut outcome = engine::typograph(&input, &st.settings);
        let elapsed = now() - started;

        // The same text with other settings: the places the user has already decided keep their decisions.
        if let Some(last) = st.last.as_ref().filter(|last| last.text_key == text_key) {
            outcome.marked.adopt_decisions(&last.marked);
        }

        // Update the session statistics.
        let preset = st.settings.preset.clone();
        st.stats.record(&input, &outcome, preset.as_deref());

        // Report: certain changes by class, the ambiguous places, the rules that fired, then the session.
        let total: usize = outcome.counts.iter().filter(|c| c.kind == Kind::Replace).map(|c| c.n).sum();
        let ambiguous = outcome.marked.choices().len();
        let class_label = |c: &ChangeClass| localised(&format!("class.{}", c.css()), c.label());
        let by_class: Vec<String> =
            ChangeClass::CHANGES.iter().map(|c| format!("{} — {}", class_label(c), outcome.total(*c))).collect();
        let mut fired = outcome.counts.clone();
        fired.sort_by(|a, b| b.n.cmp(&a.n));
        let fired: Vec<String> = fired.iter().map(|c| format!("{} ×{}", rule_title(c.id, c.title), c.n)).collect();
        let (total_text, ambiguous_text) = (total.to_string(), ambiguous.to_string());
        let milliseconds = format!("{elapsed:.1}");
        let counts = msg_html("report", &[
            ("total", &format!("<b>{total}</b>")),
            ("classes", &html_escape(&by_class.join(", "))),
            ("ambiguous", &format!("<b>{ambiguous}</b>")),
            ("characters", &input.chars().count().to_string()),
            ("milliseconds", &milliseconds),
        ]);
        let report = format!(
            "<div>{counts}</div><div>{}</div><div>{}</div>",
            html_escape(&fired.join("; ")),
            html_escape(&session_summary(&st.stats)),
        );
        by_id("report").set_inner_html(&report);
        for warning in &outcome.warnings {
            log(&msg("warning", &[("text", warning.as_str())]));
        }
        let figures = [("total", total_text.as_str()), ("ambiguous", &ambiguous_text), ("milliseconds", &milliseconds)];
        log(&msg("processed", &figures));
        if ambiguous > 0 {
            log(&msg("ambiguous-hint", &[]));
        }

        st.last = Some(LastRun { marked: outcome.marked, input_format: st.settings.input_format, key, text_key });
        render_output(st);
        note_undefined_macros(st);
        clear_stale();
    });
}

/// Say in the journal which custom macros (`\\ldotst`, `\\skipped`, …) the LaTeX output uses without the chosen
/// preamble defining them (`Marked::undefined_macros`); such an output does not compile as it stands. Said after
/// each run and each change of the preamble, not at every re-rendering.
fn note_undefined_macros(st: &State) {
    let Some(last) = &st.last else { return };
    let names = last.marked.undefined_macros(read_format("output-format"), last.input_format);
    if !names.is_empty() {
        let list: Vec<String> = names.iter().map(|name| format!("\\{name}")).collect();
        log(&msg("undefined-macros", &[("macros", &list.join(", "))]));
    }
}

/// A change of the input or output format processes the text at once, unlike every other control (decision D5 of the
/// triad): the journal names the reason, if there is one to give, then the run follows as if «Оттипографить» had been
/// pressed, keeping the decisions already made. An empty input is left alone. Must not be called while `STATE` is
/// borrowed.
fn reprocess_after(reason: Option<&str>) {
    let input = by_id("input").dyn_into::<HtmlTextAreaElement>().expect("#input is a textarea").value();
    if input.is_empty() {
        return;
    }
    if let Some(reason) = reason {
        log(reason);
    }
    process_clicked();
}

/// Mark the output as out of date: the input or a processing option changed after the last run. Nothing is computed
/// (apart from a change of format, see `reprocess_after`, the triad processes only on «Оттипографить» or Ctrl+Enter);
/// the pane is dimmed until the next run, and the journal says so once per change from current to stale. Must not be
/// called while `STATE` is borrowed.
fn mark_stale(reason: &str) {
    let has_result = STATE.with_borrow(|st| st.last.is_some());
    let classes = by_id("output").class_list();
    if has_result && !classes.contains("stale") {
        let _ = classes.add_1("stale");
        log(&msg("stale-because", &[("reason", reason), ("process", &msg("process", &[]))]));
    }
}

/// The output corresponds again to the input and the options. Re-rendering alone (another output format, a decision)
/// does not call this: it changes the presentation of a result, not its currency.
fn clear_stale() {
    let _ = by_id("output").class_list().remove_1("stale");
}

/// Draw the last result in the output pane in the currently selected output format.
///
/// Everything is highlighted in one pass: certain changes in the five colours of their categories, undecided places in
/// red; a decided place takes its proper colour (see `Marked::to_html`). The scroll position is kept, so that
/// deciding a place far down the text does not throw the reader back to the top.
fn render_output(st: &mut State) {
    let Some(last) = &st.last else { return };
    let to = read_format("output-format");
    let pending = last.marked.pending();
    let output = by_id("output");
    let scroll = output.scroll_top();
    output.set_inner_html(&last.marked.to_html(to, last.input_format));
    output.set_scroll_top(scroll);
    st.last_plain = last.marked.export(to, last.input_format);

    // The ambiguity toolbar is visible only when there are undecided places at all; it counts them, flags included.
    let tools = by_id("amb-tools");
    if last.marked.choices().is_empty() {
        let _ = tools.set_attribute("hidden", "");
    } else {
        let _ = tools.remove_attribute("hidden");
        by_id("amb-count").set_text_content(Some(&pending.to_string()));
    }
}

// ── Ambiguous places ─────────────────────────────────────────────────────────────────────────────────────────────

/// Open the little menu under an ambiguous place: its rule, and its variants as buttons. Invisible spaces are
/// shown as «⍽» (no-break) and «·» (narrow); otherwise an ordinary and a no-break space would look identical.
fn open_choice_menu(span: &Element) {
    let Some(id) = span.get_attribute("data-choice").and_then(|v| v.parse::<usize>().ok()) else { return };
    let menu = by_id("choice-menu");
    let to = read_format("output-format");
    STATE.with_borrow(|st| {
        let Some(last) = st.last.as_ref() else { return };
        let Some(choice) = last.marked.choices().get(id) else { return };
        // Variants that differ only in LaTeX (a semantic marker such as `\skipped{}`) are shown in their LaTeX form,
        // otherwise both buttons would read the same in plain text or HTML.
        let show = |format| -> Vec<String> {
            choice.variants.iter().map(|v| crate::formats::export(v, format, last.input_format)).collect()
        };
        // Whether every variant reads differently from every other.
        let distinct = |v: &[String]| v.iter().enumerate().all(|(i, a)| v[..i].iter().all(|b| b != a));
        let shown = match show(to) {
            same if !distinct(&same) && !choice.is_flag() => show(Format::Latex),
            other => other,
        };
        let title = rule_title(choice.rule_id, choice.title);
        let mut html = format!(r#"<div class="choice-title">{}</div>"#, html_escape(&title));
        // A flag has two identical variants: there is nothing to replace, only to keep (the title says what to look
        // at; a correction, if one is needed, is made in the source). Any other place offers its original and every
        // replacement (several for a homograph's stresses).
        let (keep, replace) = (html_escape(&msg("keep", &[])), html_escape(&msg("replace-with", &[])));
        let options: Vec<(usize, &str)> = if choice.is_flag() {
            vec![(0, keep.as_str())]
        } else {
            let replacements = (1..choice.variants.len()).map(|i| (i, replace.as_str()));
            std::iter::once((0, keep.as_str())).chain(replacements).collect()
        };
        for (variant, verb) in options {
            let active = if choice.resolved && choice.chosen == variant { " active" } else { "" };
            // The variant is Russian text, so it keeps Russian quotation marks in every interface language.
            let _ = write!(
                html,
                concat!(r#"<button type="button" class="{active}" data-variant="{variant}">"#,
                        r#"{verb} <span lang="ru">«{text}»</span></button>"#),
                active = active,
                variant = variant,
                verb = verb,
                text = html_escape(&visible_spaces(&shown[variant])),
            );
        }
        menu.set_inner_html(&html);
    });
    // Place the menu just under the span, in page coordinates.
    let rect = span.get_bounding_client_rect();
    let (x, y) = (window().scroll_x().unwrap_or(0.0), window().scroll_y().unwrap_or(0.0));
    let _ = menu.set_attribute("style", &format!("left:{:.0}px;top:{:.0}px", rect.left() + x, rect.bottom() + y + 2.0));
    let _ = menu.set_attribute("data-open", &id.to_string());
    let _ = menu.remove_attribute("hidden");
}

fn close_choice_menu() {
    let menu = by_id("choice-menu");
    let _ = menu.set_attribute("hidden", "");
    let _ = menu.remove_attribute("data-open");
}

/// Settle the place whose menu is open, or (with `all`) every undecided place, and redraw.
fn decide(variant: usize, all: bool) {
    let open = by_id("choice-menu").get_attribute("data-open").and_then(|v| v.parse::<usize>().ok());
    close_choice_menu();
    STATE.with_borrow_mut(|st| {
        let Some(last) = st.last.as_mut() else { return };
        let before = last.marked.pending();
        match (all, open) {
            (true, _) => last.marked.resolve_all(variant),
            (false, Some(id)) => last.marked.choose(id, variant),
            (false, None) => return,
        }
        if before > 0 && last.marked.pending() == 0 {
            log(&msg("all-decided", &[]));
        }
        render_output(st);
    });
}

/// One handler for every click on the page: a variant button decides, an ambiguous place opens its menu, and a click
/// anywhere else closes the menu.
fn page_clicked(event: Event) {
    let Some(target) = event.target().and_then(|t| t.dyn_into::<Element>().ok()) else { return };
    if let Some(button) = target.closest("#choice-menu button[data-variant]").ok().flatten() {
        let variant = button.get_attribute("data-variant").and_then(|v| v.parse().ok()).unwrap_or(0);
        decide(variant, false);
    } else if let Some(span) = target.closest("#output [data-choice]").ok().flatten() {
        open_choice_menu(&span);
    } else if target.closest("#choice-menu").ok().flatten().is_none() {
        close_choice_menu();
    }
}

/// Copying a selection from the output pane: put only plain text on the clipboard, never the colouring markup.
/// `textContent` of the cloned range is used because `Selection.toString()` turns non-breaking spaces into ordinary
/// ones in Chromium, which would silently undo half of the typographer's work.
fn copy_selection_as_plain(event: Event) {
    let Some(event) = event.dyn_ref::<ClipboardEvent>() else { return };
    let Some(selection) = window().get_selection().ok().flatten() else { return };
    let mut text = String::new();
    for i in 0..selection.range_count() {
        if let Some(fragment) = selection.get_range_at(i).ok().and_then(|r| r.clone_contents().ok()) {
            text.push_str(&fragment.text_content().unwrap_or_default());
        }
    }
    if let Some(data) = event.clipboard_data() {
        let _ = data.set_data("text/plain", &text);
        event.prevent_default();
    }
}

/// The «Копировать» button: the whole result as plain text. `navigator.clipboard` is called through `Reflect` to
/// avoid depending on the web-sys Clipboard API, which needs extra compiler flags in some versions. The journal and
/// the button report the copy only once the browser has written the text.
fn copy_all() {
    let text = STATE.with_borrow(|st| st.last_plain.clone());
    let navigator = window().navigator();
    let clipboard = js_sys::Reflect::get(&navigator, &"clipboard".into()).ok().filter(|c| !c.is_undefined());
    let write = clipboard
        .as_ref()
        .and_then(|c| js_sys::Reflect::get(c, &"writeText".into()).ok())
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok());
    match (clipboard, write) {
        (Some(clipboard), Some(write)) => {
            let written = write.call1(&clipboard, &text.into()).ok();
            let written = written.and_then(|value| value.dyn_into::<js_sys::Promise>().ok());
            spawn_local(async move {
                let done = match written {
                    Some(promise) => JsFuture::from(promise).await.is_ok(),
                    None => false,
                };
                if done {
                    log(&msg("copied", &[]));
                    show_copied();
                } else {
                    log(&msg("copy-failed", &[]));
                }
            });
        }
        _ => log(&msg("copy-failed", &[])),
    }
}

/// For a second the copy button says «Скопировано» in the accent colour and takes no click (triad.css, `.copied`).
fn show_copied() {
    let button = by_id("copy");
    let _ = button.set_attribute("disabled", "");
    let _ = button.class_list().add_1("copied");
    let restore = Closure::once_into_js(move || {
        let _ = button.class_list().remove_1("copied");
        let _ = button.remove_attribute("disabled");
    });
    let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(restore.unchecked_ref(), 1000);
}

/// The language of the sample texts for the page; the International page, whose interface is English, takes the
/// English ones. The files lie next to index.html (copied there by Trunk from `web/static/`): `test-xx.txt`, the
/// plain-text sample with its defects, and the templates `test-xx.md`, `test-xx.tex`, and `test-xx.html`.
fn sample_language(locale: Option<&str>) -> &'static str {
    match locale {
        Some("uk") => "uk",
        Some("en") | Some("int") => "en",
        Some("fr") => "fr",
        _ => "ru",
    }
}

/// Fetch a text file from the server, relative to the page. Errors are returned as readable messages.
async fn fetch_text(url: &str) -> Result<String, String> {
    let describe = |e: JsValue| e.as_string().unwrap_or_else(|| format!("{e:?}"));
    let response: web_sys::Response =
        JsFuture::from(window().fetch_with_str(url)).await.map_err(describe)?.dyn_into().map_err(describe)?;
    if !response.ok() {
        return Err(format!("HTTP {} {}", response.status(), response.status_text()));
    }
    let text = JsFuture::from(response.text().map_err(describe)?).await.map_err(describe)?;
    text.as_string().ok_or_else(|| msg("not-text", &[]))
}

/// The «Пробный текст» button: put the sample of the page's language into the input field, in the format of the checked
/// input radio button. Plain text is `test-xx.txt` as it is; for another format the template `test-xx.md`, `.tex`, or
/// `.html` is fetched as well and receives the plain-text sample, converted to its format, at its placeholder
/// (`formats::fill_sample_template`). The input thus looks like a document pasted in that format. The samples are
/// ordinary files beside the page, so they can be replaced on the server without rebuilding the module.
fn load_sample() {
    let format = read_format("input-format");
    let language = sample_language(page_locale().as_deref());
    let text_name = format!("test-{language}.txt");
    let template_name = match format {
        Format::Plain => None,
        Format::Markdown => Some(format!("test-{language}.md")),
        Format::Latex => Some(format!("test-{language}.tex")),
        Format::Html => Some(format!("test-{language}.html")),
    };
    spawn_local(async move {
        let mut text = match fetch_text(&text_name).await {
            Ok(text) => text,
            Err(error) => return log(&msg("sample-file-failed", &[("name", &text_name), ("error", &error)])),
        };
        if let Some(name) = &template_name {
            match fetch_text(name).await {
                Ok(template) => text = crate::formats::fill_sample_template(&template, &text, format),
                Err(error) => return log(&msg("sample-file-failed", &[("name", name), ("error", &error)])),
            }
        }
        by_id("input").dyn_into::<HtmlTextAreaElement>().expect("#input is a textarea").set_value(&text);
        let name = template_name.as_deref().unwrap_or(&text_name);
        log(&msg("sample-file-loaded", &[("name", name), ("count", &text.chars().count().to_string())]));
    });
}

/// Save the settings as a JSON file through a temporary download link.
fn export_settings() {
    let json = STATE.with_borrow_mut(|st| {
        read_settings_from_dom(&mut st.settings);
        st.settings.to_json()
    });
    let parts = js_sys::Array::of1(&json.into());
    let options = web_sys::BlobPropertyBag::new();
    options.set_type("application/json");
    let Ok(blob) = web_sys::Blob::new_with_str_sequence_and_options(&parts, &options) else { return };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else { return };
    if let Some(a) = doc().create_element("a").ok().and_then(|e| e.dyn_into::<HtmlAnchorElement>().ok()) {
        a.set_href(&url);
        a.set_download("schik-settings.json");
        a.click();
    }
    let _ = web_sys::Url::revoke_object_url(&url);
    log(&msg("settings-saved", &[]));
}

/// Load the settings from a JSON file chosen in the file input.
fn import_settings(event: Event) {
    let Some(input) = event.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) else { return };
    let Some(file) = input.files().and_then(|files| files.get(0)) else { return };
    input.set_value(""); // allow choosing the same file again
    spawn_local(async move {
        let text = JsFuture::from(file.text()).await.ok().and_then(|v| v.as_string()).unwrap_or_default();
        match Settings::from_json(&text) {
            Ok((mut settings, warnings)) => {
                settings.locale = page_locale();
                build_rule_list(&settings);
                write_settings_to_dom(&settings);
                STATE.with_borrow_mut(|st| st.settings = settings);
                for warning in warnings {
                    log(&msg("warning", &[("text", notice_text(&warning).as_str())]));
                }
                log(&msg("settings-loaded", &[("file", file.name().as_str())]));
            }
            Err(error) => log(&notice_text(&error)),
        }
    });
}

// ── Start-up ─────────────────────────────────────────────────────────────────────────────────────────────────────

/// Build the dynamic parts of the page and attach all handlers.
pub fn start() {
    STATE.with_borrow_mut(|st| {
        st.settings.locale = page_locale();
        build_rule_list(&st.settings);
        build_preset_buttons();
        write_settings_to_dom(&st.settings);
    });

    on(&by_id("run"), "click", |_| process_clicked());

    // Ctrl+Enter (or Cmd+Enter) in the input pane processes the text.
    on(&by_id("input"), "keydown", |event| {
        if let Some(key) = event.dyn_ref::<KeyboardEvent>() {
            if (key.ctrl_key() || key.meta_key()) && key.key() == "Enter" {
                key.prevent_default();
                process_clicked();
            }
        }
    });

    // Ambiguous places: hovering or clicking opens the menu; Esc closes it; the toolbar settles all places at once.
    on(&by_id("output"), "mouseover", |event| {
        let target = event.target().and_then(|t| t.dyn_into::<Element>().ok());
        if let Some(span) = target.and_then(|t| t.closest("[data-choice]").ok().flatten()) {
            open_choice_menu(&span);
        }
    });
    on(&doc(), "click", page_clicked);
    on(&doc(), "keydown", |event| {
        if event.dyn_ref::<KeyboardEvent>().is_some_and(|k| k.key() == "Escape") {
            close_choice_menu();
        }
    });
    on(&by_id("amb-accept-all"), "click", |_| decide(1, true));
    on(&by_id("amb-reject-all"), "click", |_| decide(0, true));

    // The input format switches the protection of babel macros: on for LaTeX, off for plain text and HTML.
    for radio in select_all("input[name='input-format']") {
        on(&radio, "change", |_| {
            STATE.with_borrow_mut(|st| {
                read_settings_from_dom(&mut st.settings);
                st.settings.sync_auto_rules();
                write_settings_to_dom(&st.settings);
                let key = if st.settings.is_enabled("protect_babel_quotes") { "babel-on" } else { "babel-off" };
                log(&msg(key, &[("format", st.settings.input_format.as_str())]));
            });
            reprocess_after(Some(&msg("reason.input-format", &[])));
        });
    }

    // Changing the output format re-renders the last result at once. If it also switches the automatic rules (the
    // LaTeX group for LaTeX output), or if nothing has been processed yet, the text is processed, keeping the
    // decisions already made (decision D5 of the triad).
    for radio in select_all("input[name='output-format']") {
        on(&radio, "change", |_| {
            let rules_switched = STATE.with_borrow_mut(|st| {
                let before = st.settings.to_json();
                read_settings_from_dom(&mut st.settings);
                st.settings.sync_auto_rules();
                write_settings_to_dom(&st.settings);
                render_output(st);
                st.settings.to_json() != before
            });
            let has_result = STATE.with_borrow(|st| st.last.is_some());
            if rules_switched {
                reprocess_after(Some(&msg("reason.output-format", &[])));
            } else if !has_result {
                reprocess_after(None);
            }
        });
    }

    // The variety of English greys out the rules of the other variety at once, and the option of two spaces between
    // sentences the rule `sentence_spacing` (the general listener below marks the output stale).
    for radio in select_all("input[name='english-variety'], #sentence-double-space") {
        on(&radio, "change", |_| {
            STATE.with_borrow_mut(|st| {
                read_settings_from_dom(&mut st.settings);
                grey_out_rules(&st.settings);
            });
        });
    }

    // Edits of the text and changes of any processing option only mark the output stale.
    on(&by_id("input"), "input", |_| mark_stale(&msg("reason.input", &[])));
    on(&by_id("options"), "change", |_| mark_stale(&msg("reason.options", &[])));

    // The LaTeX preamble only changes what is put around the body on export: the last result is re-rendered at once.
    on(&by_id("latex-preamble"), "change", |_| {
        STATE.with_borrow_mut(|st| {
            read_settings_from_dom(&mut st.settings);
            if let Some(last) = st.last.as_mut() {
                last.marked.preamble = st.settings.latex_preamble;
            }
            render_output(st);
            log(&msg("preamble", &[("preamble", st.settings.latex_preamble.as_str())]));
            note_undefined_macros(st);
        });
    });

    // Preset buttons tick their rules; a manual tick un-highlights the preset unless the combination matches one.
    for button in select_all("button[data-preset]") {
        let preset = button.get_attribute("data-preset").unwrap_or_default();
        on(&button, "click", move |_| {
            STATE.with_borrow_mut(|st| {
                st.settings.apply_preset(&preset);
                write_settings_to_dom(&st.settings);
            });
            log(&msg("preset", &[("preset", &preset_name(&preset))]));
            mark_stale(&msg("reason.preset", &[]));
        });
    }
    // A checkbox or the space mode changed: the preset highlight follows, and the space mode greys out its rules.
    on(&by_id("rules"), "change", |event| {
        // The master checkbox of a group first ticks or unticks every rule of the group.
        let master = event.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()).filter(|i| i.has_attribute("data-group-toggle"));
        if let Some(master) = master {
            for el in select_all("input[data-group-member]") {
                if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
                    input.set_checked(master.checked());
                }
            }
        }
        STATE.with_borrow_mut(|st| {
            read_settings_from_dom(&mut st.settings);
            grey_out_rules(&st.settings);
            highlight_preset(st.settings.preset.as_deref());
        });
    });

    on(&by_id("output"), "copy", copy_selection_as_plain);
    on(&by_id("copy"), "click", |_| copy_all());
    on(&by_id("sample"), "click", |_| load_sample());
    on(&by_id("export-json"), "click", |_| export_settings());
    on(&by_id("import-json"), "change", import_settings);

    log(&msg("ready", &[("rules", &RULES.len().to_string()), ("presets", &PRESETS.len().to_string())]));
}
