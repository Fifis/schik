//! The page built by Trunk: shared files of the triad, copied assets, and the closing line with copyright, licence, and
//! build stamp. The same checks exist in the three applications (reflower, Schik, Ёпрст); only the footer text and the
//! list of copied files differ. They read the source files, so they run natively without a browser or a build.
//!
//! web/index.html is a template whose text comes from the language catalogues (web/i18n/<locale>.json); the
//! build's tools/shared/localise.py writes one page per locale from it. The checks below read the template as the
//! Russian page renders it, and check that the four catalogues agree.

use schik_wasm::{engine, formats::Format, settings::Settings};
use std::{collections::BTreeMap, fs, path::Path};

/// The footer of the Russian page before the build hook runs: tags removed and white space collapsed.
/// The names written into the template itself are fixed; the rest comes from the catalogue.
fn footer() -> String {
    let (author, coauthor) = (russian("footer.author"), russian("footer.coauthor"));
    let (licence, build) = (russian("footer.licence"), russian("footer.build"));
    format!("Typographer ‘SchiK’ (типограф «ШиК») · © 2013–2026 {author}, {coauthor} · {licence} EUPL-1.2 · {build}")
}

/// Interface locales as web/i18n/site.json lists them; the checks read the Russian page, the first.
const LOCALES: &[&str] = &["ru", "uk", "en", "fr"];

/// The licence link: the official EUPL collection of the European Commission.
const EUPL_LINK: &str =
    r#"<a href="https://interoperable-europe.ec.europa.eu/collection/eupl" rel="license">EUPL-1.2</a>"#;

/// Files that the page fetches or imports at run time and that Trunk must therefore copy into dist/.
const COPIED: &[&str] = &["shared/i18n.js", "static/test-ru.txt", "static/test-ru.tex", "static/test-ru.html"];


fn read(relative: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(root.join(relative)).unwrap_or_else(|error| panic!("{relative}: {error}"))
}

/// A Russian catalogue string as the page shows it, HTML-escaped. The checks take the wording from the catalogue
/// rather than repeating it, so that the owner can reword any string without touching the tests.
fn russian(key: &str) -> String {
    let value = catalogue(LOCALES[0]).remove(key).unwrap_or_else(|| panic!("web/i18n/ru.json has no {key}"));
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The catalogue of one locale (the keys common to the triad, then the application's). Every key stands on a line
/// of its own with its value, so the file is read line by line; a plural object is kept as its JSON text. The marker
/// «!TODO: » of a string the owner has not yet read is dropped: it records the state of the review, not the text.
fn catalogue(locale: &str) -> BTreeMap<String, String> {
    let mut entries = BTreeMap::new();
    for path in [format!("web/i18n/{locale}.json")] {
        for line in read(&path).lines() {
            let Some(rest) = line.strip_prefix('"') else { continue };
            let (key, value) = rest.split_once("\": ").unwrap_or_else(|| panic!("{path}: malformed line {line}"));
            let text = json_string(value.trim_end_matches(','));
            let text = text.strip_prefix("!TODO: ").map_or(text.clone(), str::to_owned);
            let repeated = entries.insert(key.to_string(), text).is_some();
            assert!(!repeated, "{path}: {key} is defined twice");
        }
    }
    entries
}

/// The text of a JSON string literal, for the escapes the catalogues use: \" \\ \/ \n and \uXXXX.
fn json_string(literal: &str) -> String {
    let Some(inner) = literal.strip_prefix('"').and_then(|text| text.strip_suffix('"')) else {
        return literal.to_string();
    };
    let mut text = String::new();
    let mut characters = inner.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            text.push(character);
            continue;
        }
        match characters.next() {
            Some('n') => text.push('\n'),
            Some('u') => {
                let code: String = characters.by_ref().take(4).collect();
                let value = u32::from_str_radix(&code, 16).expect("a \\u escape needs four hex digits");
                text.push(char::from_u32(value).expect("a \\u escape outside the scalar values"));
            }
            Some(other) => text.push(other),
            None => panic!("a string ends with a backslash: {literal}"),
        }
    }
    text
}

