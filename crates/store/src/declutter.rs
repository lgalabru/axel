//! Declutter (RFD 0008): a thread's switch, the default for threads without
//! one, and how much a decluttered thread shows of each agent.
//!
//! All of it is local-only, never an envelope: it says how one person looks
//! at a thread on this machine, and changes nothing a thread holds.

use rusqlite::{OptionalExtension, params};

use crate::{DeclutterWhen, Error, Store, Visibility};

/// The `thread_views` row that stands for every thread without its own.  No
/// thread has this id: they are UUIDs.
const EVERY_THREAD: &str = "*";
/// The level of an agent in `thread_agent_declutter`; `None` for one without
/// a row there.  The table may also hold the levels of declutter's first
/// version (`everything`, `outcomes`, `replies`), some set by no more than a
/// mention.  They count as no level here, and that version reads these as
/// none: so everything isn't called `everything`.
fn stored_level(visibility: Visibility) -> Option<&'static str> {
    match visibility {
        Visibility::Status => None,
        Visibility::Replies => Some("results"),
        Visibility::Steps => Some("work"),
    }
}

impl Store {
    fn view_switch(&self, id: &str) -> Result<Option<bool>, Error> {
        Ok(self.conn.query_row("SELECT declutter FROM thread_views WHERE thread_id = ?1", params![id], |r| r.get(0)).optional()?)
    }

    fn set_view_switch(&self, id: &str, on: Option<bool>) -> Result<(), Error> {
        match on {
            Some(on) => self.conn.execute(
                "INSERT INTO thread_views (thread_id, declutter) VALUES (?1, ?2)
                 ON CONFLICT(thread_id) DO UPDATE SET declutter = ?2",
                params![id, on],
            )?,
            None => self.conn.execute("DELETE FROM thread_views WHERE thread_id = ?1", params![id])?,
        };
        Ok(())
    }

    /// What `thread_id` was switched to by hand; `None` when it never was
    /// and the default decides ([`Store::declutter_when`]).
    pub fn thread_declutter(&self, thread_id: &str) -> Result<Option<bool>, Error> {
        self.view_switch(thread_id)
    }

    /// Switch declutter on or off for `thread_id`; `None` leaves it to the
    /// default again.
    pub fn set_thread_declutter(&self, thread_id: &str, on: Option<bool>) -> Result<(), Error> {
        self.set_view_switch(thread_id, on)
    }

    /// When a thread nobody switched is decluttered.
    pub fn declutter_when(&self) -> Result<DeclutterWhen, Error> {
        Ok(match self.view_switch(EVERY_THREAD)? {
            None => DeclutterWhen::Team,
            Some(true) => DeclutterWhen::Always,
            Some(false) => DeclutterWhen::Never,
        })
    }

    pub fn set_declutter_when(&self, when: DeclutterWhen) -> Result<(), Error> {
        self.set_view_switch(
            EVERY_THREAD,
            match when {
                DeclutterWhen::Team => None,
                DeclutterWhen::Always => Some(true),
                DeclutterWhen::Never => Some(false),
            },
        )
    }

    /// Whether `thread_id` is shown decluttered: its own switch, else the
    /// default for a thread with its agents.
    pub fn is_decluttered(&self, thread_id: &str) -> Result<bool, Error> {
        if let Some(on) = self.thread_declutter(thread_id)? {
            return Ok(on);
        }
        Ok(self.declutter_when()?.applies(self.thread_agents(thread_id)?.len()))
    }

