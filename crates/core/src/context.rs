//! Deterministic context assembly (Aider pattern, ported: a "repo map" of
//! the workspace built from file names + top-level symbol lines — no
//! embeddings, no retrieval, no randomness — plus whole-turn trimming to a
//! token budget). The same log always yields the same request.

use crate::events::{active_summary, derive_messages, visible, Event, EventKind, WireMessage};
use crate::tools::truncate;
use crate::workspace::Workspace;
use std::sync::Arc;

pub const DEFAULT_BUDGET_TOKENS: usize = 24_000;
pub const REPO_MAP_BUDGET_TOKENS: usize = 1_500;

const SYSTEM_BASE: &str = "You are Harness, a concise coding and writing agent running in the user's phone browser. \
You have a small virtual workspace of text files and tools to list, read, search, write, edit (exact SEARCH/REPLACE), and delete them. \
Use tools when the user asks you to build, change, or inspect files; otherwise just answer. \
After tool work, reply with a short summary. Use fenced code blocks with a language tag for code you show. \
HTML in an ```html block can be previewed by the user.";

const SYSTEM_TOOLS: &str = "\n\nFor work with three or more steps, keep a checklist with update_plan. \
Prefer edit_file or multi_edit over rewriting a whole file. \
After you build or change a page, run check_page and fix what it reports; use run_js to test logic. \
Ask with ask_user only when a wrong guess would waste work.";

const SYSTEM_PLAN: &str = "\n\nPLAN MODE: do not change files and do not run code. Read what you need, \
then reply with a short plan: the goal in one line, numbered steps that name the files they touch, and any risk or open question. \
The user will approve the plan before you build it.";

/// Workspace files whose text is standing guidance for the agent.
pub const GUIDE_FILES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
const GUIDE_CHARS: usize = 6_000;

/// Budgets offered in settings (tokens).
pub const BUDGETS: [usize; 5] = [12_000, 24_000, 64_000, 128_000, 200_000];

/// Cheap, deterministic token estimate (~4 chars/token).
pub fn estimate_tokens(chars: usize) -> usize {
    chars.div_ceil(4)
}

fn is_symbol_line(line: &str) -> bool {
    const PREFIXES: [&str; 22] = [
        "fn ", "pub fn ", "async fn ", "pub async fn ", "struct ", "pub struct ", "enum ", "pub enum ",
        "impl ", "trait ", "pub trait ", "mod ", "class ", "def ", "async def ", "function ", "export ",
        "interface ", "type ", "const ", "# ", "## ",
    ];
    let trimmed = line.trim_start();
    // Only top-level-ish lines (≤ 4 columns of indent) count as structure.
    let indent = line.len() - trimmed.len();
    indent <= 4 && PREFIXES.iter().any(|p| trimmed.starts_with(p)) || trimmed.starts_with("<title>")
}

/// Repo map: sorted paths, line counts, and up to 8 symbol lines per file,
/// cut to `budget_tokens`.
pub fn repo_map(ws: &Workspace, budget_tokens: usize) -> String {
    if ws.files.is_empty() {
        return String::new();
    }
    let budget_chars = budget_tokens * 4;
    let mut out = String::new();
    let total = ws.files.len();
    for (shown, (path, content)) in ws.files.iter().enumerate() {
        let mut block = format!("{path} ({} lines)\n", content.lines().count());
        for line in content.lines().filter(|l| is_symbol_line(l)).take(8) {
            let line = line.trim_end();
            let line: String = line.chars().take(96).collect();
            block.push_str(&format!("  │ {line}\n"));
        }
        if out.len() + block.len() > budget_chars {
            out.push_str(&format!("… {} more file(s) not shown\n", total - shown));
            break;
        }
        out.push_str(&block);
    }
    out.trim_end().to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContextPlan {
    /// Old tool results and file bodies shortened to make room.
    pub trimmed_results: usize,
    /// True when a summary stands in for older turns.
    pub summarized: bool,
    pub system: String,
    pub repo_map: String,
    /// The full request history: system first, then the kept turns.
    pub messages: Vec<WireMessage>,
    pub kept_groups: usize,
    pub dropped_groups: usize,
    pub est_tokens: usize,
    pub budget_tokens: usize,
}

/// Split history into groups that each start at a user message, so trimming
/// never orphans a tool result from its call.
fn groups(history: Vec<WireMessage>) -> Vec<Vec<WireMessage>> {
    let mut out: Vec<Vec<WireMessage>> = Vec::new();
    for m in history {
        if m.role == "user" || out.is_empty() {
            out.push(vec![m]);
        } else if let Some(last) = out.last_mut() {
            last.push(m);
        }
    }
    out
}

/// What shapes a request besides the log and the workspace.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options<'a> {
    /// The user's standing instructions.
    pub instructions: &'a str,
    pub plan: bool,
    /// Tools are offered with this request.
    pub tools: bool,
}

