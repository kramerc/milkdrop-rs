//! The NS-EEL2 text preprocessor.
//!
//! Before parsing, the original library rewrites most operators into function calls by scanning
//! the text left and right of each operator for a boundary, instead of using a grammar.
//! Operator precedence in real presets depends on these scanning rules, so this module follows
//! them closely, quirks included. It works on bytes, as the C code did.
//!
//! Rewrites performed:
//! - `//` and `/* */` comments are removed;
//! - `$pi`, `$e`, `$phi`, `$xHEX` and `$'c'` constants are expanded;
//! - whitespace becomes a single space;
//! - inside parentheses, `;` becomes `%` (the sequencing operator) or a space;
//! - `a op= b`, comparisons, `||`, `&&`, `=`, `%`, `^`, `x[y]`, `!x` and `c ? a : b` become
//!   calls to `_addop`/…/`_set`/`_mod`/`pow`/`_mem`/`_not`/`_if`.

#[inline]
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

#[inline]
fn is_alnum(c: u8) -> bool {
    c.is_ascii_alphanumeric()
}

#[inline]
fn at(s: &[u8], i: usize) -> u8 {
    s.get(i).copied().unwrap_or(0)
}

struct OpDef {
    op: [u8; 2],
    lscan: i8,
    rscan: u8,
    func: &'static str,
}

const OPS: &[OpDef] = &[
    OpDef {
        op: *b"+=",
        lscan: 0,
        rscan: 3,
        func: "_addop",
    },
    OpDef {
        op: *b"-=",
        lscan: 0,
        rscan: 3,
        func: "_subop",
    },
    OpDef {
        op: *b"%=",
        lscan: 0,
        rscan: 3,
        func: "_modop",
    },
    OpDef {
        op: *b"|=",
        lscan: 0,
        rscan: 3,
        func: "_orop",
    },
    OpDef {
        op: *b"&=",
        lscan: 0,
        rscan: 3,
        func: "_andop",
    },
    OpDef {
        op: *b"/=",
        lscan: 0,
        rscan: 3,
        func: "_divop",
    },
    OpDef {
        op: *b"*=",
        lscan: 0,
        rscan: 3,
        func: "_mulop",
    },
    OpDef {
        op: *b"^=",
        lscan: 0,
        rscan: 3,
        func: "_powop",
    },
    OpDef {
        op: *b"==",
        lscan: 1,
        rscan: 2,
        func: "_equal",
    },
    OpDef {
        op: *b"<=",
        lscan: 1,
        rscan: 2,
        func: "_beleq",
    },
    OpDef {
        op: *b">=",
        lscan: 1,
        rscan: 2,
        func: "_aboeq",
    },
    OpDef {
        op: [b'<', 0],
        lscan: 1,
        rscan: 2,
        func: "_below",
    },
    OpDef {
        op: [b'>', 0],
        lscan: 1,
        rscan: 2,
        func: "_above",
    },
    OpDef {
        op: *b"!=",
        lscan: 1,
        rscan: 2,
        func: "_noteq",
    },
    OpDef {
        op: *b"||",
        lscan: 1,
        rscan: 2,
        func: "_or",
    },
    OpDef {
        op: *b"&&",
        lscan: 1,
        rscan: 2,
        func: "_and",
    },
    OpDef {
        op: [b'=', 0],
        lscan: 0,
        rscan: 3,
        func: "_set",
    },
    OpDef {
        op: [b'%', 0],
        lscan: 0,
        rscan: 0,
        func: "_mod",
    },
    OpDef {
        op: [b'^', 0],
        lscan: 0,
        rscan: 0,
        func: "pow",
    },
    // Special forms (indices OPS.len()-3 .. OPS.len()-1).
    OpDef {
        op: [b'[', 0],
        lscan: 0,
        rscan: 5,
        func: "",
    },
    OpDef {
        op: [b'!', 0],
        lscan: -1,
        rscan: 0,
        func: "",
    },
    OpDef {
        op: [b'?', 0],
        lscan: 1,
        rscan: 4,
        func: "",
    },
];

const OP_BRACKET: usize = OPS.len() - 3;
const OP_NOT: usize = OPS.len() - 2;
const OP_TERNARY: usize = OPS.len() - 1;

