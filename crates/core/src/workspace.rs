//! Browser-local virtual workspace the agent's tools act on.
//!
//! State is never stored on its own: it is *derived* by folding the
//! `tool/result` edits in the append-only log, skipping edits that an
//! `edit/undo` event reverted (Aider's "undo is a first-class action",
//! ported as a log event instead of a git commit).

use crate::events::{visible, Event, EventKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub const MAX_FILE_BYTES: usize = 200 * 1024;
pub const MAX_FILES: usize = 64;

/// One file change. `before`/`after` of `None` mean "absent" (create /
/// delete). File bodies are shared (`Arc<str>`): the log, the transcript and
/// the derived workspace all point at the same bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileEdit {
    pub path: String,
    #[serde(default)]
    pub before: Option<Arc<str>>,
    #[serde(default)]
    pub after: Option<Arc<str>>,
}

/// The file edit an event carries, whoever made it (a tool or the user).
pub fn edit_of(event: &Event) -> Option<&FileEdit> {
    match &event.kind {
        EventKind::ToolResult { edit: Some(edit), .. } | EventKind::WorkspaceEdit { edit } => Some(edit),
        _ => None,
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Workspace {
    pub files: BTreeMap<String, Arc<str>>,
}

impl Workspace {
    /// Fold the log's edits (in order), skipping undone ones.
    pub fn derive(events: &[Event]) -> Self {
        let undone = undone_set(events);
        let mut files = BTreeMap::new();
        for event in visible(events) {
            let Some(edit) = edit_of(event) else { continue };
            if undone.contains(&event.seq) {
                continue;
            }
            match &edit.after {
                Some(content) => {
                    files.insert(edit.path.clone(), content.clone());
                }
                None => {
                    files.remove(&edit.path);
                }
            }
        }
        Workspace { files }
    }

    pub fn get(&self, path: &str) -> Option<&Arc<str>> {
        self.files.get(path)
    }

    pub fn total_bytes(&self) -> usize {
        self.files.values().map(|c| c.len()).sum()
    }

    pub fn total_lines(&self) -> usize {
        self.files.values().map(|c| c.lines().count()).sum()
    }
}

pub fn undone_set(events: &[Event]) -> BTreeSet<u64> {
    visible(events)
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::EditUndo { edit_seq } => Some(edit_seq),
            _ => None,
        })
        .collect()
}

/// An edit can be undone when it is not already undone and it is the latest
/// live edit of its path (Aider only undoes its own last change — undoing an
/// older edit under a newer one would silently resurrect stale text).
pub fn can_undo(events: &[Event], edit_seq: u64) -> bool {
    let undone = undone_set(events);
    if undone.contains(&edit_seq) {
        return false;
    }
    let live = visible(events);
    let Some(path) = live.iter().find(|e| e.seq == edit_seq).and_then(|e| edit_of(e)).map(|e| e.path.as_str()) else {
        return false;
    };
    let latest = live
        .iter()
        .filter(|e| !undone.contains(&e.seq))
        .filter(|e| edit_of(e).is_some_and(|edit| edit.path == path))
        .map(|e| e.seq)
        .max();
    latest == Some(edit_seq)
}

/// Normalise a model-supplied path: relative, no `..`, no empty segments,
/// conservative charset. Returns `None` for anything suspicious.
pub fn clean_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches("./").trim_start_matches('/');
    if trimmed.is_empty() || trimmed.len() > 120 {
        return None;
    }
    let mut parts = Vec::new();
    for part in trimmed.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        if !part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            return None;
        }
        parts.push(part);
    }
    Some(parts.join("/"))
}

/// Aider-style SEARCH/REPLACE: the search text must match exactly once.
pub fn apply_search_replace(content: &str, search: &str, replace: &str) -> Result<String, String> {
    if search.is_empty() {
        return Err("search text is empty".into());
    }
    let count = content.matches(search).count();
    match count {
        0 => Err("search text not found — read_file first and copy it exactly".into()),
        1 => Ok(content.replacen(search, replace, 1)),
        n => Err(format!("search text matches {n} places — include more context")),
    }
}

