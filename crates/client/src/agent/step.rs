//! One model step: stream it, show it as it comes, settle it into the log.
//! Passing trouble is retried, a dropped stream is picked up where it broke,
//! and a model that keeps failing hands over to the next one in the list.

use super::{finish, set_live, tell, with_options};
use crate::kit;
use crate::net::{self, NetError, Outcome as NetOutcome};
use crate::state::{append_event, with_events, AppCtx, Phase, Stream};
use crate::storage;
use harness_core::context::{assemble_with, plan_compaction};
use harness_core::events::{Event, EventKind, Link, Outcome, Usage};
use harness_core::live::LiveDoc;
use harness_core::sse::ChunkDelta;
use harness_core::tools::{self, ToolCall, ToolCallAccumulator};
use harness_core::workspace::Workspace;
use leptos::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

/// Waits before trying again, in seconds.
const WAITS: [u32; 3] = [2, 5, 12];
/// Dropped streams picked up again within one step.
const RECONNECTS: usize = 2;
/// Replies cut off by the model's length limit that are carried on.
const CARRY_ONS: usize = 4;
const CUT: &str = "length limit";
pub(super) const LOST: &str = "connection lost";

/// Collects one step and shows it at most once per frame.
struct Sink {
    stream: Stream,
    text: String,
    doc: LiveDoc,
    /// First part not shown yet.
    from: usize,
    thinking: String,
    calls: ToolCallAccumulator,
    call_chars: usize,
    usage: Usage,
    links: Vec<Link>,
    waiting: bool,
    open: bool,
    last_checkpoint: f64,
    started: f64,
    /// Where a checkpoint belongs: chat, turn, step.
    place: (String, String, u32),
}

type Shared = Rc<RefCell<Sink>>;

fn on_chunk(sink: &Shared, chunk: ChunkDelta) {
    let mut s = sink.borrow_mut();
    if let Some(u) = chunk.usage {
        s.usage = Usage { ms: s.usage.ms, first_ms: s.usage.first_ms, ..u };
    }
    for l in chunk.links {
        if s.links.len() < 30 && !s.links.iter().any(|x| x.url == l.url) {
            s.links.push(l);
        }
    }
    let content = chunk.content.filter(|c| !c.is_empty());
    if content.is_none() && chunk.reasoning.is_none() && chunk.tool_calls.is_empty() {
        return;
    }
    let now = js_sys::Date::now();
    if s.usage.first_ms == 0.0 {
        s.usage.first_ms = now - s.started;
    }
    for frag in &chunk.tool_calls {
        s.calls.push(frag);
        s.call_chars += frag.arguments.as_ref().map(String::len).unwrap_or(0);
    }
    if let Some(r) = &chunk.reasoning {
        s.thinking.push_str(r);
    }
    if let Some(c) = &content {
        s.text.push_str(c);
        let changed = s.doc.push(c);
        s.from = s.from.min(changed);
        // Reload safety net (goose): checkpoint the partial ~once a second.
        if now - s.last_checkpoint > 1000.0 {
            s.last_checkpoint = now;
            storage::save_live_checkpoint(&s.place.0, &s.place.1, s.place.2, &s.text);
        }
    }
    if !std::mem::replace(&mut s.waiting, true) {
        let sink = sink.clone();
        kit::next_frame(move || show(&sink));
    }
}

fn show(sink: &Shared) {
    let mut s = sink.borrow_mut();
    s.waiting = false;
    if !s.open {
        return;
    }
    let from = std::mem::replace(&mut s.from, usize::MAX);
    s.stream.show(&s.doc, from);
    if s.stream.thinking.with_untracked(String::len) != s.thinking.len() {
        s.stream.thinking.set(s.thinking.clone());
    }
    let tool = s.calls.current_name().map(|n| (n, s.call_chars));
    if s.stream.tool.with_untracked(|t| *t != tool) {
        s.stream.tool.set(tool);
    }
}

/// The locked model, unless this turn already moved on from it.
fn model_for(ctx: &AppCtx, events: &[Event], turn: &str) -> String {
    let locked = ctx.model.get_untracked();
    let moves: Vec<(&String, &String)> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Fallback { turn: t, from, to, .. } if t == turn => Some((from, to)),
            _ => None,
        })
        .collect();
    match (moves.first(), moves.last()) {
        (Some((from, _)), Some((_, to))) if **from == locked => (*to).clone(),
        _ => locked,
    }
}

