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
fn text_fields_are_half_the_window_high() {
    // The shared theme fixes the height once; the application must size its text fields with it, not with its own
    // number (formerly 45 vh, 50 dvh including the labels, or 75 vh in the three applications).
    assert!(read("web/shared/triad.css").contains("--pane-height: 50dvh;"), "the shared pane height is not 50dvh");
    let own = read("web/app.css");
    assert!(own.contains("height: var(--pane-height);"), "web/app.css does not use the shared pane height");
    for stale in ["45vh", "75vh", "50vh"] {
        assert!(!own.contains(stale), "web/app.css still sets a height of its own: {stale}");
    }
}
