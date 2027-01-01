//! Composer: a Claude-style card — textarea on top, a chip row below.
//! Chips: approval mode (codex), context budget (aider), event log
//! (deepseek), Pause / Resume (goose). Send becomes Stop while a turn runs;
//! what is typed meanwhile waits in a queue the running turn reads.
//! ≥16px input, ≥44px targets, safe-area bottom.

use crate::agent;
use crate::js;
use crate::kit;
use crate::state::{keep_draft, show_toast, with_current, AppCtx, FilesTab, Phase};
use crate::storage;
use crate::ui::actions::{self, set_plan};
use crate::ui::files_sheet::add_files;
use crate::ui::parts::{plural, short_tokens};
use crate::ui::timeline::plan_list;
use harness_core::commands::{self, CommandSpec};
use harness_core::events::TranscriptItem;
use harness_core::permissions::ApprovalMode;
use harness_core::tools::PlanStatus;
use harness_core::workspace::Workspace;
use leptos::ev::KeyboardEvent;
use leptos::prelude::*;
use std::sync::Arc;
use wasm_bindgen::JsCast;

const MAX_PICTURES: usize = 4;
/// Long edge in pixels and JPEG quality, tried until the picture is small
/// enough for four of them to pass the proxy's 1 MiB limit.
const PICTURE_TRIES: [(u32, f64); 3] = [(1280, 0.82), (1024, 0.75), (768, 0.65)];
const PICTURE_CHARS: usize = harness_core::context::MAX_PICTURE_CHARS / MAX_PICTURES;

/// What the menu above the box offers.
#[derive(Clone, PartialEq)]
enum Pick {
    Command(&'static CommandSpec),
    File(String),
}

fn autosize(el: &web_sys::HtmlElement) {
    let style = el.style();
    let _ = style.set_property("height", "auto");
    let h = el.scroll_height().clamp(24, 240);
    let _ = style.set_property("height", &format!("{h}px"));
}

/// Pictures go with the message, other files into the workspace.
fn attach(ctx: AppCtx, files: Vec<web_sys::File>) {
    let (pictures, rest): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| f.type_().starts_with("image/") && f.type_() != "image/svg+xml");
    if !rest.is_empty() {
        add_files(ctx, rest);
    }
    if pictures.is_empty() {
        return;
    }
    let model = ctx.model.get_untracked();
    let blind = ctx.models.with_untracked(|m| m.as_ref().is_some_and(|m| m.iter().any(|m| m.id == model && !m.vision)));
    if blind {
        show_toast(&ctx, &format!("{} may not see pictures", crate::ui::parts::short_model(&model)));
    }
    wasm_bindgen_futures::spawn_local(async move {
        for f in pictures {
            if ctx.pictures.with_untracked(Vec::len) >= MAX_PICTURES {
                show_toast(&ctx, &format!("{MAX_PICTURES} pictures at most"));
                break;
            }
            let mut best = Err(String::new());
            for (side, quality) in PICTURE_TRIES {
                best = kit::shrink_image(&f, side, quality).await;
                if !best.as_ref().is_ok_and(|url| url.len() > PICTURE_CHARS) {
                    break;
                }
            }
            match best {
                Ok(url) => ctx.pictures.update(|p| p.push(Arc::from(url))),
                Err(why) => show_toast(&ctx, &why),
            }
        }
    });
}

