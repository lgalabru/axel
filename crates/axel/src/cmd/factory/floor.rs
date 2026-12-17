//! `axel factory open`: the floor (RFD 0011, "The floor"). Inside Rex, a
//! window of three panes: the floor on the left, and on the right the
//! conversation above the composer, both following the thread picked on the
//! floor. Outside Rex, the floor alone.
//!
//! The panes share one small file, the focus: the floor writes the picked
//! thread's id there, and the two panes on the right switch when it changes.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use anyhow::{Context, Result};
use axel_i18n::t;
use axel_tui::floor::{Floor, FloorHost, producers};

use crate::cmd::{Ctx, ui};

/// Columns kept for the conversation and composer (about 350 px at a usual
/// font size, as the owner asked).
const CONVERSATION_COLUMNS: u16 = 48;

/// The share of the right column the conversation keeps over the composer.
const CONVERSATION_RATIO: f64 = 0.78;

/// Recent projects searched for a factory repository's checkout. The store
/// lists them most recent first; an owner has a few hundred at most.
const PROJECTS_SEARCHED_MAX: usize = 512;

/// Bytes read from a focus file: a thread id is 26 characters.
const FOCUS_BYTES_MAX: u64 = 256;

/// Which of the floor's right-hand panes this process is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum FollowPane {
    Messages,
    Composer,
}

/// The focus file of the floor of `root`, under Axel's home.
fn focus_file(root: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut hasher);
    let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    crate::paths::home().join("floor").join(format!("{name}-{:016x}", hasher.finish())).join("focus")
}

/// The thread the focus names, if any. A missing, unreadable or malformed
/// file names none: the panes then ask for a pick.
pub fn read_focus(file: &Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    let file = std::fs::File::open(file).ok()?;
    // One byte past the bound tells a long file from one exactly at it.
    file.take(FOCUS_BYTES_MAX + 1).read_to_string(&mut text).ok()?;
    let id = text.trim();
    is_thread_id(id).then(|| id.to_string())
}

/// Point the panes at `thread`: written whole, then renamed, so a reader
/// never sees half an id.
fn write_focus(file: &Path, thread: &str) -> Result<()> {
    assert!(is_thread_id(thread), "a thread id is plain text within the bound");
    let directory = file.parent().context("a focus file has a directory")?;
    std::fs::create_dir_all(directory)?;
    let staged = directory.join("focus.new");
    std::fs::write(&staged, thread)?;
    std::fs::rename(&staged, file)?;
    Ok(())
}

