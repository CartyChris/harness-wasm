//! Shared app state (one Copy context passed down from the root).

use crate::storage::{self, Boot, Prefs, NEW_CHAT_TITLE};
use harness_core::context::{assemble_with, Options};
use harness_core::events::{derive_transcript, open_turn, regenerable_turn, retryable_turn, Event, EventKind, TranscriptItem, Usage};
use harness_core::live::LiveDoc;
use harness_core::permissions::{ApprovalMode, Rules};
use harness_core::sse::ModelInfo;
use harness_core::tools::{latest_plan, PlanItem, ToolCall};
use harness_core::workspace::{edit_of, undone_set, Workspace};
use harness_core::{Session, Settings};
use leptos::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// What the live (in-memory) part of the open turn is doing right now.
#[derive(Clone, PartialEq)]
pub enum Phase {
    /// Streaming a model step.
    Streaming,
    /// Waiting for the user to Allow / Deny this call.
    Approval(ToolCall),
    /// Waiting for the user to answer this `ask_user` call.
    Question(ToolCall),
    /// Executing a browser-side tool.
    Running(String),
    /// Summing up older messages before the turn starts.
    Compacting,
}

/// The in-flight part of a turn. Settled data lives in the session log; this
/// holds only what is not durable yet. It changes a few times per step: the
/// text itself streams through `AppCtx::stream`, so a token never wakes the
/// parts of the screen that only ask whether something is running.
#[derive(Clone)]
pub struct LiveTurn {
    pub session_id: String,
    pub turn: String,
    pub step: u32,
    pub phase: Phase,
    pub abort: Option<web_sys::AbortController>,
    /// Set by Pause before aborting so the driver settles as Paused, not
    /// Cancelled.
    pub pause_requested: bool,
}

/// The text being streamed, as finished pieces plus a growing tail.
#[derive(Clone, Copy)]
pub struct Stream {
    pub parts: RwSignal<Vec<ArcRwSignal<String>>>,
    pub thinking: RwSignal<String>,
    /// Name of the tool call being written and how much of it there is.
    pub tool: RwSignal<Option<(String, usize)>>,
    /// "Busy upstream, trying again in 3 s".
    pub note: RwSignal<Option<String>>,
}

impl Stream {
    fn new() -> Self {
        Stream { parts: RwSignal::new(Vec::new()), thinking: RwSignal::new(String::new()), tool: RwSignal::new(None), note: RwSignal::new(None) }
    }

    pub fn clear(&self) {
        self.parts.set(Vec::new());
        self.thinking.set(String::new());
        self.tool.set(None);
        self.note.set(None);
    }

    /// Show what changed in `doc` since the last call; `from` is the first
    /// part that did.
    pub fn show(&self, doc: &LiveDoc, from: usize) {
        let have = self.parts.with_untracked(|p| {
            for (i, sig) in p.iter().enumerate().skip(from) {
                if let Some(text) = doc.parts().get(i) {
                    sig.set(text.clone());
                }
            }
            p.len()
        });
        if doc.parts().len() > have {
            self.parts.update(|p| p.extend(doc.parts()[have..].iter().map(|t| ArcRwSignal::new(t.clone()))));
        }
    }
}

/// An artifact opened in the bottom sheet. Model HTML renders only inside a
/// sandboxed iframe in the sheet, never in the parent document.
#[derive(Clone, PartialEq)]
pub enum Artifact {
    Code { lang: String, body: String },
    Html { title: String, body: String },
}

/// Tabs of the workspace sheet.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FilesTab {
    Files,
    Changes,
}

pub type Transcript = Arc<Vec<Arc<TranscriptItem>>>;

/// Items shown before "Show earlier messages".
pub const WINDOW: usize = 40;

