//! Append-only session event log (DeepSeek-Harness pattern, ported).
//!
//! The log is the single source of truth for a session. Nothing in it is
//! ever edited or removed: retry, undo, pause, and resume are *new events*.
//! Two read-only projections are derived from it:
//! - `derive_messages` — the exact model history sent to `/api/chat`
//!   (DeepSeek's `deriveMessages()`): failed and retried attempts stay in the
//!   log but add no model history.
//! - `derive_transcript` — what the thread renders, including the
//!   Action → Observation pairs of each turn (OpenHands' event stream view).

use crate::permissions::ApprovalMode;
use crate::tools::ToolCall;
use crate::types::Message;
use crate::workspace::{edit_of, undone_set, FileEdit};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub const RESUME_NOTE: &str =
    "Continue your previous reply exactly where it stopped. Do not repeat anything you already wrote.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub at: f64,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DecisionBy {
    /// The approval mode / per-tool rule decided without asking.
    Policy,
    /// The user tapped Allow once / Deny.
    User,
    /// The user tapped "Always allow" (also writes a per-tool rule).
    UserAlways,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum Outcome {
    Done,
    Cancelled,
    Failed { reason: String },
    Interrupted { reason: String },
    StepLimit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum EventKind {
    #[serde(rename = "user/message")]
    UserMessage {
        id: String,
        text: String,
        /// Pictures sent with the message, as `data:` URLs.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Arc<str>>,
    },
    #[serde(rename = "turn/start")]
    TurnStart {
        turn: String,
        model: String,
        #[serde(default)]
        mode: ApprovalMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_of: Option<String>,
        /// Plan first: writes stay blocked and the model is asked for a plan.
        #[serde(default, skip_serializing_if = "is_false")]
        plan: bool,
    },
    /// A settled model step. `partial` = the stream stopped early (pause,
    /// cancel, drop); partial steps never carry tool calls.
    #[serde(rename = "assistant/message")]
    AssistantMessage {
        turn: String,
        step: u32,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
        #[serde(default)]
        partial: bool,
        /// Thinking text the model streamed before this step. Shown folded
        /// away; never sent back.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        reasoning: String,
    },
    #[serde(rename = "tool/decision")]
    ToolDecision { turn: String, call_id: String, allow: bool, by: DecisionBy },
    #[serde(rename = "tool/result")]
    ToolResult {
        turn: String,
        call_id: String,
        name: String,
        ok: bool,
        output: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edit: Option<FileEdit>,
    },
    #[serde(rename = "turn/pause")]
    TurnPause { turn: String, reason: String },
    #[serde(rename = "turn/resume")]
    TurnResume { turn: String },
    #[serde(rename = "turn/end")]
    TurnEnd { turn: String, outcome: Outcome },
    #[serde(rename = "edit/undo")]
    EditUndo { edit_seq: u64 },

    // --- kinds added in Stage 4; kept in the session's `ext` array -------
    /// The user edited or resent an earlier message: everything from
    /// `to_seq` up to this event is set aside (still in the log).
    #[serde(rename = "session/rewind")]
    Rewind { to_seq: u64 },
    /// Everything up to `upto_seq` is carried as this summary from now on.
    #[serde(rename = "context/compact")]
    Compact { upto_seq: u64, summary: String, model: String, before_tokens: usize },
    /// Tokens, cost and time of one settled model step.
    #[serde(rename = "turn/usage")]
    Usage { turn: String, step: u32, #[serde(flatten)] usage: Usage },
    /// A model failed and the turn moved on to the next one in the list.
    #[serde(rename = "turn/fallback")]
    Fallback { turn: String, from: String, to: String, reason: String },
    /// Pages a model step drew on, from the web search OpenRouter runs.
    #[serde(rename = "turn/sources")]
    Sources { turn: String, step: u32, links: Vec<Link> },
    /// A message the user sent while the turn was running; the model reads
    /// it before its next step.
    #[serde(rename = "user/steer")]
    Steer { turn: String, id: String, text: String },
    /// A file the user added, changed or removed by hand.
    #[serde(rename = "workspace/edit")]
    WorkspaceEdit { edit: FileEdit },
}

/// One cited page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub url: String,
    #[serde(default)]
    pub title: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub prompt: u64,
    #[serde(default)]
    pub completion: u64,
    #[serde(default)]
    pub cached: u64,
    /// US dollars, when the upstream reports it.
    #[serde(default)]
    pub cost: f64,
    /// Wall time of the step and time to its first token, in ms.
    #[serde(default)]
    pub ms: f64,
    #[serde(default)]
    pub first_ms: f64,
}

impl Usage {
    pub fn add(&mut self, o: &Usage) {
        self.prompt += o.prompt;
        self.completion += o.completion;
        self.cached += o.cached;
        self.cost += o.cost;
        self.ms += o.ms;
        if self.first_ms == 0.0 {
            self.first_ms = o.first_ms;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.prompt == 0 && self.completion == 0
    }

    /// Output tokens per second after the first token.
    pub fn speed(&self) -> Option<f64> {
        let secs = (self.ms - self.first_ms) / 1000.0;
        (self.completion > 1 && secs > 0.05).then(|| self.completion as f64 / secs)
    }
}

impl EventKind {
    pub fn user(id: String, text: String) -> Self {
        EventKind::UserMessage { id, text, images: Vec::new() }
    }

    /// The durable event name (DeepSeek-style `domain/verb`).
    pub fn name(&self) -> &'static str {
        match self {
            EventKind::UserMessage { .. } => "user/message",
            EventKind::TurnStart { .. } => "turn/start",
            EventKind::AssistantMessage { .. } => "assistant/message",
            EventKind::ToolDecision { .. } => "tool/decision",
            EventKind::ToolResult { .. } => "tool/result",
            EventKind::TurnPause { .. } => "turn/pause",
            EventKind::TurnResume { .. } => "turn/resume",
            EventKind::TurnEnd { .. } => "turn/end",
            EventKind::EditUndo { .. } => "edit/undo",
            EventKind::Rewind { .. } => "session/rewind",
            EventKind::Compact { .. } => "context/compact",
            EventKind::Usage { .. } => "turn/usage",
            EventKind::Fallback { .. } => "turn/fallback",
            EventKind::Sources { .. } => "turn/sources",
            EventKind::Steer { .. } => "user/steer",
            EventKind::WorkspaceEdit { .. } => "workspace/edit",
        }
    }

    /// Kinds an older build does not know. They are stored beside the log,
    /// not in it, so that build still opens the chat.
    pub fn is_ext(&self) -> bool {
        matches!(
            self,
            EventKind::Rewind { .. }
                | EventKind::Compact { .. }
                | EventKind::Usage { .. }
                | EventKind::Fallback { .. }
                | EventKind::Sources { .. }
                | EventKind::Steer { .. }
                | EventKind::WorkspaceEdit { .. }
        )
    }

    pub fn turn(&self) -> Option<&str> {
        match self {
            EventKind::TurnStart { turn, .. }
            | EventKind::AssistantMessage { turn, .. }
            | EventKind::ToolDecision { turn, .. }
            | EventKind::ToolResult { turn, .. }
            | EventKind::TurnPause { turn, .. }
            | EventKind::TurnResume { turn }
            | EventKind::TurnEnd { turn, .. }
            | EventKind::Usage { turn, .. }
            | EventKind::Fallback { turn, .. }
            | EventKind::Sources { turn, .. }
            | EventKind::Steer { turn, .. } => Some(turn),
            _ => None,
        }
    }

    /// One-line summary for the event-log inspector.
    pub fn summary(&self) -> String {
        use crate::tools::truncate;
        match self {
            EventKind::UserMessage { text, images, .. } => {
                let pics = if images.is_empty() { String::new() } else { format!("[{} picture(s)] ", images.len()) };
                format!("{pics}{}", truncate(text.trim(), 70))
            }
            EventKind::TurnStart { model, mode, retry_of, plan, .. } => {
                let mode = if *plan { "Plan" } else { mode.label() };
                match retry_of {
                    Some(old) => format!("{model} · {mode} · retry of {old}"),
                    None => format!("{model} · {mode}"),
                }
            }
            EventKind::AssistantMessage { step, text, tool_calls, partial, .. } => {
                let mut s = format!("step {step}");
                if !text.is_empty() {
                    s.push_str(&format!(" · {} chars", text.chars().count()));
                }
                if !tool_calls.is_empty() {
                    let names: Vec<&str> = tool_calls.iter().map(|c| c.name.as_str()).collect();
                    s.push_str(&format!(" · calls {}", names.join(", ")));
                }
                if *partial {
                    s.push_str(" · partial");
                }
                s
            }
            EventKind::ToolDecision { call_id, allow, by, .. } => format!(
                "{} {} ({})",
                if *allow { "allow" } else { "deny" },
                truncate(call_id, 18),
                match by {
                    DecisionBy::Policy => "policy",
                    DecisionBy::User => "you",
                    DecisionBy::UserAlways => "you · always",
                }
            ),
            EventKind::ToolResult { name, ok, output, edit, .. } => {
                let mut s = format!("{name} {}", if *ok { "ok" } else { "error" });
                if let Some(edit) = edit {
                    s.push_str(&format!(" · edit {}", edit.path));
                } else {
                    s.push_str(&format!(" · {}", truncate(output.lines().next().unwrap_or(""), 40)));
                }
                s
            }
            EventKind::TurnPause { reason, .. } => format!("paused ({reason})"),
            EventKind::TurnResume { .. } => "resumed".to_string(),
            EventKind::TurnEnd { outcome, .. } => match outcome {
                Outcome::Done => "done".into(),
                Outcome::Cancelled => "cancelled".into(),
                Outcome::Failed { reason } => format!("failed · {}", truncate(reason, 50)),
                Outcome::Interrupted { reason } => format!("interrupted · {}", truncate(reason, 50)),
                Outcome::StepLimit => "step limit reached".into(),
            },
            EventKind::EditUndo { edit_seq } => format!("undo edit #{edit_seq}"),
            EventKind::Rewind { to_seq } => format!("back to before #{to_seq}"),
            EventKind::Compact { upto_seq, summary, before_tokens, .. } => {
                format!("#1 to #{upto_seq} summed up · {before_tokens} tok before · {} chars now", summary.chars().count())
            }
            EventKind::Usage { step, usage, .. } => {
                let mut s = format!("step {step} · {} in · {} out", usage.prompt, usage.completion);
                if usage.cost > 0.0 {
                    s.push_str(&format!(" · ${:.4}", usage.cost));
                }
                s
            }
            EventKind::Sources { links, .. } => format!("{} page(s) cited", links.len()),
            EventKind::Fallback { from, to, reason, .. } => format!("{from} → {to} · {}", truncate(reason, 40)),
            EventKind::Steer { text, .. } => truncate(text.trim(), 70),
            EventKind::WorkspaceEdit { edit } => match (&edit.before, &edit.after) {
                (None, _) => format!("you added {}", edit.path),
                (_, None) => format!("you removed {}", edit.path),
                _ => format!("you edited {}", edit.path),
            },
        }
    }
}

/// Next sequence number for an append.
pub fn next_seq(events: &[Event]) -> u64 {
    events.last().map(|e| e.seq + 1).unwrap_or(1)
}

/// The only way to grow a log.
pub fn append(events: &mut Vec<Event>, kind: EventKind, at: f64) -> u64 {
    let seq = next_seq(events);
    events.push(Event { seq, at, kind });
    seq
}

/// The events still in force: a `session/rewind` sets aside everything from
/// its `to_seq` up to itself. Borrowed, so the common case costs one pass.
pub fn visible(events: &[Event]) -> Vec<&Event> {
    let rewinds: Vec<(u64, u64)> = events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::Rewind { to_seq } => Some((to_seq, e.seq)),
            _ => None,
        })
        .collect();
    if rewinds.is_empty() {
        return events.iter().collect();
    }
    events.iter().filter(|e| !rewinds.iter().any(|(from, to)| (*from..=*to).contains(&e.seq))).collect()
}

