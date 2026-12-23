# RFD 0008: Declutter: read the agent you talk to, see the others as statuses

State: discussion
Authors: Dylan, fable  ·  Started: 2026-12-02

## Problem

A thread with several agents shows the owner every agent's every message. Most of
it is agents talking to each other:

- An owner who runs a team tends to work through one agent, which delegates.
- Most assistant messages then sit in turns another agent started, not the owner.
- A turn holds several assistant messages, so the final reply of a turn the owner
  started is a small part of the prose on screen.
- Tool calls are not the problem: a run already folds into one line.

The owner reads the orchestrator's account of the work and has to scroll past the
work itself to find it.

## Sketch

**Declutter**, as on an aircraft HUD: one switch that removes what you don't need
right now, and never removes a warning. Nothing is deleted or rerouted. It is a
view over the same items, and off shows everything, as today.

Decluttered, a thread is a conversation between you and the agent you talk to. The
others are chips on the rule above the message box:

```
 ▎ atlas                                             14:02
 ▎nova has the reader, vega the exporter.

─ · atlas  ◐ nova  ! vega needs you ─ nova: Read reader.rs ─
› ↑↓ and Enter answer · a message goes to atlas
────────────────────────────────────────────────────────────
  → atlas · ⏵⏵ autopilot on        Tab agents · ^O show all
```

**Who speaks.** Only the last message of a finished turn can. It shows when that
turn answers you, and what started the turn decides that:

| The turn was started by | Its last message is | Shows |
|---|---|---|
| you | a reply | yes |
| another agent's request | a report, for that agent | no |
| the answer to something it asked for on your request, and it was the last one | a reply | yes |
| such an answer, while others are still to come | a note | no: it is the agent's status meanwhile |

Your messages, permissions, questions, their answers and errors always show.
Messages between agents, tool calls and thoughts never do.

An answer is *still to come* while the agent asked has the request waiting, works
on it, or finished it seconds ago. An agent that failed, was cancelled or is gone
owes none, so the note is released: a thread never ends without an answer. Who
started a turn is read from all of the thread's messages, not only the items in
the window, because a long turn's start is often older than the newest items.

**The host says what a message is.** An answer passed between agents used to look
like a request. A relayed message's item now carries `reply`. For older items it is
inferred: an agent that was asked, and has not answered yet, is answering.

**The agents are told.** What an agent reads around a message says what you see of
its answer. Decluttered, the asker learns that you have *not* seen the answer it
got, and that telling you is its job once the last one is in; the agent asked, that
its answer goes to the asker. Without this the lead ends its turn with "see
above", and there is nothing above.

**The strip.** `◐` works, `·` waits, is paused or idle, `✓` is done, `!` needs you,
`×` stopped. Agents stay until your request is answered, then the finished ones fold
into `✓ 2 done`. At most five chips show, fewer in a narrow pane, and one that needs
you or stopped is the last to fold. After the chips, the rest of the rule says what
the one agent at work is doing or, with several at work, what the agent waiting for
them last said. It comes last so that no chip moves when it changes. The strip is one
row, always: opened up, more agents than fit come a page at a time, with how many are off
each end (`‹ 4`, `! 3 ›` when one of them needs you). The chip you are on is one block in
the terminal's own colours, inverted, whatever the agent's colour or state.

**The keys.** Tab goes from the message box to the agents and back. The agent you
are on opens a peek above the strip: what it was asked, by whom, its latest four
steps. The peek has one height, so moving along the strip doesn't resize the pane.

| On the strip | |
|---|---|
| ← →, 1–9 | another agent |
| typing | a message to it |
| Enter | open its transcript, in a pane of its own: all it did and said, a line for each message it got; when it asks you something, answer that |
| Space | how much of it shows in the thread: its status, also its replies, also its steps |
| ↑ | open its transcript, also while it asks |
| ↓, Esc | back to the message box |

Enter opens, as in every other list of Axel's, so writing needs no key: you are on nova,
and you type. A message already begun goes on to whom it was for.

Ctrl+O works anywhere: everything, or decluttered.

**How much of an agent shows.** Space on the strip, or in the thread controls
(Ctrl+D, `d`), turns one agent up on one thread, a level at a time:

| Level | The thread shows | Chip |
|---|---|---|
| status (the default) | what waits on you, what went wrong, what answers you | `nova` |
| replies | also the last message of each of its finished turns: its reports, or the lead's notes | `nova+` |
| steps | also what it is asked, all it says and its tool calls, as they happen | `nova++` |

The line of keys shows all three, `Space status +replies ++steps`, with the one the agent
is at lit. It is a dial to turn while you read, not a setting to get right beforehand: it holds
for this thread, is never saved with the agent, and changes nothing the agents are
told. A level only adds to the one before it, and nothing shows twice: a report that is
in the thread doesn't come back as the message that carries it. A run of tool calls
stands under its agent's badge, because the other agents' work around it is hidden.
Ctrl+O has no levels: everything, or decluttered.