#[derive(Clone, Copy)]
pub struct AppCtx {
    pub sessions: RwSignal<Vec<Session>>,
    pub current_id: RwSignal<String>,
    pub settings: RwSignal<Settings>,
    /// Locked model: what every request sends.
    pub model: RwSignal<String>,
    /// codex-style approval mode.
    pub mode: RwSignal<ApprovalMode>,
    /// opencode-style per-tool rules.
    pub rules: RwSignal<Rules>,
    pub tools_enabled: RwSignal<bool>,
    /// The next turn plans first and changes nothing.
    pub plan_mode: RwSignal<bool>,
    pub prefs: RwSignal<Prefs>,
    pub live: RwSignal<Option<LiveTurn>>,
    pub stream: Stream,
    /// Messages sent while a turn runs, as (session, text).
    pub queue: RwSignal<Vec<(String, String)>>,
    /// Turn for which the user said yes to every change.
    pub turn_allow: RwSignal<Option<String>>,
    /// Editing an earlier message: its seq.
    pub editing: RwSignal<Option<u64>>,
    /// Pictures waiting to be sent (`data:` URLs).
    pub pictures: RwSignal<Vec<Arc<str>>>,
    pub drawer_open: RwSignal<bool>,
    pub settings_open: RwSignal<bool>,
    pub context_open: RwSignal<bool>,
    pub log_open: RwSignal<bool>,
    pub mode_menu_open: RwSignal<bool>,
    pub files_open: RwSignal<Option<FilesTab>>,
    pub palette_open: RwSignal<bool>,
    pub help_open: RwSignal<bool>,
    /// What the palette opens with.
    pub palette_query: RwSignal<String>,
    /// Section the settings sheet opens at.
    pub settings_at: RwSignal<Option<&'static str>>,
    pub artifact: RwSignal<Option<Artifact>>,
    pub storage_error: RwSignal<Option<String>>,
    /// Boot notes (migration notice, reload recovery, storage read failures).
    pub notes: RwSignal<Vec<String>>,
    pub draft: RwSignal<String>,
    pub drafts: RwSignal<HashMap<String, String>>,
    /// Expanded timeline cards, by tool-call id.
    pub expanded: RwSignal<BTreeSet<String>>,
    /// Thread is scrolled to (near) the bottom: new tokens keep it there.
    pub pinned: RwSignal<bool>,
    /// How many of the newest items are in the page.
    pub window: RwSignal<usize>,
    /// Scroll to the item that holds this event once it is there.
    pub jump: RwSignal<Option<u64>>,
    /// Short confirmation ("Copied") shown over the composer, with an
    /// optional Undo.
    pub toast: RwSignal<Option<Toast>>,
    /// The live model list, once loaded.
    pub models: RwSignal<Option<Arc<Vec<ModelInfo>>>>,
    /// Wide enough for the chat list beside the chat.
    pub wide: RwSignal<bool>,
    /// Wide enough for a preview beside the chat as well.
    pub extra_wide: RwSignal<bool>,
    pub transcript: Memo<Transcript>,
    /// Facts about the open chat that many parts of the screen ask for.
    pub facts: Memo<Facts>,
}

