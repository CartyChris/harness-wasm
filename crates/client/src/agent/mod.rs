//! Turn driver (DESIGN.md §1, §6, §8 bar 3).
//!
//! The loop itself is `harness_core::agent_loop::next_action`, a pure
//! function of the append-only log (codex-style tool loop). This driver only
//! performs the side effects it asks for: stream a model step, apply the
//! approval policy (codex mode + opencode per-tool rules), run a browser-side
//! tool, and append the resulting event. Pause / Resume (goose), Cancel,
//! Retry, Undo (aider), rewind and summaries are all new events, never edits.

mod step;

use crate::kit;
use crate::state::{append_event, open_chat, show_toast, show_undo, with_events, with_session, AppCtx, LiveTurn, Phase};
use crate::storage;
use harness_core::agent_loop::{next_action, LoopConfig, NextAction};
use harness_core::bundle;
use harness_core::context::{assemble_with, plan_compaction, Options};
use harness_core::events::{open_turn, regenerable_turn, retryable_turn, turn_live_edits, visible, DecisionBy, Event, EventKind, Outcome};
use harness_core::permissions::{decide as policy, ApprovalMode, Permission};
use harness_core::tools::{self, ToolCall, ToolOutcome, MAX_OUTPUT_CHARS};
use harness_core::workspace::{can_undo, FileEdit, Workspace};
use harness_core::Session;
use leptos::prelude::*;
use std::sync::Arc;

const DENIED_OUTPUT: &str = "Denied: this tool call was not allowed. Do not retry it; continue without it or ask the user.";
const PLAN_OUTPUT: &str = "Denied: plan mode. Nothing may be changed or run yet; finish the plan and reply with it.";
/// What "Approve and build" sends.
pub const GO_BUILD: &str = "The plan looks good. Build it now, step by step.";

/// Send a user message and start a turn.
pub fn send(ctx: &AppCtx, text: String) {
    let text = text.trim().to_string();
    let images = ctx.pictures.get_untracked();
    if text.is_empty() && images.is_empty() {
        return;
    }
    let session_id = ctx.current_id.get_untracked();
    if ctx.busy_untracked() {
        // The running turn reads it before its next step.
        if !text.is_empty() {
            ctx.queue.update(|q| q.push((session_id, text)));
        }
        return;
    }
    ctx.pictures.set(Vec::new());
    if let Some(seq) = ctx.editing.get_untracked() {
        ctx.editing.set(None);
        append_event(ctx, &session_id, EventKind::Rewind { to_seq: seq });
    }
    send_in(ctx, session_id, text, images);
}

/// Add a user message to one chat, open or not, and answer it.
fn send_in(ctx: &AppCtx, session_id: String, text: String, images: Vec<Arc<str>>) {
    // A paused turn the user moved on from is closed, not silently resumed.
    if let Some(open) = with_events(ctx, &session_id, open_turn) {
        append_event(ctx, &session_id, EventKind::TurnEnd { turn: open.turn, outcome: Outcome::Cancelled });
    }
    let first = with_events(ctx, &session_id, |e| !visible(e).iter().any(|e| matches!(e.kind, EventKind::UserMessage { .. })));
    with_session(ctx, &session_id, |session| {
        let automatic = session.title.is_empty()
            || session.title == storage::NEW_CHAT_TITLE
            || (first && session.events.iter().any(|e| matches!(&e.kind, EventKind::UserMessage { text, .. } if storage::title_from(text) == session.title)));
        if automatic {
            session.title = storage::title_from(if text.is_empty() { "Picture" } else { &text });
        }
    });
    append_event(ctx, &session_id, EventKind::UserMessage { id: storage::uid("m"), text, images });
    start_turn(ctx, &session_id, None);
}

/// Answer the last message when it never got a turn (the page was closed or
/// the user pressed Stop while older messages were being summed up).
pub fn answer_last(ctx: &AppCtx) {
    if !ctx.busy_untracked() {
        start_turn(ctx, &ctx.current_id.get_untracked(), None);
    }
}

fn start_turn(ctx: &AppCtx, session_id: &str, retry_of: Option<String>) {
    ctx.pinned.set(true);
    let (ctx, session_id) = (*ctx, session_id.to_string());
    if ctx.prefs.with_untracked(|p| p.auto_compact) && context_is_tight(&ctx, &session_id) {
        wasm_bindgen_futures::spawn_local(async move {
            let go = step::compact(&ctx, &session_id, "").await;
            if go != step::Compacted::Stopped {
                begin(&ctx, &session_id, retry_of);
            }
        });
    } else {
        begin(&ctx, &session_id, retry_of);
    }
}

