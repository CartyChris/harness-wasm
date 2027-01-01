//! Workspace files: look, add, edit, upload, download, and review what the
//! chat changed. Every change made here is an event like the agent's own, so
//! it can be undone and the model sees it.

use crate::agent;
use crate::kit;
use crate::state::{show_toast, with_current, AppCtx, FilesTab};
use crate::ui::context_sheet::open_file;
use crate::ui::parts::{is_html, plural, Sheet};
use crate::ui::timeline::net_diff;
use harness_core::events::EventKind;
use harness_core::workspace::{clean_path, net_changes, FileEdit, Workspace, MAX_FILES, MAX_FILE_BYTES};
use harness_core::zip;
use leptos::prelude::*;
use std::sync::Arc;
use wasm_bindgen_futures::{spawn_local, JsFuture};

/// Put picked or dropped files into the workspace.
pub fn add_files(ctx: AppCtx, files: Vec<web_sys::File>) {
    spawn_local(async move {
        let (mut added, mut problem) = (0usize, None);
        for f in files {
            let name = f.name();
            let Some(path) = clean_path(&name) else {
                problem = Some(format!("{name}: this name can't be used"));
                continue;
            };
            if f.size() as usize > MAX_FILE_BYTES {
                problem = Some(format!("{name} is larger than {} KB", MAX_FILE_BYTES / 1024));
                continue;
            }
            let text = JsFuture::from(f.text()).await.ok().and_then(|v| v.as_string());
            match text {
                Some(t) if !t.contains('\0') => {
                    let full = with_current(&ctx, |s| {
                        let ws = Workspace::derive(&s.events);
                        ws.files.len() >= MAX_FILES && !ws.files.contains_key(&path)
                    });
                    if full == Some(true) {
                        problem = Some(format!("the workspace holds {MAX_FILES} files at most"));
                        break;
                    }
                    agent::user_edit(&ctx, &path, Some(Arc::from(t)));
                    added += 1;
                }
                _ => problem = Some(format!("{name} is not a text file")),
            }
        }
        match problem {
            Some(p) => show_toast(&ctx, &format!("{} added. {p}", plural(added, "file"))),
            None => show_toast(&ctx, &format!("{} added", plural(added, "file"))),
        }
    });
}

#[derive(Clone)]
struct Editing {
    path: String,
    text: String,
    /// The file it started from; renaming moves it.
    from: Option<String>,
}

#[component]
pub fn FilesSheet(ctx: AppCtx, tab: FilesTab) -> impl IntoView {
    let tab = RwSignal::new(tab);
    let editing = RwSignal::new(None::<Editing>);
    let close = Callback::new(move |_| ctx.files_open.set(None));
    let tabs = move || [(FilesTab::Files, "Files"), (FilesTab::Changes, "Changes")]
        .map(|(t, label)| {
            view! {
                <button class="seg-btn" role="tab" class:is-active=move || tab.get() == t aria-selected=move || (tab.get() == t).to_string() on:click=move |_| tab.set(t)>{label}</button>
            }
        })
        .collect_view();
    view! {
        <Sheet title="Workspace" class="files-sheet" on_close=close>
            {move || match editing.get() {
                Some(e) => view! { <Editor ctx=ctx e editing /> }.into_any(),
                None => view! {
                    <div class="seg" role="tablist" aria-label="Workspace">{tabs()}</div>
                    {move || match tab.get() {
                        FilesTab::Files => view! { <FileList ctx=ctx editing /> }.into_any(),
                        FilesTab::Changes => view! { <Changes ctx=ctx /> }.into_any(),
                    }}
                }.into_any(),
            }}
        </Sheet>
    }
}

fn workspace(ctx: &AppCtx) -> Workspace {
    with_current(ctx, |s| Workspace::derive(&s.events)).unwrap_or_default()
}

