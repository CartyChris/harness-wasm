//! Browser-side tools the model may call. They act only on the derived
//! virtual workspace — no host shell, no network (DESIGN.md §1, §6).

use crate::workspace::{apply_search_replace, clean_path, FileEdit, Workspace, MAX_FILES, MAX_FILE_BYTES};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

pub const MAX_OUTPUT_CHARS: usize = 8_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Read,
    Write,
    /// Runs code in the sandbox (opaque origin, no network, no storage).
    Run,
}

#[derive(Debug)]
pub struct ToolSpec {
    pub name: &'static str,
    pub kind: ToolKind,
    pub title: &'static str,
    pub description: &'static str,
    /// JSON Schema for the arguments.
    pub params: &'static str,
}

pub static REGISTRY: [ToolSpec; 11] = [
    ToolSpec {
        name: "list_files",
        kind: ToolKind::Read,
        title: "List files",
        description: "List every file in the workspace with its line count.",
        params: r#"{"type":"object","properties":{},"additionalProperties":false}"#,
    },
    ToolSpec {
        name: "read_file",
        kind: ToolKind::Read,
        title: "Read file",
        description: "Read a workspace file. Returns numbered lines. Long files come in parts: pass `offset` (first line, from 1) and `limit` to read on.",
        params: r#"{"type":"object","properties":{"path":{"type":"string"},"offset":{"type":"integer","minimum":1},"limit":{"type":"integer","minimum":1}},"required":["path"],"additionalProperties":false}"#,
    },
    ToolSpec {
        name: "search_files",
        kind: ToolKind::Read,
        title: "Search",
        description: "Case-insensitive substring search across workspace files. Returns path:line: text.",
        params: r#"{"type":"object","properties":{"query":{"type":"string"}},"required":["query"],"additionalProperties":false}"#,
    },
    ToolSpec {
        name: "write_file",
        kind: ToolKind::Write,
        title: "Write file",
        description: "Create or overwrite a workspace file with the full content.",
        params: r#"{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"],"additionalProperties":false}"#,
    },
    ToolSpec {
        name: "edit_file",
        kind: ToolKind::Write,
        title: "Edit file",
        description: "Replace one exact occurrence of `search` with `replace` in a file (SEARCH/REPLACE edit). `search` must match exactly once.",
        params: r#"{"type":"object","properties":{"path":{"type":"string"},"search":{"type":"string"},"replace":{"type":"string"}},"required":["path","search","replace"],"additionalProperties":false}"#,
    },
    ToolSpec {
        name: "delete_file",
        kind: ToolKind::Write,
        title: "Delete file",
        description: "Delete a workspace file.",
        params: r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}"#,
    },
    ToolSpec {
        name: "multi_edit",
        kind: ToolKind::Write,
        title: "Edit file",
        description: "Make several exact SEARCH/REPLACE edits to one file in one go, in order. Each `search` must match exactly once at its turn; if one fails, none is applied.",
        params: r#"{"type":"object","properties":{"path":{"type":"string"},"edits":{"type":"array","minItems":1,"items":{"type":"object","properties":{"search":{"type":"string"},"replace":{"type":"string"}},"required":["search","replace"],"additionalProperties":false}}},"required":["path","edits"],"additionalProperties":false}"#,
    },
    ToolSpec {
        name: "update_plan",
        kind: ToolKind::Read,
        title: "Plan",
        description: "Show the user a short checklist for work with three or more steps, and keep it current. Send the whole list each time; at most one item is `doing`.",
        params: r#"{"type":"object","properties":{"items":{"type":"array","minItems":1,"maxItems":20,"items":{"type":"object","properties":{"text":{"type":"string"},"status":{"type":"string","enum":["todo","doing","done"]}},"required":["text","status"],"additionalProperties":false}}},"required":["items"],"additionalProperties":false}"#,
    },
    ToolSpec {
        name: "ask_user",
        kind: ToolKind::Read,
        title: "Question",
        description: "Ask the user one question and wait for the answer. Use it only when a wrong guess would waste work. Offer up to 5 short options when you can.",
        params: r#"{"type":"object","properties":{"question":{"type":"string"},"options":{"type":"array","maxItems":5,"items":{"type":"string"}}},"required":["question"],"additionalProperties":false}"#,
    },
    ToolSpec {
        name: "run_js",
        kind: ToolKind::Run,
        title: "Run JavaScript",
        description: "Run JavaScript in an isolated sandbox (no network, no page access, 5 s limit) and get console output and the returned value. Workspace files are available as the object `files` (path to text). Use it to test logic or compute something. `await` and `return` work at the top level.",
        params: r#"{"type":"object","properties":{"code":{"type":"string"}},"required":["code"],"additionalProperties":false}"#,
    },
    ToolSpec {
        name: "check_page",
        kind: ToolKind::Run,
        title: "Check page",
        description: "Load an HTML file from the workspace in an isolated sandbox for about a second and report script errors, console output, the title and the visible text. Scripts, styles and SVGs it links to in the workspace are included. Use it after building or changing a page. Optional `script` runs in the page afterwards (for example to click something) and its returned value is reported.",
        params: r#"{"type":"object","properties":{"path":{"type":"string"},"script":{"type":"string"}},"required":["path"],"additionalProperties":false}"#,
    },
];

