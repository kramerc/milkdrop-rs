//! Type checking and WGSL emission.
//!
//! **Matrices.** HLSL `floatRxC` (R rows, C columns, row-major semantics) is stored as WGSL
//! `matRxC<f32>`, i.e. transposed: WGSL column `i` holds HLSL row `i`. Constructors and `m[i]`
//! therefore map directly. `mul(v, M)` becomes `M * v`, `mul(M, v)` becomes `v * M`, and
//! `mul(A, B)` becomes `B * A`.
//!
//! **Conversions.** HLSL's implicit conversions (scalar broadcast, vector truncation,
//! int/float/bool) are made explicit.
//!
//! **Texture sampling** uses `textureSampleLevel(.., 0.0)`. That is valid in non-uniform
//! control flow, and the render targets have no mips anyway.

use std::collections::HashMap;

use crate::ast::*;
use crate::{Error, TextureBinding, UNIFORM_MATS, UNIFORM_VEC4S};

type R<T> = Result<T, Error>;

/// (code, type, multi-component swizzle: (base code, scalar kind, components)).
type LValue = (String, Ty, Option<(String, Scalar, Vec<u8>)>);

fn err<T>(msg: impl Into<String>) -> R<T> {
    Err(Error::Type(msg.into()))
}

#[derive(Clone)]
struct Var {
    ty: Ty,
    code: String,
    assignable: bool,
}

#[derive(Clone)]
struct Sig {
    ret: Ty,
    params: Vec<Param>,
}

/// Sampler filter/wrap modes, mapped to fixed bindings 2..=5 in group 0.
pub const SAMPLER_NAMES: [&str; 4] = ["s_fw", "s_fc", "s_pw", "s_pc"];

pub struct Emitter {
    pub funcs_out: String,
    pub globals_out: String,
    pub init_out: String,
    scopes: Vec<HashMap<String, Var>>,
    sigs: HashMap<String, Sig>,
    /// Declared sampler names -> dimension (0 = unknown yet).
    samplers: HashMap<String, u8>,
    pub textures: Vec<TextureBinding>,
    pub texsizes: Vec<String>,
    pub max_blur: u8,
    tmp: usize,
    indent: usize,
    buf: String,
    cur_ret: Ty,
}

pub fn ty_wgsl(t: &Ty) -> R<String> {
    Ok(match t {
        Ty::Scalar(k) => scalar_wgsl(*k).to_owned(),
        Ty::Vec(k, n) => format!("vec{n}<{}>", scalar_wgsl(*k)),
        Ty::Mat(r, c) => format!("mat{r}x{c}<f32>"),
        Ty::Array(t, n) => format!("array<{}, {n}>", ty_wgsl(t)?),
        Ty::Void => return err("void value"),
        Ty::Sampler(_) => return err("sampler used as a value"),
    })
}

fn scalar_wgsl(k: Scalar) -> &'static str {
    match k {
        Scalar::Float => "f32",
        Scalar::Int => "i32",
        Scalar::Uint => "u32",
        Scalar::Bool => "bool",
    }
}

fn arith_kind(a: Scalar, b: Scalar) -> Scalar {
    use Scalar::*;
    match (a, b) {
        (Float, _) | (_, Float) => Float,
        (Uint, Uint) => Uint,
        (Bool, Bool) | (Int, _) | (_, Int) | (Bool, Uint) | (Uint, Bool) => Int,
    }
}

/// HLSL width rule: scalars broadcast; differing vector widths truncate to the smaller.
fn unify_width(ws: &[u8]) -> u8 {
    ws.iter().copied().filter(|&w| w > 1).min().unwrap_or(1)
}

const SWZ: &[u8] = b"xyzw";

fn swizzle_comps(m: &str, width: u8) -> Option<Vec<u8>> {
    if m.is_empty() || m.len() > 4 {
        return None;
    }
    let set = if m.bytes().all(|c| b"xyzw".contains(&c)) {
        b"xyzw"
    } else if m.bytes().all(|c| b"rgba".contains(&c)) {
        b"rgba"
    } else {
        return None;
    };
    m.bytes()
        .map(|c| {
            let i = set.iter().position(|&s| s == c)? as u8;
            (i < width).then_some(i)
        })
        .collect()
}

fn swz_str(comps: &[u8]) -> String {
    comps.iter().map(|&c| SWZ[c as usize] as char).collect()
}

impl Emitter {
    pub fn new() -> Self {
        // Uniforms are copied into private globals: HLSL lets shaders write to them.
        let mut global = HashMap::new();
        let mut globals_out = String::new();
        let mut init_out = String::new();
        for (names, ty) in [
            (UNIFORM_VEC4S, Ty::Vec(Scalar::Float, 4)),
            (UNIFORM_MATS, Ty::Mat(4, 3)),
        ] {
            for name in names {
                let tw = ty_wgsl(&ty).unwrap();
                globals_out.push_str(&format!(
                    "var<private> g_{name}: {tw};
"
                ));
                init_out.push_str(&format!(
                    "    g_{name} = u.{name};
"
                ));
                global.insert(
                    name.to_string(),
                    Var {
                        ty: ty.clone(),
                        code: format!("g_{name}"),
                        assignable: true,
                    },
                );
            }
        }
        let mut samplers = HashMap::new();
        for s in [
            "main", "fc_main", "pc_main", "fw_main", "pw_main", "blur1", "blur2", "blur3",
        ] {
            samplers.insert(format!("sampler_{s}"), 2);
        }
        for s in ["noise_lq", "noise_lq_lite", "noise_mq", "noise_hq"] {
            samplers.insert(format!("sampler_{s}"), 2);
        }
        for s in ["noisevol_lq", "noisevol_hq"] {
            samplers.insert(format!("sampler_{s}"), 3);
        }
        Self {
            funcs_out: String::new(),
            globals_out,
            init_out,
            scopes: vec![global],
            sigs: HashMap::new(),
            samplers,
            textures: Vec::new(),
            texsizes: Vec::new(),
            max_blur: 0,
            tmp: 0,
            indent: 1,
            buf: String::new(),
            cur_ret: Ty::Void,
        }
    }

    fn line(&mut self, s: &str) {
        for _ in 0..self.indent {
            self.buf.push_str("    ");
        }
        self.buf.push_str(s);
        self.buf.push('\n');
    }

    fn lookup(&mut self, name: &str) -> Option<Var> {
        for s in self.scopes.iter().rev() {
            if let Some(v) = s.get(name) {
                return Some(v.clone());
            }
        }
        if let Some(rest) = name.strip_prefix("texsize_") {
            let slot = self.texsize_slot(rest);
            return Some(Var {
                ty: Ty::Vec(Scalar::Float, 4),
                code: format!("ts[{slot}]"),
                assignable: false,
            });
        }
        None
    }

    fn texsize_slot(&mut self, tex: &str) -> usize {
        let tex = tex.to_ascii_lowercase();
        if let Some(i) = self.texsizes.iter().position(|t| *t == tex) {
            return i;
        }
        self.texsizes.push(tex);
        self.texsizes.len() - 1
    }

    fn declare(&mut self, name: &str, var: Var) {
        self.scopes.last_mut().unwrap().insert(name.to_owned(), var);
    }

    fn fresh(&mut self) -> String {
        self.tmp += 1;
        format!("_t{}", self.tmp)
    }

    // ---------------------------------------------------------------- conversions

