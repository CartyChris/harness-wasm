//! Markdown AST → DOM. Every string lands in a text node; links only when
//! `safe_href` accepted them. Fenced code becomes a code card that opens the
//! artifact sheet (HTML previews only ever run in the sandboxed iframe).

use crate::js;
use crate::state::{AppCtx, Artifact};
use crate::ui::parts::plural;
use harness_core::highlight::{highlight, Tok};
use harness_core::markdown::{parse, Block, Item, Span};
use leptos::html;
use leptos::prelude::*;

/// Characters of a code card shown before "Show all".
const CARD_CHARS: usize = 3_000;
const CARD_LINES: usize = 14;

pub fn render_markdown(ctx: AppCtx, text: &str) -> AnyView {
    let blocks: Vec<AnyView> = parse(text).into_iter().map(|b| block_view(ctx, b)).collect();
    view! { <div class="md">{blocks}</div> }.into_any()
}

fn spans_view(spans: Vec<Span>) -> Vec<AnyView> {
    spans
        .into_iter()
        .map(|s| {
            if s.code && s.link.is_none() {
                return view! { <code class="ic">{s.text}</code> }.into_any();
            }
            let mut class = String::new();
            for (on, name) in [(s.bold, "b "), (s.italic, "i "), (s.strike, "s "), (s.code, "ic ")] {
                if on {
                    class.push_str(name);
                }
            }
            match s.link {
                Some(href) => view! {
                    <a class=class href=href target="_blank" rel="noopener noreferrer">{s.text}</a>
                }
                .into_any(),
                None if class.is_empty() => s.text.into_any(),
                None => view! { <span class=class>{s.text}</span> }.into_any(),
            }
        })
        .collect()
}

fn item_view(ctx: AppCtx, item: Item) -> AnyView {
    let children: Vec<AnyView> = item.children.into_iter().map(|b| block_view(ctx, b)).collect();
    match item.task {
        Some(done) => view! {
            <li class="task" class:is-done=done>
                <span class="tick" class:is-done=done role="img" aria-label=if done { "done" } else { "to do" }></span>
                <span>{spans_view(item.spans)}</span>
                {children}
            </li>
        }
        .into_any(),
        None => view! { <li>{spans_view(item.spans)}{children}</li> }.into_any(),
    }
}

fn block_view(ctx: AppCtx, block: Block) -> AnyView {
    match block {
        Block::Para(spans) => view! { <p>{spans_view(spans)}</p> }.into_any(),
        Block::Heading(level, spans) => match level {
            1 => view! { <h3 class="md-h1">{spans_view(spans)}</h3> }.into_any(),
            2 => view! { <h4 class="md-h2">{spans_view(spans)}</h4> }.into_any(),
            _ => view! { <h5 class="md-h3">{spans_view(spans)}</h5> }.into_any(),
        },
        Block::List { ordered, start, items } => {
            let lis: Vec<AnyView> = items.into_iter().map(|i| item_view(ctx, i)).collect();
            if ordered {
                view! { <ol start=start.to_string()>{lis}</ol> }.into_any()
            } else {
                view! { <ul>{lis}</ul> }.into_any()
            }
        }
        Block::Quote(spans) => view! { <blockquote>{spans_view(spans)}</blockquote> }.into_any(),
        Block::Rule => view! { <hr /> }.into_any(),
        Block::Table { head, rows } => {
            let ths: Vec<AnyView> = head.into_iter().map(|c| view! { <th scope="col">{spans_view(c)}</th> }.into_any()).collect();
            let trs: Vec<AnyView> = rows
                .into_iter()
                .map(|row| {
                    let tds: Vec<AnyView> = row.into_iter().map(|c| view! { <td>{spans_view(c)}</td> }.into_any()).collect();
                    view! { <tr>{tds}</tr> }.into_any()
                })
                .collect();
            view! {
                <div class="md-table-wrap" tabindex="0">
                    <table><thead><tr>{ths}</tr></thead><tbody>{trs}</tbody></table>
                </div>
            }
            .into_any()
        }
        Block::Code { lang, body, closed } => code_card(ctx, lang, body, closed),
    }
}

/// Source with its colors. The pieces are put in with plain DOM calls: text
/// nodes only, and much cheaper than a view for each of them.
pub fn code_view(lang: &str, src: &str) -> AnyView {
    let node = NodeRef::<html::Code>::new();
    let (lang, src) = (lang.to_string(), src.to_string());
    node.on_load(move |el| {
        let doc = js::document();
        let el: &web_sys::Node = el.as_ref();
        for (tok, text) in highlight(&lang, &src) {
            let text = doc.create_text_node(text);
            if tok == Tok::Plain {
                let _ = el.append_child(&text);
            } else if let Ok(span) = doc.create_element("span") {
                span.set_class_name(tok.class());
                let _ = span.append_child(&text);
                let _ = el.append_child(&span);
            }
        }
    });
    view! { <code node_ref=node></code> }.into_any()
}

fn cut(s: &str, max: usize) -> &str {
    s.char_indices().nth(max).map(|(i, _)| &s[..i]).unwrap_or(s)
}

pub fn code_card(ctx: AppCtx, lang: String, body: String, closed: bool) -> AnyView {
    let is_html = lang.eq_ignore_ascii_case("html");
    let lines = body.lines().count();
    let meta = if closed { plural(lines, "line") } else { "writing…".to_string() };
    let long = closed && lines > CARD_LINES;
    let all = RwSignal::new(false);
    let body = StoredValue::new(body);
    let name = StoredValue::new(lang.clone());
    let code = move || {
        body.with_value(|b| {
            if !closed {
                // Still growing: the last screenful, colors come at the end.
                let from = b.char_indices().rev().nth(CARD_CHARS).map(|(i, _)| i).unwrap_or(0);
                return view! { <code>{b[from..].to_string()}</code> }.into_any();
            }
            let shown = if all.get() { b.as_str() } else { cut(b, CARD_CHARS) };
            name.with_value(|n| code_view(n, shown))
        })
    };
    let open = move |_| {
        let b = body.get_value();
        ctx.artifact.set(Some(if is_html { Artifact::Html { title: "HTML preview".into(), body: b } } else { Artifact::Code { lang: name.get_value(), body: b } }));
    };
    view! {
        <div class="codecard" class:is-all=move || all.get()>
            <div class="codecard-head">
                <span class="codecard-lang">{if lang.is_empty() { "text".to_string() } else { lang }}</span>
                <span class="codecard-meta">{meta}</span>
                <button class="mini-btn code-copy" aria-label="Copy code" on:click=move |_| js::copy_text(ctx, body.get_value())>"Copy"</button>
                <button class="mini-btn" on:click=open>{if is_html { "Preview" } else { "Open" }}</button>
            </div>
            <pre class="codecard-pre" tabindex="0">{code}</pre>
            {long.then(|| view! {
                <button class="show-all code-more" aria-expanded=move || all.get().to_string() on:click=move |_| all.update(|a| *a = !*a)>
                    {move || if all.get() { "Show less".to_string() } else { format!("Show all {lines} lines") }}
                </button>
            })}
        </div>
    }
    .into_any()
}
