//! Compiled expression tree.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    /// `%` after preprocessing (`_mod`): integer modulo.
    Mod,
    /// Grammar `|`: 64-bit integer or.
    BitOr,
    /// Grammar `&`: 64-bit integer and.
    BitAnd,
    Pow,
    Atan2,
    Sigmoid,
    /// `band(a, b)`: logical and, evaluating both sides.
    Band,
    /// `bor(a, b)`: logical or, evaluating both sides.
    Bor,
    Equal,
    NotEqual,
    Below,
    Above,
    BelowEq,
    AboveEq,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fn1 {
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Sqr,
    Sqrt,
    Exp,
    Log,
    Log10,
    Abs,
    Floor,
    Ceil,
    Invsqrt,
}

#[derive(Debug, Clone)]
pub(crate) enum Node {
    Const(f64),
    Var(u32),
    Reg(u8),
    Mem(Box<Node>),
    GMem(Box<Node>),
    Neg(Box<Node>),
    /// Unary plus: passes its operand (and its storage) through.
    Plus(Box<Node>),
    Bin(BinOp, Box<Node>, Box<Node>),
    /// `exec2` / grammar `%`: evaluate both, yield the second.
    Seq(Box<Node>, Box<Node>),
    /// `exec3`: evaluate all three, yield the third.
    Seq3(Box<[Node; 3]>),
    If(Box<[Node; 3]>),
    And(Box<Node>, Box<Node>),
    Or(Box<Node>, Box<Node>),
    Loop(Box<Node>, Box<Node>),
    While(Box<Node>),
    Not(Box<Node>),
    Assign(Box<Node>, Box<Node>),
    /// `a op= b`; only Add/Sub/Mul/Div/Mod/BitOr/BitAnd/Pow are produced.
    OpAssign(BinOp, Box<Node>, Box<Node>),
    Min(Box<Node>, Box<Node>),
    Max(Box<Node>, Box<Node>),
    Sign(Box<Node>),
    Call1(Fn1, Box<Node>),
    Rand(Box<Node>),
    FreeMem(Box<Node>),
    MemCpy(Box<[Node; 3]>),
    MemSet(Box<[Node; 3]>),
}