    fn conv(&self, code: &str, from: &Ty, to: &Ty) -> R<String> {
        if from == to {
            return Ok(code.to_owned());
        }
        match (from, to) {
            (Ty::Scalar(a), Ty::Scalar(b)) => Ok(scalar_conv(code, *a, *b)),
            (Ty::Scalar(a), Ty::Vec(b, n)) => Ok(format!(
                "vec{n}<{}>({})",
                scalar_wgsl(*b),
                scalar_conv(code, *a, *b)
            )),
            (Ty::Vec(a, n), Ty::Scalar(b)) => {
                let _ = n;
                Ok(scalar_conv(&format!("({code}).x"), *a, *b))
            }
            (Ty::Vec(a, n), Ty::Vec(b, m)) => {
                if m > n {
                    return err(format!("cannot convert vector of {n} to {m}"));
                }
                let c = if m < n {
                    format!("({code}).{}", &"xyzw"[..*m as usize])
                } else {
                    code.to_owned()
                };
                if a == b {
                    return Ok(c);
                }
                Ok(match (a, b) {
                    (Scalar::Bool, _) => {
                        let t = scalar_wgsl(*b);
                        let one = if *b == Scalar::Float { "1.0" } else { "1" };
                        let zero = if *b == Scalar::Float { "0.0" } else { "0" };
                        format!("select(vec{m}<{t}>({zero}), vec{m}<{t}>({one}), {c})")
                    }
                    (_, Scalar::Bool) => {
                        let t = scalar_wgsl(*a);
                        format!("({c} != vec{m}<{t}>())")
                    }
                    _ => format!("vec{m}<{}>({c})", scalar_wgsl(*b)),
                })
            }
            (Ty::Scalar(a), Ty::Mat(r, c)) => {
                let s = scalar_conv(code, *a, Scalar::Float);
                let n = (*r as usize) * (*c as usize);
                Ok(format!("mat{r}x{c}<f32>({})", vec![s; n].join(", ")))
            }
            (Ty::Vec(k, n), Ty::Mat(r, c)) if *n == r * c => {
                let cols: Vec<String> = (0..*r)
                    .map(|i| {
                        let sw: String =
                            (0..*c).map(|j| SWZ[(i * c + j) as usize] as char).collect();
                        let col = format!("({code}).{sw}");
                        if *k == Scalar::Float {
                            col
                        } else {
                            format!("vec{c}<f32>({col})")
                        }
                    })
                    .collect();
                Ok(format!("mat{r}x{c}<f32>({})", cols.join(", ")))
            }
            (Ty::Mat(r, c), Ty::Vec(k, n)) if *n == r * c => {
                let mut comps = Vec::new();
                for i in 0..*r {
                    for j in 0..*c {
                        comps.push(scalar_conv(
                            &format!("({code})[{i}][{j}]"),
                            Scalar::Float,
                            *k,
                        ));
                    }
                }
                Ok(format!("vec{n}<{}>({})", scalar_wgsl(*k), comps.join(", ")))
            }
            (Ty::Mat(r1, c1), Ty::Mat(r2, c2)) if r2 <= r1 && c2 <= c1 => {
                let cols: Vec<String> = (0..*r2)
                    .map(|i| format!("({code})[{i}].{}", &"xyzw"[..*c2 as usize]))
                    .collect();
                Ok(format!("mat{r2}x{c2}<f32>({})", cols.join(", ")))
            }
            _ => err(format!("cannot convert {from:?} to {to:?}")),
        }
    }

    fn to_bool(&self, code: &str, ty: &Ty) -> R<String> {
        match ty {
            Ty::Scalar(_) => self.conv(code, ty, &Ty::Scalar(Scalar::Bool)),
            Ty::Vec(..) => self.conv(code, ty, &ty.with_kind(Scalar::Bool)),
            _ => err("condition must be scalar or vector"),
        }
    }

    // ---------------------------------------------------------------- expressions

    fn expr(&mut self, e: &Expr) -> R<(String, Ty)> {
        match e {
            Expr::Int(s) => Ok((s.clone(), Ty::Scalar(Scalar::Int))),
            Expr::Float(s) => Ok((s.clone(), Ty::Scalar(Scalar::Float))),
            Expr::Bool(b) => Ok((b.to_string(), Ty::Scalar(Scalar::Bool))),
            Expr::Ident(n) => {
                let Some(v) = self.lookup(n) else {
                    return err(format!("undeclared identifier '{n}'"));
                };
                if matches!(v.ty, Ty::Sampler(_)) {
                    return err(format!("sampler '{n}' used as a value"));
                }
                Ok((v.code, v.ty))
            }
            Expr::Unary(op, a) => {
                let (c, t) = self.expr(a)?;
                match *op {
                    "+" => Ok((c, t)),
                    "-" => {
                        if t.scalar_kind() == Some(Scalar::Bool) {
                            let t2 = t.with_kind(Scalar::Int);
                            let c2 = self.conv(&c, &t, &t2)?;
                            return Ok((format!("(-{c2})"), t2));
                        }
                        if matches!(t, Ty::Mat(..)) {
                            return Ok((format!("({c} * -1.0)"), t));
                        }
                        Ok((format!("(-{c})"), t))
                    }
                    "!" => {
                        let b = self.to_bool(&c, &t)?;
                        Ok((format!("(!{b})"), t.with_kind(Scalar::Bool)))
                    }
                    _ => {
                        let t2 = t.with_kind(Scalar::Int);
                        let c2 = self.conv(&c, &t, &t2)?;
                        Ok((format!("(~{c2})"), t2))
                    }
                }
            }
            Expr::Binary(op, a, b) => self.binary(op, a, b),
            Expr::Ternary(c, a, b) => {
                let (cc, ct) = self.expr(c)?;
                let (ac, at) = self.expr(a)?;
                let (bc, bt) = self.expr(b)?;
                let (ka, kb) = (at.scalar_kind(), bt.scalar_kind());
                let target = match (&at, &bt) {
                    (Ty::Mat(..), _) | (_, Ty::Mat(..)) | (Ty::Array(..), _) => {
                        if at != bt {
                            return err("ternary branch type mismatch");
                        }
                        at.clone()
                    }
                    _ => {
                        let (Some(ka), Some(kb)) = (ka, kb) else {
                            return err("bad ternary");
                        };
                        let k = if ka == kb { ka } else { arith_kind(ka, kb) };
                        let w = unify_width(&[at.width().unwrap(), bt.width().unwrap()]);
                        let wc = ct.width().unwrap_or(1);
                        let w = if wc > 1 && w == 1 { wc } else { w };
                        Ty::vec(k, w)
                    }
                };
                let a2 = self.conv(&ac, &at, &target)?;
                let b2 = self.conv(&bc, &bt, &target)?;
                let wc = ct.width().unwrap_or(1);
                let cond = if wc > 1 {
                    let tw = target.width().unwrap_or(1);
                    if tw == 1 {
                        self.to_bool(
                            &format!("({cc}).x"),
                            &ct.with_kind(ct.scalar_kind().unwrap()).clone(),
                        )
                        .or_else(|_| self.conv(&cc, &ct, &Ty::Scalar(Scalar::Bool)))?
                    } else {
                        self.conv(&cc, &ct, &Ty::Vec(Scalar::Bool, tw))?
                    }
                } else {
                    self.conv(&cc, &ct, &Ty::Scalar(Scalar::Bool))?
                };
                Ok((format!("select({b2}, {a2}, {cond})"), target))
            }
            Expr::Call(name, args) => self.call(name, args),
            Expr::Construct(ty, args) => self.construct(ty, args),
            Expr::Cast(ty, a) => {
                let (c, t) = self.expr(a)?;
                if let (Ty::Scalar(_), Ty::Vec(k, n)) = (&t, ty) {
                    let s = self.conv(&c, &t, &Ty::Scalar(*k))?;
                    return Ok((format!("vec{n}<{}>({s})", scalar_wgsl(*k)), ty.clone()));
                }
                Ok((self.conv(&c, &t, ty)?, ty.clone()))
            }
            Expr::Member(base, m) => {
                let (c, t) = self.expr(base)?;
                self.member(&c, &t, m)
            }
            Expr::Index(base, idx) => {
                let (c, t) = self.expr(base)?;
                let (ic, it) = self.expr(idx)?;
                let ic = self.conv(&ic, &it, &Ty::Scalar(Scalar::Int))?;
                let et = match &t {
                    Ty::Vec(k, _) => Ty::Scalar(*k),
                    Ty::Mat(_, c) => Ty::Vec(Scalar::Float, *c),
                    Ty::Array(e, _) => (**e).clone(),
                    _ => return err("indexing a non-indexable value"),
                };
                Ok((format!("{c}[{ic}]"), et))
            }
            // `lerp(a, tmp = b, t)`: hoist the assignment and use the stored value. SM2/SM3
            // HLSL evaluates both sides of `&&`/`||`/`?:`, so hoisting keeps its semantics.
            Expr::Assign(op, l, r) => {
                let (lc, lt) = self.assign(op, l, r)?;
                Ok((self.fresh_inline(&lc), lt))
            }
            Expr::IncDec(..) => err("assignment inside an expression is not supported"),
            Expr::Comma(v) => {
                // Only the last value matters; earlier ones must be side-effect free here.
                self.expr(v.last().unwrap())
            }
        }
    }

