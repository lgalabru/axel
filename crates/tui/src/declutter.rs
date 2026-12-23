//! Declutter (RFD 0008): what a decluttered view of a thread shows, and how
//! its agents are doing.
//!
//! Pure, and a view only: nothing is removed from a [`ThreadData`], so
//! sending, reply targets and agent states see the whole thread either way.
//!
//! What you wrote, what waits on you and what went wrong always show.  An
//! agent speaks when it answers you: with the last message of a finished
//! turn that a person started, or that the answer to something it asked for
//! on your behalf did.  While more answers are to come, what it says is a
//! note, and shows as its status.  Everything else is work, and shows as the
//! agents on the strip ([`crew`], [`crate::strip`]).  You can have more of an
//! agent ([`Visibility`]): what its finished turns came to, or everything.
//!
//! Short of everything, a turn still running shows nothing of its prose: its
//! last message isn't known until it ends, and the stream prints a row once.

use std::collections::{HashMap, HashSet};

use crate::model::{AgentColor, ItemKind, ItemStatus, Relay, StatusState, ThreadData, ThreadItem, Visibility};

/// The turn of what a session writes before its first prompt: a host counts
/// the turns it starts from one.
const BEFORE_ANY_PROMPT: i64 = 0;
/// The host returns a turn's answer after it records the turn's end.  For
/// this long after the end the answer still counts as on its way.
const ANSWER_GRACE_MS: i64 = 15_000;

/// A turn: a session and the turn's number in it.
type TurnKey<'a> = (&'a str, i64);

fn turn_key(it: &ThreadItem) -> TurnKey<'_> {
    (it.session_id.as_str(), it.turn)
}

/// How much of `agent` the thread shows while it is decluttered.
pub fn visibility(data: &ThreadData, agent: &str) -> Visibility {
    data.visibility.iter().find(|(n, _)| n.eq_ignore_ascii_case(agent)).map_or(Visibility::Status, |(_, v)| *v)
}

/// What an item is, in the terms a decluttered thread is described in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// A person's message: the owner's, or another participant's.
    Yours,
    /// Something that waits on you or went wrong: a permission, a question,
    /// its answer, an error.
    Request,
    /// What an agent says to you: the last message of a finished turn that
    /// answers you.
    Reply,
    /// The last message of a finished turn that answers another agent.
    Report,
    /// Any other prose of an agent: said along the way, in a turn that is
    /// still running, or while it waits for other agents' answers.
    Update,
    /// A message one agent sent another.
    AgentMessage,
    ToolCall,
    Thought,
    /// The end of a turn: the change line under its last message.
    TurnEnd,
}

/// What started a turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Opened {
    /// Nothing on the thread says.
    #[default]
    Unknown,
    Person,
    /// Another agent's message.
    Ask,
    /// The answer to a message of the agent's own.
    Answer,
}

/// What is known of one turn.
#[derive(Default)]
struct Turn {
    opened: Opened,
    /// A person's message is in it: it started the turn, or went into it.
    by_person: bool,
    /// It works on what a person asked its agent for.
    for_you: bool,
    /// The request it works on, as an index into `requests`.
    request: Option<usize>,
    /// The first message in it.
    started_at: Option<i64>,
    /// When and how it ended, when its end is in the window.
    ended: Option<(i64, Option<ItemStatus>)>,
    /// Its last assistant message.
    last_message: Option<usize>,
}

impl Turn {
    /// The last message of this turn, its session's `turn`th, is for you.  A
    /// turn nothing says the start of is shown, not guessed away; unless it
    /// is what a resumed session wrote before anyone wrote to it: its
    /// history, said again.
    fn answers_you(&self, turn: i64) -> bool {
        self.for_you || (self.opened == Opened::Unknown && turn != BEFORE_ANY_PROMPT)
    }
}

/// How far the answer to an [`Ask`] has come.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Answered {
    No,
    /// It waits in the asker's queue.
    Queued,
    /// It started a turn of the asker's.
    At(i64),
}

/// One agent asked another for something.
struct Ask<'a> {
    from: &'a str,
    to: &'a str,
    at: i64,
    session: &'a str,
    /// The turn it started; `None` while it is queued.
    turn: Option<i64>,
    answered: Answered,
    /// What the asker was working on, and whether for you.
    request: Option<usize>,
    for_you: bool,
}

/// A message, from [`ThreadData::sent`] or from an item it doesn't cover.
struct Message<'a> {
    id: &'a str,
    session: &'a str,
    turn: i64,
    at: i64,
    to: &'a str,
    from: Option<&'a str>,
    relay: Option<Relay>,
    queued: bool,
    text: &'a str,
}

/// What is known of the thread's turns, and of who asked whom for what.
struct Facts<'a> {
    data: &'a ThreadData,
    /// Whose session each is.
    session_agent: HashMap<&'a str, &'a str>,
    turns: HashMap<TurnKey<'a>, Turn>,
    newest_turn: HashMap<&'a str, i64>,
    live: HashSet<&'a str>,
    asks: Vec<Ask<'a>>,
    /// Who each request of yours went to.  A message that joins work already
    /// under way is no request of its own.
    requests: Vec<&'a str>,
    /// Each agent's latest turn.
    latest: HashMap<&'a str, TurnKey<'a>>,
    /// The latest message each agent was given work with.
    asked: HashMap<&'a str, Asked<'a>>,
    /// The messages that are an agent's answer to another, by item.
    answers: HashSet<&'a str>,
    /// Agents in the order they came onto the thread.
    order: Vec<&'a str>,
}

impl<'a> Facts<'a> {
    fn of(data: &'a ThreadData) -> Self {
        let mut f = Facts {
            data,
            session_agent: data.live_sessions.iter().map(|s| (s.id.as_str(), s.agent_name.as_str())).collect(),
            turns: HashMap::new(),
            newest_turn: HashMap::new(),
            live: data.live_sessions.iter().map(|s| s.id.as_str()).collect(),
            asks: Vec::new(),
            requests: Vec::new(),
            answers: HashSet::new(),
            latest: HashMap::new(),
            asked: HashMap::new(),
            order: Vec::new(),
        };
        f.read_items();
        for m in f.messages() {
            f.read_message(&m);
        }
        f
    }