fn begin(ctx: &AppCtx, session_id: &str, retry_of: Option<String>) {
    let turn = storage::uid("t");
    append_event(
        ctx,
        session_id,
        EventKind::TurnStart {
            turn: turn.clone(),
            model: ctx.model.get_untracked(),
            mode: ctx.mode.get_untracked(),
            retry_of,
            plan: ctx.plan_mode.get_untracked(),
        },
    );
    spawn_drive(*ctx, session_id.to_string(), turn);
}

/// Older turns are about to be dropped from the request and there is enough
/// of them to sum up.
fn context_is_tight(ctx: &AppCtx, session_id: &str) -> bool {
    let budget = ctx.prefs.with_untracked(|p| p.budget);
    with_events(ctx, session_id, |events| {
        let ws = Workspace::derive(events);
        let plan = with_options(ctx, false, |o| assemble_with(events, &ws, budget, o));
        (plan.dropped_groups > 0 || plan.est_tokens * 10 > budget * 9) && plan_compaction(events, &ws, budget, 2).is_some()
    })
}

pub(crate) fn with_options<T>(ctx: &AppCtx, plan: bool, f: impl FnOnce(Options) -> T) -> T {
    let tools = ctx.tools_enabled.get_untracked();
    ctx.prefs.with_untracked(|p| f(Options { instructions: &p.instructions, plan, tools }))
}

/// Sum up the older part of the open chat now.
pub fn compact_now(ctx: &AppCtx, focus: String) {
    if ctx.busy_untracked() {
        show_toast(ctx, "Wait for this turn to finish first");
        return;
    }
    let session_id = ctx.current_id.get_untracked();
    let budget = ctx.prefs.with_untracked(|p| p.budget);
    if !with_events(ctx, &session_id, |e| plan_compaction(e, &Workspace::derive(e), budget, 1).is_some()) {
        show_toast(ctx, "Nothing to sum up yet");
        return;
    }
    let ctx = *ctx;
    wasm_bindgen_futures::spawn_local(async move {
        match step::compact(&ctx, &session_id, &focus).await {
            step::Compacted::Yes => show_toast(&ctx, "Older messages summed up"),
            step::Compacted::Failed(why) => show_toast(&ctx, &format!("Could not sum up: {why}")),
            step::Compacted::Stopped => {}
        }
    });
}

/// Cancel: abort the stream (keeps the partial) or drop a pending approval;
/// the turn closes as Cancelled and the composer returns.
pub fn cancel(ctx: &AppCtx) {
    let Some(live) = ctx.live.get_untracked() else { return };
    // Messages that were waiting go back to the box instead of being lost.
    let waiting: Vec<String> = ctx.queue.with_untracked(|q| q.iter().filter(|(s, _)| *s == live.session_id).map(|(_, t)| t.clone()).collect());
    if !waiting.is_empty() {
        ctx.queue.update(|q| q.retain(|(s, _)| *s != live.session_id));
        let back = |d: &str| [waiting.join("\n\n").as_str(), d.trim()].join("\n\n").trim().to_string();
        if ctx.current_id.with_untracked(|c| *c == live.session_id) {
            ctx.draft.update(|d| *d = back(d));
        } else {
            ctx.drafts.update(|all| {
                let text = back(all.get(&live.session_id).map(String::as_str).unwrap_or(""));
                all.insert(live.session_id.clone(), text);
            });
            ctx.drafts.with_untracked(storage::save_drafts);
        }
    }
    match &live.abort {
        Some(abort) => abort.abort(),
        None => {
            append_event(ctx, &live.session_id, EventKind::TurnEnd { turn: live.turn.clone(), outcome: Outcome::Cancelled });
            finish(ctx);
        }
    }
}

/// Pause (goose): stop the stream but keep the turn open and resumable.
pub fn pause(ctx: &AppCtx) {
    let Some(live) = ctx.live.get_untracked() else { return };
    match &live.abort {
        Some(abort) => {
            ctx.live.update(|l| {
                if let Some(l) = l {
                    l.pause_requested = true;
                }
            });
            abort.abort();
        }
        None => {
            append_event(ctx, &live.session_id, EventKind::TurnPause { turn: live.turn.clone(), reason: "you paused".into() });
            finish(ctx);
        }
    }
}