/// Boundary character lists, indexed by lscan/rscan.
const SYMBOL_LISTS: [&[u8]; 6] = [b"", b":(,;?%", b",):?;", b",);", b",);", b""];

fn trim_start(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|&&c| is_space(c)).count();
    &s[n..]
}

/// `strtoul(s, &end, 16)` semantics as used by `$x`. Returns (value, bytes consumed).
fn strtoul_hex(s: &[u8]) -> (u32, usize) {
    let mut i = 0;
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    let mut neg = false;
    if i < s.len() && (s[i] == b'+' || s[i] == b'-') {
        neg = s[i] == b'-';
        i += 1;
    }
    if at(s, i) == b'0' && (at(s, i + 1) | 0x20) == b'x' && at(s, i + 2).is_ascii_hexdigit() {
        i += 2;
    }
    let start = i;
    let mut v: u64 = 0;
    let mut overflow = false;
    while i < s.len() && s[i].is_ascii_hexdigit() {
        v = v * 16 + (s[i] as char).to_digit(16).unwrap() as u64;
        if v > u32::MAX as u64 {
            overflow = true;
            v = u32::MAX as u64;
        }
        i += 1;
    }
    if i == start {
        return (0, 0); // no conversion: end pointer == input
    }
    let mut v = v as u32;
    if overflow {
        v = u32::MAX;
    } else if neg {
        v = v.wrapping_neg();
    }
    (v, i)
}

/// Run the preprocessor over `expr`.
pub fn preprocess(expr: &[u8]) -> Vec<u8> {
    let len = expr.len();
    let mut buf: Vec<u8> = Vec::with_capacity(len + 64);
    let mut i = 0usize;
    let mut semicnt: i32 = 0;

    while i < len {
        if expr[i] == b'/' {
            if at(expr, i + 1) == b'/' {
                i += 2;
                while i < len && expr[i] != b'\n' {
                    i += 1;
                }
                continue;
            } else if at(expr, i + 1) == b'*' {
                i += 2;
                while i < len && !(expr[i] == b'*' && at(expr, i + 1) == b'/') {
                    i += 1;
                }
                if i < len {
                    i += 2;
                }
                continue;
            }
        }

        if expr[i] == b'$' {
            let c1 = at(expr, i + 1).to_ascii_uppercase();
            if c1 == b'X' {
                let (v, used) = strtoul_hex(&expr[i + 2..]);
                buf.extend_from_slice(v.to_string().as_bytes());
                i += 2 + used;
                continue;
            }
            if at(expr, i + 1) == b'\'' && at(expr, i + 2) != 0 && at(expr, i + 3) == b'\'' {
                buf.extend_from_slice(expr[i + 2].to_string().as_bytes());
                i += 4;
                continue;
            }
            let c2 = at(expr, i + 2).to_ascii_uppercase();
            if c1 == b'P' && c2 == b'I' {
                buf.extend_from_slice(b"3.141592653589793");
                i += 3;
                continue;
            }
            if c1 == b'E' {
                buf.extend_from_slice(b"2.71828183");
                i += 2;
                continue;
            }
            if c1 == b'P' && c2 == b'H' && at(expr, i + 3).eq_ignore_ascii_case(&b'I') {
                buf.extend_from_slice(b"1.61803399");
                i += 4;
                continue;
            }
        }

        let mut c = expr[i];
        i += 1;
        if is_space(c) {
            c = b' ';
        }

        if c == b'(' {
            semicnt += 1;
        } else if c == b')' {
            semicnt = (semicnt - 1).max(0);
        } else if c == b';' && semicnt > 0 {
            c = semicolon_in_parens(&expr[i..]);
        } else if !is_space(c) && !is_alnum(c) {
            let next = at(expr, i);
            if let Some(n) = OPS
                .iter()
                .position(|d| c == d.op[0] && (d.op[1] == 0 || next == d.op[1]))
            {
                let def = &OPS[n];
                let l_str: Option<Vec<u8>> = if def.lscan >= 0 {
                    Some(scan_left(&mut buf, def.lscan as usize))
                } else {
                    None
                };
                if def.op[1] != 0 {
                    i += 1;
                }
                let r_end = scan_right(expr, i, def.rscan);
                let r_str = preprocess(&expr[i..r_end]);
                i = r_end;

                let l = l_str.as_deref().unwrap_or(b"");
                match n {
                    OP_BRACKET => {
                        let lp = trim_start(l);
                        let rp = trim_start(&r_str);
                        let is_gmem = lp.len() >= 4
                            && lp[..4].eq_ignore_ascii_case(b"gmem")
                            && (lp.len() == 4 || is_space(lp[4]));
                        if is_gmem {
                            buf.extend_from_slice(b"_gmem(");
                            buf.extend_from_slice(if r_str.is_empty() { b"0" } else { &r_str });
                        } else if !rp.is_empty() && rp != b"0" {
                            buf.extend_from_slice(b"_mem((");
                            buf.extend_from_slice(lp);
                            buf.extend_from_slice(b")+(");
                            buf.extend_from_slice(rp);
                            buf.push(b')');
                        } else {
                            buf.extend_from_slice(b"_mem(");
                            buf.extend_from_slice(lp);
                        }
                        if at(expr, i) == b']' {
                            i += 1;
                        }
                    }
                    OP_NOT => {
                        buf.extend_from_slice(b"_not(");
                        buf.extend_from_slice(&r_str);
                    }
                    OP_TERNARY => {
                        let (t, f) = split_ternary(&r_str);
                        let t = trim_start(t);
                        let f = trim_start(f);
                        buf.extend_from_slice(b"_if(");
                        buf.extend_from_slice(l);
                        buf.push(b',');
                        buf.extend_from_slice(if t.is_empty() { b"0" } else { t });
                        buf.push(b',');
                        buf.extend_from_slice(if f.is_empty() { b"0" } else { f });
                    }
                    _ => {
                        buf.extend_from_slice(def.func.as_bytes());
                        buf.push(b'(');
                        buf.extend_from_slice(l);
                        buf.push(b',');
                        buf.extend_from_slice(&r_str);
                    }
                }
                c = b')';
            }
        }
        buf.push(c);
    }
    buf
}