#[component]
pub fn Composer(ctx: AppCtx) -> impl IntoView {
    let draft = ctx.draft;
    let busy = Memo::new(move |_| ctx.busy());
    let streaming = Memo::new(move |_| ctx.live.with(|l| l.as_ref().is_some_and(|l| l.phase == Phase::Streaming)));
    let has_text = Memo::new(move |_| draft.with(|d| !d.trim().is_empty()) || ctx.pictures.with(|p| !p.is_empty()));
    let paused_open = Memo::new(move |_| !busy.get() && ctx.facts.with(|f| f.paused));
    let event_count = Memo::new(move |_| ctx.facts.with(|f| f.events));
    let tokens = Memo::new(move |_| ctx.facts.with(|f| f.tokens));
    let budget = Memo::new(move |_| ctx.prefs.with(|p| p.budget));
    // Visible meaning on the chips ("125 tok", "0 events"); aria-label stays
    // the stable name and title spells it out. Amber near the budget.
    let near_budget = Memo::new(move |_| tokens.get() * 10 >= budget.get() * 8);
    let input_ref = NodeRef::<leptos::html::Textarea>::new();

    // The box follows its text, also when a draft or an edit is put in it.
    Effect::new(move |_| {
        draft.track();
        if let Some(el) = input_ref.get() {
            autosize(el.unchecked_ref());
        }
    });

    // `/` menu.
    let slash = Memo::new(move |_| draft.with(|d| commands::typing(d).map(str::to_string)));
    let hidden = RwSignal::new(false);
    let at = RwSignal::new(0usize);
    // `@` at the end of the text offers the workspace files.
    let mention = Memo::new(move |_| draft.with(|d| commands::mentioning(d).map(str::to_lowercase)));
    let found = Signal::derive(move || {
        if hidden.get() {
            return Vec::new();
        }
        if let Some(q) = slash.get() {
            return commands::matching(&q).into_iter().map(Pick::Command).collect();
        }
        let Some(q) = mention.get() else { return Vec::new() };
        let mut files: Vec<String> = with_current(&ctx, |s| Workspace::derive(&s.events).files.into_keys().filter(|p| p.to_lowercase().contains(&q)).collect()).unwrap_or_default();
        // A name that starts with what was typed comes before one that only holds it.
        files.sort_by_key(|p| !p.rsplit('/').next().unwrap_or(p).to_lowercase().starts_with(&q));
        files.truncate(20);
        files.into_iter().map(Pick::File).collect()
    });
    let pick = move |p: Pick| {
        at.set(0);
        match p {
            Pick::Command(c) => {
                draft.set(String::new());
                actions::run(&ctx, c.id, "");
            }
            Pick::File(path) => {
                draft.update(|d| *d = commands::mention(d, &path));
                js::focus_composer();
            }
        }
    };

    // Send, or queue while a turn runs.
    let submit = move || {
        let text = draft.get_untracked();
        if text.trim().is_empty() && ctx.pictures.with_untracked(Vec::is_empty) {
            return;
        }
        if let Some((command, args)) = commands::parse(&text) {
            draft.set(String::new());
            actions::run(&ctx, command, args);
            return;
        }
        if busy.get_untracked() && text.trim().is_empty() {
            return; // pictures wait for the next turn
        }
        draft.set(String::new());
        agent::send(&ctx, text);
        keep_draft(&ctx);
    };
    let edit_last = move || {
        let last = ctx.transcript.with_untracked(|t| {
            t.iter().rev().find_map(|i| match &**i {
                TranscriptItem::User { seq, .. } => Some(*seq),
                _ => None,
            })
        });
        if let Some(seq) = last {
            agent::edit_message(&ctx, seq);
        }
    };
    let on_keydown = move |event: KeyboardEvent| {
        let key = event.key();
        let menu = found.with_untracked(Vec::len);
        if menu > 0 {
            match key.as_str() {
                "ArrowDown" => at.update(|i| *i = (*i + 1) % menu),
                "ArrowUp" => at.update(|i| *i = (*i + menu - 1) % menu),
                "Enter" | "Tab" => {
                    let c = found.with_untracked(|f| f.get(at.get_untracked()).cloned());
                    if let Some(c) = c {
                        pick(c);
                    }
                }
                "Escape" => hidden.set(true),
                _ => return,
            }
            event.prevent_default();
            event.stop_propagation();
            js::show_active(".slash .is-active");
            return;
        }
        // Cmd/Ctrl+Enter sends on hardware keyboards; plain Enter is a
        // newline on mobile keyboards (and everywhere, unless the user chose
        // otherwise). Never while an input method is still composing.
        let plain = ctx.prefs.with_untracked(|p| p.enter_sends) && !event.shift_key();
        if key == "Enter" && !event.is_composing() && (event.meta_key() || event.ctrl_key() || plain) {
            event.prevent_default();
            submit();
        } else if key == "ArrowUp" && draft.with_untracked(String::is_empty) && ctx.editing.get_untracked().is_none() && !busy.get_untracked() {
            event.prevent_default();
            edit_last();
        }
    };
    let on_input = move |_| {
        at.set(0);
        hidden.set(false);
    };
    let on_paste = move |ev: web_sys::ClipboardEvent| {
        let files = kit::files_of(&ev);
        if !files.is_empty() {
            ev.prevent_default();
            attach(ctx, files);
        }
    };

    let slash_menu = move || {
        let all = found.get();
        (!all.is_empty()).then(|| {
            let rows = all
                .into_iter()
                .enumerate()
                .map(|(i, p)| {
                    let (name, text) = match &p {
                        Pick::Command(c) => (format!("/{}", c.name), view! { <span class="menu-title">{c.title}</span><span class="menu-sub">{c.about}</span> }.into_any()),
                        Pick::File(path) => (String::new(), view! { <span class="ctx-file-path">{path.clone()}</span> }.into_any()),
                    };
                    view! {
                        <button class="menu-item" id=format!("slash-{i}") role="option" tabindex="-1" class:is-active=move || at.get() == i
                            aria-selected=move || (at.get() == i).to_string()
                            on:mousedown=|e| e.prevent_default()
                            on:click=move |_| pick(p.clone())>
                            {(!name.is_empty()).then(|| view! { <code class="slash-name">{name}</code> })}
                            <span class="menu-text">{text}</span>
                        </button>
                    }
                })
                .collect_view();
            view! { <div class="menu slash" role="listbox" id="slash" aria-label=if slash.get_untracked().is_some() { "Commands" } else { "Workspace files" }>{rows}</div> }
        })
    };

    let mode_menu = move || ctx.mode_menu_open.get().then(|| view! { <ModeMenu ctx=ctx /> });
    let mode_class = move || format!("chip mode-chip mode-{}", ctx.mode.get().as_str());

    let plan_strip = move || {
        let items = ctx.facts.with(|f| f.plan.clone())?;
        let done = items.iter().filter(|i| i.status == PlanStatus::Done).count();
        if !busy.get() && !paused_open.get() {
            return None;
        }
        let now = items.iter().find(|i| i.status == PlanStatus::Doing).or(items.iter().find(|i| i.status == PlanStatus::Todo));
        let label = now.map(|i| i.text.clone()).unwrap_or_else(|| "All steps done".into());
        Some(view! {
            <details class="plan-strip">
                <summary><span class="plan-count">{format!("{done} of {}", items.len())}</span><span class="plan-now">{label}</span></summary>
                <ul class="plan-items">{plan_list(&items)}</ul>
            </details>
        })
    };
    let queue = move || {
        let id = ctx.current_id.get();
        let mine: Vec<(usize, String)> = ctx.queue.with(|q| q.iter().enumerate().filter(|(_, (s, _))| *s == id).map(|(i, (_, t))| (i, t.clone())).collect());
        (!mine.is_empty()).then(|| {
            let rows = mine
                .into_iter()
                .map(|(i, text)| {
                    view! {
                        <div class="queued">
                            <span class="queued-text">{text}</span>
                            <button class="mini-btn" aria-label="Remove waiting message" on:click=move |_| ctx.queue.update(|q| { if i < q.len() { q.remove(i); } })>
                                <span class="icon-close" aria-hidden="true"></span>
                            </button>
                        </div>
                    }
                })
                .collect_view();
            view! { <div class="queue" role="status"><div class="queue-head">"Read before the next step"</div>{rows}</div> }
        })
    };
    let pictures = move || {
        let all = ctx.pictures.get();
        (!all.is_empty()).then(|| {
            let thumbs = all
                .into_iter()
                .enumerate()
                .map(|(i, src)| {
                    view! {
                        <span class="thumb">
                            <img src=src.to_string() alt=format!("Picture {}", i + 1) />
                            <button aria-label=format!("Remove picture {}", i + 1) on:click=move |_| ctx.pictures.update(|p| { if i < p.len() { p.remove(i); } })>
                                <span class="icon-close" aria-hidden="true"></span>
                            </button>
                        </span>
                    }
                })
                .collect_view();
            view! { <div class="thumbs">{thumbs}</div> }
        })
    };
    let editing_bar = move || {
        ctx.editing.get().map(|seq| {
            let later = ctx.transcript.with(|t| t.iter().filter(|i| i.seq() > seq).count());
            view! {
                <div class="edit-bar">
                    <span>{if later > 0 { format!("Editing. Sending sets aside {} after it, files included.", plural(later, "item")) } else { "Editing your message.".to_string() }}</span>
                    <button class="mini-btn" on:click=move |_| { ctx.editing.set(None); ctx.pictures.set(Vec::new()); draft.set(String::new()); }>"Cancel"</button>
                </div>
            }
        })
    };

    let queueing = Memo::new(move |_| busy.get() && draft.with(|d| !d.trim().is_empty()));
    // Pause, Resume or a second send button needs the room.
    let acting = move || streaming.get() || paused_open.get() || queueing.get();
    let dragging = RwSignal::new(false);
    view! {
        <div class="composer-zone"
            on:dragover=move |e| { e.prevent_default(); dragging.set(true); }
            on:dragleave=move |_| dragging.set(false)
            on:drop=move |e| { e.prevent_default(); dragging.set(false); attach(ctx, kit::files_of(&e)); }>
            <Show when=move || !ctx.pinned.get() && !ctx.transcript.with(|t| t.is_empty())>
                <button
                    class="jump-btn"
                    aria-label="Jump to latest"
                    on:click=move |_| {
                        ctx.pinned.set(true);
                        js::scroll_thread_to_bottom();
                    }
                >
                    <span class="jump-glyph" aria-hidden="true"></span>
                </button>
            </Show>
            {mode_menu}
            {slash_menu}
            {plan_strip}
            {queue}
            <div class="composer-card" class:is-busy=busy class:is-drop=move || dragging.get()>
                {editing_bar}
                {pictures}
                <textarea
                    class="composer-input"
                    node_ref=input_ref
                    prop:rows="1"
                    prop:placeholder=move || if busy.get() { "Add something for the next step…" } else if ctx.plan_mode.get() { "What should it plan?" } else { "Message Harness…" }
                    enterkeyhint=move || if ctx.prefs.with(|p| p.enter_sends) { "send" } else { "enter" }
                    bind:value=draft
                    on:keydown=on_keydown
                    on:input=on_input
                    on:paste=on_paste
                    on:blur=move |_| keep_draft(&ctx)
                    aria-label="Message"
                    aria-controls="slash"
                    aria-activedescendant=move || (!found.with(Vec::is_empty)).then(|| format!("slash-{}", at.get()))
                ></textarea>
                <div class="composer-row" class:is-full=move || acting() || ctx.plan_mode.get() || ctx.mode.get() == ApprovalMode::ReadOnly || ctx.facts.with(|f| f.files > 0) class:is-acting=acting>
                    <label class="chip add-chip" title="Add pictures or files">
                        <span class="icon-plus" aria-hidden="true"></span>
                        <input class="visually-hidden attach-input" type="file" multiple aria-label="Add pictures or files" on:change=move |ev| {
                            attach(ctx, kit::files_of(&ev));
                            js::clear_input(&ev);
                        } />
                    </label>
                    <button class=mode_class aria-label="Approval mode" aria-haspopup="menu" aria-expanded=move || ctx.mode_menu_open.get().to_string() on:click=move |_| ctx.mode_menu_open.update(|v| *v = !*v)>
                        <span class="chip-icon shield" aria-hidden="true"></span>
                        <span class="mode-name">{move || ctx.mode.get().label()}{move || ctx.plan_mode.get().then_some(" · Plan")}</span>
                    </button>
                    <button
                        class="chip ctx-chip"
                        class:is-near=near_budget
                        aria-label="Context"
                        title=move || format!("Context: about {} tokens of a {} budget", tokens.get(), short_tokens(budget.get()))
                        on:click=move |_| ctx.context_open.set(true)
                    >
                        <span class="chip-icon ctx" aria-hidden="true"></span>
                        <span>{move || short_tokens(tokens.get())}<span class="chip-unit">" tok"</span></span>
                    </button>
                    <button
                        class="chip log-chip"
                        aria-label="Event log"
                        title=move || format!("Event log: {} events", event_count.get())
                        on:click=move |_| ctx.log_open.set(true)
                    >
                        <span class="chip-icon log" aria-hidden="true"></span>
                        <span>{move || event_count.get().to_string()}<span class="chip-unit">{move || if event_count.get() == 1 { " event" } else { " events" }}</span></span>
                    </button>
                    <Show when=move || ctx.facts.with(|f| f.files > 0)>
                        <button class="chip files-chip" aria-label="Workspace files" title="Workspace files and changes" on:click=move |_| ctx.files_open.set(Some(FilesTab::Files))>
                            <span class="chip-icon file" aria-hidden="true"></span>
                            <span>{move || ctx.facts.with(|f| f.files)}<span class="chip-unit">{move || if ctx.facts.with(|f| f.files) == 1 { " file" } else { " files" }}</span></span>
                        </button>
                    </Show>
                    <span class="composer-spacer"></span>
                    <Show when=move || streaming.get()>
                        <button class="chip pause-chip" aria-label="Pause" on:click=move |_| agent::pause(&ctx)>
                            <span class="pause-glyph" aria-hidden="true"></span>
                            <span>"Pause"</span>
                        </button>
                    </Show>
                    <Show when=move || paused_open.get()>
                        <button class="chip resume-chip" aria-label="Resume" on:click=move |_| agent::resume(&ctx)>
                            <span class="play-glyph" aria-hidden="true"></span>
                            <span>"Resume"</span>
                        </button>
                    </Show>
                    <Show when=move || queueing.get()>
                        <button class="send-btn queue-btn" aria-label="Send for the next step" on:click=move |_| submit()>
                            <span class="send-glyph" aria-hidden="true"></span>
                        </button>
                    </Show>
                    <button
                        class="send-btn"
                        class:is-stop=busy
                        disabled=move || !busy.get() && !has_text.get()
                        on:click=move |_| if busy.get_untracked() { agent::cancel(&ctx) } else { submit() }
                        aria-label=move || if busy.get() { "Stop" } else { "Send" }
                    >
                        <span class="send-glyph" class:is-stop=busy aria-hidden="true"></span>
                    </button>
                </div>
            </div>
            <div class="composer-foot"><span class="kbd-hint">{move || if ctx.prefs.with(|p| p.enter_sends) { "⏎ send · ".to_string() } else { format!("{}⏎ send · ", kit::mod_key()) }}</span>{move || if ctx.plan_mode.get() {
                "Plan first: nothing changes until you approve the plan"
            } else {
                match ctx.mode.get() {
                    ApprovalMode::ReadOnly => "Read-only: every write is blocked",
                    ApprovalMode::Ask => "Ask: writes wait for your approval",
                    ApprovalMode::Auto => "Auto: writes run without asking",
                }
            }}</div>
        </div>
    }
}