#[derive(Clone)]
pub struct Toast {
    pub text: String,
    /// Not a `Callback`: those end with the row that made them.
    pub undo: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[derive(Clone, PartialEq, Default)]
pub struct Facts {
    pub events: usize,
    pub tokens: usize,
    pub paused: bool,
    pub retryable: Option<String>,
    pub regenerable: Option<String>,
    /// Edits that Undo can take back: the newest live edit of each file.
    pub undoable: BTreeSet<u64>,
    pub files: usize,
    pub plan: Option<Vec<PlanItem>>,
    pub usage: Usage,
    pub last_turn: Option<String>,
}

fn facts_of(s: &Session, files: usize, tokens: usize) -> Facts {
    let undone = undone_set(&s.events);
    let mut newest: BTreeMap<&str, u64> = BTreeMap::new();
    for e in harness_core::events::visible(&s.events) {
        if let Some(edit) = edit_of(e).filter(|_| !undone.contains(&e.seq)) {
            newest.insert(edit.path.as_str(), e.seq);
        }
    }
    let mut usage = Usage::default();
    for e in &s.events {
        if let EventKind::Usage { usage: u, .. } = &e.kind {
            usage.add(u);
        }
    }
    Facts {
        events: s.events.len(),
        tokens,
        paused: open_turn(&s.events).is_some_and(|o| o.paused),
        retryable: retryable_turn(&s.events),
        regenerable: regenerable_turn(&s.events),
        undoable: newest.into_values().collect(),
        files,
        plan: latest_plan(&s.events),
        usage,
        last_turn: s.events.iter().rev().find_map(|e| match &e.kind {
            EventKind::TurnStart { turn, .. } => Some(turn.clone()),
            _ => None,
        }),
    }
}

impl AppCtx {
    pub fn new(boot: Boot) -> Self {
        let mut sessions = boot.sessions;
        if sessions.is_empty() {
            sessions.push(Session::new(storage::uid("s"), NEW_CHAT_TITLE.to_string(), storage::now_ms()));
        }
        let first = sessions[0].id.clone();
        let draft = boot.drafts.get(&first).cloned().unwrap_or_default();
        let sessions = RwSignal::new(sessions);
        let current_id = RwSignal::new(first);
        let prefs = RwSignal::new(boot.prefs);
        let plan_mode = RwSignal::new(boot.plan);
        let tools_enabled = RwSignal::new(boot.tools_enabled);
        let transcript = Memo::new(move |_| {
            let id = current_id.get();
            sessions.with(|all| {
                let items = all.iter().find(|s| s.id == id).map(|s| derive_transcript(&s.events)).unwrap_or_default();
                Arc::new(items.into_iter().map(Arc::new).collect::<Vec<_>>())
            })
        });
        let facts = Memo::new(move |_| {
            let id = current_id.get();
            let (plan, tools) = (plan_mode.get(), tools_enabled.get());
            prefs.with(|p| {
                sessions.with(|all| {
                    let Some(s) = all.iter().find(|s| s.id == id) else { return Facts::default() };
                    let o = Options { instructions: &p.instructions, plan, tools };
                    let ws = Workspace::derive(&s.events);
                    facts_of(s, ws.files.len(), assemble_with(&s.events, &ws, p.budget, o).est_tokens)
                })
            })
        });
        Self {
            sessions,
            current_id,
            settings: RwSignal::new(boot.settings),
            model: RwSignal::new(boot.model),
            mode: RwSignal::new(boot.mode),
            rules: RwSignal::new(boot.rules),
            tools_enabled,
            plan_mode,
            prefs,
            live: RwSignal::new(None),
            stream: Stream::new(),
            queue: RwSignal::new(Vec::new()),
            turn_allow: RwSignal::new(None),
            editing: RwSignal::new(None),
            pictures: RwSignal::new(Vec::new()),
            drawer_open: RwSignal::new(false),
            settings_open: RwSignal::new(false),
            context_open: RwSignal::new(false),
            log_open: RwSignal::new(false),
            mode_menu_open: RwSignal::new(false),
            files_open: RwSignal::new(None),
            palette_open: RwSignal::new(false),
            help_open: RwSignal::new(false),
            palette_query: RwSignal::new(String::new()),
            settings_at: RwSignal::new(None),
            artifact: RwSignal::new(None),
            storage_error: RwSignal::new(boot.storage_error),
            notes: RwSignal::new(boot.notes),
            draft: RwSignal::new(draft),
            drafts: RwSignal::new(boot.drafts),
            expanded: RwSignal::new(BTreeSet::new()),
            pinned: RwSignal::new(true),
            window: RwSignal::new(WINDOW),
            jump: RwSignal::new(None),
            toast: RwSignal::new(None),
            models: RwSignal::new(None),
            wide: RwSignal::new(false),
            extra_wide: RwSignal::new(false),
            transcript,
            facts,
        }
    }

    /// Reactive: reads the settings signal so the banner clears as soon as
    /// the user connects.
    pub fn connected_hint_needed(&self) -> bool {
        self.settings.with(|s| s.base_url.trim().is_empty() && s.token.is_empty())
    }

    /// True while a turn is live (streaming, asking, or running a tool).
    pub fn busy(&self) -> bool {
        self.live.with(|l| l.is_some())
    }

    pub fn busy_untracked(&self) -> bool {
        self.live.with_untracked(|l| l.is_some())
    }

    pub fn set_prefs(&self, f: impl FnOnce(&mut Prefs)) {
        self.prefs.update(f);
        storage::save_prefs(&self.prefs.get_untracked(), self);
    }

    /// Dialogs that cover the page right now.
    pub fn dialogs_open(&self) -> u32 {
        let open = [
            self.drawer_open.get(),
            self.settings_open.get(),
            self.context_open.get(),
            self.log_open.get(),
            self.files_open.get().is_some(),
            self.palette_open.get(),
            self.help_open.get(),
            self.artifact.with(|a| a.is_some()) && !self.extra_wide.get(),
        ];
        open.iter().filter(|o| **o).count() as u32
    }

