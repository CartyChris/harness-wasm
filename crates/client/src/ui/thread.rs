//! Thread: the transcript derived from the session's append-only log, plus
//! the live (not yet durable) tail of the open turn. Assistant text renders
//! through the safe Markdown AST only — no `innerHTML`, ever (DESIGN.md §6).
//!
//! Every item, and every step inside a turn, has its own memo: an event
//! redraws only the piece it belongs to.

use crate::agent;
use crate::js;
use crate::state::{with_events, AppCtx, Phase, WINDOW};
use crate::ui::actions::set_plan;
use crate::ui::md::render_markdown;
use crate::ui::parts::{money, plural, short_model, short_tokens};
use crate::ui::timeline::{diff_card, tool_card};
use harness_core::events::{turn_live_edits, StepItem, TranscriptItem, TurnStatus, TurnView, Usage};
use leptos::prelude::*;
use std::sync::Arc;

const SUGGESTIONS: [(&str, &str); 4] = [
    ("Build a tip calculator", "Build a single-file HTML tip calculator in the workspace (index.html), then summarize it."),
    ("Write a Rust function", "Write src/lib.rs with a function that checks if a string is a palindrome, plus a unit test."),
    ("Explain this harness", "In a few bullets: what can you do in this harness, and how do approvals and undo work?"),
    ("Plan a weekend trip", "Give me a short 2-day plan for a weekend in Montreal, as a table."),
];

type Item = Memo<Option<Arc<TranscriptItem>>>;

fn turn_of<T>(item: Item, f: impl FnOnce(&TurnView) -> T) -> Option<T> {
    item.with(|i| match i.as_deref() {
        Some(TranscriptItem::Turn(t)) => Some(f(t)),
        _ => None,
    })
}

#[component]
pub fn Thread(ctx: AppCtx) -> impl IntoView {
    let skipped = Memo::new(move |_| ctx.transcript.with(|t| t.len()).saturating_sub(ctx.window.get()));
    // Keyed by chat and event, so the same number in another chat is not
    // taken for the same message.
    let keys = Memo::new(move |_| {
        let chat = ctx.current_id.get();
        let skip = skipped.get();
        ctx.transcript.with(|t| t.iter().skip(skip).map(|i| (chat.clone(), i.seq())).collect::<Vec<_>>())
    });
    let empty = move || ctx.transcript.with(|t| t.is_empty()) && !ctx.busy();
    let unanswered = move || !ctx.busy() && ctx.transcript.with(|t| matches!(t.last().map(|i| &**i), Some(TranscriptItem::User { .. })));
    let on_scroll = move |_| {
        let pinned = js::thread_distance_from_bottom() < 96;
        if ctx.pinned.get_untracked() != pinned {
            ctx.pinned.set(pinned);
        }
    };
    let earlier = move |_| {
        let from_bottom = js::thread_from_bottom();
        ctx.window.update(|w| *w += WINDOW);
        js::keep_thread_at(from_bottom);
    };
    // A search hit: make sure its message is in the page, then go there.
    Effect::new(move |_| {
        let Some(seq) = ctx.jump.get() else { return };
        ctx.jump.set(None);
        let at = ctx.transcript.with_untracked(|t| t.iter().rposition(|i| i.seq() <= seq).map(|i| (t.len() - i, t[i].seq())));
        if let Some((from_end, seq)) = at {
            ctx.window.update(|w| *w = (*w).max(from_end + 4));
            js::show_message(seq);
        }
    });

    view! {
        <main class="thread" id="thread" on:scroll=on_scroll tabindex="-1">
            <div class="thread-inner">
                {move || {
                    let n = skipped.get();
                    (n > 0).then(|| view! { <button class="mini-btn earlier-btn" on:click=earlier>{format!("Show earlier messages ({n})")}</button> })
                }}
                <For each=move || keys.get() key=|k| k.clone() let(key)>
                    <ItemView ctx=ctx seq=key.1 />
                </For>
                // Summing up happens before its turn exists.
                {move || ctx.live.with(|l| l.as_ref().is_some_and(|l| l.phase == Phase::Compacting && ctx.current_id.with(|c| *c == l.session_id))).then(|| view! {
                    <div class="live-status" role="status">{typing()}<span class="live-label">"Summing up older messages…"</span></div>
                })}
                {move || unanswered().then(|| view! {
                    <button class="mini-btn answer-btn" on:click=move |_| agent::answer_last(&ctx)>"Get a reply"</button>
                })}
            </div>
            <Show when=empty>
                <EmptyState ctx=ctx />
            </Show>
        </main>
    }
}