    /// Whose session each item sits in, and how turns end.
    fn read_items(&mut self) {
        for (i, it) in self.data.items.iter().enumerate() {
            let owner_of_session = match it.kind {
                ItemKind::UserMessage => it.relay_to.as_deref(),
                ItemKind::Answer => None,
                _ => it.agent.as_ref().map(|(n, _)| n.as_str()),
            };
            if let Some(name) = owner_of_session {
                self.session_agent.entry(it.session_id.as_str()).or_insert(name);
            }
            // A message still in the queue isn't in the turn it waits behind.
            if crate::thread::is_queued(it) {
                continue;
            }
            let turn = self.turns.entry(turn_key(it)).or_default();
            match it.kind {
                ItemKind::AssistantMessage => turn.last_message = Some(i),
                ItemKind::TurnEnd => turn.ended = Some((it.at_ms, it.status)),
                _ => {}
            }
            let newest = self.newest_turn.entry(it.session_id.as_str()).or_insert(it.turn);
            *newest = (*newest).max(it.turn);
        }
    }

    /// Every message on the thread, oldest first.
    fn messages(&self) -> Vec<Message<'a>> {
        let known: HashSet<&str> = self.data.sent.iter().map(|s| s.id.as_str()).collect();
        let mut out: Vec<Message<'a>> = self
            .data
            .sent
            .iter()
            .map(|s| Message { id: &s.id, session: &s.session_id, turn: s.turn, at: s.at_ms, to: &s.to, from: s.from.as_deref(), relay: s.relay, queued: s.queued, text: &s.text })
            .collect();
        for it in self.data.items.iter().filter(|it| it.kind == ItemKind::UserMessage && !known.contains(it.id.as_str())) {
            let Some(to) = it.relay_to.as_deref().or_else(|| self.session_agent.get(it.session_id.as_str()).copied()) else { continue };
            let text = match &it.body {
                crate::model::ItemBody::Text(t) => t.as_str(),
                _ => "",
            };
            let from = it.agent.as_ref().map(|(n, _)| n.as_str());
            out.push(Message { id: &it.id, session: &it.session_id, turn: it.turn, at: it.at_ms, to, from, relay: None, queued: crate::thread::is_queued(it), text });
        }
        out.sort_by_key(|m| m.at);
        out
    }

    fn read_message(&mut self, m: &Message<'a>) {
        self.session_agent.entry(m.session).or_insert(m.to);
        if !self.order.contains(&m.to) {
            self.order.push(m.to);
        }
        if m.relay == Some(Relay::Note) {
            return;
        }
        let answers = m.from.and_then(|from| self.ask_answered_by(from, m));
        let is_answer = match m.relay {
            Some(relay) => relay == Relay::Answer,
            // Stored before hosts recorded it: an agent that was asked and
            // hasn't answered yet is answering.
            None => answers.is_some(),
        };
        if is_answer {
            self.answers.insert(m.id);
        }
        let (opened, request, for_you) = match m.from {
            None => {
                if m.queued {
                    return;
                }
                let under_way = self.turns.get(&(m.session, m.turn)).and_then(|t| t.request).or_else(|| self.request_awaited_by(m.to, m.at));
                let request = under_way.unwrap_or_else(|| {
                    self.requests.push(m.to);
                    self.requests.len() - 1
                });
                (Opened::Person, Some(request), true)
            }
            Some(_) if is_answer => {
                // An answer to nothing we know of goes on with what the
                // agent was doing.
                let going_on = match answers {
                    Some(i) => (self.asks[i].request, self.asks[i].for_you),
                    None => self.work_of(m.to),
                };
                if let Some(i) = answers {
                    self.asks[i].answered = if m.queued { Answered::Queued } else { Answered::At(m.at) };
                }
                (Opened::Answer, going_on.0, going_on.1)
            }
            Some(from) => {
                let (request, for_you) = self.work_of(from);
                self.asks.push(Ask { from, to: m.to, at: m.at, session: m.session, turn: (!m.queued).then_some(m.turn), answered: Answered::No, request, for_you });
                (Opened::Ask, request, false)
            }
        };
        if m.queued {
            return;
        }
        let key = (m.session, m.turn);
        let turn = self.turns.entry(key).or_default();
        if turn.opened == Opened::Unknown {
            turn.opened = opened;
        }
        turn.by_person |= opened == Opened::Person;
        turn.for_you |= for_you;
        turn.request = turn.request.or(request);
        turn.started_at.get_or_insert(m.at);
        let newest = self.newest_turn.entry(m.session).or_insert(m.turn);
        *newest = (*newest).max(m.turn);
        self.latest.insert(m.to, key);
        if opened != Opened::Answer {
            self.asked.insert(m.to, Asked { by: m.from, text: m.text, item: m.id });
        }
    }

    /// The request `agent` is working on, and whether for you.
    fn work_of(&self, agent: &str) -> (Option<usize>, bool) {
        self.latest.get(agent).map_or((None, false), |key| {
            let turn = &self.turns[key];
            (turn.request, turn.for_you)
        })
    }

    /// Which open request of the recipient's a message from `from` would
    /// answer: the latest whose turn had ended, since that is when an answer
    /// goes back, else the oldest.
    fn ask_answered_by(&self, from: &str, m: &Message<'_>) -> Option<usize> {
        let open = || self.asks.iter().enumerate().filter(|(_, a)| a.from == m.to && a.to == from && a.answered == Answered::No && !self.broke_off(a));
        let ended = open().rfind(|(_, a)| self.ask_turn(a).and_then(|t| t.ended).is_some_and(|(at, _)| at <= m.at));
        ended.or_else(|| open().next()).map(|(i, _)| i)
    }

    fn ask_turn(&self, a: &Ask<'a>) -> Option<&Turn> {
        self.turns.get(&(a.session, a.turn?))
    }

    /// The turn `a` started failed or was cancelled: no answer goes back.
    fn broke_off(&self, a: &Ask<'a>) -> bool {
        self.ask_turn(a).and_then(|t| t.ended).is_some_and(|(_, how)| matches!(how, Some(ItemStatus::Failed | ItemStatus::Cancelled)))
    }

    /// What `agent` was still waiting for another agent's part of at `at`: a
    /// message you send it then joins that work.
    fn request_awaited_by(&self, agent: &str, at: i64) -> Option<usize> {
        self.asks
            .iter()
            .filter(|a| a.from == agent && !matches!(a.answered, Answered::At(_)))
            .filter(|a| match self.ask_turn(a).and_then(|t| t.ended) {
                Some((ended, _)) => ended > at,
                None => self.live.contains(a.session),
            })
            .filter_map(|a| a.request)
            .next_back()
    }

    /// The answer to `a` can still come.
    fn is_open(&self, a: &Ask<'a>) -> bool {
        if !self.live.contains(a.session) || self.broke_off(a) {
            return false;
        }
        let Some(turn) = a.turn else { return true };
        match self.ask_turn(a).and_then(|t| t.ended) {
            Some((at, _)) => self.data.now_ms - at < ANSWER_GRACE_MS,
            // Its end may have left the window: the agent has to be at it
            // still, or to have just been asked.
            None => self.newest_turn.get(a.session).is_none_or(|n| *n <= turn) && (self.is_at_work(a.to) || self.data.now_ms - a.at < ANSWER_GRACE_MS),
        }
    }

    fn is_at_work(&self, agent: &str) -> bool {
        self.data.agents.iter().any(|(n, _, st)| n == agent && matches!(st, StatusState::Working | StatusState::Blocked))
    }

    /// When a turn ended: its end, else the start of the session's next one.
    fn end_of(&self, key: TurnKey<'_>) -> i64 {
        let next = || self.turns.iter().filter(|(k, _)| k.0 == key.0 && k.1 > key.1).filter_map(|(_, t)| t.started_at).min();
        self.turns[&key].ended.map(|(at, _)| at).or_else(next).unwrap_or(i64::MAX)
    }

    /// The asks a turn's agent had out when it ended, for the same request:
    /// the latest to each agent, unless it had been answered.
    fn left_open(&self, key: TurnKey<'a>) -> impl Iterator<Item = &Ask<'a>> {
        let agent = self.session_agent.get(key.0).copied().unwrap_or_default();
        let (end, request) = (self.end_of(key), self.turns[&key].request);
        let mut latest: HashMap<&str, &Ask<'a>> = HashMap::new();
        for a in self.asks.iter().filter(|a| a.from == agent && a.request == request && a.at <= end) {
            latest.insert(a.to, a);
        }
        latest.into_values().filter(move |a| !matches!(a.answered, Answered::At(at) if at < end))
    }

    /// The agent had more to come when it ended this turn: an answer it was
    /// waiting for came later, or still can.
    fn went_on(&self, key: TurnKey<'a>) -> bool {
        self.left_open(key).any(|a| a.answered != Answered::No || self.is_open(a))
    }

    /// The agent waits for another agent's answer now.
    fn is_waiting(&self, key: TurnKey<'a>) -> bool {
        self.left_open(key).any(|a| a.answered == Answered::Queued || (a.answered == Answered::No && self.is_open(a)))
    }

    /// A turn is over when its end is here, when its session went on to
    /// another turn, or when its session is: one that died mid-turn never
    /// wrote an end.
    fn is_over(&self, key: TurnKey<'_>) -> bool {
        self.turns[&key].ended.is_some() || self.newest_turn.get(key.0).is_some_and(|n| *n > key.1) || !self.live.contains(key.0)
    }

    /// What the last message of a turn is.
    fn closing(&self, key: TurnKey<'a>) -> Part {
        let turn = &self.turns[&key];
        if !self.is_over(key) {
            Part::Update
        } else if !turn.answers_you(key.1) {
            Part::Report
        } else if turn.opened == Opened::Answer && !turn.by_person && self.went_on(key) {
            Part::Update
        } else {
            Part::Reply
        }
    }

    fn part(&self, i: usize, it: &'a ThreadItem) -> Part {
        match it.kind {
            ItemKind::Permission | ItemKind::Question | ItemKind::Answer | ItemKind::Error => Part::Request,
            ItemKind::UserMessage if it.agent.is_none() => Part::Yours,
            ItemKind::UserMessage => Part::AgentMessage,
            ItemKind::ToolCall => Part::ToolCall,
            ItemKind::Thought => Part::Thought,
            ItemKind::TurnEnd => Part::TurnEnd,
            ItemKind::AssistantMessage if self.turns[&turn_key(it)].last_message == Some(i) => self.closing(turn_key(it)),
            ItemKind::AssistantMessage => Part::Update,
        }
    }

    fn shows(&self, i: usize, it: &'a ThreadItem) -> bool {
        let key = turn_key(it);
        let level = || self.session_agent.get(it.session_id.as_str()).map_or(Visibility::Status, |a| visibility(self.data, a));
        // What a session wrote again before its first prompt came of nothing.
        let shows_replies = || level() == Visibility::Steps || (level() == Visibility::Replies && !self.is_history(key));
        match self.part(i, it) {
            Part::Yours | Part::Request | Part::Reply => true,
            Part::Report => shows_replies(),
            Part::Update if self.turns[&key].last_message == Some(i) && self.is_over(key) => shows_replies(),
            // The change line belongs under the turn's last message.
            Part::TurnEnd => self.closing(key) == Part::Reply || shows_replies(),
            Part::Update | Part::ToolCall | Part::Thought => level() == Visibility::Steps,
            Part::AgentMessage => {
                let from = it.agent.as_ref().map_or(Visibility::Status, |(name, _)| visibility(self.data, name));
                // An answer is what the turn before it came to, once more.
                let is_repeat = from >= Visibility::Replies && self.answers.contains(it.id.as_str());
                !is_repeat && (from == Visibility::Steps || level() == Visibility::Steps)
            }
        }
    }

    /// A turn nobody started: what a resumed session wrote of its history.
    fn is_history(&self, key: TurnKey<'_>) -> bool {
        key.1 == BEFORE_ANY_PROMPT && self.turns[&key].opened == Opened::Unknown
    }

    /// `agent` is blocked on you, rather than paused by you.
    fn waits_for_you(&self, agent: &str) -> bool {
        let of_agent = |session: &str| self.session_agent.get(session).is_some_and(|a| *a == agent);
        let asks = |it: &ThreadItem| matches!(it.kind, ItemKind::Permission | ItemKind::Question) && it.status == Some(ItemStatus::Pending);
        self.data.items.iter().any(|it| asks(it) && of_agent(&it.session_id))
            || self.data.session_statuses.iter().any(|s| s.state == StatusState::Blocked && of_agent(&s.session_id))
    }

    fn doing(&self, agent: &str, state: StatusState) -> Doing {
        match state {
            StatusState::Blocked if self.waits_for_you(agent) => return Doing::NeedsYou,
            StatusState::Blocked => return Doing::Paused,
            StatusState::Error => return Doing::Stopped,
            StatusState::Working => return Doing::Working,
            StatusState::Done | StatusState::Idle => {}
        }
        let Some(key) = self.latest.get(agent) else { return Doing::Idle };
        let turn = &self.turns[key];
        if self.is_waiting(*key) {
            return Doing::Waiting;
        }
        match turn.ended {
            Some((_, Some(ItemStatus::Failed))) => Doing::Stopped,
            Some((_, Some(ItemStatus::Cancelled))) => Doing::Idle,
            _ if turn.answers_you(key.1) => Doing::Idle,
            _ => Doing::Done,
        }
    }
}

