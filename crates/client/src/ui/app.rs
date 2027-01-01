//! App shell: header, banners, thread, composer, sheets; on wide screens the
//! chat list stays beside the chat and a preview can sit next to it. Mounts
//! into the `#app` element left by the boot shell.

use crate::js;
use crate::kit;
use crate::state::{keep_draft, with_current, AppCtx};
use crate::storage;
use crate::ui::actions::{is_dark, new_session};
use crate::ui::artifact::ArtifactView;
use crate::ui::composer::Composer;
use crate::ui::context_sheet::ContextSheet;
use crate::ui::drawer::{SessionDrawer, Sidebar};
use crate::ui::files_sheet::FilesSheet;
use crate::ui::log_sheet::LogSheet;
use crate::ui::palette::{Palette, Shortcuts};
use crate::ui::parts::short_model;
use crate::ui::settings_sheet::SettingsSheet;
use crate::ui::thread::Thread;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

pub fn mount() {
    js::setup_viewport_tracking();

    // Sessions live in IndexedDB (async): load them before the first render
    // so nothing can save over them. The static boot shell is visible meanwhile.
    wasm_bindgen_futures::spawn_local(async move {
        let boot = storage::boot().await;
        let document = js::document();
        // The boot shell's job is done once WASM boots: remove it so no stale
        // loading UI lingers under the app.
        if let Some(shell) = document.get_element_by_id("shell") {
            shell.remove();
        }
        let root = document
            .get_element_by_id("app")
            .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
            .unwrap_or_else(|| document.create_element("div").expect("div").dyn_into::<web_sys::HtmlElement>().expect("html element"));
        // forget(): the UnmountHandle owns the reactive root — dropping it would
        // unmount the app immediately after mount.
        leptos::mount::mount_to(root, move || view! { <App boot /> }).forget();
    });
}

/// Shortcuts that work anywhere. Each has a button too.
fn shortcuts(ctx: AppCtx) {
    js::on_keydown(move |e| {
        if e.default_prevented() || e.is_composing() {
            return;
        }
        let key = e.key();
        if key == "Escape" {
            if ctx.close_top() {
                e.prevent_default();
            }
            return;
        }
        if (e.meta_key() || e.ctrl_key()) && !e.alt_key() {
            match (key.to_lowercase().as_str(), e.shift_key()) {
                ("k", false) => ctx.palette_open.update(|o| *o = !*o),
                (",", false) => ctx.settings_open.set(true),
                ("o", true) => {
                    new_session(&ctx);
                    js::focus_composer();
                }
                ("b", false) => toggle_list(&ctx),
                _ => return,
            }
            e.prevent_default();
            return;
        }
        if e.meta_key() || e.ctrl_key() || e.alt_key() || js::in_text_field() || untrack(|| ctx.dialogs_open()) > 0 {
            return;
        }
        match key.as_str() {
            "?" => ctx.help_open.set(true),
            "/" => {
                ctx.draft.update(|d| {
                    if d.is_empty() {
                        d.push('/');
                    }
                });
                js::focus_composer();
            }
            _ => return,
        }
        e.prevent_default();
    });
}

fn toggle_list(ctx: &AppCtx) {
    if ctx.wide.get_untracked() {
        ctx.set_prefs(|p| p.sidebar = !p.sidebar);
    } else {
        ctx.drawer_open.update(|o| *o = !*o);
    }
}