fn typing() -> impl IntoView {
    view! { <span class="typing" aria-hidden="true"><span></span><span></span><span></span></span> }
}

#[component]
fn EmptyState(ctx: AppCtx) -> impl IntoView {
    let chips = SUGGESTIONS
        .iter()
        .map(|(label, prompt)| {
            view! {
                <button class="suggest" on:click=move |_| agent::send(&ctx, prompt.to_string())>
                    <span class="suggest-label">{*label}</span>
                    <span class="suggest-arrow" aria-hidden="true">"↗"</span>
                </button>
            }
        })
        .collect_view();
    view! {
        <div class="empty-state">
            <div class="empty-mark" aria-hidden="true"><span></span></div>
            <p class="empty-title">"What should we build?"</p>
            <p class="empty-hint">"Streams through your proxy. Tools run in a workspace on this device — you approve every write."</p>
            <div class="suggest-list">{chips}</div>
            <p class="empty-tip">"Type / for commands"</p>
        </div>
    }
}

#[component]
fn ItemView(ctx: AppCtx, seq: u64) -> impl IntoView {
    let item: Item = Memo::new(move |_| ctx.transcript.with(|t| t.iter().find(|i| i.seq() == seq).cloned()));
    if item.with_untracked(|i| matches!(i.as_deref(), Some(TranscriptItem::Turn(_)))) {
        return turn_view(ctx, seq, item);
    }
    (move || {
        item.get().map(|it| match &*it {
            TranscriptItem::User { text, images, .. } => user_view(ctx, seq, text.clone(), images.clone()),
            TranscriptItem::Note { text, .. } => view! {
                <div class="note" role="status" data-seq=seq><span class="note-glyph" aria-hidden="true">"↶"</span>{text.clone()}</div>
            }
            .into_any(),
            TranscriptItem::Edit { edit, undone, .. } => view! {
                <div class="by-hand" data-seq=seq><div class="by-hand-label">"You changed a file"</div>{diff_card(ctx, seq, *undone, edit.clone())}</div>
            }
            .into_any(),
            TranscriptItem::Summary { text, .. } => view! {
                <details class="summary-card" data-seq=seq>
                    <summary>"Older messages summed up to free room"</summary>
                    <p class="field-hint">"The model reads this summary in their place. The messages above stay in the chat."</p>
                    {render_markdown(ctx, text)}
                </details>
            }
            .into_any(),
            TranscriptItem::SetAside { count, .. } => view! {
                <div class="note set-aside" data-seq=seq>
                    <span>{format!("{} set aside by your edit", plural(*count, "message"))}</span>
                    <button class="mini-btn" on:click=move |_| agent::open_set_aside(&ctx, seq)>"Open as a chat"</button>
                </div>
            }
            .into_any(),
            TranscriptItem::Turn(_) => ().into_any(),
        })
    })
    .into_any()
}

fn user_view(ctx: AppCtx, seq: u64, text: String, images: Vec<Arc<str>>) -> AnyView {
    let open = RwSignal::new(false);
    let editing = move || ctx.editing.get() == Some(seq);
    let pictures = (!images.is_empty()).then(|| {
        let imgs = images.iter().map(|src| view! { <img src=src.to_string() alt="Attached picture" /> }).collect_view();
        view! { <div class="pictures">{imgs}</div> }
    });
    let copy = text.clone();
    view! {
        <article class="msg msg-user" data-seq=seq class:is-open=move || open.get() class:is-editing=editing>
            {pictures}
            {(!text.is_empty()).then(|| view! { <div class="bubble"><p class="msg-text">{text}</p></div> })}
            <button class="msg-more" aria-label="Message options" aria-expanded=move || open.get().to_string() on:click=move |_| open.update(|o| *o = !*o)>
            </button>
            {move || open.get().then(|| {
                let copy = copy.clone();
                view! {
                    <div class="turn-actions">
                        <button class="foot-btn" on:click=move |_| { js::copy_text(ctx, copy.clone()); open.set(false); }>"Copy"</button>
                        <button class="foot-btn edit-btn" disabled=move || ctx.busy() on:click=move |_| { agent::edit_message(&ctx, seq); open.set(false); }>"Edit"</button>
                        <button class="foot-btn branch-btn" on:click=move |_| agent::branch(&ctx, Some(seq))>"Branch before this"</button>
                    </div>
                }
            })}
        </article>
    }
    .into_any()
}

/// A run of tool cards shares one rail; everything else stands alone.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Group {
    One(u64),
    Tools(String),
}

