//! Event log inspector (DeepSeek-Harness pattern): the append-only
//! `SessionEvent` log the transcript and model history are derived from.
//! Unmounts on close.

use crate::js;
use crate::state::{with_current, AppCtx};
use crate::ui::parts::Sheet;
use harness_core::events::derive_messages;
use leptos::prelude::*;

/// Rows put in the page at a time.
const PAGE: usize = 200;

fn clock(ms: f64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    format!("{:02}:{:02}:{:02}", d.get_hours(), d.get_minutes(), d.get_seconds())
}

#[component]
pub fn LogSheet(ctx: AppCtx) -> impl IntoView {
    let limit = RwSignal::new(PAGE);
    let filter = RwSignal::new(String::new());
    let rows = move || {
        let want = filter.get().trim().to_lowercase();
        let n = limit.get();
        with_current(&ctx, |s| {
            let mut left = 0;
            let mut out = Vec::new();
            for e in s.events.iter().rev() {
                let (name, sum) = (e.kind.name(), e.kind.summary());
                if !want.is_empty() && !name.contains(&want) && !sum.to_lowercase().contains(&want) {
                    continue;
                }
                if out.len() >= n {
                    left += 1;
                    continue;
                }
                let class = format!("ev-kind k-{}", name.split('/').next().unwrap_or("x"));
                out.push(
                    view! {
                        <div class="ev">
                            <span class="ev-seq">{format!("#{}", e.seq)}</span>
                            <span class="ev-main">
                                <span class=class>{name}</span>
                                <span class="ev-sum">{sum}</span>
                            </span>
                            <span class="ev-time">{clock(e.at)}</span>
                        </div>
                    }
                    .into_any(),
                );
            }
            (out, left)
        })
        .unwrap_or_default()
    };
    let head = move || with_current(&ctx, |s| format!("{} events · {} derived model messages", s.events.len(), derive_messages(&s.events).len()));
    let copy = move |_| {
        let raw = with_current(&ctx, |s| serde_json::to_string_pretty(&s.events).unwrap_or_default()).unwrap_or_default();
        js::copy_text(ctx, raw);
    };

    view! {
        <Sheet title="Event log" class="log-sheet" on_close=Callback::new(move |_| ctx.log_open.set(false))>
            <div class="log-sub">
                <span class="log-badge">"append-only"</span>
                <span>{head}</span>
            </div>
            <input class="field-input log-filter" type="search" placeholder="Filter: tool, edit, a file name…" aria-label="Filter events" bind:value=filter />
            <div class="sheet-body log-body">
                {move || {
                    let (rows, left) = rows();
                    if rows.is_empty() {
                        let text = if filter.with(|f| f.trim().is_empty()) {
                            "No events yet. Every message, step, tool decision, result, pause, and undo is appended here — the thread is derived from it."
                        } else {
                            "No event matches."
                        };
                        view! { <div class="field-hint">{text}</div> }.into_any()
                    } else {
                        view! {
                            {rows}
                            {(left > 0).then(|| view! { <button class="secondary-btn" on:click=move |_| limit.update(|l| *l += PAGE)>{format!("Show {left} older")}</button> })}
                        }.into_any()
                    }
                }}
            </div>
            <footer class="sheet-foot">
                <button class="secondary-btn" on:click=copy>"Copy JSON"</button>
            </footer>
        </Sheet>
    }
}
