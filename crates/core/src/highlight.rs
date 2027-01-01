//! A small syntax highlighter: one pass, no regexes, no grammars. It knows
//! comments, strings, numbers, keywords, names before `(` and tags, which is
//! what makes code readable on a phone. Joining the pieces always gives the
//! source back exactly.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tok {
    Plain,
    Comment,
    Str,
    Num,
    Key,
    Func,
    Tag,
    Attr,
}

impl Tok {
    pub fn class(self) -> &'static str {
        match self {
            Tok::Plain => "",
            Tok::Comment => "hc",
            Tok::Str => "hs",
            Tok::Num => "hn",
            Tok::Key => "hk",
            Tok::Func => "hf",
            Tok::Tag => "ht",
            Tok::Attr => "ha",
        }
    }
}

#[derive(Clone, Copy)]
struct Lang {
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    quotes: &'static [u8],
    keys: &'static [&'static str],
    /// Keywords in any letter case (SQL).
    any_case: bool,
}

const C_LIKE: Lang = Lang { line: &["//"], block: Some(("/*", "*/")), quotes: b"\"'`", keys: JS, any_case: false };
const JS: &[&str] = &[
    "async", "await", "break", "case", "catch", "class", "const", "continue", "default", "delete", "do", "else", "enum", "export", "extends",
    "false", "finally", "for", "from", "function", "if", "implements", "import", "in", "instanceof", "interface", "let", "new", "null", "of",
    "private", "public", "readonly", "return", "static", "super", "switch", "this", "throw", "true", "try", "type", "typeof", "undefined", "var",
    "void", "while", "yield",
];
const RUST: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in",
    "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while",
];
const PY: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "False", "finally", "for",
    "from", "global", "if", "import", "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return", "self", "True", "try",
    "while", "with", "yield",
];
const C: &[&str] = &[
    "auto", "bool", "break", "case", "char", "class", "const", "continue", "default", "delete", "do", "double", "else", "enum", "false", "final",
    "float", "for", "func", "go", "if", "import", "int", "interface", "long", "map", "namespace", "new", "nil", "null", "package", "private",
    "protected", "public", "range", "return", "short", "signed", "sizeof", "static", "string", "struct", "switch", "template", "this", "throw",
    "true", "try", "type", "typedef", "union", "unsigned", "using", "var", "virtual", "void", "while",
];
const SH: &[&str] = &[
    "case", "cd", "do", "done", "echo", "elif", "else", "esac", "exit", "export", "fi", "for", "function", "if", "in", "local", "return", "set",
    "then", "while",
];
const SQL: &[&str] = &[
    "ALTER", "AND", "AS", "BY", "CREATE", "DELETE", "DESC", "DISTINCT", "DROP", "FROM", "GROUP", "HAVING", "IN", "INDEX", "INNER", "INSERT",
    "INTO", "IS", "JOIN", "KEY", "LEFT", "LIKE", "LIMIT", "NOT", "NULL", "ON", "OR", "ORDER", "PRIMARY", "SELECT", "SET", "TABLE", "UNION",
    "UPDATE", "VALUES", "WHERE",
];

fn lang(name: &str) -> Option<Lang> {
    Some(match name.to_ascii_lowercase().as_str() {
        "js" | "jsx" | "ts" | "tsx" | "javascript" | "typescript" | "mjs" | "json" | "jsonc" => C_LIKE,
        "rs" | "rust" => Lang { quotes: b"\"", keys: RUST, ..C_LIKE },
        "py" | "python" => Lang { line: &["#"], block: None, quotes: b"\"'", keys: PY, any_case: false },
        "c" | "h" | "cpp" | "cc" | "hpp" | "c++" | "cs" | "csharp" | "java" | "kt" | "kotlin" | "swift" | "go" | "php" | "dart" => {
            Lang { quotes: b"\"'", keys: C, ..C_LIKE }
        }
        "sh" | "bash" | "zsh" | "shell" | "console" => Lang { line: &["#"], block: None, quotes: b"\"'", keys: SH, any_case: false },
        "toml" | "yaml" | "yml" | "ini" | "conf" | "dockerfile" | "makefile" => {
            Lang { line: &["#"], block: None, quotes: b"\"'", keys: &["true", "false", "null"], any_case: false }
        }
        "sql" => Lang { line: &["--"], block: Some(("/*", "*/")), quotes: b"'\"", keys: SQL, any_case: true },
        "css" | "scss" => Lang { line: &[], block: Some(("/*", "*/")), quotes: b"\"'", keys: &[], any_case: false },
        _ => return None,
    })
}