    /// The agents (public keys) `thread_id` shows more of than their status
    /// while it is decluttered, and how much.
    pub fn agent_visibility(&self, thread_id: &str) -> Result<Vec<(String, Visibility)>, Error> {
        let mut st = self.conn.prepare("SELECT agent_pubkey, level FROM thread_agent_declutter WHERE thread_id = ?1 ORDER BY agent_pubkey")?;
        let rows = st.query_map(params![thread_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<Result<Vec<_>, _>>()?;
        let known = |level: &str| [Visibility::Replies, Visibility::Steps].into_iter().find(|v| stored_level(*v) == Some(level));
        Ok(rows.into_iter().filter_map(|(agent, level)| Some((agent, known(&level)?))).collect())
    }

    /// How much `thread_id` shows of `agent` while it is decluttered.
    pub fn set_agent_visibility(&self, thread_id: &str, agent: &str, visibility: Visibility) -> Result<(), Error> {
        match stored_level(visibility) {
            Some(level) => self.conn.execute(
                "INSERT INTO thread_agent_declutter (thread_id, agent_pubkey, level) VALUES (?1, ?2, ?3)
                 ON CONFLICT(thread_id, agent_pubkey) DO UPDATE SET level = ?3",
                params![thread_id, agent, level],
            )?,
            None => self.conn.execute("DELETE FROM thread_agent_declutter WHERE thread_id = ?1 AND agent_pubkey = ?2", params![thread_id, agent])?,
        };
        Ok(())
    }

    /// Only the status of every agent on `thread_id` again.
    pub fn clear_agent_visibility(&self, thread_id: &str) -> Result<(), Error> {
        self.conn.execute("DELETE FROM thread_agent_declutter WHERE thread_id = ?1", params![thread_id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_follows_the_default_until_it_is_switched_and_again_once_it_lets_go() {
        let s = Store::open_memory().unwrap();
        assert_eq!(s.declutter_when().unwrap(), DeclutterWhen::Team);
        assert_eq!(s.thread_declutter("T1").unwrap(), None);
        assert!(!s.is_decluttered("T1").unwrap(), "nobody is on it");
        s.set_declutter_when(DeclutterWhen::Always).unwrap();
        assert!(s.is_decluttered("T1").unwrap());
        s.set_thread_declutter("T1", Some(false)).unwrap();
        assert!(!s.is_decluttered("T1").unwrap(), "its own switch wins");
        assert!(s.is_decluttered("T2").unwrap(), "the switch is per thread");
        s.set_declutter_when(DeclutterWhen::Never).unwrap();
        assert!(!s.is_decluttered("T2").unwrap());
        s.set_thread_declutter("T1", Some(true)).unwrap();
        assert!(s.is_decluttered("T1").unwrap());
        s.set_thread_declutter("T1", None).unwrap();
        assert!(!s.is_decluttered("T1").unwrap(), "back to the default");
        s.set_declutter_when(DeclutterWhen::Team).unwrap();
        assert_eq!(s.declutter_when().unwrap(), DeclutterWhen::Team);
    }

    #[test]
    fn by_default_a_thread_is_decluttered_from_its_second_agent() {
        assert_eq!([0, 1, 2, 9].map(|n| DeclutterWhen::default().applies(n)), [false, false, true, true]);
        assert!(DeclutterWhen::Always.applies(0) && !DeclutterWhen::Never.applies(9));
    }

    #[test]
    fn a_thread_keeps_how_much_it_shows_of_each_agent_and_no_other_thread_does() {
        use Visibility::{Replies, Status, Steps};
        let s = Store::open_memory().unwrap();
        let level = |agent: &str, v| s.set_agent_visibility("T1", agent, v).unwrap();
        let of = |thread: &str| s.agent_visibility(thread).unwrap();
        level("B", Replies);
        level("A", Replies);
        level("A", Steps);
        assert_eq!(of("T1"), [("A".into(), Steps), ("B".into(), Replies)]);
        assert!(of("T2").is_empty());
        level("A", Status);
        assert_eq!(of("T1"), [("B".into(), Replies)]);
        s.clear_agent_visibility("T1").unwrap();
        assert!(of("T1").is_empty());
        assert_eq!([Status, Replies, Steps].map(Visibility::next), [Replies, Steps, Status]);
        assert!(Status < Replies && Replies < Steps && Visibility::default() == Status);
    }

    #[test]
    fn the_levels_of_the_first_version_show_nothing_more() {
        let s = Store::open_memory().unwrap();
        for (agent, level) in [("A", "everything"), ("B", "outcomes"), ("C", "replies")] {
            s.conn.execute("INSERT INTO thread_agent_declutter (thread_id, agent_pubkey, level) VALUES ('T1', ?1, ?2)", params![agent, level]).unwrap();
        }
        assert!(s.agent_visibility("T1").unwrap().is_empty(), "a mention used to set `everything`: nobody asked to see it all");
        s.set_agent_visibility("T1", "A", Visibility::Replies).unwrap();
        assert_eq!(s.agent_visibility("T1").unwrap(), [("A".into(), Visibility::Replies)], "a level that is there is replaced");
    }
}
