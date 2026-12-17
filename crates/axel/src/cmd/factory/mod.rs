//! `axel factory`: factory trees (RFD 0011). Phase 1 has one command,
//! `check`, which validates a tree and draws what Axel would make of it.

mod floor;
mod render;

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};
use axel_factory::{Loaded, SUPPORT, load};
use serde::Serialize;

use crate::cli::FactoryCommand;
pub use floor::FollowPane;

/// The version of `check --json`'s shape; bumped on any incompatible change.
const CHECK_JSON_FORMAT: u32 = 1;

/// The widest a drawing gets, so long conditions wrap the eye, not the screen.
const WIDTH_MAX: usize = 120;

/// The width used when stdout is not a terminal.
const WIDTH_DEFAULT: usize = 100;

pub fn run(command: FactoryCommand) -> Result<()> {
    match command {
        FactoryCommand::Check { path, json } => check(&path, json),
        FactoryCommand::Open { path } => floor::open(&path),
        FactoryCommand::Floor { path, focus } => floor::run_floor(&path, &focus),
        FactoryCommand::Follow { pane, focus } => floor::follow(pane, &focus),
    }
}

fn check(path: &Path, json: bool) -> Result<()> {
    let root = path.canonicalize().with_context(|| format!("{}", path.display()))?;
    let loaded = load(&root);
    let mut out = std::io::stdout().lock();
    if json {
        serde_json::to_writer_pretty(&mut out, &CheckJson::of(&root, &loaded))?;
        writeln!(out)?;
    } else {
        let width = terminal_width();
        let paint = render::Paint::new(console::colors_enabled());
        write!(out, "{}", render::check(&root, &loaded, &paint, width))?;
    }
    out.flush()?;
    let code = loaded.exit_code();
    if code != 0 {
        // The exit status is the answer for scripts: 1 unsupported, 2 errors.
        std::process::exit(i32::from(code));
    }
    Ok(())
}

fn terminal_width() -> usize {
    let term = console::Term::stdout();
    if !term.is_term() {
        return WIDTH_DEFAULT;
    }
    usize::from(term.size().1).clamp(40, WIDTH_MAX)
}

/// `check --json`, documented in `docs/CONTRACTS.md`.
#[derive(Serialize)]
struct CheckJson<'a> {
    format: u32,
    root: String,
    exit_code: u8,
    /// The fixed statement RFD 0002 and 0011 require before anything else.
    notice: &'static str,
    factory: Option<&'a axel_factory::EffectiveFactory>,
    diagnostics: &'a [axel_factory::Diagnostic],
    support: &'static [axel_factory::SupportEntry],
}

impl<'a> CheckJson<'a> {
    fn of(root: &Path, loaded: &'a Loaded) -> CheckJson<'a> {
        CheckJson {
            format: CHECK_JSON_FORMAT,
            root: root.display().to_string(),
            exit_code: loaded.exit_code(),
            notice: render::NOTICE_EN,
            factory: loaded.factory.as_ref(),
            diagnostics: &loaded.diagnostics,
            support: SUPPORT,
        }
    }
}

#[cfg(test)]
mod tests;