/// Resume a paused turn in the current session exactly where it stopped.
pub fn resume(ctx: &AppCtx) {
    if ctx.busy_untracked() {
        return;
    }
    let session_id = ctx.current_id.get_untracked();
    let Some(open) = with_events(ctx, &session_id, open_turn) else { return };
    if !open.paused {
        return;
    }
    append_event(ctx, &session_id, EventKind::TurnResume { turn: open.turn.clone() });
    ctx.pinned.set(true);
    spawn_drive(*ctx, session_id, open.turn);
}

/// Retry the last turn if it failed / was interrupted / cancelled. Appends a
/// new turn that supersedes it; the user event is not duplicated.
pub fn retry(ctx: &AppCtx) {
    if ctx.busy_untracked() {
        return;
    }
    let session_id = ctx.current_id.get_untracked();
    if let Some(old) = with_events(ctx, &session_id, retryable_turn) {
        start_turn(ctx, &session_id, Some(old));
    }
}

/// Claude-style Regenerate of the latest finished turn: its file edits are
/// undone first (newest first, as `edit/undo` events) so the new attempt
/// starts from the same workspace, then a fresh turn is started with
/// `retry_of`: no new user event, the old attempt drops out of history.
pub fn regenerate(ctx: &AppCtx) {
    if ctx.busy_untracked() {
        return;
    }
    let session_id = ctx.current_id.get_untracked();
    let Some(old) = with_events(ctx, &session_id, regenerable_turn) else { return };
    undo_edits(ctx, &session_id, &old);
    start_turn(ctx, &session_id, Some(old));
}

fn undo_edits(ctx: &AppCtx, session_id: &str, turn: &str) -> usize {
    let mut n = 0;
    for seq in with_events(ctx, session_id, |e| turn_live_edits(e, turn)) {
        if with_events(ctx, session_id, |e| can_undo(e, seq)) {
            append_event(ctx, session_id, EventKind::EditUndo { edit_seq: seq });
            n += 1;
        }
    }
    n
}

/// Take back every file change one turn made.
pub fn undo_turn(ctx: &AppCtx, turn: &str) {
    if ctx.busy_untracked() {
        return;
    }
    let n = undo_edits(ctx, &ctx.current_id.get_untracked(), turn);
    show_toast(ctx, &format!("{n} change{} undone", if n == 1 { "" } else { "s" }));
}

/// The user's answer on an approval card.
pub fn answer_approval(ctx: &AppCtx, call_id: &str, allow: bool, always: bool) {
    let Some(live) = ctx.live.get_untracked() else { return };
    let Phase::Approval(call) = &live.phase else { return };
    if call.id != call_id {
        return;
    }
    if always && allow {
        // opencode "always": persist a per-tool rule.
        ctx.rules.update(|r| r.set(&call.name, Some(Permission::Allow)));
        storage::save_rules(&ctx.rules.get_untracked(), ctx);
    }
    let by = if always { DecisionBy::UserAlways } else { DecisionBy::User };
    append_event(ctx, &live.session_id, EventKind::ToolDecision { turn: live.turn.clone(), call_id: call.id.clone(), allow, by });
    spawn_drive(*ctx, live.session_id.clone(), live.turn.clone());
}

/// Yes to this call and to everything else this turn wants to do.
pub fn allow_turn(ctx: &AppCtx, call_id: &str) {
    if let Some(live) = ctx.live.get_untracked() {
        ctx.turn_allow.set(Some(live.turn));
        answer_approval(ctx, call_id, true, false);
    }
}

/// The user's answer to an `ask_user` question.
pub fn answer_question(ctx: &AppCtx, call_id: &str, answer: &str) {
    let Some(live) = ctx.live.get_untracked() else { return };
    let Phase::Question(call) = &live.phase else { return };
    let answer = answer.trim();
    if call.id != call_id || answer.is_empty() {
        return;
    }
    record(ctx, &live.session_id, &live.turn, call, ToolOutcome { ok: true, output: format!("The user answered: {answer}"), edit: None });
    spawn_drive(*ctx, live.session_id.clone(), live.turn.clone());
}

/// Aider-style undo of one edit (appends `edit/undo`).
pub fn undo(ctx: &AppCtx, edit_seq: u64) {
    if ctx.busy_untracked() {
        return;
    }
    undo_in(ctx, &ctx.current_id.get_untracked(), edit_seq);
}