    fn member(&self, c: &str, t: &Ty, m: &str) -> R<(String, Ty)> {
        match t {
            Ty::Scalar(k) => {
                let comps =
                    swizzle_comps(m, 1).ok_or_else(|| Error::Type(format!("bad swizzle .{m}")))?;
                if comps.len() == 1 {
                    Ok((c.to_owned(), t.clone()))
                } else {
                    Ok((
                        format!("vec{}<{}>({c})", comps.len(), scalar_wgsl(*k)),
                        Ty::Vec(*k, comps.len() as u8),
                    ))
                }
            }
            Ty::Vec(k, n) => {
                let comps =
                    swizzle_comps(m, *n).ok_or_else(|| Error::Type(format!("bad swizzle .{m}")))?;
                Ok((
                    format!("({c}).{}", swz_str(&comps)),
                    Ty::vec(*k, comps.len() as u8),
                ))
            }
            Ty::Mat(r, cc) => {
                // _m01 (zero-based) or _12 (one-based), possibly repeated.
                let mut parts = Vec::new();
                let b = m.as_bytes();
                let mut i = 0;
                while i < b.len() {
                    if b[i] != b'_' {
                        return err(format!("bad matrix member .{m}"));
                    }
                    let (row, col, adv) = if b.get(i + 1) == Some(&b'm') {
                        (
                            b.get(i + 2).map(|d| d.wrapping_sub(b'0')),
                            b.get(i + 3).map(|d| d.wrapping_sub(b'0')),
                            4,
                        )
                    } else {
                        (
                            b.get(i + 1).map(|d| d.wrapping_sub(b'1')),
                            b.get(i + 2).map(|d| d.wrapping_sub(b'1')),
                            3,
                        )
                    };
                    match (row, col) {
                        (Some(ro), Some(co)) if ro < *r && co < *cc => {
                            parts.push(format!("({c})[{ro}][{co}]"))
                        }
                        _ => return err(format!("bad matrix member .{m}")),
                    }
                    i += adv;
                }
                if parts.len() == 1 {
                    Ok((parts.pop().unwrap(), Ty::Scalar(Scalar::Float)))
                } else {
                    let n = parts.len() as u8;
                    Ok((
                        format!("vec{n}<f32>({})", parts.join(", ")),
                        Ty::Vec(Scalar::Float, n),
                    ))
                }
            }
            _ => err(format!("member .{m} on non-vector")),
        }
    }

