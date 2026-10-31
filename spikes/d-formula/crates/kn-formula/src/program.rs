//! Compilation of an [`Ast`] to a flat instruction list, and the stack machine that runs it.
//!
//! Neither step recurses along a binary-operator chain, so `1 + 1 + … + 1` with 100 000 terms
//! compiles and runs in constant stack (the references recursed once per term). Function names
//! are resolved and arities checked here, so `validate` reports unknown functions and missing
//! arguments (the references only found them when that branch was evaluated).

use std::cmp::Ordering;
use std::sync::Arc;

use rust_decimal::Decimal;

use crate::ast::{Ast, BinOp, Node, NodeId, UnOp};
use crate::builtins::{Builtin, RegexCache};
use crate::coerce::{compare, equals, is_blank, to_bool, to_number, to_text};
use crate::env::Env;
use crate::error::{ErrorKind, FormulaError, Result};
use crate::value::{Fields, Value};

/// How a function name resolves.
#[derive(Debug, Clone)]
pub enum FnRef {
    Builtin(Builtin),
    /// A host-registered function, called through [`Host`] by its canonical (upper-case) name.
    Host {
        name: Arc<str>,
        min_args: usize,
    },
}

/// Resolves function names at compile time.
pub trait Resolver {
    fn resolve(&self, upper_name: &str) -> Option<FnRef>;
}

/// Calls host-registered functions at evaluation time (Rust closures natively, JS functions in
/// the browser). Not stored in the evaluator, so it need not be `Send`.
pub trait Host {
    fn call(&self, name: &str, args: &[Value], env: &Env) -> Result<Value>;
}

/// A host with no functions.
pub struct NoHost;

impl Host for NoHost {
    fn call(&self, name: &str, _args: &[Value], _env: &Env) -> Result<Value> {
        Err(FormulaError::new(
            ErrorKind::UnknownFunction,
            format!("Unknown function: {name}"),
        ))
    }
}

#[derive(Debug, Clone, Copy)]
enum Instr {
    Const(u32),
    Field(u32),
    Neg,
    Not,
    ToBool,
    Bin(BinOp),
    /// Top is a bool: if false jump (keep it), else pop.
    JumpIfFalseKeep(u32),
    /// Top is a bool: if true jump (keep it), else pop.
    JumpIfTrueKeep(u32),
    /// Pop; jump if falsy.
    JumpIfFalsyPop(u32),
    /// Top is a value: if not blank jump (keep it), else pop.
    JumpIfNotBlankKeep(u32),
    Jump(u32),
    PushBool(bool),
    Call {
        func: u32,
        argc: u32,
    },
}

/// A compiled expression. Cheap to share (`Arc`) and evaluate concurrently.
#[derive(Debug)]
pub struct Program {
    code: Vec<Instr>,
    consts: Vec<Value>,
    fields: Vec<Arc<str>>,
    funcs: Vec<FnRef>,
}

impl Program {
    /// Field names read by this program (source order, de-duplicated).
    pub fn fields(&self) -> &[Arc<str>] {
        &self.fields
    }

