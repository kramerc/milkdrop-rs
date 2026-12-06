//! Lexer and parser for preprocessed EEL segments.
//!
//! After preprocessing, the remaining grammar is small (it mirrors the original yacc grammar):
//!
//! ```text
//! stmt    := IDENT '=' expr | expr
//! expr    := and ('|' and)*
//! and     := add ('&' add)*
//! add     := mul (('+' | '-') mul)*
//! mul     := unary (('*' | '/' | '%') unary)*     // '%' here means sequencing (exec2)
//! unary   := '-' unary | '+' unary | primary
//! primary := NUMBER | IDENT | '(' stmt ')' | FUNC '(' stmt (',' stmt)* ')'
//! ```
//!
//! Function arity is fixed. A function name used with the wrong number of arguments, or without
//! parentheses, is a compile error, as in the original.

use crate::Vm;
use crate::node::{BinOp, Fn1, Node};

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Ch(u8),
    End,
}

struct Lexer<'a> {
    s: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn next(&mut self) -> Result<Tok, String> {
        let s = self.s;
        while self.pos < s.len() && s[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
        let Some(&c) = s.get(self.pos) else {
            return Ok(Tok::End);
        };
        let start = self.pos;
        if c == b'0' && matches!(s.get(start + 1), Some(b'x' | b'X')) {
            self.pos += 2;
            let mut v: u64 = 0;
            while let Some(d) = s.get(self.pos).and_then(|&b| (b as char).to_digit(16)) {
                v = v.wrapping_mul(16).wrapping_add(d as u64);
                self.pos += 1;
            }
            return Ok(Tok::Num(v as f64));
        }
        if c.is_ascii_digit() || (c == b'.' && s.get(start + 1).is_some_and(u8::is_ascii_digit)) {
            while s.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
            if s.get(self.pos) == Some(&b'.') {
                self.pos += 1;
                while s.get(self.pos).is_some_and(u8::is_ascii_digit) {
                    self.pos += 1;
                }
            }
            let text = std::str::from_utf8(&s[start..self.pos]).unwrap();
            let text = text.strip_suffix('.').unwrap_or(text);
            return text
                .parse::<f64>()
                .map(Tok::Num)
                .map_err(|_| format!("bad number '{text}'"));
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            while s
                .get(self.pos)
                .is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_')
            {
                self.pos += 1;
            }
            let text = std::str::from_utf8(&s[start..self.pos]).unwrap();
            return Ok(Tok::Ident(text.to_owned()));
        }
        if b"+-*/%&|()=,".contains(&c) {
            self.pos += 1;
            return Ok(Tok::Ch(c));
        }
        Err(format!("unexpected character '{}'", c as char))
    }
}

enum Name {
    Var(u32),
    Reg(u8),
    Func(&'static str, usize),
}

/// Built-in functions: (name, arity). Lookup is case-insensitive.
const FUNCS: &[(&str, usize)] = &[
    ("_if", 3),
    ("_and", 2),
    ("_or", 2),
    ("loop", 2),
    ("while", 1),
    ("_not", 1),
    ("_equal", 2),
    ("_noteq", 2),
    ("_below", 2),
    ("_above", 2),
    ("_beleq", 2),
    ("_aboeq", 2),
    ("_set", 2),
    ("_mod", 2),
    ("_mulop", 2),
    ("_divop", 2),
    ("_orop", 2),
    ("_andop", 2),
    ("_addop", 2),
    ("_subop", 2),
    ("_modop", 2),
    ("sin", 1),
    ("cos", 1),
    ("tan", 1),
    ("asin", 1),
    ("acos", 1),
    ("atan", 1),
    ("atan2", 2),
    ("sqr", 1),
    ("sqrt", 1),
    ("pow", 2),
    ("_powop", 2),
    ("exp", 1),
    ("log", 1),
    ("log10", 1),
    ("abs", 1),
    ("min", 2),
    ("max", 2),
    ("sign", 1),
    ("rand", 1),
    ("floor", 1),
    ("ceil", 1),
    ("invsqrt", 1),
    ("sigmoid", 2),
    ("band", 2),
    ("bor", 2),
    ("exec2", 2),
    ("exec3", 3),
    ("_mem", 1),
    ("_gmem", 1),
    ("freembuf", 1),
    ("memcpy", 3),
    ("memset", 3),
];

fn alias(name: &str) -> &str {
    const ALIASES: &[(&str, &str)] = &[
        ("if", "_if"),
        ("bnot", "_not"),
        ("assign", "_set"),
        ("equal", "_equal"),
        ("below", "_below"),
        ("above", "_above"),
        ("megabuf", "_mem"),
        ("gmegabuf", "_gmem"),
        ("int", "floor"),
    ];
    ALIASES
        .iter()
        .find(|(a, _)| a.eq_ignore_ascii_case(name))
        .map_or(name, |(_, b)| b)
}

pub(crate) struct Parser<'a, 'v> {
    lex: Lexer<'a>,
    tok: Tok,
    peek: Option<Tok>,
    vm: &'v mut Vm,
}

type PResult = Result<Node, String>;

impl<'a, 'v> Parser<'a, 'v> {
    pub(crate) fn parse_segment(src: &'a [u8], vm: &'v mut Vm) -> PResult {
        let mut lex = Lexer { s: src, pos: 0 };
        let tok = lex.next()?;
        let mut p = Parser {
            lex,
            tok,
            peek: None,
            vm,
        };
        let node = p.stmt()?;
        if p.tok != Tok::End {
            return Err(format!("unexpected {:?}", p.tok));
        }
        Ok(node)
    }