pub fn assemble(events: &[Event], ws: &Workspace, budget_tokens: usize) -> ContextPlan {
    assemble_with(events, ws, budget_tokens, Options::default())
}

fn system_prompt(events: &[Event], ws: &Workspace, map: &str, o: Options) -> String {
    let mut s = String::from(SYSTEM_BASE);
    if o.tools && !o.plan {
        s.push_str(SYSTEM_TOOLS);
    }
    if o.plan {
        s.push_str(SYSTEM_PLAN);
    }
    if !o.instructions.trim().is_empty() {
        s.push_str("\n\nThe user's standing instructions:\n");
        s.push_str(o.instructions.trim());
    }
    for name in GUIDE_FILES {
        if let Some(text) = ws.get(name).filter(|t| !t.trim().is_empty()) {
            s.push_str(&format!("\n\nProject guide ({name}):\n{}", truncate(text.trim(), GUIDE_CHARS)));
        }
    }
    if let Some((summary, _)) = active_summary(events) {
        s.push_str("\n\nSummary of the earlier conversation (older messages are no longer shown):\n");
        s.push_str(summary);
    }
    if map.is_empty() {
        s.push_str("\n\nWorkspace: (empty)");
    } else {
        s.push_str("\n\nWorkspace repo map:\n");
        s.push_str(map);
    }
    s
}

/// Results and bodies longer than this are shortened when space is tight.
const PRUNE_OVER: usize = 700;

/// Shorten one old message in place. Returns the chars it gave back.
fn prune(m: &mut WireMessage) -> usize {
    let before = m.chars();
    if m.role == "tool" {
        if let Some(text) = m.content.text.as_mut().filter(|t| t.len() > PRUNE_OVER) {
            let head: String = text.chars().take(300).collect();
            *text = format!("{head}\n(older output shortened; call the tool again if you need it)");
        }
    }
    m.content.images.clear();
    for c in &mut m.tool_calls {
        if c.function.arguments.len() <= PRUNE_OVER {
            continue;
        }
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&c.function.arguments) else { continue };
        shorten(&mut v);
        c.function.arguments = Arc::from(v.to_string());
    }
    before.saturating_sub(m.chars())
}

fn shorten(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::String(t) if t.len() > 240 => *t = format!("({} lines; see the workspace)", t.lines().count()),
        serde_json::Value::Array(a) => a.iter_mut().for_each(shorten),
        serde_json::Value::Object(o) => o.values_mut().for_each(shorten),
        _ => {}
    }
}

/// Characters of picture data one request may carry. The proxy refuses bodies
/// over 1 MiB, and every step sends the history again.
pub const MAX_PICTURE_CHARS: usize = 700_000;
const PICTURE_GONE: &str = "[a picture was attached here; it is no longer sent]";

/// Keep the newest pictures that fit; older ones become a line of text.
fn limit_pictures(history: &mut [WireMessage]) {
    let mut left = MAX_PICTURE_CHARS;
    for m in history.iter_mut().rev() {
        let before = m.content.images.len();
        m.content.images.retain(|i| {
            let fits = i.len() <= left;
            left = if fits { left - i.len() } else { 0 };
            fits
        });
        if m.content.images.len() < before {
            let text = m.content.text.take().unwrap_or_default();
            m.content.text = Some(format!("{text}\n{PICTURE_GONE}").trim_start().to_string());
        }
    }
}

/// Messages at the end that are never shortened: the step in hand.
const KEEP_FRESH: usize = 6;