    fn binary(&mut self, op: &str, a: &Expr, b: &Expr) -> R<(String, Ty)> {
        let (ac, at) = self.expr(a)?;
        let (bc, bt) = self.expr(b)?;
        match op {
            "&&" | "||" => {
                let w = unify_width(&[at.width().unwrap_or(1), bt.width().unwrap_or(1)]);
                let t = Ty::vec(Scalar::Bool, w);
                let a2 = self.conv(&ac, &at, &t)?;
                let b2 = self.conv(&bc, &bt, &t)?;
                let o = if w == 1 {
                    op
                } else if op == "&&" {
                    "&"
                } else {
                    "|"
                };
                return Ok((format!("({a2} {o} {b2})"), t));
            }
            "&" | "|" | "^" | "<<" | ">>" => {
                let w = unify_width(&[at.width().unwrap_or(1), bt.width().unwrap_or(1)]);
                let k = match (at.scalar_kind(), bt.scalar_kind()) {
                    (Some(Scalar::Bool), Some(Scalar::Bool)) if matches!(op, "&" | "|" | "^") => {
                        Scalar::Bool
                    }
                    (Some(Scalar::Uint), Some(Scalar::Uint)) => Scalar::Uint,
                    _ => Scalar::Int,
                };
                let t = Ty::vec(k, w);
                let a2 = self.conv(&ac, &at, &t)?;
                let shift_t = Ty::vec(Scalar::Uint, w);
                let b2 = if matches!(op, "<<" | ">>") {
                    self.conv(&bc, &bt, &shift_t)?
                } else {
                    self.conv(&bc, &bt, &t)?
                };
                if k == Scalar::Bool && op == "^" {
                    return Ok((format!("({a2} != {b2})"), t));
                }
                return Ok((format!("({a2} {op} {b2})"), t));
            }
            _ => {}
        }
        let cmp = matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">=");
        // matrices
        if let (Ty::Mat(..), _) | (_, Ty::Mat(..)) = (&at, &bt) {
            if cmp {
                return err("matrix comparison not supported");
            }
            return match (&at, &bt) {
                (Ty::Mat(..), Ty::Scalar(k)) if matches!(op, "*" | "/") => {
                    let s = scalar_conv(&bc, *k, Scalar::Float);
                    Ok((format!("({ac} {op} {s})"), at.clone()))
                }
                (Ty::Scalar(k), Ty::Mat(..)) if op == "*" => {
                    let s = scalar_conv(&ac, *k, Scalar::Float);
                    Ok((format!("({s} * {bc})"), bt.clone()))
                }
                (Ty::Mat(..), Ty::Mat(..)) if at == bt && matches!(op, "+" | "-") => {
                    Ok((format!("({ac} {op} {bc})"), at.clone()))
                }
                (Ty::Mat(r, c), Ty::Mat(..)) if at == bt => {
                    // component-wise
                    let cols: Vec<String> = (0..*r)
                        .map(|i| format!("(({ac})[{i}] {op} ({bc})[{i}])"))
                        .collect();
                    Ok((format!("mat{r}x{c}<f32>({})", cols.join(", ")), at.clone()))
                }
                // HLSL broadcasts a scalar to every element (`m - 0.1`, `1 - m`); WGSL only
                // allows that per row vector.
                (Ty::Mat(r, c), Ty::Scalar(k)) | (Ty::Scalar(k), Ty::Mat(r, c))
                    if matches!(op, "+" | "-" | "*" | "/" | "%") =>
                {
                    let mat_left = matches!(at, Ty::Mat(..));
                    let (m, s) = if mat_left { (&ac, &bc) } else { (&bc, &ac) };
                    let s = scalar_conv(s, *k, Scalar::Float);
                    let rows: Vec<String> = (0..*r)
                        .map(|i| {
                            if mat_left {
                                format!("(({m})[{i}] {op} {s})")
                            } else {
                                format!("({s} {op} ({m})[{i}])")
                            }
                        })
                        .collect();
                    let ty = if mat_left { at.clone() } else { bt.clone() };
                    Ok((format!("mat{r}x{c}<f32>({})", rows.join(", ")), ty))
                }
                _ => err(format!("unsupported matrix operation '{op}'")),
            };
        }
        let (Some(ka), Some(kb)) = (at.scalar_kind(), bt.scalar_kind()) else {
            return err(format!("bad operands for '{op}'"));
        };
        let w = unify_width(&[at.width().unwrap(), bt.width().unwrap()]);
        let k = if cmp && ka == kb {
            ka
        } else {
            arith_kind(ka, kb)
        };
        let t = Ty::vec(k, w);
        let a2 = self.conv(&ac, &at, &t)?;
        let b2 = self.conv(&bc, &bt, &t)?;
        if cmp {
            Ok((format!("({a2} {op} {b2})"), Ty::vec(Scalar::Bool, w)))
        } else {
            Ok((format!("({a2} {op} {b2})"), t))
        }
    }

    fn construct(&mut self, ty: &Ty, args: &[Expr]) -> R<(String, Ty)> {
        let mut vals = Vec::new();
        for a in args {
            vals.push(self.expr(a)?);
        }
        match ty {
            Ty::Scalar(_) => {
                let [(c, t)] = vals.as_slice() else {
                    return err("scalar constructor takes one argument");
                };
                Ok((self.conv(c, t, ty)?, ty.clone()))
            }
            Ty::Vec(k, n) => {
                if let [(c, t @ Ty::Scalar(_))] = vals.as_slice() {
                    let s = self.conv(c, t, &Ty::Scalar(*k))?;
                    return Ok((format!("vec{n}<{}>({s})", scalar_wgsl(*k)), ty.clone()));
                }
                let mut parts = Vec::new();
                let mut total = 0u8;
                for (c, t) in &vals {
                    match t {
                        Ty::Scalar(_) | Ty::Vec(..) => {
                            let w = t.width().unwrap();
                            let remaining = n - total;
                            if remaining == 0 {
                                return err("too many components in vector constructor");
                            }
                            let take = w.min(remaining);
                            let t2 = Ty::vec(*k, take);
                            parts.push(self.conv(c, t, &t2)?);
                            total += take;
                        }
                        Ty::Mat(r, cc) => {
                            for i in 0..*r {
                                for j in 0..*cc {
                                    if total < *n {
                                        parts.push(scalar_conv(
                                            &format!("({c})[{i}][{j}]"),
                                            Scalar::Float,
                                            *k,
                                        ));
                                        total += 1;
                                    }
                                }
                            }
                        }
                        _ => return err("bad vector constructor argument"),
                    }
                }
                if total != *n {
                    return err(format!(
                        "vector constructor needs {n} components, got {total}"
                    ));
                }
                Ok((
                    format!("vec{n}<{}>({})", scalar_wgsl(*k), parts.join(", ")),
                    ty.clone(),
                ))
            }
            Ty::Mat(r, c) => {
                if let [(code, t)] = vals.as_slice() {
                    return Ok((self.conv(code, t, ty)?, ty.clone()));
                }
                let all_rows =
                    vals.len() == *r as usize && vals.iter().all(|(_, t)| t.width() == Some(*c));
                if all_rows {
                    let rows: Vec<String> = vals
                        .iter()
                        .map(|(code, t)| self.conv(code, t, &Ty::Vec(Scalar::Float, *c)))
                        .collect::<R<_>>()?;
                    return Ok((format!("mat{r}x{c}<f32>({})", rows.join(", ")), ty.clone()));
                }
                let mut comps = Vec::new();
                for (code, t) in &vals {
                    match t {
                        Ty::Scalar(k) => comps.push(scalar_conv(code, *k, Scalar::Float)),
                        Ty::Vec(k, n) => {
                            for i in 0..*n {
                                comps.push(scalar_conv(
                                    &format!("({code}).{}", SWZ[i as usize] as char),
                                    *k,
                                    Scalar::Float,
                                ));
                            }
                        }
                        _ => return err("bad matrix constructor argument"),
                    }
                }
                if comps.len() != (*r as usize) * (*c as usize) {
                    return err("matrix constructor component count mismatch");
                }
                Ok((format!("mat{r}x{c}<f32>({})", comps.join(", ")), ty.clone()))
            }
            _ => err("unsupported constructor"),
        }
    }

    // ---------------------------------------------------------------- calls

    fn sample(
        &mut self,
        sampler: &Expr,
        coord: (String, Ty),
        dim: u8,
        level: Option<String>,
    ) -> R<(String, Ty)> {
        let Expr::Ident(sname) = sampler else {
            return err("texture sampler must be a sampler name");
        };
        let declared = self.samplers.get(sname).copied();
        if declared.is_none() && !sname.starts_with("sampler_") {
            return err(format!("unknown sampler '{sname}'"));
        }
        let declared = declared.unwrap_or(0);
        let dim = if declared == 0 { dim } else { declared };
        // Parse "sampler_[XY_]name".
        let mut root = sname.strip_prefix("sampler_").unwrap_or(sname).to_owned();
        let (mut bilinear, mut wrap, mut specified) = (true, true, false);
        if root.len() > 3 && root.as_bytes()[2] == b'_' {
            let mode = root[..2].to_ascii_uppercase();
            let m = match mode.as_str() {
                "FW" | "WF" => Some((true, true)),
                "FC" | "CF" => Some((true, false)),
                "PW" | "WP" => Some((false, true)),
                "PC" | "CP" => Some((false, false)),
                _ => None,
            };
            // The original strips the 3-char prefix whenever root[2]=='_' (even for unknown modes).
            if let Some((b, w)) = m {
                (bilinear, wrap, specified) = (b, w, true);
            }
            root = root[3..].to_owned();
        }
        let root_l = root.to_ascii_lowercase();
        if let Some(level) = root_l
            .strip_prefix("blur")
            .and_then(|d| d.parse::<u8>().ok())
            && (1..=3).contains(&level)
        {
            self.max_blur = self.max_blur.max(level);
            if !specified {
                bilinear = true;
                wrap = false;
            }
        }
        let binding = match self.textures.iter().position(|t| t.name == root_l) {
            Some(i) => {
                if self.textures[i].dim != dim {
                    return err(format!("texture '{root}' used with conflicting dimensions"));
                }
                i
            }
            None => {
                self.textures.push(TextureBinding {
                    name: root_l,
                    dim,
                    binding: self.textures.len() as u32,
                });
                self.textures.len() - 1
            }
        };
        let samp = SAMPLER_NAMES[(!bilinear as usize) * 2 + (!wrap as usize)];
        let (cc, ct) = coord;
        let coord = self.conv(&cc, &ct, &Ty::Vec(Scalar::Float, dim))?;
        let level = level.unwrap_or_else(|| "0.0".into());
        Ok((
            format!("textureSampleLevel(tex{binding}, {samp}, {coord}, {level})"),
            Ty::Vec(Scalar::Float, 4),
        ))
    }

    fn call(&mut self, name: &str, args: &[Expr]) -> R<(String, Ty)> {
        // texture sampling first: the sampler argument is not a value
        match name {
            "tex2D" | "tex2d" | "tex2Dlod" | "tex2Dbias" | "tex2Dproj" | "tex3D" | "tex3d"
            | "tex3Dlod" => {
                if args.len() < 2 {
                    return err(format!("{name} needs 2 arguments"));
                }
                let dim = if name.starts_with("tex3") { 3 } else { 2 };
                let (cc, ct) = self.expr(&args[1])?;
                if name.ends_with("lod") {
                    let c4 = self.conv(&cc, &ct, &Ty::Vec(Scalar::Float, 4))?;
                    let t = self.fresh_inline(&c4);
                    return self.sample(
                        &args[0],
                        (t.clone(), Ty::Vec(Scalar::Float, 4)),
                        dim,
                        Some(format!("({t}).w")),
                    );
                }
                if name == "tex2Dproj" {
                    let c4 = self.conv(&cc, &ct, &Ty::Vec(Scalar::Float, 4))?;
                    return self.sample(
                        &args[0],
                        (format!("(({c4}).xy / ({c4}).w)"), Ty::Vec(Scalar::Float, 2)),
                        dim,
                        None,
                    );
                }
                return self.sample(&args[0], (cc, ct), dim, None);
            }
            // HLSL `modf(x, out ip)` returns the fraction and writes the whole part to `ip`;
            // WGSL's `modf(x)` returns both in a struct.
            "modf" if !self.sigs.contains_key(name) => {
                let [x, ip] = args else {
                    return err("'modf' takes 2 argument(s)");
                };
                let (xc, xt) = self.expr(x)?;
                let ft = match &xt {
                    Ty::Scalar(_) | Ty::Vec(..) => xt.with_kind(Scalar::Float),
                    _ => return err("bad argument to 'modf'"),
                };
                let m = self.fresh_inline(&format!("modf({})", self.conv(&xc, &xt, &ft)?));
                self.store("=", ip, &format!("{m}.whole"), &ft)?;
                return Ok((format!("{m}.fract"), ft));
            }
            _ => {}
        }

        if let Some(sig) = self.sigs.get(name).cloned() {
            if sig.params.len() != args.len() {
                return err(format!("wrong number of arguments to '{name}'"));
            }
            let mut parts = Vec::new();
            for (p, a) in sig.params.iter().zip(args) {
                if p.out {
                    let Expr::Ident(n) = a else {
                        return err("out argument must be a variable");
                    };
                    let Some(v) = self.lookup(n) else {
                        return err(format!("undeclared '{n}'"));
                    };
                    if v.ty != p.ty {
                        return err("out argument type mismatch");
                    }
                    if let Some(inner) = v.code.strip_prefix("(*").and_then(|s| s.strip_suffix(')'))
                    {
                        parts.push(inner.to_owned());
                    } else if v.code.starts_with("v_") {
                        parts.push(format!("&{}", v.code));
                    } else {
                        return err("out argument must be a local variable");
                    }
                } else {
                    let (c, t) = self.expr(a)?;
                    parts.push(self.conv(&c, &t, &p.ty)?);
                }
            }
            return Ok((format!("f_{name}({})", parts.join(", ")), sig.ret));
        }

        let mut vals = Vec::new();
        for a in args {
            vals.push(self.expr(a)?);
        }
        let n = vals.len();
        let float_of = |t: &Ty| -> R<Ty> {
            match t {
                Ty::Scalar(_) | Ty::Vec(..) => Ok(t.with_kind(Scalar::Float)),
                _ => err(format!("bad argument to '{name}'")),
            }
        };
        // unify all args to a common float vector type
        let unified = |s: &Self, vals: &[(String, Ty)]| -> R<(Vec<String>, Ty)> {
            let ws: Vec<u8> = vals.iter().map(|(_, t)| t.width().unwrap_or(0)).collect();
            if ws.contains(&0) {
                return err(format!("bad argument to '{name}'"));
            }
            let t = Ty::vec(Scalar::Float, unify_width(&ws));
            let cs = vals
                .iter()
                .map(|(c, ty)| s.conv(c, ty, &t))
                .collect::<R<Vec<_>>>()?;
            Ok((cs, t))
        };
        let need = |k: usize| -> R<()> {
            if n == k {
                Ok(())
            } else {
                err(format!("'{name}' takes {k} argument(s)"))
            }
        };

        let map1 = |s: &Self, f: &str, vals: &[(String, Ty)]| -> R<(String, Ty)> {
            let (c, t) = &vals[0];
            let ft = float_of(t)?;
            Ok((format!("{f}({})", s.conv(c, t, &ft)?), ft))
        };
        let simple1 = [
            ("sin", "sin"),
            ("cos", "cos"),
            ("tan", "tan"),
            ("asin", "asin"),
            ("acos", "acos"),
            ("atan", "atan"),
            ("sinh", "sinh"),
            ("cosh", "cosh"),
            ("tanh", "tanh"),
            ("exp", "exp"),
            ("exp2", "exp2"),
            ("floor", "floor"),
            ("ceil", "ceil"),
            ("round", "round"),
            ("trunc", "trunc"),
            ("frac", "fract"),
            ("saturate", "saturate"),
            ("radians", "radians"),
            ("degrees", "degrees"),
            ("ddx", "dpdx"),
            ("ddy", "dpdy"),
            ("fwidth", "fwidth"),
            ("sign", "sign"),
            ("abs", "abs"),
        ];
        if let Some((_, f)) = simple1.iter().find(|(h, _)| *h == name) {
            need(1)?;
            return map1(self, f, &vals);
        }
        match name {
            // SM2/SM3 `log`, `rsq` and `pow` act on |x|, and fxc builds `sqrt` from `rsq`+`rcp`,
            // so a negative argument gives a number in MilkDrop where WGSL gives NaN. Presets
            // rely on it (e.g. pow() of a sharpened, partly negative color).
            "log" | "log2" | "log10" | "sqrt" | "rsqrt" => {
                need(1)?;
                let (c, t) = &vals[0];
                let ft = float_of(t)?;
                let a = format!("abs({})", self.conv(c, t, &ft)?);
                let code = match name {
                    "log10" => format!("(log({a}) * 0.4342944819032518)"),
                    "rsqrt" => format!("inverseSqrt({a})"),
                    f => format!("{f}({a})"),
                };
                Ok((code, ft))
            }
            "pow" => {
                need(2)?;
                let (cs, t) = unified(self, &vals)?;
                Ok((format!("pow(abs({}), {})", cs[0], cs[1]), t))
            }
            "normalize" => {
                need(1)?;
                let (c, t) = map1(self, "normalize", &vals)?;
                if t.width() == Some(1) {
                    // normalize(scalar) = sign
                    return Ok((c.replacen("normalize", "sign", 1), t));
                }
                Ok((c, t))
            }
            "length" => {
                need(1)?;
                let (c, t) = &vals[0];
                let ft = float_of(t)?;
                Ok((
                    format!("length({})", self.conv(c, t, &ft)?),
                    Ty::Scalar(Scalar::Float),
                ))
            }
            "min" | "max" | "step" | "atan2" | "reflect" => {
                need(2)?;
                let (cs, t) = unified(self, &vals)?;
                Ok((format!("{name}({}, {})", cs[0], cs[1]), t))
            }
            "fmod" => {
                need(2)?;
                let (cs, t) = unified(self, &vals)?;
                Ok((
                    format!("({a} - {b} * trunc({a} / {b}))", a = cs[0], b = cs[1]),
                    t,
                ))
            }
            "distance" => {
                need(2)?;
                let (cs, _) = unified(self, &vals)?;
                Ok((
                    format!("distance({}, {})", cs[0], cs[1]),
                    Ty::Scalar(Scalar::Float),
                ))
            }
            "dot" => {
                need(2)?;
                let (cs, t) = unified(self, &vals)?;
                if t.width() == Some(1) {
                    return Ok((format!("({} * {})", cs[0], cs[1]), t));
                }
                Ok((
                    format!("dot({}, {})", cs[0], cs[1]),
                    Ty::Scalar(Scalar::Float),
                ))
            }
            "cross" => {
                need(2)?;
                let t = Ty::Vec(Scalar::Float, 3);
                let a = self.conv(&vals[0].0, &vals[0].1, &t)?;
                let b = self.conv(&vals[1].0, &vals[1].1, &t)?;
                Ok((format!("cross({a}, {b})"), t))
            }
            "ldexp" => {
                need(2)?;
                let (cs, t) = unified(self, &vals)?;
                Ok((format!("({} * exp2({}))", cs[0], cs[1]), t))
            }
            "faceforward" => {
                // HLSL: -n * sign(dot(i, ng))
                need(3)?;
                let (cs, t) = unified(self, &vals)?;
                let d = if t.width() == Some(1) {
                    format!("({} * {})", cs[1], cs[2])
                } else {
                    format!("dot({}, {})", cs[1], cs[2])
                };
                Ok((format!("(-{} * sign({d}))", cs[0]), t))
            }
            "lerp" | "clamp" | "smoothstep" => {
                need(3)?;
                let (cs, t) = unified(self, &vals)?;
                let f = match name {
                    "lerp" => "mix",
                    _ => name,
                };
                Ok((format!("{f}({}, {}, {})", cs[0], cs[1], cs[2]), t))
            }
            "refract" => {
                need(3)?;
                let (cs, t) = unified(self, &vals[..2])?;
                let eta = self.conv(&vals[2].0, &vals[2].1, &Ty::Scalar(Scalar::Float))?;
                Ok((format!("refract({}, {}, {eta})", cs[0], cs[1]), t))
            }
            "mad" => {
                need(3)?;
                let (cs, t) = unified(self, &vals)?;
                Ok((format!("({} * {} + {})", cs[0], cs[1], cs[2]), t))
            }
            "any" | "all" => {
                need(1)?;
                let (c, t) = &vals[0];
                let b = self.to_bool(c, t)?;
                if t.width() == Some(1) {
                    return Ok((b, Ty::Scalar(Scalar::Bool)));
                }
                Ok((format!("{name}({b})"), Ty::Scalar(Scalar::Bool)))
            }
            "transpose" => {
                need(1)?;
                let (c, t) = &vals[0];
                let Ty::Mat(r, cc) = t else {
                    return err("transpose needs a matrix");
                };
                Ok((format!("transpose({c})"), Ty::Mat(*cc, *r)))
            }
            "determinant" => {
                need(1)?;
                Ok((
                    format!("determinant({})", vals[0].0),
                    Ty::Scalar(Scalar::Float),
                ))
            }
            "mul" => {
                need(2)?;
                let ((ac, at), (bc, bt)) = (&vals[0], &vals[1]);
                match (at, bt) {
                    (Ty::Scalar(_), _) | (_, Ty::Scalar(_)) => {
                        let (cs, t) = match (at, bt) {
                            (Ty::Mat(..), Ty::Scalar(k)) => (
                                vec![ac.clone(), scalar_conv(bc, *k, Scalar::Float)],
                                at.clone(),
                            ),
                            (Ty::Scalar(k), Ty::Mat(..)) => (
                                vec![scalar_conv(ac, *k, Scalar::Float), bc.clone()],
                                bt.clone(),
                            ),
                            _ => unified(self, &vals)?,
                        };
                        Ok((format!("({} * {})", cs[0], cs[1]), t))
                    }
                    (Ty::Vec(_, n), Ty::Mat(r, c)) => {
                        if n < r {
                            return err("mul: vector too short for matrix");
                        }
                        let v = self.conv(ac, at, &Ty::Vec(Scalar::Float, *r))?;
                        Ok((format!("({bc} * {v})"), Ty::Vec(Scalar::Float, *c)))
                    }
                    (Ty::Mat(r, c), Ty::Vec(_, n)) => {
                        if n < c {
                            return err("mul: vector too short for matrix");
                        }
                        let v = self.conv(bc, bt, &Ty::Vec(Scalar::Float, *c))?;
                        Ok((format!("({v} * {ac})"), Ty::Vec(Scalar::Float, *r)))
                    }
                    (Ty::Mat(r1, c1), Ty::Mat(r2, c2)) => {
                        if c1 != r2 {
                            return err("mul: matrix dimension mismatch");
                        }
                        Ok((format!("({bc} * {ac})"), Ty::Mat(*r1, *c2)))
                    }
                    (Ty::Vec(..), Ty::Vec(..)) => {
                        let (cs, _) = unified(self, &vals)?;
                        Ok((
                            format!("dot({}, {})", cs[0], cs[1]),
                            Ty::Scalar(Scalar::Float),
                        ))
                    }
                    _ => err("bad mul arguments"),
                }
            }
            _ => err(format!("unknown function '{name}'")),
        }
    }

    /// Bind an expression to a fresh `let` so it can be used twice.
    fn fresh_inline(&mut self, code: &str) -> String {
        let t = self.fresh();
        self.line(&format!("let {t} = {code};"));
        t
    }

    // ---------------------------------------------------------------- statements

    fn block(&mut self, stmts: &[Stmt]) -> R<()> {
        self.scopes.push(HashMap::new());
        for s in stmts {
            self.stmt(s)?;
        }
        self.scopes.pop();
        Ok(())
    }

    fn stmt_scoped(&mut self, s: &Stmt) -> R<()> {
        self.indent += 1;
        let r = match s {
            Stmt::Block(b) => self.block(b),
            _ => {
                self.scopes.push(HashMap::new());
                let r = self.stmt(s);
                self.scopes.pop();
                r
            }
        };
        self.indent -= 1;
        r
    }

    fn local_decl(&mut self, d: &VarDecl) -> R<()> {
        if matches!(d.ty, Ty::Sampler(_)) {
            return err("local samplers are not supported");
        }
        let tw = ty_wgsl(&d.ty)?;
        let init = match &d.init {
            Some(i) => Some(self.init_value(i, &d.ty)?),
            None => None,
        };
        let code = format!("v_{}", d.name);
        match init {
            Some(i) => self.line(&format!("var {code}: {tw} = {i};")),
            None => self.line(&format!("var {code}: {tw};")),
        }
        self.declare(
            &d.name,
            Var {
                ty: d.ty.clone(),
                code,
                assignable: true,
            },
        );
        Ok(())
    }

    fn init_value(&mut self, init: &Init, ty: &Ty) -> R<String> {
        match init {
            Init::Expr(e) => {
                let (c, t) = self.expr(e)?;
                if let (Ty::Scalar(_), Ty::Vec(k, n)) = (&t, ty) {
                    let s = self.conv(&c, &t, &Ty::Scalar(*k))?;
                    return Ok(format!("vec{n}<{}>({s})", scalar_wgsl(*k)));
                }
                self.conv(&c, &t, ty)
            }
            Init::List(items) => match ty {
                Ty::Array(et, n) => {
                    let comps = match &**et {
                        Ty::Vec(_, w) => *w as usize,
                        Ty::Mat(r, c) => (*r as usize) * (*c as usize),
                        _ => 1,
                    };
                    if comps > 1
                        && items.len() == comps * *n as usize
                        && items.iter().all(|i| matches!(i, Init::Expr(_)))
                    {
                        // flattened `{1, 2, 3, 4}` for `float2 a[2]`
                        let regrouped: Vec<Init> = items
                            .chunks(comps)
                            .map(|c| Init::List(c.to_vec()))
                            .collect();
                        return self.init_value(&Init::List(regrouped), ty);
                    }
                    if items.len() > *n as usize {
                        return err("too many array initializers");
                    }
                    let mut parts = Vec::new();
                    for i in items {
                        parts.push(self.init_value(i, et)?);
                    }
                    while parts.len() < *n as usize {
                        parts.push(format!("{}()", ty_wgsl(et)?));
                    }
                    Ok(format!("{}({})", ty_wgsl(ty)?, parts.join(", ")))
                }
                Ty::Vec(..) | Ty::Mat(..) | Ty::Scalar(_) => {
                    let exprs: Vec<Expr> = items
                        .iter()
                        .map(|i| match i {
                            Init::Expr(e) => Ok(e.clone()),
                            Init::List(_) => err("nested initializer list"),
                        })
                        .collect::<R<_>>()?;
                    Ok(self.construct(ty, &exprs)?.0)
                }
                _ => err("bad initializer list"),
            },
        }
    }

    /// Resolve an lvalue. Returns (code, type, multi-swizzle info).
    fn lvalue(&mut self, e: &Expr) -> R<LValue> {
        match e {
            Expr::Ident(n) => {
                let Some(v) = self.lookup(n) else {
                    return err(format!("undeclared '{n}'"));
                };
                if !v.assignable {
                    return err(format!("cannot assign to '{n}'"));
                }
                Ok((v.code, v.ty, None))
            }
            Expr::Member(base, m) => {
                let (bc, bt, multi) = self.lvalue(base)?;
                if let Some((root, k, outer)) = multi {
                    // e.g. `uv.x = ..` where uv is `_uv.xy`: compose the swizzles.
                    let inner = swizzle_comps(m, outer.len() as u8)
                        .ok_or_else(|| Error::Type(format!("bad swizzle .{m}")))?;
                    let comps: Vec<u8> = inner.iter().map(|&i| outer[i as usize]).collect();
                    if comps.len() == 1 {
                        return Ok((format!("{root}.{}", swz_str(&comps)), Ty::Scalar(k), None));
                    }
                    let t = Ty::Vec(k, comps.len() as u8);
                    return Ok((
                        format!("({root}).{}", swz_str(&comps)),
                        t,
                        Some((root, k, comps)),
                    ));
                }
                match &bt {
                    Ty::Vec(k, n) => {
                        let comps = swizzle_comps(m, *n)
                            .ok_or_else(|| Error::Type(format!("bad swizzle .{m}")))?;
                        if comps.len() == 1 {
                            Ok((format!("{bc}.{}", swz_str(&comps)), Ty::Scalar(*k), None))
                        } else {
                            let mut seen = [false; 4];
                            for &c in &comps {
                                if std::mem::replace(&mut seen[c as usize], true) {
                                    return err("repeated component in swizzle assignment");
                                }
                            }
                            let t = Ty::Vec(*k, comps.len() as u8);
                            Ok((
                                format!("({bc}).{}", swz_str(&comps)),
                                t,
                                Some((bc, *k, comps)),
                            ))
                        }
                    }
                    Ty::Scalar(_) if swizzle_comps(m, 1).is_some_and(|c| c.len() == 1) => {
                        Ok((bc, bt, None))
                    }
                    _ => err("bad assignment target"),
                }
            }
            Expr::Index(base, idx) => {
                let (bc, bt, multi) = self.lvalue(base)?;
                if multi.is_some() {
                    return err("bad assignment target");
                }
                let (ic, it) = self.expr(idx)?;
                let ic = self.conv(&ic, &it, &Ty::Scalar(Scalar::Int))?;
                let et = match &bt {
                    Ty::Vec(k, _) => Ty::Scalar(*k),
                    Ty::Mat(_, c) => Ty::Vec(Scalar::Float, *c),
                    Ty::Array(e, _) => (**e).clone(),
                    _ => return err("indexing a non-indexable value"),
                };
                Ok((format!("{bc}[{ic}]"), et, None))
            }
            _ => err("bad assignment target"),
        }
    }

    /// Emit an assignment statement; returns (read-back code, type) of the target.
    fn assign(&mut self, op: &str, lhs: &Expr, rhs: &Expr) -> R<(String, Ty)> {
        let (rc, rt) = match rhs {
            Expr::Assign(op2, l2, r2) => self.assign(op2, l2, r2)?,
            _ => self.expr(rhs)?,
        };
        self.store(op, lhs, &rc, &rt)
    }

    /// Writes an already-translated value `rc: rt` to `lhs` with `op` (`=`, `+=`, ...).
    fn store(&mut self, op: &str, lhs: &Expr, rc: &str, rt: &Ty) -> R<(String, Ty)> {
        let (rc, rt) = (rc.to_owned(), rt.clone());
        let (lc, lt, multi) = self.lvalue(lhs)?;
        let rhs_t = lt.clone();
        let rv = if let (Ty::Scalar(_), Ty::Vec(k, n)) = (&rt, &rhs_t) {
            let s = self.conv(&rc, &rt, &Ty::Scalar(*k))?;
            format!("vec{n}<{}>({s})", scalar_wgsl(*k))
        } else if let (Ty::Mat(..), Ty::Scalar(k), "*" | "/") = (&lt, &rt, op) {
            scalar_conv(&rc, *k, Scalar::Float)
        } else {
            self.conv(&rc, &rt, &rhs_t)?
        };
        let wop = if op == "=" {
            "=".to_owned()
        } else {
            format!("{op}=")
        };
        match multi {
            None => {
                if let (Ty::Mat(r, c), "*") = (&lt, op)
                    && matches!(rt, Ty::Mat(..))
                {
                    // component-wise matrix multiply
                    let cols: Vec<String> = (0..*r)
                        .map(|i| format!("({lc})[{i}] * ({rv})[{i}]"))
                        .collect();
                    self.line(&format!("{lc} = mat{r}x{c}<f32>({});", cols.join(", ")));
                } else {
                    self.line(&format!("{lc} {wop} {rv};"));
                }
            }
            Some((base, _k, comps)) => {
                let t = self.fresh();
                self.line(&format!("let {t} = {rv};"));
                for (i, c) in comps.iter().enumerate() {
                    self.line(&format!(
                        "{base}.{} {wop} {t}.{};",
                        SWZ[*c as usize] as char, SWZ[i] as char
                    ));
                }
            }
        }
        Ok((lc, lt))
    }

    fn expr_stmt(&mut self, e: &Expr) -> R<()> {
        match e {
            Expr::Assign(op, l, r) => {
                self.assign(op, l, r)?;
            }
            Expr::IncDec(op, target) => {
                let (lc, lt, multi) = self.lvalue(target)?;
                if multi.is_some() {
                    return err("++/-- on a swizzle not supported");
                }
                let one = match &lt {
                    Ty::Scalar(Scalar::Float) => "1.0".to_owned(),
                    Ty::Scalar(Scalar::Uint) => "1u".to_owned(),
                    Ty::Scalar(_) => "1".to_owned(),
                    Ty::Vec(k, n) => format!("vec{n}<{}>(1)", scalar_wgsl(*k)),
                    _ => return err("bad ++/-- target"),
                };
                let o = if *op == "++" { "+=" } else { "-=" };
                self.line(&format!("{lc} {o} {one};"));
            }
            Expr::Comma(v) => {
                for x in v {
                    self.expr_stmt(x)?;
                }
            }
            Expr::Call(name, _) if self.sigs.get(name).is_some_and(|s| s.ret == Ty::Void) => {
                let (c, _) = self.expr(e)?;
                self.line(&format!("{c};"));
            }
            Expr::Call(name, args) if name == "clip" && args.len() == 1 => {
                let (c, t) = self.expr(&args[0])?;
                let ft = t.with_kind(Scalar::Float);
                let c = self.conv(&c, &t, &ft)?;
                let zero = format!("{}()", ty_wgsl(&ft)?);
                if ft.width() == Some(1) {
                    self.line(&format!("if ({c} < 0.0) {{ discard; }}"));
                } else {
                    self.line(&format!("if (any({c} < {zero})) {{ discard; }}"));
                }
            }
            _ => {
                let (c, _) = self.expr(e)?;
                self.line(&format!("_ = {c};"));
            }
        }
        Ok(())
    }

    fn cond(&mut self, e: &Expr) -> R<String> {
        let (c, t) = self.expr(e)?;
        match t {
            Ty::Scalar(_) => self.conv(&c, &t, &Ty::Scalar(Scalar::Bool)),
            Ty::Vec(..) => {
                // HLSL uses the first component? It requires scalar; be lenient: any()
                let b = self.to_bool(&c, &t)?;
                Ok(format!("all({b})"))
            }
            _ => err("bad condition"),
        }
    }

    fn stmt(&mut self, s: &Stmt) -> R<()> {
        match s {
            Stmt::Empty => {}
            Stmt::Decl(ds) => {
                for d in ds {
                    self.local_decl(d)?;
                }
            }
            Stmt::Expr(e) => self.expr_stmt(e)?,
            Stmt::Block(b) => {
                self.line("{");
                self.indent += 1;
                self.block(b)?;
                self.indent -= 1;
                self.line("}");
            }
            Stmt::If(c, t, e) => {
                let c = self.cond(c)?;
                self.line(&format!("if ({c}) {{"));
                self.stmt_scoped(t)?;
                if let Some(e) = e {
                    self.line("} else {");
                    self.stmt_scoped(e)?;
                }
                self.line("}");
            }
            Stmt::For(init, c, step, body) => {
                self.line("{");
                self.indent += 1;
                self.scopes.push(HashMap::new());
                if let Some(i) = init {
                    self.stmt(i)?;
                }
                self.line("loop {");
                self.indent += 1;
                if let Some(c) = c {
                    let c = self.cond(c)?;
                    self.line(&format!("if (!({c})) {{ break; }}"));
                }
                self.indent -= 1;
                self.stmt_scoped(body)?;
                self.indent += 1;
                if let Some(st) = step {
                    self.line("continuing {");
                    self.indent += 1;
                    self.expr_stmt(st)?;
                    self.indent -= 1;
                    self.line("}");
                }
                self.indent -= 1;
                self.line("}");
                self.scopes.pop();
                self.indent -= 1;
                self.line("}");
            }
            Stmt::While(c, body) => {
                self.line("loop {");
                self.indent += 1;
                let c = self.cond(c)?;
                self.line(&format!("if (!({c})) {{ break; }}"));
                self.indent -= 1;
                self.stmt_scoped(body)?;
                self.line("}");
            }
            Stmt::DoWhile(body, c) => {
                self.line("loop {");
                self.stmt_scoped(body)?;
                self.indent += 1;
                self.line("continuing {");
                self.indent += 1;
                let c = self.cond(c)?;
                self.line(&format!("break if !({c});"));
                self.indent -= 1;
                self.line("}");
                self.indent -= 1;
                self.line("}");
            }
            Stmt::Return(e) => match (e, self.cur_ret.clone()) {
                (None, _) => self.line("return;"),
                (Some(e), Ty::Void) => {
                    self.expr_stmt(e)?;
                    self.line("return;");
                }
                (Some(e), rt) => {
                    let (c, t) = self.expr(e)?;
                    let c = if let (Ty::Scalar(_), Ty::Vec(k, n)) = (&t, &rt) {
                        let s = self.conv(&c, &t, &Ty::Scalar(*k))?;
                        format!("vec{n}<{}>({s})", scalar_wgsl(*k))
                    } else {
                        self.conv(&c, &t, &rt)?
                    };
                    self.line(&format!("return {c};"));
                }
            },
            Stmt::Break => self.line("break;"),
            Stmt::Continue => self.line("continue;"),
            Stmt::Discard => self.line("discard;"),
        }
        Ok(())
    }

    // ---------------------------------------------------------------- items

    pub fn program(&mut self, items: &[Item]) -> R<()> {
        // Function signatures first (definitions win over prototypes).
        let mut defs: HashMap<String, &Func> = HashMap::new();
        for it in items {
            if let Item::Func(f) = it {
                let keep = defs.get(&f.name).is_none_or(|old| old.body.is_empty());
                if keep {
                    defs.insert(f.name.clone(), f);
                }
                self.sigs.insert(
                    f.name.clone(),
                    Sig {
                        ret: f.ret.clone(),
                        params: f.params.clone(),
                    },
                );
            }
        }
        let mut emitted = std::collections::HashSet::new();
        for it in items {
            match it {
                Item::Global { is_static, decls } => {
                    for d in decls {
                        self.global(*is_static, d)?;
                    }
                }
                Item::Func(f) => {
                    let def = defs[&f.name];
                    if !std::ptr::eq(def, f) || !emitted.insert(f.name.clone()) {
                        continue;
                    }
                    self.function(f)?;
                }
            }
        }
        Ok(())
    }

    fn global(&mut self, is_static: bool, d: &VarDecl) -> R<()> {
        if let Ty::Sampler(dim) = d.ty {
            self.samplers.insert(d.name.clone(), dim);
            self.declare(
                &d.name,
                Var {
                    ty: d.ty.clone(),
                    code: String::new(),
                    assignable: false,
                },
            );
            return Ok(());
        }
        if !is_static {
            if let Some(rest) = d.name.strip_prefix("texsize_") {
                self.texsize_slot(rest);
                return Ok(());
            }
            if UNIFORM_VEC4S.contains(&d.name.as_str()) || UNIFORM_MATS.contains(&d.name.as_str()) {
                return Ok(()); // re-declaration of a built-in uniform
            }
        }
        let tw = ty_wgsl(&d.ty)?;
        let code = format!("g_{}", d.name);
        self.globals_out
            .push_str(&format!("var<private> {code}: {tw};\n"));
        if let Some(init) = &d.init {
            let saved = std::mem::take(&mut self.buf);
            self.indent = 1;
            let v = self.init_value(init, &d.ty)?;
            self.line(&format!("{code} = {v};"));
            let produced = std::mem::replace(&mut self.buf, saved);
            self.init_out.push_str(&produced);
        }
        self.declare(
            &d.name,
            Var {
                ty: d.ty.clone(),
                code,
                assignable: true,
            },
        );
        Ok(())
    }

    fn function(&mut self, f: &Func) -> R<()> {
        self.buf.clear();
        self.indent = 1;
        self.cur_ret = f.ret.clone();
        self.scopes.push(HashMap::new());
        let mut params = Vec::new();
        for p in &f.params {
            if matches!(p.ty, Ty::Sampler(_)) {
                return err("sampler function parameters are not supported");
            }
            let tw = ty_wgsl(&p.ty)?;
            if p.out {
                params.push(format!("v_{}: ptr<function, {tw}>", p.name));
                self.declare(
                    &p.name,
                    Var {
                        ty: p.ty.clone(),
                        code: format!("(*v_{})", p.name),
                        assignable: true,
                    },
                );
            } else {
                params.push(format!("p_{}: {tw}", p.name));
                self.line(&format!("var v_{0}: {tw} = p_{0};", p.name));
                self.declare(
                    &p.name,
                    Var {
                        ty: p.ty.clone(),
                        code: format!("v_{}", p.name),
                        assignable: true,
                    },
                );
            }
        }
        for s in &f.body {
            self.stmt(s)?;
        }
        if f.ret != Ty::Void && !matches!(f.body.last(), Some(Stmt::Return(_))) {
            let z = format!("{}()", ty_wgsl(&f.ret)?);
            self.line(&format!("return {z};"));
        }
        self.scopes.pop();
        let ret = if f.ret == Ty::Void {
            String::new()
        } else {
            format!(" -> {}", ty_wgsl(&f.ret)?)
        };
        self.funcs_out
            .push_str(&format!("fn f_{}({}){ret} {{\n", f.name, params.join(", ")));
        self.funcs_out.push_str(&std::mem::take(&mut self.buf));
        self.funcs_out.push_str("}\n\n");
        Ok(())
    }
}

fn scalar_conv(code: &str, from: Scalar, to: Scalar) -> String {
    if from == to {
        return code.to_owned();
    }
    match (from, to) {
        (Scalar::Bool, Scalar::Float) => format!("select(0.0, 1.0, {code})"),
        (Scalar::Bool, Scalar::Int) => format!("select(0, 1, {code})"),
        (Scalar::Bool, Scalar::Uint) => format!("select(0u, 1u, {code})"),
        (Scalar::Float, Scalar::Bool) => format!("({code} != 0.0)"),
        (Scalar::Int, Scalar::Bool) => format!("({code} != 0)"),
        (Scalar::Uint, Scalar::Bool) => format!("({code} != 0u)"),
        (_, k) => format!("{}({code})", scalar_wgsl(k)),
    }
}