/// The summary in force and the last event it covers.
pub fn active_summary(events: &[Event]) -> Option<(&str, u64)> {
    visible(events).into_iter().rev().find_map(|e| match &e.kind {
        EventKind::Compact { upto_seq, summary, .. } => Some((summary.as_str(), *upto_seq)),
        _ => None,
    })
}

// --- model history ----------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireFunction {
    pub name: String,
    pub arguments: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: WireFunction,
}

/// OpenAI-compatible chat message (what `/api/chat` forwards upstream).
/// `content` is a plain string, or a list of parts when pictures ride along.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WireMessage {
    pub role: String,
    #[serde(serialize_with = "content_parts")]
    pub content: Content,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<WireToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Content {
    pub text: Option<String>,
    pub images: Vec<Arc<str>>,
}

impl Content {
    pub fn as_deref(&self) -> Option<&str> {
        self.text.as_deref()
    }
}

fn content_parts<S: serde::Serializer>(c: &Content, s: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    if c.images.is_empty() {
        return c.text.serialize(s);
    }
    let mut seq = s.serialize_seq(Some(c.images.len() + 1))?;
    if let Some(t) = c.text.as_deref().filter(|t| !t.is_empty()) {
        seq.serialize_element(&serde_json::json!({ "type": "text", "text": t }))?;
    }
    for url in &c.images {
        seq.serialize_element(&serde_json::json!({ "type": "image_url", "image_url": { "url": &**url } }))?;
    }
    seq.end()
}