pub fn assemble_with(events: &[Event], ws: &Workspace, budget_tokens: usize, o: Options) -> ContextPlan {
    let map = repo_map(ws, REPO_MAP_BUDGET_TOKENS);
    let system = system_prompt(events, ws, &map, o);
    let system_tokens = estimate_tokens(system.len());
    let mut history = derive_messages(events);
    limit_pictures(&mut history);
    // 1. Shorten old tool output and file bodies, oldest first, until it
    //    fits. The newest turn can be a long run of steps, so this reaches
    //    into it too, short of the last few messages.
    let limit = budget_tokens.saturating_sub(system_tokens) * 4;
    let mut size: usize = history.iter().map(WireMessage::chars).sum();
    let mut trimmed_results = 0;
    let stop = history.len().saturating_sub(KEEP_FRESH);
    for m in &mut history[..stop] {
        if size <= limit {
            break;
        }
        let gain = prune(m);
        if gain > 0 {
            trimmed_results += 1;
            size -= gain;
        }
    }
    // 2. Then let whole turns go, oldest first.
    let all = groups(history);
    let total_groups = all.len();
    let mut kept: Vec<Vec<WireMessage>> = Vec::new();
    let mut used = system_tokens;
    for (i, group) in all.into_iter().rev().enumerate() {
        let cost: usize = estimate_tokens(group.iter().map(WireMessage::chars).sum());
        // The newest group is always kept, even over budget.
        if i > 0 && used + cost > budget_tokens {
            break;
        }
        used += cost;
        kept.push(group);
    }
    kept.reverse();
    let kept_groups = kept.len();
    let mut messages = vec![WireMessage::text("system", system.clone())];
    messages.extend(kept.into_iter().flatten());
    ContextPlan {
        trimmed_results,
        summarized: active_summary(events).is_some(),
        system,
        repo_map: map,
        messages,
        kept_groups,
        dropped_groups: total_groups - kept_groups,
        est_tokens: used,
        budget_tokens,
    }
}

// --- compaction -------------------------------------------------------------

const COMPACT_PROMPT: &str = "Summarize the conversation above so that an agent can carry on from your summary alone. \
Keep: what the user wants and every preference or rule they gave, decisions and why, the state of each file, what was tried and failed, \
exact names, numbers and error messages that still matter, and what is left to do. Leave out small talk and anything already superseded. \
Use short headed sections with bullets. Do not address the user and do not call tools.";

/// A request that sums up the older part of a chat.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactPlan {
    pub messages: Vec<WireMessage>,
    /// The summary will stand for every event up to this one.
    pub upto_seq: u64,
    pub before_tokens: usize,
    /// The older part did not fit in one request: after this summary, plan
    /// again to take in the rest.
    pub more: bool,
}