/// Per item of `data.items`, what it is (see [`Part`]).  The same whether
/// or not the thread is decluttered, and however much of each agent shows.
pub fn parts(data: &ThreadData) -> Vec<Part> {
    let facts = Facts::of(data);
    data.items.iter().enumerate().map(|(i, it)| facts.part(i, it)).collect()
}

/// Per item of `data.items`, whether a decluttered thread draws it.
/// Every item shows while declutter is off.
pub fn shown(data: &ThreadData) -> Vec<bool> {
    if !data.declutter {
        return vec![true; data.items.len()];
    }
    let facts = Facts::of(data);
    data.items.iter().enumerate().map(|(i, it)| facts.shows(i, it)).collect()
}

/// How an agent is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    /// It waits for your permission or your answer.
    NeedsYou,
    /// Its turn failed.
    Stopped,
    /// You paused it.
    Paused,
    Working,
    /// It waits for other agents' answers, to go on.
    Waiting,
    /// It gave another agent what that asked for.
    Done,
    Idle,
}

impl Doing {
    pub fn is_busy(self) -> bool {
        matches!(self, Doing::NeedsYou | Doing::Paused | Doing::Working | Doing::Waiting)
    }
}

/// An agent on the strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub color: Option<AgentColor>,
    pub doing: Doing,
    pub visibility: Visibility,
}