#[component]
fn FileList(ctx: AppCtx, editing: RwSignal<Option<Editing>>) -> impl IntoView {
    let start = move |path: String, text: String, from: Option<String>| {
        editing.set(Some(Editing { path, text, from }))
    };
    let rows = move || {
        let ws = workspace(&ctx);
        if ws.files.is_empty() {
            return view! {
                <p class="field-hint">"No files yet. The agent's files appear here. You can also add your own for it to work on: an AGENTS.md is read before every reply."</p>
            }
            .into_any();
        }
        ws.files
            .iter()
            .map(|(path, body)| {
                let (p, b) = (StoredValue::new(path.clone()), StoredValue::new(body.clone()));
                let open = move |_| {
                    ctx.files_open.set(None);
                    open_file(&ctx, &p.get_value(), &b.get_value());
                };
                view! {
                    <div class="file-row">
                        <button class="file-open" on:click=open>
                            <span class="ctx-file-path">{path.clone()}</span>
                            <span class="ctx-file-meta">{format!("{} · {}", plural(body.lines().count(), "line"), size(body.len()))}</span>
                        </button>
                        <div class="file-acts">
                            <button class="mini-btn" on:click=open>{if is_html(path) { "Preview" } else { "Open" }}</button>
                            <button class="mini-btn" on:click=move |_| start(p.get_value(), b.get_value().to_string(), Some(p.get_value()))>"Edit"</button>
                            <button class="mini-btn" on:click=move |_| p.with_value(|p| kit::save_text(p.rsplit('/').next().unwrap_or(p), &b.get_value(), "text/plain"))>"Download"</button>
                            <button class="mini-btn danger" aria-label=format!("Delete {path}") disabled=move || ctx.busy() on:click=move |_| {
                                let path = p.get_value();
                                let chat = ctx.current_id.get_untracked();
                                if let Some(seq) = agent::user_edit(&ctx, &path, None) {
                                    crate::state::show_undo(&ctx, &format!("Deleted {path}"), move || {
                                        agent::undo_in(&ctx, &chat, seq);
                                        ctx.toast.set(None);
                                    });
                                }
                            }>"Delete"</button>
                        </div>
                    </div>
                }
            })
            .collect_view()
            .into_any()
    };
    let zip_all = move |_| {
        let ws = workspace(&ctx);
        let bytes = zip::store(ws.files.iter().map(|(p, b)| (p.as_str(), b.as_bytes())));
        kit::save_bytes("workspace.zip", &bytes, "application/zip");
    };
    view! {
        <div class="sheet-body">{rows}</div>
        <footer class="sheet-foot files-foot">
            <button class="secondary-btn" disabled=move || ctx.busy() on:click=move |_| start(String::new(), String::new(), None)>"New file"</button>
            <label class="secondary-btn import-btn">
                "Upload"
                <input class="visually-hidden upload-input" type="file" multiple on:change=move |ev| {
                    add_files(ctx, kit::files_of(&ev));
                    crate::js::clear_input(&ev);
                } />
            </label>
            <button class="secondary-btn" disabled=move || ctx.facts.with(|f| f.files == 0) on:click=zip_all>"Download all"</button>
        </footer>
    }
}

fn size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    }
}

