//! HLSL syntax tree (the subset used by MilkDrop presets).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scalar {
    Float,
    Int,
    Uint,
    Bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    Void,
    Scalar(Scalar),
    /// 2..=4 components.
    Vec(Scalar, u8),
    /// HLSL `floatRxC`: rows, cols (float only).
    Mat(u8, u8),
    Array(Box<Ty>, u32),
    /// Texture sampler: 2 or 3 dimensions; 0 = untyped `sampler`.
    Sampler(u8),
}

impl Ty {
    pub fn scalar_kind(&self) -> Option<Scalar> {
        match self {
            Ty::Scalar(s) | Ty::Vec(s, _) => Some(*s),
            Ty::Mat(..) => Some(Scalar::Float),
            _ => None,
        }
    }

    /// Number of components for scalars/vectors.
    pub fn width(&self) -> Option<u8> {
        match self {
            Ty::Scalar(_) => Some(1),
            Ty::Vec(_, n) => Some(*n),
            _ => None,
        }
    }

    pub fn with_kind(&self, k: Scalar) -> Ty {
        match self {
            Ty::Scalar(_) => Ty::Scalar(k),
            Ty::Vec(_, n) => Ty::Vec(k, *n),
            t => t.clone(),
        }
    }

    pub fn vec(k: Scalar, n: u8) -> Ty {
        if n == 1 { Ty::Scalar(k) } else { Ty::Vec(k, n) }
    }
}

/// Parse an HLSL type name like `float3`, `half2x2`, `int`, `sampler2D`.
pub fn parse_type_name(name: &str) -> Option<Ty> {
    match name {
        "void" => return Some(Ty::Void),
        "sampler" | "sampler2D" | "texture" | "texture2D" => {
            return Some(Ty::Sampler(if name == "sampler" { 0 } else { 2 }));
        }
        "sampler3D" | "texture3D" => return Some(Ty::Sampler(3)),
        "dword" => return Some(Ty::Scalar(Scalar::Uint)),
        _ => {}
    }
    let (kind, rest) = [
        ("float", Scalar::Float),
        ("half", Scalar::Float),
        ("double", Scalar::Float),
        ("min16float", Scalar::Float),
        ("uint", Scalar::Uint),
        ("int", Scalar::Int),
        ("bool", Scalar::Bool),
    ]
    .iter()
    .find_map(|(p, k)| name.strip_prefix(p).map(|r| (*k, r)))?;
    let digit = |c: u8| (b'1'..=b'4').contains(&c).then_some(c - b'0');
    let b = rest.as_bytes();
    match b.len() {
        0 => Some(Ty::Scalar(kind)),
        1 => Some(Ty::vec(kind, digit(b[0])?)),
        3 if b[1] == b'x' && kind == Scalar::Float => {
            let (r, c) = (digit(b[0])?, digit(b[2])?);
            if r == 1 && c == 1 {
                Some(Ty::Scalar(kind))
            } else if r == 1 || c == 1 {
                Some(Ty::vec(kind, r.max(c)))
            } else {
                Some(Ty::Mat(r, c))
            }
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub enum Expr {
    Int(String),
    Float(String),
    Bool(bool),
    Ident(String),
    Unary(&'static str, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    /// `=` or a compound assignment operator.
    Assign(&'static str, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    Construct(Ty, Vec<Expr>),
    Cast(Ty, Box<Expr>),
    Member(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    /// `++`/`--`, prefix or postfix (treated the same: only valid as statements here).
    IncDec(&'static str, Box<Expr>),
    Comma(Vec<Expr>),
}

#[derive(Debug, Clone)]
pub enum Init {
    Expr(Expr),
    List(Vec<Init>),
}

#[derive(Debug, Clone)]
pub struct VarDecl {
    pub ty: Ty,
    pub name: String,
    pub init: Option<Init>,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Decl(Vec<VarDecl>),
    Expr(Expr),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    For(Option<Box<Stmt>>, Option<Expr>, Option<Expr>, Box<Stmt>),
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    Block(Vec<Stmt>),
    Return(Option<Expr>),
    Break,
    Continue,
    Discard,
    Empty,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub ty: Ty,
    pub name: String,
    /// `out` or `inout`.
    pub out: bool,
}

#[derive(Debug, Clone)]
pub struct Func {
    pub ret: Ty,
    pub name: String,
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub enum Item {
    /// Global variables. `is_static` covers `static` and `const`.
    Global {
        is_static: bool,
        decls: Vec<VarDecl>,
    },
    Func(Func),
}
