//! The chat list: new, switch, find, pin, rename, delete. A drawer on a
//! phone, a column beside the chat on a wide screen.

use crate::agent;
use crate::state::{open_chat, with_session, AppCtx, WINDOW};
use crate::storage;
use crate::ui::actions::new_session;
use crate::ui::parts::{plural, when};
use harness_core::events::EventKind;
use harness_core::search::{search, Hit};
use leptos::prelude::*;

/// What a row shows; the list only changes when one of these does.
#[derive(Clone, PartialEq)]
struct Row {
    id: String,
    title: String,
    messages: usize,
    events: usize,
    pinned: bool,
    updated_at: f64,
    /// Heading above this row.
    group: Option<&'static str>,
}

fn group_of(pinned: bool, at: f64, midnight: f64) -> &'static str {
    const DAY: f64 = 86_400_000.0;
    match midnight - at {
        _ if pinned => "Pinned",
        d if d <= 0.0 => "Today",
        d if d <= DAY => "Yesterday",
        d if d <= 7.0 * DAY => "Last 7 days",
        d if d <= 30.0 * DAY => "Last 30 days",
        _ => "Older",
    }
}

fn rows_of(ctx: &AppCtx) -> Vec<Row> {
    let today = js_sys::Date::new_0();
    today.set_hours(0);
    today.set_minutes(0);
    today.set_seconds(0);
    today.set_milliseconds(0);
    let midnight = today.get_time();
    let mut rows: Vec<Row> = ctx.sessions.with(|all| {
        all.iter()
            .map(|s| Row {
                id: s.id.clone(),
                title: s.title.clone(),
                messages: s.events.iter().filter(|e| matches!(e.kind, EventKind::UserMessage { .. })).count(),
                events: s.events.len(),
                pinned: s.pinned,
                updated_at: s.updated_at,
                group: None,
            })
            .collect()
    });
    // Stable: chats with the same time keep the order they are stored in.
    rows.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.updated_at.total_cmp(&a.updated_at)));
    let mut last = "";
    for r in &mut rows {
        let g = group_of(r.pinned, r.updated_at, midnight);
        if g != last {
            r.group = Some(g);
            last = g;
        }
    }
    rows
}

#[component]
pub fn SessionDrawer(ctx: AppCtx) -> impl IntoView {
    let close = move |_| ctx.drawer_open.set(false);
    view! {
        <div class="overlay" role="dialog" aria-modal="true" aria-label="Sessions">
            <button class="overlay-backdrop" tabindex="-1" aria-label="Close sessions" on:click=close></button>
            <aside class="drawer is-modal">
                <header class="drawer-head">
                    <h2>"Sessions"</h2>
                    <button class="icon-btn" aria-label="Close" on:click=close>
                        <span class="icon-close" aria-hidden="true"></span>
                    </button>
                </header>
                <ChatList ctx=ctx />
            </aside>
        </div>
    }
}

#[component]
pub fn Sidebar(ctx: AppCtx) -> impl IntoView {
    view! {
        <aside class="drawer is-side" aria-label="Chats">
            <ChatList ctx=ctx />
        </aside>
    }
}

#[component]
fn ChatList(ctx: AppCtx) -> impl IntoView {
    let editing_id = RwSignal::new(None::<String>);
    let confirming_id = RwSignal::new(None::<String>);
    let query = RwSignal::new(String::new());
    let rows = Memo::new(move |_| rows_of(&ctx));
    let ids = move || rows.with(|r| r.iter().map(|r| r.id.clone()).collect::<Vec<_>>());
    let searching = move || query.with(|q| q.trim().chars().count() > 1);
    view! {
        <button class="primary-btn" on:click=move |_| new_session(&ctx)>"New session"</button>
        <input class="field-input chat-search" type="search" placeholder="Search all chats" aria-label="Search all chats" enterkeyhint="search" bind:value=query />
        <Show when=searching>
            <SearchHits ctx=ctx query=query />
        </Show>
        <nav class="drawer-list" aria-label="Chat list" hidden=searching>
            <For each=ids key=|id| id.clone() let(id)>
                <SessionRow ctx=ctx id rows editing_id confirming_id />
            </For>
        </nav>
        <footer class="drawer-foot">
            <button class="mini-btn" on:click=move |_| { ctx.drawer_open.set(false); ctx.settings_open.set(true); }>"Settings"</button>
            <button class="mini-btn" on:click=move |_| { ctx.drawer_open.set(false); ctx.palette_open.set(true); }>
                "Commands" <kbd class="kbd-hint">{format!("{}K", crate::kit::mod_key())}</kbd>
            </button>
        </footer>
    }
}

/// Open the chat of a search hit at the message that matched.
pub fn open_hit(ctx: &AppCtx, hit: &Hit) {
    open_chat(ctx, &hit.session_id);
    ctx.drawer_open.set(false);
    if let Some(seq) = hit.seq {
        ctx.pinned.set(false);
        ctx.jump.set(Some(seq));
    } else {
        ctx.window.set(WINDOW);
    }
}

pub fn hit_text(hit: &Hit) -> impl IntoView {
    let (before, found, after) = hit.snippet.clone();
    view! { <span class="hit-text">{before}<mark>{found}</mark>{after}</span> }
}

