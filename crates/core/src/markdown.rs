//! Small, safe Markdown → AST for assistant text. The renderer builds DOM
//! nodes from this AST with text nodes only; raw HTML in model output is
//! never interpreted (DESIGN.md §6). Links survive only as `https:`/`http:`.

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Item {
    pub spans: Vec<Span>,
    /// `- [ ]` / `- [x]`.
    pub task: Option<bool>,
    /// Lists nested under this item.
    pub children: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Para(Vec<Span>),
    Heading(u8, Vec<Span>),
    List { ordered: bool, start: u32, items: Vec<Item> },
    Quote(Vec<Span>),
    Code { lang: String, body: String, closed: bool },
    Table { head: Vec<Vec<Span>>, rows: Vec<Vec<Vec<Span>>> },
    Rule,
}

pub fn safe_href(url: &str) -> Option<String> {
    let u = url.trim();
    let lower = u.to_ascii_lowercase();
    if (lower.starts_with("https://") || lower.starts_with("http://"))
        && !u.chars().any(|c| c.is_whitespace() || c == '"' || c == '<' || c == '>')
    {
        Some(u.to_string())
    } else {
        None
    }
}

/// Tracks code fences line by line: a fence closes only on a bare run of at
/// least as many backticks as opened it, so fenced Markdown that itself holds
/// fences stays in one piece.
#[derive(Debug, Clone, Copy, Default)]
pub struct Fence(usize);

impl Fence {
    /// Feed one line; true when it opens or closes a fence.
    pub fn step(&mut self, line: &str) -> bool {
        let t = line.trim();
        let ticks = t.bytes().take_while(|b| *b == b'`').count();
        if self.0 == 0 {
            // An info string never holds a backtick: that is inline code.
            if ticks >= 3 && !t[ticks..].contains('`') {
                self.0 = ticks;
                return true;
            }
        } else if ticks >= self.0 && ticks == t.len() {
            self.0 = 0;
            return true;
        }
        false
    }

    pub fn is_open(&self) -> bool {
        self.0 > 0
    }
}

/// Where a bare `http(s)://` address at the start of `chars` ends.
fn bare_url(chars: &[char]) -> Option<usize> {
    let head: String = chars.iter().take(8).collect();
    if !head.starts_with("https://") && !head.starts_with("http://") {
        return None;
    }
    let mut end = chars.iter().take_while(|c| !c.is_whitespace() && !matches!(c, '<' | '>' | '"' | '`' | '|')).count();
    // Trailing punctuation belongs to the sentence; so does a `)` that the
    // address did not open itself.
    while end > 8 {
        let c = chars[end - 1];
        let open = chars[..end].iter().filter(|c| **c == '(').count();
        let close = chars[..end].iter().filter(|c| **c == ')').count();
        if matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '*' | '_' | '\'' | ']') || (c == ')' && close > open) {
            end -= 1;
        } else {
            break;
        }
    }
    (end > 8).then_some(end)
}