    fn bump(&mut self) -> Result<(), String> {
        self.tok = match self.peek.take() {
            Some(t) => t,
            None => self.lex.next()?,
        };
        Ok(())
    }

    fn peek(&mut self) -> Result<&Tok, String> {
        if self.peek.is_none() {
            self.peek = Some(self.lex.next()?);
        }
        Ok(self.peek.as_ref().unwrap())
    }

    fn expect(&mut self, c: u8) -> Result<(), String> {
        if self.tok == Tok::Ch(c) {
            self.bump()
        } else {
            Err(format!("expected '{}', found {:?}", c as char, self.tok))
        }
    }

    fn resolve(&mut self, name: &str) -> Name {
        let b = name.as_bytes();
        if b.len() == 5
            && b[..3].eq_ignore_ascii_case(b"reg")
            && b[3].is_ascii_digit()
            && b[4].is_ascii_digit()
        {
            return Name::Reg((b[3] - b'0') * 10 + (b[4] - b'0'));
        }
        if let Some(v) = self.vm.lookup(name) {
            return Name::Var(v);
        }
        let n = alias(name);
        if let Some(&(f, arity)) = FUNCS.iter().find(|(f, _)| f.eq_ignore_ascii_case(n)) {
            return Name::Func(f, arity);
        }
        Name::Var(self.vm.var(name).0)
    }

    fn stmt(&mut self) -> PResult {
        if let Tok::Ident(name) = self.tok.clone()
            && *self.peek()? == Tok::Ch(b'=')
        {
            let target = match self.resolve(&name) {
                Name::Var(v) => Node::Var(v),
                Name::Reg(r) => Node::Reg(r),
                Name::Func(..) => return Err(format!("cannot assign to function '{name}'")),
            };
            self.bump()?; // ident
            self.bump()?; // '='
            let value = self.expr()?;
            return Ok(Node::Assign(Box::new(target), Box::new(value)));
        }
        self.expr()
    }

