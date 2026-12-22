//! The «Пробный текст» button fetches the samples of the page's language from beside the page: `test-xx.txt`, the
//! plain-text sample, and for another input format the template `test-xx.md`, `test-xx.tex`, or `test-xx.html`, into
//! which the plain-text sample is merged (`formats::fill_sample_template`). They live in `web/static/` and Trunk copies
//! them into `dist/` by the `copy-file` directives in `web/index.html`; the first test guards both halves, so that the
//! button never meets a 404 after a build, and checks that Trunk builds that page. The samples are written for each
//! language separately, and are therefore not compared with one another.

use schik_wasm::formats::{self, Format, SAMPLE_PLACEHOLDER};
use std::{fs, path::Path};

const LANGUAGES: [&str; 4] = ["ru", "en", "fr", "uk"];
const TEMPLATES: [(&str, Format); 3] = [("md", Format::Markdown), ("tex", Format::Latex), ("html", Format::Html)];

fn sample(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/static").join(name);
    // fs::read_to_string fails on invalid UTF-8, so the file is also known to be UTF-8 text.
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("web/static/{name}: {e}"))
}

#[test]
fn every_sample_exists_is_utf8_and_is_copied_by_trunk() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let trunk = fs::read_to_string(root.join("Trunk.toml")).expect("Trunk.toml");
    assert!(trunk.contains(r#"target = "web/index.html""#), "Trunk.toml does not build web/index.html");
    let index = fs::read_to_string(root.join("web/index.html")).expect("web/index.html");
    for language in LANGUAGES {
        for extension in ["txt", "md", "tex", "html"] {
            let name = format!("test-{language}.{extension}");
            let text = sample(&name);
            assert!(!text.trim().is_empty(), "web/static/{name} is empty");
            // A template has exactly one place for the plain-text sample; the plain-text sample has none.
            let expected = if extension == "txt" { 0 } else { 1 };
            assert_eq!(text.matches(SAMPLE_PLACEHOLDER).count(), expected, "web/static/{name}: {SAMPLE_PLACEHOLDER}");
            // Trunk is told to copy it next to index.html (paths in the directive are relative to the page).
            let directive = format!(r#"<link data-trunk rel="copy-file" href="static/{name}">"#);
            assert!(index.contains(&directive), "web/index.html lacks {directive}");
        }
    }
}

/// Each template receives the plain-text sample of its language, converted by the ordinary export from plain text:
/// entities in HTML, commands and escapes in LaTeX, nothing in Markdown. The template around the placeholder is kept,
/// no paragraph or line-break markup is added, the lines and the blank lines between the examples stay where they
/// were, and the HTML is read back as the plain-text sample.
#[test]
fn samples_fill_their_templates_line_for_line() {
    for language in LANGUAGES {
        let plain = sample(&format!("test-{language}.txt"));
        // The final line breaks of the sample are dropped by the merge, the template having its own.
        let body = plain.trim_end_matches('\n');
        for (extension, format) in TEMPLATES {
            let name = format!("test-{language}.{extension}");
            let template = sample(&name);
            let filled = formats::fill_sample_template(&template, &plain, format);
            let (before, after) = template.split_once(SAMPLE_PLACEHOLDER).expect("the placeholder");
            assert!(filled.starts_with(before) && filled.ends_with(after), "{name}: the template is not kept");
            let inserted = &filled[before.len()..filled.len() - after.len()];
            let blank = |text: &str| text.lines().map(|line| line.trim().is_empty()).collect::<Vec<bool>>();
            assert_eq!(blank(inserted), blank(body), "{name}: lines or blank lines moved");
            for markup in ["<br", "<p>", "\\\\", "\\par"] {
                assert!(!inserted.contains(markup), "{name}: the sample received {markup}");
            }
            match format {
                Format::Markdown => assert_eq!(inserted, body, "{name}: Markdown differs"),
                Format::Html => {
                    // The import keeps the markup entities («&lt;») encoded, for the protection of tags; they are
                    // decoded here.
                    let read_back = formats::import(inserted, Format::Html).0;
                    let read_back = read_back.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
                    assert_eq!(read_back, body, "{name}: HTML is not read back");
                }
                _ => {}
            }
        }
    }
}
