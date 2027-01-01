//! Command palette (⌘K) and the list of shortcuts.

use crate::js;
use crate::kit;
use crate::state::{open_chat, AppCtx};
use crate::ui::actions;
use crate::ui::drawer::{hit_text, open_hit};
use crate::ui::parts::{when, Sheet};
use harness_core::commands::{matching, CommandSpec};
use harness_core::search::{search, Hit};
use leptos::prelude::*;

#[derive(Clone)]
enum Entry {
    Command(&'static CommandSpec),
    Chat { id: String, title: String, at: f64 },
    Hit(Hit),
}

/// "mod+shift+o" the way this device writes it.
pub fn keys(spec: &str) -> String {
    let mac = kit::is_mac();
    spec.split('+')
        .map(|k| match (k, mac) {
            ("mod", true) => "⌘".to_string(),
            ("mod", false) => "Ctrl ".to_string(),
            ("shift", true) => "⇧".to_string(),
            ("shift", false) => "Shift ".to_string(),
            (k, _) => k.to_uppercase(),
        })
        .collect()
}

#[component]
pub fn Palette(ctx: AppCtx) -> impl IntoView {
    let query = RwSignal::new(ctx.palette_query.get_untracked());
    ctx.palette_query.set(String::new());
    let at = RwSignal::new(0usize);
    let close = move || ctx.palette_open.set(false);
    let entries = Signal::derive(move || {
        let q = query.get();
        let q = q.trim();
        let mut out: Vec<Entry> = matching(q).into_iter().filter(|c| c.name != "search").map(Entry::Command).collect();
        ctx.sessions.with(|all| {
            let low = q.to_lowercase();
            let chats = all.iter().filter(|s| !s.events.is_empty() && (q.is_empty() || s.title.to_lowercase().contains(&low)));
            out.extend(chats.take(6).map(|s| Entry::Chat { id: s.id.clone(), title: s.title.clone(), at: s.updated_at }));
            if q.chars().count() > 1 {
                out.extend(search(all, q, 3, 30).into_iter().filter(|h| h.seq.is_some()).map(Entry::Hit));
            }
        });
        out
    });
    let pick = move |e: Entry| {
        close();
        match e {
            Entry::Command(c) => actions::run(&ctx, c.id, ""),
            Entry::Chat { id, .. } => open_chat(&ctx, &id),
            Entry::Hit(h) => open_hit(&ctx, &h),
        }
    };
    let on_key = move |e: leptos::ev::KeyboardEvent| {
        let n = entries.with_untracked(Vec::len).max(1);
        match e.key().as_str() {
            "ArrowDown" => at.update(|i| *i = (*i + 1) % n),
            "ArrowUp" => at.update(|i| *i = (*i + n - 1) % n),
            "Enter" => {
                if let Some(e) = entries.with_untracked(|all| all.get(at.get_untracked()).cloned()) {
                    pick(e);
                }
            }
            _ => return,
        }
        e.prevent_default();
        js::show_active(".palette-list .is-active");
    };
    let list = move || {
        let mut head = "";
        let all = entries.get();
        if all.is_empty() {
            return view! { <p class="field-hint">"No command or chat matches."</p> }.into_any();
        }
        all.into_iter()
            .enumerate()
            .map(|(i, e)| {
                let group = match &e {
                    Entry::Command(_) => "Commands",
                    Entry::Chat { .. } => "Chats",
                    Entry::Hit(_) => "Messages",
                };
                let title = (group != head).then(|| view! { <div class="list-head">{group}</div> });
                head = group;
                let body = match &e {
                    Entry::Command(c) => view! {
                        <span class="menu-text"><span class="menu-title">{c.title}</span><span class="menu-sub">{c.about}</span></span>
                        {(!c.keys.is_empty()).then(|| view! { <kbd class="kbd-hint">{keys(c.keys)}</kbd> })}
                    }
                    .into_any(),
                    Entry::Chat { title, at, .. } => view! {
                        <span class="menu-text"><span class="menu-title">{title.clone()}</span></span><span class="session-meta">{when(*at)}</span>
                    }
                    .into_any(),
                    Entry::Hit(h) => view! {
                        <span class="menu-text"><span class="menu-sub">{format!("{} · {}", h.title, h.who)}</span>{hit_text(h)}</span>
                    }
                    .into_any(),
                };
                view! {
                    {title}
                    <button class="menu-item" id=format!("pal-{i}") role="option" tabindex="-1" class:is-active=move || at.get() == i
                        aria-selected=move || (at.get() == i).to_string() on:click=move |_| pick(e.clone())>{body}</button>
                }
            })
            .collect::<Vec<_>>()
            .into_any()
    };
    view! {
        <div class="overlay is-top" role="dialog" aria-modal="true" aria-label="Commands and search">
            <button class="overlay-backdrop" tabindex="-1" aria-label="Close commands" on:click=move |_| close()></button>
            <section class="palette">
                <div class="palette-top">
                    <input class="field-input" data-autofocus="" type="search" placeholder="Type a command or search all chats" autocomplete="off" spellcheck="false"
                        role="combobox" aria-expanded="true" aria-controls="pal-list" aria-label="Type a command or search all chats"
                        aria-activedescendant=move || format!("pal-{}", at.get())
                        bind:value=query on:input=move |_| at.set(0) on:keydown=on_key />
                    <button class="icon-btn" aria-label="Close" on:click=move |_| close()><span class="icon-close" aria-hidden="true"></span></button>
                </div>
                <div class="palette-list" id="pal-list" role="listbox" aria-label="Results">{list}</div>
            </section>
        </div>
    }
}

#[component]
pub fn Shortcuts(ctx: AppCtx) -> impl IntoView {
    let enter = ctx.prefs.with_untracked(|p| p.enter_sends);
    let rows = [
        (if enter { "Enter" } else { "mod+⏎" }, "Send the message"),
        (if enter { "shift+⏎" } else { "Enter" }, "New line"),
        ("/", "Commands, when the message box is empty"),
        ("↑", "Edit your last message, when the box is empty"),
        ("mod+k", "Commands and search"),
        ("mod+shift+o", "New chat"),
        ("mod+b", "Show or hide the chat list"),
        ("mod+,", "Settings"),
        ("Esc", "Close what is on top"),
        ("?", "This list"),
    ];
    view! {
        <Sheet title="Keyboard shortcuts" class="help-sheet" on_close=Callback::new(move |_| ctx.help_open.set(false))>
            <div class="sheet-body">
                <dl class="keys">
                    {rows.into_iter().map(|(k, what)| view! { <div><dt><kbd>{if k.contains('+') { keys(k) } else { k.to_string() }}</kbd></dt><dd>{what}</dd></div> }).collect::<Vec<_>>()}
                </dl>
                <p class="field-hint">"Everything here also has a button, so nothing needs a keyboard."</p>
            </div>
        </Sheet>
    }
}
