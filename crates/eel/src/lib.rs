//! NS-EEL2, the expression language used by MilkDrop preset equations, in safe Rust.
//!
//! This is a port of the semantics of the NS-EEL2 library shipped with MilkDrop 2 (Cockos /
//! Nullsoft), including the quirks presets depend on:
//!
//! - every value is an `f64`; a value is true when `|x| >= 0.00001` (NaN is false);
//! - `=` stores denormals, infinities and NaN as `0`; compound assignments do not;
//! - `%` is unsigned 32-bit integer modulo on absolute values, and `x % 0 == 0`;
//! - `&`/`|` are 64-bit integer operations; all float→int conversions truncate;
//! - `loop`/`while` are capped at 1,048,576 iterations;
//! - `reg00`..`reg99`, `gmegabuf` and the `rand()` generator are shared by every VM (see
//!   [`Globals`]); `megabuf` is per VM.
//!
//! ```
//! use eel::{Globals, Vm};
//! let mut g = Globals::default();
//! let mut vm = Vm::new();
//! let zoom = vm.var("zoom");
//! let prog = vm.compile("zoom = 1 + 0.1*sin(time); q1 = zoom > 1 ? 1 : -1;").unwrap();
//! vm.run(&prog, &mut g);
//! assert!((vm.get(zoom) - 1.0).abs() < 1e-9);
//! ```

// Negated float comparisons are deliberate throughout: they reproduce x87 `fcomp`/C0 behaviour,
// where unordered (NaN) comparisons take the "less than" path.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

mod exec;
mod mt;
mod node;
pub mod num;
mod parse;
pub mod preprocess;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

pub use mt::Mt19937;

use node::Node;

/// Maximum iterations for `loop` and `while` (`NSEEL_LOOPFUNC_SUPPORT_MAXLEN`).
pub const LOOP_MAX: i32 = 1_048_576;
/// Number of `megabuf` blocks per VM (`NSEEL_RAM_BLOCKS`).
pub const RAM_BLOCKS: usize = 128;
/// Entries per `megabuf` block (`NSEEL_RAM_ITEMSPERBLOCK`).
pub const RAM_ITEMS_PER_BLOCK: usize = 65_536;
/// Size of the shared `gmegabuf` (`NSEEL_SHARED_GRAM_SIZE`).
pub const GMEM_SIZE: usize = 1 << 20;
/// Variable names are compared on their first 16 characters, case-insensitively.
pub const MAX_VAR_NAME_LEN: usize = 16;

/// State shared by all VMs: `reg00`..`reg99`, `gmegabuf`, and the `rand()` generator.
///
/// In the original these were process globals; here they are passed explicitly to
/// [`Vm::run`].
pub struct Globals {
    pub regs: [f64; 100],
    gmem: Option<Box<[f64]>>,
    pub rng: Mt19937,
}

impl Default for Globals {
    fn default() -> Self {
        Self {
            regs: [0.0; 100],
            gmem: None,
            rng: Mt19937::default(),
        }
    }
}

impl Globals {
    #[inline]
    fn gmem_get(&self, i: u32) -> f64 {
        self.gmem.as_ref().map_or(0.0, |m| m[i as usize])
    }

    #[inline]
    fn gmem_set(&mut self, i: u32, v: f64) {
        self.gmem
            .get_or_insert_with(|| vec![0.0; GMEM_SIZE].into_boxed_slice())[i as usize] = v;
    }

    /// Read `gmegabuf[i]` (index wraps like the original).
    pub fn gmegabuf(&self, i: usize) -> f64 {
        self.gmem_get((i & (GMEM_SIZE - 1)) as u32)
    }
}

/// Per-VM `megabuf`: lazily allocated, zero-filled blocks.
#[derive(Default)]
pub(crate) struct Ram {
    blocks: Vec<Option<Box<[f64]>>>,
}

impl Ram {
    const LIMIT: usize = RAM_BLOCKS * RAM_ITEMS_PER_BLOCK;

    #[inline]
    fn get(&self, i: u32) -> f64 {
        let (b, o) = (
            i as usize / RAM_ITEMS_PER_BLOCK,
            i as usize % RAM_ITEMS_PER_BLOCK,
        );
        match self.blocks.get(b) {
            Some(Some(block)) => block[o],
            _ => 0.0,
        }
    }

    #[inline]
    fn block_mut(&mut self, b: usize) -> &mut [f64] {
        if self.blocks.len() <= b {
            self.blocks.resize_with(b + 1, || None);
        }
        self.blocks[b].get_or_insert_with(|| vec![0.0; RAM_ITEMS_PER_BLOCK].into_boxed_slice())
    }

    #[inline]
    fn set(&mut self, i: u32, v: f64) {
        let (b, o) = (
            i as usize / RAM_ITEMS_PER_BLOCK,
            i as usize % RAM_ITEMS_PER_BLOCK,
        );
        self.block_mut(b)[o] = v;
    }

    fn memcpy(&mut self, dest: f64, src: f64, len: f64) {
        let mut d = num::fist32(dest + 0.0001) as i64;
        let mut s = num::fist32(src + 0.0001) as i64;
        let mut len = num::fist32(len + 0.0001) as i64;
        if s < 0 {
            len += s;
            d -= s;
            s = 0;
        }
        if d < 0 {
            len += d;
            s -= d;
            d = 0;
        }
        let limit = Self::LIMIT as i64;
        if len <= 0 || d >= limit || s >= limit {
            return;
        }
        let len = len.min(limit - d).min(limit - s) as usize;
        let tmp: Vec<f64> = (0..len)
            .map(|k| self.get((s as usize + k) as u32))
            .collect();
        for (k, v) in tmp.into_iter().enumerate() {
            self.set((d as usize + k) as u32, v);
        }
    }

