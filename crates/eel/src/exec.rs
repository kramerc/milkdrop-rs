//! Tree-walking interpreter.
//!
//! The original JIT passed values around as *pointers* to doubles: a variable reference was
//! the variable's address and was only dereferenced by the consuming operation. That is
//! observable. In `x + (x = 5)` the left operand reads the new value, and `megabuf(i) = v` /
//! `(c ? a : b) = v` / `min(a, b) = v` assign through the returned storage. [`Ref`] models those
//! pointers.

use crate::node::{BinOp, Fn1, Node};
use crate::num::{self, CLOSE_FACTOR, bool_f, fist32, sanitize, truthy};
use crate::{GMEM_SIZE, Globals, LOOP_MAX, RAM_BLOCKS, RAM_ITEMS_PER_BLOCK, Ram};

#[derive(Debug, Clone, Copy)]
pub(crate) enum Ref {
    Var(u32),
    Reg(u8),
    Mem(u32),
    GMem(u32),
    /// A temporary. Writes to it are discarded.
    Val(f64),
}

pub(crate) struct Exec<'a> {
    pub vars: &'a mut [f64],
    pub ram: &'a mut Ram,
    pub g: &'a mut Globals,
}

impl Exec<'_> {
    #[inline]
    fn read(&self, r: Ref) -> f64 {
        match r {
            Ref::Var(i) => self.vars[i as usize],
            Ref::Reg(i) => self.g.regs[i as usize],
            Ref::Mem(i) => self.ram.get(i),
            Ref::GMem(i) => self.g.gmem_get(i),
            Ref::Val(v) => v,
        }
    }

    #[inline]
    fn write(&mut self, r: Ref, v: f64) -> Ref {
        match r {
            Ref::Var(i) => self.vars[i as usize] = v,
            Ref::Reg(i) => self.g.regs[i as usize] = v,
            Ref::Mem(i) => self.ram.set(i, v),
            Ref::GMem(i) => self.g.gmem_set(i, v),
            Ref::Val(_) => return Ref::Val(v),
        }
        r
    }

    #[inline]
    pub(crate) fn eval(&mut self, n: &Node) -> f64 {
        let r = self.eval_ref(n);
        self.read(r)
    }

    pub(crate) fn eval_ref(&mut self, n: &Node) -> Ref {
        match n {
            Node::Const(v) => Ref::Val(*v),
            Node::Var(i) => Ref::Var(*i),
            Node::Reg(i) => Ref::Reg(*i),
            Node::Mem(idx) => {
                let w = fist32(self.eval(idx) + CLOSE_FACTOR);
                if w >= 0 && (w as usize) < RAM_BLOCKS * RAM_ITEMS_PER_BLOCK {
                    Ref::Mem(w as u32)
                } else {
                    Ref::Val(0.0)
                }
            }
            Node::GMem(idx) => {
                let w = fist32(self.eval(idx) + CLOSE_FACTOR) as u32;
                Ref::GMem(w & (GMEM_SIZE as u32 - 1))
            }
            Node::Neg(a) => Ref::Val(-self.eval(a)),
            Node::Plus(a) => self.eval_ref(a),
            Node::Bin(op, a, b) => {
                let ra = self.eval_ref(a);
                let rb = self.eval_ref(b);
                Ref::Val(binop(*op, self.read(ra), self.read(rb)))
            }
            Node::Seq(a, b) => {
                self.eval_ref(a);
                self.eval_ref(b)
            }
            Node::Seq3(abc) => {
                self.eval_ref(&abc[0]);
                self.eval_ref(&abc[1]);
                self.eval_ref(&abc[2])
            }
            Node::If(cab) => {
                if truthy(self.eval(&cab[0])) {
                    self.eval_ref(&cab[1])
                } else {
                    self.eval_ref(&cab[2])
                }
            }
            Node::And(a, b) => {
                let r = truthy(self.eval(a)) && truthy(self.eval(b));
                Ref::Val(bool_f(r))
            }
            Node::Or(a, b) => {
                let r = truthy(self.eval(a)) || truthy(self.eval(b));
                Ref::Val(bool_f(r))
            }
            Node::Loop(count, body) => {
                let rc = self.eval_ref(count);
                let n = fist32(self.read(rc));
                if n < 1 {
                    return rc;
                }
                let n = n.min(LOOP_MAX);
                let mut last = rc;
                for _ in 0..n {
                    last = self.eval_ref(body);
                }
                last
            }
            Node::While(body) => {
                let mut v = 0.0;
                for _ in 0..LOOP_MAX {
                    v = self.eval(body);
                    if !truthy(v) {
                        break;
                    }
                }
                Ref::Val(v)
            }
            Node::Not(a) => Ref::Val(bool_f(!truthy(self.eval(a)))),
            Node::Assign(a, b) => {
                let ra = self.eval_ref(a);
                let rb = self.eval_ref(b);
                let v = sanitize(self.read(rb));
                self.write(ra, v);
                rb
            }
            Node::OpAssign(op, a, b) => {
                let ra = self.eval_ref(a);
                let rb = self.eval_ref(b);
                let v = binop(*op, self.read(ra), self.read(rb));
                self.write(ra, v)
            }
            Node::Min(a, b) => {
                let ra = self.eval_ref(a);
                let rb = self.eval_ref(b);
                // `fld a; fcomp b`: C0 set when a < b or unordered -> return a.
                if !(self.read(ra) >= self.read(rb)) {
                    ra
                } else {
                    rb
                }
            }
            Node::Max(a, b) => {
                let ra = self.eval_ref(a);
                let rb = self.eval_ref(b);
                if !(self.read(ra) >= self.read(rb)) {
                    rb
                } else {
                    ra
                }
            }
            Node::Sign(a) => {
                let ra = self.eval_ref(a);
                match num::sign(self.read(ra)) {
                    Some(s) => Ref::Val(s),
                    None => ra,
                }
            }
            Node::Call1(f, a) => Ref::Val(call1(*f, self.eval(a))),
            Node::Rand(a) => {
                let x = self.eval(a);
                Ref::Val(self.g.rng.eel_rand(x))
            }
            // MilkDrop never calls NSEEL_VM_freeRAMIfCodeRequested, so freembuf has no effect.
            Node::FreeMem(a) => self.eval_ref(a),
            Node::MemCpy(args) => {
                let rd = self.eval_ref(&args[0]);
                let rs = self.eval_ref(&args[1]);
                let rl = self.eval_ref(&args[2]);
                let (d, s, l) = (self.read(rd), self.read(rs), self.read(rl));
                self.ram.memcpy(d, s, l);
                rd
            }
            Node::MemSet(args) => {
                let rd = self.eval_ref(&args[0]);
                let rv = self.eval_ref(&args[1]);
                let rl = self.eval_ref(&args[2]);
                let (d, v, l) = (self.read(rd), self.read(rv), self.read(rl));
                self.ram.memset(d, v, l);
                rd
            }
        }
    }
}

