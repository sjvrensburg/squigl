//! Downloads the built-in models into a directory, one folder per model, verifying
//! every file's SHA-256 against the manifest compiled into `squigl-models`.
//!
//! ```text
//! cargo run --release -p squigl-models --example fetch_models -- DIR
//! ```
//!
//! The release workflow builds the models archive with it, so the archive carries the
//! checksums of the binaries it ships beside. Point `SQUIGL_MODEL_DIR` at `DIR` (or put
//! it at `models/` next to the executable) to use the result.

use std::cell::Cell;
use std::path::PathBuf;

use anyhow::{Context, Result};
use squigl_engine::model::ModelPhase;

fn main() -> Result<()> {
    let dir: PathBuf = std::env::args_os()
        .nth(1)
        .map(Into::into)
        .context("usage: fetch_models DIR")?;
    for spec in squigl_models::models::ALL {
        let target = dir.join(spec.name);
        // Each distinct line once: progress comes per whole per cent.
        let last = Cell::new(None);
        let report = |phase: ModelPhase| {
            let line = phase.describe();
            if last.replace(Some(line.clone())).as_ref() != Some(&line) {
                eprintln!("{}: {line}", spec.name);
            }
        };
        spec.download_into(&target, &report, &Default::default())?;
        println!("{}", target.display());
    }
    Ok(())
}