/// The same for a chat that may no longer be the open one: an Undo button on
/// a passing note must not touch the chat the user moved on to.
pub fn undo_in(ctx: &AppCtx, session_id: &str, edit_seq: u64) {
    let working = ctx.live.with_untracked(|l| l.as_ref().is_some_and(|l| l.session_id == session_id));
    if !working && with_events(ctx, session_id, |e| can_undo(e, edit_seq)) {
        append_event(ctx, session_id, EventKind::EditUndo { edit_seq });
    }
}

/// Put an earlier message back in the box. Sending it sets aside everything
/// that came after, files included; nothing changes until then.
pub fn edit_message(ctx: &AppCtx, seq: u64) {
    if ctx.busy_untracked() {
        return;
    }
    let session_id = ctx.current_id.get_untracked();
    let found = with_events(ctx, &session_id, |e| {
        e.iter().find(|e| e.seq == seq).and_then(|e| match &e.kind {
            EventKind::UserMessage { text, images, .. } => Some((text.clone(), images.clone())),
            _ => None,
        })
    });
    if let Some((text, images)) = found {
        crate::state::keep_draft(ctx);
        ctx.draft.set(text);
        ctx.pictures.set(images);
        ctx.editing.set(Some(seq));
        crate::js::focus_composer();
    }
}

/// Copy the open chat, up to but not including `before_seq` when given, into
/// a new chat and open it. The original stays as it is.
pub fn branch(ctx: &AppCtx, before_seq: Option<u64>) {
    let Some(mut copy) = crate::state::with_current(ctx, Session::clone) else { return };
    if let Some(seq) = before_seq {
        copy.events.retain(|e| e.seq < seq);
    }
    if copy.events.is_empty() {
        return;
    }
    // A turn that was open at the cut can never finish in the copy.
    let now = storage::now_ms();
    if let Some(open) = open_turn(&copy.events).filter(|o| !o.paused) {
        copy.append(EventKind::TurnEnd { turn: open.turn, outcome: Outcome::Cancelled }, now);
    }
    let base = copy.title.trim_end_matches(" (branch)").to_string();
    copy.id = storage::uid("s");
    copy.title = format!("{base} (branch)");
    copy.updated_at = now;
    copy.pinned = false;
    let id = copy.id.clone();
    ctx.sessions.update(|all| all.insert(0, copy));
    storage::save_sessions(ctx);
    open_chat(ctx, &id);
    show_toast(ctx, "Branched into a new chat");
}

/// The part of the log a rewind set aside, as a chat of its own.
pub fn open_set_aside(ctx: &AppCtx, rewind_seq: u64) {
    branch(ctx, Some(rewind_seq));
}

/// Write, replace or (`None`) remove a workspace file by hand.
pub fn user_edit(ctx: &AppCtx, path: &str, after: Option<Arc<str>>) -> Option<u64> {
    let session_id = ctx.current_id.get_untracked();
    let before = with_events(ctx, &session_id, |e| Workspace::derive(e).files.remove(path));
    if before == after {
        return None;
    }
    Some(append_event(ctx, &session_id, EventKind::WorkspaceEdit { edit: FileEdit { path: path.to_string(), before, after } }))
}

/// Delete a chat, with a way back for a few seconds.
pub fn delete_chat(ctx: &AppCtx, session_id: &str) {
    if ctx.live.with_untracked(|l| l.as_ref().is_some_and(|l| l.session_id == session_id)) {
        cancel(ctx);
    }
    let Some((at, mut gone)) = crate::state::drop_chat(ctx, session_id) else { return };
    storage::save_sessions(ctx);
    let ctx = *ctx;
    if gone.events.is_empty() {
        return;
    }
    // It was still working: brought back, it reads as stopped.
    if let Some(open) = open_turn(&gone.events).filter(|o| !o.paused) {
        gone.append(EventKind::TurnEnd { turn: open.turn, outcome: Outcome::Cancelled }, storage::now_ms());
    }
    show_undo(&ctx.clone(), "Chat deleted", move || {
        let back = gone.clone();
        let id = back.id.clone();
        ctx.sessions.update(|all| {
            if !all.iter().any(|s| s.id == back.id) {
                all.insert(at.min(all.len()), back);
            }
        });
        storage::save_sessions(&ctx);
        open_chat(&ctx, &id);
        ctx.toast.set(None);
    });
}

