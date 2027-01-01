//! Makes a workspace page stand on its own, for the preview and the page
//! check. Both show it in a frame with an empty origin, where
//! `<script src="app.js">` has nothing to load from, so links to workspace
//! files become `data:` addresses. Everything else stays as written: order,
//! `defer`, `type="module"`, `media`.

use crate::workspace::Workspace;
use std::collections::BTreeMap;

/// Import specifiers that name a workspace file start with this; an import
/// map in the page says what each one holds.
const PREFIX: &str = "~/";

/// The page at `path` with the workspace files it uses put inside.
pub fn page(html: &str, path: &str, ws: &Workspace) -> String {
    if ws.files.len() < 2 {
        return html.to_string();
    }
    let low = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let (mut at, mut modules, mut first_script) = (0, false, None);
    while let Some(open) = html[at..].find('<').map(|i| at + i) {
        out.push_str(&html[at..open]);
        if low[open..].starts_with("<!--") {
            let end = html[open..].find("-->").map(|i| open + i + 3).unwrap_or(html.len());
            out.push_str(&html[open..end]);
            at = end;
            continue;
        }
        let end = tag_end(html, open);
        let tag = &html[open..end];
        let name: String = low[open + 1..end].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        at = end;
        match name.as_str() {
            "script" => {
                first_script.get_or_insert(out.len());
                let module = attr(tag, "type").is_some_and(|(_, v)| v.eq_ignore_ascii_case("module"));
                modules |= module;
                out.push_str(&swap(tag, "src", path, ws, "text/javascript"));
                let close = low[end..].find("</script").map(|i| end + i).unwrap_or(html.len());
                let body = &html[end..close];
                out.push_str(&if module { rewrite_imports(body, path, ws) } else { body.to_string() });
                at = close;
            }
            "link" if attr(tag, "rel").is_some_and(|(_, v)| !v.eq_ignore_ascii_case("canonical")) => out.push_str(&swap(tag, "href", path, ws, "text/css")),
            "img" | "source" | "video" | "audio" | "iframe" | "embed" => out.push_str(&swap(tag, "src", path, ws, "text/plain")),
            _ => out.push_str(tag),
        }
    }
    out.push_str(&html[at..]);
    if let (true, Some(i)) = (modules, first_script) {
        out.insert_str(i, &import_map(ws));
    }
    out
}

/// Where the tag that starts at `open` ends, quotes respected.
fn tag_end(html: &str, open: usize) -> usize {
    let mut quote = None;
    for (i, c) in html[open..].char_indices() {
        match (quote, c) {
            (None, '>') => return open + i + 1,
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if q == c => quote = None,
            _ => {}
        }
    }
    html.len()
}

/// The byte range of an attribute's value within a tag, and the value.
fn attr<'a>(tag: &'a str, name: &str) -> Option<(std::ops::Range<usize>, &'a str)> {
    let b = tag.as_bytes();
    let mut i = tag.find(|c: char| c.is_whitespace())?;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/' || b[i] == b'>') {
            i += 1;
        }
        let from = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        if from == i {
            i += 1; // a stray `=`
            continue;
        }
        let key = &tag[from..i];
        let mut j = i;
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        let mut value = i..i;
        if b.get(j) == Some(&b'=') {
            j += 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            let quote = b.get(j).copied().filter(|q| matches!(q, b'"' | b'\''));
            let start = j + usize::from(quote.is_some());
            let mut k = start;
            while k < b.len() && match quote { Some(q) => b[k] != q, None => !b[k].is_ascii_whitespace() && b[k] != b'>' } {
                k += 1;
            }
            value = start..k;
            i = k + usize::from(quote.is_some());
        }
        if key.eq_ignore_ascii_case(name) {
            let text = &tag[value.clone()];
            return Some((value, text));
        }
    }
    None
}

