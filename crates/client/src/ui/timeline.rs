//! Turn activity timeline (OpenHands event-stream pattern, ported): every
//! tool call renders as an Action card paired with its Observation, on a
//! step rail. Write results carry a diff card with Aider-style Undo; calls
//! waiting on the approval policy carry the opencode Allow / Always / Deny
//! card; questions carry their answers.

use crate::agent;
use crate::state::{with_events, AppCtx, Phase};
use crate::ui::context_sheet::open_file;
use crate::ui::md::code_view;
use crate::ui::parts::{is_html, plural};
use harness_core::events::{DecisionBy, ToolView};
use harness_core::tools::{self, target_of, ToolCall, ToolKind};
use harness_core::tools::{PlanItem, PlanStatus};
use harness_core::workspace::{diff_hunks, diff_stats, line_diff, DiffLine, DiffTag, FileEdit, Workspace};
use leptos::prelude::*;

const MAX_DIFF_ROWS: usize = 48;
/// Proposed diffs open collapsed to this many rows ("Show all" expands).
const PROPOSED_ROWS: usize = 12;
/// DOM sanity cap for "Show all" (the full file is one tap away in Open).
const PROPOSED_MAX_ROWS: usize = 1500;

/// Applied edits carry Undo; proposed ones (pre-approval) and net changes
/// never do.
#[derive(Clone, Copy, PartialEq)]
enum DiffMode {
    Applied { seq: u64, undone: bool },
    Proposed,
    Net,
}

fn status_of(view: &ToolView, awaiting: bool, asking: bool, running: bool) -> (&'static str, &'static str) {
    match (&view.result, view.decision) {
        (Some(r), _) if r.undone => ("undone", "Undone"),
        (Some(r), Some((false, _))) if !r.ok => ("denied", "Denied"),
        (Some(r), _) if r.ok => ("ok", "Done"),
        (Some(_), _) => ("err", "Error"),
        (None, _) if awaiting => ("ask", "Needs approval"),
        (None, _) if asking => ("ask", "Your answer"),
        (None, _) if running => ("run", "Running"),
        (None, Some((false, _))) => ("denied", "Denied"),
        (None, _) => ("wait", "Waiting"),
    }
}

fn pretty_args(raw: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(mut v) => {
            shorten(&mut v);
            serde_json::to_string_pretty(&v).unwrap_or_else(|_| raw.to_string())
        }
        Err(_) => raw.to_string(),
    }
}

/// Long file bodies are shown in the diff, not twice.
fn shorten(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Array(a) => a.iter_mut().for_each(shorten),
        serde_json::Value::Object(o) => {
            for (key, v) in o.iter_mut() {
                match v {
                    serde_json::Value::String(s) if matches!(key.as_str(), "content" | "search" | "replace") => {
                        let lines = s.lines().count();
                        if lines > 6 || s.len() > 280 {
                            *s = format!("<{lines} lines>");
                        }
                    }
                    v => shorten(v),
                }
            }
        }
        _ => {}
    }
}

/// The agent's checklist.
pub fn plan_list(items: &[PlanItem]) -> impl IntoView {
    items
        .iter()
        .map(|i| {
            let (class, label) = match i.status {
                PlanStatus::Done => ("plan-item is-done", "done"),
                PlanStatus::Doing => ("plan-item is-doing", "in progress"),
                PlanStatus::Todo => ("plan-item", "to do"),
            };
            view! {
                <li class=class>
                    <span class="tick" class:is-done=i.status == PlanStatus::Done class:is-doing=i.status == PlanStatus::Doing role="img" aria-label=label></span>
                    <span>{i.text.clone()}</span>
                </li>
            }
        })
        .collect_view()
}