/// The agents a decluttered thread has to show for its work.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Crew {
    /// Whoever you talk to, is busy, or has a part in a request that is
    /// still open: the one the work goes through first, then in the order
    /// they came onto the thread.
    pub members: Vec<Member>,
    /// Who worked on the latest request that took several agents, once it is
    /// answered.
    pub done: Vec<Member>,
}

impl Crew {
    pub fn is_empty(&self) -> bool {
        self.members.is_empty() && self.done.is_empty()
    }
}

/// The agents to show (see [`Crew`]).  The rest of the thread's agents had
/// no part in anything recent.
pub fn crew(data: &ThreadData) -> Crew {
    let f = Facts::of(data);
    let all: Vec<Member> = data
        .agents
        .iter()
        .map(|(name, color, state)| Member { name: name.clone(), color: *color, doing: f.doing(name, *state), visibility: visibility(data, name) })
        .collect();
    let mut worked_on: HashMap<&str, HashSet<usize>> = HashMap::new();
    for (key, turn) in &f.turns {
        if let (Some(agent), Some(request)) = (f.session_agent.get(key.0), turn.request) {
            worked_on.entry(agent).or_default().insert(request);
        }
    }
    for a in &f.asks {
        // Still in the recipient's queue: it has a part in it all the same.
        if let Some(request) = a.request {
            worked_on.entry(a.to).or_default().insert(request);
        }
    }
    let has_part = |agent: &str, request: usize| worked_on.get(agent).is_some_and(|r| r.contains(&request));
    let open: HashSet<usize> = all.iter().filter(|m| m.doing.is_busy()).filter_map(|m| f.work_of(&m.name).0).collect();
    // The latest request that took more than the agent you gave it to, and
    // whether that agent has moved on to another since.
    let team = (0..f.requests.len()).rev().find(|r| all.iter().any(|m| m.name != f.requests[*r] && has_part(&m.name, *r)));
    let since = team.unwrap_or(f.requests.len().saturating_sub(1));
    let talked_to: HashSet<&str> = f.requests.iter().skip(since).copied().collect();
    let lead = team.map(|r| f.requests[r]);
    let team_is_latest = team.is_some_and(|r| f.requests.iter().rposition(|to| Some(*to) == lead) == Some(r));
    let target = crate::thread::reply_target(data).map(|s| s.agent_name.as_str());

    let mut crew = Crew::default();
    for m in all {
        let name = m.name.as_str();
        let on_team = team.is_some_and(|r| has_part(name, r));
        let stands_alone = m.doing.is_busy()
            || talked_to.contains(name)
            || target == Some(name)
            || open.iter().any(|r| has_part(name, *r))
            || (on_team && team_is_latest && m.doing == Doing::Stopped);
        if stands_alone {
            crew.members.push(m);
        } else if on_team && team_is_latest {
            crew.done.push(m);
        }
    }
    let place = |m: &Member| (Some(m.name.as_str()) != lead, f.order.iter().position(|n| *n == m.name).unwrap_or(usize::MAX));
    crew.members.sort_by_key(place);
    crew.done.sort_by_key(place);
    crew
}

/// What an agent did, as one line of its latest work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// A message of its own.
    Said,
    /// A run of tool calls.
    Did,
    /// A message it sent another agent.
    Sent,
    /// A message another agent sent it.
    Got,
    /// A message you sent it.
    Yours,
    /// A permission or a question it put to you.
    Asked,
    /// An error.
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub kind: StepKind,
    /// The items it stands for: several only for [`StepKind::Did`].
    pub items: Vec<usize>,
}

/// What `agent` did on the request it last worked on, oldest first, as far
/// back as the thread's newest items go.
pub fn steps(data: &ThreadData, agent: &str) -> Vec<Step> {
    let f = Facts::of(data);
    let Some(latest) = f.latest.get(agent).copied().or_else(|| data.items.iter().rev().find(|it| f.session_agent.get(it.session_id.as_str()) == Some(&agent)).map(turn_key)) else {
        return Vec::new();
    };
    let request = f.turns.get(&latest).and_then(|t| t.request);
    let mut out: Vec<Step> = Vec::new();
    for (i, it) in data.items.iter().enumerate() {
        let key = turn_key(it);
        let same_work = if request.is_some() { f.turns.get(&key).is_some_and(|t| t.request == request) } else { key == latest };
        let own_session = f.session_agent.get(it.session_id.as_str()) == Some(&agent);
        let by_it = it.agent.as_ref().is_some_and(|(n, _)| n == agent);
        if !same_work || crate::thread::is_queued(it) || !(own_session || by_it) {
            continue;
        }
        // Its answer to another agent is the last thing it said, again.
        if by_it && f.answers.contains(it.id.as_str()) {
            continue;
        }
        let kind = match it.kind {
            ItemKind::AssistantMessage => StepKind::Said,
            ItemKind::ToolCall => StepKind::Did,
            ItemKind::UserMessage if by_it => StepKind::Sent,
            ItemKind::UserMessage if it.agent.is_some() => StepKind::Got,
            ItemKind::UserMessage => StepKind::Yours,
            ItemKind::Permission | ItemKind::Question => StepKind::Asked,
            ItemKind::Error => StepKind::Failed,
            ItemKind::Answer | ItemKind::Thought | ItemKind::TurnEnd => continue,
        };
        match out.last_mut() {
            Some(last) if kind == StepKind::Did && last.kind == StepKind::Did => last.items.push(i),
            _ => out.push(Step { kind, items: vec![i] }),
        }
    }
    out
}