#[inline]
fn binop(op: BinOp, a: f64, b: f64) -> f64 {
    match op {
        BinOp::Add => a + b,
        BinOp::Sub => a - b,
        BinOp::Mul => a * b,
        BinOp::Div => a / b,
        BinOp::Mod => num::eel_mod(a, b),
        BinOp::BitOr => num::eel_or(a, b),
        BinOp::BitAnd => num::eel_and(a, b),
        BinOp::Pow => a.powf(b),
        BinOp::Atan2 => a.atan2(b),
        BinOp::Sigmoid => num::sigmoid(a, b),
        BinOp::Band => bool_f(a.abs() > CLOSE_FACTOR && b.abs() > CLOSE_FACTOR),
        BinOp::Bor => bool_f(a.abs() > CLOSE_FACTOR || b.abs() > CLOSE_FACTOR),
        // C0 semantics: unordered comparisons (NaN) set C0.
        BinOp::Equal => bool_f(!((a - b).abs() >= CLOSE_FACTOR)),
        BinOp::NotEqual => bool_f((a - b).abs() >= CLOSE_FACTOR),
        BinOp::Below => bool_f(!(a >= b)),
        BinOp::Above => bool_f(!(b >= a)),
        BinOp::BelowEq => bool_f(!(b < a) && !a.is_nan() && !b.is_nan()),
        BinOp::AboveEq => bool_f(!(a < b) && !a.is_nan() && !b.is_nan()),
    }
}

#[inline]
fn call1(f: Fn1, x: f64) -> f64 {
    match f {
        Fn1::Sin => x.sin(),
        Fn1::Cos => x.cos(),
        Fn1::Tan => x.tan(),
        Fn1::Asin => x.asin(),
        Fn1::Acos => x.acos(),
        Fn1::Atan => x.atan(),
        Fn1::Sqr => x * x,
        Fn1::Sqrt => x.abs().sqrt(),
        Fn1::Exp => x.exp(),
        Fn1::Log => x.ln(),
        Fn1::Log10 => x.log10(),
        Fn1::Abs => x.abs(),
        Fn1::Floor => x.floor(),
        Fn1::Ceil => x.ceil(),
        Fn1::Invsqrt => num::invsqrt(x),
    }
}