pub fn tool_card(ctx: AppCtx, turn: String, view: ToolView) -> AnyView {
    let call = StoredValue::new(view.call.clone());
    let spec = tools::spec(&view.call.name);
    let kind = spec.map(|s| s.kind);
    let kind_class = match kind {
        Some(ToolKind::Write) => "act-kind write",
        Some(ToolKind::Run) => "act-kind run",
        _ => "act-kind read",
    };
    let title = spec.map(|s| s.title.to_string()).unwrap_or_else(|| view.call.name.clone());
    let args = view.call.args();
    // A question is shown in full below its head.
    let target = if view.call.name == "ask_user" { String::new() } else { tools::truncate(&target_of(&args), 60) };

    // What the live turn is doing with this very call.
    let here = {
        let has_result = view.result.is_some();
        Memo::new(move |_| {
            if has_result {
                return (false, false, false);
            }
            ctx.live.with(|l| {
                let Some(l) = l.as_ref().filter(|l| l.turn == turn) else { return (false, false, false) };
                call.with_value(|call| match &l.phase {
                    Phase::Approval(c) => (c.id == call.id, false, false),
                    Phase::Question(c) => (false, c.id == call.id, false),
                    Phase::Running(name) => (false, false, *name == call.name),
                    _ => (false, false, false),
                })
            })
        })
    };
    let expanded = Memo::new(move |_| ctx.expanded.with(|e| call.with_value(|c| e.contains(&c.id))));
    let toggle = move |_| {
        ctx.expanded.update(|e| {
            let id = call.with_value(|c| c.id.clone());
            if !e.remove(&id) {
                e.insert(id);
            }
        })
    };

    let decided_by = view.decision.map(|(allow, by)| {
        let who = match by {
            DecisionBy::Policy => "by policy",
            DecisionBy::User => "by you",
            DecisionBy::UserAlways => "by you · always",
        };
        format!("{} {who}", if allow { "Allowed" } else { "Denied" })
    });
    let observation = view.result.as_ref().map(|r| r.output.clone());
    let step_label = format!("Step {}", view.step);
    let diff = view.result.as_ref().and_then(|r| r.edit.clone().map(|e| (r.seq, r.undone, e))).map(|(seq, undone, edit)| diff_card(ctx, seq, undone, edit));
    // The answer is worth seeing without opening the card.
    let answer = (view.call.name == "ask_user" && view.result.as_ref().is_some_and(|r| r.ok)).then(|| {
        let q = tools::parse_question(&args).map(|(q, _)| q).unwrap_or_default();
        let a = observation.as_deref().and_then(|o| o.strip_prefix("The user answered: ")).unwrap_or("").to_string();
        view! { <div class="answered"><span>{q}</span><strong>{a}</strong></div> }
    });
    let status_view = view;
    let status = Memo::new(move |_| {
        let (awaiting, asking, running) = here.get();
        status_of(&status_view, awaiting, asking, running)
    });

    view! {
        <div class="act" class:is-open=move || expanded.get() data-status=move || status.get().0>
            <span class="act-dot" aria-hidden="true"></span>
            <button class="act-head" on:click=toggle aria-expanded=move || expanded.get().to_string()>
                <span class=kind_class aria-hidden="true"></span>
                <span class="act-title">{title}</span>
                <span class="act-target">{target}</span>
                <span class="act-badge">{move || status.get().1}</span>
            </button>
            {move || here.get().0.then(|| approval(ctx, call.get_value()))}
            {move || here.get().1.then(|| question(ctx, call.get_value()))}
            {answer}
            <Show when=move || expanded.get()>
                <div class="act-body">
                    <div class="act-label">{step_label.clone()} " · Action"</div>
                    {call.with_value(action_view)}
                    {decided_by.clone().map(|d| view! { <div class="act-decision">{d}</div> })}
                    <div class="act-label">"Observation"</div>
                    <pre class="act-pre" tabindex="0">{observation.clone().unwrap_or_else(|| "(pending)".to_string())}</pre>
                </div>
            </Show>
            {diff}
        </div>
    }
    .into_any()
}

/// The call itself: a checklist, code, or its arguments.
fn action_view(call: &ToolCall) -> AnyView {
    let args = call.args();
    let code = args.get("code").and_then(|v| v.as_str());
    if let Some(items) = (call.name == "update_plan").then(|| tools::parse_plan(&args)).flatten() {
        view! { <ul class="plan-items">{plan_list(&items)}</ul> }.into_any()
    } else if let Some(code) = code {
        view! { <pre class="act-pre" tabindex="0">{code_view("js", code)}</pre> }.into_any()
    } else {
        view! { <pre class="act-pre" tabindex="0">{pretty_args(&call.arguments)}</pre> }.into_any()
    }
}