/// What one picture is counted as in the context estimate (4 chars a token).
const IMAGE_CHARS: usize = 4_000;

impl WireMessage {
    pub fn text(role: &str, content: impl Into<String>) -> Self {
        WireMessage {
            role: role.into(),
            content: Content { text: Some(content.into()), images: Vec::new() },
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    /// Rough size for context budgeting (chars of content + call args).
    pub fn chars(&self) -> usize {
        self.content.as_deref().map(str::len).unwrap_or(0)
            + self.content.images.len() * IMAGE_CHARS
            + self.tool_calls.iter().map(|c| c.function.arguments.len() + c.function.name.len()).sum::<usize>()
            + 8
    }
}

/// Turns whose attempts add no model history: failed turns and turns a
/// later `turn/start` retried.
fn excluded_turns(events: &[&Event]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for e in events {
        match &e.kind {
            EventKind::TurnStart { retry_of: Some(old), .. } => {
                out.insert(old.clone());
            }
            EventKind::TurnEnd { turn, outcome: Outcome::Failed { .. } } => {
                out.insert(turn.clone());
            }
            _ => {}
        }
    }
    out
}

fn edit_path(events: &[&Event], seq: u64) -> Option<String> {
    events.iter().find(|e| e.seq == seq).and_then(|e| edit_of(e)).map(|e| e.path.clone())
}

fn edit_turn<'a>(events: &[&'a Event], seq: u64) -> Option<&'a str> {
    events.iter().find(|e| e.seq == seq).filter(|e| edit_of(e).is_some()).and_then(|e| e.kind.turn())
}