/// What a waiting agent said when it last ended a turn, if the thread
/// doesn't show it: that is its status until the answers are in.
pub fn note<'a>(data: &'a ThreadData, parts: &[Part], agent: &str) -> Option<&'a ThreadItem> {
    if visibility(data, agent) >= Visibility::Replies {
        return None;
    }
    let said = |it: &ThreadItem| it.kind == ItemKind::AssistantMessage && it.agent.as_ref().is_some_and(|(n, _)| n == agent);
    let i = data.items.iter().rposition(said)?;
    (parts.get(i) == Some(&Part::Update)).then(|| &data.items[i])
}

/// What an agent was given to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asked<'a> {
    /// The agent that asked; `None` for a person.
    pub by: Option<&'a str>,
    /// How the message starts.
    pub text: &'a str,
    /// The message's item.
    pub item: &'a str,
}

/// What `agent` was last asked to do.  An answer it got is not that.
pub fn asked<'a>(data: &'a ThreadData, agent: &str) -> Option<Asked<'a>> {
    Facts::of(data).asked.get(agent).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ItemBody;
    use crate::thread::fixtures::Story;

    /// The agents' messages the thread shows, in order.
    fn says(story: &Story) -> Vec<String> {
        let shown = shown(&story.data);
        story.data.items.iter().zip(shown).filter(|(it, s)| *s && it.kind == ItemKind::AssistantMessage).map(|(it, _)| text(it)).collect()
    }

    fn text(it: &ThreadItem) -> String {
        match &it.body {
            ItemBody::Text(t) => t.clone(),
            _ => String::new(),
        }
    }

    const HANDED_OUT: &str = "nova has the reader, vega the exporter.";

    /// nova is done and atlas passes that on; vega still works.
    fn half_done() -> Story {
        Story::team().tool("nova", "Read reader.rs").say("nova", "Looking.").say("nova", "Reader fixed.").end("nova").answer("nova", "atlas", "Reader fixed.").say("atlas", "One of two is in.").end("atlas")
    }

    #[test]
    fn the_agent_you_asked_speaks_and_the_ones_it_asked_do_not() {
        let story = Story::team().tool("nova", "Read reader.rs").say("nova", "Looking.");
        assert_eq!(says(&story), [HANDED_OUT]);
        // nova's turn ends: its last message goes to atlas, not to you.
        let story = story.say("nova", "Reader fixed.").end("nova");
        assert_eq!(says(&story), [HANDED_OUT]);
        let parts = parts(&story.data);
        let part_of = |t: &str| parts[story.data.items.iter().position(|it| text(it) == t).unwrap()];
        assert_eq!(part_of("Fix the importer"), Part::Yours);
        assert_eq!(part_of("Fix the reader"), Part::AgentMessage);
        assert_eq!(part_of("Looking."), Part::Update);
        assert_eq!(part_of("Reader fixed."), Part::Report);
    }

    #[test]
    fn what_the_lead_says_while_answers_are_to_come_is_a_note_and_the_last_word_is_the_answer() {
        let story = half_done();
        assert_eq!(says(&story), [HANDED_OUT], "vega still works");
        let story = story.say("vega", "Exporter is fine.").end("vega");
        assert_eq!(says(&story), [HANDED_OUT], "vega's answer is on its way");
        let story = story.answer("vega", "atlas", "Exporter is fine.").say("atlas", "Both are fixed.");
        assert_eq!(says(&story), [HANDED_OUT], "atlas is still writing");
        assert_eq!(says(&story.end("atlas")), [HANDED_OUT, "Both are fixed."], "and the note stays out");
    }

    #[test]
    fn a_note_is_held_while_the_last_answer_is_on_its_way_and_no_longer() {
        // vega ends just before atlas does; its answer hasn't arrived.
        let story = Story::team().say("nova", "a").end("nova").answer("nova", "atlas", "a").say("vega", "b").end("vega").say("atlas", "One of two.").end("atlas");
        assert_eq!(says(&story), [HANDED_OUT]);
        // It had nothing to say, or the relay failed: after a while the note is the answer.
        assert_eq!(says(&story.clone().later(ANSWER_GRACE_MS)), [HANDED_OUT, "One of two."]);
        // Arrived, and waiting for atlas's next turn.
        let mut story = story;
        story.data.items.pop();
        *story.data.agents.iter_mut().find(|a| a.0 == "atlas").map(|a| &mut a.2).unwrap() = StatusState::Working;
        story.starts_queued = false;
        let story = story.answer("vega", "atlas", "b").end("atlas").later(ANSWER_GRACE_MS);
        assert_eq!(says(&story), [HANDED_OUT]);
    }

    #[test]
    fn an_answer_that_will_never_come_lets_the_note_out() {
        for ended in [ItemStatus::Failed, ItemStatus::Cancelled] {
            assert_eq!(says(&half_done().end_as("vega", ended)), [HANDED_OUT, "One of two is in."], "{ended:?}");
        }
        // Its session is gone, without a word.
        let mut story = half_done();
        story.data.live_sessions.retain(|s| s.agent_name != "vega");
        assert_eq!(says(&story), [HANDED_OUT, "One of two is in."]);
        // It isn't at work, and how its turn ended left the window long ago.
        let mut story = half_done().later(ANSWER_GRACE_MS);
        story.data.agents.iter_mut().for_each(|a| a.2 = StatusState::Idle);
        assert_eq!(says(&story), [HANDED_OUT, "One of two is in."]);
    }

    #[test]
    fn asking_an_agent_again_waits_for_its_second_answer() {
        let story = Story::new(&["atlas", "nova"])
            .you("atlas", "Fix it").ask("atlas", "nova", "Fix the reader").say("atlas", "nova is on it.").end("atlas")
            .say("nova", "Fixed.").end("nova").answer("nova", "atlas", "Fixed.")
            .ask("atlas", "nova", "Add a test").say("atlas", "Asked for a test.").end("atlas");
        assert_eq!(says(&story), ["nova is on it."]);
        let story = story.say("nova", "Tested.").end("nova").answer("nova", "atlas", "Tested.").say("atlas", "Fixed and tested.").end("atlas");
        assert_eq!(says(&story), ["nova is on it.", "Fixed and tested."]);
    }

    #[test]
    fn an_agent_you_write_to_answers_you_whatever_else_it_works_on() {
        // Its own turn.
        let story = half_done().you("nova", "Was it always broken?").say("nova", "Since 0.14.").end("nova");
        assert_eq!(says(&story), [HANDED_OUT, "Since 0.14."]);
        // Into the turn atlas started: its last message is for both of you.
        let story = Story::team().you("vega", "Skip the docs").say("vega", "Skipped the docs, exporter is fine.").end("vega");
        assert_eq!(says(&story), [HANDED_OUT, "Skipped the docs, exporter is fine."]);
        // Into a turn an answer started: you wait for a word, so no note.
        let story = Story::team().say("nova", "a").end("nova").answer("nova", "atlas", "a").you("atlas", "How far?").say("atlas", "Half way.").end("atlas");
        assert_eq!(says(&story), [HANDED_OUT, "Half way."]);
    }

    #[test]
    fn work_an_agent_hands_on_stays_between_the_agents() {
        let story = Story::new(&["atlas", "nova", "lyra"])
            .you("atlas", "Fix it").ask("atlas", "nova", "Fix the reader").say("atlas", "nova is on it.").end("atlas")
            .ask("nova", "lyra", "Write a test").say("nova", "lyra writes the test.").end("nova").answer("nova", "atlas", "lyra writes the test.")
            .say("atlas", "Waiting for the test.").end("atlas")
            .say("lyra", "Written.").end("lyra").answer("lyra", "nova", "Written.").say("nova", "Green.").end("nova");
        // nova's second turn answers to nobody: hosts don't pass answers to answers on.
        assert_eq!(says(&story), ["nova is on it.", "Waiting for the test."]);
    }

    #[test]
    fn an_answer_to_you_does_not_wait_for_help_the_agent_gives_someone_else() {
        let story = Story::new(&["atlas", "nova", "vega", "lyra"])
            .you("atlas", "Fix it").ask("atlas", "nova", "Fix the reader").say("atlas", "nova is on it.").end("atlas")
            // You ask vega something else, which asks atlas, which asks lyra.
            .you("vega", "Write the docs").ask("vega", "atlas", "Which format?").ask("atlas", "lyra", "Look it up").say("atlas", "lyra looks it up.").end("atlas")
            .say("nova", "Fixed.").end("nova").answer("nova", "atlas", "Fixed.").say("atlas", "The importer is fixed.").end("atlas");
        assert_eq!(says(&story), ["nova is on it.", "The importer is fixed."], "lyra's answer is for vega's work");
    }

    #[test]
    fn notes_between_agents_start_nothing_and_show_nothing() {
        let story = Story::team().note("nova", "atlas", "The reader is 0.14's").note("nova", "vega", "Mind the header");
        assert_eq!(says(&story), [HANDED_OUT]);
        assert!(!story.data.items.iter().zip(shown(&story.data)).any(|(it, s)| s && it.agent.is_some() && it.kind == ItemKind::UserMessage));
    }

    /// Every item the thread shows, by its text or its kind.
    fn all_shown(story: &Story) -> Vec<String> {
        let name = |it: &ThreadItem| match it.kind {
            ItemKind::UserMessage | ItemKind::AssistantMessage => text(it),
            kind => format!("{kind:?}"),
        };
        story.data.items.iter().zip(shown(&story.data)).filter(|(it, s)| *s && it.kind != ItemKind::TurnEnd).map(|(it, _)| name(it)).collect()
    }

    #[test]
    fn the_results_of_an_agent_are_the_last_messages_of_its_finished_turns() {
        let running = Story::team().tool("nova", "Read reader.rs").say("nova", "Looking.");
        let with = |mut story: Story, agent: &str, v| {
            story.data.visibility = vec![(agent.into(), v)];
            story
        };
        assert_eq!(says(&with(running.clone(), "nova", Visibility::Replies)), [HANDED_OUT], "it isn't done yet");
        let done = running.say("nova", "Reader fixed.").end("nova");
        let story = with(done, "Nova", Visibility::Replies);
        assert_eq!(all_shown(&story), ["Fix the importer", HANDED_OUT, "Reader fixed."], "neither what it said on the way nor its calls");
        // Its answer to atlas is that same message.
        let story = story.answer("nova", "atlas", "Reader fixed.");
        assert_eq!(says(&story), [HANDED_OUT, "Reader fixed."]);
        // Of the lead: the notes it ends its turns with.
        assert_eq!(says(&with(half_done(), "atlas", Visibility::Replies)), [HANDED_OUT, "One of two is in."]);
    }

    #[test]
    fn everything_of_an_agent_is_what_it_was_told_did_and_said_and_nothing_twice() {
        let mut story = half_done().tool("vega", "Read exporter.rs");
        story.data.visibility = vec![("nova".into(), Visibility::Steps)];
        assert_eq!(all_shown(&story), ["Fix the importer", "Fix the reader", HANDED_OUT, "ToolCall", "Looking.", "Reader fixed."], "vega's call stays out");
        // Of the lead: what it sent, and the answers it got.
        story.data.visibility = vec![("atlas".into(), Visibility::Steps)];
        assert_eq!(all_shown(&story), ["Fix the importer", "Fix the reader", "Check the exporter", HANDED_OUT, "Reader fixed.", "One of two is in."]);
        // An answer whose sender's replies show is there already.
        story.data.visibility.push(("nova".into(), Visibility::Replies));
        assert_eq!(all_shown(&story).iter().filter(|t| *t == "Reader fixed.").count(), 1);
    }

    #[test]
    fn each_level_shows_what_the_one_before_it_does() {
        let story = half_done().tool("vega", "Read exporter.rs").say("vega", "Hm.").wants("vega", "run cargo install");
        for agent in ["atlas", "nova", "vega"] {
            let at = |v| {
                let mut story = story.clone();
                story.data.visibility = vec![(agent.into(), v)];
                shown(&story.data)
            };
            let levels = [Visibility::Status, Visibility::Replies, Visibility::Steps].map(at);
            assert_eq!(levels[0], shown(&story.data));
            for (i, it) in story.data.items.iter().enumerate() {
                assert!(levels[0][i] <= levels[1][i] && levels[1][i] <= levels[2][i], "{agent}: {:?} {}", it.kind, text(it));
            }
        }
    }

    #[test]
    fn what_waits_for_you_or_went_wrong_shows_whoever_it_is_from() {
        let story = Story::team().wants("vega", "run cargo install");
        let shown_kinds: Vec<ItemKind> = story.data.items.iter().zip(shown(&story.data)).filter(|(_, s)| *s).map(|(it, _)| it.kind).collect();
        assert_eq!(shown_kinds, [ItemKind::UserMessage, ItemKind::AssistantMessage, ItemKind::TurnEnd, ItemKind::Permission]);
    }

    #[test]
    fn threads_from_before_hosts_marked_answers_read_the_same() {
        let play = |marks: bool| {
            let mut story = Story::new(&["atlas", "nova", "vega"]);
            story.marks_relays = marks;
            story
                .you("atlas", "Fix it").ask("atlas", "nova", "Reader").ask("atlas", "vega", "Exporter").say("atlas", "Handed out.").end("atlas")
                .say("nova", "a").end("nova").answer("nova", "atlas", "a").say("atlas", "One of two.").end("atlas")
                .say("vega", "b").end("vega").answer("vega", "atlas", "b").ask("atlas", "nova", "Test it").say("atlas", "Testing.").end("atlas")
                .say("nova", "c").end("nova").answer("nova", "atlas", "c").say("atlas", "All done.").end("atlas")
        };
        assert_eq!(says(&play(true)), ["Handed out.", "All done."]);
        assert_eq!(says(&play(false)), says(&play(true)));
    }

    #[test]
    fn a_long_turn_is_judged_by_who_started_it_even_when_that_left_the_window() {
        let mut story = half_done();
        // Only the newest items are read; who sent what is known for the whole thread.
        story.data.items.drain(..story.data.items.len() - 3);
        assert_eq!(says(&story), Vec::<String>::new(), "atlas's note is a note still");
        // Without that, a message nobody can place shows.
        story.data.sent.clear();
        story.data.items.retain(|it| it.kind != ItemKind::UserMessage);
        assert_eq!(says(&story), ["One of two is in."]);
    }

    #[test]
    fn what_a_resumed_session_says_again_is_no_answer() {
        let mut story = half_done();
        let mut again = story.data.items.iter().find(|it| text(it) == "Reader fixed.").unwrap().clone();
        again.id = "again".into();
        again.session_id = "S-nova-2".into();
        again.turn = 0;
        story.data.items.push(again);
        assert_eq!(says(&story), [HANDED_OUT]);
        // Nor a result; with everything it does, that is one of the things.
        story.data.visibility = vec![("nova".into(), Visibility::Replies)];
        assert_eq!(says(&story).iter().filter(|t| *t == "Reader fixed.").count(), 1);
        story.data.visibility = vec![("nova".into(), Visibility::Steps)];
        assert_eq!(says(&story).iter().filter(|t| *t == "Reader fixed.").count(), 2);
    }

    #[test]
    fn with_declutter_off_everything_shows() {
        let mut story = half_done();
        story.data.declutter = false;
        assert!(shown(&story.data).into_iter().all(|s| s));
    }

    fn crew_of(story: &Story) -> (Vec<(String, Doing)>, Vec<String>) {
        let c = crew(&story.data);
        (c.members.into_iter().map(|m| (m.name, m.doing)).collect(), c.done.into_iter().map(|m| m.name).collect())
    }
    fn on(members: &[(&str, Doing)]) -> Vec<(String, Doing)> {
        members.iter().map(|(n, d)| (n.to_string(), *d)).collect()
    }

    #[test]
    fn everyone_with_a_part_in_your_request_is_on_the_strip_until_it_is_answered() {
        let story = Story::team();
        assert_eq!(crew_of(&story), (on(&[("atlas", Doing::Waiting), ("nova", Doing::Working), ("vega", Doing::Working)]), vec![]));
        let story = half_done();
        assert_eq!(crew_of(&story).0, on(&[("atlas", Doing::Waiting), ("nova", Doing::Done), ("vega", Doing::Working)]));
        let story = story.say("vega", "b").end("vega").answer("vega", "atlas", "b");
        assert_eq!(crew_of(&story).0, on(&[("atlas", Doing::Working), ("nova", Doing::Done), ("vega", Doing::Done)]));
        // Answered: the ones that are done are a group, the way back to their work.
        let story = story.say("atlas", "Both fixed.").end("atlas");
        assert_eq!(crew_of(&story), (on(&[("atlas", Doing::Idle)]), vec!["nova".into(), "vega".into()]));
        // The next request is atlas's alone: theirs is over.
        let story = story.you("atlas", "Thanks. Tag it?");
        assert_eq!(crew_of(&story), (on(&[("atlas", Doing::Working)]), vec![]));
    }

    #[test]
    fn a_message_to_the_lead_while_it_waits_joins_the_work() {
        let story = half_done().you("atlas", "Also the docs").say("atlas", "Will do.").end("atlas");
        assert_eq!(crew_of(&story).0, on(&[("atlas", Doing::Waiting), ("nova", Doing::Done), ("vega", Doing::Working)]));
    }

    #[test]
    fn an_agent_you_write_to_yourself_has_its_own_place_on_the_strip() {
        let story = Story::team().say("nova", "a").end("nova").answer("nova", "atlas", "a").say("vega", "b").end("vega").say("atlas", "x").end("atlas").answer("vega", "atlas", "b").say("atlas", "Done.").end("atlas");
        let story = story.you("nova", "Was it always broken?").say("nova", "Since 0.14.").end("nova");
        assert_eq!(crew_of(&story), (on(&[("atlas", Doing::Idle), ("nova", Doing::Idle)]), vec!["vega".into()]));
    }

    #[test]
    fn an_agent_that_failed_stays_in_sight_and_one_you_paused_does_not_ask_for_you() {
        let story = half_done().end_as("vega", ItemStatus::Failed);
        assert_eq!(crew_of(&story).0, on(&[("atlas", Doing::Idle), ("vega", Doing::Stopped)]));
        let mut story = Story::team().wants("vega", "run cargo install");
        assert_eq!(crew_of(&story).0[2].1, Doing::NeedsYou);
        // The same state without anything to answer: it is paused.
        story.data.items.pop();
        assert_eq!(crew_of(&story).0[2].1, Doing::Paused);
    }

    #[test]
    fn an_agents_steps_are_its_part_of_its_latest_request() {
        let story = half_done().tool("vega", "Read exporter.rs").tool("vega", "Read rows.rs").note("nova", "vega", "Mind the header").say("vega", "It shares the reader.");
        let kinds = |who: &str| steps(&story.data, who).into_iter().map(|s| (s.kind, s.items.len())).collect::<Vec<_>>();
        assert_eq!(kinds("vega"), [(StepKind::Got, 1), (StepKind::Did, 2), (StepKind::Got, 1), (StepKind::Said, 1)]);
        assert_eq!(
            kinds("atlas"),
            [(StepKind::Yours, 1), (StepKind::Sent, 1), (StepKind::Sent, 1), (StepKind::Said, 1), (StepKind::Got, 1), (StepKind::Said, 1)],
            "over both its turns on the request"
        );
        let asked = asked(&story.data, "vega").unwrap();
        assert_eq!((asked.by, asked.text), (Some("atlas"), "Check the exporter"));
        assert!(steps(&story.data, "nobody").is_empty() && super::asked(&story.data, "nobody").is_none());
    }

    /// Random threads, played step by step.  A stream prints a row once, so
    /// what shows must never be taken back; what is said to you must show
    /// once the work is over; and nothing said to another agent may.
    #[test]
    fn random_threads_never_take_back_what_they_showed_and_always_end_with_an_answer() {
        const AGENTS: [&str; 4] = ["atlas", "nova", "vega", "lyra"];
        for seed in 1..=120_u64 {
            let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut roll = |n: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % n as u64) as usize
            };
            let mut story = Story::new(&AGENTS);
            story.marks_relays = seed % 4 != 0;
            // In every third thread, the results of one agent show; they are
            // never taken back either.
            if seed % 3 == 0 {
                story.data.visibility = vec![(AGENTS[(seed % 4) as usize].into(), Visibility::Replies)];
            }
            // Answers on their way: from, to.
            let mut returning: Vec<(&str, &str)> = Vec::new();
            let mut showed: Vec<String> = Vec::new();
            let mut n = 0;
            for step in 0..120 {
                n += 1;
                let line = format!("message {n}");
                let working: Vec<&str> = AGENTS.into_iter().filter(|a| story.data.agents.iter().any(|(n, _, st)| n == a && *st == StatusState::Working)).collect();
                let winding_down = step > 60;
                if let Some((from, to)) = returning.first().copied().filter(|_| roll(2) == 0) {
                    returning.remove(0);
                    story = story.answer(from, to, &line);
                } else if working.is_empty() {
                    if !winding_down && returning.is_empty() {
                        story = story.you(AGENTS[roll(2)], &line);
                    }
                } else {
                    let who = working[roll(working.len())];
                    let other = AGENTS[roll(4)];
                    // An agent waits for one answer from another at a time.
                    let has_asked = |from: &str, to: &str| {
                        let asks = story.data.sent.iter().filter(|m| m.from.as_deref() == Some(from) && m.to == to).count();
                        let answers = story.data.sent.iter().filter(|m| m.from.as_deref() == Some(to) && m.to == from).count();
                        asks > answers
                    };
                    match roll(if winding_down { 3 } else { 6 }) {
                        0 | 1 => {
                            // Whoever asked for this turn gets its last message.
                            let turn = story.data.items.iter().rev().find(|it| it.session_id == format!("S-{who}") && !crate::thread::is_queued(it)).unwrap().turn;
                            let starter = story.data.sent.iter().find(|m| m.to == who && m.turn == turn && !m.queued).cloned().unwrap();
                            story = story.say(who, &line).end(who);
                            let from = AGENTS.into_iter().find(|a| starter.from.as_deref() == Some(a));
                            let was_ask = from.is_some_and(|f| story.data.sent.iter().filter(|m| m.from.as_deref() == Some(f) && m.to == who && m.at_ms <= starter.at_ms).count() > story.data.sent.iter().filter(|m| m.from.as_deref() == Some(who) && m.to == f && m.at_ms <= starter.at_ms).count());
                            if let Some(from) = from.filter(|_| was_ask) {
                                returning.push((who, from));
                            }
                        }
                        2 => story = story.tool(who, "Read a.rs"),
                        3 => story = story.say(who, &line),
                        // Work goes one way, so two agents never ask each other at once.
                        _ if AGENTS.iter().position(|a| *a == who) < AGENTS.iter().position(|a| *a == other) && !has_asked(who, other) => story = story.ask(who, other, &line),
                        _ => {}
                    }
                }
                let now = says(&story);
                assert!(showed.iter().all(|s| now.contains(s)), "seed {seed}, step {step}: {showed:?} then {now:?}");
                showed = now;
            }
            // Everything has come in: whoever you wrote to last word is there.
            let story = story.later(60_000);
            let idle = story.data.agents.iter().all(|a| a.2 != StatusState::Working) && returning.is_empty();
            if !idle {
                continue;
            }
            let shown_now = says(&story);
            for who in &AGENTS[..2] {
                let f = Facts::of(&story.data);
                let yours = f.turns.iter().filter(|(k, t)| f.session_agent[k.0] == *who && t.by_person).map(|(k, _)| k.1).max();
                let Some(turn) = yours else { continue };
                let last = story.data.items.iter().rev().find(|it| it.kind == ItemKind::AssistantMessage && it.session_id == format!("S-{who}") && it.turn == turn).map(text).unwrap();
                assert!(shown_now.contains(&last), "seed {seed}: you asked {who}, and {last:?} never showed: {shown_now:?}");
            }
            // The agents nobody but agents wrote to never speak, unless you
            // asked for their results.
            for (it, s) in story.data.items.iter().zip(shown(&story.data)).filter(|(it, _)| it.kind == ItemKind::AssistantMessage) {
                let who = it.agent.as_ref().map(|(n, _)| n.as_str()).unwrap();
                assert!(!s || AGENTS[..2].contains(&who) || visibility(&story.data, who) == Visibility::Replies, "seed {seed}: {who} spoke");
            }
        }
    }
}
