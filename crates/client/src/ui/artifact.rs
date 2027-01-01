//! Artifact view: fenced code as text, HTML in a sandboxed iframe
//! (`sandbox="allow-scripts"`, NO `allow-same-origin` — model HTML can never
//! touch parent storage or the access token). A sheet on a phone, a panel
//! beside the chat on a very wide screen. Unmounts on close.

use crate::agent;
use crate::js;
use crate::kit;
use crate::state::{with_current, AppCtx, Artifact};
use crate::ui::md::code_view;
use crate::ui::parts::lang_of;
use harness_core::bundle;
use harness_core::workspace::Workspace;
use leptos::prelude::*;

/// The page check, in words.
#[derive(Clone)]
struct Checked {
    ok: bool,
    lines: Vec<String>,
}

#[component]
pub fn ArtifactView(ctx: AppCtx, artifact: Artifact, docked: bool) -> impl IntoView {
    let show_source = RwSignal::new(false);
    // Claude-style artifact view: the sheet can take the whole screen.
    let full = RwSignal::new(false);
    let phone = RwSignal::new(false);
    let run = RwSignal::new(0u32);
    let checked = RwSignal::new(None::<Checked>);
    let (title, lang, body, is_html) = match artifact {
        Artifact::Code { lang, body } => (format!("{lang} artifact"), lang, body, false),
        Artifact::Html { title, body } => (title, "html".to_string(), body, true),
    };
    let file_name = if title.contains('.') {
        title.rsplit('/').next().unwrap_or("file.txt").to_string()
    } else if is_html {
        "preview.html".to_string()
    } else {
        format!("code.{}", if lang.is_empty() || lang.contains(' ') { "txt" } else { &lang })
    };
    let lang = if title.contains('.') { lang_of(&title) } else { lang };
    // A workspace page comes with the scripts and styles it links to, and
    // follows along when the agent changes any of them.
    let path = StoredValue::new(title.clone());
    let body = RwSignal::new(body);
    let files = Memo::new(move |_| {
        if !is_html {
            return Workspace::default();
        }
        with_current(&ctx, |s| Workspace::derive(&s.events)).filter(|w| path.with_value(|p| w.files.contains_key(p))).unwrap_or_default()
    });
    Effect::new(move |before: Option<Option<std::sync::Arc<str>>>| {
        let now = files.with(|w| path.with_value(|p| w.get(p).cloned()));
        if let (Some(Some(old)), Some(new)) = (&before, &now) {
            if old != new {
                body.set(new.to_string());
            }
        }
        now
    });
    let whole = Memo::new(move |_| files.with(|w| body.with(|b| path.with_value(|p| bundle::page(b, p, w)))));
    let lang = StoredValue::new(lang);
    let close = move |_| ctx.artifact.set(None);

    let content = move || {
        if is_html && !show_source.get() {
            run.track();
            view! {
                <iframe class="artifact-frame" class:is-phone=move || phone.get() sandbox="allow-scripts" title="HTML preview" srcdoc=whole.get()></iframe>
            }
            .into_any()
        } else {
            view! { <pre class="artifact-pre" tabindex="0">{body.with(|b| lang.with_value(|l| code_view(l, b)))}</pre> }.into_any()
        }
    };
    let check = move |_| {
        checked.set(None);
        wasm_bindgen_futures::spawn_local(async move {
            let r = kit::check_page(&whole.get_untracked(), "").await;
            let ok = r.errors.is_empty();
            let lines = if ok { r.logs.into_iter().take(5).collect() } else { r.errors };
            checked.try_set(Some(Checked { ok, lines }));
        });
    };
    let name_for_fix = title.clone();
    let fix = move |lines: Vec<String>| {
        let text = format!("The page {name_for_fix} reports these errors:\n\n{}\n\nPlease find the cause and fix it.", lines.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n"));
        ctx.artifact.set(None);
        agent::send(&ctx, text);
    };

    let inner = view! {
        <section class="sheet artifact-sheet" class:is-full=move || full.get() class:is-docked=docked>
            <header class="sheet-head">
                <h2>{title.clone()}</h2>
                <div class="sheet-head-actions">
                    <button
                        class="mini-btn full-btn"
                        aria-label=move || if full.get() { "Exit full screen" } else { "Open full screen" }
                        aria-pressed=move || full.get().to_string()
                        on:click=move |_| full.update(|v| *v = !*v)
                    >
                        <span class=move || if full.get() { "full-glyph is-exit" } else { "full-glyph" } aria-hidden="true"></span>
                    </button>
                    {is_html.then(|| view! {
                        <button class="mini-btn" on:click=move |_| show_source.update(|v| *v = !*v)>
                            {move || if show_source.get() { "Render" } else { "Source" }}
                        </button>
                    })}
                    <button class="icon-btn" aria-label="Close" on:click=close>
                        <span class="icon-close" aria-hidden="true"></span>
                    </button>
                </div>
            </header>
            <div class="artifact-body">{content}</div>
            {move || checked.get().map(|c| {
                let (fix, lines) = (fix.clone(), c.lines.clone());
                view! {
                    <div class="check" class:is-err=!c.ok role="status">
                        <strong>{if c.ok { "No errors when it starts" } else { "Errors when it starts" }}</strong>
                        {(!c.lines.is_empty()).then(|| view! { <ul>{c.lines.iter().map(|l| view! { <li>{l.clone()}</li> }).collect::<Vec<_>>()}</ul> })}
                        {(!c.ok).then(|| view! { <button class="mini-btn" on:click=move |_| fix(lines.clone())>"Ask for a fix"</button> })}
                    </div>
                }
            })}
            <footer class="sheet-foot">
                <button class="secondary-btn" on:click=move |_| js::copy_text(ctx, body.get_untracked())>"Copy"</button>
                <button class="secondary-btn" on:click=move |_| kit::save_text(&file_name, &body.get_untracked(), "text/plain")>"Download"</button>
                {is_html.then(|| view! {
                    <button class="secondary-btn" on:click=check>"Check"</button>
                    <button class="secondary-btn" on:click=move |_| run.update(|n| *n += 1)>"Reload"</button>
                    <button class="secondary-btn phone-btn" aria-pressed=move || phone.get().to_string() on:click=move |_| phone.update(|p| *p = !*p)>
                        {move || if phone.get() { "Full width" } else { "Phone width" }}
                    </button>
                })}
            </footer>
        </section>
    };
    if docked {
        view! { <aside class="dock" class:is-full=move || full.get() aria-label=title>{inner}</aside> }.into_any()
    } else {
        view! {
            <div class="overlay" role="dialog" aria-modal="true" aria-label=title>
                <button class="overlay-backdrop" tabindex="-1" aria-label="Close artifact" on:click=close></button>
                {inner}
            </div>
        }
        .into_any()
    }
}