/// The tag with a workspace file in `name` turned into its content.
fn swap(tag: &str, name: &str, page: &str, ws: &Workspace, fallback: &str) -> String {
    let Some((range, value)) = attr(tag, name) else { return tag.to_string() };
    let Some(file) = resolve(page, value, ws) else { return tag.to_string() };
    let unquoted = !matches!(tag.as_bytes().get(range.start.wrapping_sub(1)), Some(b'"' | b'\''));
    let quote = if unquoted { "\"" } else { "" };
    // `data-file` lets the page check say which file an error came from.
    let head = &tag[..range.start];
    let cut = tag[1..].find(|c: char| c.is_whitespace()).map(|i| i + 1).unwrap_or(1);
    format!("{} data-file=\"{file}\"{}{quote}{}{quote}{}", &head[..cut], &head[cut..], data_url(&file, ws, fallback), &tag[range.end..])
}

/// A workspace file by the address one of its neighbours uses for it.
fn resolve(from: &str, href: &str, ws: &Workspace) -> Option<String> {
    let href = href.trim().split(['?', '#']).next()?;
    if href.is_empty() || href.starts_with("//") || href.contains(':') {
        return None;
    }
    let mut parts: Vec<&str> = match href.starts_with('/') {
        true => Vec::new(),
        false => from.rsplit_once('/').map(|(dir, _)| dir.split('/').collect()).unwrap_or_default(),
    };
    for p in href.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let path = parts.join("/");
    ws.files.contains_key(&path).then_some(path)
}

fn mime<'a>(path: &str, fallback: &'a str) -> &'a str {
    match path.rsplit('.').next().unwrap_or("") {
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "svg" => "image/svg+xml",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        _ => fallback,
    }
}

fn data_url(path: &str, ws: &Workspace, fallback: &str) -> String {
    let text = ws.get(path).map(|t| &**t).unwrap_or("");
    let kind = mime(path, fallback);
    let text = match kind {
        "text/javascript" => rewrite_imports(text, path, ws),
        "text/css" => rewrite_css(text, path, ws),
        _ => text.to_string(),
    };
    let mut out = format!("data:{kind};charset=utf-8,");
    for b in text.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => out.push(b as char),
            b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'(' | b')' | b';' | b',' | b'/' | b':' | b'@' | b'=' | b'+' | b'$' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `url(icon.svg)` in a stylesheet. Only pictures, so files can't go round
/// in circles.
fn rewrite_css(css: &str, path: &str, ws: &Workspace) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(i) = rest.find("url(") {
        let (head, tail) = rest.split_at(i + 4);
        out.push_str(head);
        let end = tail.find(')').unwrap_or(tail.len());
        let href = tail[..end].trim().trim_matches(['"', '\'']);
        match resolve(path, href, ws).filter(|p| p.ends_with(".svg")) {
            Some(file) => out.push_str(&format!("\"{}\"", data_url(&file, ws, "image/svg+xml"))),
            None => out.push_str(&tail[..end]),
        }
        rest = &tail[end..];
    }
    out + rest
}

/// `from "./a.js"`, `import "./a.js"` and `import("./a.js")` name workspace
/// files through the import map.
fn rewrite_imports(js: &str, path: &str, ws: &Workspace) -> String {
    let mut out = String::with_capacity(js.len());
    let mut at = 0;
    while let Some(i) = js[at..].find(['"', '\'']).map(|i| at + i) {
        out.push_str(&js[at..=i]);
        at = i + 1;
        let before = js[..i].trim_end();
        let word = before.strip_suffix('(').map(str::trim_end).filter(|b| b.ends_with("import")).unwrap_or(before);
        let imported = ["from", "import"].iter().any(|w| word.strip_suffix(w).is_some_and(|b| !b.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '$' || c == '.')));
        if !imported || !js[at..].starts_with(['.', '/']) {
            continue;
        }
        let end = js[at..].find(js[i..].chars().next().unwrap_or('"')).map(|e| at + e).unwrap_or(js.len());
        match resolve(path, &js[at..end], ws) {
            Some(file) => out.push_str(&format!("{PREFIX}{file}")),
            None => out.push_str(&js[at..end]),
        }
        at = end;
    }
    out.push_str(&js[at..]);
    out
}