    fn memset(&mut self, dest: f64, v: f64, len: f64) {
        let mut offs = num::fist32(dest + 0.0001) as i64;
        let mut len = num::fist32(len + 0.0001) as i64;
        if offs < 0 {
            len += offs;
            offs = 0;
        }
        let limit = Self::LIMIT as i64;
        if offs >= limit {
            return;
        }
        len = len.min(limit - offs);
        for k in 0..len.max(0) {
            self.set((offs + k) as u32, v);
        }
    }
}

/// Handle to a variable in a [`Vm`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Var(pub(crate) u32);

/// A compile error. As in the original, an error in any statement fails the whole program.
#[derive(Debug, Clone, thiserror::Error)]
#[error("statement {statement}: {message} (near '{near}')")]
pub struct CompileError {
    /// 1-based index of the `;`-separated statement that failed.
    pub statement: usize,
    pub message: String,
    pub near: String,
}

/// A compiled program, bound to the [`Vm`] it was compiled for.
#[derive(Debug, Clone, Default)]
pub struct Program {
    statements: Vec<Node>,
    vm_id: u64,
}

impl Program {
    /// True if the source contained no statements (the original returned a null handle).
    pub fn is_empty(&self) -> bool {
        self.statements.is_empty()
    }
}

static NEXT_VM_ID: AtomicU64 = AtomicU64::new(1);

/// A variable namespace plus its own `megabuf` (`NSEEL_VMCTX`).
pub struct Vm {
    id: u64,
    vars: Vec<f64>,
    names: Vec<String>,
    index: HashMap<String, u32>,
    ram: Ram,
}

impl Default for Vm {
    fn default() -> Self {
        Self::new()
    }
}

fn canonical(name: &str) -> String {
    name.bytes()
        .take(MAX_VAR_NAME_LEN)
        .map(|b| b.to_ascii_lowercase() as char)
        .collect()
}

impl Vm {
    pub fn new() -> Self {
        Self {
            id: NEXT_VM_ID.fetch_add(1, Ordering::Relaxed),
            vars: Vec::new(),
            names: Vec::new(),
            index: HashMap::new(),
            ram: Ram::default(),
        }
    }

    /// Get or create a variable (`NSEEL_VM_regvar`).
    pub fn var(&mut self, name: &str) -> Var {
        let key = canonical(name);
        if let Some(&i) = self.index.get(&key) {
            return Var(i);
        }
        let i = self.vars.len() as u32;
        self.vars.push(0.0);
        self.names.push(key.clone());
        self.index.insert(key, i);
        Var(i)
    }

    /// Look up an existing variable without creating it.
    pub fn lookup(&self, name: &str) -> Option<u32> {
        self.index.get(&canonical(name)).copied()
    }

    #[inline]
    pub fn get(&self, v: Var) -> f64 {
        self.vars[v.0 as usize]
    }

    #[inline]
    pub fn set(&mut self, v: Var, value: f64) {
        self.vars[v.0 as usize] = value;
    }

    /// Iterate over all variables as (canonical name, value) (`NSEEL_VM_enumallvars`).
    pub fn vars(&self) -> impl Iterator<Item = (&str, f64)> {
        self.names
            .iter()
            .map(String::as_str)
            .zip(self.vars.iter().copied())
    }

    /// Set every variable to zero (handles stay valid).
    pub fn zero_vars(&mut self) {
        self.vars.fill(0.0);
    }

    /// Discard this VM's `megabuf` contents.
    pub fn clear_megabuf(&mut self) {
        self.ram = Ram::default();
    }

    /// Read `megabuf[i]`.
    pub fn megabuf(&self, i: usize) -> f64 {
        if i < Ram::LIMIT {
            self.ram.get(i as u32)
        } else {
            0.0
        }
    }

    /// Compile `src` (`NSEEL_code_compile`). Variables referenced by the code are created in
    /// this VM even if compilation fails, as in the original.
    pub fn compile(&mut self, src: &str) -> Result<Program, CompileError> {
        let pre = preprocess::preprocess(src.as_bytes());
        let mut statements = Vec::new();
        for (n, seg) in pre.split(|&c| c == b';').enumerate() {
            if seg.iter().all(|c| c.is_ascii_whitespace()) {
                continue;
            }
            match parse::Parser::parse_segment(seg, self) {
                Ok(node) => statements.push(node),
                Err(message) => {
                    let near = String::from_utf8_lossy(&seg[..seg.len().min(40)])
                        .trim()
                        .to_owned();
                    return Err(CompileError {
                        statement: n + 1,
                        message,
                        near,
                    });
                }
            }
        }
        Ok(Program {
            statements,
            vm_id: self.id,
        })
    }

    /// Execute a program compiled for this VM (`NSEEL_code_execute`).
    ///
    /// # Panics
    /// If `prog` was compiled for a different VM.
    pub fn run(&mut self, prog: &Program, globals: &mut Globals) {
        if prog.statements.is_empty() {
            return;
        }
        assert_eq!(
            prog.vm_id, self.id,
            "program was compiled for a different Vm"
        );
        let mut ex = exec::Exec {
            vars: &mut self.vars,
            ram: &mut self.ram,
            g: globals,
        };
        for s in &prog.statements {
            ex.eval_ref(s);
        }
    }
}
