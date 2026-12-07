//! The page built by Trunk: shared files of the triad, copied assets, and the closing line with copyright, licence, and
//! build stamp. The same checks exist in the three applications (reflower, Schik, Ёпрст); only the footer text and the
//! list of copied files differ. They read the source files, so they run natively without a browser or a build.

use std::{fs, path::Path};

/// The footer as a reader sees it before the build hook runs: tags removed and white space collapsed.
const FOOTER: &str = concat!(
    "Typographer ‘SchiK’ (типограф «ШиК») · © 2013–2026 Андрей Викторович Костырка, Анатолий Евгеньевич Ширыкалов · ",
    "Распространяется на условиях лицензии EUPL-1.2 · сборка для разработки",
);

/// The licence link: the official EUPL collection of the European Commission.
const EUPL_LINK: &str =
    r#"<a href="https://interoperable-europe.ec.europa.eu/collection/eupl" rel="license">EUPL-1.2</a>"#;

/// Files that the page fetches or imports at run time and that Trunk must therefore copy into dist/.
const COPIED: &[&str] = &["static/test.txt", "static/test.tex", "static/test.html"];

/// The label of the Process button, after its play icon.
const PROCESS_LABEL: &str = "Оттипографить";

fn read(relative: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(root.join(relative)).unwrap_or_else(|error| panic!("{relative}: {error}"))
}