/// A `;` inside parentheses becomes `%` if the next significant char starts an expression,
/// otherwise a space (a stray `;`).
fn semicolon_in_parens(rest: &[u8]) -> u8 {
    let mut p = 0;
    let mut comment = 0u8;
    let mut nc = 0u8;
    while p < rest.len() {
        nc = rest[p];
        if comment == 0 && nc == b'/' {
            match at(rest, p + 1) {
                b'/' => comment = 1,
                b'*' => comment = 2,
                _ => {}
            }
        }
        if comment == 1 && nc == b'\n' {
            comment = 0;
        } else if comment == 2 && nc == b'*' && at(rest, p + 1) == b'/' {
            p += 1;
            comment = 0;
        } else if comment == 0 && !is_space(nc) {
            break;
        }
        p += 1;
    }
    if p >= rest.len() {
        nc = 0;
    }
    if nc != 0 && (is_alnum(nc) || matches!(nc, b'(' | b'_' | b'!' | b'$')) {
        b'%'
    } else {
        b' '
    }
}

/// Scan back over the already-emitted output for the left operand; removes it from `buf` and
/// returns it.
fn scan_left(buf: &mut Vec<u8>, lscan: usize) -> Vec<u8> {
    let scan = SYMBOL_LISTS[lscan];
    let mut depth = 0i32;
    let mut l = buf.len() as isize - 1;
    while l >= 0 {
        let ch = buf[l as usize];
        if ch == b')' {
            depth += 1;
        } else if ch == b'(' {
            depth -= 1;
            if depth < 0 {
                break;
            }
        } else if depth == 0 {
            if scan.is_empty() {
                if !is_space(ch) && !is_alnum(ch) && ch != b'_' && ch != b'.' {
                    break;
                }
            } else if scan.contains(&ch) {
                break;
            }
        }
        l -= 1;
    }
    let start = (l + 1) as usize;
    buf.split_off(start)
}