    pub fn compile(ast: &Ast, resolver: &dyn Resolver) -> Result<Program> {
        // Resolve every call first — including extra arguments the lazy forms never run — so
        // an unknown function or a missing argument anywhere is a compile-time error.
        for n in &ast.nodes {
            if let Node::Call(name, args) = n {
                let upper = name.to_ascii_uppercase();
                match resolver.resolve(&upper) {
                    None => {
                        return Err(FormulaError::new(
                            ErrorKind::UnknownFunction,
                            format!("Unknown function: {name}"),
                        ));
                    }
                    Some(FnRef::Builtin(b)) if args.len() < b.min_args() => {
                        return Err(b.arity_error());
                    }
                    Some(FnRef::Host { min_args, .. }) if args.len() < min_args => {
                        return Err(FormulaError::new(
                            ErrorKind::Arity,
                            format!("{upper} requires {min_args} arguments"),
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
        let mut c = Compiler {
            ast,
            resolver,
            p: Program {
                code: Vec::new(),
                consts: Vec::new(),
                fields: Vec::new(),
                funcs: Vec::new(),
            },
        };
        c.expr(ast.root)?;
        Ok(c.p)
    }

    pub fn run(
        &self,
        fields: &dyn Fields,
        env: &Env,
        host: &dyn Host,
        regexes: &RegexCache,
    ) -> Result<Value> {
        let mut stack: Vec<Value> = Vec::with_capacity(16);
        let mut pc = 0usize;
        let code = &self.code;
        while pc < code.len() {
            match code[pc] {
                Instr::Const(i) => stack.push(self.consts[i as usize].clone()),
                Instr::Field(i) => stack.push(fields.get(&self.fields[i as usize])?),
                Instr::PushBool(b) => stack.push(Value::Bool(b)),
                Instr::Neg => {
                    let v = pop(&mut stack);
                    let n = to_number(&v)?;
                    stack.push(Value::Number(if n.is_zero() { Decimal::ZERO } else { -n }));
                }
                Instr::Not => {
                    let v = pop(&mut stack);
                    stack.push(Value::Bool(!to_bool(&v)));
                }
                Instr::ToBool => {
                    let v = pop(&mut stack);
                    stack.push(Value::Bool(to_bool(&v)));
                }
                Instr::Bin(op) => {
                    let r = pop(&mut stack);
                    let l = pop(&mut stack);
                    stack.push(binary(op, &l, &r, env)?);
                }
                Instr::JumpIfFalseKeep(t) => {
                    if matches!(stack.last(), Some(Value::Bool(false))) {
                        pc = t as usize;
                        continue;
                    }
                    stack.pop();
                }
                Instr::JumpIfTrueKeep(t) => {
                    if matches!(stack.last(), Some(Value::Bool(true))) {
                        pc = t as usize;
                        continue;
                    }
                    stack.pop();
                }
                Instr::JumpIfFalsyPop(t) => {
                    let v = pop(&mut stack);
                    if !to_bool(&v) {
                        pc = t as usize;
                        continue;
                    }
                }
                Instr::JumpIfNotBlankKeep(t) => {
                    if stack.last().is_some_and(|v| !is_blank(v)) {
                        pc = t as usize;
                        continue;
                    }
                    stack.pop();
                }
                Instr::Jump(t) => {
                    pc = t as usize;
                    continue;
                }
                Instr::Call { func, argc } => {
                    let at = stack.len() - argc as usize;
                    let result = match &self.funcs[func as usize] {
                        FnRef::Builtin(b) => b.call(&stack[at..], env, regexes)?,
                        FnRef::Host { name, .. } => host.call(name, &stack[at..], env)?,
                    };
                    stack.truncate(at);
                    stack.push(result);
                }
            }
            pc += 1;
        }
        Ok(stack.pop().unwrap_or(Value::Null))
    }
}

fn pop(stack: &mut Vec<Value>) -> Value {
    stack.pop().unwrap_or(Value::Null)
}

fn binary(op: BinOp, l: &Value, r: &Value, env: &Env) -> Result<Value> {
    let num = |f: fn(Decimal, Decimal) -> Option<Decimal>| -> Result<Value> {
        let (a, b) = (to_number(l)?, to_number(r)?);
        f(a, b)
            .map(Value::Number)
            .ok_or_else(FormulaError::overflow)
    };
    Ok(match op {
        BinOp::Add => {
            if matches!(l, Value::Text(_)) || matches!(r, Value::Text(_)) {
                let mut s = to_text(l);
                s.push_str(&to_text(r));
                Value::text(s)
            } else {
                num(Decimal::checked_add)?
            }
        }
        BinOp::Sub => num(Decimal::checked_sub)?,
        BinOp::Mul => num(Decimal::checked_mul)?,
        BinOp::Div => {
            let (a, b) = (to_number(l)?, to_number(r)?);
            if b.is_zero() {
                return Err(FormulaError::new(
                    ErrorKind::DivisionByZero,
                    "Division by zero",
                ));
            }
            Value::Number(a.checked_div(b).ok_or_else(FormulaError::overflow)?)
        }
        BinOp::Gt => Value::Bool(compare(l, r, env)? == Ordering::Greater),
        BinOp::Lt => Value::Bool(compare(l, r, env)? == Ordering::Less),
        BinOp::Ge => Value::Bool(compare(l, r, env)? != Ordering::Less),
        BinOp::Le => Value::Bool(compare(l, r, env)? != Ordering::Greater),
        BinOp::Eq | BinOp::EqEq => Value::Bool(equals(l, r, env)),
        BinOp::Ne | BinOp::LtGt => Value::Bool(!equals(l, r, env)),
        // Only reached through evaluate of a raw And/Or without short-circuit; not emitted.
        BinOp::And => Value::Bool(to_bool(l) && to_bool(r)),
        BinOp::Or => Value::Bool(to_bool(l) || to_bool(r)),
    })
}

struct Compiler<'a> {
    ast: &'a Ast,
    resolver: &'a dyn Resolver,
    p: Program,
}

impl Compiler<'_> {
    fn emit(&mut self, i: Instr) -> usize {
        self.p.code.push(i);
        self.p.code.len() - 1
    }

    fn here(&self) -> u32 {
        self.p.code.len() as u32
    }

    fn patch(&mut self, at: usize) {
        let t = self.here();
        self.p.code[at] = match self.p.code[at] {
            Instr::JumpIfFalseKeep(_) => Instr::JumpIfFalseKeep(t),
            Instr::JumpIfTrueKeep(_) => Instr::JumpIfTrueKeep(t),
            Instr::JumpIfFalsyPop(_) => Instr::JumpIfFalsyPop(t),
            Instr::JumpIfNotBlankKeep(_) => Instr::JumpIfNotBlankKeep(t),
            Instr::Jump(_) => Instr::Jump(t),
            other => other,
        };
    }

    /// Compiles `id`. Walks the left spine of binary operators iteratively; recursion happens
    /// only into right operands, unary operands and call arguments, whose depth the parser bounds.
    fn expr(&mut self, id: NodeId) -> Result<()> {
        let mut spine: Vec<NodeId> = Vec::new();
        let mut cur = id;
        while let Node::Binary(_, l, _) = self.ast.node(cur) {
            spine.push(cur);
            cur = *l;
        }
        self.leaf(cur)?;
        while let Some(n) = spine.pop() {
            let Node::Binary(op, _, r) = self.ast.node(n) else {
                unreachable!("spine holds binaries")
            };
            let (op, r) = (*op, *r);
            match op {
                BinOp::And | BinOp::Or => {
                    // D-02: short-circuit. Both references evaluated the right side first, so
                    // `x != 0 && 10 / x > 1` threw on x = 0.
                    self.emit(Instr::ToBool);
                    let j = self.emit(if op == BinOp::And {
                        Instr::JumpIfFalseKeep(0)
                    } else {
                        Instr::JumpIfTrueKeep(0)
                    });
                    self.expr(r)?;
                    self.emit(Instr::ToBool);
                    self.patch(j);
                }
                _ => {
                    self.expr(r)?;
                    self.emit(Instr::Bin(op));
                }
            }
        }
        Ok(())
    }

    fn leaf(&mut self, id: NodeId) -> Result<()> {
        match self.ast.node(id) {
            Node::Literal(v) => {
                self.p.consts.push(v.clone());
                let i = (self.p.consts.len() - 1) as u32;
                self.emit(Instr::Const(i));
            }
            Node::Field(name) => {
                let i = match self.p.fields.iter().position(|f| f == name) {
                    Some(i) => i,
                    None => {
                        self.p.fields.push(name.clone());
                        self.p.fields.len() - 1
                    }
                };
                self.emit(Instr::Field(i as u32));
            }
            Node::Unary(op, o) => {
                let (op, o) = (*op, *o);
                self.expr(o)?;
                self.emit(if op == UnOp::Neg {
                    Instr::Neg
                } else {
                    Instr::Not
                });
            }
            Node::Call(name, args) => {
                let args = args.clone();
                self.call(name, &args)?;
            }
            Node::Binary(..) => self.expr(id)?,
        }
        Ok(())
    }

    fn call(&mut self, name: &str, args: &[NodeId]) -> Result<()> {
        let upper = name.to_ascii_uppercase();
        let f = self.resolver.resolve(&upper).ok_or_else(|| {
            FormulaError::new(
                ErrorKind::UnknownFunction,
                format!("Unknown function: {name}"),
            )
        })?;
        match &f {
            FnRef::Builtin(b) if args.len() < b.min_args() => return Err(b.arity_error()),
            FnRef::Host { min_args, .. } if args.len() < *min_args => {
                return Err(FormulaError::new(
                    ErrorKind::Arity,
                    format!("{upper} requires {min_args} arguments"),
                ));
            }
            _ => {}
        }
        match f {
            FnRef::Builtin(Builtin::If) => {
                self.expr(args[0])?;
                let j_else = self.emit(Instr::JumpIfFalsyPop(0));
                self.expr(args[1])?;
                let j_end = self.emit(Instr::Jump(0));
                self.patch(j_else);
                self.expr(args[2])?;
                self.patch(j_end);
            }
            FnRef::Builtin(b @ (Builtin::And | Builtin::Or)) => {
                if args.is_empty() {
                    self.emit(Instr::PushBool(b == Builtin::And));
                    return Ok(());
                }
                let mut jumps = Vec::new();
                for (i, a) in args.iter().enumerate() {
                    self.expr(*a)?;
                    self.emit(Instr::ToBool);
                    if i + 1 < args.len() {
                        jumps.push(self.emit(if b == Builtin::And {
                            Instr::JumpIfFalseKeep(0)
                        } else {
                            Instr::JumpIfTrueKeep(0)
                        }));
                    }
                }
                for j in jumps {
                    self.patch(j);
                }
            }
            FnRef::Builtin(Builtin::BlankValue) => {
                self.expr(args[0])?;
                let j = self.emit(Instr::JumpIfNotBlankKeep(0));
                self.expr(args[1])?;
                self.patch(j);
            }
            f => {
                for a in args {
                    self.expr(*a)?;
                }
                self.p.funcs.push(f);
                let func = (self.p.funcs.len() - 1) as u32;
                self.emit(Instr::Call {
                    func,
                    argc: args.len() as u32,
                });
            }
        }
        Ok(())
    }
}
