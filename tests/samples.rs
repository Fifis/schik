//! The «Пробный текст» button fetches `test-ru.txt`, `test.tex`, or `test.html` from beside the page; for plain text,
//! the English, French, and Ukrainian pages take `test-en.txt`, `test-fr.txt`, or `test-uk.txt`. They live in
//! `web/static/` and Trunk copies them into `dist/` by the `copy-file` directives in `web/index.html`; this test guards
//! both halves, so that the button never meets a 404 after a build. It also checks that Trunk builds that page, and
//! that each translation keeps the whitespace defects of the Russian original, line by line.

use std::{fs, path::Path};

#[test]
fn every_sample_exists_is_utf8_and_is_copied_by_trunk() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let trunk = fs::read_to_string(root.join("Trunk.toml")).expect("Trunk.toml");
    assert!(trunk.contains(r#"target = "web/index.html""#), "Trunk.toml does not build web/index.html");
    let web = root.join("web");
    let index = fs::read_to_string(web.join("index.html")).expect("web/index.html");
    for name in ["test-ru.txt", "test-en.txt", "test-fr.txt", "test-uk.txt", "test.tex", "test.html"] {
        // The file is present and readable as UTF-8 text (fs::read_to_string fails on invalid UTF-8).
        let path = web.join("static").join(name);
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("web/static/{name}: {e}"));
        assert!(!text.trim().is_empty(), "web/static/{name} is empty");
        // Trunk is told to copy it next to index.html (paths in the directive are relative to the page).
        let directive = format!(r#"<link data-trunk rel="copy-file" href="static/{name}">"#);
        assert!(index.contains(&directive), "web/index.html lacks {directive}");
    }
}

/// The translated samples are the Russian one in other words: the same lines, each with the same leading and trailing
/// whitespace and the same number of tabs, no-break, narrow no-break, and thin spaces, which are what the spacing rules
/// are tested on. Words, quotation marks, and abbreviations are free to differ.
#[test]
fn translated_samples_keep_the_whitespace_of_the_original() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/static");
    let original = fs::read_to_string(folder.join("test-ru.txt")).expect("test-ru.txt");
    let edges = |line: &str| {
        let core = line.trim_matches([' ', '\t', '\u{A0}', '\u{202F}', '\u{2009}']);
        let start = line.find(core).unwrap_or(line.len());
        let spaces = ['\t', '\u{A0}', '\u{202F}', '\u{2009}'];
        let counts: Vec<usize> = spaces.iter().map(|c| line.matches(*c).count()).collect();
        (line[..start].to_string(), line[start + core.len()..].to_string(), core.is_empty(), counts)
    };
    for name in ["test-en.txt", "test-fr.txt", "test-uk.txt"] {
        let translation = fs::read_to_string(folder.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(translation.lines().count(), original.lines().count(), "{name} has a different number of lines");
        for (number, (theirs, ours)) in translation.lines().zip(original.lines()).enumerate() {
            assert_eq!(edges(theirs), edges(ours), "{name}, line {}: whitespace differs from test-ru.txt", number + 1);
        }
    }
}