fn groups(turn: &TurnView) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    let mut in_tools = false;
    for item in &turn.items {
        match item {
            StepItem::Tool(v) => {
                if !in_tools {
                    out.push(Group::Tools(v.call.id.clone()));
                }
                in_tools = true;
            }
            StepItem::Text { seq, .. } | StepItem::Reasoning { seq, .. } | StepItem::Steer { seq, .. } | StepItem::Fallback { seq, .. } | StepItem::Sources { seq, .. } => {
                in_tools = false;
                out.push(Group::One(seq * 2 + u64::from(matches!(item, StepItem::Reasoning { .. }))));
            }
        }
    }
    out
}

fn rail(turn: &TurnView, first: &str) -> Vec<String> {
    turn.items
        .iter()
        .skip_while(|i| !matches!(i, StepItem::Tool(v) if v.call.id == first))
        .map_while(|i| if let StepItem::Tool(v) = i { Some(v.call.id.clone()) } else { None })
        .collect()
}

fn group_view(ctx: AppCtx, item: Item, group: Group) -> AnyView {
    match group {
        Group::Tools(first) => {
            let ids = Memo::new(move |_| turn_of(item, |t| rail(t, &first)).unwrap_or_default());
            view! {
                <div class="timeline">
                    <For each=move || ids.get() key=|id| id.clone() let(id)>
                        {
                            let card = Memo::new(move |_| turn_of(item, |t| {
                                t.items.iter().find_map(|i| match i {
                                    StepItem::Tool(v) if v.call.id == id => Some((t.turn.clone(), v.clone())),
                                    _ => None,
                                })
                            }).flatten());
                            move || card.get().map(|(turn, v)| tool_card(ctx, turn, v))
                        }
                    </For>
                </div>
            }
            .into_any()
        }
        Group::One(key) => {
            let (seq, thinking) = (key / 2, key % 2 == 1);
            let piece = Memo::new(move |_| {
                turn_of(item, |t| {
                    t.items
                        .iter()
                        .find(|i| match i {
                            StepItem::Reasoning { seq: s, .. } => *s == seq && thinking,
                            StepItem::Text { seq: s, .. } | StepItem::Steer { seq: s, .. } | StepItem::Fallback { seq: s, .. } | StepItem::Sources { seq: s, .. } => *s == seq && !thinking,
                            StepItem::Tool(_) => false,
                        })
                        .cloned()
                })
                .flatten()
            });
            (move || {
                piece.get().map(|p| match p {
                    StepItem::Text { text, .. } => render_markdown(ctx, &text),
                    StepItem::Reasoning { text, .. } => view! {
                        <details class="think"><summary>"Thinking"</summary><div class="think-text">{text}</div></details>
                    }
                    .into_any(),
                    StepItem::Steer { text, .. } => view! { <div class="steer"><div class="bubble"><p class="msg-text">{text}</p></div></div> }.into_any(),
                    StepItem::Fallback { from, to, reason, .. } => view! {
                        <div class="note fallback" role="status">{format!("{} failed ({reason}). Went on with {}.", short_model(&from), short_model(&to))}</div>
                    }
                    .into_any(),
                    StepItem::Sources { links, .. } => {
                        let rows = links
                            .into_iter()
                            .filter_map(|l| {
                                let href = harness_core::markdown::safe_href(&l.url)?;
                                let site = l.url.split('/').nth(2).unwrap_or_default().trim_start_matches("www.").to_string();
                                let title = if l.title.trim().is_empty() { l.url.clone() } else { l.title };
                                Some(view! { <li><a href=href target="_blank" rel="noopener noreferrer">{title}</a><span class="session-meta">{site}</span></li> })
                            })
                            .collect_view();
                        view! { <details class="think sources"><summary>"Sources"</summary><ol>{rows}</ol></details> }.into_any()
                    }
                    StepItem::Tool(_) => ().into_any(),
                })
            })
            .into_any()
        }
    }
}

/// What the running turn shows below its settled steps.
#[derive(Clone, PartialEq)]
enum Tail {
    Streaming,
    Running(String),
}