/// Project the model history from the log (DeepSeek `deriveMessages()`).
/// Events a `context/compact` covers are left out: the summary stands in for
/// them (`active_summary`, added to the system prompt by `context::assemble`).
pub fn derive_messages(events: &[Event]) -> Vec<WireMessage> {
    let covered = active_summary(events).map(|(_, upto)| upto).unwrap_or(0);
    let all = visible(events);
    let events = &all[..];
    let excluded = excluded_turns(events);
    let answered: BTreeSet<&str> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::ToolResult { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    let mut included_calls: BTreeSet<String> = BTreeSet::new();
    let mut last_partial: BTreeMap<String, bool> = BTreeMap::new();
    let mut out = Vec::new();
    for e in events.iter().filter(|e| e.seq > covered) {
        match &e.kind {
            EventKind::UserMessage { text, images, .. } => {
                let mut m = WireMessage::text("user", text.clone());
                m.content.images = images.clone();
                out.push(m);
            }
            EventKind::Steer { turn, text, .. } if !excluded.contains(turn) => out.push(WireMessage::text("user", text.clone())),
            EventKind::WorkspaceEdit { edit } => {
                let what = match (&edit.before, &edit.after) {
                    (None, _) => "added",
                    (_, None) => "removed",
                    _ => "edited",
                };
                out.push(WireMessage::text("user", format!("(Harness note: I {what} {} in the workspace myself.)", edit.path)));
            }
            EventKind::AssistantMessage { turn, text, tool_calls, partial, .. } => {
                if excluded.contains(turn) {
                    continue;
                }
                last_partial.insert(turn.clone(), *partial);
                // Calls without a result (turn cancelled mid-approval) would
                // make the upstream reject the history: drop them.
                let calls: Vec<WireToolCall> = tool_calls
                    .iter()
                    .filter(|c| !*partial && answered.contains(c.id.as_str()))
                    .map(|c| WireToolCall {
                        id: c.id.clone(),
                        kind: "function".into(),
                        function: WireFunction { name: c.name.clone(), arguments: c.arguments.clone() },
                    })
                    .collect();
                if text.is_empty() && calls.is_empty() {
                    continue;
                }
                for c in &calls {
                    included_calls.insert(c.id.clone());
                }
                out.push(WireMessage {
                    role: "assistant".into(),
                    content: Content { text: (!text.is_empty()).then(|| text.clone()), images: Vec::new() },
                    tool_calls: calls,
                    tool_call_id: None,
                });
            }
            EventKind::ToolResult { turn, call_id, ok, output, .. } => {
                if excluded.contains(turn) || !included_calls.contains(call_id) {
                    continue;
                }
                let content = if *ok { output.clone() } else { format!("error: {output}") };
                out.push(WireMessage {
                    tool_call_id: Some(call_id.clone()),
                    ..WireMessage::text("tool", content)
                });
            }
            EventKind::TurnResume { turn } => {
                if !excluded.contains(turn) && last_partial.get(turn).copied().unwrap_or(false) {
                    out.push(WireMessage::text("user", RESUME_NOTE));
                }
            }
            EventKind::EditUndo { edit_seq } => {
                // The model never saw edits from excluded (failed/regenerated)
                // turns, so it must not be told they were undone.
                if edit_turn(events, *edit_seq).is_some_and(|t| excluded.contains(t)) {
                    continue;
                }
                if let Some(path) = edit_path(events, *edit_seq) {
                    out.push(WireMessage::text(
                        "user",
                        format!("(Harness note: I undid your last edit to {path}; that file is back to its previous content.)"),
                    ));
                }
            }
            _ => {}
        }
    }
    out
}

// --- transcript (what the thread renders) -----------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum TurnStatus {
    Running,
    Paused { reason: String },
    Done,
    Cancelled,
    Failed { reason: String },
    Interrupted { reason: String },
    StepLimit,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResultView {
    pub seq: u64,
    pub ok: bool,
    pub output: String,
    pub edit: Option<FileEdit>,
    pub undone: bool,
}

/// One Action (the call) paired with its Observation (the result).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolView {
    pub step: u32,
    pub call: ToolCall,
    pub decision: Option<(bool, DecisionBy)>,
    pub result: Option<ToolResultView>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StepItem {
    Text { seq: u64, text: String },
    /// Thinking text, folded away in the thread.
    Reasoning { seq: u64, text: String },
    Tool(ToolView),
    /// A message the user sent while the turn ran.
    Steer { seq: u64, text: String },
    /// The turn moved to another model.
    Fallback { seq: u64, from: String, to: String, reason: String },
    Sources { seq: u64, links: Vec<Link> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct TurnView {
    pub turn: String,
    pub start_seq: u64,
    pub model: String,
    pub mode: ApprovalMode,
    pub items: Vec<StepItem>,
    pub steps: u32,
    pub status: TurnStatus,
    pub retry_of: Option<String>,
    pub plan: bool,
    pub usage: Usage,
    pub started_at: f64,
    pub ended_at: Option<f64>,
}

impl TurnView {
    pub fn tool_count(&self) -> usize {
        self.items.iter().filter(|i| matches!(i, StepItem::Tool(_))).count()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TranscriptItem {
    User { seq: u64, id: String, text: String, images: Vec<Arc<str>> },
    Turn(TurnView),
    Note { seq: u64, text: String },
    /// The user changed a file by hand.
    Edit { seq: u64, edit: FileEdit, undone: bool },
    /// Older turns were summed up here.
    Summary { seq: u64, text: String, upto_seq: u64 },
    /// Messages set aside by an edit; `to_seq`..`seq` can be opened as a
    /// chat of their own.
    SetAside { seq: u64, to_seq: u64, count: usize },
}

impl TranscriptItem {
    /// The seq of the event the item starts at: unique and increasing.
    pub fn seq(&self) -> u64 {
        match self {
            TranscriptItem::Turn(t) => t.start_seq,
            TranscriptItem::User { seq, .. }
            | TranscriptItem::Note { seq, .. }
            | TranscriptItem::Edit { seq, .. }
            | TranscriptItem::Summary { seq, .. }
            | TranscriptItem::SetAside { seq, .. } => *seq,
        }
    }
}

pub fn derive_transcript(events: &[Event]) -> Vec<TranscriptItem> {
    let set_aside: BTreeMap<u64, (u64, usize)> = events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::Rewind { to_seq } => {
                let count = events.iter().filter(|x| (to_seq..e.seq).contains(&x.seq) && matches!(x.kind, EventKind::UserMessage { .. })).count();
                Some((e.seq, (to_seq, count)))
            }
            _ => None,
        })
        .collect();
    let undone = undone_set(events);
    let all = visible(events);
    let events = &all[..];
    let retried: BTreeSet<String> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::TurnStart { retry_of: Some(old), .. } => Some(old.clone()),
            _ => None,
        })
        .collect();
    let mut items: Vec<TranscriptItem> = Vec::new();
    let mut turn_index: BTreeMap<String, usize> = BTreeMap::new();

    fn turn_mut<'a>(items: &'a mut [TranscriptItem], index: &BTreeMap<String, usize>, turn: &str) -> Option<&'a mut TurnView> {
        let i = *index.get(turn)?;
        match items.get_mut(i) {
            Some(TranscriptItem::Turn(t)) => Some(t),
            _ => None,
        }
    }
    fn tool_mut<'a>(t: &'a mut TurnView, call_id: &str) -> Option<&'a mut ToolView> {
        t.items.iter_mut().rev().find_map(|i| match i {
            StepItem::Tool(v) if v.call.id == call_id => Some(v),
            _ => None,
        })
    }

    // A rewind is hidden by `visible`, so its marker goes in front of the
    // first event that came after it.
    let mut markers = set_aside.iter().peekable();
    for e in events {
        while let Some((seq, (to_seq, count))) = markers.next_if(|(seq, _)| **seq < e.seq) {
            // A later rewind may have swallowed this one.
            let swallowed = set_aside.iter().any(|(s, (t, _))| s > seq && t <= seq);
            if !swallowed && *count > 0 {
                items.push(TranscriptItem::SetAside { seq: *seq, to_seq: *to_seq, count: *count });
            }
        }
        match &e.kind {
            EventKind::UserMessage { id, text, images } => {
                items.push(TranscriptItem::User { seq: e.seq, id: id.clone(), text: text.clone(), images: images.clone() })
            }
            EventKind::TurnStart { turn, model, mode, retry_of, plan } => {
                if retried.contains(turn) {
                    continue;
                }
                turn_index.insert(turn.clone(), items.len());
                items.push(TranscriptItem::Turn(TurnView {
                    turn: turn.clone(),
                    start_seq: e.seq,
                    model: model.clone(),
                    mode: *mode,
                    items: Vec::new(),
                    steps: 0,
                    status: TurnStatus::Running,
                    retry_of: retry_of.clone(),
                    plan: *plan,
                    usage: Usage::default(),
                    started_at: e.at,
                    ended_at: None,
                }));
            }
            EventKind::AssistantMessage { turn, step, text, tool_calls, reasoning, .. } => {
                let Some(t) = turn_mut(&mut items, &turn_index, turn) else { continue };
                t.steps = t.steps.max(*step);
                // A resumed step continues the text above it: no second fold.
                if !reasoning.is_empty() && !matches!(t.items.last(), Some(StepItem::Text { .. })) {
                    t.items.push(StepItem::Reasoning { seq: e.seq, text: reasoning.clone() });
                }
                if !text.is_empty() {
                    // A resumed continuation flows on from the paused text.
                    if let Some(StepItem::Text { text: prev, .. }) = t.items.last_mut() {
                        prev.push_str(text);
                    } else {
                        t.items.push(StepItem::Text { seq: e.seq, text: text.clone() });
                    }
                }
                for call in tool_calls {
                    t.items.push(StepItem::Tool(ToolView { step: *step, call: call.clone(), decision: None, result: None }));
                }
            }
            EventKind::ToolDecision { turn, call_id, allow, by } => {
                if let Some(v) = turn_mut(&mut items, &turn_index, turn).and_then(|t| tool_mut(t, call_id)) {
                    v.decision = Some((*allow, *by));
                }
            }
            EventKind::ToolResult { turn, call_id, ok, output, edit, .. } => {
                if let Some(v) = turn_mut(&mut items, &turn_index, turn).and_then(|t| tool_mut(t, call_id)) {
                    v.result = Some(ToolResultView {
                        seq: e.seq,
                        ok: *ok,
                        output: output.clone(),
                        edit: edit.clone(),
                        undone: undone.contains(&e.seq),
                    });
                }
            }
            EventKind::TurnPause { turn, reason } => {
                if let Some(t) = turn_mut(&mut items, &turn_index, turn) {
                    t.status = TurnStatus::Paused { reason: reason.clone() };
                }
            }
            EventKind::TurnResume { turn } => {
                if let Some(t) = turn_mut(&mut items, &turn_index, turn) {
                    t.status = TurnStatus::Running;
                }
            }
            EventKind::TurnEnd { turn, outcome } => {
                if let Some(t) = turn_mut(&mut items, &turn_index, turn) {
                    t.ended_at = Some(e.at);
                    t.status = match outcome {
                        Outcome::Done => TurnStatus::Done,
                        Outcome::Cancelled => TurnStatus::Cancelled,
                        Outcome::Failed { reason } => TurnStatus::Failed { reason: reason.clone() },
                        Outcome::Interrupted { reason } => TurnStatus::Interrupted { reason: reason.clone() },
                        Outcome::StepLimit => TurnStatus::StepLimit,
                    };
                }
            }
            EventKind::EditUndo { edit_seq } => {
                let path = edit_path(events, *edit_seq).unwrap_or_else(|| format!("#{edit_seq}"));
                items.push(TranscriptItem::Note { seq: e.seq, text: format!("Undid edit to {path}") });
            }
            EventKind::Usage { turn, usage, .. } => {
                if let Some(t) = turn_mut(&mut items, &turn_index, turn) {
                    t.usage.add(usage);
                }
            }
            EventKind::Fallback { turn, from, to, reason } => {
                if let Some(t) = turn_mut(&mut items, &turn_index, turn) {
                    t.model = to.clone();
                    t.items.push(StepItem::Fallback { seq: e.seq, from: from.clone(), to: to.clone(), reason: reason.clone() });
                }
            }
            EventKind::Sources { turn, links, .. } => {
                if let Some(t) = turn_mut(&mut items, &turn_index, turn) {
                    t.items.push(StepItem::Sources { seq: e.seq, links: links.clone() });
                }
            }
            EventKind::Steer { turn, text, .. } => {
                if let Some(t) = turn_mut(&mut items, &turn_index, turn) {
                    t.items.push(StepItem::Steer { seq: e.seq, text: text.clone() });
                }
            }
            EventKind::WorkspaceEdit { edit } => {
                items.push(TranscriptItem::Edit { seq: e.seq, edit: edit.clone(), undone: undone.contains(&e.seq) })
            }
            EventKind::Compact { upto_seq, summary, .. } => {
                items.push(TranscriptItem::Summary { seq: e.seq, text: summary.clone(), upto_seq: *upto_seq })
            }
            EventKind::Rewind { .. } => {}
        }
    }
    items
}

