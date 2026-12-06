//! Golden tests (task 1.0): every `tests/fixtures/<preset>-before.txt` is processed with that preset in plain-text
//! mode and compared with `<preset>-after.txt`, which holds the text as it should be.
//!
//! To regenerate an expected file after deliberately changing the rules, run
//! `cargo run -- --preset proof < tests/fixtures/proof-before.txt > tests/fixtures/proof-after.txt`
//! and then *read the difference* before committing it.

use schik_wasm::{engine, formats::Format, settings::Settings};
use std::{fs, path::Path};

#[test]
fn fixtures_match_expected_output() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut checked = 0;
    for entry in fs::read_dir(&dir).expect("fixtures directory") {
        let path = entry.expect("directory entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
        let Some(preset) = name.strip_suffix("-before.txt") else { continue };

        // Process the "before" file with the preset named in its file name.
        let mut settings = Settings::default();
        settings.apply_preset(preset);
        let before = fs::read_to_string(&path).expect("before file");
        let expected = fs::read_to_string(dir.join(format!("{preset}-after.txt"))).expect("matching after file");
        let actual = engine::typograph(&before, &settings).marked.export(Format::Plain, Format::Plain);

        // Compare line by line, so that a failure points at the exact line rather than at the whole text.
        for (i, (a, e)) in actual.lines().zip(expected.lines()).enumerate() {
            assert_eq!(a, e, "{name}, line {}", i + 1);
        }
        assert_eq!(actual.lines().count(), expected.lines().count(), "{name}: different number of lines");
        checked += 1;
    }
    assert!(checked > 0, "no *-before.txt fixtures found");
}
