//! Binary entry point.
//!
//! * In the browser (wasm32) it merely starts the page: Trunk's generated loader calls `main` once the module is ready.
//! * Natively it is a small command-line filter, convenient for checking the rules on `before`/`after` files:
//!   `cargo run -- --preset proof --from plain --to plain < before.txt > after.txt`; English texts add
//!   `--lang en --variety british` (or `american`).

#[cfg(target_arch = "wasm32")]
fn main() {
    // Turn Rust panics into readable messages in the browser console instead of a bare "unreachable" trap.
    console_error_panic_hook::set_once();
    schik_wasm::ui::start();
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::io::Result<()> {
    use schik_wasm::{engine, rules::PRESETS, settings::{EnglishVariety, Settings}};
    use std::io::{Read, Write};

    // Parse `--key value` pairs; anything unknown is reported but does not stop the run.
    let mut settings = Settings::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args.next().unwrap_or_default();
        match arg.as_str() {
            "--preset" if PRESETS.iter().any(|p| p.id == value) => settings.apply_preset(&value),
            "--from" => settings.input_format = value.parse().unwrap_or_default(),
            "--to" => settings.output_format = value.parse().unwrap_or_default(),
            // What to do with a LaTeX preamble: keep, add, minimal, or remove (see `formats::Preamble`).
            "--preamble" => settings.latex_preamble = value.parse().unwrap_or_default(),
            // The language of the text, as a page locale: ru (the default), uk, en, fr, or int (see `rules::Scope`).
            "--lang" => settings.locale = Some(value),
            // British or American conventions for the English rules (see `settings::EnglishVariety`).
            "--variety" => settings.english_variety = EnglishVariety::parse(&value).unwrap_or_default(),
            other => eprintln!("Неизвестный аргумент или предустановка: {other} {value}"),
        }
    }
    // The formats decide the automatic rules (protection of LaTeX or HTML input, the LaTeX group for LaTeX output).
    settings.sync_auto_rules();

    // Read the whole of standard input, typograph it, and print the converted result.
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let outcome = engine::typograph(&input, &settings);
    for warning in &outcome.warnings {
        eprintln!("Предупреждение: {warning}");
    }
    let text = outcome.marked.export(settings.output_format, settings.input_format);
    std::io::stdout().write_all(text.as_bytes())
}