/// The streaming step: finished paragraphs stay as they are, only the last
/// one is drawn again as text arrives.
fn stream_view(ctx: AppCtx) -> AnyView {
    let s = ctx.stream;
    let count = Memo::new(move |_| s.parts.with(Vec::len));
    let has_text = move || count.get() > 0;
    let thinking = Memo::new(move |_| s.thinking.with(|t| !t.is_empty()));
    let status = move || {
        if let Some(note) = s.note.get() {
            return Some(note);
        }
        match s.tool.get() {
            Some((name, chars)) if chars > 400 => Some(format!("Calling {name}… {} written", short_tokens(chars))),
            Some((name, _)) => Some(format!("Calling {name}…")),
            None if has_text() => None,
            None if thinking.get() => Some("Thinking…".to_string()),
            None => Some(String::new()),
        }
    };
    view! {
        <div class="live" class:has-text=has_text>
            {move || thinking.get().then(|| view! {
                <details class="think"><summary>"Thinking"</summary><div class="think-text">{move || s.thinking.get()}</div></details>
            })}
            <For each=move || 0..count.get() key=|i| *i let(i)>
                {
                    let part = s.parts.with_untracked(|p| p.get(i).cloned());
                    move || part.as_ref().map(|p| render_markdown(ctx, &p.get()))
                }
            </For>
            {move || status().map(|s| view! {
                <div class="live-status" role="status">
                    {typing()}
                    {(!s.is_empty()).then(|| view! { <span class="live-label">{s}</span> })}
                </div>
            })}
        </div>
    }
    .into_any()
}

/// "1.2k in · 300 out · $0.0012 · 45 tok/s"
fn usage_text(u: &Usage, started: f64, ended: Option<f64>) -> String {
    let mut parts = Vec::new();
    if !u.is_empty() {
        parts.push(format!("{} in", short_tokens(u.prompt as usize)));
        parts.push(format!("{} out", short_tokens(u.completion as usize)));
    }
    parts.extend(money(u.cost));
    if let Some(s) = u.speed() {
        parts.push(format!("{s:.0} tok/s"));
    }
    if let Some(secs) = ended.map(|e| (e - started) / 1000.0).filter(|s| *s >= 1.0) {
        parts.push(if secs < 90.0 { format!("{secs:.0} s") } else { format!("{:.0} min", secs / 60.0) });
    }
    parts.join(" · ")
}