fn next_model(ctx: &AppCtx, events: &[Event], turn: &str, now: &str) -> Option<String> {
    let tried: Vec<&str> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Fallback { turn: t, from, .. } if t == turn => Some(from.as_str()),
            _ => None,
        })
        .chain([now])
        .collect();
    ctx.prefs.with_untracked(|p| p.fallbacks.iter().find(|m| !tried.contains(&m.as_str())).cloned())
}

fn request_body(ctx: &AppCtx, model: &str, messages: &impl serde::Serialize) -> serde_json::Value {
    let mut body = serde_json::json!({
        "model": model,
        "messages": messages,
        "stream": true,
        "usage": { "include": true },
    });
    ctx.prefs.with_untracked(|p| {
        if !p.effort.is_empty() {
            body["reasoning"] = serde_json::json!({ "effort": p.effort });
        }
        if let Some(t) = p.temperature {
            body["temperature"] = t.into();
        }
    });
    body
}

struct Step {
    result: Result<NetOutcome, NetError>,
    text: String,
    thinking: String,
    calls: Vec<ToolCall>,
    usage: Usage,
    links: Vec<Link>,
}

async fn run(ctx: &AppCtx, place: (String, String, u32), body: &serde_json::Value, abort: &web_sys::AbortController) -> Step {
    let started = js_sys::Date::now();
    let salt: String = place.1.chars().rev().take(6).collect();
    let sink: Shared = Rc::new(RefCell::new(Sink {
        stream: ctx.stream,
        text: String::new(),
        doc: LiveDoc::default(),
        from: usize::MAX,
        thinking: String::new(),
        calls: ToolCallAccumulator::default(),
        call_chars: 0,
        usage: Usage::default(),
        links: Vec::new(),
        waiting: false,
        open: true,
        last_checkpoint: 0.0,
        started,
        place,
    }));
    let settings = ctx.settings.get_untracked();
    let for_chunks = sink.clone();
    let result = net::stream_chat(&settings, body, &move |c| on_chunk(&for_chunks, c), abort).await;
    storage::clear_live_checkpoint();
    let mut s = sink.borrow_mut();
    s.open = false;
    s.usage.ms = js_sys::Date::now() - started;
    Step {
        result,
        text: std::mem::take(&mut s.text),
        thinking: std::mem::take(&mut s.thinking),
        // Calls OpenRouter already carried out are not ours to answer.
        calls: s.calls.finish(&salt).into_iter().filter(|c| !c.name.starts_with("openrouter:")).collect(),
        usage: s.usage,
        links: std::mem::take(&mut s.links),
    }
}

/// Count down before another try. False when the user stopped it.
async fn wait(ctx: &AppCtx, secs: u32, why: &str, abort: &web_sys::AbortController) -> bool {
    // By the clock, not by counting sleeps: a tab in the background gets its
    // timers a second apart, later a minute apart.
    let end = js_sys::Date::now() + f64::from(secs) * 1000.0;
    let mut shown = 0;
    loop {
        let left = ((end - js_sys::Date::now()) / 1000.0).ceil() as i32;
        if left <= 0 {
            break;
        }
        if left != shown {
            shown = left;
            ctx.stream.note.set(Some(format!("{why}. Trying again in {left} s")));
        }
        if abort.signal().aborted() {
            return false;
        }
        kit::sleep(100).await;
    }
    ctx.stream.note.set(None);
    !abort.signal().aborted()
}