thread_local! {
    /// Counts the drivers started. Only the newest may write to the log: one
    /// that was left waiting on a sandbox when the user paused and resumed
    /// finds the number moved on.
    static DRIVER: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn spawn_drive(ctx: AppCtx, session_id: String, turn: String) {
    wasm_bindgen_futures::spawn_local(async move {
        drive(&ctx, &session_id, &turn).await;
        crate::js::schedule_scroll_to_bottom(&ctx);
    });
}

pub(crate) fn set_live(ctx: &AppCtx, session_id: &str, turn: &str, step: u32, phase: Phase, abort: Option<web_sys::AbortController>) {
    if phase == Phase::Streaming || phase == Phase::Compacting {
        ctx.stream.clear();
    }
    if ctx.prefs.with_untracked(|p| p.keep_awake) {
        kit::keep_awake(true);
    }
    ctx.live.set(Some(LiveTurn { session_id: session_id.to_string(), turn: turn.to_string(), step, phase, abort, pause_requested: false }));
}

/// The turn is over or waits for the user outside of `live`.
pub(crate) fn finish(ctx: &AppCtx) {
    ctx.live.set(None);
    ctx.stream.clear();
    kit::keep_awake(false);
    storage::save_sessions(ctx);
}

fn tell(ctx: &AppCtx, text: &str) {
    kit::notify(text, ctx.prefs.with_untracked(|p| p.notify));
}

fn record(ctx: &AppCtx, session_id: &str, turn: &str, call: &ToolCall, out: ToolOutcome) {
    append_event(
        ctx,
        session_id,
        EventKind::ToolResult { turn: turn.to_string(), call_id: call.id.clone(), name: call.name.clone(), ok: out.ok, output: out.output, edit: out.edit },
    );
}

fn plan_turn(events: &[Event], turn: &str) -> bool {
    events.iter().any(|e| matches!(&e.kind, EventKind::TurnStart { turn: t, plan: true, .. } if t == turn))
}

/// US dollars this turn has cost so far, as far as the model said.
fn turn_cost(ctx: &AppCtx, session_id: &str, turn: &str) -> f64 {
    with_events(ctx, session_id, |e| {
        e.iter()
            .filter_map(|e| match &e.kind {
                EventKind::Usage { turn: t, usage, .. } if t == turn => Some(usage.cost),
                _ => None,
            })
            .sum()
    })
}

async fn drive(ctx: &AppCtx, session_id: &str, turn: &str) {
    let me = DRIVER.get().wrapping_add(1);
    DRIVER.set(me);
    let cfg = LoopConfig { max_steps: ctx.prefs.with_untracked(|p| p.max_steps).max(1) };
    let plan = with_events(ctx, session_id, |e| plan_turn(e, turn));
    let step_now = || ctx.live.with_untracked(|l| l.as_ref().map(|l| l.step).unwrap_or(1));
    // Hard guard against a runaway loop even if the log were malformed.
    for _ in 0..cfg.max_steps as usize * 24 + 64 {
        match with_events(ctx, session_id, |e| Next(next_action(e, turn, &cfg))).0 {
            NextAction::CallModel { step, continuing } => {
                let (spent, limit) = (turn_cost(ctx, session_id, turn), ctx.prefs.with_untracked(|p| p.turn_usd));
                if let Some(limit) = limit.filter(|l| spent >= *l) {
                    let reason = format!("Stopped: this reply reached your ${limit} limit (${spent:.2} so far).");
                    append_event(ctx, session_id, EventKind::TurnEnd { turn: turn.to_string(), outcome: Outcome::Interrupted { reason } });
                    finish(ctx);
                    tell(ctx, "Reached your spending limit");
                    return;
                }
                if !continuing {
                    take_queue(ctx, session_id, |text| {
                        append_event(ctx, session_id, EventKind::Steer { turn: turn.to_string(), id: storage::uid("m"), text });
                    });
                }
                if !step::stream_step(ctx, session_id, turn, step, plan).await {
                    return;
                }
            }
            NextAction::Decide(call) => {
                let spec = tools::spec(&call.name);
                let mode = if plan { ApprovalMode::ReadOnly } else { ctx.mode.get_untracked() };
                let mut decision = match spec {
                    None => Permission::Deny,
                    Some(spec) => policy(spec, mode, &ctx.rules.get_untracked()),
                };
                let mut by = DecisionBy::Policy;
                if decision == Permission::Ask && ctx.turn_allow.with_untracked(|t| t.as_deref() == Some(turn)) {
                    (decision, by) = (Permission::Allow, DecisionBy::User);
                }
                if decision == Permission::Ask {
                    set_live(ctx, session_id, turn, step_now(), Phase::Approval(call), None);
                    ctx.pinned.set(true);
                    tell(ctx, "Needs your approval");
                    return; // resumes from answer_approval()
                }
                let allow = decision == Permission::Allow;
                append_event(ctx, session_id, EventKind::ToolDecision { turn: turn.to_string(), call_id: call.id.clone(), allow, by });
            }
            NextAction::Run(call) => {
                let ws = with_events(ctx, session_id, |e| Workspace::derive(e));
                let mut out = tools::execute(&call, &ws);
                if out.ok && call.name == "ask_user" {
                    set_live(ctx, session_id, turn, step_now(), Phase::Question(call), None);
                    ctx.pinned.set(true);
                    tell(ctx, "Has a question for you");
                    return; // resumes from answer_question()
                }
                set_live(ctx, session_id, turn, step_now(), Phase::Running(call.name.clone()), None);
                if out.ok && tools::needs_app(&call.name) {
                    out = run_sandboxed(&call, &ws).await;
                    // Stopped or paused meanwhile: the result is not wanted.
                    if DRIVER.get() != me || !ctx.live.with_untracked(|l| l.as_ref().is_some_and(|l| l.turn == turn)) {
                        return;
                    }
                }
                record(ctx, session_id, turn, &call, out);
            }
            NextAction::Refuse(call) => {
                let output = if plan { PLAN_OUTPUT } else { DENIED_OUTPUT };
                record(ctx, session_id, turn, &call, ToolOutcome { ok: false, output: output.to_string(), edit: None });
            }
            NextAction::Finish(outcome) => {
                append_event(ctx, session_id, EventKind::TurnEnd { turn: turn.to_string(), outcome });
                finish(ctx);
                // Anything sent too late for a step starts the next turn.
                let mut late = Vec::new();
                take_queue(ctx, session_id, |text| late.push(text));
                if late.is_empty() {
                    tell(ctx, "Done");
                } else {
                    send_in(ctx, session_id.to_string(), late.join("\n\n"), Vec::new());
                }
                return;
            }
            NextAction::Wait => {
                finish(ctx);
                return;
            }
        }
    }
    append_event(ctx, session_id, EventKind::TurnEnd { turn: turn.to_string(), outcome: Outcome::StepLimit });
    finish(ctx);
}

/// `with_events` needs a default for a chat that is gone: then there is
/// nothing to do.
struct Next(NextAction);
impl Default for Next {
    fn default() -> Self {
        Next(NextAction::Wait)
    }
}

fn take_queue(ctx: &AppCtx, session_id: &str, mut f: impl FnMut(String)) {
    if ctx.queue.with_untracked(|q| !q.iter().any(|(s, _)| s == session_id)) {
        return;
    }
    let mut mine = Vec::new();
    ctx.queue.update(|q| {
        q.retain(|(s, t)| {
            let keep = s != session_id;
            if !keep {
                mine.push(t.clone());
            }
            keep
        })
    });
    mine.into_iter().for_each(&mut f);
}

/// Carry out `run_js` / `check_page` in the sandbox and put the findings in
/// words.
async fn run_sandboxed(call: &ToolCall, ws: &Workspace) -> ToolOutcome {
    let args = call.args();
    let arg = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("");
    let page = call.name == "check_page";
    let r = if page {
        let path = harness_core::workspace::clean_path(arg("path")).unwrap_or_default();
        kit::check_page(&bundle::page(ws.get(&path).map(|b| &**b).unwrap_or(""), &path, ws), arg("script")).await
    } else {
        kit::run_js(arg("code"), &serde_json::to_string(&ws.files).unwrap_or_else(|_| "{}".into())).await
    };
    let mut out = String::new();
    let mut section = |title: &str, body: &str| {
        if !body.trim().is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("{title}: {}", body.trim_end()));
        }
    };
    if r.errors.is_empty() {
        section(if page { "errors" } else { "result" }, if page { "none" } else if r.value.is_empty() { "(no value returned)" } else { &r.value });
    } else {
        section("errors", &r.errors.join("\n"));
    }
    section("console", &r.logs.join("\n"));
    if page {
        section("script returned", &r.value);
        section("title", &r.title);
        section("visible text", &r.text);
    }
    ToolOutcome { ok: r.ok && r.errors.is_empty(), output: tools::truncate(&out, MAX_OUTPUT_CHARS), edit: None }
}