fn is_markup(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "html" | "htm" | "xml" | "svg" | "vue" | "svelte")
}

/// Sources longer than this are shown plain: coloring them costs more than
/// it helps.
pub const MAX_BYTES: usize = 60_000;

fn push<'a>(out: &mut Vec<(Tok, &'a str)>, tok: Tok, text: &'a str) {
    if !text.is_empty() {
        out.push((tok, text));
    }
}

/// Split `src` into colored pieces.
pub fn highlight<'a>(name: &str, src: &'a str) -> Vec<(Tok, &'a str)> {
    let mut out = Vec::new();
    if src.len() > MAX_BYTES {
        push(&mut out, Tok::Plain, src);
    } else if is_markup(name) {
        markup(src, &mut out);
    } else if let Some(l) = lang(name) {
        code(l, src, &mut out);
    } else {
        push(&mut out, Tok::Plain, src);
    }
    out
}

fn char_end(src: &str, mut i: usize) -> usize {
    i += 1;
    while i < src.len() && !src.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// End of a quoted string starting at `i` (past the closing quote, or the
/// end of the line for quotes that cannot span lines).
fn string_end(src: &str, i: usize) -> usize {
    let b = src.as_bytes();
    let q = b[i];
    if src[i..].starts_with("\"\"\"") || src[i..].starts_with("'''") {
        return src[i + 3..].find(&src[i..i + 3]).map(|e| i + 3 + e + 3).unwrap_or(src.len());
    }
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            c if c == q => return j + 1,
            b'\n' if q != b'`' => return j,
            _ => j += 1,
        }
    }
    let mut j = j.min(src.len());
    while !src.is_char_boundary(j) {
        j += 1;
    }
    j
}

fn code<'a>(l: Lang, src: &'a str, out: &mut Vec<(Tok, &'a str)>) {
    let b = src.as_bytes();
    let (mut i, mut plain) = (0, 0);
    while i < b.len() {
        let rest = &src[i..];
        let c = b[i];
        let (tok, end) = if l.line.iter().any(|p| rest.starts_with(p)) && !(c == b'#' && i > 0 && !b[i - 1].is_ascii_whitespace()) {
            (Tok::Comment, rest.find('\n').map(|e| i + e).unwrap_or(src.len()))
        } else if let Some((open, close)) = l.block.filter(|(open, _)| rest.starts_with(open)) {
            (Tok::Comment, rest[open.len()..].find(close).map(|e| i + open.len() + e + close.len()).unwrap_or(src.len()))
        } else if l.quotes.contains(&c) {
            (Tok::Str, string_end(src, i))
        } else if c.is_ascii_digit() {
            let n = b[i..].iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'%')).count();
            (Tok::Num, i + n)
        } else if c.is_ascii_alphabetic() || c == b'_' || c == b'$' {
            let n = b[i..].iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$')).count();
            let word = &src[i..i + n];
            let key = l.keys.iter().any(|k| if l.any_case { k.eq_ignore_ascii_case(word) } else { *k == word });
            let tok = if key {
                Tok::Key
            } else if matches!(b.get(i + n), Some(b'(') | Some(b'!')) && b.get(i + n + 1) != Some(&b'=') {
                Tok::Func
            } else {
                i += n;
                continue;
            };
            (tok, i + n)
        } else {
            i = char_end(src, i);
            continue;
        };
        push(out, Tok::Plain, &src[plain..i]);
        push(out, tok, &src[i..end]);
        i = end;
        plain = end;
    }
    push(out, Tok::Plain, &src[plain..]);
}