/// Net change per file between two points of one log: what the workspace was
/// with only the edits before `from_seq`, and what it is now. Files that ended
/// up as they started are left out.
pub fn net_changes(events: &[Event], from_seq: u64) -> Vec<FileEdit> {
    let undone = undone_set(events);
    let mut before = Workspace::default();
    for e in visible(events).into_iter().filter(|e| e.seq < from_seq && !undone.contains(&e.seq)) {
        if let Some(edit) = edit_of(e) {
            match &edit.after {
                Some(c) => before.files.insert(edit.path.clone(), c.clone()),
                None => before.files.remove(&edit.path),
            };
        }
    }
    let now = Workspace::derive(events);
    let paths: BTreeSet<&String> = before.files.keys().chain(now.files.keys()).collect();
    paths
        .into_iter()
        .filter(|p| before.files.get(*p) != now.files.get(*p))
        .map(|p| FileEdit { path: p.clone(), before: before.files.get(p).cloned(), after: now.files.get(p).cloned() })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffTag {
    Same,
    Add,
    Del,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub tag: DiffTag,
    pub text: String,
}

/// Line diff (LCS). Large inputs fall back to "all removed / all added" so
/// the phone never does quadratic work on a big file.
pub fn line_diff(before: &str, after: &str) -> Vec<DiffLine> {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    let line = |tag: DiffTag, l: &str| DiffLine { tag, text: l.to_string() };
    // Most edits touch a few lines: peel off what both ends share first, so
    // the quadratic part only sees the changed middle.
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (ma, mb) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut out: Vec<DiffLine> = a[..head].iter().map(|l| line(DiffTag::Same, l)).collect();
    let (n, m) = (ma.len(), mb.len());
    if n * m > 250_000 || n == 0 || m == 0 {
        out.extend(ma.iter().map(|l| line(DiffTag::Del, l)));
        out.extend(mb.iter().map(|l| line(DiffTag::Add, l)));
    } else {
        let w = m + 1;
        let mut lcs = vec![0u32; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[i * w + j] = if ma[i] == mb[j] {
                    lcs[(i + 1) * w + j + 1] + 1
                } else {
                    lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if ma[i] == mb[j] {
                out.push(line(DiffTag::Same, ma[i]));
                i += 1;
                j += 1;
            } else if lcs[(i + 1) * w + j] >= lcs[i * w + j + 1] {
                out.push(line(DiffTag::Del, ma[i]));
                i += 1;
            } else {
                out.push(line(DiffTag::Add, mb[j]));
                j += 1;
            }
        }
        out.extend(ma[i..].iter().map(|l| line(DiffTag::Del, l)));
        out.extend(mb[j..].iter().map(|l| line(DiffTag::Add, l)));
    }
    out.extend(a[a.len() - tail..].iter().map(|l| line(DiffTag::Same, l)));
    out
}

/// `(+added, -removed)` for a diff card header.
pub fn diff_stats(lines: &[DiffLine]) -> (usize, usize) {
    let add = lines.iter().filter(|l| l.tag == DiffTag::Add).count();
    let del = lines.iter().filter(|l| l.tag == DiffTag::Del).count();
    (add, del)
}

/// Collapse long unchanged runs to keep a diff card short: keep `context`
/// lines around each change; a `None` marks an elided gap.
pub fn diff_hunks(lines: &[DiffLine], context: usize) -> Vec<Option<DiffLine>> {
    let changed: Vec<bool> = lines.iter().map(|l| l.tag != DiffTag::Same).collect();
    let mut keep = vec![false; lines.len()];
    for (i, c) in changed.iter().enumerate() {
        if *c {
            let lo = i.saturating_sub(context);
            let hi = (i + context + 1).min(lines.len());
            for k in keep.iter_mut().take(hi).skip(lo) {
                *k = true;
            }
        }
    }
    let mut out = Vec::new();
    let mut gap = false;
    for (i, line) in lines.iter().enumerate() {
        if keep[i] {
            out.push(Some(line.clone()));
            gap = false;
        } else if !gap {
            out.push(None);
            gap = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{Event, EventKind};

    fn result(seq: u64, path: &str, before: Option<&str>, after: Option<&str>) -> Event {
        Event {
            seq,
            at: 0.0,
            kind: EventKind::ToolResult {
                turn: "t1".into(),
                call_id: format!("c{seq}"),
                name: "write_file".into(),
                ok: true,
                output: String::new(),
                edit: Some(FileEdit {
                    path: path.into(),
                    before: before.map(Arc::from),
                    after: after.map(Arc::from),
                }),
            },
        }
    }

    #[test]
    fn workspace_folds_edits_and_undo_restores() {
        let mut events = vec![
            result(1, "a.txt", None, Some("one")),
            result(2, "a.txt", Some("one"), Some("two")),
            result(3, "b.txt", None, Some("bee")),
        ];
        let ws = Workspace::derive(&events);
        assert_eq!(ws.get("a.txt").map(|c| &**c), Some("two"));
        assert!(can_undo(&events, 2));
        assert!(!can_undo(&events, 1), "older edit under a newer one is not undoable");
        events.push(Event { seq: 4, at: 0.0, kind: EventKind::EditUndo { edit_seq: 2 } });
        let ws = Workspace::derive(&events);
        assert_eq!(ws.get("a.txt").map(|c| &**c), Some("one"));
        assert!(!can_undo(&events, 2), "already undone");
        assert!(can_undo(&events, 1), "now the latest live edit");
        events.push(Event { seq: 5, at: 0.0, kind: EventKind::EditUndo { edit_seq: 1 } });
        assert!(Workspace::derive(&events).get("a.txt").is_none(), "create undone = gone");
        assert_eq!(events.len(), 5, "undo appends, never removes");
    }

    #[test]
    fn delete_edit_removes_file() {
        let events = vec![result(1, "x.rs", None, Some("fn x() {}")), result(2, "x.rs", Some("fn x() {}"), None)];
        assert!(Workspace::derive(&events).files.is_empty());
    }

    #[test]
    fn path_cleaning_blocks_escapes() {
        assert_eq!(clean_path("./src/main.rs"), Some("src/main.rs".into()));
        assert_eq!(clean_path("/abs.txt"), Some("abs.txt".into()));
        assert_eq!(clean_path("../etc/passwd"), None);
        assert_eq!(clean_path("a//b"), None);
        assert_eq!(clean_path("a/<script>.js"), None);
        assert_eq!(clean_path(""), None);
    }

    #[test]
    fn search_replace_exactly_once() {
        assert_eq!(apply_search_replace("a b c", "b", "B").unwrap(), "a B c");
        assert!(apply_search_replace("a b c", "z", "B").is_err());
        assert!(apply_search_replace("b b", "b", "B").unwrap_err().contains("2 places"));
    }

    #[test]
    fn line_diff_marks_changes() {
        let d = line_diff("a\nb\nc\n", "a\nB\nc\nd\n");
        let tags: Vec<DiffTag> = d.iter().map(|l| l.tag).collect();
        assert_eq!(tags, vec![DiffTag::Same, DiffTag::Del, DiffTag::Add, DiffTag::Same, DiffTag::Add]);
        assert_eq!(diff_stats(&d), (2, 1));
        let long_before: String = (0..40).map(|i| format!("l{i}\n")).collect();
        let long_after = long_before.replace("l20\n", "L20\n");
        let hunks = diff_hunks(&line_diff(&long_before, &long_after), 2);
        assert!(hunks.len() < 12, "unchanged runs are elided");
        assert!(hunks.iter().any(|h| h.is_none()));
    }
}
