//! Lexer and a small C-style preprocessor (`#define` with object- and function-like macros,
//! `#undef`, `#ifdef`/`#ifndef`/`#if 0|1`/`#else`/`#endif`; other directives are ignored).

use crate::Error;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(String),
    Float(String),
    Punct(&'static str),
}

impl Tok {
    pub fn is(&self, p: &str) -> bool {
        matches!(self, Tok::Punct(q) if *q == p)
    }
}

const PUNCTS: &[&str] = &[
    "<<=", ">>=", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "==", "!=", "<=",
    ">=", "&&", "||", "<<", ">>", "::", "+", "-", "*", "/", "%", "=", "<", ">", "!", "~", "&", "|",
    "^", "?", ":", ";", ",", ".", "(", ")", "[", "]", "{", "}", "#",
];

/// Remove `//` and `/* */` comments, keeping newlines so directives stay line-based.
pub fn strip_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let mut start = 0;
    while i < b.len() {
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            out.push_str(&src[start..i]);
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            start = i;
        } else if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            out.push_str(&src[start..i]);
            i += 2;
            while i < b.len() && !(b[i] == b'*' && i + 1 < b.len() && b[i + 1] == b'/') {
                if b[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(b.len());
            out.push(' ');
            start = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&src[start.min(src.len())..]);
    out
}