fn approval(ctx: AppCtx, call: ToolCall) -> impl IntoView {
    // Pure dry run against the workspace as it is right now: exactly the edit
    // Allow would log (codex / opencode show the change before asking).
    let ws = with_events(&ctx, &ctx.current_id.get_untracked(), |e| Workspace::derive(e));
    let outcome = tools::execute(&call, &ws);
    let runs = tools::spec(&call.name).is_some_and(|s| s.kind == ToolKind::Run);
    let args = call.args();
    let proposal = match (outcome.ok, outcome.edit) {
        (true, Some(edit)) => diff_view(ctx, edit, DiffMode::Proposed),
        (true, None) => {
            let code = args.get("code").or_else(|| args.get("script")).and_then(|v| v.as_str()).filter(|c| !c.is_empty());
            code.map(|c| view! { <pre class="act-pre" tabindex="0">{code_view("js", c)}</pre> }.into_any()).unwrap_or_else(|| ().into_any())
        }
        (false, _) => view! {
            <div class="approve-warn" role="note">{format!("This call will fail: {}", outcome.output)}</div>
        }
        .into_any(),
    };
    let id = StoredValue::new(call.id.clone());
    let answer = move |allow, always| agent::answer_approval(&ctx, &id.get_value(), allow, always);
    view! {
        <div class="approve" role="group" aria-label="Approve tool call">
            <div class="approve-q">
                "Allow " <code class="ic">{call.name}</code> {if runs { " to run this? It runs in a sandbox with no network and no access to this app." } else { " to make this change?" }}
            </div>
            <div class="approve-diff">{proposal}</div>
            <div class="approve-row">
                <button class="approve-btn yes" on:click=move |_| answer(true, false)>"Allow once"</button>
                <button class="approve-btn turn" on:click=move |_| agent::allow_turn(&ctx, &id.get_value())>"Allow this turn"</button>
                <button class="approve-btn always" on:click=move |_| answer(true, true)>"Always allow"</button>
                <button class="approve-btn no" on:click=move |_| answer(false, false)>"Deny"</button>
            </div>
        </div>
    }
}

fn question(ctx: AppCtx, call: ToolCall) -> impl IntoView {
    let (text, options) = tools::parse_question(&call.args()).unwrap_or_default();
    let id = StoredValue::new(call.id);
    let own = RwSignal::new(String::new());
    let answer = move |a: &str| agent::answer_question(&ctx, &id.get_value(), a);
    let buttons = options
        .into_iter()
        .map(|o| {
            let value = o.clone();
            view! { <button class="approve-btn" on:click=move |_| answer(&value)>{o}</button> }
        })
        .collect_view();
    view! {
        <div class="approve question" role="group" aria-label="Question">
            <div class="approve-q">{text}</div>
            <div class="answers">{buttons}</div>
            <form class="own-answer" on:submit=move |e| { e.prevent_default(); answer(&own.get_untracked()); }>
                <input class="field-input" type="text" placeholder="Or write your own answer" aria-label="Your answer" bind:value=own />
                <button class="mini-btn" type="submit" disabled=move || own.with(|o| o.trim().is_empty())>"Send"</button>
            </form>
        </div>
    }
}

pub fn diff_card(ctx: AppCtx, seq: u64, undone: bool, edit: FileEdit) -> AnyView {
    diff_view(ctx, edit, DiffMode::Applied { seq, undone })
}

/// One file's change across a whole chat, for the review tab.
pub fn net_diff(ctx: AppCtx, edit: FileEdit) -> AnyView {
    diff_view(ctx, edit, DiffMode::Net)
}

