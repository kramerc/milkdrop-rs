//! Recursive-descent parser for the HLSL subset used by presets.

use crate::Error;
use crate::ast::*;
use crate::pp::Tok;

pub struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

type R<T> = Result<T, Error>;

fn err<T>(msg: impl Into<String>) -> R<T> {
    Err(Error::Parse(msg.into()))
}

impl Parser {
    pub fn new(toks: Vec<Tok>) -> Self {
        Self { toks, pos: 0 }
    }

    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn peek_at(&self, k: usize) -> Option<&Tok> {
        self.toks.get(self.pos + k)
    }

    fn is(&self, p: &str) -> bool {
        self.peek().is_some_and(|t| t.is(p))
    }

    fn is_ident(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Ident(i)) if i == s)
    }

    fn eat(&mut self, p: &str) -> bool {
        if self.is(p) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, p: &str) -> R<()> {
        if self.eat(p) {
            Ok(())
        } else {
            err(format!("expected '{p}', found {:?}", self.peek()))
        }
    }

    fn ident(&mut self) -> R<String> {
        match self.peek() {
            Some(Tok::Ident(s)) => {
                let s = s.clone();
                self.pos += 1;
                Ok(s)
            }
            t => err(format!("expected identifier, found {t:?}")),
        }
    }

    fn skip_qualifiers(&mut self) -> (bool, bool, bool) {
        // (static/const, out, in)
        let (mut stat, mut out, mut inp) = (false, false, false);
        while let Some(Tok::Ident(s)) = self.peek() {
            {
                match s.as_str() {
                    "static" | "const" => stat = true,
                    "uniform" | "extern" | "shared" | "volatile" | "inline" | "precise"
                    | "row_major" | "column_major" | "linear" | "centroid" | "nointerpolation"
                    | "noperspective" | "sample" => {}
                    "out" => out = true,
                    "inout" => {
                        out = true;
                        inp = true;
                    }
                    "in" => inp = true,
                    _ => break,
                }
            }
            self.pos += 1;
        }
        (stat, out, inp)
    }

    /// Skip `: SEMANTIC` / `: register(x)` annotations.
    fn skip_semantic(&mut self) {
        while self.is(":") {
            self.pos += 1;
            if matches!(self.peek(), Some(Tok::Ident(_))) {
                self.pos += 1;
            }
            if self.is("(") {
                self.skip_balanced("(", ")");
            }
        }
    }

    fn skip_balanced(&mut self, open: &str, close: &str) {
        let mut depth = 0;
        while let Some(t) = self.peek() {
            if t.is(open) {
                depth += 1;
            } else if t.is(close) {
                depth -= 1;
                if depth == 0 {
                    self.pos += 1;
                    return;
                }
            }
            self.pos += 1;
        }
    }

    pub fn parse_program(&mut self) -> R<Vec<Item>> {
        let mut items = Vec::new();
        while self.peek().is_some() {
            if self.eat(";") {
                continue;
            }
            if self.is("[") {
                self.skip_balanced("[", "]");
                continue;
            }
            let (is_static, _, _) = self.skip_qualifiers();
            if self.is_ident("struct") || self.is_ident("cbuffer") || self.is_ident("technique") {
                return err("struct/cbuffer/technique not supported");
            }
            let ty_name = self.ident()?;
            let Some(ty) = parse_type_name(&ty_name) else {
                return err(format!("unknown type '{ty_name}'"));
            };
            let name = self.ident()?;
            if self.is("(") {
                items.push(Item::Func(self.function(ty, name)?));
            } else {
                let decls = self.var_decls_rest(ty, name)?;
                self.expect(";")?;
                items.push(Item::Global { is_static, decls });
            }
        }
        Ok(items)
    }

    fn function(&mut self, ret: Ty, name: String) -> R<Func> {
        self.expect("(")?;
        let mut params = Vec::new();
        if !self.is(")") {
            loop {
                let (_, out, _) = self.skip_qualifiers();
                let tn = self.ident()?;
                let mut ty = parse_type_name(&tn)
                    .ok_or_else(|| Error::Parse(format!("unknown type '{tn}'")))?;
                let pname = self.ident()?;
                if self.eat("[") {
                    let n = self.array_len()?;
                    self.expect("]")?;
                    ty = Ty::Array(Box::new(ty), n);
                }
                self.skip_semantic();
                if self.eat("=") {
                    // default value: not supported, skip expression
                    self.assignment()?;
                }
                params.push(Param {
                    ty,
                    name: pname,
                    out,
                });
                if !self.eat(",") {
                    break;
                }
            }
        }
        self.expect(")")?;
        self.skip_semantic();
        if self.eat(";") {
            // prototype only
            return Ok(Func {
                ret,
                name,
                params,
                body: Vec::new(),
            });
        }
        let body = self.block()?;
        Ok(Func {
            ret,
            name,
            params,
            body,
        })
    }

    fn array_len(&mut self) -> R<u32> {
        match self.peek() {
            Some(Tok::Int(s)) => {
                let n = s
                    .parse()
                    .map_err(|_| Error::Parse("bad array size".into()))?;
                self.pos += 1;
                Ok(n)
            }
            _ => err("array size must be an integer literal"),
        }
    }

    /// Parse `name [N] [: sem] [= init] {, name ...}` after the type and first name.
    fn var_decls_rest(&mut self, base: Ty, first: String) -> R<Vec<VarDecl>> {
        let mut decls = Vec::new();
        let mut name = first;
        loop {
            let mut ty = base.clone();
            if self.eat("[") {
                let n = self.array_len()?;
                self.expect("]")?;
                ty = Ty::Array(Box::new(ty), n);
            }
            self.skip_semantic();
            let mut init = None;
            if self.eat("=") {
                if self.is_ident("sampler_state") {
                    self.pos += 1;
                    self.skip_balanced("{", "}");
                } else {
                    init = Some(self.init()?);
                }
            }
            decls.push(VarDecl { ty, name, init });
            if !self.eat(",") {
                break;
            }
            name = self.ident()?;
        }
        Ok(decls)
    }

    fn init(&mut self) -> R<Init> {
        if self.eat("{") {
            let mut v = Vec::new();
            while !self.is("}") {
                v.push(self.init()?);
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("}")?;
            Ok(Init::List(v))
        } else {
            Ok(Init::Expr(self.assignment()?))
        }
    }

    fn block(&mut self) -> R<Vec<Stmt>> {
        self.expect("{")?;
        let mut v = Vec::new();
        while !self.eat("}") {
            if self.peek().is_none() {
                return err("unexpected end of input in block");
            }
            v.push(self.stmt()?);
        }
        Ok(v)
    }

    fn is_decl_start(&self) -> bool {
        let mut k = 0;
        while let Some(Tok::Ident(s)) = self.peek_at(k) {
            if matches!(s.as_str(), "static" | "const" | "uniform") {
                k += 1;
                continue;
            }
            return parse_type_name(s).is_some()
                && matches!(self.peek_at(k + 1), Some(Tok::Ident(_)));
        }
        false
    }

    fn stmt(&mut self) -> R<Stmt> {
        if self.is("[") {
            // attributes like [unroll], [loop]
            self.skip_balanced("[", "]");
        }
        if self.eat(";") {
            return Ok(Stmt::Empty);
        }
        if self.is("{") {
            return Ok(Stmt::Block(self.block()?));
        }
        if let Some(Tok::Ident(kw)) = self.peek() {
            match kw.as_str() {
                "if" => {
                    self.pos += 1;
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    let t = self.stmt()?;
                    let e = if self.is_ident("else") {
                        self.pos += 1;
                        Some(Box::new(self.stmt()?))
                    } else {
                        None
                    };
                    return Ok(Stmt::If(c, Box::new(t), e));
                }
                "for" => {
                    self.pos += 1;
                    self.expect("(")?;
                    let init = if self.eat(";") {
                        None
                    } else if self.is_decl_start() {
                        let s = self.decl_stmt()?;
                        Some(Box::new(s))
                    } else {
                        let e = self.expr()?;
                        self.expect(";")?;
                        Some(Box::new(Stmt::Expr(e)))
                    };
                    let cond = if self.is(";") {
                        None
                    } else {
                        Some(self.expr()?)
                    };
                    self.expect(";")?;
                    let step = if self.is(")") {
                        None
                    } else {
                        Some(self.expr()?)
                    };
                    self.expect(")")?;
                    let body = self.stmt()?;
                    return Ok(Stmt::For(init, cond, step, Box::new(body)));
                }
                "while" => {
                    self.pos += 1;
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    return Ok(Stmt::While(c, Box::new(self.stmt()?)));
                }
                "do" => {
                    self.pos += 1;
                    let body = self.stmt()?;
                    if !self.is_ident("while") {
                        return err("expected 'while' after do body");
                    }
                    self.pos += 1;
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    self.expect(";")?;
                    return Ok(Stmt::DoWhile(Box::new(body), c));
                }
                "return" => {
                    self.pos += 1;
                    let e = if self.is(";") {
                        None
                    } else {
                        Some(self.expr()?)
                    };
                    self.expect(";")?;
                    return Ok(Stmt::Return(e));
                }
                "break" => {
                    self.pos += 1;
                    self.expect(";")?;
                    return Ok(Stmt::Break);
                }
                "continue" => {
                    self.pos += 1;
                    self.expect(";")?;
                    return Ok(Stmt::Continue);
                }
                "discard" => {
                    self.pos += 1;
                    self.expect(";")?;
                    return Ok(Stmt::Discard);
                }
                _ => {}
            }
        }
        if self.is_decl_start() {
            return self.decl_stmt();
        }
        let e = self.expr()?;
        self.expect(";")?;
        Ok(Stmt::Expr(e))
    }

    fn decl_stmt(&mut self) -> R<Stmt> {
        self.skip_qualifiers();
        let tn = self.ident()?;
        let ty =
            parse_type_name(&tn).ok_or_else(|| Error::Parse(format!("unknown type '{tn}'")))?;
        let name = self.ident()?;
        let decls = self.var_decls_rest(ty, name)?;
        self.expect(";")?;
        Ok(Stmt::Decl(decls))
    }

    pub fn expr(&mut self) -> R<Expr> {
        let first = self.assignment()?;
        if !self.is(",") {
            return Ok(first);
        }
        let mut v = vec![first];
        while self.eat(",") {
            v.push(self.assignment()?);
        }
        Ok(Expr::Comma(v))
    }

    fn assignment(&mut self) -> R<Expr> {
        let lhs = self.ternary()?;
        for op in [
            "=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>=",
        ] {
            if self.is(op) {
                self.pos += 1;
                let rhs = self.assignment()?;
                let op: &'static str = match op {
                    "=" => "=",
                    "+=" => "+",
                    "-=" => "-",
                    "*=" => "*",
                    "/=" => "/",
                    "%=" => "%",
                    "&=" => "&",
                    "|=" => "|",
                    "^=" => "^",
                    "<<=" => "<<",
                    _ => ">>",
                };
                return Ok(Expr::Assign(op, Box::new(lhs), Box::new(rhs)));
            }
        }
        Ok(lhs)
    }

    fn ternary(&mut self) -> R<Expr> {
        let c = self.binary(0)?;
        if self.eat("?") {
            let a = self.assignment()?;
            self.expect(":")?;
            let b = self.assignment()?;
            return Ok(Expr::Ternary(Box::new(c), Box::new(a), Box::new(b)));
        }
        Ok(c)
    }

    fn binary(&mut self, level: usize) -> R<Expr> {
        const LEVELS: &[&[&str]] = &[
            &["||"],
            &["&&"],
            &["|"],
            &["^"],
            &["&"],
            &["==", "!="],
            &["<", ">", "<=", ">="],
            &["<<", ">>"],
            &["+", "-"],
            &["*", "/", "%"],
        ];
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut lhs = self.binary(level + 1)?;
        'outer: loop {
            for op in LEVELS[level] {
                if self.is(op) {
                    self.pos += 1;
                    let rhs = self.binary(level + 1)?;
                    let op: &'static str = LEVELS[level].iter().find(|o| *o == op).unwrap();
                    lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
                    continue 'outer;
                }
            }
            return Ok(lhs);
        }
    }

    fn unary(&mut self) -> R<Expr> {
        for op in ["-", "+", "!", "~"] {
            if self.is(op) {
                self.pos += 1;
                let e = self.unary()?;
                let op: &'static str = match op {
                    "-" => "-",
                    "+" => "+",
                    "!" => "!",
                    _ => "~",
                };
                return Ok(Expr::Unary(op, Box::new(e)));
            }
        }
        for op in ["++", "--"] {
            if self.is(op) {
                self.pos += 1;
                let e = self.unary()?;
                return Ok(Expr::IncDec(
                    if op == "++" { "++" } else { "--" },
                    Box::new(e),
                ));
            }
        }
        // cast: '(' type ')' unary
        if self.is("(")
            && let Some(Tok::Ident(n)) = self.peek_at(1)
            && let Some(ty) = parse_type_name(n)
            && self.peek_at(2).is_some_and(|t| t.is(")"))
        {
            self.pos += 3;
            let e = self.unary()?;
            return Ok(Expr::Cast(ty, Box::new(e)));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> R<Expr> {
        let mut e = self.primary()?;
        loop {
            if self.eat(".") {
                let m = self.ident()?;
                e = Expr::Member(Box::new(e), m);
            } else if self.eat("[") {
                let i = self.expr()?;
                self.expect("]")?;
                e = Expr::Index(Box::new(e), Box::new(i));
            } else if self.is("++") || self.is("--") {
                let op = if self.is("++") { "++" } else { "--" };
                self.pos += 1;
                e = Expr::IncDec(op, Box::new(e));
            } else {
                return Ok(e);
            }
        }
    }

    fn args(&mut self) -> R<Vec<Expr>> {
        self.expect("(")?;
        let mut v = Vec::new();
        if !self.is(")") {
            loop {
                v.push(self.assignment()?);
                if !self.eat(",") {
                    break;
                }
            }
        }
        self.expect(")")?;
        Ok(v)
    }

    fn primary(&mut self) -> R<Expr> {
        match self.peek().cloned() {
            Some(Tok::Int(s)) => {
                self.pos += 1;
                Ok(Expr::Int(s))
            }
            Some(Tok::Float(s)) => {
                self.pos += 1;
                Ok(Expr::Float(s))
            }
            Some(Tok::Punct("(")) => {
                self.pos += 1;
                let e = self.expr()?;
                self.expect(")")?;
                Ok(e)
            }
            Some(Tok::Ident(name)) => {
                self.pos += 1;
                match name.as_str() {
                    "true" => return Ok(Expr::Bool(true)),
                    "false" => return Ok(Expr::Bool(false)),
                    _ => {}
                }
                if let Some(ty) = parse_type_name(&name)
                    && self.is("(")
                {
                    let a = self.args()?;
                    return Ok(Expr::Construct(ty, a));
                }
                if self.is("(") {
                    let a = self.args()?;
                    return Ok(Expr::Call(name, a));
                }
                Ok(Expr::Ident(name))
            }
            t => err(format!("unexpected token {t:?}")),
        }
    }
}