fn markup<'a>(src: &'a str, out: &mut Vec<(Tok, &'a str)>) {
    let mut i = 0;
    while i < src.len() {
        let rest = &src[i..];
        let Some(lt) = rest.find('<') else { break };
        push(out, Tok::Plain, &rest[..lt]);
        i += lt;
        let rest = &src[i..];
        if rest.starts_with("<!--") {
            let end = rest.find("-->").map(|e| e + 3).unwrap_or(rest.len());
            push(out, Tok::Comment, &rest[..end]);
            i += end;
            continue;
        }
        let name_len = rest[1..].bytes().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'!' | b'-' | b':')).count();
        if name_len == 0 {
            push(out, Tok::Plain, &rest[..1]);
            i += 1;
            continue;
        }
        let name = rest[1..1 + name_len].to_ascii_lowercase();
        push(out, Tok::Tag, &rest[..1 + name_len]);
        i = attributes(src, i + 1 + name_len, out);
        // Scripts and styles carry a language of their own.
        if name == "script" || name == "style" {
            let close = format!("</{name}");
            let end = find_ci(&src[i..], &close).map(|e| i + e).unwrap_or(src.len());
            let inner = lang(if name == "style" { "css" } else { "js" });
            code(inner.expect("known"), &src[i..end], out);
            i = end;
        }
    }
    push(out, Tok::Plain, &src[i.min(src.len())..]);
}

fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    hay.as_bytes().windows(needle.len()).position(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

/// Attributes up to and including the closing `>`.
fn attributes<'a>(src: &'a str, mut i: usize, out: &mut Vec<(Tok, &'a str)>) -> usize {
    let b = src.as_bytes();
    while i < b.len() {
        match b[i] {
            b'>' => {
                push(out, Tok::Tag, &src[i..i + 1]);
                return i + 1;
            }
            b'"' | b'\'' => {
                let end = src[i + 1..].find(b[i] as char).map(|e| i + 1 + e + 1).unwrap_or(src.len());
                push(out, Tok::Str, &src[i..end]);
                i = end;
            }
            c if c.is_ascii_alphabetic() || matches!(c, b'@' | b':') => {
                let n = b[i..].iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b':' | b'@' | b'.')).count();
                push(out, Tok::Attr, &src[i..i + n]);
                i += n;
            }
            _ => {
                let end = char_end(src, i);
                push(out, Tok::Plain, &src[i..end]);
                i = end;
            }
        }
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(name: &str, src: &str) -> String {
        highlight(name, src).iter().map(|(_, t)| *t).collect()
    }

    #[test]
    fn pieces_always_join_back() {
        let samples = [
            "fn main() { println!(\"hi \\\" there\"); } // done é",
            "const a = `multi\nline ${x}`; /* open",
            "<div class=\"a\" @click='b()'>é<br/><script>let x = 1 < 2;</script><!-- c",
            "s = '''triple\nquoted''' # note\nx = 'unterminated\ny = 2",
            "\"ends with a slash \\",
            "<", "<<a", "\u{1F600} 12px #id { color: red }", "",
        ];
        for s in samples {
            for l in ["rust", "js", "python", "html", "css", "sql", "sh", "toml", "nope"] {
                assert_eq!(joined(l, s), s, "{l}: {s}");
            }
        }
    }

    #[test]
    fn colors_the_obvious_things() {
        let t = highlight("rust", "fn add(a: u8) -> u8 { a + 12 } // sum");
        assert!(t.contains(&(Tok::Key, "fn")) && t.contains(&(Tok::Func, "add")) && t.contains(&(Tok::Num, "12")) && t.contains(&(Tok::Comment, "// sum")));
        let h = highlight("html", "<p class=\"x\">hi</p><script>const a = 'b'</script>");
        assert!(h.contains(&(Tok::Tag, "<p")) && h.contains(&(Tok::Attr, "class")) && h.contains(&(Tok::Str, "\"x\"")) && h.contains(&(Tok::Key, "const")));
        assert!(highlight("sql", "select * from t").contains(&(Tok::Key, "select")));
    }
}