#[component]
fn Editor(ctx: AppCtx, e: Editing, editing: RwSignal<Option<Editing>>) -> impl IntoView {
    let problem = RwSignal::new(None::<String>);
    let Editing { path, text, from } = e;
    let (path, text) = (RwSignal::new(path), RwSignal::new(text));
    let is_new = from.is_none();
    let save = move |_| {
        let Some(to) = clean_path(&path.get_untracked()) else {
            problem.set(Some("Give the file a name like notes.md or src/app.js.".into()));
            return;
        };
        let body = text.get_untracked();
        let ws = workspace(&ctx);
        if body.len() > MAX_FILE_BYTES {
            problem.set(Some(format!("A file can hold {} KB at most.", MAX_FILE_BYTES / 1024)));
            return;
        }
        if from.as_deref() != Some(to.as_str()) && ws.files.contains_key(&to) {
            problem.set(Some(format!("{to} is already there.")));
            return;
        }
        if from.is_none() && ws.files.len() >= MAX_FILES {
            problem.set(Some(format!("The workspace holds {MAX_FILES} files at most.")));
            return;
        }
        agent::user_edit(&ctx, &to, Some(Arc::from(body)));
        if let Some(old) = from.as_deref().filter(|f| *f != to) {
            agent::user_edit(&ctx, old, None);
        }
        show_toast(&ctx, "Saved");
        editing.set(None);
    };
    view! {
        <div class="sheet-body file-editor">
            <label class="field">
                <span class="field-label">"File name"</span>
                <input class="field-input" type="text" autocapitalize="off" autocomplete="off" spellcheck="false" placeholder="notes.md" bind:value=path />
            </label>
            <textarea class="field-input file-text" aria-label="File content" autocapitalize="off" autocomplete="off" spellcheck="false" bind:value=text></textarea>
            {move || problem.get().map(|p| view! { <div class="health-note is-err" role="alert">{p}</div> })}
        </div>
        <footer class="sheet-foot">
            <button class="secondary-btn" on:click=move |_| editing.set(None)>"Cancel"</button>
            <button class="primary-btn" disabled=move || ctx.busy() on:click=save>{if is_new { "Add file" } else { "Save file" }}</button>
        </footer>
    }
}

/// What the chat changed, as one diff per file (goose / codex review).
#[component]
fn Changes(ctx: AppCtx) -> impl IntoView {
    let last_only = RwSignal::new(false);
    let edits = Memo::new(move |_| {
        with_current(&ctx, |s| {
            let from = if last_only.get() {
                s.events.iter().rev().find(|e| matches!(e.kind, EventKind::UserMessage { .. })).map(|e| e.seq).unwrap_or(0)
            } else {
                0
            };
            net_changes(&s.events, from)
        })
        .unwrap_or_default()
    });
    let scope = [(false, "Whole chat"), (true, "Last message")]
        .map(|(v, label)| view! { <button class="seg-btn sm" class:is-active=move || last_only.get() == v aria-pressed=move || (last_only.get() == v).to_string() on:click=move |_| last_only.set(v)>{label}</button> })
        .collect_view();
    let revert = move |e: &FileEdit| {
        let chat = ctx.current_id.get_untracked();
        if let Some(seq) = agent::user_edit(&ctx, &e.path, e.before.clone()) {
            crate::state::show_undo(&ctx, &format!("Put {} back", e.path), move || {
                agent::undo_in(&ctx, &chat, seq);
                ctx.toast.set(None);
            });
        }
    };
    let review = move |_| {
        ctx.files_open.set(None);
        agent::send(&ctx, "Review the changes made in this chat as a careful reviewer. Look for bugs, edge cases and anything left unfinished. List what you find by file, most serious first. Do not change anything yet.".to_string());
    };
    view! {
        <div class="seg" role="group" aria-label="Changes since">{scope}</div>
        <div class="sheet-body">
            {move || {
                let all = edits.get();
                if all.is_empty() {
                    return view! { <p class="field-hint">"Nothing changed."</p> }.into_any();
                }
                all.into_iter().map(|e| {
                    let edit = e.clone();
                    view! {
                        <div class="change">
                            {net_diff(ctx, e)}
                            <button class="mini-btn revert-btn" disabled=move || ctx.busy() on:click=move |_| revert(&edit)>"Put this file back"</button>
                        </div>
                    }
                }).collect_view().into_any()
            }}
        </div>
        <footer class="sheet-foot">
            <button class="secondary-btn" disabled=move || ctx.busy() || edits.with(Vec::is_empty) on:click=review>"Ask for a review"</button>
        </footer>
    }
}