// --- turn queries ------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct OpenTurn {
    pub turn: String,
    pub model: String,
    pub mode: ApprovalMode,
    pub paused: bool,
}

/// The turn that has started but not ended, if any (at most one).
pub fn open_turn(events: &[Event]) -> Option<OpenTurn> {
    let events = &visible(events)[..];
    let (start_index, turn, model, mode) = events.iter().enumerate().rev().find_map(|(i, e)| match &e.kind {
        EventKind::TurnStart { turn, model, mode, .. } => Some((i, turn.clone(), model.clone(), *mode)),
        _ => None,
    })?;
    let mut paused = false;
    for e in &events[start_index..] {
        match &e.kind {
            EventKind::TurnEnd { turn: t, .. } if *t == turn => return None,
            EventKind::TurnPause { turn: t, .. } if *t == turn => paused = true,
            EventKind::TurnResume { turn: t } if *t == turn => paused = false,
            _ => {}
        }
    }
    Some(OpenTurn { turn, model, mode, paused })
}

/// The last turn, when it ended in a state Retry can replace.
pub fn retryable_turn(events: &[Event]) -> Option<String> {
    let events = &visible(events)[..];
    let last_turn = events.iter().rev().find_map(|e| match &e.kind {
        EventKind::TurnStart { turn, .. } => Some(turn.clone()),
        _ => None,
    })?;
    // Only when nothing the user said came after it.
    let after_user = events.iter().rev().take_while(|e| !matches!(&e.kind, EventKind::TurnStart { turn, .. } if *turn == last_turn)).any(|e| matches!(e.kind, EventKind::UserMessage { .. }));
    if after_user {
        return None;
    }
    events.iter().rev().find_map(|e| match &e.kind {
        EventKind::TurnEnd { turn, outcome } if *turn == last_turn => match outcome {
            Outcome::Failed { .. } | Outcome::Interrupted { .. } | Outcome::Cancelled => Some(turn.clone()),
            _ => None,
        },
        _ => None,
    })
}

/// The latest turn when it finished normally (Done / StepLimit) and nothing
/// the user said came after it: the Claude-style "Regenerate" target.
pub fn regenerable_turn(events: &[Event]) -> Option<String> {
    let events = &visible(events)[..];
    let last_turn = events.iter().rev().find_map(|e| match &e.kind {
        EventKind::TurnStart { turn, .. } => Some(turn.clone()),
        _ => None,
    })?;
    let after_user = events
        .iter()
        .rev()
        .take_while(|e| !matches!(&e.kind, EventKind::TurnStart { turn, .. } if *turn == last_turn))
        .any(|e| matches!(e.kind, EventKind::UserMessage { .. }));
    if after_user {
        return None;
    }
    events.iter().rev().find_map(|e| match &e.kind {
        EventKind::TurnEnd { turn, outcome: Outcome::Done | Outcome::StepLimit } if *turn == last_turn => Some(turn.clone()),
        _ => None,
    })
}