pub fn lex(src: &str) -> Result<Vec<Tok>, Error> {
    let b = src.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            toks.push(Tok::Ident(src[s..i].to_owned()));
            continue;
        }
        if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let s = i;
            if c == b'0' && matches!(b.get(i + 1), Some(b'x' | b'X')) {
                i += 2;
                while i < b.len() && b[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let v = i64::from_str_radix(&src[s + 2..i], 16).unwrap_or(0);
                while i < b.len() && matches!(b[i], b'u' | b'U' | b'l' | b'L') {
                    i += 1;
                }
                toks.push(Tok::Int(v.to_string()));
                continue;
            }
            let mut is_float = false;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i < b.len() && b[i] == b'.' {
                is_float = true;
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < b.len() && matches!(b[i], b'e' | b'E') {
                let mut j = i + 1;
                if j < b.len() && matches!(b[j], b'+' | b'-') {
                    j += 1;
                }
                if j < b.len() && b[j].is_ascii_digit() {
                    is_float = true;
                    i = j;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let text = &src[s..i];
            // suffixes
            if i < b.len() && matches!(b[i], b'f' | b'F' | b'h' | b'H') {
                is_float = true;
                i += 1;
            } else {
                while i < b.len() && matches!(b[i], b'u' | b'U' | b'l' | b'L') {
                    i += 1;
                }
            }
            toks.push(if is_float {
                Tok::Float(normalize_float(text))
            } else {
                Tok::Int(text.trim_start_matches('0').to_owned()).normalize_int()
            });
            continue;
        }
        if let Some(p) = PUNCTS.iter().find(|p| src[i..].starts_with(**p)) {
            toks.push(Tok::Punct(p));
            i += p.len();
            continue;
        }
        return Err(Error::Lex(format!("unexpected character {:?}", c as char)));
    }
    Ok(toks)
}

impl Tok {
    fn normalize_int(self) -> Tok {
        match self {
            Tok::Int(s) if s.is_empty() => Tok::Int("0".into()),
            t => t,
        }
    }
}

/// Make a float literal acceptable to WGSL (`1.` -> `1.0`, `.5` -> `0.5`).
fn normalize_float(t: &str) -> String {
    let mut s = t.to_owned();
    if s.starts_with('.') {
        s.insert(0, '0');
    }
    if let Some(p) = s.find('.') {
        let after = &s[p + 1..];
        if after.is_empty() || after.starts_with(['e', 'E']) {
            s.insert(p + 1, '0');
        }
    } else if !s.contains(['e', 'E']) {
        s.push_str(".0");
    }
    s
}

#[derive(Clone)]
struct Macro {
    params: Option<Vec<String>>,
    body: Vec<Tok>,
}

/// Run the preprocessor and return the expanded token stream.
pub fn preprocess(src: &str) -> Result<Vec<Tok>, Error> {
    let src = strip_comments(src)
        .replace("\\\r\n", " ")
        .replace("\\\n", " ");
    let mut macros: std::collections::HashMap<String, Macro> = Default::default();
    let mut out = Vec::new();
    // Stack of "is this branch active" flags for #if blocks.
    let mut cond: Vec<bool> = Vec::new();
    for line in src.lines() {
        let t = line.trim_start();
        let active = cond.iter().all(|&c| c);
        if let Some(d) = t.strip_prefix('#') {
            let d = d.trim_start();
            let (kw, rest) = d.split_at(
                d.find(|c: char| !c.is_ascii_alphanumeric())
                    .unwrap_or(d.len()),
            );
            match kw {
                "ifdef" | "ifndef" => {
                    let name = rest.trim();
                    let def = macros.contains_key(name);
                    cond.push(if kw == "ifdef" { def } else { !def });
                }
                "if" => {
                    let v = rest.trim();
                    cond.push(v != "0" && !v.is_empty());
                }
                "else" => {
                    if let Some(c) = cond.last_mut() {
                        *c = !*c;
                    }
                }
                "endif" => {
                    cond.pop();
                }
                "define" if active => {
                    let rest = rest.trim_start();
                    let name_len = rest
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                        .unwrap_or(rest.len());
                    let name = rest[..name_len].to_owned();
                    let after = &rest[name_len..];
                    let (params, body) = if let Some(a) = after.strip_prefix('(') {
                        let close = a
                            .find(')')
                            .ok_or_else(|| Error::Pre("bad #define".into()))?;
                        let ps = a[..close]
                            .split(',')
                            .map(|p| p.trim().to_owned())
                            .filter(|p| !p.is_empty())
                            .collect();
                        (Some(ps), &a[close + 1..])
                    } else {
                        (None, after)
                    };
                    macros.insert(
                        name,
                        Macro {
                            params,
                            body: lex(body)?,
                        },
                    );
                }
                "undef" if active => {
                    macros.remove(rest.trim());
                }
                _ => {} // #include, #pragma, ... are ignored
            }
            continue;
        }
        if active {
            out.extend(lex(line)?);
        }
    }
    let mut result = Vec::with_capacity(out.len());
    expand(&out, &macros, &mut Vec::new(), &mut result, 0)?;
    Ok(result)
}

fn expand(
    toks: &[Tok],
    macros: &std::collections::HashMap<String, Macro>,
    active: &mut Vec<String>,
    out: &mut Vec<Tok>,
    depth: usize,
) -> Result<(), Error> {
    if depth > 64 {
        return Err(Error::Pre("macro recursion too deep".into()));
    }
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        let Tok::Ident(name) = t else {
            out.push(t.clone());
            i += 1;
            continue;
        };
        let Some(m) = macros.get(name).filter(|_| !active.contains(name)) else {
            out.push(t.clone());
            i += 1;
            continue;
        };
        match &m.params {
            None => {
                active.push(name.clone());
                expand(&m.body, macros, active, out, depth + 1)?;
                active.pop();
                i += 1;
            }
            Some(params) => {
                if !toks.get(i + 1).is_some_and(|t| t.is("(")) {
                    out.push(t.clone());
                    i += 1;
                    continue;
                }
                // collect arguments
                let mut args: Vec<Vec<Tok>> = vec![Vec::new()];
                let mut depth_p = 0;
                let mut j = i + 2;
                loop {
                    let Some(a) = toks.get(j) else {
                        return Err(Error::Pre(format!("unterminated call to macro {name}")));
                    };
                    if a.is("(") {
                        depth_p += 1;
                    } else if a.is(")") {
                        if depth_p == 0 {
                            break;
                        }
                        depth_p -= 1;
                    } else if a.is(",") && depth_p == 0 {
                        args.push(Vec::new());
                        j += 1;
                        continue;
                    }
                    args.last_mut().unwrap().push(a.clone());
                    j += 1;
                }
                if params.is_empty() && args.len() == 1 && args[0].is_empty() {
                    args.clear();
                }
                // Pre-expand arguments, then substitute.
                let mut exp_args = Vec::with_capacity(args.len());
                for a in &args {
                    let mut e = Vec::new();
                    expand(a, macros, active, &mut e, depth + 1)?;
                    exp_args.push(e);
                }
                let mut body = Vec::new();
                for bt in &m.body {
                    if let Tok::Ident(n) = bt
                        && let Some(k) = params.iter().position(|p| p == n)
                    {
                        body.extend(exp_args.get(k).cloned().unwrap_or_default());
                        continue;
                    }
                    body.push(bt.clone());
                }
                active.push(name.clone());
                expand(&body, macros, active, out, depth + 1)?;
                active.pop();
                i = j + 1;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(toks: &[Tok]) -> String {
        toks.iter()
            .map(|t| match t {
                Tok::Ident(s) | Tok::Int(s) | Tok::Float(s) => s.clone(),
                Tok::Punct(p) => p.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn macros() {
        let t = preprocess("#define time _c2.x\n#define GetBlur1(uv) (tex2D(sampler_blur1,uv).xyz*_c5.x)\nret = GetBlur1(uv + time); // c\n").unwrap();
        assert_eq!(
            s(&t),
            "ret = ( tex2D ( sampler_blur1 , uv + _c2 . x ) . xyz * _c5 . x ) ;"
        );
    }

    #[test]
    fn literals() {
        let t = lex("1. .5 2.0f 3 1e-3 0x10").unwrap();
        assert_eq!(s(&t), "1.0 0.5 2.0 3 1e-3 16");
    }

    #[test]
    fn conditionals() {
        let t = preprocess("#if 0\na\n#else\nb\n#endif\n#ifdef X\nc\n#endif").unwrap();
        assert_eq!(s(&t), "b");
    }
}