/// Text content of the first element `<tag …>…</tag>`: markup removed, runs of white space reduced to one space.
fn visible_text(html: &str, tag: &str) -> String {
    let start = html.find(&format!("<{tag}")).unwrap_or_else(|| panic!("no <{tag}> element"));
    let end = html[start..].find(&format!("</{tag}>")).map(|offset| start + offset).expect("unclosed element");
    let mut text = String::new();
    let mut inside_tag = false;
    for character in html[start..end].chars() {
        match character {
            '<' => inside_tag = true,
            '>' => inside_tag = false,
            _ if !inside_tag => text.push(character),
            _ => {}
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn trunk_builds_the_page_with_pinned_tools_and_the_build_stamp() {
    let trunk = read("Trunk.toml");
    for expected in [
        r#"target = "web/index.html""#,
        "locked = true",
        r#"wasm_opt = "version_131""#,
        r#"wasm_bindgen = "0.2.130""#,
        r#"command_arguments = ["tools/shared/stamp-build.sh"]"#,
    ] {
        assert!(trunk.contains(expected), "Trunk.toml lacks {expected}");
    }
}

#[test]
fn shared_files_are_present_and_used_in_order() {
    let shared_files = [
        "web/shared/triad.css", "web/shared/.htaccess", "tools/shared/stamp-build.sh", "tools/shared/deploy-common.sh",
    ];
    for shared in shared_files {
        assert!(!read(shared).trim().is_empty(), "{shared} is empty");
    }
    let page = read("web/index.html");
    // The shared theme comes first, so that the application stylesheet can override its tokens.
    let theme = page.find(r#"rel="css" href="shared/triad.css""#).expect("shared theme not loaded");
    let own = page.find(r#"rel="css" href="app.css""#).expect("app.css not loaded");
    assert!(theme < own, "app.css must follow shared/triad.css");
    assert!(page.contains(r#"rel="copy-file" href="shared/.htaccess""#), "shared .htaccess not copied");
    let deploy = read("deploy.sh");
    assert!(deploy.contains("source tools/shared/deploy-common.sh"), "deploy.sh bypasses the shared procedure");
}

#[test]
fn every_runtime_file_is_copied_by_trunk() {
    let page = read("web/index.html");
    for href in COPIED {
        assert!(!read(&format!("web/{href}")).trim().is_empty(), "web/{href} is empty");
        assert!(page.contains(&format!(r#"rel="copy-file" href="{href}""#)), "web/index.html does not copy {href}");
    }
}

#[test]
fn footer_states_copyright_licence_and_build() {
    let page = read("web/index.html");
    assert_eq!(visible_text(&page, "footer"), FOOTER);
    assert!(page.contains(EUPL_LINK), "the licence name is not linked to the EUPL site");
    // The build hook replaces the contents of exactly this element.
    assert!(page.contains("<span data-build-stamp>сборка для разработки</span>"), "no build-stamp placeholder");
}

#[test]
fn text_fields_are_half_the_window_high_and_the_summary_is_set_close() {
    // The shared theme sizes every text field once, through .pane-text; the application must use that class rather
    // than a height of its own (formerly 45 vh, 50 dvh including the labels, or 75 vh in the three applications).
    let theme = read("web/shared/triad.css");
    assert!(theme.contains("--pane-height: 50dvh;"), "the shared pane height is not 50dvh");
    let pane_rule = &theme[theme.find("\n.pane-text {").expect("no .pane-text rule")..];
    assert!(pane_rule[..pane_rule.find('}').unwrap()].contains("height: var(--pane-height);"), ".pane-text unsized");
    let page = read("web/index.html");
    assert_eq!(page.matches(r#"class="pane-text"#).count(), 2, "the input and output must both be .pane-text");
    let own = read("web/app.css");
    for stale in ["45vh", "75vh", "50vh", "--pane-height"] {
        assert!(!own.contains(stale), "web/app.css still sets a height of its own: {stale}");
    }
    // The summary's leading imitates \setstretch{0.9}: the stretch multiplies LaTeX's \baselineskip of 1.2.
    let stretch = "calc(var(--baselineskip) * var(--summary-stretch))";
    let leading = ["--baselineskip: 1.2;", "--summary-stretch: 0.9;", stretch];
    for expected in leading {
        assert!(theme.contains(expected), "triad.css lacks {expected}");
    }
}

/// The markup from `marker` to the first `end` after it.
fn slice<'a>(html: &'a str, marker: &str, end: &str) -> &'a str {
    let start = html.find(marker).unwrap_or_else(|| panic!("no {marker}"));
    let length = html[start..].find(end).unwrap_or_else(|| panic!("no {end} after {marker}"));
    &html[start..start + length]
}

#[test]
fn page_follows_the_shared_skeleton() {
    let page = read("web/index.html");

    // The blocks stand in the order of the triad's skeleton, from the title down to the closing line.
    let blocks = [
        r#"class="app-header""#, r#"class="pane pane-input""#, r#"class="pane pane-output""#, r#"class="actions""#,
        r#"class="summary""#, r#"class="options""#, r#"class="console""#, r#"class="app-footer""#,
    ];
    let mut previous = 0;
    for block in blocks {
        let position = page.find(block).unwrap_or_else(|| panic!("no {block}"));
        assert!(position > previous, "{block} is out of order");
        previous = position;
    }

    // Pane headers: the label on the left, the button on the right; copying has the two-rectangle icon.
    let input_header = slice(&page, r#"class="pane pane-input""#, "</div>");
    assert!(input_header.contains("Исходный текст") && input_header.contains("Пробный текст</button>"));
    let output_header = slice(&page, r#"class="pane pane-output""#, "</div>");
    assert!(output_header.contains("<span>Результат</span>"), "no «Результат» label");
    assert!(output_header.contains(r#"<svg class="icon""#) && output_header.contains("</svg> Копировать</button>"));

    // Under each field four format radios; Markdown is planned, shown, and cannot be selected.
    assert_eq!(page.matches(r#"<fieldset class="formats">"#).count(), 2, "a pane lacks its format radios");
    for value in ["plain", "markdown", "latex", "html"] {
        assert_eq!(page.matches(&format!(r#"value="{value}""#)).count(), 2, "format {value} missing under a pane");
    }
    for group in ["input-format", "output-format"] {
        let planned = format!(r#"title="Планируется"><input type="radio" name="{group}" value="markdown" disabled>"#);
        assert_eq!(page.matches(&planned).count(), 1, "Markdown is not a planned, disabled choice of {group}");
    }

    // The Process button: the play triangle, then the label.
    let process = slice(&page, r#"class="process""#, "</button>");
    let theme = read("web/shared/triad.css");
    let process_rule = slice(&theme, "\n.process {", "}");
    assert!(process_rule.contains("background: var(--accent);"), "the Process button does not take the accent");
    assert!(process.contains(r#"<svg class="icon""#), "the Process button has no icon");
    assert!(process.ends_with(&format!("</svg> {PROCESS_LABEL}")), "the Process button is not «{PROCESS_LABEL}»");

    // Options are always in view: no folding element and no drop-down list among them; no separate status line.
    let options = slice(&page, r#"class="options""#, r#"class="console""#);
    assert!(!options.contains("<details") && !options.contains("<select"), "the options hide behind a menu");
    assert!(!page.contains("<details") && !page.contains(r#"id="status""#), "a folding block or status line remains");
    assert!(slice(&page, r#"class="console""#, "</section>").contains("Журнал"), "the journal is not titled «Журнал»");
}