fn diff_rows(hunks: &[Option<DiffLine>], limit: usize) -> Vec<AnyView> {
    hunks
        .iter()
        .take(limit)
        .map(|h| match h {
            None => view! { <div class="dl gap">"⋯"</div> }.into_any(),
            Some(line) => {
                let (class, sign) = match line.tag {
                    DiffTag::Add => ("dl add", "+"),
                    DiffTag::Del => ("dl del", "−"),
                    DiffTag::Same => ("dl", " "),
                };
                view! { <div class=class><span class="dl-sign">{sign}</span><span class="dl-text">{line.text.clone()}</span></div> }.into_any()
            }
        })
        .collect()
}

fn diff_view(ctx: AppCtx, edit: FileEdit, mode: DiffMode) -> AnyView {
    let proposed = mode == DiffMode::Proposed;
    let (seq, undone) = match mode {
        DiffMode::Applied { seq, undone } => (seq, undone),
        _ => (0, false),
    };
    let before = edit.before.clone().unwrap_or_default();
    let after = edit.after.clone().unwrap_or_default();
    let lines = line_diff(&before, &after);
    let (add, del) = diff_stats(&lines);
    let is_delete = edit.before.is_some() && edit.after.is_none();
    let hunks = StoredValue::new(diff_hunks(&lines, 2));
    drop(lines);
    let total = hunks.with_value(Vec::len);
    let first = if proposed { PROPOSED_ROWS } else { MAX_DIFF_ROWS };
    let show_all = RwSignal::new(false);
    let deleted_lines = before.lines().count();
    let rows = move || {
        if proposed && is_delete {
            // delete_file: filename + line count, in red — not every line.
            return vec![view! {
                <div class="dl del whole"><span class="dl-sign">"−"</span><span class="dl-text">{format!("Deletes the whole file · {}", plural(deleted_lines, "line"))}</span></div>
            }
            .into_any()];
        }
        let limit = if show_all.get() { PROPOSED_MAX_ROWS } else { first };
        let mut out = hunks.with_value(|h| diff_rows(h, limit));
        if total > limit && show_all.get() {
            out.push(view! { <div class="dl gap">{format!("… {} more lines", total - limit)}</div> }.into_any());
        }
        out
    };
    let verb = match (&edit.before, &edit.after, proposed) {
        (None, Some(_), false) => "Created",
        (Some(_), None, false) => "Deleted",
        (_, _, false) => "Edited",
        (None, Some(_), true) => "Will create",
        (Some(_), None, true) => "Will delete",
        (_, _, true) => "Will edit",
    };
    let undoable = Memo::new(move |_| matches!(mode, DiffMode::Applied { .. }) && !ctx.busy() && ctx.facts.with(|f| f.undoable.contains(&seq)));
    let path = edit.path.clone();
    let html = is_html(&path);
    let has_after = edit.after.is_some() && !undone;
    let open = {
        let path = path.clone();
        move |_| open_file(&ctx, &path, &after)
    };
    view! {
        <div class="diff" class:is-undone=undone class:is-proposed=proposed class:is-delete=is_delete class:is-all=move || show_all.get()>
            <div class="diff-head">
                <span class="diff-verb">{verb}</span>
                <span class="diff-path">{path}</span>
                <span class="diff-stat"><span class="add" class:is-zero=add == 0>"+" {add}</span> <span class="del" class:is-zero=del == 0>"−" {del}</span></span>
            </div>
            <div class="diff-body" tabindex="0">{rows}</div>
            {move || (!(proposed && is_delete) && !show_all.get() && total > first).then(|| view! {
                <button class="show-all" on:click=move |_| show_all.set(true)>{format!("Show all · {} more lines", total - first)}</button>
            })}
            <div class="diff-foot">
                {has_after.then(|| view! {
                    <button class="mini-btn" on:click=open.clone()>{if html { "Preview" } else { "Open" }}</button>
                })}
                {move || if proposed {
                    view! { <span class="diff-undone">"Not applied yet"</span> }.into_any()
                } else if undone {
                    view! { <span class="diff-undone">"Undone"</span> }.into_any()
                } else if undoable.get() {
                    view! { <button class="mini-btn undo-btn" on:click=move |_| agent::undo(&ctx, seq)>"↶ Undo edit"</button> }.into_any()
                } else {
                    ().into_any()
                }}
            </div>
        </div>
    }
    .into_any()
}
