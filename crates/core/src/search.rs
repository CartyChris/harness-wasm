//! Search across chats: every word must appear in the same message (or in
//! the chat's title), in any order and letter case.

use crate::events::{visible, EventKind};
use crate::types::Session;

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub session_id: String,
    pub title: String,
    /// The event to jump to; `None` when only the title matched.
    pub seq: Option<u64>,
    /// "You", "Reply" or a file path.
    pub who: String,
    /// Text around the first match, as (before, match, after).
    pub snippet: (String, String, String),
}

/// Case-insensitive find that returns byte offsets into the original text.
/// ASCII case only is folded in place; other letters compare as written or
/// through their own lower case when that keeps the length.
fn find_ci(hay: &str, needle: &str) -> Option<(usize, usize)> {
    let n: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if n.is_empty() {
        return None;
    }
    let first = n[0];
    for (i, c) in hay.char_indices() {
        if c != first && !c.to_lowercase().eq([first]) {
            continue;
        }
        let mut want = n.iter();
        let mut end = i;
        let mut ok = true;
        for (j, h) in hay[i..].char_indices() {
            if want.len() == 0 {
                break;
            }
            for l in h.to_lowercase() {
                ok &= want.next() == Some(&l);
            }
            if !ok {
                break;
            }
            end = i + j + h.len_utf8();
        }
        if ok && want.len() == 0 {
            return Some((i, end));
        }
    }
    None
}

fn snippet(text: &str, at: (usize, usize)) -> (String, String, String) {
    let before: Vec<char> = text[..at.0].chars().rev().take(36).collect();
    let cut = text[..at.0].chars().count() > before.len();
    let mut lead: String = before.into_iter().rev().collect();
    if cut {
        lead.insert(0, '…');
    }
    let mut tail: String = text[at.1..].chars().take(90).collect();
    if text[at.1..].chars().count() > 90 {
        tail.push('…');
    }
    let flat = |s: String| s.replace(['\n', '\t'], " ");
    (flat(lead), flat(text[at.0..at.1].to_string()), flat(tail))
}

/// Where all `words` appear in `text`: the span of the first word.
fn matches(text: &str, words: &[&str]) -> Option<(usize, usize)> {
    let first = find_ci(text, words.first()?)?;
    words[1..].iter().all(|w| find_ci(text, w).is_some()).then_some(first)
}

/// Newest chats first; at most `per_chat` hits in each and `limit` in all.
pub fn search(sessions: &[Session], query: &str, per_chat: usize, limit: usize) -> Vec<Hit> {
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut order: Vec<&Session> = sessions.iter().collect();
    order.sort_by(|a, b| b.updated_at.total_cmp(&a.updated_at));
    let mut out = Vec::new();
    for s in order {
        let mut found = Vec::new();
        for e in visible(&s.events).into_iter().rev() {
            if found.len() >= per_chat {
                break;
            }
            let (who, text) = match &e.kind {
                EventKind::UserMessage { text, .. } | EventKind::Steer { text, .. } => ("You", text),
                EventKind::AssistantMessage { text, .. } => ("Reply", text),
                _ => continue,
            };
            if let Some(at) = matches(text, &words) {
                found.push(Hit { session_id: s.id.clone(), title: s.title.clone(), seq: Some(e.seq), who: who.into(), snippet: snippet(text, at) });
            }
        }
        if found.is_empty() {
            if let Some(at) = matches(&s.title, &words) {
                found.push(Hit { session_id: s.id.clone(), title: s.title.clone(), seq: None, who: "Title".into(), snippet: snippet(&s.title, at) });
            }
        }
        out.extend(found);
        if out.len() >= limit {
            out.truncate(limit);
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, at: f64, texts: &[&str]) -> Session {
        let mut s = Session::new(id.into(), format!("Chat {id}"), at);
        for (i, t) in texts.iter().enumerate() {
            s.append(EventKind::user(format!("u{i}"), t.to_string()), at);
        }
        s
    }

    #[test]
    fn finds_words_in_any_order_newest_chat_first() {
        let all = vec![chat("a", 1.0, &["Fix the Parser bug", "nothing"]), chat("b", 2.0, &["a parser for bug reports"])];
        let hits = search(&all, "BUG parser", 3, 10);
        assert_eq!(hits.iter().map(|h| h.session_id.as_str()).collect::<Vec<_>>(), vec!["b", "a"]);
        assert_eq!(hits[1].seq, Some(1));
        assert_eq!(hits[1].snippet.1, "bug");
        assert!(search(&all, "parser missing", 3, 10).is_empty());
        assert!(search(&all, "   ", 3, 10).is_empty());
        assert_eq!(search(&all, "chat a", 3, 10)[0].who, "Title");
    }

    #[test]
    fn unicode_offsets_stay_valid() {
        let all = vec![chat("a", 1.0, &["Straße ÉCLAIR İstanbul 🎉 café au lait and much more text after it"])];
        for q in ["éclair", "CAFÉ", "🎉", "straße", "istanbul", "lait"] {
            let _ = search(&all, q, 3, 10);
        }
        assert_eq!(search(&all, "éclair", 3, 10)[0].snippet.1, "ÉCLAIR");
        assert_eq!(search(&all, "CAFÉ", 3, 10)[0].snippet.1, "café");
    }

    #[test]
    fn messages_set_aside_are_not_found() {
        let mut s = chat("a", 1.0, &["old wording", "later"]);
        s.append(EventKind::Rewind { to_seq: 1 }, 1.0);
        s.append(EventKind::user("n".into(), "new wording".into()), 1.0);
        let hits = search(&[s], "wording", 5, 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].seq, Some(4));
    }
}