/// Tools the app itself has to carry out (they wait on a person or on the
/// sandbox). `execute` only validates them.
pub fn needs_app(name: &str) -> bool {
    matches!(name, "ask_user" | "run_js" | "check_page")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanStatus {
    #[serde(alias = "pending")]
    Todo,
    #[serde(alias = "in_progress")]
    Doing,
    #[serde(alias = "completed")]
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    pub text: String,
    pub status: PlanStatus,
}

pub fn parse_plan(args: &Value) -> Option<Vec<PlanItem>> {
    let items: Vec<PlanItem> = serde_json::from_value(args.get("items")?.clone()).ok()?;
    let items: Vec<PlanItem> = items.into_iter().filter(|i| !i.text.trim().is_empty()).take(20).collect();
    (!items.is_empty()).then_some(items)
}

/// The checklist in force: the last `update_plan` that went through.
pub fn latest_plan(events: &[crate::events::Event]) -> Option<Vec<PlanItem>> {
    use crate::events::{visible, EventKind};
    let all = visible(events);
    let done = all.iter().rev().find_map(|e| match &e.kind {
        EventKind::ToolResult { name, ok: true, call_id, .. } if name == "update_plan" => Some(call_id.as_str()),
        _ => None,
    })?;
    all.iter().rev().find_map(|e| match &e.kind {
        EventKind::AssistantMessage { tool_calls, .. } => tool_calls.iter().find(|c| c.id == done).and_then(|c| parse_plan(&c.args())),
        _ => None,
    })
}

/// `ask_user` arguments: the question and its options.
pub fn parse_question(args: &Value) -> Option<(String, Vec<String>)> {
    let q = args.get("question")?.as_str()?.trim();
    let options = args
        .get("options")
        .and_then(|o| o.as_array())
        .map(|o| o.iter().filter_map(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).take(5).collect())
        .unwrap_or_default();
    (!q.is_empty()).then(|| (truncate(q, 1000), options))
}

pub fn spec(name: &str) -> Option<&'static ToolSpec> {
    REGISTRY.iter().find(|s| s.name == name)
}

/// OpenAI-compatible `tools` array for the chat request.
pub fn tools_json() -> Value {
    Value::Array(
        REGISTRY
            .iter()
            .map(|s| {
                json!({
                    "type": "function",
                    "function": {
                        "name": s.name,
                        "description": s.description,
                        "parameters": serde_json::from_str::<Value>(s.params).unwrap_or(json!({"type":"object"})),
                    }
                })
            })
            .collect(),
    )
}

/// One complete tool call from the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Raw JSON argument string, exactly as the model produced it.
    pub arguments: Arc<str>,
}

impl ToolCall {
    pub fn args(&self) -> Value {
        serde_json::from_str(&self.arguments).unwrap_or(Value::Null)
    }

