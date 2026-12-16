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
use crate::coerce::{compare, equals, is_blank, to_bool, to_number};
use crate::env::Env;
use crate::error::{ErrorKind, FormulaError, Result};
use crate::value::{Fields, Value};

/// How a function name resolves.
#[derive(Debug, Clone)]
pub(crate) enum FnRef {
    Builtin(Builtin),
    /// A host-registered function, called through [`Host`] by its canonical (upper-case) name.
    #[cfg(any(test, feature = "conformance"))]
    Host {
        name: Arc<str>,
        min_args: usize,
    },
}

/// Resolves function names at compile time.
pub(crate) trait Resolver {
    fn resolve(&self, upper_name: &str) -> Option<FnRef>;
}

/// Calls host-registered functions at evaluation time (Rust closures natively, JS functions in
/// the browser). Not stored in the evaluator, so it need not be `Send`.
pub(crate) trait Host {
    #[cfg(any(test, feature = "conformance"))]
    fn call(&self, name: &str, args: &[Value], env: &Env) -> Result<Value>;
}

/// A host with no functions.
pub(crate) struct NoHost;

impl Host for NoHost {
    #[cfg(any(test, feature = "conformance"))]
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
pub(crate) struct Program {
    code: Vec<Instr>,
    consts: Vec<Value>,
    fields: Vec<Arc<str>>,
    funcs: Vec<FnRef>,
}

impl Program {
    pub(crate) fn compile(ast: &Ast, resolver: &dyn Resolver) -> Result<Program> {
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
                    #[cfg(any(test, feature = "conformance"))]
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

    #[cfg(any(test, feature = "conformance"))]
    pub(crate) fn run(&self, fields: &dyn Fields, env: &Env, host: &dyn Host, regexes: &RegexCache) -> Result<Value> {
        self.run_bounded(fields, env, host, regexes, crate::limits::Limits::default())
    }

    pub(crate) fn run_bounded(
        &self,
        fields: &dyn Fields,
        env: &Env,
        _host: &dyn Host,
        regexes: &RegexCache,
        limits: crate::limits::Limits,
    ) -> Result<Value> {
        let mut budget = crate::limits::Budget::new(limits)?;
        self.run_budgeted(fields, env, _host, regexes, &mut budget)
    }

    pub(crate) fn run_budgeted(
        &self,
        fields: &dyn Fields,
        env: &Env,
        _host: &dyn Host,
        regexes: &RegexCache,
        budget: &mut crate::limits::Budget,
    ) -> Result<Value> {
        let mut stack: Vec<Value> = Vec::with_capacity(16);
        let mut pc = 0usize;
        let code = &self.code;
        while pc < code.len() {
            budget.work(1)?;
            match code[pc] {
                Instr::Const(i) => stack.push(self.consts[i as usize].clone()),
                Instr::Field(i) => stack.push(fields.get_bounded(&self.fields[i as usize], budget)?),
                Instr::PushBool(b) => stack.push(Value::Bool(b)),
                Instr::Neg => {
                    let v = pop(&mut stack);
                    if let Value::Money(m) = &v {
                        let minor = m.minor.checked_neg().ok_or_else(FormulaError::overflow)?;
                        stack.push(Value::Money(m.with_minor(minor)));
                    } else {
                        let n = to_number(&v)?;
                        stack.push(Value::Number(if n.is_zero() { Decimal::ZERO } else { -n }));
                    }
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
                    stack.push(binary(op, &l, &r, env, budget)?);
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
                        FnRef::Builtin(b) => b.call_bounded(&stack[at..], env, regexes, budget)?,
                        #[cfg(any(test, feature = "conformance"))]
                        FnRef::Host { name, .. } => _host.call(name, &stack[at..], env)?,
                    };
                    stack.truncate(at);
                    stack.push(result);
                }
            }
            pc += 1;
        }
        let value = stack.pop().unwrap_or(Value::Null);
        match &value {
            Value::Text(text) => budget.output(text.len())?,
            Value::Json(_) => {
                crate::text::to_text(&value, budget)?;
            }
            _ => {}
        }
        Ok(value)
    }
}

fn pop(stack: &mut Vec<Value>) -> Value {
    stack.pop().unwrap_or(Value::Null)
}

fn binary(op: BinOp, l: &Value, r: &Value, env: &Env, budget: &mut crate::limits::Budget) -> Result<Value> {
    if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div)
        && (matches!(l, Value::Money(_)) || matches!(r, Value::Money(_)))
    {
        return crate::money_fns::binary(op, l, r);
    }
    let num = |f: fn(Decimal, Decimal) -> Option<Decimal>| -> Result<Value> {
        let (a, b) = (to_number(l)?, to_number(r)?);
        f(a, b).map(Value::Number).ok_or_else(FormulaError::overflow)
    };
    Ok(match op {
        BinOp::Add => {
            if matches!(l, Value::Text(_)) || matches!(r, Value::Text(_)) {
                let mut s = crate::text::to_text(l, budget)?;
                let right = crate::text::to_text(r, budget)?;
                s.push_str(&right);
                Value::text(s)
            } else {
                num(Decimal::checked_add)?
            }
        }
        BinOp::Sub => num(Decimal::checked_sub)?,
        BinOp::Mul => num(Decimal::checked_mul)?,
        BinOp::Div => Value::Number(crate::decimal::divide(to_number(l)?, to_number(r)?)?),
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
    /// Compile with heap tasks, including all lazy branches, without recursive calls.
    fn expr(&mut self, id: NodeId) -> Result<()> {
        enum Task {
            Expr(NodeId),
            Emit(Instr),
            Jump(Instr, usize),
            Label(usize),
        }
        let mut tasks = vec![Task::Expr(id)];
        let mut labels = Vec::new();
        let mut patches = Vec::new();
        while let Some(task) = tasks.pop() {
            match task {
                Task::Emit(instruction) => self.p.code.push(instruction),
                Task::Jump(instruction, label) => {
                    patches.push((self.p.code.len(), label));
                    self.p.code.push(instruction);
                }
                Task::Label(label) => labels[label] = self.p.code.len() as u32,
                Task::Expr(id) => match self.ast.node(id) {
                    Node::Literal(value) => {
                        let index = self.p.consts.len() as u32;
                        self.p.consts.push(value.clone());
                        tasks.push(Task::Emit(Instr::Const(index)));
                    }
                    Node::Field(name) => {
                        let index = self.p.fields.iter().position(|f| f == name).unwrap_or_else(|| {
                            self.p.fields.push(name.clone());
                            self.p.fields.len() - 1
                        });
                        tasks.push(Task::Emit(Instr::Field(index as u32)));
                    }
                    Node::Unary(op, operand) => {
                        tasks.push(Task::Emit(if *op == UnOp::Neg { Instr::Neg } else { Instr::Not }));
                        tasks.push(Task::Expr(*operand));
                    }
                    Node::Binary(op, left, right) => {
                        if matches!(op, BinOp::And | BinOp::Or) {
                            let end = labels.len();
                            labels.push(0);
                            tasks.push(Task::Label(end));
                            tasks.push(Task::Emit(Instr::ToBool));
                            tasks.push(Task::Expr(*right));
                            tasks.push(Task::Jump(
                                if *op == BinOp::And {
                                    Instr::JumpIfFalseKeep(0)
                                } else {
                                    Instr::JumpIfTrueKeep(0)
                                },
                                end,
                            ));
                            tasks.push(Task::Emit(Instr::ToBool));
                            tasks.push(Task::Expr(*left));
                        } else {
                            tasks.push(Task::Emit(Instr::Bin(*op)));
                            tasks.push(Task::Expr(*right));
                            tasks.push(Task::Expr(*left));
                        }
                    }
                    Node::Call(name, args) => {
                        let function = self
                            .resolver
                            .resolve(&name.to_ascii_uppercase())
                            .ok_or_else(|| FormulaError::new(ErrorKind::UnknownFunction, "Unknown function"))?;
                        match function {
                            FnRef::Builtin(Builtin::If) => {
                                let otherwise = labels.len();
                                labels.push(0);
                                let end = labels.len();
                                labels.push(0);
                                tasks.push(Task::Label(end));
                                tasks.push(Task::Expr(args[2]));
                                tasks.push(Task::Label(otherwise));
                                tasks.push(Task::Jump(Instr::Jump(0), end));
                                tasks.push(Task::Expr(args[1]));
                                tasks.push(Task::Jump(Instr::JumpIfFalsyPop(0), otherwise));
                                tasks.push(Task::Expr(args[0]));
                            }
                            FnRef::Builtin(b @ (Builtin::And | Builtin::Or)) => {
                                let end = labels.len();
                                labels.push(0);
                                tasks.push(Task::Label(end));
                                if args.is_empty() {
                                    tasks.push(Task::Emit(Instr::PushBool(b == Builtin::And)));
                                }
                                for (i, argument) in args.iter().enumerate().rev() {
                                    if i + 1 < args.len() {
                                        tasks.push(Task::Jump(
                                            if b == Builtin::And {
                                                Instr::JumpIfFalseKeep(0)
                                            } else {
                                                Instr::JumpIfTrueKeep(0)
                                            },
                                            end,
                                        ));
                                    }
                                    tasks.push(Task::Emit(Instr::ToBool));
                                    tasks.push(Task::Expr(*argument));
                                }
                            }
                            FnRef::Builtin(Builtin::BlankValue) => {
                                let end = labels.len();
                                labels.push(0);
                                tasks.push(Task::Label(end));
                                tasks.push(Task::Expr(args[1]));
                                tasks.push(Task::Jump(Instr::JumpIfNotBlankKeep(0), end));
                                tasks.push(Task::Expr(args[0]));
                            }
                            function => {
                                let index = self.p.funcs.len() as u32;
                                self.p.funcs.push(function);
                                tasks.push(Task::Emit(Instr::Call {
                                    func: index,
                                    argc: args.len() as u32,
                                }));
                                tasks.extend(args.iter().rev().map(|argument| Task::Expr(*argument)));
                            }
                        }
                    }
                },
            }
        }
        for (at, label) in patches {
            let target = labels[label];
            self.p.code[at] = match self.p.code[at] {
                Instr::JumpIfFalseKeep(_) => Instr::JumpIfFalseKeep(target),
                Instr::JumpIfTrueKeep(_) => Instr::JumpIfTrueKeep(target),
                Instr::JumpIfFalsyPop(_) => Instr::JumpIfFalsyPop(target),
                Instr::JumpIfNotBlankKeep(_) => Instr::JumpIfNotBlankKeep(target),
                Instr::Jump(_) => Instr::Jump(target),
                _ => return Err(FormulaError::new(ErrorKind::Syntax, "Invalid compiler jump")),
            };
        }
        Ok(())
    }
}