/// Stream one model step and settle it into the log. Returns true when the
/// loop should continue (the step settled cleanly).
pub(super) async fn stream_step(ctx: &AppCtx, session_id: &str, turn: &str, step: u32, plan: bool) -> bool {
    let append = |kind: EventKind| append_event(ctx, session_id, kind);
    let end = |outcome: Outcome| {
        append(EventKind::TurnEnd { turn: turn.to_string(), outcome });
        finish(ctx);
        false
    };
    let mut tries = 0;
    loop {
        let budget = ctx.prefs.with_untracked(|p| p.budget);
        let (messages, model) = with_events(ctx, session_id, |e| {
            let plan = with_options(ctx, plan, |o| assemble_with(e, &Workspace::derive(e), budget, o));
            (plan.messages, model_for(ctx, e, turn))
        });
        let mut body = request_body(ctx, &model, &messages);
        if ctx.tools_enabled.get_untracked() {
            body["tools"] = tools::tools_json();
        }
        if ctx.prefs.with_untracked(|p| p.web) {
            // OpenRouter runs these itself, next to our own tools.
            let mut all = body["tools"].as_array().cloned().unwrap_or_default();
            all.push(serde_json::json!({ "type": "openrouter:web_search", "parameters": { "max_results": 5 } }));
            all.push(serde_json::json!({ "type": "openrouter:web_fetch" }));
            body["tools"] = all.into();
        }
        let abort = web_sys::AbortController::new().expect("AbortController");
        set_live(ctx, session_id, turn, step, Phase::Streaming, Some(abort.clone()));
        crate::js::schedule_scroll_to_bottom(ctx);

        let mut s = run(ctx, (session_id.to_string(), turn.to_string(), step), &body, &abort).await;
        let pause_requested = ctx.live.with_untracked(|l| l.as_ref().is_some_and(|l| l.pause_requested));
        let settle = |text: &str, thinking: &str, calls: Vec<ToolCall>, partial: bool| {
            if !partial || !text.is_empty() {
                append(EventKind::AssistantMessage {
                    turn: turn.to_string(),
                    step,
                    text: text.to_string(),
                    tool_calls: calls,
                    partial,
                    reasoning: thinking.to_string(),
                });
            }
        };
        if !s.usage.is_empty() {
            append(EventKind::Usage { turn: turn.to_string(), step, usage: s.usage });
        }

        // goose: a page teardown is a pause, never a failure: the turn stays
        // open and resumable after reload.
        if crate::js::page_hiding() && !matches!(s.result, Ok(NetOutcome::Done)) {
            // Synchronous net first: the IndexedDB commit below is async and
            // may not land before teardown; boot recovers from this.
            storage::save_live_checkpoint(session_id, turn, step, &s.text);
            settle(&s.text, &s.thinking, Vec::new(), true);
            append(EventKind::TurnPause { turn: turn.to_string(), reason: "page reloaded".into() });
            finish(ctx);
            return false;
        }

        // How often this step was already picked up again for this reason.
        let picked_up = |why: &str| {
            with_events(ctx, session_id, |e| {
                e.iter()
                    .rev()
                    .take_while(|e| !matches!(&e.kind, EventKind::AssistantMessage { turn: t, partial: false, .. } if t == turn))
                    .filter(|e| matches!(&e.kind, EventKind::TurnPause { turn: t, reason } if t == turn && reason == why))
                    .count()
            })
        };
        if matches!(s.result, Ok(NetOutcome::CutShort)) {
            if s.text.is_empty() && s.calls.is_empty() {
                tell(ctx, "Stopped early");
                return end(Outcome::Interrupted { reason: "The model reached its length limit before it said anything. Less thinking effort in Settings can help.".into() });
            }
            if s.calls.is_empty() && picked_up(CUT) < CARRY_ONS {
                settle(&s.text, &s.thinking, Vec::new(), true);
                append(EventKind::TurnPause { turn: turn.to_string(), reason: CUT.into() });
                append(EventKind::TurnResume { turn: turn.to_string() });
                return true; // the loop asks for the rest of this step
            }
        }
        let err = match s.result {
            Ok(NetOutcome::Done | NetOutcome::CutShort) => {
                settle(&s.text, &s.thinking, std::mem::take(&mut s.calls), false);
                if !s.links.is_empty() {
                    append(EventKind::Sources { turn: turn.to_string(), step, links: s.links });
                }
                return true;
            }
            Ok(NetOutcome::Cancelled) => {
                settle(&s.text, &s.thinking, Vec::new(), true);
                if pause_requested {
                    append(EventKind::TurnPause { turn: turn.to_string(), reason: "you paused".into() });
                    finish(ctx);
                    return false;
                }
                return end(Outcome::Cancelled);
            }
            Err(NetError::Unauthorized) => {
                settle(&s.text, &s.thinking, Vec::new(), true);
                end(Outcome::Failed { reason: "Connect required — missing or wrong access token.".into() });
                ctx.settings_open.set(true);
                return false;
            }
            Err(err) => err,
        };

        // Words already on screen: keep them and carry on from there.
        if !s.text.is_empty() {
            settle(&s.text, &s.thinking, Vec::new(), true);
            let picked_up = picked_up(LOST);
            if err.is_passing() && picked_up < RECONNECTS && ctx.prefs.with_untracked(|p| p.reconnect) {
                append(EventKind::TurnPause { turn: turn.to_string(), reason: LOST.into() });
                ctx.stream.clear(); // the text is in the log now
                if wait(ctx, WAITS[picked_up.min(WAITS.len() - 1)], "The connection dropped", &abort).await {
                    append(EventKind::TurnResume { turn: turn.to_string() });
                    return true; // the loop asks for the rest of this step
                }
                // Stopped or paused while waiting: it already reads Paused.
                if ctx.live.with_untracked(|l| l.as_ref().is_some_and(|l| l.pause_requested)) {
                    finish(ctx);
                    return false;
                }
                return end(Outcome::Cancelled);
            }
            tell(ctx, "Stopped early");
            return end(Outcome::Interrupted {
                reason: match &err {
                    NetError::Api { message, .. } => message.clone(),
                    _ => "The stream dropped. Retry continues from your last message.".into(),
                },
            });
        }

        // Nothing came yet: the same request can simply go out again.
        let last = match &err {
            NetError::Unreachable(_) => 2,
            _ => WAITS.len(),
        };
        if err.is_passing() && tries < last {
            let secs = match &err {
                NetError::Api { wait: Some(w), .. } => (*w).max(1),
                _ => WAITS[tries],
            };
            tries += 1;
            let why = match &err {
                NetError::Unreachable(_) => "The proxy did not answer".to_string(),
                e => sentence(&e.words()),
            };
            if wait(ctx, secs, &why, &abort).await {
                continue;
            }
            if ctx.live.with_untracked(|l| l.as_ref().is_some_and(|l| l.pause_requested)) {
                append(EventKind::TurnPause { turn: turn.to_string(), reason: "you paused".into() });
                finish(ctx);
                return false;
            }
            return end(Outcome::Cancelled);
        }
        if err.is_model_trouble() {
            if let Some(to) = with_events(ctx, session_id, |e| next_model(ctx, e, turn, &model)) {
                append(EventKind::Fallback { turn: turn.to_string(), from: model, to, reason: err.words() });
                tries = 0;
                continue;
            }
        }
        tell(ctx, "Could not finish");
        return end(Outcome::Failed {
            reason: match err {
                NetError::Unreachable(reason) => format!("Proxy unreachable — {reason}"),
                other => other.words(),
            },
        });
    }
}