pub fn inline(src: &str) -> Vec<Span> {
    let chars: Vec<char> = src.chars().collect();
    let mut spans: Vec<Span> = Vec::new();
    let mut cur = String::new();
    let (mut bold, mut italic, mut strike) = (false, false, false);
    let flush = |cur: &mut String, spans: &mut Vec<Span>, bold: bool, italic: bool, strike: bool| {
        if !cur.is_empty() {
            spans.push(Span { text: std::mem::take(cur), bold, italic, strike, ..Default::default() });
        }
    };
    let word = |i: Option<usize>| i.and_then(|i| chars.get(i)).is_some_and(|c| c.is_alphanumeric());
    let wordish = |i: Option<usize>| word(i) || i.and_then(|i| chars.get(i)) == Some(&'_');
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && chars.get(i + 1).is_some_and(|n| matches!(n, '*' | '_' | '`' | '[' | ']' | '\\' | '~' | '#' | '|' | '>')) {
            cur.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '`' {
            // A run of n backticks closes on the next run of exactly n.
            let n = chars[i..].iter().take_while(|&&x| x == '`').count();
            let mut j = i + n;
            let mut close = None;
            while j < chars.len() {
                let run = chars[j..].iter().take_while(|&&x| x == '`').count();
                if run == n {
                    close = Some(j);
                    break;
                }
                j += run.max(1);
            }
            if let Some(end) = close {
                flush(&mut cur, &mut spans, bold, italic, strike);
                let mut code: String = chars[i + n..end].iter().collect();
                if n > 1 {
                    code = code.trim().to_string();
                }
                spans.push(Span { text: code, code: true, ..Default::default() });
                i = end + n;
                continue;
            }
            cur.extend(std::iter::repeat_n('`', n));
            i += n;
            continue;
        }
        if c == '~' && chars.get(i + 1) == Some(&'~') {
            flush(&mut cur, &mut spans, bold, italic, strike);
            strike = !strike;
            i += 2;
            continue;
        }
        if c == '_' && !italic && !wordish(i.checked_sub(1)) && word(Some(i + 1)) {
            // `_word_`, never snake_case: both ends must touch a non-word.
            let end = (i + 1..chars.len()).find(|&j| chars[j] == '_' && !wordish(Some(j + 1)) && !chars[j - 1].is_whitespace());
            if let Some(end) = end.filter(|&e| !chars[i..e].contains(&'\n')) {
                flush(&mut cur, &mut spans, bold, italic, strike);
                let inner: String = chars[i + 1..end].iter().collect();
                for s in inline(&inner) {
                    spans.push(Span { italic: !s.code, bold: s.bold || (bold && !s.code), strike: s.strike || strike, ..s });
                }
                i = end + 1;
                continue;
            }
        }
        if c == 'h' && !word(i.checked_sub(1)) {
            if let Some(n) = bare_url(&chars[i..]) {
                let url: String = chars[i..i + n].iter().collect();
                if let Some(href) = safe_href(&url) {
                    flush(&mut cur, &mut spans, bold, italic, strike);
                    spans.push(Span { text: url, bold, italic, strike, link: Some(href), ..Default::default() });
                    i += n;
                    continue;
                }
            }
        }
        if c == '*' && chars.get(i + 1) == Some(&'*') {
            flush(&mut cur, &mut spans, bold, italic, strike);
            bold = !bold;
            i += 2;
            continue;
        }
        if c == '*' && (italic || chars.get(i + 1).is_some_and(|n| !n.is_whitespace())) {
            flush(&mut cur, &mut spans, bold, italic, strike);
            italic = !italic;
            i += 1;
            continue;
        }
        if c == '[' {
            if let Some(close) = chars[i + 1..].iter().position(|&x| x == ']') {
                let after = i + 1 + close + 1;
                if chars.get(after) == Some(&'(') {
                    if let Some(paren) = chars[after + 1..].iter().position(|&x| x == ')') {
                        let label: String = chars[i + 1..i + 1 + close].iter().collect();
                        let url: String = chars[after + 1..after + 1 + paren].iter().collect();
                        flush(&mut cur, &mut spans, bold, italic, strike);
                        match safe_href(&url) {
                            Some(href) => spans.push(Span { text: label, bold, italic, link: Some(href), ..Default::default() }),
                            None => spans.push(Span { text: label, bold, italic, ..Default::default() }),
                        }
                        i = after + 1 + paren + 1;
                        continue;
                    }
                }
            }
        }
        cur.push(c);
        i += 1;
    }
    flush(&mut cur, &mut spans, bold, italic, strike);
    spans
}

fn list_marker(line: &str) -> Option<(bool, u32, &str)> {
    let t = line.trim_start();
    for m in ["- ", "* ", "+ ", "• "] {
        if let Some(rest) = t.strip_prefix(m) {
            return Some((false, 1, rest));
        }
    }
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() && digits.len() <= 4 {
        let rest = &t[digits.len()..];
        if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((true, digits.parse().unwrap_or(1), rest));
        }
    }
    None
}

