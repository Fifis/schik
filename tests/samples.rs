//! The «Пробный текст» button fetches `test.txt`, `test.tex`, or `test.html` from beside the page. They live in
//! `static/` and Trunk copies them into `dist/` by the `copy-file` directives in `index.html`; this test guards both
//! halves, so that the button never meets a 404 after a build.

use std::{fs, path::Path};

#[test]
fn every_sample_exists_is_utf8_and_is_copied_by_trunk() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let index = fs::read_to_string(root.join("index.html")).expect("index.html");
    for name in ["test.txt", "test.tex", "test.html"] {
        // The file is present and readable as UTF-8 text (fs::read_to_string fails on invalid UTF-8).
        let text = fs::read_to_string(root.join("static").join(name)).unwrap_or_else(|e| panic!("static/{name}: {e}"));
        assert!(!text.trim().is_empty(), "static/{name} is empty");
        // Trunk is told to copy it next to index.html.
        let directive = format!(r#"<link data-trunk rel="copy-file" href="static/{name}">"#);
        assert!(index.contains(&directive), "index.html lacks {directive}");
    }
}