/// The template as the Russian page renders it, as localise.py does: every {{key}} replaced by the escaped string;
/// the generated slots {{@…}} (head elements, language links, messages, analytics) left empty.
fn page() -> String {
    let template = read("web/index.html");
    let strings = catalogue(LOCALES[0]);
    let mut page = String::new();
    let mut rest = template.as_str();
    while let Some(start) = rest.find("{{") {
        let end = start + rest[start..].find("}}").expect("unclosed placeholder");
        page.push_str(&rest[..start]);
        let key = &rest[start + 2..end];
        if !key.starts_with('@') {
            let value = strings.get(key).unwrap_or_else(|| panic!("{{{{{key}}}}} has no Russian string"));
            for character in value.chars() {
                match character {
                    '&' => page.push_str("&amp;"),
                    '<' => page.push_str("&lt;"),
                    '>' => page.push_str("&gt;"),
                    '"' => page.push_str("&quot;"),
                    '\'' => page.push_str("&#x27;"),
                    _ => page.push(character),
                }
            }
        }
        rest = &rest[end + 2..];
    }
    page.push_str(rest);
    page
}

#[test]
fn the_four_catalogues_agree_and_the_template_has_every_generated_slot() {
    let site = read("web/i18n/site.json");
    for locale in LOCALES {
        assert!(site.contains(&format!("\"{locale}\"")), "site.json lacks {locale}");
    }
    let default_keys: Vec<String> = catalogue(LOCALES[0]).into_keys().collect();
    for locale in &LOCALES[1..] {
        let keys: Vec<String> = catalogue(locale).into_keys().collect();
        assert_eq!(keys, default_keys, "the {locale} catalogue has other keys than the Russian one");
    }
    let template = read("web/index.html");
    for slot in ["{{@lang}}", "{{@locale}}", "{{@head}}", "{{@locales}}", "{{@messages}}", "{{@analytics}}"] {
        assert_eq!(template.matches(slot).count(), 1, "the template must have {slot} once");
    }
    // Every notice code of the settings files (C3) is worded in every locale.
    for locale in LOCALES {
        let table = catalogue(locale);
        for code in schik_wasm::settings::NOTICE_CODES {
            assert!(table.contains_key(&format!("msg.notice.{code}")), "{locale} lacks msg.notice.{code}");
        }
    }
    // The International page (index.html) takes the English catalogue; an int.json may only override its keys.
    let english = catalogue("en");
    for path in ["web/i18n/int.json"] {
        if !Path::new(env!("CARGO_MANIFEST_DIR")).join(path).exists() {
            continue;
        }
        for line in read(path).lines().filter(|line| line.starts_with('"')) {
            let key = line[1..].split_once("\": ").unwrap_or_else(|| panic!("{path}: malformed line {line}")).0;
            assert!(english.contains_key(key), "{path}: {key} overrides no English key");
        }
    }
    // Rendering fails on a key that no catalogue defines; afterwards no placeholder may remain.
    assert!(!page().contains("{{"), "a malformed placeholder remains");
    let stamp = read("tools/shared/stamp-build.sh");
    assert!(stamp.contains("python3 tools/shared/localise.py"), "the build hook does not generate the pages");
}