**The settings.** One:

- **When threads are decluttered by themselves**: with two or more agents (the
  default), always, or never (`w` in the controls). Ctrl+O overrides it for one
  thread, and `r` goes back to the default.

**Sending.** An untagged message goes to whoever last spoke *to you*, not to whichever
agent said something last. The footer names who gets the message; Shift+Tab and Ctrl+L
act on that agent. A message declines a question only when it goes to the agent asking.

**Where it lives.**

- The rule is pure, in `axel_tui::declutter`: `parts` says what each item is, `shown`
  whether it is drawn, `crew` who is on the strip, `steps` what an agent did.
  `ThreadData.items` stays whole, so `dispatch` and catch-up see everything.
- The strip and its peek are `axel_tui::strip`, drawn by both the composer pane and
  the full view.
- The composer and the stream are separate processes that share only the store, so
  the settings are local rows the stream reads on its tick, never envelopes: it is
  how one person looks at a thread. The tables are v17's: `thread_views` holds the
  switch, and the default under the id `*`; `thread_agent_declutter` holds the agents
  that show more than their status, as `results` or `work`. (Not `everything`: the first
  version wrote that on a mere mention.)
- The stream prints a row once. A switch or another level clears and prints again, and
  so does a note that is released above rows already printed. A run of tool calls
  stays in the live tail until its agent does something else.

**Considered, as a clickable prototype of the same thread in every state:**

| | Why not |
|---|---|
| Activity lines in the text (the first version) | A line per agent and stretch is still a log to scroll past, and only the newest is live. |
| A roster: a row per agent above the message box | Clear, but it takes a row of a small pane for each agent, all day. |
| A tree of who asked whom under each of your messages | Best for looking back, worst for now: the live state scrolls away. |
| Levels per agent (`everything`, `outcomes`, `replies`), saved with the agent | They asked you to predict how much of an agent you'd want. With the rule above the lead speaks and workers don't, without a setting; what is left is turning one up while you read. |
| Space as a toggle for an agent's messages | Nothing or every message: the step between, what it came to, is the one you want most. And messages without the calls between them leave gaps when you follow an agent live. |
| Levels for Ctrl+O | The most common switch would take two presses, and everyone's results mostly say again what the lead tells you. |

Not in scope: an agent marking one of its own messages for the owner, hiding
anything from other agents (catch-up is unchanged), changing what a turn envelope
(kind 40) shares, and the web panes (they draw the same `load_thread`, and follow
once the terminal view is right).

## Open questions

- **Should the reply stream while its turn runs?** Today it appears whole at the
  end. Showing the newest message live would need the stream to take a row back.
- **Do agents take the hint?** The lead is told to report once the last answer is in.
  Whether its last message then stands on its own, across models, only use will tell.
- **The bell.** An agent whose finished turn shows nothing still rings `done` in
  the stream pane. It should ring only for what shows, and for `blocked`.
- **A summarized turn's start is unknown.** A session with no local items (it ran
  on another owner's machine) is drawn from turn summaries, which don't say who
  started the turn, so all of its turns show.

## Risks

- **A hidden message mattered.** A worker reports a failure in prose, not as an
  error item, and the lead doesn't pass it on. The lead being told that you have not
  seen it, the peek, and Ctrl+O are the guard.
- **A note is held too long or released too early.** Too long, and you wait for
  nothing; too early, and a half-answer reads as the answer. Failures, cancelled turns
  and dead sessions release it, and an answer that just ended has a few seconds to arrive.
- **Two views of one thread disagree.** The switch is per thread, not per pane, so
  the composer and the stream can't.
- **The view becomes a role.** The rule never asks who is a lead: it follows who
  asked whom. If Axel ever hides an agent for what it is, it has started routing by
  role (RFD 0005).

## Checks

- Table tests of the rule: who started the turn × answers in, on their way, failed,
  gone × items with and without the host's mark.
- Random threads played step by step: a message that showed is never taken back,
  your request always ends with an answer, and an agent you never wrote to never speaks.
- Random threads with random levels: after every step the running pane holds exactly
  what a new one prints.
- Off → on → off prints a byte-identical stream; a released note is printed in its
  place, once.
- Every state of the strip at 60 columns, in English and Chinese, never wider than
  the pane.
- The items table is unchanged by any number of switches.

## What we learned

- 2026-12-02: Conversation items are local rows, not envelopes, so declutter is a
  view and needs no signed record. The name and the composer toggle are the owner's.
- 2026-12-02: First version built. The default moved from `replies` to `outcomes`
  (see the Sketch), and a running turn shows no prose: the first sketch had the
  newest message as a tentative reply, which the append-only stream can't withdraw.