/// Scan forward in the source for the end of the right operand; returns its end index.
fn scan_right(expr: &[u8], start: usize, rscan: u8) -> usize {
    let scan = SYMBOL_LISTS[rscan as usize];
    let mut depth = 0i32;
    let mut qcnt = 0i32;
    let mut comment = 0u8;
    let mut had_ch = false;
    let mut brackets = 0i32;
    let mut r = start;
    while r < expr.len() {
        let ch = expr[r];
        let next = at(expr, r + 1);
        if comment == 0 && ch == b'/' {
            match next {
                b'/' => comment = 1,
                b'*' => comment = 2,
                _ => {}
            }
        }
        if comment == 1 && ch == b'\n' {
            comment = 0;
        } else if comment == 2 && ch == b'*' && next == b'/' {
            r += 1;
            comment = 0;
        } else if comment == 0 {
            if ch == b'(' {
                had_ch = true;
                depth += 1;
            } else if ch == b')' {
                depth -= 1;
                if depth < 0 {
                    break;
                }
            } else if depth == 0 {
                if ch == b';' || ch == b',' {
                    break;
                }
                if rscan == 0 {
                    if ch == b':' {
                        break;
                    }
                    if !is_space(ch) && !is_alnum(ch) && ch != b'_' && ch != b'.' && had_ch {
                        break;
                    }
                    if is_alnum(ch) || ch == b'_' {
                        had_ch = true;
                    }
                } else if rscan == 2
                    && ((ch == b'|' && next == b'|') || (ch == b'&' && next == b'&'))
                {
                    break;
                } else if rscan == 3 || rscan == 4 {
                    if ch == b':' {
                        qcnt -= 1;
                    } else if ch == b'?' {
                        qcnt += 1;
                    }
                    if qcnt < 3 - rscan as i32 {
                        break;
                    }
                } else if rscan == 5 {
                    if ch == b'[' {
                        brackets += 1;
                    } else if ch == b']' {
                        brackets -= 1;
                    }
                    if brackets < 0 {
                        break;
                    }
                }
                if scan.contains(&ch) {
                    break;
                }
            }
        }
        r += 1;
    }
    r.min(expr.len())
}

/// Split `a : b` (after `?`) at the matching `:`.
fn split_ternary(r: &[u8]) -> (&[u8], &[u8]) {
    let mut depth = 0i32;
    let mut qcnt = 1i32;
    let mut p = 0;
    while p < r.len() {
        let ch = r[p];
        match ch {
            b'?' => qcnt += 1,
            b':' => qcnt -= 1,
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            break;
        }
        if depth == 0 && qcnt == 0 && ch == b':' {
            break;
        }
        p += 1;
    }
    if p < r.len() {
        (&r[..p], &r[p + 1..])
    } else {
        (r, b"")
    }
}

#[cfg(test)]
mod tests {
    use super::preprocess;

    fn pp(s: &str) -> String {
        String::from_utf8(preprocess(s.as_bytes())).unwrap()
    }

    #[test]
    fn assignment() {
        assert_eq!(pp("x=1"), "_set(x,1)");
        assert_eq!(pp("a+b=3"), "a+_set(b,3)");
    }

    #[test]
    fn compound_and_compare() {
        assert_eq!(pp("x+=2"), "_addop(x,2)");
        assert_eq!(pp("a==b"), "_equal(a,b)");
        assert_eq!(pp("a<b"), "_below(a,b)");
    }

    #[test]
    fn semicolons_in_parens() {
        assert_eq!(pp("(a=1;b=2)"), "(_set(a,1)%_set(b,2))");
        assert_eq!(pp("(a;)"), "(a )");
    }

    #[test]
    fn ternary() {
        assert_eq!(
            pp("x = b > c ? 1 : 2"),
            "_set(x ,_if(_above( b , c ),1 ,2))"
        );
    }

    #[test]
    fn brackets() {
        assert_eq!(pp("x[3]"), "_mem((x)+(3))");
        assert_eq!(pp("x[0]"), "_mem(x)");
        assert_eq!(pp("gmem[5]"), "_gmem(5)");
    }

    #[test]
    fn constants_and_comments() {
        // The space before the comment and the newline after it both survive.
        assert_eq!(pp("$pi // c\n+1"), "3.141592653589793  +1");
        assert_eq!(pp("$x1F"), "31");
        assert_eq!(pp("$'A'"), "65");
        assert_eq!(pp("/* x */y"), "y");
    }

    #[test]
    fn not_and_pow() {
        assert_eq!(pp("!a"), "_not(a)");
        assert_eq!(pp("a^2"), "pow(a,2)");
        assert_eq!(pp("a%b"), "_mod(a,b)");
    }
}