/// The panel's texts that the engine supplies in Russian (rule titles and hints, group headings, preset names, space
/// modes, and change classes) are translated in the catalogues as `msg.*` keys. Every rule offered on a page other
/// than the Russian one has its title and hint there; a rule of the Russian page alone has none, and the page shows
/// the registry's text. The Russian catalogue repeats the registry word for word, so the two cannot drift apart.
#[test]
fn engine_texts_are_catalogued_and_the_russian_ones_repeat_the_registry() {
    use schik_wasm::rules::{ChangeClass, GROUPS, GROUP_KEYS, PRESETS, RULES};
    use schik_wasm::settings::SpaceMode;
    let russian = catalogue("ru");
    let word_for_word = |key: String, registry: &str| {
        assert_eq!(russian.get(&key).map(String::as_str), Some(registry), "ru.json: {key} differs from the registry");
    };
    for rule in RULES.iter() {
        let title = format!("msg.rule.{}.title", rule.id);
        if ["uk", "en", "fr", "int"].iter().any(|page| rule.scope.serves(page)) {
            word_for_word(title, rule.title);
            word_for_word(format!("msg.rule.{}.hint", rule.id), rule.hint);
        } else {
            assert!(!russian.contains_key(&title), "{} serves the Russian page only and needs no translation", rule.id);
        }
    }
    for (group, key) in GROUPS.iter().zip(GROUP_KEYS) {
        word_for_word(format!("msg.group.{key}"), group);
    }
    for preset in PRESETS {
        word_for_word(format!("msg.preset-name.{}", preset.id), preset.label);
    }
    for mode in SpaceMode::ALL {
        word_for_word(format!("msg.space-mode.{}", mode.as_str()), mode.label());
    }
    for class in ChangeClass::CHANGES {
        word_for_word(format!("msg.class.{}", class.css()), class.label());
    }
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
        "web/shared/triad.css", "web/shared/.htaccess", "web/shared/i18n.js", "tools/shared/stamp-build.sh",
        "tools/shared/localise.py", "tools/shared/deploy-common.sh",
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
    let page = page();
    assert_eq!(visible_text(&page, "footer"), footer());
    assert!(page.contains(EUPL_LINK), "the licence name is not linked to the EUPL site");
    // The build hook replaces the contents of exactly this element, keeping the label's placeholder.
    let template = read("web/index.html");
    assert!(template.contains("<span data-build-stamp>{{footer.build}}</span>"), "no build-stamp placeholder");
    assert!(read("tools/shared/stamp-build.sh").contains(r#"stamp="{{footer.build}} $version"#));
}

#[test]
fn text_fields_are_half_the_window_high_and_the_summary_is_set_close() {
    // The shared theme sizes every text field once, through .pane-text; the application must use that class rather
    // than a height of its own (formerly 45 vh, 50 dvh including the labels, or 75 vh in the three applications).
    let theme = read("web/shared/triad.css");
    assert!(theme.contains("--pane-height: 50dvh;"), "the shared pane height is not 50dvh");
    let pane_rule = &theme[theme.find("\n.pane-text {").expect("no .pane-text rule")..];
    assert!(pane_rule[..pane_rule.find('}').unwrap()].contains("height: var(--pane-height);"), ".pane-text unsized");
    let page = page();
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
    let page = page();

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
    let (input_label, sample) = (russian("pane.input"), russian("sample"));
    assert!(input_header.contains(&input_label) && input_header.contains(&format!("{sample}</button>")));
    let output_header = slice(&page, r#"class="pane pane-output""#, "</div>");
    let (output_label, copy) = (russian("pane.output"), russian("copy"));
    assert!(output_header.contains(&format!("<span>{output_label}</span>")), "no «{output_label}» label");
    // Both labels stand in the button; the stylesheet shows «Скопировано» for a second after a copy.
    let copied = russian("copied");
    let copy_button =
        format!(r#"</svg> <span class="copy-label"><span>{copy}</span><span>{copied}</span></span></button>"#);
    assert!(output_header.contains(r#"<svg class="icon""#) && output_header.contains(&copy_button));

    // Under each field four format radios in the order plain, Markdown, HTML, LaTeX, all of them available.
    assert_eq!(page.matches(r#"<fieldset class="formats">"#).count(), 2, "a pane lacks its format radios");
    for group in ["input-format", "output-format"] {
        let positions: Vec<usize> = ["plain", "markdown", "html", "latex"]
            .iter()
            .map(|value| page.find(&format!(r#"name="{group}" value="{value}""#)).expect("format radio missing"))
            .collect();
        assert!(positions.is_sorted(), "the {group} radios are not in the order plain, Markdown, HTML, LaTeX");
        for (value, label) in [("markdown", "Markdown"), ("html", "HTML"), ("latex", "LaTeX")] {
            let available = format!(r#"<label><input type="radio" name="{group}" value="{value}"> {label}</label>"#);
            assert_eq!(page.matches(&available).count(), 1, "{label} is not an available choice of {group}");
        }
    }

    // The Process button: the play triangle, then the label.
    let process = slice(&page, r#"class="process""#, "</button>");
    let theme = read("web/shared/triad.css");
    let process_rule = slice(&theme, "\n.process {", "}");
    assert!(process_rule.contains("background: var(--accent);"), "the Process button does not take the accent");
    assert!(process.contains(r#"<svg class="icon""#), "the Process button has no icon");
    let label = russian("msg.process");
    assert!(process.ends_with(&format!("</svg> {label}")), "the Process button is not «{label}»");

    // Options are always in view: no folding element and no drop-down list among them; no separate status line.
    let options = slice(&page, r#"class="options""#, r#"class="console""#);
    assert!(!options.contains("<details") && !options.contains("<select"), "the options hide behind a menu");
    assert!(!page.contains("<details") && !page.contains(r#"id="status""#), "a folding block or status line remains");
    let journal = russian("console");
    let console = slice(&page, r#"class="console""#, "</section>");
    assert!(console.contains(&journal), "the journal is not titled «{journal}»");
}

/// The example of the about section is exactly what ШиК makes of it on that page, with the default preset and only
/// the rules serving the page's locale (C4): an example must not promise a rule the page does not run.
#[test]
fn each_page_example_is_what_schik_produces_there() {
    let mut wrong = Vec::new();
    for locale in LOCALES.iter().copied().chain(["int"]) {
        let table = if locale == "int" { international_catalogue() } else { catalogue(locale) };
        let mut settings = Settings::default();
        settings.locale = Some(locale.to_owned());
        let outcome = engine::typograph(&table["example.input"], &settings);
        let produced = outcome.marked.export(Format::Plain, Format::Plain);
        if produced != table["example.output"] {
            wrong.push(format!("{locale}: {produced:?}"));
        }
    }
    assert!(wrong.is_empty(), "examples differ from what ШиК produces:\n{}", wrong.join("\n"));
}

/// The International page's catalogue: the English one with the overrides of web/i18n/int.json.
fn international_catalogue() -> BTreeMap<String, String> {
    let mut table = catalogue("en");
    for path in ["web/i18n/int.json"] {
        for line in read(path).lines() {
            let Some(rest) = line.strip_prefix('"') else { continue };
            let (key, value) = rest.split_once("\": ").unwrap_or_else(|| panic!("{path}: malformed line {line}"));
            table.insert(key.to_string(), json_string(value.trim_end_matches(',')));
        }
    }
    table
}


/// The generated pages carry what search engines and AI systems read (UNIFY §5.5, step C4). The test runs the page
/// generator on the template, as the build hook does, into a temporary folder, and examines the five pages: a debug
/// build has no analytics, and a release build has Google Analytics on every page (UNIFY §5.6). The generator's
/// report («localise: wrote …; analytics off») is captured, so that `cargo test` in deploy.sh does not print it as if
/// it described the release build.
#[test]
fn generated_pages_carry_the_indexing_metadata() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let staging = std::env::temp_dir().join(format!("triad-pages-{}-{}", env!("CARGO_PKG_NAME"), std::process::id()));
    fs::create_dir_all(&staging).unwrap();
    // The generator replaces the staged index.html by the International page, so each run starts from the template.
    let generate = |profile: &str| {
        fs::copy(root.join("web/index.html"), staging.join("index.html")).unwrap();
        let run = std::process::Command::new("python3")
            .arg("tools/shared/localise.py")
            .current_dir(root)
            .env("TRUNK_STAGING_DIR", &staging)
            .env("TRUNK_PROFILE", profile)
            .env_remove("TRIAD_ANALYTICS")
            .output()
            .expect("python3 builds the pages");
        assert!(run.status.success(), "the page generator failed: {}", String::from_utf8_lossy(&run.stderr));
    };
    generate("debug");

    // (locale, file, address); the International page is index.html at the bare address.
    let site = read("web/i18n/site.json");
    let field = |name: &str| {
        let value = site.split_once(&format!("\"{name}\": \"")).unwrap().1;
        value.split_once('"').unwrap().0.to_owned()
    };
    let (slug, base) = (field("slug"), field("base"));
    let mut pages: Vec<(&str, String, String)> = Vec::new();
    for &locale in LOCALES {
        pages.push((locale, format!("{slug}-{locale}.html"), format!("{base}{slug}-{locale}.html")));
    }
    pages.push(("int", "index.html".to_owned(), base.clone()));

    let between = |html: &str, start: &str, end: &str| -> String {
        let rest = html.split_once(start).unwrap_or_else(|| panic!("no {start}")).1;
        rest.split_once(end).unwrap().0.to_owned()
    };
    let (mut titles, mut descriptions, mut alternate_set) = (Vec::new(), Vec::new(), None);
    for (locale, file, address) in &pages {
        let html = fs::read_to_string(staging.join(file)).unwrap();
        let lang = if *locale == "int" { "en" } else { locale };
        assert!(html.contains(&format!("<html lang=\"{lang}\" data-locale=\"{locale}\">")), "{file}: language");
        assert!(html.contains(&format!("<link rel=\"canonical\" href=\"{address}\">")), "{file}: canonical");
        assert!(html.contains(&format!("<meta property=\"og:url\" content=\"{address}\">")), "{file}: og:url");
        // The same five absolute alternates on every page: four locales and x-default.
        let alternates: Vec<&str> =
            html.lines().map(str::trim).filter(|line| line.starts_with("<link rel=\"alternate\" hreflang=")).collect();
        assert_eq!(alternates.len(), 5, "{file}: alternates");
        assert!(alternates.iter().all(|line| line.contains("href=\"https://")), "{file}: relative alternate");
        let set = alternates.join("\n");
        assert_eq!(alternate_set.get_or_insert_with(|| set.clone()), &set, "{file}: other alternates");
        // The application described for engines and AI systems, in the page's language and at its address.
        let data = between(&html, "<script type=\"application/ld+json\">", "</script>");
        let (url, language) = (format!(r#""url":"{address}""#), format!(r#""inLanguage":"{lang}""#));
        let expected = [r#""@type":"WebApplication""#, url.as_str(), language.as_str()];
        for part in expected {
            assert!(data.contains(part), "{file}: JSON-LD lacks {part}");
        }
        assert!(data.starts_with('{') && data.ends_with('}'), "{file}: JSON-LD is no object");
        // No favicon of its own: browsers take the main site's /favicon.ico. The three logos link to the sibling
        // applications in the same language (their bare address from the International page).
        assert!(html.contains("<section class=\"about\"") && !html.contains("rel=\"icon\""), "{file}: about or icon");
        assert_eq!(between(&html, "<div class=\"triad\">", "</div>").matches("<img ").count(), 3, "{file}: logos");
        let about = between(&html, "<section class=\"about\"", "</section>");
        let github = r#"<a href="https://github.com/Fifis/schik/">GitHub</a>"#;
        assert!(about.contains(github), "{file}: GitHub is no link to the repository");
        for sibling in ["reflower", "yoprst"] {
            let page = if *locale == "int" { String::new() } else { format!("{sibling}-{locale}.html") };
            assert!(html.contains(&format!("href=\"../{sibling}/{page}\"")), "{file}: no link to {sibling}");
            // The sibling's name in the about text links there too, whatever its inflection.
            let link = format!("<a href=\"../{sibling}/{page}\">");
            assert!(about.contains(&link), "{file}: the about text does not link {sibling}");
        }
        for forbidden in ["noindex", "nofollow", "http-equiv=\"refresh\"", "{{", "googletagmanager"] {
            assert!(!html.contains(forbidden), "{file}: contains {forbidden}");
        }
        if *locale != "int" {
            titles.push(between(&html, "<title>", "</title>"));
            descriptions.push(between(&html, "<meta name=\"description\" content=\"", "\""));
        }
    }
    // The four language pages have distinct titles and descriptions; the International page may repeat English ones.
    for list in [&mut titles, &mut descriptions] {
        list.sort();
        list.dedup();
        assert_eq!(list.len(), LOCALES.len(), "titles or descriptions repeat: {list:?}");
    }
    // The release build, which deploy.sh uploads, loads the site's analytics on every page.
    generate("release");
    for (_, file, _) in &pages {
        let html = fs::read_to_string(staging.join(file)).unwrap();
        assert!(html.contains("googletagmanager.com/gtag/js?id=G-P40MWFRCWN"), "{file}: no analytics in release");
    }
    fs::remove_dir_all(&staging).unwrap();
}
