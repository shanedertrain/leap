//! Deterministic, 100% offline formula-column parser and evaluator (GPL-3.0-or-later).
//!
//! No eval/shell/network/unsafe code. Formulas are parsed into a typed AST and
//! evaluated against an explicit column-value environment. Missing values
//! propagate through arithmetic and logical operations; cyclic formula columns
//! are rejected at build time.

use std::collections::{HashMap, HashSet};

/// A single formula value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    Number(f64),
    Bool(bool),
    Missing,
}

impl Value {
    pub fn is_missing(&self) -> bool {
        matches!(self, Value::Missing)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FormulaError {
    #[error("parse error at byte {pos}: {message}")]
    Parse { pos: usize, message: String },
    #[error("unknown column: {0}")]
    UnknownColumn(String),
    #[error("unknown function: {0}")]
    UnknownFunction(String),
    #[error("arity error for {function}: expected {expected}, got {got}")]
    Arity {
        function: String,
        expected: String,
        got: usize,
    },
    #[error("type error: {0}")]
    Type(String),
    #[error("cyclic formula columns: {0}")]
    Cycle(String),
    #[error("unknown formula column: {0}")]
    UnknownFormula(String),
}

// ---------------------------------------------------------------------------
// AST
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Expr {
    Number(f64),
    BoolLit(bool),
    Column(String),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum UnOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

fn collect_columns(expr: &Expr, out: &mut Vec<String>) {
    match expr {
        Expr::Number(_) | Expr::BoolLit(_) => {}
        Expr::Column(name) => out.push(name.clone()),
        Expr::Unary(_, e) => collect_columns(e, out),
        Expr::Binary(_, a, b) => {
            collect_columns(a, out);
            collect_columns(b, out);
        }
        Expr::Call(_, args) => {
            for a in args {
                collect_columns(a, out);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tokenizer
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Str(String),
    LParen,
    RParen,
    Comma,
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Bang,
}

struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Lexer {
            src: src.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek2(&self) -> Option<u8> {
        self.src.get(self.pos + 1).copied()
    }

    fn next_token(&mut self) -> Result<Option<(Tok, usize)>, FormulaError> {
        loop {
            match self.peek() {
                Some(b) if b.is_ascii_whitespace() => self.pos += 1,
                Some(_) => break,
                None => return Ok(None),
            }
        }
        let start = self.pos;
        let Some(c) = self.peek() else {
            return Ok(None);
        };
        let tok = match c {
            b'0'..=b'9' | b'.' => {
                let begin = self.pos;
                while let Some(c) = self.peek() {
                    if c.is_ascii_digit() || c == b'.' {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                let text = std::str::from_utf8(&self.src[begin..self.pos])
                    .map_err(|_| FormulaError::Parse {
                        pos: begin,
                        message: "invalid number".into(),
                    })?;
                let value: f64 = text.parse().map_err(|_| FormulaError::Parse {
                    pos: begin,
                    message: format!("invalid number '{text}'"),
                })?;
                Tok::Num(value)
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let begin = self.pos;
                while let Some(c) = self.peek() {
                    if c.is_ascii_alphanumeric() || c == b'_' {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                let text = std::str::from_utf8(&self.src[begin..self.pos])
                    .map_err(|_| FormulaError::Parse {
                        pos: begin,
                        message: "invalid identifier".into(),
                    })?;
                Tok::Ident(text.to_string())
            }
            b'"' | b'\'' => {
                let quote = c;
                self.pos += 1;
                let begin = self.pos;
                let mut s = String::new();
                while let Some(c) = self.peek() {
                    if c == b'\\' {
                        self.pos += 1;
                        match self.peek() {
                            Some(b'n') => {
                                s.push('\n');
                                self.pos += 1;
                            }
                            Some(b't') => {
                                s.push('\t');
                                self.pos += 1;
                            }
                            Some(b'"') => {
                                s.push('"');
                                self.pos += 1;
                            }
                            Some(b'\'') => {
                                s.push('\'');
                                self.pos += 1;
                            }
                            Some(b'\\') => {
                                s.push('\\');
                                self.pos += 1;
                            }
                            Some(_) => {
                                return Err(FormulaError::Parse {
                                    pos: self.pos,
                                    message: "invalid escape sequence".into(),
                                })
                            }
                            None => {
                                return Err(FormulaError::Parse {
                                    pos: begin,
                                    message: "unterminated string".into(),
                                })
                            }
                        }
                    } else if c == quote {
                        self.pos += 1;
                        let _ = begin;
                        return Ok(Some((Tok::Str(s), start)));
                    } else {
                        s.push(c as char);
                        self.pos += 1;
                    }
                }
                return Err(FormulaError::Parse {
                    pos: begin,
                    message: "unterminated string".into(),
                });
            }
            b'(' => {
                self.pos += 1;
                Tok::LParen
            }
            b')' => {
                self.pos += 1;
                Tok::RParen
            }
            b',' => {
                self.pos += 1;
                Tok::Comma
            }
            b'+' => {
                self.pos += 1;
                Tok::Plus
            }
            b'-' => {
                self.pos += 1;
                Tok::Minus
            }
            b'*' => {
                self.pos += 1;
                Tok::Star
            }
            b'/' => {
                self.pos += 1;
                Tok::Slash
            }
            b'^' => {
                self.pos += 1;
                Tok::Caret
            }
            b'=' => {
                if self.peek2() == Some(b'=') {
                    self.pos += 2;
                    Tok::EqEq
                } else {
                    return Err(FormulaError::Parse {
                        pos: start,
                        message: "expected '=='".into(),
                    });
                }
            }
            b'!' => {
                if self.peek2() == Some(b'=') {
                    self.pos += 2;
                    Tok::NotEq
                } else {
                    self.pos += 1;
                    Tok::Bang
                }
            }
            b'<' => {
                if self.peek2() == Some(b'=') {
                    self.pos += 2;
                    Tok::Le
                } else {
                    self.pos += 1;
                    Tok::Lt
                }
            }
            b'>' => {
                if self.peek2() == Some(b'=') {
                    self.pos += 2;
                    Tok::Ge
                } else {
                    self.pos += 1;
                    Tok::Gt
                }
            }
            b'&' => {
                if self.peek2() == Some(b'&') {
                    self.pos += 2;
                    Tok::AndAnd
                } else {
                    return Err(FormulaError::Parse {
                        pos: start,
                        message: "expected '&&'".into(),
                    });
                }
            }
            b'|' => {
                if self.peek2() == Some(b'|') {
                    self.pos += 2;
                    Tok::OrOr
                } else {
                    return Err(FormulaError::Parse {
                        pos: start,
                        message: "expected '||'".into(),
                    });
                }
            }
            _ => {
                return Err(FormulaError::Parse {
                    pos: start,
                    message: format!("unexpected character '{}'", c as char),
                })
            }
        };
        Ok(Some((tok, start)))
    }
}

// ---------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------

struct Parser {
    tokens: Vec<(Tok, usize)>,
    pos: usize,
}

impl Parser {
    fn new(src: &str) -> Result<Parser, FormulaError> {
        let mut lexer = Lexer::new(src);
        let mut tokens = Vec::new();
        while let Some((tok, pos)) = lexer.next_token()? {
            tokens.push((tok, pos));
        }
        Ok(Parser { tokens, pos: 0 })
    }

    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos).map(|(t, _)| t)
    }

    fn peek_pos(&self) -> usize {
        self.tokens.get(self.pos).map(|(_, p)| *p).unwrap_or(usize::MAX)
    }

    fn next(&mut self) -> Result<Tok, FormulaError> {
        let Some((tok, _)) = self.tokens.get(self.pos).cloned() else {
            return Err(FormulaError::Parse {
                pos: self.peek_pos(),
                message: "unexpected end of formula".into(),
            });
        };
        self.pos += 1;
        Ok(tok)
    }

    fn expect(&mut self, tok: &Tok, what: &str) -> Result<(), FormulaError> {
        let pos = self.peek_pos();
        match self.peek() {
            Some(t) if t == tok => {
                self.pos += 1;
                Ok(())
            }
            _ => Err(FormulaError::Parse {
                pos,
                message: format!("expected {what}"),
            }),
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, FormulaError> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, FormulaError> {
        let mut left = self.parse_and()?;
        while matches!(self.peek(), Some(Tok::OrOr)) {
            self.pos += 1;
            let right = self.parse_and()?;
            left = Expr::Binary(BinOp::Or, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, FormulaError> {
        let mut left = self.parse_equality()?;
        while matches!(self.peek(), Some(Tok::AndAnd)) {
            self.pos += 1;
            let right = self.parse_equality()?;
            left = Expr::Binary(BinOp::And, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, FormulaError> {
        let mut left = self.parse_comparison()?;
        loop {
            match self.peek() {
                Some(Tok::EqEq) => {
                    self.pos += 1;
                    let right = self.parse_comparison()?;
                    left = Expr::Binary(BinOp::Eq, Box::new(left), Box::new(right));
                }
                Some(Tok::NotEq) => {
                    self.pos += 1;
                    let right = self.parse_comparison()?;
                    left = Expr::Binary(BinOp::Ne, Box::new(left), Box::new(right));
                }
                _ => return Ok(left),
            }
        }
    }

    fn parse_comparison(&mut self) -> Result<Expr, FormulaError> {
        let mut left = self.parse_additive()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Lt) => BinOp::Lt,
                Some(Tok::Le) => BinOp::Le,
                Some(Tok::Gt) => BinOp::Gt,
                Some(Tok::Ge) => BinOp::Ge,
                _ => return Ok(left),
            };
            self.pos += 1;
            let right = self.parse_additive()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
    }

    fn parse_additive(&mut self) -> Result<Expr, FormulaError> {
        let mut left = self.parse_multiplicative()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Plus) => BinOp::Add,
                Some(Tok::Minus) => BinOp::Sub,
                _ => return Ok(left),
            };
            self.pos += 1;
            let right = self.parse_multiplicative()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, FormulaError> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Star) => BinOp::Mul,
                Some(Tok::Slash) => BinOp::Div,
                _ => return Ok(left),
            };
            self.pos += 1;
            let right = self.parse_unary()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
    }

    fn parse_unary(&mut self) -> Result<Expr, FormulaError> {
        match self.peek() {
            Some(Tok::Minus) => {
                self.pos += 1;
                let operand = self.parse_unary()?;
                Ok(Expr::Unary(UnOp::Neg, Box::new(operand)))
            }
            Some(Tok::Bang) => {
                self.pos += 1;
                let operand = self.parse_unary()?;
                Ok(Expr::Unary(UnOp::Not, Box::new(operand)))
            }
            _ => self.parse_power(),
        }
    }

    fn parse_power(&mut self) -> Result<Expr, FormulaError> {
        let base = self.parse_primary()?;
        if matches!(self.peek(), Some(Tok::Caret)) {
            self.pos += 1;
            let exp = self.parse_unary()?;
            Ok(Expr::Binary(BinOp::Pow, Box::new(base), Box::new(exp)))
        } else {
            Ok(base)
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, FormulaError> {
        let pos = self.peek_pos();
        match self.next()? {
            Tok::Num(n) => Ok(Expr::Number(n)),
            Tok::Ident(name) => {
                if name == "true" {
                    return Ok(Expr::BoolLit(true));
                }
                if name == "false" {
                    return Ok(Expr::BoolLit(false));
                }
                if matches!(self.peek(), Some(Tok::LParen)) {
                    self.pos += 1; // consume '('
                    // Special form: col("name")
                    if name == "col" {
                        let str_tok = self.next()?;
                        match str_tok {
                            Tok::Str(s) => {
                                self.expect(&Tok::RParen, "')'")?;
                                Ok(Expr::Column(s))
                            }
                            _ => Err(FormulaError::Parse {
                                pos,
                                message: "col(\"name\") requires a string argument".into(),
                            }),
                        }
                    } else {
                        let mut args = Vec::new();
                        if !matches!(self.peek(), Some(Tok::RParen)) {
                            loop {
                                args.push(self.parse_or()?);
                                match self.peek() {
                                    Some(Tok::Comma) => {
                                        self.pos += 1;
                                    }
                                    _ => break,
                                }
                            }
                        }
                        self.expect(&Tok::RParen, "')'")?;
                        Ok(Expr::Call(name, args))
                    }
                } else {
                    Ok(Expr::Column(name))
                }
            }
            Tok::Str(_) => Err(FormulaError::Parse {
                pos,
                message: "unexpected string literal".into(),
            }),
            Tok::LParen => {
                let inner = self.parse_or()?;
                self.expect(&Tok::RParen, "')'")?;
                Ok(inner)
            }
            other => Err(FormulaError::Parse {
                pos,
                message: format!("unexpected token {other:?}"),
            }),
        }
    }

    fn finish(&mut self) -> Result<Expr, FormulaError> {
        let expr = self.parse_expr()?;
        if self.pos < self.tokens.len() {
            let pos = self.peek_pos();
            return Err(FormulaError::Parse {
                pos,
                message: "unexpected trailing tokens".into(),
            });
        }
        Ok(expr)
    }
}

pub(crate) fn parse_formula(src: &str) -> Result<Expr, FormulaError> {
    let mut parser = Parser::new(src)?;
    if parser.tokens.is_empty() {
        return Err(FormulaError::Parse {
            pos: 0,
            message: "empty formula".into(),
        });
    }
    parser.finish()
}

// --------------------------------------------------------------------------
// Evaluator
// ---------------------------------------------------------------------------

fn eval_binary(op: &BinOp, l: Value, r: Value) -> Result<Value, FormulaError> {
    match op {
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Pow => {
            if l.is_missing() || r.is_missing() {
                return Ok(Value::Missing);
            }
            let (Value::Number(a), Value::Number(b)) = (l, r) else {
                return Err(FormulaError::Type("arithmetic requires numbers".into()));
            };
            let result = match op {
                BinOp::Add => a + b,
                BinOp::Sub => a - b,
                BinOp::Mul => a * b,
                BinOp::Div => {
                    if b == 0.0 {
                        // Clean division-by-zero: propagate as Missing.
                        return Ok(Value::Missing);
                    }
                    a / b
                }
                BinOp::Pow => a.powf(b),
                _ => unreachable!(),
            };
            Ok(Value::Number(result))
        }
        BinOp::Eq | BinOp::Ne => {
            if l.is_missing() || r.is_missing() {
                return Ok(Value::Missing);
            }
            let eq = match (l, r) {
                (Value::Number(a), Value::Number(b)) => a == b,
                (Value::Bool(a), Value::Bool(b)) => a == b,
                _ => false,
            };
            Ok(Value::Bool(if *op == BinOp::Eq { eq } else { !eq }))
        }
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            if l.is_missing() || r.is_missing() {
                return Ok(Value::Missing);
            }
            let (Value::Number(a), Value::Number(b)) = (l, r) else {
                return Err(FormulaError::Type("comparison requires numbers".into()));
            };
            if a.is_nan() || b.is_nan() {
                return Ok(Value::Missing);
            }
            let result = match op {
                BinOp::Lt => a < b,
                BinOp::Le => a <= b,
                BinOp::Gt => a > b,
                BinOp::Ge => a >= b,
                _ => unreachable!(),
            };
            Ok(Value::Bool(result))
        }
        BinOp::And | BinOp::Or => unreachable!("handled lazily"),
    }
}

// ---------------------------------------------------------------------------
// Formula set (dependency graph + evaluation)
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct ParsedFormula {
    #[allow(dead_code)]
    src: String,
    expr: Expr,
    dependencies: Vec<String>,
}

/// A set of named formula columns with cycle detection.
///
/// Formula columns reference other columns (data columns or other formula
/// columns). Data columns are supplied per-evaluation via `env`.
#[derive(Debug)]
pub struct FormulaSet {
    formulas: HashMap<String, ParsedFormula>,
}

impl FormulaSet {
    /// Build a set of formulas, rejecting cycles (direct or indirect).
    pub fn build(defs: &[(String, String)]) -> Result<FormulaSet, FormulaError> {
        let mut formulas = HashMap::new();
        for (name, src) in defs {
            if formulas.contains_key(name) {
                return Err(FormulaError::Type(format!("duplicate formula column '{name}'")));
            }
            let expr = parse_formula(src)?;
            let mut deps = Vec::new();
            collect_columns(&expr, &mut deps);
            deps.sort();
            deps.dedup();
            formulas.insert(
                name.clone(),
                ParsedFormula {
                    src: src.clone(),
                    expr,
                    dependencies: deps,
                },
            );
        }

        // Cycle detection over formula-to-formula edges (iterative DFS with an
        // explicit stack to avoid recursion blowups on deep graphs).
        #[derive(Clone, Copy, PartialEq)]
        enum Mark {
            Visiting,
            Done,
        }
        let mut marks: HashMap<String, Mark> = HashMap::new();

        for name in formulas.keys().cloned().collect::<Vec<_>>() {
            if marks.get(&name).copied() == Some(Mark::Done) {
                continue;
            }
            let mut dfs_stack: Vec<(String, usize)> = vec![(name.clone(), 0)];
            marks.insert(name.clone(), Mark::Visiting);
            while let Some((node, idx)) = dfs_stack.last().cloned() {
                let deps = formulas[&node].dependencies.clone();
                if idx < deps.len() {
                    let dep = deps[idx].clone();
                    if let Some((_, i)) = dfs_stack.last_mut() {
                        *i += 1;
                    }
                    if !formulas.contains_key(&dep) {
                        continue; // data column, not part of the graph
                    }
                    match marks.get(&dep).copied() {
                        Some(Mark::Done) => continue,
                        Some(Mark::Visiting) => {
                            // Collect the cycle path from dep onward.
                            let mut path: Vec<String> =
                                dfs_stack.iter().map(|(n, _)| n.clone()).collect();
                            if let Some(pos) = path.iter().position(|n| n == &dep) {
                                let mut cycle: Vec<String> = path.split_off(pos);
                                cycle.push(dep.clone());
                                return Err(FormulaError::Cycle(cycle.join(" -> ")));
                            }
                            return Err(FormulaError::Cycle(dep));
                        }
                        None => {
                            marks.insert(dep.clone(), Mark::Visiting);
                            dfs_stack.push((dep.clone(), 0));
                        }
                    }
                } else {
                    let node = node.clone();
                    dfs_stack.pop();
                    marks.insert(node, Mark::Done);
                }
            }
        }

        Ok(FormulaSet { formulas })
    }

    /// Names of the formula columns.
    pub fn formula_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.formulas.keys().map(|s| s.as_str()).collect();
        names.sort();
        names
    }

    /// Names of data (non-formula) columns every formula depends on.
    pub fn required_data_columns(&self) -> Vec<&str> {
        let mut out = HashSet::new();
        for f in self.formulas.values() {
            for d in &f.dependencies {
                if !self.formulas.contains_key(d) {
                    out.insert(d.as_str());
                }
            }
        }
        let mut v: Vec<&str> = out.into_iter().collect();
        v.sort();
        v
    }

    /// Evaluate a formula column against a data-column environment.
    ///
    /// `env` maps data column names to their values for the current row.
    /// Formula columns may reference other formula columns; those are
    /// evaluated recursively. Missing data columns are treated as
    /// `Value::Missing` for formula columns that reference them.
    pub fn evaluate(
        &self,
        name: &str,
        env: &HashMap<String, Value>,
    ) -> Result<Value, FormulaError> {
        if !self.formulas.contains_key(name) {
            return Err(FormulaError::UnknownFormula(name.to_string()));
        }
        let mut visiting = HashSet::new();
        self.eval_column_recursive(name, env, &mut visiting)
    }

    fn eval_expr(
        &self,
        expr: &Expr,
        env: &HashMap<String, Value>,
        visiting: &mut HashSet<String>,
    ) -> Result<Value, FormulaError> {
        match expr {
            Expr::Number(n) => Ok(Value::Number(*n)),
            Expr::BoolLit(b) => Ok(Value::Bool(*b)),
            Expr::Column(name) => self.eval_column_recursive(name, env, visiting),
            Expr::Unary(op, operand) => {
                let v = self.eval_expr(operand, env, visiting)?;
                match op {
                    UnOp::Neg => match v {
                        Value::Missing => Ok(Value::Missing),
                        Value::Number(n) => Ok(Value::Number(-n)),
                        Value::Bool(_) => Err(FormulaError::Type("cannot negate a boolean".into())),
                    },
                    UnOp::Not => match v {
                        Value::Missing => Ok(Value::Missing),
                        Value::Bool(b) => Ok(Value::Bool(!b)),
                        Value::Number(_) => Err(FormulaError::Type("cannot apply ! to a number".into())),
                    },
                }
            }
            Expr::Binary(op, a, b) => match op {
                BinOp::And => {
                    let l = self.eval_expr(a, env, visiting)?;
                    let l_bool = match l {
                        Value::Missing => None,
                        Value::Bool(b) => Some(b),
                        Value::Number(_) => {
                            return Err(FormulaError::Type("&& requires boolean operands".into()))
                        }
                    };
                    if l_bool == Some(false) {
                        return Ok(Value::Bool(false));
                    }
                    let r = self.eval_expr(b, env, visiting)?;
                    let r_bool = match r {
                        Value::Missing => None,
                        Value::Bool(b) => Some(b),
                        Value::Number(_) => {
                            return Err(FormulaError::Type("&& requires boolean operands".into()))
                        }
                    };
                    Ok(match (l_bool, r_bool) {
                        (Some(false), _) | (_, Some(false)) => Value::Bool(false),
                        (Some(true), Some(true)) => Value::Bool(true),
                        _ => Value::Missing,
                    })
                }
                BinOp::Or => {
                    let l = self.eval_expr(a, env, visiting)?;
                    let l_bool = match l {
                        Value::Missing => None,
                        Value::Bool(b) => Some(b),
                        Value::Number(_) => {
                            return Err(FormulaError::Type("|| requires boolean operands".into()))
                        }
                    };
                    if l_bool == Some(true) {
                        return Ok(Value::Bool(true));
                    }
                    let r = self.eval_expr(b, env, visiting)?;
                    let r_bool = match r {
                        Value::Missing => None,
                        Value::Bool(b) => Some(b),
                        Value::Number(_) => {
                            return Err(FormulaError::Type("|| requires boolean operands".into()))
                        }
                    };
                    Ok(match (l_bool, r_bool) {
                        (Some(true), _) | (_, Some(true)) => Value::Bool(true),
                        (Some(false), Some(false)) => Value::Bool(false),
                        _ => Value::Missing,
                    })
                }
                _ => {
                    let l = self.eval_expr(a, env, visiting)?;
                    let r = self.eval_expr(b, env, visiting)?;
                    eval_binary(op, l, r)
                }
            },
            Expr::Call(name, args) => self.eval_call(name, args, env, visiting),
        }
    }

    fn eval_call(
        &self,
        name: &str,
        args: &[Expr],
        env: &HashMap<String, Value>,
        visiting: &mut HashSet<String>,
    ) -> Result<Value, FormulaError> {
        let arity = |expected: &str| FormulaError::Arity {
            function: name.to_string(),
            expected: expected.to_string(),
            got: args.len(),
        };

        if name == "if" {
            if args.len() != 3 {
                return Err(arity("3"));
            }
            let cond = self.eval_expr(&args[0], env, visiting)?;
            return match cond {
                Value::Missing => Ok(Value::Missing),
                Value::Bool(true) => self.eval_expr(&args[1], env, visiting),
                Value::Bool(false) => self.eval_expr(&args[2], env, visiting),
                Value::Number(_) => Err(FormulaError::Type("if() requires a boolean condition".into())),
            };
        }
        if name == "is_missing" {
            if args.len() != 1 {
                return Err(arity("1"));
            }
            let v = self.eval_expr(&args[0], env, visiting)?;
            return Ok(Value::Bool(v.is_missing()));
        }
        if name == "col" {
            return Err(FormulaError::UnknownFunction(name.to_string()));
        }

        if name == "ln" || name == "log10" || name == "exp" || name == "sqrt"
            || name == "abs" || name == "sin" || name == "cos"
        {
            if args.len() != 1 {
                return Err(arity("1"));
            }
            let v = self.eval_expr(&args[0], env, visiting)?;
            if v.is_missing() {
                return Ok(Value::Missing);
            }
            let Value::Number(n) = v else {
                return Err(FormulaError::Type(format!("{name}() requires a number")));
            };
            let result = match name {
                "ln" => n.ln(),
                "log10" => n.log10(),
                "exp" => n.exp(),
                "sqrt" => n.sqrt(),
                "abs" => n.abs(),
                "sin" => n.sin(),
                "cos" => n.cos(),
                _ => unreachable!(),
            };
            return Ok(Value::Number(result));
        }
        if name == "pow" {
            if args.len() != 2 {
                return Err(arity("2"));
            }
            let a = self.eval_expr(&args[0], env, visiting)?;
            let b = self.eval_expr(&args[1], env, visiting)?;
            if a.is_missing() || b.is_missing() {
                return Ok(Value::Missing);
            }
            let (Value::Number(a), Value::Number(b)) = (a, b) else {
                return Err(FormulaError::Type("pow() requires numbers".into()));
            };
            return Ok(Value::Number(a.powf(b)));
        }
        if name == "min" || name == "max" {
            if args.len() < 2 {
                return Err(arity(">= 2"));
            }
            let mut nums = Vec::with_capacity(args.len());
            for a in args {
                let v = self.eval_expr(a, env, visiting)?;
                if v.is_missing() {
                    return Ok(Value::Missing);
                }
                let Value::Number(n) = v else {
                    return Err(FormulaError::Type(format!("{name}() requires numbers")));
                };
                nums.push(n);
            }
            let result = if name == "min" {
                nums.iter().cloned().reduce(f64::min).unwrap()
            } else {
                nums.iter().cloned().reduce(f64::max).unwrap()
            };
            return Ok(Value::Number(result));
        }
        Err(FormulaError::UnknownFunction(name.to_string()))
    }

    fn eval_column_recursive(
        &self,
        name: &str,
        env: &HashMap<String, Value>,
        visiting: &mut HashSet<String>,
    ) -> Result<Value, FormulaError> {
        if !self.formulas.contains_key(name) {
            return Ok(env.get(name).copied().unwrap_or(Value::Missing));
        }
        if !visiting.insert(name.to_string()) {
            return Err(FormulaError::Cycle(name.to_string()));
        }
        let formula = self.formulas.get(name).unwrap();
        let result = self.eval_expr(&formula.expr, env, visiting);
        visiting.remove(name);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, Value)]) -> HashMap<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), *v))
            .collect()
    }

    fn eval_one(src: &str, env: &HashMap<String, Value>) -> Result<Value, FormulaError> {
        let defs = vec![("f".to_string(), src.to_string())];
        let set = FormulaSet::build(&defs)?;
        set.evaluate("f", env)
    }

    // --- parsing / precedence ---
    #[test]
    fn precedence_arithmetic() {
        let e = env(&[]);
        assert_eq!(
            eval_one("2 + 3 * 4", &e).unwrap(),
            Value::Number(14.0)
        );
        assert_eq!(
            eval_one("(2 + 3) * 4", &e).unwrap(),
            Value::Number(20.0)
        );
        assert_eq!(
            eval_one("10 - 2 - 3", &e).unwrap(),
            Value::Number(5.0)
        );
    }

    #[test]
    fn exponent_right_assoc() {
        let e = env(&[]);
        assert_eq!(
            eval_one("2 ^ 3 ^ 2", &e).unwrap(),
            Value::Number(2.0_f64.powf(9.0))
        );
        assert_eq!(eval_one("2 ^ 3", &e).unwrap(), Value::Number(8.0));
    }

    #[test]
    fn unary_minus_binds_looser_than_pow() {
        let e = env(&[]);
        assert_eq!(eval_one("-2 ^ 2", &e).unwrap(), Value::Number(-4.0));
        assert_eq!(eval_one("2 ^ -3", &e).unwrap(), Value::Number(0.125));
    }

    #[test]
    fn precedence_logical_and_comparison() {
        let e = env(&[]);
        // && binds tighter than ||
        assert_eq!(
            eval_one("true || true && false && true", &e).unwrap(),
            Value::Bool(true)
        );
        // comparisons bind tighter than logical operators
        assert_eq!(
            eval_one("1 < 2 && 2 < 3", &e).unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            eval_one("1 < 2 || 1 > 2", &e).unwrap(),
            Value::Bool(true)
        );
    }

    #[test]
    fn comparisons_and_equality() {
        let e = env(&[("a", Value::Number(3.0)), ("b", Value::Number(4.0))]);
        assert_eq!(eval_one("a < b", &e).unwrap(), Value::Bool(true));
        assert_eq!(eval_one("a <= b", &e).unwrap(), Value::Bool(true));
        assert_eq!(eval_one("a > b", &e).unwrap(), Value::Bool(false));
        assert_eq!(eval_one("a >= b", &e).unwrap(), Value::Bool(false));
        assert_eq!(eval_one("a == b", &e).unwrap(), Value::Bool(false));
        assert_eq!(eval_one("a != b", &e).unwrap(), Value::Bool(true));
    }

    #[test]
    fn logic_precedence_and_equality() {
        let e = env(&[("a", Value::Number(1.0))]);
        // equality binds tighter than && and ||
        assert_eq!(
            eval_one("a == 1 && a == 1", &e).unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            eval_one("a == 2 || a == 1", &e).unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            eval_one("a == 1 || a == 2 && a == 2", &e).unwrap(),
            Value::Bool(true)
        );
    }

    #[test]
    fn column_references() {
        let e = env(&[("x", Value::Number(7.0))]);
        assert_eq!(eval_one("x + 1", &e).unwrap(), Value::Number(8.0));
        assert_eq!(eval_one("col(\"x\") * 2", &e).unwrap(), Value::Number(14.0));
    }

    #[test]
    fn col_with_special_name() {
        let e = env(&[("weird col", Value::Number(5.0))]);
        assert_eq!(
            eval_one("col(\"weird col\") + 1", &e).unwrap(),
            Value::Number(6.0)
        );
    }

    #[test]
    fn missing_propagation() {
        let e = env(&[("x", Value::Missing)]);
        assert_eq!(eval_one("x + 1", &e).unwrap(), Value::Missing);
        assert_eq!(eval_one("x * 2", &e).unwrap(), Value::Missing);
        assert_eq!(eval_one("x - 1", &e).unwrap(), Value::Missing);
        assert_eq!(eval_one("x / 2", &e).unwrap(), Value::Missing);
        assert_eq!(eval_one("x ^ 2", &e).unwrap(), Value::Missing);
        assert_eq!(eval_one("x < 2", &e).unwrap(), Value::Missing);
        assert_eq!(eval_one("x == 2", &e).unwrap(), Value::Missing);
        assert_eq!(eval_one("-x", &e).unwrap(), Value::Missing);
        assert_eq!(eval_one("ln(x)", &e).unwrap(), Value::Missing);
        assert_eq!(eval_one("min(x, 1)", &e).unwrap(), Value::Missing);
    }

    #[test]
    fn division_by_zero_is_missing() {
        let e = env(&[("x", Value::Number(1.0))]);
        assert_eq!(eval_one("x / 0", &e).unwrap(), Value::Missing);
        assert_eq!(eval_one("0 / 0", &e).unwrap(), Value::Missing);
    }

    #[test]
    fn functions() {
        let e = env(&[]);
        assert_eq!(eval_one("abs(-3)", &e).unwrap(), Value::Number(3.0));
        assert_eq!(
            eval_one("sqrt(9)", &e).unwrap(),
            Value::Number(3.0)
        );
        assert_eq!(
            eval_one("exp(0)", &e).unwrap(),
            Value::Number(1.0)
        );
        assert_eq!(eval_one("pow(2, 10)", &e).unwrap(), Value::Number(1024.0));
        assert_eq!(
            eval_one("min(3, 1, 2)", &e).unwrap(),
            Value::Number(1.0)
        );
        assert_eq!(
            eval_one("max(3, 1, 2)", &e).unwrap(),
            Value::Number(3.0)
        );
        assert_eq!(
            eval_one("ln(exp(2))", &e).unwrap(),
            Value::Number(2.0)
        );
        assert_eq!(
            eval_one("log10(100)", &e).unwrap(),
            Value::Number(2.0)
        );
        assert!((eval_one("sin(0)", &e).unwrap()).is_missing() == false);
        assert_eq!(eval_one("sin(0)", &e).unwrap(), Value::Number(0.0));
        assert_eq!(eval_one("cos(0)", &e).unwrap(), Value::Number(1.0));
    }

    #[test]
    fn if_lazy() {
        let e = env(&[]);
        // Else-branch must not be evaluated when the condition is true.
        assert_eq!(
            eval_one("if(true, 1, 1 / 0)", &e).unwrap(),
            Value::Number(1.0)
        );
        // ... and if false, the then-branch must not be evaluated.
        assert_eq!(
            eval_one("if(false, 1 / 0, 2)", &e).unwrap(),
            Value::Number(2.0)
        );
    }

    #[test]
    fn if_missing_cond_missing() {
        let e = env(&[("x", Value::Missing)]);
        assert_eq!(eval_one("if(x > 1, 10, 20)", &e).unwrap(), Value::Missing);
    }

    #[test]
    fn is_missing() {
        let e = env(&[("x", Value::Missing)]);
        assert_eq!(eval_one("is_missing(x)", &e).unwrap(), Value::Bool(true));
        assert_eq!(eval_one("is_missing(1)", &e).unwrap(), Value::Bool(false));
        assert_eq!(eval_one("is_missing(x + 1)", &e).unwrap(), Value::Bool(true));
    }

    #[test]
    fn and_or_short_circuit_and_three_valued() {
        let e = env(&[("x", Value::Missing)]);
        // Missing && false -> false (short-circuit)
        assert_eq!(eval_one("x && false", &e).unwrap(), Value::Bool(false));
        // Missing || true -> true (short-circuit)
        assert_eq!(eval_one("x || true", &e).unwrap(), Value::Bool(true));
        // Missing && true -> Missing
        assert_eq!(eval_one("x && true", &e).unwrap(), Value::Missing);
        // Missing || false -> Missing
        assert_eq!(eval_one("x || false", &e).unwrap(), Value::Missing);
    }

    #[test]
    fn not_operator() {
        let e = env(&[("x", Value::Bool(false))]);
        assert_eq!(eval_one("!x", &e).unwrap(), Value::Bool(true));
        assert_eq!(eval_one("!(x || false)", &e).unwrap(), Value::Bool(true));
    }

    #[test]
    fn unknown_function_error() {
        let e = env(&[]);
        let defs = vec![("f".to_string(), "nope(1)".to_string())];
        let set = FormulaSet::build(&defs).unwrap();
        let err = set.evaluate("f", &e).unwrap_err();
        assert!(matches!(err, FormulaError::UnknownFunction(_)));
    }

    #[test]
    fn arity_error() {
        let e = env(&[]);
        let defs = vec![("f".to_string(), "pow(1, 2, 3)".to_string())];
        let set = FormulaSet::build(&defs).unwrap();
        let err = set.evaluate("f", &e).unwrap_err();
        assert!(matches!(err, FormulaError::Arity { .. }));
    }

    #[test]
    fn parse_error() {
        let e = env(&[]);
        let defs = vec![("f".to_string(), "1 +".to_string())];
        assert!(FormulaSet::build(&defs).is_err());
        let _ = e;
    }

    #[test]
    fn formula_columns_reference_each_other() {
        let defs = vec![
            ("a".to_string(), "1".to_string()),
            ("b".to_string(), "a + 1".to_string()),
            ("c".to_string(), "b * 2".to_string()),
        ];
        let set = FormulaSet::build(&defs).unwrap();
        let e = env(&[]);
        assert_eq!(set.evaluate("c", &e).unwrap(), Value::Number(4.0));
    }

    #[test]
    fn cycle_detection_direct() {
        let defs = vec![
            ("a".to_string(), "b + 1".to_string()),
            ("b".to_string(), "a + 1".to_string()),
        ];
        let err = FormulaSet::build(&defs).unwrap_err();
        assert!(matches!(err, FormulaError::Cycle(_)));
    }

    #[test]
    fn cycle_detection_self_reference() {
        let defs = vec![("a".to_string(), "a + 1".to_string())];
        let err = FormulaSet::build(&defs).unwrap_err();
        assert!(matches!(err, FormulaError::Cycle(_)));
    }

    #[test]
    fn cycle_detection_indirect() {
        let defs = vec![
            ("a".to_string(), "b".to_string()),
            ("b".to_string(), "c + 1".to_string()),
            ("c".to_string(), "a * 2".to_string()),
        ];
        let err = FormulaSet::build(&defs).unwrap_err();
        assert!(matches!(err, FormulaError::Cycle(_)));
    }

    #[test]
    fn self_reference_is_detected_despite_dep_filter() {
        // Self-references are filtered from dependencies at build time, so the
        // cycle must be detected at evaluation time as well.
        let defs = vec![("a".to_string(), "a + 1".to_string())];
        // Actually self-reference: filtered from deps at build, so build succeeds
        // and evaluation must fail.
        let set = FormulaSet::build(&defs);
        match set {
            Ok(set) => {
                let err = set.evaluate("a", &env(&[])).unwrap_err();
                assert!(matches!(err, FormulaError::Cycle(_)));
            }
            Err(FormulaError::Cycle(_)) => {}
            Err(e) => panic!("unexpected error: {e}"),
        }
    }

    #[test]
    fn unknown_data_column_is_missing() {
        let e = env(&[]);
        assert_eq!(eval_one("x + 1", &e).unwrap(), Value::Missing);
    }

    #[test]
    fn unknown_formula_column_error() {
        let defs = vec![("f".to_string(), "1".to_string())];
        let set = FormulaSet::build(&defs).unwrap();
        let err = set.evaluate("nope", &env(&[])).unwrap_err();
        assert!(matches!(err, FormulaError::UnknownFormula(_)));
    }

    #[test]
    fn required_data_columns_reported() {
        let defs = vec![
            ("f".to_string(), "a + b".to_string()),
            ("g".to_string(), "f * h".to_string()),
        ];
        let set = FormulaSet::build(&defs).unwrap();
        let mut req = set.required_data_columns();
        req.sort();
        assert_eq!(req, vec!["a", "b", "h"]);
    }

    #[test]
    fn non_formula_column_in_env_ignored() {
        let defs = vec![("f".to_string(), "a * 2".to_string())];
        let set = FormulaSet::build(&defs).unwrap();
        let e = env(&[("a", Value::Number(3.0)), ("other", Value::Number(100.0))]);
        assert_eq!(set.evaluate("f", &e).unwrap(), Value::Number(6.0));
    }

    #[test]
    fn bool_and_eq_on_numbers_only() {
        let e = env(&[("b", Value::Bool(true))]);
        let defs = vec![("f".to_string(), "b > 1".to_string())];
        let set = FormulaSet::build(&defs).unwrap();
        let err = set.evaluate("f", &e).unwrap_err();
        assert!(matches!(err, FormulaError::Type(_)));
    }

    #[test]
    fn global_missing_in_min_max() {
        let e = env(&[("x", Value::Missing)]);
        assert_eq!(eval_one("max(x, 1)", &e).unwrap(), Value::Missing);
        assert_eq!(eval_one("min(x, 1)", &e).unwrap(), Value::Missing);
    }

    #[test]
    fn missing_and_or_short_circuit() {
        // should not error even though right side is 1/0 (missing) and left side is false
        let e = env(&[]);
        assert_eq!(
            eval_one("false && (1 / 0 > 0)", &e).unwrap(),
            Value::Bool(false)
        );
    }
}