fn sentence(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[derive(PartialEq)]
pub(super) enum Compacted {
    Yes,
    Failed(String),
    /// The user stopped it.
    Stopped,
}

/// Ask the model for a summary of the older part of a chat and put it in the
/// log. When it fails the chat goes on as before: the oldest turns are left
/// out of the request.
pub(super) async fn compact(ctx: &AppCtx, session_id: &str, focus: &str) -> Compacted {
    // A very long chat is taken in parts, each on top of the last summary.
    for part in 0..MAX_PARTS {
        match compact_part(ctx, session_id, focus).await {
            (Compacted::Yes, true) => {}
            // What the earlier parts did stands; the rest stays word for word.
            (Compacted::Failed(_), _) if part > 0 => return Compacted::Yes,
            (out, _) => return out,
        }
    }
    Compacted::Yes
}

const MAX_PARTS: usize = 12;

/// Also says whether there is more to sum up after this part.
async fn compact_part(ctx: &AppCtx, session_id: &str, focus: &str) -> (Compacted, bool) {
    let budget = ctx.prefs.with_untracked(|p| p.budget);
    // Automatic runs keep the last two exchanges word for word; asking for it
    // keeps one.
    let plan = with_events(ctx, session_id, |e| {
        let ws = Workspace::derive(e);
        plan_compaction(e, &ws, budget, 2).or_else(|| plan_compaction(e, &ws, budget, 1))
    });
    let Some(mut plan) = plan else { return (Compacted::Failed("there is too little to sum up".into()), false) };
    if !focus.is_empty() {
        if let Some(t) = plan.messages.last_mut().and_then(|m| m.content.text.as_mut()) {
            t.push_str(&format!(" The user asks you to keep this in particular: {focus}"));
        }
    }
    let model = ctx.model.get_untracked();
    let body = request_body(ctx, &model, &plan.messages);
    let abort = web_sys::AbortController::new().expect("AbortController");
    set_live(ctx, session_id, "", 0, Phase::Compacting, Some(abort.clone()));
    crate::js::schedule_scroll_to_bottom(ctx);
    let s = run(ctx, (session_id.to_string(), String::new(), 0), &body, &abort).await;
    let out = match s.result {
        Ok(NetOutcome::Cancelled) => Compacted::Stopped,
        Ok(NetOutcome::Done | NetOutcome::CutShort) if !s.text.trim().is_empty() => {
            append_event(
                ctx,
                session_id,
                EventKind::Compact { upto_seq: plan.upto_seq, summary: s.text.trim().to_string(), model, before_tokens: plan.before_tokens },
            );
            Compacted::Yes
        }
        Ok(_) => Compacted::Failed("the model sent nothing".into()),
        Err(e) => Compacted::Failed(e.words()),
    };
    finish(ctx);
    (out, plan.more)
}
