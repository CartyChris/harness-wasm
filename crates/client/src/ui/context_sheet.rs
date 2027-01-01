//! Context sheet (Aider pattern): exactly what the next request will carry —
//! token estimate vs budget, the deterministic repo map, kept/trimmed turns,
//! the workspace files, and the system prompt. Unmounts on close.

use crate::agent;
use crate::state::{with_current, AppCtx, Artifact, FilesTab};
use crate::ui::parts::{is_html, lang_of, money, plural, short_tokens, Sheet};
use harness_core::context::{assemble_with, plan_compaction, Options};
use harness_core::workspace::Workspace;
use leptos::prelude::*;

/// Open a workspace file in the artifact view.
pub fn open_file(ctx: &AppCtx, path: &str, body: &str) {
    ctx.artifact.set(Some(if is_html(path) {
        Artifact::Html { title: path.to_string(), body: body.to_string() }
    } else {
        Artifact::Code { lang: lang_of(path), body: body.to_string() }
    }));
}

#[component]
pub fn ContextSheet(ctx: AppCtx) -> impl IntoView {
    let prefs = ctx.prefs.get();
    let o = Options { instructions: &prefs.instructions, plan: ctx.plan_mode.get(), tools: ctx.tools_enabled.get() };
    let found = with_current(&ctx, |s| {
        let ws = Workspace::derive(&s.events);
        let plan = assemble_with(&s.events, &ws, prefs.budget, o);
        let can_compact = plan_compaction(&s.events, &ws, prefs.budget, 1).is_some();
        (ws, plan, can_compact)
    });
    let (ws, plan, can_compact) = found.unwrap_or_else(|| {
        let ws = Workspace::default();
        let plan = assemble_with(&[], &ws, prefs.budget, o);
        (ws, plan, false)
    });
    let pct = ((plan.est_tokens as f64 / plan.budget_tokens as f64) * 100.0).clamp(1.0, 100.0);
    let bar_style = format!("width:{pct:.1}%");
    let mut summary = format!("≈{} of {} tokens · {} kept", short_tokens(plan.est_tokens), short_tokens(plan.budget_tokens), plural(plan.kept_groups, "turn"));
    if plan.dropped_groups > 0 {
        summary.push_str(&format!(" · {} trimmed", plan.dropped_groups));
    }
    if plan.trimmed_results > 0 {
        summary.push_str(&format!(" · {} shortened", plural(plan.trimmed_results, "old result")));
    }
    if plan.summarized {
        summary.push_str(" · older turns summed up");
    }
    let used = ctx.facts.with(|f| f.usage);
    let spent = (!used.is_empty()).then(|| {
        let mut s = format!("This chat so far: {} tokens in, {} out", short_tokens(used.prompt as usize), short_tokens(used.completion as usize));
        if used.cached > 0 {
            s.push_str(&format!(" ({} from cache)", short_tokens(used.cached as usize)));
        }
        if let Some(m) = money(used.cost) {
            s.push_str(&format!(" · {m}"));
        }
        s
    });
    let files: Vec<AnyView> = ws
        .files
        .iter()
        .map(|(path, body)| {
            let (p, b) = (path.clone(), body.clone());
            view! {
                <div class="ctx-file">
                    <span class="ctx-file-path">{path.clone()}</span>
                    <span class="ctx-file-meta">{plural(body.lines().count(), "line")}</span>
                    <button class="mini-btn" on:click=move |_| {
                        ctx.context_open.set(false);
                        open_file(&ctx, &p, &b);
                    }>{if is_html(path) { "Preview" } else { "Open" }}</button>
                </div>
            }
            .into_any()
        })
        .collect();
    let has_files = !files.is_empty();
    let repo_map = if plan.repo_map.is_empty() {
        "(empty — files the agent writes appear here, mapped by name and top-level symbols)".to_string()
    } else {
        plan.repo_map.clone()
    };
    let roles: Vec<AnyView> = plan
        .messages
        .iter()
        .map(|m| {
            let role = m.role.clone();
            let size = m.chars();
            let label = if m.tool_calls.is_empty() { role.clone() } else { format!("{role} · {} call(s)", m.tool_calls.len()) };
            view! { <span class=format!("ctx-msg role-{role}")>{label}<em>{short_tokens(size.div_ceil(4))}</em></span> }.into_any()
        })
        .collect();
    let system = plan.system.clone();
    let close = Callback::new(move |_| ctx.context_open.set(false));

    view! {
        <Sheet title="Context" class="ctx-sheet" on_close=close>
            <div class="sheet-body">
                <div class="ctx-meter">
                    <div class="ctx-summary">{summary}</div>
                    <div class="ctx-bar"><span style=bar_style></span></div>
                    <div class="field-hint">"Assembled deterministically from the event log: no embeddings, no retrieval. Old tool output is shortened first, then the oldest whole turns are trimmed."</div>
                    {spent.map(|s| view! { <div class="ctx-spent">{s}</div> })}
                    <div class="data-row">
                        {can_compact.then(|| view! {
                            <button class="secondary-btn compact-btn" disabled=move || ctx.busy() on:click=move |_| {
                                ctx.context_open.set(false);
                                agent::compact_now(&ctx, String::new());
                            }>"Sum up older messages"</button>
                        })}
                        <button class="secondary-btn" on:click=move |_| {
                            ctx.context_open.set(false);
                            ctx.settings_at.set(Some("Agent"));
                            ctx.settings_open.set(true);
                        }>"Change the budget"</button>
                    </div>
                </div>
                <div class="sec">
                    <div class="sec-title">"Repo map"</div>
                    <pre class="ctx-pre" tabindex="0">{repo_map}</pre>
                </div>
                {has_files.then(|| view! {
                    <div class="sec">
                        <div class="field-row">
                            <div class="sec-title">"Workspace files"</div>
                            <button class="mini-btn" on:click=move |_| {
                                ctx.context_open.set(false);
                                ctx.files_open.set(Some(FilesTab::Files));
                            }>"Manage"</button>
                        </div>
                        <div class="ctx-files">{files}</div>
                    </div>
                })}
                <div class="sec">
                    <div class="sec-title">"Next request"</div>
                    <div class="ctx-msgs">{roles}</div>
                </div>
                <details class="sec ctx-details">
                    <summary>"System prompt"</summary>
                    <pre class="ctx-pre" tabindex="0">{system}</pre>
                </details>
            </div>
        </Sheet>
    }
}