    /// Short human label: `write_file · index.html`.
    pub fn headline(&self) -> String {
        let args = self.args();
        let target = target_of(&args);
        if target.is_empty() {
            self.name.clone()
        } else {
            format!("{} · {}", self.name, truncate(&target, 48))
        }
    }
}

/// What a call is about, in a few words: its path, query, question or the
/// first line of its code.
pub fn target_of(args: &Value) -> String {
    for key in ["path", "query", "question", "code"] {
        if let Some(v) = args.get(key).and_then(|v| v.as_str()) {
            return v.trim().lines().next().unwrap_or("").to_string();
        }
    }
    match parse_plan(args) {
        Some(p) => format!("{} of {} done", p.iter().filter(|i| i.status == PlanStatus::Done).count(), p.len()),
        None => String::new(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutcome {
    pub ok: bool,
    pub output: String,
    pub edit: Option<FileEdit>,
}

fn fail(msg: impl Into<String>) -> ToolOutcome {
    ToolOutcome { ok: false, output: msg.into(), edit: None }
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str())
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

const READ_LINES: usize = 400;

/// Numbered lines from `offset`, whole lines only, within the output limit.
/// Says how to read on when the file goes further.
fn read_part(content: &str, offset: usize, limit: usize) -> ToolOutcome {
    let total = content.lines().count();
    let from = offset.max(1);
    if total > 0 && from > total {
        return fail(format!("the file has {total} lines"));
    }
    let mut out = String::new();
    let mut last = from - 1;
    for (i, l) in content.lines().enumerate().skip(from - 1).take(limit.clamp(1, 2000)) {
        let row = format!("{:>4}  {l}\n", i + 1);
        if !out.is_empty() && out.len() + row.len() > MAX_OUTPUT_CHARS - 120 {
            break;
        }
        out.push_str(&row);
        last = i + 1;
    }
    out.truncate(out.trim_end_matches('\n').len());
    if last < total || from > 1 {
        out.push_str(&format!("\n(lines {from}-{last} of {total}"));
        out.push_str(&if last < total { format!("; read on with offset {})", last + 1) } else { ")".to_string() });
    }
    ToolOutcome { ok: true, output: out, edit: None }
}

/// Execute a call against the workspace. Pure: returns the edit to log; the
/// workspace itself only changes when the log is re-derived.
pub fn execute(call: &ToolCall, ws: &Workspace) -> ToolOutcome {
    let Some(spec) = spec(&call.name) else {
        return fail(format!("unknown tool `{}`", truncate(&call.name, 40)));
    };
    let args: Value = match serde_json::from_str(if call.arguments.trim().is_empty() { "{}" } else { &call.arguments }) {
        Ok(v) => v,
        Err(_) => return fail("arguments are not valid JSON; if the reply was cut off, write the file in smaller parts"),
    };
    let path = || -> Result<String, ToolOutcome> {
        let raw = arg_str(&args, "path").ok_or_else(|| fail("missing `path`"))?;
        clean_path(raw).ok_or_else(|| fail("invalid path (relative, a-z 0-9 . _ - / only, no ..)"))
    };
    let outcome = match spec.name {
        "list_files" => {
            if ws.files.is_empty() {
                ToolOutcome { ok: true, output: "(workspace is empty)".into(), edit: None }
            } else {
                let listing: Vec<String> = ws
                    .files
                    .iter()
                    .map(|(p, c)| format!("{p} ({} lines)", c.lines().count()))
                    .collect();
                ToolOutcome { ok: true, output: listing.join("\n"), edit: None }
            }
        }
        "read_file" => match path() {
            Err(e) => e,
            Ok(p) => match ws.get(&p) {
                None => fail(format!("{p}: no such file")),
                Some(content) => {
                    let num = |k: &str| args.get(k).and_then(|v| v.as_u64()).map(|n| n as usize);
                    read_part(content, num("offset").unwrap_or(1), num("limit").unwrap_or(READ_LINES))
                }
            },
        },
        "search_files" => {
            let Some(query) = arg_str(&args, "query").filter(|q| !q.trim().is_empty()) else {
                return fail("missing `query`");
            };
            let needle = query.to_lowercase();
            let mut hits = Vec::new();
            for (p, content) in &ws.files {
                for (i, line) in content.lines().enumerate() {
                    if line.to_lowercase().contains(&needle) {
                        hits.push(format!("{p}:{}: {}", i + 1, truncate(line.trim(), 120)));
                    }
                }
            }
            if hits.is_empty() {
                ToolOutcome { ok: true, output: format!("no matches for `{}`", truncate(query, 60)), edit: None }
            } else {
                ToolOutcome { ok: true, output: hits.into_iter().take(80).collect::<Vec<_>>().join("\n"), edit: None }
            }
        }
        "write_file" => match path() {
            Err(e) => e,
            Ok(p) => {
                let Some(content) = arg_str(&args, "content") else {
                    return fail("missing `content`");
                };
                if content.len() > MAX_FILE_BYTES {
                    return fail("file too large for the phone workspace (200 KB max)");
                }
                let before = ws.get(&p).cloned();
                if before.is_none() && ws.files.len() >= MAX_FILES {
                    return fail("workspace is full (64 files)");
                }
                let verb = if before.is_some() { "updated" } else { "created" };
                ToolOutcome {
                    ok: true,
                    output: format!("{verb} {p} ({} lines)", content.lines().count()),
                    edit: Some(FileEdit { path: p, before, after: Some(Arc::from(content)) }),
                }
            }
        },
        "edit_file" => match path() {
            Err(e) => e,
            Ok(p) => {
                let (Some(search), Some(replace)) = (arg_str(&args, "search"), arg_str(&args, "replace")) else {
                    return fail("missing `search` or `replace`");
                };
                let Some(before) = ws.get(&p).cloned() else {
                    return fail(format!("{p}: no such file"));
                };
                match apply_search_replace(&before, search, replace) {
                    Err(e) => fail(format!("{p}: {e}")),
                    Ok(after) => {
                        if after.len() > MAX_FILE_BYTES {
                            return fail("file too large for the phone workspace (200 KB max)");
                        }
                        ToolOutcome {
                            ok: true,
                            output: format!("edited {p}"),
                            edit: Some(FileEdit { path: p, before: Some(before), after: Some(Arc::from(after)) }),
                        }
                    }
                }
            }
        },
        "multi_edit" => match path() {
            Err(e) => e,
            Ok(p) => {
                let Some(edits) = args.get("edits").and_then(|v| v.as_array()).filter(|e| !e.is_empty()) else {
                    return fail("missing `edits`");
                };
                let Some(before) = ws.get(&p).cloned() else {
                    return fail(format!("{p}: no such file"));
                };
                let mut text = before.to_string();
                for (i, e) in edits.iter().enumerate() {
                    let (Some(search), Some(replace)) = (arg_str(e, "search"), arg_str(e, "replace")) else {
                        return fail(format!("edit {}: missing `search` or `replace`", i + 1));
                    };
                    text = match apply_search_replace(&text, search, replace) {
                        Ok(t) => t,
                        Err(why) => return fail(format!("{p}: edit {} of {}: {why}. Nothing was changed.", i + 1, edits.len())),
                    };
                }
                if text.len() > MAX_FILE_BYTES {
                    return fail("file too large for the phone workspace (200 KB max)");
                }
                ToolOutcome {
                    ok: true,
                    output: format!("edited {p} ({} changes)", edits.len()),
                    edit: Some(FileEdit { path: p, before: Some(before), after: Some(Arc::from(text)) }),
                }
            }
        },
        "update_plan" => match parse_plan(&args) {
            None => fail("`items` must be a list of {text, status: todo | doing | done}"),
            Some(items) => {
                let done = items.iter().filter(|i| i.status == PlanStatus::Done).count();
                ToolOutcome { ok: true, output: format!("plan shown: {done} of {} done", items.len()), edit: None }
            }
        },
        "ask_user" => match parse_question(&args) {
            None => fail("missing `question`"),
            Some(_) => ToolOutcome { ok: true, output: String::new(), edit: None },
        },
        "run_js" => match arg_str(&args, "code").filter(|c| !c.trim().is_empty()) {
            None => fail("missing `code`"),
            Some(_) => ToolOutcome { ok: true, output: String::new(), edit: None },
        },
        "check_page" => match path() {
            Err(e) => e,
            Ok(p) if ws.get(&p).is_none() => fail(format!("{p}: no such file")),
            Ok(_) => ToolOutcome { ok: true, output: String::new(), edit: None },
        },
        "delete_file" => match path() {
            Err(e) => e,
            Ok(p) => match ws.get(&p).cloned() {
                None => fail(format!("{p}: no such file")),
                Some(before) => ToolOutcome {
                    ok: true,
                    output: format!("deleted {p}"),
                    edit: Some(FileEdit { path: p, before: Some(before), after: None }),
                },
            },
        },
        _ => fail("unhandled tool"),
    };
    ToolOutcome { output: truncate(&outcome.output, MAX_OUTPUT_CHARS), ..outcome }
}

/// One streamed fragment of `choices[0].delta.tool_calls[i]`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolCallFragment {
    pub index: usize,
    pub id: Option<String>,
    pub name: Option<String>,
    pub arguments: Option<String>,
}

/// Accumulates streamed tool-call fragments into complete calls (OpenAI /
/// OpenRouter streaming shape: id + name arrive first, arguments in pieces).
#[derive(Debug, Clone, Default)]
pub struct ToolCallAccumulator {
    slots: Vec<(Option<String>, String, String)>,
}

impl ToolCallAccumulator {
    pub fn push(&mut self, frag: &ToolCallFragment) {
        if frag.index >= 32 {
            return;
        }
        while self.slots.len() <= frag.index {
            self.slots.push((None, String::new(), String::new()));
        }
        let slot = &mut self.slots[frag.index];
        if let Some(id) = &frag.id {
            if !id.is_empty() {
                slot.0 = Some(id.clone());
            }
        }
        if let Some(name) = &frag.name {
            slot.1.push_str(name);
        }
        if let Some(args) = &frag.arguments {
            slot.2.push_str(args);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.slots.iter().all(|s| s.1.is_empty())
    }

    /// Name of the call currently being streamed (for the live status).
    pub fn current_name(&self) -> Option<String> {
        self.slots.iter().rev().find(|s| !s.1.is_empty()).map(|s| s.1.clone())
    }

    pub fn finish(&self, turn_salt: &str) -> Vec<ToolCall> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.1.is_empty())
            .map(|(i, s)| ToolCall {
                id: s.0.clone().unwrap_or_else(|| format!("call_{turn_salt}_{i}")),
                name: s.1.clone(),
                arguments: if s.2.trim().is_empty() { "{}".into() } else { Arc::from(s.2.as_str()) },
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall { id: "c1".into(), name: name.into(), arguments: Arc::from(args.to_string()) }
    }

    #[test]
    fn registry_json_is_valid_openai_tools() {
        let tools = tools_json();
        let arr = tools.as_array().unwrap();
        assert_eq!(arr.len(), REGISTRY.len());
        for t in arr {
            assert_eq!(t["type"], "function");
            assert_eq!(t["function"]["parameters"]["type"], "object");
        }
    }

    #[test]
    fn write_then_read_via_edits() {
        let ws = Workspace::default();
        let out = execute(&call("write_file", json!({"path":"app.py","content":"print(1)\n"})), &ws);
        assert!(out.ok);
        let edit = out.edit.unwrap();
        assert_eq!(edit.before, None);
        let mut ws2 = Workspace::default();
        ws2.files.insert(edit.path.clone(), edit.after.clone().unwrap());
        let read = execute(&call("read_file", json!({"path":"app.py"})), &ws2);
        assert!(read.output.contains("1  print(1)"));
        let edited = execute(&call("edit_file", json!({"path":"app.py","search":"1","replace":"2"})), &ws2);
        assert_eq!(edited.edit.unwrap().after.as_deref(), Some("print(2)\n"));
    }

    #[test]
    fn bad_calls_fail_softly() {
        let ws = Workspace::default();
        assert!(!execute(&call("nope", json!({})), &ws).ok);
        assert!(!execute(&ToolCall { id: "x".into(), name: "read_file".into(), arguments: "{bad".into() }, &ws).ok);
        assert!(!execute(&call("read_file", json!({"path":"../x"})), &ws).ok);
        assert!(!execute(&call("delete_file", json!({"path":"missing.txt"})), &ws).ok);
        assert!(execute(&call("list_files", json!({})), &ws).output.contains("empty"));
    }

    #[test]
    fn accumulator_joins_fragments() {
        let mut acc = ToolCallAccumulator::default();
        acc.push(&ToolCallFragment { index: 0, id: Some("call_a".into()), name: Some("write_file".into()), arguments: Some("{\"pa".into()) });
        acc.push(&ToolCallFragment { index: 0, arguments: Some("th\":\"a\",\"content\":\"x\"}".into()), ..Default::default() });
        acc.push(&ToolCallFragment { index: 1, name: Some("list_files".into()), ..Default::default() });
        assert_eq!(acc.current_name().as_deref(), Some("list_files"));
        let calls = acc.finish("t9");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id, "call_a");
        assert_eq!(calls[0].args()["path"], "a");
        assert_eq!(calls[1].id, "call_t9_1");
        assert_eq!(&*calls[1].arguments, "{}");
        assert_eq!(calls[0].headline(), "write_file · a");
    }

    #[test]
    fn long_files_read_in_parts() {
        let mut ws = Workspace::default();
        ws.files.insert("big.txt".into(), (1..=1000).map(|i| format!("line number {i}\n")).collect::<String>().into());
        let a = execute(&call("read_file", json!({"path":"big.txt"})), &ws);
        assert!(a.output.contains("   1  line number 1\n"));
        let next: usize = a.output.rsplit("offset ").next().unwrap().trim_end_matches(')').parse().unwrap();
        let b = execute(&call("read_file", json!({"path":"big.txt","offset":next,"limit":5})), &ws);
        assert!(b.output.starts_with(&format!("{next:>4}  line number {next}")), "{}", b.output);
        assert!(a.output.chars().count() <= MAX_OUTPUT_CHARS);
        assert!(!execute(&call("read_file", json!({"path":"big.txt","offset":5000})), &ws).ok);
        // A short file reads exactly as it always did: no footer.
        ws.files.insert("s.txt".into(), "one\ntwo".into());
        assert_eq!(execute(&call("read_file", json!({"path":"s.txt"})), &ws).output, "   1  one\n   2  two");
    }

    #[test]
    fn multi_edit_is_all_or_nothing() {
        let mut ws = Workspace::default();
        ws.files.insert("a.js".into(), "let a = 1;\nlet b = 2;\n".into());
        let ok = execute(&call("multi_edit", json!({"path":"a.js","edits":[{"search":"a = 1","replace":"a = 10"},{"search":"b = 2","replace":"b = 20"}]})), &ws);
        assert_eq!(ok.edit.unwrap().after.as_deref(), Some("let a = 10;\nlet b = 20;\n"));
        let bad = execute(&call("multi_edit", json!({"path":"a.js","edits":[{"search":"a = 1","replace":"x"},{"search":"zzz","replace":"y"}]})), &ws);
        assert!(!bad.ok && bad.edit.is_none() && bad.output.contains("edit 2 of 2"), "{}", bad.output);
    }

    #[test]
    fn plan_and_question_arguments() {
        let plan = json!({"items":[{"text":"Build","status":"done"},{"text":"Test","status":"in_progress"}]});
        assert_eq!(parse_plan(&plan).unwrap()[1].status, PlanStatus::Doing);
        assert!(execute(&call("update_plan", plan.clone()), &Workspace::default()).output.contains("1 of 2"));
        assert_eq!(target_of(&plan), "1 of 2 done");
        assert!(!execute(&call("update_plan", json!({"items":[]})), &Workspace::default()).ok);
        assert_eq!(parse_question(&json!({"question":"Which?","options":["A"," ","B"]})).unwrap().1, vec!["A", "B"]);
        assert!(!execute(&call("check_page", json!({"path":"none.html"})), &Workspace::default()).ok);
    }
}
