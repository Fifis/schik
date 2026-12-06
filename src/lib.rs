//! ШиК — a Russian typographer that runs entirely in the browser.
//!
//! The crate is split so that everything except the thin browser glue (`ui`) is ordinary, platform-independent Rust
//! that can be unit-tested natively with `cargo test`:
//!
//! * `rules`    — the registry of replacement rules, their groups, highlight classes, and preset membership;
//! * `engine`   — applies the enabled rules and remembers which characters each rule changed;
//! * `formats`  — conversion between plain Unicode text, HTML entities, and LaTeX commands;
//! * `settings` — the in-memory state of radio buttons and checkboxes, loadable from and savable to JSON;
//! * `stats`    — usage statistics of the session: texts, sentences, the most frequent rules and preset;
//! * `ui`       — the WebAssembly side: reads the page, calls the engine, writes the coloured result.

pub mod engine;
pub mod formats;
pub mod rules;
pub mod settings;
pub mod stats;

#[cfg(target_arch = "wasm32")]
pub mod ui;