    /// Close whatever is on top. False when nothing was open.
    pub fn close_top(&self) -> bool {
        for s in [self.help_open, self.palette_open, self.mode_menu_open] {
            if s.get_untracked() {
                s.set(false);
                return true;
            }
        }
        if self.artifact.with_untracked(|a| a.is_some()) {
            self.artifact.set(None);
            return true;
        }
        if self.files_open.get_untracked().is_some() {
            self.files_open.set(None);
            return true;
        }
        for s in [self.log_open, self.context_open, self.settings_open, self.drawer_open] {
            if s.get_untracked() {
                s.set(false);
                return true;
            }
        }
        if self.editing.get_untracked().is_some() {
            self.editing.set(None);
            self.draft.set(String::new());
            return true;
        }
        false
    }
}

/// Read the open chat without copying it. Reactive.
pub fn with_current<T>(ctx: &AppCtx, f: impl FnOnce(&Session) -> T) -> Option<T> {
    let id = ctx.current_id.get();
    ctx.sessions.with(|all| all.iter().find(|s| s.id == id).map(f))
}

pub fn current_session(ctx: &AppCtx) -> Session {
    with_current(ctx, Session::clone).unwrap_or_else(|| Session::new(ctx.current_id.get_untracked(), NEW_CHAT_TITLE.to_string(), storage::now_ms()))
}

/// Read one chat's log without copying it. Not reactive.
pub fn with_events<T: Default>(ctx: &AppCtx, session_id: &str, f: impl FnOnce(&[Event]) -> T) -> T {
    ctx.sessions.with_untracked(|all| all.iter().find(|s| s.id == session_id).map(|s| f(&s.events)).unwrap_or_default())
}

pub fn with_session(ctx: &AppCtx, session_id: &str, f: impl FnOnce(&mut Session)) {
    ctx.sessions.update(|sessions| {
        if let Some(session) = sessions.iter_mut().find(|s| s.id == session_id) {
            f(session);
            session.updated_at = storage::now_ms();
        }
    });
}

/// Append one durable event and persist. The only write path into a log.
pub fn append_event(ctx: &AppCtx, session_id: &str, kind: EventKind) -> u64 {
    let mut seq = 0;
    with_session(ctx, session_id, |session| {
        seq = session.append(kind, storage::now_ms());
    });
    storage::save_sessions(ctx);
    seq
}

/// Show another chat: its own unsent text comes back with it.
pub fn open_chat(ctx: &AppCtx, id: &str) {
    if ctx.current_id.get_untracked() == id {
        return;
    }
    keep_draft(ctx);
    ctx.editing.set(None);
    ctx.window.set(WINDOW);
    ctx.current_id.set(id.to_string());
    ctx.draft.set(ctx.drafts.with_untracked(|d| d.get(id).cloned()).unwrap_or_default());
    ctx.pinned.set(true);
}

/// Take a chat off the list; if it was open, another one opens. Returns where
/// it was and the chat itself. Does not save.
pub fn drop_chat(ctx: &AppCtx, id: &str) -> Option<(usize, Session)> {
    let at = ctx.sessions.with_untracked(|s| s.iter().position(|s| s.id == id))?;
    let mut gone = None;
    ctx.sessions.update(|all| gone = Some(all.remove(at)));
    if ctx.current_id.get_untracked() == id {
        let next = ctx.sessions.with_untracked(|s| s.first().map(|s| s.id.clone())).unwrap_or_else(|| {
            let fresh = Session::new(storage::uid("s"), NEW_CHAT_TITLE.to_string(), storage::now_ms());
            let id = fresh.id.clone();
            ctx.sessions.update(|s| s.push(fresh));
            id
        });
        open_chat(ctx, &next);
    }
    gone.map(|g| (at, g))
}

/// Remember the unsent text of the open chat.
pub fn keep_draft(ctx: &AppCtx) {
    let id = ctx.current_id.get_untracked();
    let text = if ctx.editing.get_untracked().is_some() { String::new() } else { ctx.draft.get_untracked() };
    let changed = ctx.drafts.with_untracked(|d| d.get(&id).map(String::as_str).unwrap_or("") != text);
    if changed {
        ctx.drafts.update(|d| {
            if text.trim().is_empty() {
                d.remove(&id);
            } else {
                d.insert(id, text);
            }
        });
        ctx.drafts.with_untracked(storage::save_drafts);
    }
}

/// Show a toast for ~1.6 s (a newer toast replaces an older one).
pub fn show_toast(ctx: &AppCtx, msg: &str) {
    toast_for(ctx, Toast { text: msg.to_string(), undo: None }, 1600);
}

/// A toast that offers to take the step back; it stays longer.
pub fn show_undo(ctx: &AppCtx, msg: &str, undo: impl Fn() + Send + Sync + 'static) {
    toast_for(ctx, Toast { text: msg.to_string(), undo: Some(Arc::new(undo)) }, 7000);
}

fn toast_for(ctx: &AppCtx, toast: Toast, ms: i32) {
    thread_local!(static LAST: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
    let n = LAST.get().wrapping_add(1);
    LAST.set(n);
    let slot = ctx.toast;
    slot.set(Some(toast));
    wasm_bindgen_futures::spawn_local(async move {
        crate::kit::sleep(ms).await;
        if LAST.get() == n {
            slot.set(None);
        }
    });
}