fn indent_of(line: &str) -> usize {
    line.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// A list starting at `lines[*i]`. Deeper markers become lists of their own
/// under the item above; indented plain lines continue the item's text.
fn parse_list(lines: &[&str], i: &mut usize) -> Option<Block> {
    let (ordered, start, _) = list_marker(lines[*i])?;
    let base = indent_of(lines[*i]);
    let mut raw: Vec<(String, Vec<Block>)> = Vec::new();
    while *i < lines.len() {
        let line = lines[*i].trim_end_matches('\r');
        let depth = indent_of(line);
        match list_marker(line) {
            Some(_) if depth >= base + 2 && !raw.is_empty() => {
                let nested = parse_list(lines, i)?;
                raw.last_mut().expect("has an item").1.push(nested);
                continue;
            }
            Some((o, _, rest)) if o == ordered && depth + 2 > base => raw.push((rest.to_string(), Vec::new())),
            None if !line.trim().is_empty() && depth >= 2 && !raw.is_empty() && !line.trim_start().starts_with("```") => {
                let last = raw.last_mut().expect("has an item");
                last.0.push(' ');
                last.0.push_str(line.trim());
            }
            _ => break,
        }
        *i += 1;
    }
    let items = raw
        .into_iter()
        .map(|(text, children)| {
            let task = ["[ ] ", "[x] ", "[X] "].iter().position(|m| text.starts_with(m)).map(|n| n > 0);
            let text = if task.is_some() { &text[4..] } else { &text[..] };
            Item { spans: inline(text), task, children }
        })
        .collect();
    Some(Block::List { ordered, start, items })
}

fn table_cells(line: &str) -> Vec<String> {
    let t = line.trim().trim_start_matches('|').trim_end_matches('|');
    let mut cells = vec![String::new()];
    let mut esc = false;
    for c in t.chars() {
        match c {
            '|' if !esc => cells.push(String::new()),
            '|' => {
                let last = cells.last_mut().expect("one cell");
                last.pop();
                last.push('|');
            }
            _ => cells.last_mut().expect("one cell").push(c),
        }
        esc = c == '\\' && !esc;
    }
    cells.iter().map(|c| c.trim().to_string()).collect()
}

fn is_table_sep(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|') && t.contains('-') && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

pub fn parse(src: &str) -> Vec<Block> {
    let lines: Vec<&str> = src.split('\n').collect();
    let mut blocks = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let flush_para = |para: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if !para.is_empty() {
            let text = para.join("\n");
            para.clear();
            if !text.trim().is_empty() {
                blocks.push(Block::Para(inline(text.trim())));
            }
        }
    };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim_end_matches('\r');
        let trimmed = line.trim_start();
        let mut fence = Fence::default();
        if fence.step(line) {
            flush_para(&mut para, &mut blocks);
            let lang = trimmed.trim_start_matches('`').trim();
            let lang = if lang.is_empty() || lang.len() > 24 { "text".to_string() } else { lang.to_string() };
            let mut body = Vec::new();
            let mut closed = false;
            i += 1;
            while i < lines.len() {
                let l = lines[i].trim_end_matches('\r');
                if fence.step(l) {
                    closed = true;
                    break;
                }
                body.push(l);
                i += 1;
            }
            blocks.push(Block::Code { lang, body: body.join("\n"), closed });
            i += 1;
            continue;
        }
        if trimmed.is_empty() {
            flush_para(&mut para, &mut blocks);
            i += 1;
            continue;
        }
        let hashes = trimmed.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            flush_para(&mut para, &mut blocks);
            blocks.push(Block::Heading(hashes as u8, inline(trimmed[hashes..].trim())));
            i += 1;
            continue;
        }
        if matches!(trimmed.trim_end(), "---" | "***" | "___") {
            flush_para(&mut para, &mut blocks);
            blocks.push(Block::Rule);
            i += 1;
            continue;
        }
        if trimmed.starts_with('|') && lines.get(i + 1).is_some_and(|n| is_table_sep(n)) {
            flush_para(&mut para, &mut blocks);
            let head = table_cells(trimmed).iter().map(|c| inline(c)).collect();
            let mut rows = Vec::new();
            i += 2;
            while i < lines.len() && lines[i].trim_start().starts_with('|') {
                rows.push(table_cells(lines[i]).iter().map(|c| inline(c)).collect());
                i += 1;
            }
            blocks.push(Block::Table { head, rows });
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('>') {
            flush_para(&mut para, &mut blocks);
            let mut quote = vec![rest.trim_start().to_string()];
            i += 1;
            while i < lines.len() {
                match lines[i].trim_start().strip_prefix('>') {
                    Some(r) => quote.push(r.trim_start().to_string()),
                    None => break,
                }
                i += 1;
            }
            blocks.push(Block::Quote(inline(&quote.join("\n"))));
            continue;
        }
        if list_marker(line).is_some() {
            flush_para(&mut para, &mut blocks);
            if let Some(list) = parse_list(&lines, &mut i) {
                blocks.push(list);
            }
            continue;
        }
        para.push(line);
        i += 1;
    }
    flush_para(&mut para, &mut blocks);
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn blocks_parse() {
        let md = "# Title\n\nHello **bold** and `code`.\n\n- one\n- two\n\n1. a\n2. b\n\n> quote\n\n```rust\nfn x() {}\n```\n---\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        let b = parse(md);
        assert!(matches!(&b[0], Block::Heading(1, s) if text(s) == "Title"));
        let Block::Para(p) = &b[1] else { panic!("{b:?}") };
        assert!(p.iter().any(|s| s.bold && s.text == "bold"));
        assert!(p.iter().any(|s| s.code && s.text == "code"));
        assert!(matches!(&b[2], Block::List { ordered: false, items, .. } if items.len() == 2));
        assert!(matches!(&b[3], Block::List { ordered: true, items, .. } if items.len() == 2));
        assert!(matches!(&b[4], Block::Quote(_)));
        assert!(matches!(&b[5], Block::Code { lang, closed: true, .. } if lang == "rust"));
        assert!(matches!(&b[6], Block::Rule));
        assert!(matches!(&b[7], Block::Table { rows, .. } if rows.len() == 1));
    }

    #[test]
    fn unterminated_fence_mid_stream_is_code() {
        let b = parse("Here:\n```html\n<div>");
        assert!(matches!(&b[1], Block::Code { closed: false, body, .. } if body == "<div>"));
    }

    #[test]
    fn raw_html_is_just_text_and_links_are_filtered() {
        let b = parse("<img src=x onerror=alert(1)> [ok](https://example.com) [bad](javascript:alert(1))");
        let Block::Para(spans) = &b[0] else { panic!() };
        assert!(spans[0].text.contains("<img src=x onerror=alert(1)>"));
        assert_eq!(spans.iter().filter(|s| s.link.is_some()).count(), 1);
        assert_eq!(spans.iter().find(|s| s.text == "bad").unwrap().link, None);
        assert_eq!(safe_href("https://a.b/c"), Some("https://a.b/c".into()));
        assert_eq!(safe_href("data:text/html,x"), None);
        assert_eq!(safe_href("https://a.b/\"onmouseover"), None);
    }

    #[test]
    fn nested_and_task_lists() {
        let b = parse("- a\n  more\n  - b\n    1. c\n- [x] done\n- [ ] todo\n\nafter");
        let Block::List { items, .. } = &b[0] else { panic!("{b:?}") };
        assert_eq!(items.len(), 3);
        assert_eq!(text(&items[0].spans), "a more");
        let Block::List { items: inner, .. } = &items[0].children[0] else { panic!() };
        assert!(matches!(&inner[0].children[0], Block::List { ordered: true, .. }));
        assert_eq!((items[1].task, items[2].task), (Some(true), Some(false)));
        assert_eq!(text(&items[1].spans), "done");
        assert!(matches!(&b[1], Block::Para(_)));
    }

    #[test]
    fn inline_extras() {
        let s = inline("_it_ ~~gone~~ see https://a.b/c_d(e), ``a`b`` and \\*not\\* (http://x.yz).");
        assert!(s.iter().any(|s| s.italic && s.text == "it"));
        assert!(s.iter().any(|s| s.strike && s.text == "gone"));
        assert!(s.iter().any(|s| s.link.as_deref() == Some("https://a.b/c_d(e)")));
        assert!(s.iter().any(|s| s.link.as_deref() == Some("http://x.yz")));
        assert!(s.iter().any(|s| s.code && s.text == "a`b"));
        assert!(text(&s).contains("*not*"));
        assert_eq!(text(&inline("a_b_c and __init__ stay")), "a_b_c and __init__ stay");
    }

    #[test]
    fn fenced_markdown_keeps_its_inner_fences() {
        let b = parse("````md\n```js\nx\n```\n````\nend");
        assert!(matches!(&b[0], Block::Code { body, closed: true, .. } if body == "```js\nx\n```"), "{b:?}");
        assert_eq!(b.len(), 2);
        assert!(matches!(&parse("| a \\| b | c |\n|---|---|")[0], Block::Table { head, .. } if head.len() == 2));
    }

    #[test]
    fn snake_case_and_lone_stars_survive() {
        let spans = inline("use my_var_name and 2 * 3");
        assert_eq!(text(&spans), "use my_var_name and 2 * 3");
    }
}