    fn expr(&mut self) -> PResult {
        let mut lhs = self.and()?;
        while self.tok == Tok::Ch(b'|') {
            self.bump()?;
            let rhs = self.and()?;
            lhs = Node::Bin(BinOp::BitOr, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn and(&mut self) -> PResult {
        let mut lhs = self.add()?;
        while self.tok == Tok::Ch(b'&') {
            self.bump()?;
            let rhs = self.add()?;
            lhs = Node::Bin(BinOp::BitAnd, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn add(&mut self) -> PResult {
        let mut lhs = self.mul()?;
        loop {
            let op = match self.tok {
                Tok::Ch(b'+') => BinOp::Add,
                Tok::Ch(b'-') => BinOp::Sub,
                _ => return Ok(lhs),
            };
            self.bump()?;
            let rhs = self.mul()?;
            lhs = Node::Bin(op, Box::new(lhs), Box::new(rhs));
        }
    }

    fn mul(&mut self) -> PResult {
        let mut lhs = self.unary()?;
        loop {
            match self.tok {
                Tok::Ch(b'*') => {
                    self.bump()?;
                    let rhs = self.unary()?;
                    lhs = Node::Bin(BinOp::Mul, Box::new(lhs), Box::new(rhs));
                }
                Tok::Ch(b'/') => {
                    self.bump()?;
                    let rhs = self.unary()?;
                    lhs = Node::Bin(BinOp::Div, Box::new(lhs), Box::new(rhs));
                }
                Tok::Ch(b'%') => {
                    self.bump()?;
                    let rhs = self.unary()?;
                    lhs = Node::Seq(Box::new(lhs), Box::new(rhs));
                }
                _ => return Ok(lhs),
            }
        }
    }

    fn unary(&mut self) -> PResult {
        match self.tok {
            Tok::Ch(b'-') => {
                self.bump()?;
                Ok(Node::Neg(Box::new(self.unary()?)))
            }
            Tok::Ch(b'+') => {
                self.bump()?;
                Ok(Node::Plus(Box::new(self.unary()?)))
            }
            _ => self.primary(),
        }
    }

    fn primary(&mut self) -> PResult {
        match std::mem::replace(&mut self.tok, Tok::End) {
            Tok::Num(v) => {
                self.bump()?;
                Ok(Node::Const(v))
            }
            Tok::Ch(b'(') => {
                self.bump()?;
                let n = self.stmt()?;
                self.expect(b')')?;
                Ok(n)
            }
            Tok::Ident(name) => {
                self.bump()?;
                match self.resolve(&name) {
                    Name::Var(v) => Ok(Node::Var(v)),
                    Name::Reg(r) => Ok(Node::Reg(r)),
                    Name::Func(f, arity) => {
                        self.expect(b'(')?;
                        let mut args = Vec::with_capacity(arity);
                        for i in 0..arity {
                            if i > 0 {
                                self.expect(b',')?;
                            }
                            args.push(self.stmt()?);
                        }
                        self.expect(b')')?;
                        Ok(build_call(f, args))
                    }
                }
            }
            t => Err(format!("unexpected {t:?}")),
        }
    }
}

fn build_call(name: &str, args: Vec<Node>) -> Node {
    let mut it = args.into_iter();
    let mut a = || Box::new(it.next().unwrap());
    let bin = |op, a: Box<Node>, b: Box<Node>| Node::Bin(op, a, b);
    let call1 = |f, a| Node::Call1(f, a);
    match name {
        "_if" => Node::If(Box::new([*a(), *a(), *a()])),
        "_and" => Node::And(a(), a()),
        "_or" => Node::Or(a(), a()),
        "loop" => Node::Loop(a(), a()),
        "while" => Node::While(a()),
        "_not" => Node::Not(a()),
        "_equal" => bin(BinOp::Equal, a(), a()),
        "_noteq" => bin(BinOp::NotEqual, a(), a()),
        "_below" => bin(BinOp::Below, a(), a()),
        "_above" => bin(BinOp::Above, a(), a()),
        "_beleq" => bin(BinOp::BelowEq, a(), a()),
        "_aboeq" => bin(BinOp::AboveEq, a(), a()),
        "_set" => Node::Assign(a(), a()),
        "_mod" => bin(BinOp::Mod, a(), a()),
        "_mulop" => Node::OpAssign(BinOp::Mul, a(), a()),
        "_divop" => Node::OpAssign(BinOp::Div, a(), a()),
        "_orop" => Node::OpAssign(BinOp::BitOr, a(), a()),
        "_andop" => Node::OpAssign(BinOp::BitAnd, a(), a()),
        "_addop" => Node::OpAssign(BinOp::Add, a(), a()),
        "_subop" => Node::OpAssign(BinOp::Sub, a(), a()),
        "_modop" => Node::OpAssign(BinOp::Mod, a(), a()),
        "_powop" => Node::OpAssign(BinOp::Pow, a(), a()),
        "sin" => call1(Fn1::Sin, a()),
        "cos" => call1(Fn1::Cos, a()),
        "tan" => call1(Fn1::Tan, a()),
        "asin" => call1(Fn1::Asin, a()),
        "acos" => call1(Fn1::Acos, a()),
        "atan" => call1(Fn1::Atan, a()),
        "atan2" => bin(BinOp::Atan2, a(), a()),
        "sqr" => call1(Fn1::Sqr, a()),
        "sqrt" => call1(Fn1::Sqrt, a()),
        "pow" => bin(BinOp::Pow, a(), a()),
        "exp" => call1(Fn1::Exp, a()),
        "log" => call1(Fn1::Log, a()),
        "log10" => call1(Fn1::Log10, a()),
        "abs" => call1(Fn1::Abs, a()),
        "min" => Node::Min(a(), a()),
        "max" => Node::Max(a(), a()),
        "sign" => Node::Sign(a()),
        "rand" => Node::Rand(a()),
        "floor" => call1(Fn1::Floor, a()),
        "ceil" => call1(Fn1::Ceil, a()),
        "invsqrt" => call1(Fn1::Invsqrt, a()),
        "sigmoid" => bin(BinOp::Sigmoid, a(), a()),
        "band" => bin(BinOp::Band, a(), a()),
        "bor" => bin(BinOp::Bor, a(), a()),
        "exec2" => Node::Seq(a(), a()),
        "exec3" => Node::Seq3(Box::new([*a(), *a(), *a()])),
        "_mem" => Node::Mem(a()),
        "_gmem" => Node::GMem(a()),
        "freembuf" => Node::FreeMem(a()),
        "memcpy" => Node::MemCpy(Box::new([*a(), *a(), *a()])),
        "memset" => Node::MemSet(Box::new([*a(), *a(), *a()])),
        _ => unreachable!("unknown builtin {name}"),
    }
}