#[component]
fn ModeMenu(ctx: AppCtx) -> impl IntoView {
    let close = move || ctx.mode_menu_open.set(false);
    let options = ApprovalMode::ALL
        .iter()
        .map(|&m| {
            view! {
                <button
                    class="menu-item"
                    class:is-active=move || ctx.mode.get() == m
                    role="menuitemradio"
                    aria-checked=move || (ctx.mode.get() == m).to_string()
                    on:click=move |_| {
                        ctx.mode.set(m);
                        storage::save_mode(m, &ctx);
                        close();
                    }
                >
                    <span class=format!("menu-dot mode-{}", m.as_str()) aria-hidden="true"></span>
                    <span class="menu-text">
                        <span class="menu-title">{m.label()}</span>
                        <span class="menu-sub">{m.blurb()}</span>
                    </span>
                </button>
            }
        })
        .collect_view();
    view! {
        <div class="menu-layer">
            <button class="menu-scrim" tabindex="-1" aria-label="Close approval menu" on:click=move |_| close()></button>
            <div class="menu" role="menu" aria-label="Approval mode">
                <div class="menu-head">"Approval mode"</div>
                {options}
                <div class="menu-line"></div>
                <button class="menu-item plan-toggle" role="menuitemcheckbox" aria-checked=move || ctx.plan_mode.get().to_string()
                    on:click=move |_| { set_plan(&ctx, !ctx.plan_mode.get_untracked()); close(); }>
                    <span class="tick" class:is-done=move || ctx.plan_mode.get() aria-hidden="true"></span>
                    <span class="menu-text">
                        <span class="menu-title">"Plan first"</span>
                        <span class="menu-sub">"Look around, then propose a plan. Nothing changes until you approve it."</span>
                    </span>
                </button>
                <button class="menu-item web-toggle" role="menuitemcheckbox" aria-checked=move || ctx.prefs.with(|p| p.web).to_string()
                    on:click=move |_| { ctx.set_prefs(|p| p.web = !p.web); close(); }>
                    <span class="tick" class:is-done=move || ctx.prefs.with(|p| p.web) aria-hidden="true"></span>
                    <span class="menu-text">
                        <span class="menu-title">"Search the web"</span>
                        <span class="menu-sub">"The model may look things up. OpenRouter bills each search."</span>
                    </span>
                </button>
            </div>
        </div>
    }
}
