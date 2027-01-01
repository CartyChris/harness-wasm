//! Settings: the Connect card (proxy base URL + access token only, never an
//! OpenRouter key field), the locked model picker with a best-effort live
//! list, how the agent works, how the app looks, and chat data. Connection
//! and model apply on Save; everything else applies at once. Unmounts fully
//! on close.

use crate::js;
use crate::kit;
use crate::net;
use crate::state::{show_toast, AppCtx};
use crate::storage::{self, Theme};
use crate::ui::actions::save_chat;
use crate::ui::parts::{plural, short_model, short_tokens, Choice, Sheet, Switch};
use harness_core::context::BUDGETS;
use harness_core::permissions::{decide, mode_default, ApprovalMode, Permission};
use harness_core::sse::ModelInfo;
use harness_core::tools::{ToolKind, REGISTRY};
use harness_core::{normalize_model_input, Settings};
use leptos::prelude::*;
use std::sync::Arc;
use wasm_bindgen::JsCast;

#[derive(Clone, PartialEq)]
enum ListState {
    Idle,
    Loading,
    Loaded,
    Failed(String),
}

const SECTIONS: [&str; 6] = ["Connect", "Model", "Agent", "Tools", "Look", "Chats"];
/// Rows of the model list put in the page; typing narrows it down.
const MODEL_ROWS: usize = 40;

#[component]
pub fn SettingsSheet(ctx: AppCtx) -> impl IntoView {
    let initial = ctx.settings.get_untracked();
    let base_url = RwSignal::new(initial.base_url);
    let token = RwSignal::new(initial.token);
    let model_input = RwSignal::new(ctx.model.get_untracked());
    let health_note = RwSignal::new(None::<String>);
    let show_token = RwSignal::new(false);
    let typed = move || Settings {
        base_url: base_url.get_untracked().trim().trim_end_matches('/').to_string(),
        token: token.get_untracked().trim().to_string(),
    };

    let save = move |_| {
        if let Some(model) = normalize_model_input(&model_input.get_untracked()) {
            if model != ctx.model.get_untracked() {
                ctx.set_prefs(|p| {
                    p.recent_models.retain(|m| *m != model);
                    p.recent_models.insert(0, model.clone());
                    p.recent_models.truncate(5);
                });
            }
            ctx.model.set(model.clone());
            storage::save_model(&model, &ctx);
        }
        let settings = typed();
        ctx.settings.set(settings.clone());
        storage::save_settings(&settings, &ctx);
        ctx.settings_open.set(false);
    };
    let test_health = move |_| {
        health_note.set(Some("Checking…".to_string()));
        wasm_bindgen_futures::spawn_local(async move {
            let note = match net::health(&typed()).await {
                Ok(true) => "Proxy is up.".to_string(),
                Ok(false) => "Proxy responded but not healthy.".to_string(),
                Err(err) => err.words(),
            };
            health_note.try_set(Some(note));
        });
    };
    let go = move |name: &'static str| js::scroll_to_id(&format!("set-{name}"));
    if let Some(at) = ctx.settings_at.get_untracked() {
        ctx.settings_at.set(None);
        go(at);
    }
    let pills = SECTIONS.map(|s| view! { <button class="pill" on:click=move |_| go(s)>{s}</button> }).collect_view();

    view! {
        <Sheet title="Settings" class="settings-sheet" on_close=Callback::new(move |_| ctx.settings_open.set(false))>
            <nav class="pills" aria-label="Sections">{pills}</nav>
            <div class="sheet-body">
                <div class="sec-title" id="set-Connect">"Connect"</div>
                <label class="field">
                    <span class="field-label">"Proxy URL"</span>
                    <input
                        class="field-input"
                        type="url"
                        inputmode="url"
                        autocomplete="off"
                        spellcheck="false"
                        placeholder="https://your-harness.vercel.app (blank = same host)"
                        bind:value=base_url
                    />
                    <span class="field-hint">"The Harness proxy that holds the OpenRouter key. Never put an OpenRouter key on this phone."</span>
                </label>

                <div class="field">
                    <label class="field-label" for="access-token">"Access token"</label>
                    // Masked by default: it is a shared secret and shows up
                    // in screenshots / over a shoulder otherwise.
                    <div class="pw-row">
                        <input
                            id="access-token"
                            class="field-input"
                            type=move || if show_token.get() { "text" } else { "password" }
                            autocomplete="off"
                            autocapitalize="off"
                            spellcheck="false"
                            placeholder="Bearer token for your proxy"
                            bind:value=token
                        />
                        <button
                            class="pw-toggle"
                            type="button"
                            aria-label=move || if show_token.get() { "Hide access token" } else { "Show access token" }
                            aria-pressed=move || show_token.get().to_string()
                            on:click=move |_| show_token.update(|v| *v = !*v)
                        >
                            {move || if show_token.get() { "Hide" } else { "Show" }}
                        </button>
                    </div>
                    <span class="field-hint">"This is your proxy's shared secret — not an OpenRouter key."</span>
                </div>

                <button class="secondary-btn" on:click=test_health>"Test proxy"</button>
                <Show when=move || health_note.get().is_some()>
                    <div class="health-note" role="status">{move || health_note.get().unwrap_or_default()}</div>
                </Show>

                <ModelSettings ctx=ctx model_input typed=Callback::new(move |_| typed()) />
                <AgentSettings ctx=ctx />
                <LookSettings ctx=ctx />
                <ChatData ctx=ctx />
            </div>

            <footer class="sheet-foot">
                <button class="primary-btn" on:click=save>"Save"</button>
            </footer>
        </Sheet>
    }
}

