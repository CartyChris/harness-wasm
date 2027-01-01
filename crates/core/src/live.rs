//! Streaming text as a list of finished pieces plus one growing tail.
//!
//! A blank line outside a code fence always ends a Markdown block here
//! (`markdown::parse`), so text up to it will never render differently. Only
//! the last piece has to be parsed again as tokens arrive, which keeps a long
//! reply as cheap to stream as a short one.

use crate::markdown::Fence;

#[derive(Debug, Default, Clone)]
pub struct LiveDoc {
    parts: Vec<String>,
    /// How far into the last part line starts were already looked at.
    scanned: usize,
    fence: Fence,
    chars: usize,
}

impl LiveDoc {
    pub fn parts(&self) -> &[String] {
        &self.parts
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Characters so far.
    pub fn chars(&self) -> usize {
        self.chars
    }

    /// Add text. Returns the index of the first part that changed.
    pub fn push(&mut self, text: &str) -> usize {
        if text.is_empty() {
            return self.parts.len();
        }
        self.chars += text.chars().count();
        if self.parts.is_empty() {
            self.parts.push(String::new());
        }
        let changed = self.parts.len() - 1;
        self.parts[changed].push_str(text);
        // Only whole lines decide anything.
        loop {
            let last = self.parts.len() - 1;
            let part = &self.parts[last];
            let Some(nl) = part[self.scanned..].find('\n') else { break };
            let line = &part[self.scanned..self.scanned + nl];
            let next = self.scanned + nl + 1;
            self.fence.step(line);
            if !self.fence.is_open() && line.trim().is_empty() && !part[..self.scanned].trim().is_empty() {
                let tail = part[next..].to_string();
                self.parts[last].truncate(next);
                self.parts.push(tail);
                self.scanned = 0;
            } else {
                self.scanned = next;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{parse, Block};

    const DOC: &str = "# Title\n\nHello **bold**\nsame para.\n\n- one\n- two\n\n\n```js\nlet a;\n\nlet b;\n```\n\n1. a\n2. b\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n> q\n\n```\nopen\n\nfence";

    #[test]
    fn pieces_render_like_the_whole_at_every_split() {
        for size in [1, 2, 5, 13, 400] {
            let mut live = LiveDoc::default();
            let mut seen = String::new();
            for c in DOC.as_bytes().chunks(size) {
                let c = std::str::from_utf8(c).unwrap();
                live.push(c);
                seen.push_str(c);
                let joined: Vec<Block> = live.parts().iter().flat_map(|p| parse(p)).collect();
                assert_eq!(joined, parse(&seen), "chunks of {size} after {seen:?}");
            }
            assert_eq!(live.parts().concat(), DOC);
            assert!(live.parts().len() >= 6);
        }
    }

    #[test]
    fn only_the_tail_changes() {
        let mut live = LiveDoc::default();
        live.push("one\n\ntwo\n\nthr");
        assert_eq!(live.parts().len(), 3);
        assert_eq!(live.push("ee"), 2);
        assert_eq!(live.parts()[2], "three");
    }
}