fn import_map(ws: &Workspace) -> String {
    let imports: BTreeMap<String, String> =
        ws.files.keys().filter(|p| mime(p, "") == "text/javascript").map(|p| (format!("{PREFIX}{p}"), data_url(p, ws, "text/javascript"))).collect();
    // `data:` text is percent-encoded, so nothing in it can end the script.
    format!("<script type=\"importmap\">{}</script>", serde_json::json!({ "imports": imports }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(files: &[(&str, &str)]) -> Workspace {
        Workspace { files: files.iter().map(|(p, t)| (p.to_string(), (*t).into())).collect() }
    }

    #[test]
    fn scripts_styles_and_pictures_come_along() {
        let w = ws(&[("site/index.html", ""), ("site/app.js", "let a = \"<b>\";"), ("css/main.css", "a{background:url('../site/i.svg')}"), ("site/i.svg", "<svg/>")]);
        let html = "<!doctype html><!-- <script src=app.js> --><link rel=\"stylesheet\" href=\"../css/main.css\" media=\"screen\">\n<script defer src='./app.js?v=2'></script><img alt=\"a > b\" src=i.svg><script src=\"https://cdn.example/x.js\"></script>";
        let out = page(html, "site/index.html", &w);
        assert!(out.contains("<!-- <script src=app.js> -->"), "comments stay: {out}");
        assert!(out.contains("<script data-file=\"site/app.js\" defer src='data:text/javascript;charset=utf-8,let%20a%20=%20%22%3Cb%3E%22;'></script>"), "{out}");
        assert!(out.contains("href=\"data:text/css;charset=utf-8,a%7Bbackground:url(%22data:image/svg+xml;charset=utf-8,%253Csvg/%253E%22)%7D\" media=\"screen\">"), "{out}");
        assert!(out.contains("<img data-file=\"site/i.svg\" alt=\"a > b\" src=\"data:image/svg+xml;charset=utf-8,%3Csvg/%3E\">"), "{out}");
        assert!(out.contains("src=\"https://cdn.example/x.js\""));
        assert!(!out.contains("importmap"));
    }

    #[test]
    fn modules_find_each_other() {
        let w = ws(&[("index.html", ""), ("src/a.js", "import { b } from './b.js';\nexport default b"), ("src/b.js", "import x from 'lodash'; export const b = 'from ./c.js'"), ("z.txt", "")]);
        let html = "<head><script type=module>import a from \"./src/a.js\"; const s = \"./src/a.js\"; import('./src/b.js')</script></head>";
        let out = page(html, "index.html", &w);
        assert!(out.contains("import a from \"~/src/a.js\"; const s = \"./src/a.js\"; import('~/src/b.js')"), "{out}");
        let map = out.split("<script type=\"importmap\">").nth(1).unwrap().split("</script>").next().unwrap();
        let map: serde_json::Value = serde_json::from_str(map).unwrap();
        let a = map["imports"]["~/src/a.js"].as_str().unwrap();
        assert!(a.contains("~/src/b.js"), "{a}");
        assert!(map["imports"]["~/src/b.js"].as_str().unwrap().contains("lodash"));
        assert!(out.find("importmap").unwrap() < out.find("type=module").unwrap());
    }

    #[test]
    fn a_lone_page_and_broken_markup_stay_as_they_are() {
        let html = "<p>a < b <script src=\"app.js\">";
        assert_eq!(page(html, "i.html", &ws(&[("i.html", html)])), html);
        let two = ws(&[("i.html", html), ("b.txt", "")]);
        for h in [html, "<", "<script", "<script src=", "<img src='x", "<a =b ==>é</a>", "<script>x</scrip"] {
            assert_eq!(page(h, "i.html", &two), h);
        }
    }
}
