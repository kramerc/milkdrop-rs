//! `_GetLineByName` from the original: an index of `name=value` lines with a cursor.
//!
//! A line's name runs up to the first `=`, space, CR or LF. Lines without `=` or a space after
//! the name (e.g. `[preset00]`) are ignored. A lookup first checks the line after the previous
//! hit, and only then scans from the top for the first exact (case-sensitive) match. This
//! matters only for files with duplicate keys, but the behaviour is kept.

pub(crate) struct LineIndex {
    lines: Vec<(Vec<u8>, Vec<u8>)>,
    cursor: usize,
}

impl LineIndex {
    pub(crate) fn new(bytes: &[u8]) -> Self {
        let mut lines = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let start = i;
            while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n' | b' ' | b'=') {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let delim = bytes[i];
            let mut name = bytes[start..i].to_vec();
            name.truncate(125); // MAX_VARNAME_LEN - 3
            i += 1;
            if delim == b'=' || delim == b' ' {
                let vstart = i;
                while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') {
                    i += 1;
                }
                lines.push((name, bytes[vstart..i].to_vec()));
            }
            while i < bytes.len() && matches!(bytes[i], b'\r' | b'\n') {
                i += 1;
            }
        }
        Self { lines, cursor: 0 }
    }

    fn get(&mut self, name: &str) -> Option<&[u8]> {
        let name = name.as_bytes();
        let idx = if self.lines.get(self.cursor).is_some_and(|(n, _)| n == name) {
            self.cursor
        } else {
            self.lines.iter().position(|(n, _)| n == name)?
        };
        self.cursor = idx + 1;
        Some(&self.lines[idx].1)
    }

    /// `GetFastInt`: `sscanf("%d")`, falling back to `def`.
    pub(crate) fn int(&mut self, name: &str, def: i32) -> i32 {
        self.get(name).and_then(scan_int).unwrap_or(def)
    }

    /// `GetFastInt(...) != 0`.
    pub(crate) fn flag(&mut self, name: &str, def: bool) -> bool {
        self.int(name, def as i32) != 0
    }

    /// `GetFastFloat`: `sscanf("%f")` in the C locale, falling back to `def`.
    pub(crate) fn float(&mut self, name: &str, def: f32) -> f32 {
        self.get(name).and_then(scan_float).unwrap_or(def)
    }

    /// `ReadCode`: read `prefix1`, `prefix2`, … until the first missing line, strip a leading
    /// backtick from each line, and join the lines with `'\n'`.
    pub(crate) fn code(&mut self, prefix: &str) -> String {
        let mut out = String::new();
        for n in 1.. {
            let Some(line) = self.get(&format!("{prefix}{n}")) else {
                break;
            };
            let line = line.strip_prefix(b"`").unwrap_or(line);
            if n > 1 {
                out.push('\n');
            }
            out.push_str(&String::from_utf8_lossy(line));
        }
        out
    }
}

fn skip_ws(s: &[u8]) -> &[u8] {
    let n = s
        .iter()
        .take_while(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
        .count();
    &s[n..]
}

fn scan_int(s: &[u8]) -> Option<i32> {
    let s = skip_ws(s);
    let (neg, digits) = match s.first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let n = digits.iter().take_while(|c| c.is_ascii_digit()).count();
    if n == 0 {
        return None;
    }
    let mut v: i64 = 0;
    for &c in &digits[..n] {
        v = (v * 10 + (c - b'0') as i64).min(i64::from(u32::MAX) + 1);
    }
    let v = if neg { -v } else { v };
    Some(v as i32) // MSVC sscanf wraps out-of-range values
}

fn scan_float(s: &[u8]) -> Option<f32> {
    let s = skip_ws(s);
    let mut end = 0;
    if matches!(s.first(), Some(b'+' | b'-')) {
        end = 1;
    }
    let int_digits = s[end..].iter().take_while(|c| c.is_ascii_digit()).count();
    end += int_digits;
    let mut frac_digits = 0;
    if s.get(end) == Some(&b'.') {
        frac_digits = s[end + 1..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        end += 1 + frac_digits;
    }
    if int_digits + frac_digits == 0 {
        return None;
    }
    if matches!(s.get(end), Some(b'e' | b'E')) {
        let mut e = end + 1;
        if matches!(s.get(e), Some(b'+' | b'-')) {
            e += 1;
        }
        let exp_digits = s[e..].iter().take_while(|c| c.is_ascii_digit()).count();
        if exp_digits > 0 {
            end = e + exp_digits;
        }
    }
    let text = std::str::from_utf8(&s[..end]).ok()?;
    let text = text.strip_suffix('.').unwrap_or(text);
    text.parse::<f32>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanning() {
        assert_eq!(scan_int(b" 42abc"), Some(42));
        assert_eq!(scan_int(b"-3"), Some(-3));
        assert_eq!(scan_int(b"x"), None);
        assert_eq!(scan_float(b"0.980000"), Some(0.98));
        assert_eq!(scan_float(b"-.5"), Some(-0.5));
        assert_eq!(scan_float(b"1e3x"), Some(1000.0));
        assert_eq!(scan_float(b"3."), Some(3.0));
        assert_eq!(scan_float(b"abc"), None);
    }

    #[test]
    fn index_and_cursor() {
        let mut f = LineIndex::new(
            b"[preset00]\r\na=1\r\nb 2\r\n\r\nper_frame_1=x=1;\nper_frame_2=`y=2;\n",
        );
        assert_eq!(f.int("b", 0), 2);
        assert_eq!(f.int("a", 0), 1);
        assert_eq!(f.int("missing", 7), 7);
        assert_eq!(f.code("per_frame_"), "x=1;\ny=2;");
    }
}