fn turn_view(ctx: AppCtx, seq: u64, item: Item) -> AnyView {
    let id = Memo::new(move |_| turn_of(item, |t| t.turn.clone()).unwrap_or_default());
    let parts = Memo::new(move |_| turn_of(item, groups).unwrap_or_default());
    let tail = Memo::new(move |_| {
        ctx.live.with(|l| {
            let l = l.as_ref().filter(|l| id.with(|id| *id == l.turn))?;
            match &l.phase {
                Phase::Streaming => Some(Tail::Streaming),
                Phase::Running(name) => Some(Tail::Running(name.clone())),
                _ => None,
            }
        })
    });
    let tail_view = move || {
        tail.get().map(|t| match t {
            Tail::Streaming => stream_view(ctx),
            Tail::Running(name) => view! { <div class="live-status" role="status">{typing()}<span class="live-label">{format!("Running {name}…")}</span></div> }.into_any(),
        })
    };
    let live = Memo::new(move |_| ctx.live.with(|l| l.as_ref().is_some_and(|l| id.with(|id| *id == l.turn))));
    let same = move |t: &Option<String>| t.as_deref().is_some_and(|t| id.with(|id| id == t));
    let can_retry = Memo::new(move |_| !ctx.busy() && ctx.facts.with(|f| same(&f.retryable)));
    let can_regen = Memo::new(move |_| !ctx.busy() && ctx.facts.with(|f| same(&f.regenerable)));
    let is_last = Memo::new(move |_| ctx.facts.with(|f| same(&f.last_turn)));
    // Files this turn changed that are still changed.
    let edits = Memo::new(move |_| {
        if !is_last.get() || ctx.busy() {
            return 0;
        }
        ctx.facts.with(|f| f.events); // look again when the log grows
        with_events(&ctx, &ctx.current_id.get_untracked(), |e| id.with(|id| turn_live_edits(e, id).len()))
    });
    let status = Memo::new(move |_| turn_of(item, |t| (t.status.clone(), t.plan, t.items.is_empty())));
    let has_reply = Memo::new(move |_| turn_of(item, |t| t.items.iter().any(|i| matches!(i, StepItem::Text { text, .. } if !text.trim().is_empty()))).unwrap_or(false));
    let meta = Memo::new(move |_| {
        turn_of(item, |t| {
            let mut parts = vec![short_model(&t.model)];
            if t.steps > 1 {
                parts.push(format!("{} steps", t.steps));
            }
            if t.tool_count() > 0 {
                parts.push(plural(t.tool_count(), "tool"));
            }
            parts.push(if t.plan { "Plan".to_string() } else { t.mode.label().to_string() });
            (parts.join(" · "), usage_text(&t.usage, t.started_at, t.ended_at))
        })
    });

    // Copy = the reply text the user sees (tool cards excluded).
    let copy = move |_| {
        let text = item.with_untracked(|i| match i.as_deref() {
            Some(TranscriptItem::Turn(t)) => t
                .items
                .iter()
                .filter_map(|i| if let StepItem::Text { text, .. } = i { Some(text.trim()) } else { None })
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n"),
            _ => String::new(),
        });
        js::copy_text(ctx, text);
    };
    let retry_btn = move || can_retry.get().then(|| view! { <button class="mini-btn retry-btn" on:click=move |_| agent::retry(&ctx)>"↻ Retry"</button> });
    let keep_going = move || {
        (is_last.get() && !ctx.busy()).then(|| view! {
            <button class="mini-btn continue-btn" on:click=move |_| agent::send(&ctx, "Keep going.".to_string())>"Keep going"</button>
        })
    };
    let actions = move || {
        view! {
            <div class="turn-actions">
                {move || has_reply.get().then(|| view! {
                    <button class="foot-btn copy-btn" aria-label="Copy reply" on:click=copy>
                        <span class="copy-glyph" aria-hidden="true"></span><span>"Copy"</span>
                    </button>
                })}
                {move || can_regen.get().then(|| view! {
                    <button class="foot-btn regen-btn" aria-label="Regenerate reply" on:click=move |_| agent::regenerate(&ctx)>
                        <span aria-hidden="true">"↻"</span><span>"Regenerate"</span>
                    </button>
                })}
                {move || (edits.get() > 1).then(|| view! {
                    <button class="foot-btn undo-turn-btn" on:click=move |_| agent::undo_turn(&ctx, &id.get_untracked())>
                        <span aria-hidden="true">"↶"</span><span>{format!("Undo all {} changes", edits.get())}</span>
                    </button>
                })}
            </div>
        }
    };
    let meta_view = move || {
        meta.get().map(|(meta, usage)| view! {
            <div class="turn-meta">{meta}</div>
            {(!usage.is_empty()).then(|| view! { <div class="turn-usage">{usage}</div> })}
        })
    };
    let footer = move || {
        // While it runs (also between two tries) there is nothing to end.
        if live.get() {
            return ().into_any();
        }
        let Some((status, plan, no_items)) = status.get() else { return ().into_any() };
        match status {
            TurnStatus::Running => ().into_any(),
            TurnStatus::Paused { reason } => view! {
                <div class="turn-foot">
                    <div class="turn-status is-paused"><span class="pause-glyph" aria-hidden="true"></span>{format!("Paused · {reason}")}<span class="turn-hint">" — tap Resume below"</span></div>
                </div>
            }
            .into_any(),
            TurnStatus::Done => view! {
                <div class="turn-foot">
                    {no_items.then(|| view! { <div class="turn-status">"(no reply text)"</div> })}
                    {move || (plan && is_last.get() && !ctx.busy()).then(|| view! {
                        <button class="primary-btn build-btn" on:click=move |_| {
                            set_plan(&ctx, false);
                            agent::send(&ctx, agent::GO_BUILD.to_string());
                        }>"Approve and build"</button>
                    })}
                    {actions()}
                    {meta_view}
                </div>
            }
            .into_any(),
            TurnStatus::Cancelled => view! {
                <div class="turn-foot">
                    <div class="turn-status is-warn">"Stopped — partial reply kept."</div>
                    {retry_btn}
                    {actions()}
                </div>
            }
            .into_any(),
            TurnStatus::Interrupted { reason } => view! {
                <div class="turn-foot">
                    <div class="turn-status is-warn">{reason}</div>
                    {retry_btn}
                    {keep_going}
                    {actions()}
                </div>
            }
            .into_any(),
            TurnStatus::Failed { reason } => view! {
                <div class="turn-foot">
                    <div class="turn-status is-err">{reason}</div>
                    {retry_btn}
                </div>
            }
            .into_any(),
            TurnStatus::StepLimit => view! {
                <div class="turn-foot">
                    <div class="turn-status is-warn">"Stopped at the step limit. Send a message to keep going."</div>
                    {keep_going}
                    {actions()}
                    {meta_view}
                </div>
            }
            .into_any(),
        }
    };
    view! {
        <article class="msg msg-assistant" data-turn=move || id.get() data-seq=seq aria-busy=move || live.get().to_string()>
            <div class="turn-body">
                <For each=move || parts.get() key=|g| g.clone() let(g)>{group_view(ctx, item, g)}</For>
                {tail_view}
            </div>
            {footer}
        </article>
    }
    .into_any()
}
