//! The floor's view of the assembly line: the asks in the factory's ledger,
//! the factory's threads no ask accounts for, and where each blueprint stage
//! stands, all read from the ledger rather than guessed.

use axel_line::{Ask, AskId, AskStatus};

use super::blueprint::StageMark;
use super::{Floor, RECENT_SECS, is_active};
use crate::model::{StatusState, ThreadRow};

impl Floor {
    /// The open asks, what needs the owner first: waiting on them, then done
    /// and ready to read, then running, then queued; oldest first within each.
    pub fn asks(&self) -> Vec<&Ask> {
        let rank = |status: AskStatus| match status {
            AskStatus::Waiting => 0,
            AskStatus::Done => 1,
            AskStatus::Running => 2,
            AskStatus::Queued => 3,
            AskStatus::Closed | AskStatus::Dropped => 4,
        };
        let mut asks: Vec<&Ask> = self.line.open().collect();
        asks.sort_by_key(|a| (rank(a.status), a.id));
        asks
    }

    /// Asks the owner closed or dropped.
    pub fn finished_asks(&self) -> usize {
        self.line.asks.iter().filter(|a| a.status.is_terminal()).count()
    }

    pub fn ask(&self, id: AskId) -> Option<&Ask> {
        self.line.ask(id)
    }

    /// The factory's open threads that no ask accounts for and that are worth
    /// a look (live, or touched within `RECENT_SECS`): work done off the
    /// books, shown so the owner can track it.
    pub fn untracked(&self) -> Vec<&ThreadRow> {
        let mut rows: Vec<&ThreadRow> = self
            .open_threads()
            .into_iter()
            .filter(|t| self.line.ask_of_thread(&t.id).is_none())
            .filter(|t| is_active(t.state) || self.is_recent(t))
            .collect();
        rows.sort_by_key(|t| (!is_active(t.state), std::cmp::Reverse(t.updated_at)));
        rows
    }

    /// The factory's other untracked open threads: quiet and old.
    pub fn quiet(&self) -> usize {
        self.open_threads()
            .into_iter()
            .filter(|t| self.line.ask_of_thread(&t.id).is_none())
            .filter(|t| !is_active(t.state) && !self.is_recent(t))
            .count()
    }

    pub(super) fn is_recent(&self, thread: &ThreadRow) -> bool {
        self.now.saturating_sub(thread.updated_at) <= RECENT_SECS
    }

    /// The repository (`owner/name`) of the factory a thread works in.
    pub(super) fn repo_of(&self, thread: &ThreadRow) -> Option<String> {
        let factory = self.factory.as_ref()?;
        factory
            .repositories
            .iter()
            .find(|r| {
                let suffix = format!("/{}/{}", r.owner, r.name).to_ascii_lowercase();
                thread.repo_keys.iter().any(|k| k.to_ascii_lowercase().ends_with(&suffix))
            })
            .map(|r| r.key())
    }

    /// Whether an ask's own thread has a failed session: shown on its stage.
    fn thread_failed(&self, ask: &Ask) -> bool {
        let Some(thread) = ask.threads.first() else { return false };
        self.store.threads.iter().any(|t| &t.id == thread && t.state == StatusState::Error)
    }

    /// Where each blueprint stage stands, from the open asks: running,
    /// waiting on the owner, failed (its thread's session failed), or done and
    /// not yet closed. When several asks are on one stage, the most urgent
    /// mark wins. The name is the stage's worker.
    pub fn stage_marks(&self) -> Vec<(axel_factory::StageId, StageMark, String)> {
        let Some(factory) = &self.factory else { return Vec::new() };
        let Some(drawn) = &factory.blueprint else { return Vec::new() };
        let rank = |mark: StageMark| match mark {
            StageMark::Waiting => 3,
            StageMark::Failed => 2,
            StageMark::Running => 1,
            StageMark::Done => 0,
        };
        let mut marks: Vec<(axel_factory::StageId, StageMark, String)> = Vec::new();
        for ask in self.line.open() {
            let Some(stage) = ask.stage.as_deref().and_then(|s| drawn.stage_id(s)) else { continue };
            let mark = match ask.status {
                AskStatus::Running if self.thread_failed(ask) => StageMark::Failed,
                AskStatus::Running => StageMark::Running,
                AskStatus::Waiting => StageMark::Waiting,
                AskStatus::Done => StageMark::Done,
                AskStatus::Queued | AskStatus::Closed | AskStatus::Dropped => continue,
            };
            let worker = factory.worker(drawn.stage(stage).worker).name.clone();
            match marks.iter_mut().find(|(s, _, _)| *s == stage) {
                Some(existing) if rank(mark) > rank(existing.1) => *existing = (stage, mark, worker),
                Some(_) => {}
                None => marks.push((stage, mark, worker)),
            }
        }
        marks
    }
}