#[component]
fn SearchHits(ctx: AppCtx, query: RwSignal<String>) -> impl IntoView {
    let hits = Memo::new(move |_| query.with(|q| ctx.sessions.with(|s| search(s, q, 4, 40))));
    view! {
        <div class="drawer-list hits" aria-live="polite">
            {move || {
                let hits = hits.get();
                if hits.is_empty() {
                    return view! { <p class="field-hint">"Nothing found in any chat."</p> }.into_any();
                }
                hits.into_iter().map(|h| {
                    let hit = h.clone();
                    view! {
                        <button class="hit" on:click=move |_| open_hit(&ctx, &hit)>
                            <span class="hit-head"><span class="session-title">{h.title.clone()}</span><span class="session-meta">{h.who.clone()}</span></span>
                            {hit_text(&h)}
                        </button>
                    }
                }).collect::<Vec<_>>().into_any()
            }}
        </div>
    }
}

#[component]
fn SessionRow(
    ctx: AppCtx,
    id: String,
    rows: Memo<Vec<Row>>,
    editing_id: RwSignal<Option<String>>,
    confirming_id: RwSignal<Option<String>>,
) -> impl IntoView {
    let id = StoredValue::new(id);
    let row = Memo::new(move |_| rows.with(|all| id.with_value(|id| all.iter().find(|r| r.id == *id).cloned())));
    let is = move |s: RwSignal<Option<String>>| s.with(|v| id.with_value(|id| v.as_deref() == Some(id.as_str())));
    let is_current = move || ctx.current_id.with(|c| id.with_value(|id| c == id));
    let is_live = move || ctx.live.with(|l| l.as_ref().is_some_and(|l| id.with_value(|id| l.session_id == *id)));
    let title = Memo::new(move |_| row.with(|r| r.as_ref().map(|r| r.title.clone())).unwrap_or_default());

    let open = move |_| {
        open_chat(&ctx, &id.get_value());
        ctx.drawer_open.set(false);
    };
    let rename = move |_| {
        confirming_id.set(None);
        editing_id.set(Some(id.get_value()));
    };
    let pin = move |_| {
        let id = id.get_value();
        ctx.sessions.update(|all| {
            if let Some(s) = all.iter_mut().find(|s| s.id == id) {
                s.pinned = !s.pinned;
            }
        });
        storage::save_sessions(&ctx);
    };
    let delete = move |_| {
        if confirming_id.get_untracked().as_deref() == Some(id.get_value().as_str()) {
            confirming_id.set(None);
            editing_id.set(None);
            agent::delete_chat(&ctx, &id.get_value());
        } else {
            confirming_id.set(Some(id.get_value()));
        }
    };
    let slot = move || {
        if is(editing_id) {
            let draft = RwSignal::new(title.get_untracked());
            let commit = move || {
                if editing_id.get_untracked().is_none() {
                    return; // Enter already did it; blur follows.
                }
                let text = draft.get_untracked().trim().to_string();
                editing_id.set(None);
                if !text.is_empty() {
                    with_session(&ctx, &id.get_value(), |s| s.title = text);
                    storage::save_sessions(&ctx);
                }
            };
            let input = NodeRef::<leptos::html::Input>::new();
            input.on_load(move |el| {
                let _ = el.focus();
                el.select();
            });
            view! {
                <input node_ref=input class="session-rename" type="text" maxlength="80" aria-label="Chat name" bind:value=draft
                    on:keydown=move |e| match e.key().as_str() {
                        "Enter" => { e.prevent_default(); commit(); }
                        "Escape" => { e.stop_propagation(); editing_id.set(None); }
                        _ => {}
                    }
                    on:blur=move |_| commit() />
            }
            .into_any()
        } else {
            view! {
                <button class="session-open" aria-current=move || is_current().then_some("true") on:click=open>
                    <span class="session-title">{title}</span>
                    <span class="session-meta">{move || row.with(|r| r.as_ref().map(|r| {
                        let time = when(r.updated_at);
                        if is_live() {
                            format!("Working · {}", plural(r.messages, "message"))
                        } else {
                            format!("{} · {} · {time}", plural(r.messages, "message"), plural(r.events, "event"))
                        }
                    }))}</span>
                </button>
            }
            .into_any()
        }
    };
    let pinned = move || row.with(|r| r.as_ref().is_some_and(|r| r.pinned));

    view! {
        {move || row.with(|r| r.as_ref().and_then(|r| r.group)).map(|g| view! { <div class="list-head">{g}</div> })}
        <div class="session-row" class:is-current=is_current class:is-live=is_live>
            {slot}
            <div class="session-actions">
                <button class="mini-btn" class:is-on=pinned aria-label=move || if pinned() { "Unpin session" } else { "Pin session" } aria-pressed=move || pinned().to_string() on:click=pin>
                    <span class="icon-pin" aria-hidden="true"></span>
                </button>
                <button class="mini-btn" aria-label="Rename session" on:click=rename>
                    <span class="icon-rename" aria-hidden="true"></span>
                </button>
                <button class="mini-btn danger" class:is-confirming=move || is(confirming_id) aria-label="Delete session" on:click=delete>
                    {move || if is(confirming_id) { "Delete?" } else { "Delete" }}
                </button>
            </div>
        </div>
    }
}