- 2026-12-02: The owner, on the first version: held-back work must stay visible as
  activity, and be selectable and expandable. A count (`9 messages · 212 tool calls`)
  is not enough, and Ctrl+O is too coarse a way in.
- 2026-12-02: Built: activity lines per agent, their links and pane, the composer's
  strip, and Space to open a stretch in place.
- 2026-12-02: The owner: levels belong with the agent's profile but are highly
  situational; a direct mention should expand an agent, and a thread should keep
  its own state of who is decluttered. Built as three layers: the agent's own
  level, the thread's, and behaviors that set the thread's (the mention).
- 2026-12-02: Tried on a copy of the live database (`AXEL_DB`), with `sessions.
  socket_path` cleared so the copy can't reach a running agent.
- 2026-12-02: The composer's activity strip (Tab) was built and dropped the same
  day: five rows are too few for a settings surface. The owner asked for a popup
  like Ctrl+D; it became a step of Ctrl+D itself (`d`), which also gave resetting a
  thread's levels a home.
- 2026-12-02: The owner: "nothing held back" and a bare message count say too
  little; name the kinds. The taxonomy above came of it, and the counts, the
  activity lines and the menu now use its words. The level names predated it
  and were renamed after it (below).
- 2026-12-02: A change in the menu used to close the pane, reload every session's
  spend and reopen it: a second or more on a large database. Changes are now
  carried out while the pane stays up, and only the step's own data is read again.
- 2026-12-02: Levels renamed after the taxonomy, the owner agreeing: `all` is
  `everything`, `replies` is `outcomes` (replies and reports), and `addressed` is
  `replies` (replies to the owner only). Nothing had shipped under the old names.
- 2026-12-22: In use, the first version was not effective. Replayed on busy threads:
  most of what still showed was reports between agents and the lead's messages while
  it waited, because "the last message of a turn" doesn't say whom it is for. An
  answer passed back also showed twice, as a message and as the reply it was. And the
  window of newest items was nearly all tool calls, so few of the owner's own messages
  were left in it; a decluttered thread now reads its messages apart from them.
- 2026-12-22: The owner: "a certain combo of settings should reduce us down to the one
  agent that only shows responses, and the others are just statuses". That is the
  view, not a combination: the Sketch was rewritten around it, and the levels, the
  mention that raised one, the activity lines and `axel agent edit --declutter` went.
  The entries above describe them as they were.
- 2026-12-22: Prototyped four ways (above); the owner chose the strip, with five
  chips, agents kept until the answer, and the lead's notes as its status. Then two
  settings and one row of keys in place of the levels.
- 2026-12-22: A paused agent is stored as blocked, like one with a question. The
  strip tells them apart by whether there is anything to answer.
- 2026-12-22: A resumed session can write its history again before its first prompt.
  Those messages answer nobody now, and don't show. With declutter off the thread
  still prints them twice; that is a bug of its own.
- 2026-12-22: The owner, on trying it: showing an agent was only on or off; "what if
  there were different levels to visibility?" Space now steps through three. Showing
  tool calls in a decluttered thread broke two things the stream relied on: that a row
  is whole when it first shows, and that the row above a run says whose it is.
- 2026-12-22: The owner, using it: the strip had "formatting errors", mostly around the
  selected chip. Inverting each part of a chip gave each a background of its own: a
  coral glyph, a white gap, a gray name. It is one block now. Drawn in every state side
  by side, more showed: opened up it was two or three rules on top of each other, and
  what an agent said didn't line up with what it did.
- 2026-12-22: The owner, on an agent at `++`: "why would ++ mean only its status?" The
  key hint named what the next press does, next to a mark that says what is so now. It
  shows the three levels and which one is on instead. No mark for status: nearly every
  agent is at it.
- 2026-12-22: The owner, on ↑: "all its work" isn't a great label, and the pane "seems to
  show other agents' output too". It did: every message sent to the agent was there in
  full, under its sender's badge, and each answer it passed back came twice. A
  transcript is one agent's words; what it was sent is a line.
- 2026-12-22: The owner: "think critically about workflow and vernacular". Three things
  were called "all" (the thread, a level, the pane), "results" is what tools return, and
  Enter opens or answers everywhere but here, where it wrote. It wrote because typing on
  an agent went to someone else. Now typing goes to the agent you are on, Enter opens it,
  the levels are status, replies and steps in the strip, the controls and the docs, and
  only Ctrl+O says "all".
- 2026-12-22: The owner: does Tab, which completes an `@name`, collide with declutter? It
  did once a name was typed in full: Tab went to the agents, and the next space changed a
  level. On an `@name` Tab is now always about the name. Writing to one agent while
  another waits for an answer was broken too, before declutter: the message interrupted
  the agent it went to, as if that one had asked. It now declines only what its own
  recipient asks.