/// Plan a compaction that keeps the last `keep_turns` user messages as they
/// are. `None` when there is too little before them to be worth it.
pub fn plan_compaction(events: &[Event], ws: &Workspace, budget_tokens: usize, keep_turns: usize) -> Option<CompactPlan> {
    let covered = active_summary(events).map(|(_, u)| u).unwrap_or(0);
    let all = visible(events);
    let users: Vec<u64> = all
        .iter()
        .filter(|e| e.seq > covered && matches!(e.kind, EventKind::UserMessage { .. }))
        .map(|e| e.seq)
        .collect();
    if users.len() <= keep_turns {
        return None;
    }
    let first_kept = users[users.len() - keep_turns.max(1)];
    let upto_seq = if keep_turns == 0 { all.last()?.seq } else { all.iter().rev().find(|e| e.seq < first_kept)?.seq };
    let before_tokens = assemble(events, ws, usize::MAX / 8).est_tokens;
    let part = |upto: u64| {
        let older: Vec<Event> = events.iter().filter(|e| e.seq <= upto).cloned().collect();
        assemble(&older, &Workspace::default(), budget_tokens)
    };
    let (mut plan, all_of_it) = (part(upto_seq), upto_seq);
    let mut upto_seq = upto_seq;
    if plan.dropped_groups > 0 {
        // Never mark a message as summed up that the model did not get to
        // read: take the longest run from the start that fits whole.
        let ends: Vec<u64> = users[1..].iter().filter(|u| **u <= upto_seq).filter_map(|u| all.iter().rev().find(|e| e.seq < *u)).map(|e| e.seq).collect();
        let fits = ends.partition_point(|u| part(*u).dropped_groups == 0);
        upto_seq = *ends.get(fits.saturating_sub(1))?;
        plan = part(upto_seq);
    }
    if plan.messages.len() < 3 {
        return None;
    }
    // The tools are not offered here, so their calls are told in words.
    for m in &mut plan.messages {
        if !m.tool_calls.is_empty() {
            let calls: Vec<String> = m.tool_calls.iter().map(|c| format!("[called {} {}]", c.function.name, truncate(&c.function.arguments, 400))).collect();
            let text = [m.content.text.clone().unwrap_or_default(), calls.join("\n")].join("\n");
            m.content.text = Some(text.trim().to_string());
            m.tool_calls.clear();
        }
        if m.role == "tool" {
            m.role = "user".into();
            m.tool_call_id = None;
            m.content.text = m.content.text.take().map(|t| format!("[tool result] {t}"));
        }
    }
    plan.messages.push(WireMessage::text("user", COMPACT_PROMPT));
    Some(CompactPlan { messages: plan.messages, upto_seq, before_tokens, more: upto_seq < all_of_it })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{append, EventKind};

    #[test]
    fn old_pictures_stop_being_sent_once_they_add_up() {
        let mut log = Vec::new();
        let pic: std::sync::Arc<str> = "x".repeat(MAX_PICTURE_CHARS / 2 - 10).into();
        for i in 0..3 {
            append(&mut log, EventKind::UserMessage { id: format!("u{i}"), text: format!("look {i}"), images: vec![pic.clone()] }, 0.0);
        }
        let plan = assemble(&log, &Workspace::default(), 100_000);
        let sent: Vec<usize> = plan.messages[1..].iter().map(|m| m.content.images.len()).collect();
        assert_eq!(sent, [0, 1, 1]);
        assert!(plan.messages[1].content.as_deref().unwrap().contains("no longer sent"));
    }

    fn ws() -> Workspace {
        let mut ws = Workspace::default();
        ws.files.insert("src/main.rs".into(), "use x;\n\npub fn main() {\n    run();\n}\nstruct App;\n".into());
        ws.files.insert("index.html".into(), "<html>\n<title>Tip</title>\n</html>\n".into());
        ws
    }

    #[test]
    fn repo_map_is_deterministic_and_structural() {
        let a = repo_map(&ws(), 500);
        let b = repo_map(&ws(), 500);
        assert_eq!(a, b);
        assert!(a.starts_with("index.html (3 lines)"), "sorted by path: {a}");
        assert!(a.contains("│ pub fn main() {"));
        assert!(a.contains("│ struct App;"));
        assert!(!a.contains("run();"), "bodies are not in the map");
        assert_eq!(repo_map(&Workspace::default(), 500), "");
    }

    #[test]
    fn repo_map_respects_budget() {
        let mut big = Workspace::default();
        for i in 0..50 {
            big.files.insert(format!("f{i:02}.rs"), "fn a() {}\n".repeat(3).into());
        }
        let map = repo_map(&big, 50);
        assert!(map.len() <= 50 * 4 + 40);
        assert!(map.contains("more file(s) not shown"));
    }

    #[test]
    fn assemble_trims_oldest_whole_turns() {
        let mut log = Vec::new();
        for i in 0..6 {
            append(&mut log, EventKind::UserMessage { images: vec![], id: format!("u{i}"), text: "x".repeat(2000) }, 0.0);
        }
        let plan = assemble(&log, &ws(), 1500);
        assert_eq!(plan.messages[0].role, "system");
        assert!(plan.messages[0].content.as_deref().unwrap().contains("repo map"));
        assert!(plan.dropped_groups > 0);
        assert_eq!(plan.kept_groups + plan.dropped_groups, 6);
        assert!(plan.kept_groups >= 1);
        let again = assemble(&log, &ws(), 1500);
        assert_eq!(plan, again, "same log → same request");
    }

    #[test]
    fn a_summary_never_covers_messages_the_model_did_not_see() {
        let mut log = Vec::new();
        for i in 0..12 {
            append(&mut log, EventKind::user(format!("u{i}"), format!("fact-{i} {}", "x".repeat(4000))), 0.0);
        }
        let mut seen = String::new();
        for pass in 0.. {
            assert!(pass < 12, "every pass moves on");
            // One short message left over is kept as it is.
            let Some(plan) = plan_compaction(&log, &Workspace::default(), 5_000, 2) else {
                assert!(pass > 1 && seen.contains("fact-8 "), "stopped early at {pass}");
                break;
            };
            let sent: String = plan.messages.iter().filter_map(|m| m.content.text.clone()).collect();
            let covered = log.iter().filter(|e| e.seq <= plan.upto_seq).count();
            seen.push_str(&sent);
            for e in &log {
                if let EventKind::UserMessage { text, .. } = &e.kind {
                    let fact = text.split(' ').next().unwrap();
                    assert!(e.seq > plan.upto_seq || seen.contains(&format!("{fact} ")), "{fact} left out of {covered}");
                }
            }
            append(&mut log, EventKind::Compact { upto_seq: plan.upto_seq, summary: format!("sum {pass}"), model: "m".into(), before_tokens: 0 }, 0.0);
            if !plan.more {
                assert!(pass > 0, "one request was not enough");
                break;
            }
        }
        assert!(!seen.contains("fact-10 "), "the last two stay word for word");
    }

    fn turn(log: &mut Vec<Event>, n: usize, body: &str) {
        use crate::permissions::ApprovalMode;
        use crate::tools::ToolCall;
        let t = format!("t{n}");
        append(log, EventKind::user(format!("u{n}"), format!("do {n}")), 0.0);
        append(log, EventKind::TurnStart { turn: t.clone(), model: "m".into(), mode: ApprovalMode::Auto, retry_of: None, plan: false }, 0.0);
        let call = ToolCall { id: format!("c{n}"), name: "write_file".into(), arguments: serde_json::json!({"path":"a.txt","content":body}).to_string().into() };
        append(log, EventKind::AssistantMessage { turn: t.clone(), step: 1, text: String::new(), tool_calls: vec![call], partial: false, reasoning: "secret thoughts".into() }, 0.0);
        append(log, EventKind::ToolResult { turn: t.clone(), call_id: format!("c{n}"), name: "write_file".into(), ok: true, output: body.into(), edit: None }, 0.0);
        append(log, EventKind::AssistantMessage { turn: t, step: 2, text: format!("did {n}"), tool_calls: vec![], partial: false, reasoning: String::new() }, 0.0);
    }

    #[test]
    fn tight_budgets_shorten_old_output_before_dropping_turns() {
        let mut log = Vec::new();
        for n in 0..5 {
            turn(&mut log, n, &"long line of text\n".repeat(200));
        }
        let roomy = assemble(&log, &Workspace::default(), 200_000);
        assert_eq!((roomy.trimmed_results, roomy.dropped_groups), (0, 0));
        let tight = assemble(&log, &Workspace::default(), 4_000);
        assert!(tight.trimmed_results > 0);
        assert_eq!(tight.dropped_groups, 0, "shortening was enough");
        assert!(tight.est_tokens <= 4_000, "{}", tight.est_tokens);
        for m in &tight.messages {
            for c in &m.tool_calls {
                let v: serde_json::Value = serde_json::from_str(&c.function.arguments).expect("still valid JSON");
                assert_eq!(v["path"], "a.txt");
            }
        }
        let raw = serde_json::to_string(&tight.messages).unwrap();
        assert!(!raw.contains("secret thoughts"), "thinking text is never sent back");
    }

    #[test]
    fn options_shape_the_system_prompt() {
        let mut w = ws();
        w.files.insert("AGENTS.md".into(), "Always use tabs.".into());
        let p = assemble_with(&[], &w, 24_000, Options { instructions: "Answer in French.", plan: true, tools: true });
        for part in ["PLAN MODE", "Answer in French.", "Always use tabs.", "Workspace repo map"] {
            assert!(p.system.contains(part), "{part}");
        }
        assert!(!p.system.contains("check_page"), "no build advice while planning");
        assert!(!assemble(&[], &ws(), 24_000).system.contains("standing instructions"));
    }

    #[test]
    fn compaction_replaces_old_turns_with_a_summary() {
        let mut log = Vec::new();
        for n in 0..6 {
            turn(&mut log, n, "body");
        }
        let plan = plan_compaction(&log, &Workspace::default(), 24_000, 2).unwrap();
        assert!(plan.messages.iter().all(|m| m.tool_calls.is_empty() && m.role != "tool"));
        assert_eq!(plan.messages.last().unwrap().role, "user");
        append(&mut log, EventKind::Compact { upto_seq: plan.upto_seq, summary: "We did 0 to 3.".into(), model: "m".into(), before_tokens: 9 }, 0.0);
        let after = assemble(&log, &Workspace::default(), 24_000);
        assert!(after.summarized && after.system.contains("We did 0 to 3."));
        let users: Vec<_> = after.messages.iter().filter(|m| m.role == "user").map(|m| m.content.text.clone().unwrap()).collect();
        assert_eq!(users, vec!["do 4", "do 5"]);
        assert!(plan_compaction(&log, &Workspace::default(), 24_000, 2).is_none(), "nothing new to sum up");
        // A second round carries the first summary along.
        turn(&mut log, 7, "body");
        let again = plan_compaction(&log, &Workspace::default(), 24_000, 1).unwrap();
        assert!(again.messages[0].content.text.as_deref().unwrap().contains("We did 0 to 3."));
    }
}
