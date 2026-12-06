//! The «Пробный текст» button fetches `test.txt`, `test.tex`, or `test.html` from beside the page. They live in
//! `web/static/` and Trunk copies them into `dist/` by the `copy-file` directives in `web/index.html`; this test guards
//! both halves, so that the button never meets a 404 after a build. It also checks that Trunk builds that page.

use std::{fs, path::Path};

#[test]
fn every_sample_exists_is_utf8_and_is_copied_by_trunk() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let trunk = fs::read_to_string(root.join("Trunk.toml")).expect("Trunk.toml");
    assert!(trunk.contains(r#"target = "web/index.html""#), "Trunk.toml does not build web/index.html");
    let web = root.join("web");
    let index = fs::read_to_string(web.join("index.html")).expect("web/index.html");
    for name in ["test.txt", "test.tex", "test.html"] {
        // The file is present and readable as UTF-8 text (fs::read_to_string fails on invalid UTF-8).
        let path = web.join("static").join(name);
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("web/static/{name}: {e}"));
        assert!(!text.trim().is_empty(), "web/static/{name} is empty");
        // Trunk is told to copy it next to index.html (paths in the directive are relative to the page).
        let directive = format!(r#"<link data-trunk rel="copy-file" href="static/{name}">"#);
        assert!(index.contains(&directive), "web/index.html lacks {directive}");
    }
}