fn is_thread_id(thread: &str) -> bool {
    !thread.is_empty() && thread.len() as u64 <= FOCUS_BYTES_MAX && thread.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn open(path: &Path) -> Result<()> {
    let root = path.canonicalize().with_context(|| t!("no factory directory at {path}", path = path.display()).to_string())?;
    let focus = focus_file(&root);
    let ctx = Ctx::open()?;
    let Some(rex) = ctx.rex.as_ref() else {
        drop(ctx);
        return run_floor(&root, &focus);
    };
    let exe = std::env::current_exe().context(t!("finding the axel binary"))?;
    let exe = exe.display().to_string();
    let root_text = root.display().to_string();
    let focus_text = focus.display().to_string();
    let floor_cmd = vec![exe.clone(), "factory".into(), "floor".into(), root_text, "--focus".into(), focus_text.clone()];
    let follow = |pane: &str| vec![exe.clone(), "factory".into(), "follow".into(), pane.into(), "--focus".into(), focus_text.clone()];
    let env = ui::passthrough_env();
    let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let window = rex.new_window(&t!("floor · {name}", name = name), &floor_cmd, Some(&root), &env, true)?;
    let floor_block = window.block_ids.first().context(t!("Rex opened no pane for the floor"))?.clone();
    let columns = rex.terminal_size(&floor_block).map(|s| s.columns).unwrap_or(160);
    let keep = 1.0 - f64::from(CONVERSATION_COLUMNS) / f64::from(columns.max(CONVERSATION_COLUMNS * 2));
    let messages = rex.split_right(&floor_block, t!("conversation"), &follow("messages"), keep, Some(&root), &env, false)?;
    rex.split_below(&messages, t!("composer"), &follow("composer"), CONVERSATION_RATIO, Some(&root), &env, false)?;
    // Rex opens the window behind the current one even when asked to focus
    // it; bring it forward once its panes are in place.
    rex.focus_window(&window.window_id)?;
    Ok(())
}

/// The floor pane: start the producers, then draw until the owner quits.
pub fn run_floor(root: &Path, focus: &Path) -> Result<()> {
    let (sender, events) = mpsc::channel();
    let open: producers::OpenStore = Box::new(|| {
        let ctx = Ctx::open()?;
        let owner = ctx.owner()?.public().to_string();
        Ok((ctx.store, owner))
    });
    producers::watch_store(open, sender.clone());
    producers::watch_factory(root.to_path_buf(), sender.clone());
    // The ledger follows the factory as it is now; a factory that does not
    // load leaves the floor without asks, and says why.
    let line = match open_line(root) {
        Ok((ledger, path)) => {
            producers::watch_line(path, sender);
            Some(std::cell::RefCell::new(ledger))
        }
        Err(error) => {
            let _ = sender.send(axel_tui::floor::FloorEvent::Failed(format!("{error:#}"))); // the floor runs on
            None
        }
    };
    let floor = Floor::new(root.to_path_buf(), read_focus(focus));
    let on_focus = |thread: &str| {
        if let Err(error) = write_focus(focus, thread) {
            // The floor keeps running; the panes keep their thread.
            eprintln!("axel: {error:#}");
        }
    };
    let ledger = || line.as_ref().context(t!("the factory's ledger is not open"));
    let on_ask = |repo: &str, text: &str| start_ask(root, &mut ledger()?.borrow_mut(), repo, text);
    let on_owner = |command: &axel_line::Command| -> Result<()> {
        let request = format!("floor-{}-{}", now_ms(), std::process::id());
        ledger()?.borrow_mut().execute(&request, &axel_line::Actor::Owner, command, now_ms())?;
        Ok(())
    };
    axel_tui::floor::run(events, floor, &FloorHost { focus: &on_focus, ask: &on_ask, owner: &on_owner })
}

/// Opens the factory's ledger, recording the factory as it is now: its
/// handle, its foreman's key, its repositories and stages.
fn open_line(root: &Path) -> Result<(axel_line::Ledger, PathBuf)> {
    let factory = axel_factory::load(root).factory.context(t!("the factory has errors: run axel factory check"))?;
    let ctx = Ctx::open()?;
    let foreman_name = &factory.worker(factory.foreman).name;
    let foreman = ctx
        .store
        .agent_by_name(foreman_name)?
        .with_context(|| t!("no agent named {name}: create it with axel agent new", name = foreman_name).to_string())?;
    let config = axel_line::Config {
        factory: factory.handle.clone(),
        foreman: foreman.pubkey,
        repositories: factory.repositories.iter().map(|r| r.key()).collect(),
        stages: factory.blueprint.iter().flat_map(|b| b.stages.iter().map(|s| s.name.clone())).collect(),
    };
    let path = axel_line::ledger_path(&crate::paths::home(), &factory.handle);
    Ok((axel_line::Ledger::open(&path, &config)?, path))
}

fn now_ms() -> i64 {
    // A clock before 1970 is a broken machine; the ledger then records 0.
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A new ask from the floor: a thread in the repository's local checkout,
/// recorded in the ledger, then handed to the factory's foreman with what to
/// follow. The thread's id.
fn start_ask(root: &Path, ledger: &mut axel_line::Ledger, repo: &str, text: &str) -> Result<String> {
    assert!(!text.trim().is_empty(), "the floor sends only an ask with text");
    let loaded = axel_factory::load(root);
    let factory = loaded.factory.context(t!("the factory has errors: run axel factory check"))?;
    let ctx = Ctx::open()?;
    let checkout = checkout_of(&ctx, repo)?;
    let thread = crate::cmd::thread::record_thread(&ctx, text, &[checkout])?;
    let create = axel_line::Command::Create { text: text.to_string(), repo: repo.to_string(), thread: Some(thread.id.clone()) };
    // Keyed by the new thread, so a retry of this ask cannot record it twice.
    let receipt = ledger.execute(&format!("ask-{}", thread.id), &axel_line::Actor::Owner, &create, now_ms())?;
    let axel_line::Receipt::Created(ask) = receipt else { unreachable!("a create is answered with its new ask") };
    let foreman = &factory.worker(factory.foreman).name;
    ui::summon(&ctx, &thread.id, foreman, &kickoff(&factory.name, &factory.handle, root, ask, text), &[])?;
    Ok(thread.id)
}

/// The most recently opened local checkout of `repo` (`owner/name`). Until
/// `axel factory sync` places clones in the factory's `repos/`, Axel knows a
/// checkout only once a thread has used it.
fn checkout_of(ctx: &Ctx, repo: &str) -> Result<PathBuf> {
    let suffix = format!("/{}", repo.to_ascii_lowercase());
    let projects = ctx.store.recent_projects(PROJECTS_SEARCHED_MAX)?;
    projects
        .into_iter()
        .filter(|p| p.repo_key.as_deref().is_some_and(|k| k.to_ascii_lowercase().ends_with(&suffix)))
        .map(|p| p.path)
        .find(|path| path.is_dir())
        .with_context(|| t!("no local checkout of {repo} known to Axel: open a thread in it once", repo = repo).to_string())
}

/// The foreman's first message. Read by a model, so English, not translated.
fn kickoff(factory: &str, handle: &str, root: &Path, ask: axel_line::AskId, text: &str) -> String {
    let number = ask.0;
    format!(
        "New ask from the owner, ask {ask} in the {factory} factory's ledger:\n\n{text}\n\n\
         Run it through the factory at {root}. Read its factory.yaml, stages/ and skills/, then follow the blueprint \
         from its start. Route each stage to the worker it names, pass each stage's declared inputs, and stop at every \
         gate for the owner's answer. Begin every message you hand a worker with the line `stage: <stage name>`.\n\n\
         Keep the ledger true at every step with ask_update (factory: \"{handle}\", ask: {number}): action stage when \
         you hand a stage to a worker, wait when it waits on the owner, finish when it is done (note: what was \
         delivered). The owner closes it. When the owner asks about any request, answer from ask_list, never from \
         memory: every session of the foreman shares that ledger. You are the foreman: you route and report, you do \
         not do the stages' work yourself.",
        root = root.display()
    )
}

/// One of the right-hand panes.
pub fn follow(pane: FollowPane, focus: &Path) -> Result<()> {
    let current = || read_focus(focus);
    match pane {
        FollowPane::Messages => ui::run_floor_stream(&current),
        FollowPane::Composer => ui::run_floor_compose(&current),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_focus_round_trips_and_refuses_junk() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("floor/focus");
        assert_eq!(read_focus(&file), None, "no file names no thread");
        write_focus(&file, "01JF3KABCDEF").unwrap();
        assert_eq!(read_focus(&file).as_deref(), Some("01JF3KABCDEF"));
        std::fs::write(&file, "../../etc/passwd").unwrap();
        assert_eq!(read_focus(&file), None, "a path is not a thread id");
        std::fs::write(&file, "x".repeat(FOCUS_BYTES_MAX as usize + 10)).unwrap();
        assert_eq!(read_focus(&file), None, "a file past the bound names no thread");
        std::fs::write(&file, "x".repeat(FOCUS_BYTES_MAX as usize)).unwrap();
        assert!(read_focus(&file).is_some(), "a file at the bound is read");
    }

    #[test]
    fn the_kickoff_names_the_ask_the_factory_and_the_foreman_s_role() {
        let text = kickoff("Machine Trading", "machine-trading", Path::new("/f/mt"), axel_line::AskId(7), "add a quote cache");
        assert!(text.contains("add a quote cache"));
        assert!(text.contains("ask #7 in the Machine Trading factory's ledger"));
        assert!(text.contains("factory at /f/mt"));
        assert!(text.contains("stop at every gate"));
        assert!(text.contains(r#"ask_update (factory: "machine-trading", ask: 7)"#), "the foreman keeps the ledger true: {text}");
        assert!(text.contains("answer from ask_list"));
    }

    #[test]
    fn each_factory_has_its_own_focus_file() {
        let a = focus_file(Path::new("/f/scarce"));
        let b = focus_file(Path::new("/g/scarce"));
        assert_ne!(a, b);
        assert!(a.to_string_lossy().contains("scarce-"));
    }
}