#[component]
pub fn App(boot: storage::Boot) -> impl IntoView {
    let ctx = AppCtx::new(boot);
    provide_context(ctx);
    js::setup_pagehide_tracking(move || {
        keep_draft(&ctx);
        storage::flush(&ctx);
    });
    shortcuts(ctx);
    storage::follow_other_windows(ctx);
    ctx.wide.set(kit::watch_media("(min-width: 900px)", move |m| {
        ctx.wide.set(m);
        ctx.drawer_open.set(false);
    }));
    ctx.extra_wide.set(kit::watch_media("(min-width: 1240px)", move |m| ctx.extra_wide.set(m)));

    // Keep the latest output in view while streaming — only while the
    // reader is pinned to the bottom (tokens land without yanking).
    Effect::new(move |_| {
        ctx.transcript.track();
        ctx.live.track();
        ctx.stream.parts.with(|p| {
            if let Some(last) = p.last() {
                last.track();
            }
        });
        js::schedule_scroll_to_bottom(&ctx);
    });
    // Switching sessions lands at the latest message, unless a search hit
    // further up was picked.
    Effect::new(move |_| {
        ctx.current_id.track();
        if ctx.jump.get_untracked().is_none() {
            ctx.pinned.set(true);
            js::schedule_scroll_to_bottom(&ctx);
        }
    });
    // Look: theme and text size live on <html> so the sheets follow too.
    let device_light = RwSignal::new(false);
    device_light.set(kit::watch_media("(prefers-color-scheme: light)", move |m| device_light.set(m)));
    let look = Memo::new(move |_| {
        device_light.track();
        ctx.prefs.with(|p| (is_dark(p.theme), p.text))
    });
    Effect::new(move |_| {
        let (dark, text) = look.get();
        js::set_theme(if dark { "dark" } else { "light" }, text, if dark { "#1b1a18" } else { "#faf9f5" });
    });
    Effect::new(move |_| kit::dialogs(ctx.dialogs_open()));
    // The turn-wide yes ends with its turn.
    Effect::new(move |_| {
        if !ctx.busy() {
            ctx.turn_allow.set(None);
        }
    });

    let title = Memo::new(move |_| with_current(&ctx, |s| s.title.clone()).unwrap_or_default());
    let model = move || short_model(&ctx.model.get());
    let busy = Memo::new(move |_| ctx.busy());
    let side = Memo::new(move |_| ctx.wide.get() && ctx.prefs.with(|p| p.sidebar));
    let docked = move || ctx.extra_wide.get();

    view! {
        <div class="app" class:is-streaming=busy class:has-side=side class:wrap-code=move || ctx.prefs.with(|p| p.wrap_code)>
            {move || side.get().then(|| view! { <Sidebar ctx=ctx /> })}
            <div class="chat">
                <header class="topbar">
                    <button class="icon-btn ghost" aria-label="Sessions" aria-expanded=move || (side.get() || ctx.drawer_open.get()).to_string() on:click=move |_| toggle_list(&ctx)>
                        <span class="icon-menu" aria-hidden="true"></span>
                    </button>
                    <button class="model-chip" aria-label="Model and connection settings" on:click=move |_| ctx.settings_open.set(true)>
                        <span class="topbar-title" aria-live="polite">{title}</span>
                        <span class="model-line">
                            <span class="chip-dot" class:is-live=busy aria-hidden="true"></span>
                            <span class="model-name">{model}</span>
                            <span class="chev" aria-hidden="true"></span>
                        </span>
                    </button>
                    <button class="icon-btn ghost" aria-label="New chat" on:click=move |_| new_session(&ctx)>
                        <span class="icon-new" aria-hidden="true"></span>
                    </button>
                </header>

                <Show when=move || ctx.connected_hint_needed()>
                    <button class="banner banner-connect" on:click=move |_| ctx.settings_open.set(true)>
                        "No proxy connected — tap to set the proxy URL and access token."
                    </button>
                </Show>
                <Show when=move || ctx.storage_error.with(|e| e.is_some())>
                    <div class="banner banner-warn" role="status">
                        {move || ctx.storage_error.get().unwrap_or_default()}
                    </div>
                </Show>
                <Show when=move || ctx.notes.with(|n| !n.is_empty())>
                    <div class="banner banner-note" role="status">
                        <ul>
                            {move || ctx.notes.get().into_iter().map(|n| view! { <li>{n}</li> }).collect::<Vec<_>>()}
                        </ul>
                        <button class="mini-btn" on:click=move |_| ctx.notes.update(|n| n.clear())>"Dismiss"</button>
                    </div>
                </Show>

                <Thread ctx=ctx />
                <Composer ctx=ctx />
            </div>
            {move || if docked() { ctx.artifact.get().map(|artifact| view! { <ArtifactView ctx=ctx artifact docked=true /> }) } else { None }}
            {move || ctx.toast.get().map(|t| { let has_undo = t.undo.is_some(); view! {
                <div class="toast" class:has-undo=has_undo role="status" aria-live="polite">
                    <span>{t.text}</span>
                    {t.undo.map(|undo| view! { <button on:click=move |_| undo()>"Undo"</button> })}
                </div>
            }})}
        </div>

        // Overlays unmount fully on close (DESIGN.md §7).
        {move || ctx.drawer_open.get().then(|| view! { <SessionDrawer ctx=ctx /> })}
        {move || ctx.settings_open.get().then(|| view! { <SettingsSheet ctx=ctx /> })}
        {move || ctx.context_open.get().then(|| view! { <ContextSheet ctx=ctx /> })}
        {move || ctx.log_open.get().then(|| view! { <LogSheet ctx=ctx /> })}
        {move || ctx.files_open.get().map(|tab| view! { <FilesSheet ctx=ctx tab /> })}
        {move || if docked() { None } else { ctx.artifact.get().map(|artifact| view! { <ArtifactView ctx=ctx artifact docked=false /> }) }}
        {move || ctx.palette_open.get().then(|| view! { <Palette ctx=ctx /> })}
        {move || ctx.help_open.get().then(|| view! { <Shortcuts ctx=ctx /> })}
    }
}
