//! The floor's producers: background threads that read the store and the
//! factory tree and send what changed. Each stops when the floor is gone
//! (its receiver dropped).

use std::path::PathBuf;

use axel_line::Ledger;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::Result;
use axel_factory::{Diagnostic, Digest, load};

use super::FloorEvent;
use crate::glue;
use crate::util::now_secs;

/// How often the store is read: as the dashboard refreshes a live thread.
const STORE_POLL: Duration = Duration::from_millis(500);

/// How often the tree is loaded again. A load reads a few kilobytes; edits
/// show within this.
const FACTORY_POLL: Duration = Duration::from_secs(1);

/// Opens this thread's own store connection and names the owner.
pub type OpenStore = Box<dyn FnOnce() -> Result<(axel_store::Store, String)> + Send>;

/// Read the dashboard data every `STORE_POLL` and send it.
pub fn watch_store(open: OpenStore, events: Sender<FloorEvent>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let (store, owner_pk) = match open() {
            Ok(opened) => opened,
            Err(error) => {
                // The floor shows the failure; nothing else to do without a store.
                let _ = events.send(FloorEvent::Failed(format!("{error:#}")));
                return;
            }
        };
        loop {
            let event = match glue::load_dashboard(&store, &owner_pk, now_secs()) {
                Ok(data) => FloorEvent::Store { data: Box::new(data), now: now_secs() },
                Err(error) => FloorEvent::Failed(format!("{error:#}")),
            };
            if events.send(event).is_err() {
                return;
            }
            std::thread::sleep(STORE_POLL);
        }
    })
}

/// Load the factory at `root` every `FACTORY_POLL`; send it when its digest
/// or its diagnostics changed, and the first time.
pub fn watch_factory(root: PathBuf, events: Sender<FloorEvent>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut last: Option<(Option<Digest>, Vec<Diagnostic>)> = None;
        loop {
            let loaded = load(&root);
            let seen = (loaded.factory.as_ref().map(|f| f.digest), loaded.diagnostics.clone());
            if last.as_ref() != Some(&seen) {
                last = Some(seen);
                if events.send(FloorEvent::Factory(Box::new(loaded))).is_err() {
                    return;
                }
            }
            std::thread::sleep(FACTORY_POLL);
        }
    })
}

/// How often the ledger is read: as often as the store, since the foreman's
/// sessions write it as they move asks.
const LINE_POLL: Duration = Duration::from_millis(500);

/// Read the factory's ledger every `LINE_POLL`; send it when it changed, and
/// the first time. The floor's own commands write it through the host.
pub fn watch_line(path: PathBuf, events: Sender<FloorEvent>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut ledger = match Ledger::open_existing(&path) {
            Ok(ledger) => ledger,
            Err(error) => {
                // The host creates the ledger before starting this; without it
                // the floor shows why and keeps the rest running.
                let _ = events.send(FloorEvent::Failed(error.to_string()));
                return;
            }
        };
        let mut last: Option<axel_line::State> = None;
        loop {
            match ledger.state() {
                Ok(state) if last.as_ref() != Some(state) => {
                    last = Some(state.clone());
                    if events.send(FloorEvent::Line(Box::new(state.clone()))).is_err() {
                        return;
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    if events.send(FloorEvent::Failed(error.to_string())).is_err() {
                        return;
                    }
                }
            }
            std::thread::sleep(LINE_POLL);
        }
    })
}