fn price(m: &ModelInfo) -> String {
    let one = |v: f64| if v >= 1.0 || v == 0.0 { format!("${v:.0}") } else { format!("${v:.2}") };
    let mut parts = Vec::new();
    match m.price {
        Some((0.0, 0.0)) => parts.push("free".to_string()),
        Some((i, o)) => parts.push(format!("{} in, {} out per 1M", one(i), one(o))),
        None => {}
    }
    if m.context > 0 {
        parts.push(format!("{} context", short_tokens(m.context as usize)));
    }
    if m.vision {
        parts.push("sees pictures".into());
    }
    if !m.tools {
        parts.push("no tools".into());
    }
    parts.join(" · ")
}

#[component]
fn ModelSettings(ctx: AppCtx, model_input: RwSignal<String>, typed: Callback<(), Settings>) -> impl IntoView {
    let list = RwSignal::new(if ctx.models.with_untracked(|m| m.is_some()) { ListState::Loaded } else { ListState::Idle });
    let filter = RwSignal::new(String::new());
    let load = move |_| {
        list.set(ListState::Loading);
        wasm_bindgen_futures::spawn_local(async move {
            match net::fetch_models(&typed.run(())).await {
                Ok(models) => {
                    ctx.models.set(Some(Arc::new(models)));
                    list.try_set(ListState::Loaded);
                }
                Err(err) => {
                    list.try_set(ListState::Failed(err.words()));
                }
            }
        });
    };
    let count = move || ctx.models.with(|m| m.as_ref().map(|m| m.len()).unwrap_or(0));
    let list_status = move || match list.get() {
        ListState::Idle => "Any OpenRouter model id works. Load the list to pick one and see prices.".to_string(),
        ListState::Loading => "Loading model list…".to_string(),
        ListState::Loaded => format!("{} models available. Locked model unchanged.", count()),
        ListState::Failed(reason) => format!("List unavailable — {reason}. Keeping locked model."),
    };
    let rows = move || {
        let q = filter.get().to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        let all = ctx.models.get()?;
        let mut hits = all.iter().filter(|m| {
            let hay = format!("{} {}", m.id, m.name).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        });
        let shown = hits
            .by_ref()
            .take(MODEL_ROWS)
            .map(|m| {
                let id = m.id.clone();
                let same = m.id.clone();
                let on = Memo::new(move |_| model_input.with(|i| *i == same));
                view! {
                    <button class="model-row" class:is-active=on aria-pressed=move || on.get().to_string() on:click=move |_| model_input.set(id.clone())>
                        <span class="model-id">{m.id.clone()}</span>
                        <span class="session-meta">{price(m)}</span>
                    </button>
                }
            })
            .collect_view();
        let more = hits.count();
        Some(view! {
            <input class="field-input" type="search" placeholder="Filter the list: free, claude, vision…" aria-label="Filter models" bind:value=filter />
            <div class="model-list" role="group" aria-label="Models">
                {shown}
                {(more > 0).then(|| view! { <p class="field-hint">{format!("{more} more. Type to narrow it down.")}</p> })}
            </div>
        })
    };
    let recent = move || {
        let all = ctx.prefs.with(|p| p.recent_models.clone());
        (all.len() > 1).then(|| {
            let chips = all
                .into_iter()
                .map(|m| {
                    let id = m.clone();
                    view! { <button class="pill" title=m.clone() on:click=move |_| model_input.set(id.clone())>{short_model(&m)}</button> }
                })
                .collect_view();
            view! { <div class="pills is-wrap" aria-label="Recent models">{chips}</div> }
        })
    };

    let next = RwSignal::new(String::new());
    let add = move || {
        if let Some(m) = normalize_model_input(&next.get_untracked()) {
            ctx.set_prefs(|p| {
                if !p.fallbacks.contains(&m) && p.fallbacks.len() < 5 {
                    p.fallbacks.push(m);
                }
            });
            next.set(String::new());
        }
    };
    let fallbacks = move || {
        ctx.prefs
            .with(|p| p.fallbacks.clone())
            .into_iter()
            .enumerate()
            .map(|(i, m)| {
                view! {
                    <li><span class="model-id">{m.clone()}</span>
                        <button class="mini-btn" aria-label=format!("Remove {m}") on:click=move |_| ctx.set_prefs(|p| { if i < p.fallbacks.len() { p.fallbacks.remove(i); } })>"Remove"</button></li>
                }
            })
            .collect_view()
    };

    view! {
        <div class="sec-title" id="set-Model">"Model"</div>
        <div class="field">
            <div class="field-row">
                <span class="field-label">"Model (locked)"</span>
                <button class="mini-btn" on:click=load>"Load list"</button>
            </div>
            <input
                class="field-input"
                type="text"
                autocomplete="off"
                autocapitalize="off"
                spellcheck="false"
                list="model-ids"
                placeholder="x-ai/grok-4.7"
                aria-label="Model"
                bind:value=model_input
            />
            <datalist id="model-ids">
                {move || ctx.models.get().map(|all| all.iter().map(|m| view! { <option value=m.id.clone() /> }).collect_view())}
            </datalist>
            <span class="field-hint" role="status">{list_status}</span>
            {recent}
            {rows}
        </div>
        <div class="field">
            <span class="field-label">"If it fails, go on with"</span>
            <ol class="fallbacks">{fallbacks}</ol>
            <form class="own-answer" on:submit=move |e| { e.prevent_default(); add(); }>
                <input class="field-input" type="text" autocomplete="off" autocapitalize="off" spellcheck="false" list="model-ids" placeholder="openai/gpt-5" aria-label="Add a fallback model" bind:value=next />
                <button class="mini-btn add-fallback" type="submit">"Add"</button>
            </form>
            <span class="field-hint">"Tried in this order when the locked model is down, out of credit or refused. Each switch is shown in the chat. Empty = never switch."</span>
        </div>
        <Choice label="Thinking effort" hint="For models that think first. Default leaves it to the model."
            options=[("", "Default"), ("low", "Low"), ("medium", "Medium"), ("high", "High")].map(|(v, t)| (v, t.to_string())).to_vec()
            value=Signal::derive(move || ctx.prefs.with(|p| match p.effort.as_str() { "low" => "low", "medium" => "medium", "high" => "high", _ => "" }))
            set=Callback::new(move |v: &'static str| ctx.set_prefs(|p| p.effort = v.to_string())) />
        <Choice label="Temperature" hint="Lower is steadier, higher is more varied. Some models ignore it."
            options=vec![(None, "Default".to_string()), (Some(0u8), "0".to_string()), (Some(3), "0.3".to_string()), (Some(7), "0.7".to_string()), (Some(10), "1".to_string())]
            value=Signal::derive(move || ctx.prefs.with(|p| p.temperature.map(|t| (t * 10.0).round() as u8)))
            set=Callback::new(move |v: Option<u8>| ctx.set_prefs(|p| p.temperature = v.map(|t| f64::from(t) / 10.0))) />
    }
}

/// Approval mode (codex) + per-tool allow / ask / deny (opencode). These
/// apply immediately — they gate the very next tool call.
#[component]
fn AgentSettings(ctx: AppCtx) -> impl IntoView {
    let modes = ApprovalMode::ALL
        .iter()
        .map(|&m| {
            view! {
                <button
                    class="seg-btn"
                    class:is-active=move || ctx.mode.get() == m
                    aria-pressed=move || (ctx.mode.get() == m).to_string()
                    on:click=move |_| {
                        ctx.mode.set(m);
                        storage::save_mode(m, &ctx);
                    }
                >
                    {m.label()}
                </button>
            }
        })
        .collect_view();
    let tool_rows = REGISTRY
        .iter()
        .map(|spec| {
            let name = spec.name;
            let kind = match spec.kind {
                ToolKind::Write => "write",
                ToolKind::Run => "run",
                _ => "read",
            };
            let effective = move || {
                let p = decide(spec, ctx.mode.get(), &ctx.rules.get());
                let source = if ctx.rules.with(|r| r.get(name).is_some()) && !(ctx.mode.get() == ApprovalMode::ReadOnly && kind != "read") {
                    "rule"
                } else {
                    "mode"
                };
                format!("→ {} ({source})", p.label())
            };
            let choices = [None, Some(Permission::Allow), Some(Permission::Ask), Some(Permission::Deny)]
                .into_iter()
                .map(|choice| {
                    let label = match choice {
                        None => "Default",
                        Some(p) => p.label(),
                    };
                    let active = move || ctx.rules.with(|r| r.get(name)) == choice;
                    let class = match choice {
                        Some(Permission::Allow) => "seg-btn sm allow",
                        Some(Permission::Ask) => "seg-btn sm ask",
                        Some(Permission::Deny) => "seg-btn sm deny",
                        None => "seg-btn sm",
                    };
                    view! {
                        <button
                            class=class
                            class:is-active=active
                            aria-pressed=move || active().to_string()
                            aria-label=format!("{name}: {label}")
                            on:click=move |_| {
                                ctx.rules.update(|r| r.set(name, choice));
                                storage::save_rules(&ctx.rules.get_untracked(), &ctx);
                            }
                        >
                            {label}
                        </button>
                    }
                })
                .collect_view();
            let default_hint = move || format!("default: {}", mode_default(spec, ctx.mode.get()).label());
            view! {
                <div class="perm-row" data-tool=name>
                    <div class="perm-head">
                        <code class="perm-name">{name}</code>
                        <span class=format!("perm-kind {kind}")>{kind}</span>
                        <span class="perm-eff">{effective}</span>
                    </div>
                    <div class="seg perm-seg">{choices}</div>
                    <div class="field-hint">{default_hint}</div>
                </div>
            }
        })
        .collect_view();
    let instructions = RwSignal::new(ctx.prefs.with_untracked(|p| p.instructions.clone()));
    view! {
        <div class="sec-title" id="set-Agent">"Agent"</div>
        <div class="field">
            <span class="field-label">"Approval mode"</span>
            <div class="seg mode-seg">{modes}</div>
            <span class="field-hint">{move || ctx.mode.get().blurb()}</span>
        </div>
        <label class="field">
            <span class="field-label">"Your instructions"</span>
            <textarea class="field-input instructions" rows="3" maxlength="4000" placeholder="Anything it should always know or do, in every chat." bind:value=instructions
                on:change=move |_| ctx.set_prefs(|p| p.instructions = instructions.get_untracked().trim().to_string())></textarea>
            <span class="field-hint">"For one chat only, add an AGENTS.md to its workspace instead."</span>
        </label>
        <Choice label="Steps per turn" hint="How many times it may think and use tools before it stops and checks in."
            options=[8u32, 16, 32, 64].map(|n| (n, n.to_string())).to_vec()
            value=Signal::derive(move || ctx.prefs.with(|p| p.max_steps))
            set=Callback::new(move |v| ctx.set_prefs(|p| p.max_steps = v)) />
        <Choice label="Context budget" hint="Tokens one request may carry. More remembers more of a long chat and costs more per step."
            options=BUDGETS.map(|n| (n, format!("{}k", n / 1000))).to_vec()
            value=Signal::derive(move || ctx.prefs.with(|p| p.budget))
            set=Callback::new(move |v| ctx.set_prefs(|p| p.budget = v)) />
        <Choice label="Spending limit per reply" hint="A long run stops here and waits for you. Works with models that report their cost."
            options=vec![(None, "None".to_string()), (Some(25u32), "$0.25".to_string()), (Some(100), "$1".to_string()), (Some(500), "$5".to_string())]
            value=Signal::derive(move || ctx.prefs.with(|p| p.turn_usd.map(|u| (u * 100.0).round() as u32)))
            set=Callback::new(move |v: Option<u32>| ctx.set_prefs(|p| p.turn_usd = v.map(|c| f64::from(c) / 100.0))) />
        <Switch label="Search the web" hint="The model may search and read pages through OpenRouter, which bills each search (about a cent or less). The words it searches for go to the search service."
            on=Signal::derive(move || ctx.prefs.with(|p| p.web)) set=Callback::new(move |v| ctx.set_prefs(|p| p.web = v)) />
        <Switch label="Sum up long chats" hint="When a chat outgrows its budget, older messages are summed up by the model instead of being left out. Costs one extra request."
            on=Signal::derive(move || ctx.prefs.with(|p| p.auto_compact)) set=Callback::new(move |v| ctx.set_prefs(|p| p.auto_compact = v)) />
        <Switch label="Pick up dropped replies" hint="When the connection drops mid-reply, continue it from where it stopped (twice per step at most)."
            on=Signal::derive(move || ctx.prefs.with(|p| p.reconnect)) set=Callback::new(move |v| ctx.set_prefs(|p| p.reconnect = v)) />
        <Switch label="Keep the screen on" hint="Only while a reply is running, so the phone doesn't sleep and cut it off."
            on=Signal::derive(move || ctx.prefs.with(|p| p.keep_awake)) set=Callback::new(move |v| ctx.set_prefs(|p| p.keep_awake = v)) />
        <Switch label="Notify me" hint="When it finishes or needs you while this page is in the background."
            on=Signal::derive(move || ctx.prefs.with(|p| p.notify)) set=Callback::new(move |v: bool| {
                if !v {
                    ctx.set_prefs(|p| p.notify = false);
                    return;
                }
                wasm_bindgen_futures::spawn_local(async move {
                    let ok = kit::ask_notify().await;
                    ctx.set_prefs(|p| p.notify = ok);
                    if !ok {
                        show_toast(&ctx, "This browser does not allow notifications here");
                    }
                });
            }) />
        <div class="sec-title" id="set-Tools">"Tools"</div>
        <Switch label="Workspace tools" hint="Tools act only on a workspace on this device — no shell, no network. Turn off for models without tool support."
            on=ctx.tools_enabled set=Callback::new(move |v| {
                ctx.tools_enabled.set(v);
                storage::save_tools_enabled(v, &ctx);
            }) />
        <div class="field">
            <span class="field-label">"Tool permissions"</span>
            <div class="perm-list">{tool_rows}</div>
        </div>
    }
}

#[component]
fn LookSettings(ctx: AppCtx) -> impl IntoView {
    view! {
        <div class="sec-title" id="set-Look">"Look"</div>
        <Choice label="Theme" options=vec![(Theme::System, "Device".to_string()), (Theme::Light, "Light".to_string()), (Theme::Dark, "Dark".to_string())]
            value=Signal::derive(move || ctx.prefs.with(|p| p.theme)) set=Callback::new(move |v| ctx.set_prefs(|p| p.theme = v)) />
        <Choice label="Text size" options=[(90u16, "Small"), (100, "Normal"), (112, "Large"), (125, "Largest")].map(|(v, t)| (v, t.to_string())).to_vec()
            value=Signal::derive(move || ctx.prefs.with(|p| p.text)) set=Callback::new(move |v| ctx.set_prefs(|p| p.text = v)) />
        <Switch label="Wrap long code lines" on=Signal::derive(move || ctx.prefs.with(|p| p.wrap_code)) set=Callback::new(move |v| ctx.set_prefs(|p| p.wrap_code = v)) />
        <Switch label="Enter sends" hint="Shift+Enter then starts a new line. Off: Enter is a new line, as on a phone keyboard."
            on=Signal::derive(move || ctx.prefs.with(|p| p.enter_sends)) set=Callback::new(move |v| ctx.set_prefs(|p| p.enter_sends = v)) />
    }
}

/// Export / import of chats (DESIGN.md §4). Export strips the proxy URL and
/// access token and redacts key shapes; import refuses key-shaped files and
/// never writes anything from a refused file.
#[component]
fn ChatData(ctx: AppCtx) -> impl IntoView {
    use harness_core::export::{build_export, merge_import, parse_import};
    let status = RwSignal::new(None::<(bool, String)>);
    let file_ref = NodeRef::<leptos::html::Input>::new();

    let export = move |_| {
        let settings = ctx.settings.get_untracked();
        let sessions: Vec<_> = ctx.sessions.with_untracked(|all| all.iter().filter(|s| !s.events.is_empty()).cloned().collect());
        let raw = build_export(&sessions, storage::now_ms(), &[settings.token.as_str(), settings.base_url.as_str()]);
        kit::save_text("harness-chats.json", &raw, "application/json");
        status.set(Some((true, format!("Exported {} · proxy URL and access token stripped.", plural(sessions.len(), "chat")))));
    };

    let on_file = move |_| {
        let Some(input) = file_ref.get_untracked() else { return };
        let input: web_sys::HtmlInputElement = input.unchecked_into();
        let Some(file) = input.files().and_then(|f| f.get(0)) else { return };
        input.set_value("");
        wasm_bindgen_futures::spawn_local(async move {
            let text = wasm_bindgen_futures::JsFuture::from(file.text()).await.ok().and_then(|v| v.as_string());
            let Some(text) = text else {
                status.try_set(Some((false, "Import failed: the file could not be read.".into())));
                return;
            };
            match parse_import(&text) {
                Err(msg) => {
                    status.try_set(Some((false, msg)));
                }
                Ok(incoming) => {
                    let mut counts = (0, 0);
                    let incoming_n = incoming.len();
                    ctx.sessions.update(|all| {
                        // Drop untouched placeholder chats so imports land on top.
                        all.retain(|s| incoming_n == 0 || !s.events.is_empty());
                        counts = merge_import(all, incoming);
                    });
                    if let Some(first) = ctx.sessions.with_untracked(|s| s.first().map(|s| s.id.clone())) {
                        crate::state::open_chat(&ctx, &first);
                    }
                    storage::save_sessions(&ctx);
                    status.try_set(Some((true, format!("Imported {} ({} already here).", plural(counts.0, "chat"), counts.1))));
                }
            }
        });
    };
    let used = ctx.sessions.with_untracked(|all| all.len());

    view! {
        <div class="sec-title" id="set-Chats">"Chats"</div>
        <div class="data-row">
            <button class="secondary-btn export-btn" on:click=export>"Export chats"</button>
            <label class="secondary-btn import-btn">
                "Import chats"
                <input node_ref=file_ref class="visually-hidden" type="file" accept=".json,application/json" on:change=on_file />
            </label>
        </div>
        <button class="secondary-btn" on:click=move |_| save_chat(&ctx)>"Save this chat as Markdown"</button>
        <span class="field-hint">{if storage::idb::handle().is_some() {
            format!("{} stored in IndexedDB on this device. Exports never include your proxy URL or access token.", plural(used, "chat"))
        } else {
            "Chats are stored in localStorage on this device (IndexedDB unavailable). Exports never include your proxy URL or access token.".to_string()
        }}</span>
        <Show when=move || status.get().is_some()>
            <div
                class="health-note data-status"
                class:is-err=move || status.get().is_some_and(|s| !s.0)
                role=move || if status.get().is_some_and(|s| !s.0) { "alert" } else { "status" }
            >
                {move || status.get().map(|s| s.1).unwrap_or_default()}
            </div>
        </Show>
    }
}