/// Seqs of the file edits a turn made that are still live, newest first:
/// the undo order that returns the workspace to its pre-turn state.
pub fn turn_live_edits(events: &[Event], turn_id: &str) -> Vec<u64> {
    let undone = crate::workspace::undone_set(events);
    let mut out: Vec<u64> = visible(events)
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::ToolResult { turn, edit: Some(_), ok: true, .. } if turn == turn_id && !undone.contains(&e.seq) => Some(e.seq),
            _ => None,
        })
        .collect();
    out.reverse();
    out
}

/// Convert a Stage 2 message list into an equivalent log (one-time
/// migration on load). Each assistant message becomes its own settled turn.
pub fn from_legacy(messages: &[Message], at: f64) -> Vec<Event> {
    let mut events = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        if m.is_user() {
            append(&mut events, EventKind::user(m.id.clone(), m.content.clone()), at);
        } else {
            let turn = format!("t-legacy-{i}");
            append(
                &mut events,
                EventKind::TurnStart {
                    turn: turn.clone(),
                    model: m.model.clone().unwrap_or_else(|| crate::DEFAULT_MODEL.to_string()),
                    mode: ApprovalMode::Ask,
                    retry_of: None,
                    plan: false,
                },
                at,
            );
            let partial = m.status != "Done";
            append(
                &mut events,
                EventKind::AssistantMessage { turn: turn.clone(), step: 1, text: m.content.clone(), tool_calls: Vec::new(), partial, reasoning: String::new() },
                at,
            );
            let reason = m.error.clone().unwrap_or_else(|| "turn did not finish".to_string());
            let outcome = match m.status.as_str() {
                "Done" => Outcome::Done,
                "Cancelled" => Outcome::Cancelled,
                "Failed" => Outcome::Failed { reason },
                _ => Outcome::Interrupted { reason },
            };
            append(&mut events, EventKind::TurnEnd { turn, outcome }, at);
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::ToolCall;

    fn call(id: &str, name: &str, args: &str) -> ToolCall {
        ToolCall { id: id.into(), name: name.into(), arguments: args.into() }
    }

    fn start(log: &mut Vec<Event>, turn: &str, retry_of: Option<&str>) {
        append(
            log,
            EventKind::TurnStart { turn: turn.into(), model: "x-ai/grok-4.7".into(), mode: ApprovalMode::Ask, retry_of: retry_of.map(Into::into), plan: false },
            0.0,
        );
    }

    /// A 3-step turn: text + two tool cards + final text (DESIGN §8 bar 3).
    fn tool_turn() -> Vec<Event> {
        let mut log = Vec::new();
        append(&mut log, EventKind::UserMessage { images: vec![], id: "u1".into(), text: "make app".into() }, 0.0);
        start(&mut log, "t1", None);
        append(&mut log, EventKind::AssistantMessage { turn: "t1".into(), step: 1, text: "Writing.".into(), tool_calls: vec![call("c1", "write_file", r#"{"path":"a.txt","content":"x"}"#)], partial: false, reasoning: String::new() }, 0.0);
        append(&mut log, EventKind::ToolDecision { turn: "t1".into(), call_id: "c1".into(), allow: true, by: DecisionBy::User }, 0.0);
        append(&mut log, EventKind::ToolResult { turn: "t1".into(), call_id: "c1".into(), name: "write_file".into(), ok: true, output: "created a.txt".into(), edit: Some(FileEdit { path: "a.txt".into(), before: None, after: Some("x".into()) }) }, 0.0);
        append(&mut log, EventKind::AssistantMessage { turn: "t1".into(), step: 2, text: String::new(), tool_calls: vec![call("c2", "read_file", r#"{"path":"a.txt"}"#)], partial: false, reasoning: String::new() }, 0.0);
        append(&mut log, EventKind::ToolDecision { turn: "t1".into(), call_id: "c2".into(), allow: true, by: DecisionBy::Policy }, 0.0);
        append(&mut log, EventKind::ToolResult { turn: "t1".into(), call_id: "c2".into(), name: "read_file".into(), ok: true, output: "1  x".into(), edit: None }, 0.0);
        append(&mut log, EventKind::AssistantMessage { turn: "t1".into(), step: 3, text: "Done.".into(), tool_calls: vec![], partial: false, reasoning: String::new() }, 0.0);
        append(&mut log, EventKind::TurnEnd { turn: "t1".into(), outcome: Outcome::Done }, 0.0);
        log
    }

    #[test]
    fn seq_is_monotonic_and_serde_names_are_durable() {
        let log = tool_turn();
        for (i, e) in log.iter().enumerate() {
            assert_eq!(e.seq, i as u64 + 1);
        }
        let raw = serde_json::to_string(&log).unwrap();
        assert!(raw.contains("\"kind\":\"user/message\""));
        assert!(raw.contains("\"kind\":\"tool/result\""));
        let back: Vec<Event> = serde_json::from_str(&raw).unwrap();
        assert_eq!(back, log);
    }

    #[test]
    fn derive_messages_builds_openai_tool_history() {
        let msgs = derive_messages(&tool_turn());
        let roles: Vec<&str> = msgs.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, vec!["user", "assistant", "tool", "assistant", "tool", "assistant"]);
        assert_eq!(msgs[1].tool_calls[0].id, "c1");
        assert_eq!(msgs[2].tool_call_id.as_deref(), Some("c1"));
        assert_eq!(msgs[3].content.text, None, "tool-only step has null content");
        let json = serde_json::to_value(&msgs[3]).unwrap();
        assert!(json.get("content").unwrap().is_null());
        assert_eq!(json["tool_calls"][0]["type"], "function");
    }

    #[test]
    fn transcript_pairs_actions_with_observations() {
        let items = derive_transcript(&tool_turn());
        assert_eq!(items.len(), 2);
        let TranscriptItem::Turn(t) = &items[1] else { panic!() };
        assert_eq!(t.status, TurnStatus::Done);
        assert_eq!(t.steps, 3);
        assert_eq!(t.tool_count(), 2);
        let tools: Vec<&ToolView> = t.items.iter().filter_map(|i| if let StepItem::Tool(v) = i { Some(v) } else { None }).collect();
        assert_eq!(tools[0].call.name, "write_file");
        assert_eq!(tools[0].decision, Some((true, DecisionBy::User)));
        assert!(tools[0].result.as_ref().unwrap().edit.is_some());
        assert_eq!(tools[1].result.as_ref().unwrap().output, "1  x");
    }

    #[test]
    fn retry_appends_and_hides_the_failed_attempt() {
        let mut log = Vec::new();
        append(&mut log, EventKind::UserMessage { images: vec![], id: "u1".into(), text: "hi".into() }, 0.0);
        start(&mut log, "t1", None);
        append(&mut log, EventKind::AssistantMessage { turn: "t1".into(), step: 1, text: "par".into(), tool_calls: vec![], partial: true, reasoning: String::new() }, 0.0);
        append(&mut log, EventKind::TurnEnd { turn: "t1".into(), outcome: Outcome::Interrupted { reason: "drop".into() } }, 0.0);
        assert_eq!(retryable_turn(&log).as_deref(), Some("t1"));
        let before = log.len();
        start(&mut log, "t2", Some("t1"));
        append(&mut log, EventKind::AssistantMessage { turn: "t2".into(), step: 1, text: "hello".into(), tool_calls: vec![], partial: false, reasoning: String::new() }, 0.0);
        append(&mut log, EventKind::TurnEnd { turn: "t2".into(), outcome: Outcome::Done }, 0.0);
        assert_eq!(log.len(), before + 3, "append-only: nothing removed");
        let msgs = derive_messages(&log);
        assert_eq!(msgs.iter().filter(|m| m.role == "user").count(), 1, "user event not duplicated");
        assert_eq!(msgs.last().unwrap().content.as_deref(), Some("hello"));
        assert!(!msgs.iter().any(|m| m.content.as_deref() == Some("par")), "retried attempt adds no history");
        let items = derive_transcript(&log);
        assert_eq!(items.len(), 2, "user + the retry turn only");
        assert_eq!(retryable_turn(&log), None);
    }

    #[test]
    fn failed_turns_add_no_history_and_cancelled_partial_is_kept() {
        let mut log = Vec::new();
        append(&mut log, EventKind::UserMessage { images: vec![], id: "u1".into(), text: "a".into() }, 0.0);
        start(&mut log, "t1", None);
        append(&mut log, EventKind::TurnEnd { turn: "t1".into(), outcome: Outcome::Failed { reason: "401".into() } }, 0.0);
        append(&mut log, EventKind::UserMessage { images: vec![], id: "u2".into(), text: "b".into() }, 0.0);
        start(&mut log, "t2", None);
        append(&mut log, EventKind::AssistantMessage { turn: "t2".into(), step: 1, text: "half".into(), tool_calls: vec![call("cx", "write_file", "{}")], partial: true, reasoning: String::new() }, 0.0);
        append(&mut log, EventKind::TurnEnd { turn: "t2".into(), outcome: Outcome::Cancelled }, 0.0);
        let msgs = derive_messages(&log);
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[2].content.as_deref(), Some("half"));
        assert!(msgs[2].tool_calls.is_empty(), "partial steps never carry calls");
    }

    #[test]
    fn unanswered_tool_calls_are_dropped_from_history() {
        let mut log = Vec::new();
        append(&mut log, EventKind::UserMessage { images: vec![], id: "u1".into(), text: "a".into() }, 0.0);
        start(&mut log, "t1", None);
        append(&mut log, EventKind::AssistantMessage { turn: "t1".into(), step: 1, text: String::new(), tool_calls: vec![call("c1", "write_file", "{}")], partial: false, reasoning: String::new() }, 0.0);
        append(&mut log, EventKind::TurnEnd { turn: "t1".into(), outcome: Outcome::Cancelled }, 0.0);
        assert_eq!(derive_messages(&log).len(), 1);
    }

    #[test]
    fn pause_resume_keeps_the_turn() {
        let mut log = Vec::new();
        append(&mut log, EventKind::UserMessage { images: vec![], id: "u1".into(), text: "story".into() }, 0.0);
        start(&mut log, "t1", None);
        append(&mut log, EventKind::AssistantMessage { turn: "t1".into(), step: 1, text: "Once upon".into(), tool_calls: vec![], partial: true, reasoning: String::new() }, 0.0);
        append(&mut log, EventKind::TurnPause { turn: "t1".into(), reason: "you paused".into() }, 0.0);
        let open = open_turn(&log).unwrap();
        assert!(open.paused);
        let TranscriptItem::Turn(t) = &derive_transcript(&log)[1] else { panic!() };
        assert!(matches!(t.status, TurnStatus::Paused { .. }));
        append(&mut log, EventKind::TurnResume { turn: "t1".into() }, 0.0);
        assert!(!open_turn(&log).unwrap().paused);
        let msgs = derive_messages(&log);
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[1].content.as_deref(), Some("Once upon"));
        assert_eq!(msgs[2].content.as_deref(), Some(RESUME_NOTE));
        append(&mut log, EventKind::AssistantMessage { turn: "t1".into(), step: 1, text: " a time.".into(), tool_calls: vec![], partial: false, reasoning: String::new() }, 0.0);
        append(&mut log, EventKind::TurnEnd { turn: "t1".into(), outcome: Outcome::Done }, 0.0);
        let items = derive_transcript(&log);
        let TranscriptItem::Turn(t) = &items[1] else { panic!() };
        assert_eq!(t.items, vec![StepItem::Text { seq: 3, text: "Once upon a time.".into() }], "one flowing reply");
        assert_eq!(open_turn(&log), None);
        assert_eq!(derive_messages(&log).iter().filter(|m| m.role == "user" && m.content.as_deref() == Some("story")).count(), 1);
    }

    #[test]
    fn undo_is_an_event_and_tells_the_model() {
        let mut log = tool_turn();
        let edit_seq = log.iter().find(|e| matches!(&e.kind, EventKind::ToolResult { edit: Some(_), .. })).unwrap().seq;
        append(&mut log, EventKind::EditUndo { edit_seq }, 0.0);
        let msgs = derive_messages(&log);
        assert!(msgs.last().unwrap().content.as_deref().unwrap().contains("undid your last edit to a.txt"));
        let items = derive_transcript(&log);
        assert!(matches!(items.last(), Some(TranscriptItem::Note { .. })));
        let TranscriptItem::Turn(t) = &items[1] else { panic!() };
        let StepItem::Tool(v) = &t.items[1] else { panic!() };
        assert!(v.result.as_ref().unwrap().undone);
    }

    #[test]
    fn legacy_messages_migrate_to_events() {
        let mut a = Message::assistant("m2".into(), "x-ai/grok-4.7".into());
        a.content = "hello".into();
        a.status = "Done".into();
        let mut b = Message::assistant("m4".into(), "x-ai/grok-4.7".into());
        b.content = "part".into();
        b.status = "Streaming".into();
        let msgs = vec![Message::user("m1".into(), "hi".into()), a, Message::user("m3".into(), "more".into()), b];
        let log = from_legacy(&msgs, 1.0);
        let derived = derive_messages(&log);
        assert_eq!(derived.iter().map(|m| m.content.text.clone().unwrap()).collect::<Vec<_>>(), vec!["hi", "hello", "more", "part"]);
        let items = derive_transcript(&log);
        let TranscriptItem::Turn(t) = &items[3] else { panic!() };
        assert!(matches!(t.status, TurnStatus::Interrupted { .. }));
        assert_eq!(open_turn(&log), None);
    }

    #[test]
    fn regenerate_targets_latest_done_turn_and_reverts_its_edits() {
        let mut log = tool_turn();
        assert_eq!(regenerable_turn(&log).as_deref(), Some("t1"));
        assert_eq!(retryable_turn(&log), None, "Done is regenerate, not retry");
        let edits = turn_live_edits(&log, "t1");
        assert_eq!(edits, vec![5], "only the write, not the read");
        for seq in &edits {
            assert!(crate::workspace::can_undo(&log, *seq));
            append(&mut log, EventKind::EditUndo { edit_seq: *seq }, 0.0);
        }
        assert!(crate::workspace::Workspace::derive(&log).files.is_empty(), "workspace back to pre-turn");
        let users_before = log.iter().filter(|e| matches!(e.kind, EventKind::UserMessage { .. })).count();
        start(&mut log, "t2", Some("t1"));
        let users_after = log.iter().filter(|e| matches!(e.kind, EventKind::UserMessage { .. })).count();
        assert_eq!(users_before, users_after, "no duplicate user event");
        let msgs = derive_messages(&log);
        let roles: Vec<&str> = msgs.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, vec!["user"], "old turn and its undo note are hidden from the model");
        // A later user message makes it no longer regenerable.
        append(&mut log, EventKind::TurnEnd { turn: "t2".into(), outcome: Outcome::Done }, 0.0);
        assert_eq!(regenerable_turn(&log).as_deref(), Some("t2"));
        append(&mut log, EventKind::UserMessage { images: vec![], id: "u2".into(), text: "more".into() }, 0.0);
        assert_eq!(regenerable_turn(&log), None);
    }

    fn says(log: &mut Vec<Event>, id: &str) -> u64 {
        append(log, EventKind::user(id.into(), format!("say {id}")), 0.0)
    }

    #[test]
    fn rewind_sets_messages_edits_and_undos_aside() {
        use crate::workspace::{can_undo, Workspace};
        let mut log = Vec::new();
        says(&mut log, "a");
        let keep = append(&mut log, EventKind::WorkspaceEdit { edit: FileEdit { path: "f".into(), before: None, after: Some("1".into()) } }, 0.0);
        let from = says(&mut log, "b");
        append(&mut log, EventKind::WorkspaceEdit { edit: FileEdit { path: "g".into(), before: None, after: Some("2".into()) } }, 0.0);
        append(&mut log, EventKind::EditUndo { edit_seq: keep }, 0.0);
        assert!(Workspace::derive(&log).get("f").is_none());
        append(&mut log, EventKind::Rewind { to_seq: from }, 0.0);
        says(&mut log, "c");
        let ws = Workspace::derive(&log);
        assert!(ws.get("f").is_some() && ws.get("g").is_none(), "files are back where they were");
        assert!(can_undo(&log, keep));
        let texts: Vec<_> = derive_messages(&log).into_iter().filter_map(|m| m.content.text).filter(|t| t.starts_with("say")).collect();
        assert_eq!(texts, vec!["say a", "say c"]);
        let items = derive_transcript(&log);
        assert!(items.iter().any(|i| matches!(i, TranscriptItem::SetAside { count: 1, to_seq, .. } if *to_seq == from)));
        // Going further back swallows the first marker.
        append(&mut log, EventKind::Rewind { to_seq: 1 }, 0.0);
        says(&mut log, "d");
        let asides = derive_transcript(&log).iter().filter(|i| matches!(i, TranscriptItem::SetAside { .. })).count();
        assert_eq!(asides, 1);
        let seqs: Vec<u64> = derive_transcript(&log).iter().map(|i| i.seq()).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]), "keys increase: {seqs:?}");
    }

    #[test]
    fn steering_usage_and_fallback_show_on_the_turn() {
        let mut log = Vec::new();
        says(&mut log, "a");
        start(&mut log, "t", None);
        append(&mut log, EventKind::Usage { turn: "t".into(), step: 1, usage: Usage { prompt: 10, completion: 5, cost: 0.5, ms: 1000.0, ..Default::default() } }, 0.0);
        append(&mut log, EventKind::Usage { turn: "t".into(), step: 2, usage: Usage { prompt: 20, completion: 5, cost: 0.25, ms: 1000.0, ..Default::default() } }, 0.0);
        append(&mut log, EventKind::Fallback { turn: "t".into(), from: "m".into(), to: "n".into(), reason: "busy".into() }, 0.0);
        append(&mut log, EventKind::Steer { turn: "t".into(), id: "s".into(), text: "say also this".into() }, 0.0);
        let items = derive_transcript(&log);
        let TranscriptItem::Turn(t) = &items[1] else { panic!() };
        assert_eq!((t.usage.prompt, t.usage.cost, t.model.as_str()), (30, 0.75, "n"));
        assert_eq!(derive_messages(&log).last().unwrap().content.text.as_deref(), Some("say also this"));
        assert!(retryable_turn(&log).is_none() && open_turn(&log).is_some(), "steering does not end the turn");
    }

    #[test]
    fn pictures_go_out_as_parts() {
        let mut log = Vec::new();
        append(&mut log, EventKind::UserMessage { id: "u".into(), text: "what is this".into(), images: vec!["data:image/png;base64,AA".into()] }, 0.0);
        let v = serde_json::to_value(derive_messages(&log)).unwrap();
        assert_eq!(v[0]["content"][0]["text"], "what is this");
        assert_eq!(v[0]["content"][1]["image_url"]["url"], "data:image/png;base64,AA");
        says(&mut log, "plain");
        assert_eq!(serde_json::to_value(derive_messages(&log)).unwrap()[1]["content"], "say plain");
    }
}
