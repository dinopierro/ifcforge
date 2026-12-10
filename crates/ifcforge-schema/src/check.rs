// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Name resolution inside expressions and algorithms (ISO 10303-11,
//! clause 10 "Scope and visibility").
//!
//! Every identifier used in WHERE rules, derived attributes, functions,
//! procedures, global rules and constants must refer to something visible
//! at that point. Calls are checked for arity, and attribute references
//! (`x.attr`, `SELF\entity.attr`) are checked whenever the type of `x` is
//! statically an entity.
//!
//! Expressions are also type checked (clause 12): operands of arithmetic,
//! logical, relational, `IN` and `LIKE` operators, conditions, assignments
//! and returned values. The check is conservative: it reports an error only
//! when both sides have a statically known type and the standard rules out
//! the combination; anything that depends on run-time values (generic
//! parameters, selects of mixed types, `?`) is left to evaluation.

use std::collections::HashMap;

use ifcforge_express::Span;
use ifcforge_express::ast::{self, Expr, ExprKind, Stmt, TypeSpec};

use crate::compile::Diagnostic;
use crate::ir::*;

/// Built-in functions (ISO 10303-11, clause 15) and their arity.
const BUILTIN_FUNCTIONS: &[(&str, usize)] = &[
    ("ABS", 1),
    ("ACOS", 1),
    ("ASIN", 1),
    ("ATAN", 2),
    ("BLENGTH", 1),
    ("COS", 1),
    ("EXISTS", 1),
    ("EXP", 1),
    ("FORMAT", 2),
    ("HIBOUND", 1),
    ("HIINDEX", 1),
    ("LENGTH", 1),
    ("LOBOUND", 1),
    ("LOG", 1),
    ("LOG2", 1),
    ("LOG10", 1),
    ("LOINDEX", 1),
    ("NVL", 2),
    ("ODD", 1),
    ("ROLESOF", 1),
    ("SIN", 1),
    ("SIZEOF", 1),
    ("SQRT", 1),
    ("TAN", 1),
    ("TYPEOF", 1),
    ("USEDIN", 2),
    ("VALUE", 1),
    ("VALUE_IN", 2),
    ("VALUE_UNIQUE", 1),
];

/// Built-in procedures (ISO 10303-11, clause 16) and their arity.
const BUILTIN_PROCEDURES: &[(&str, usize)] = &[("INSERT", 3), ("REMOVE", 2)];

/// What is statically known about the type of an expression.
#[derive(Debug, Clone, PartialEq)]
enum STy {
    Entity(EntityId),
    /// A select whose leaves include these entities.
    Select(Vec<EntityId>),
    AggregateOf(Box<STy>),
    Integer,
    Real,
    Number,
    String,
    Binary,
    /// BOOLEAN or LOGICAL (BOOLEAN is a specialization of LOGICAL).
    Logical,
    Enumeration,
    Unknown,
}

/// Families of mutually compatible types (ISO 10303-11, 12.11).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Cat {
    Numeric,
    String,
    Binary,
    Logical,
    Enumeration,
    Entity,
    Aggregate,
}

impl STy {
    /// The family, when statically known.
    fn cat(&self) -> Option<Cat> {
        Some(match self {
            STy::Integer | STy::Real | STy::Number => Cat::Numeric,
            STy::String => Cat::String,
            STy::Binary => Cat::Binary,
            STy::Logical => Cat::Logical,
            STy::Enumeration => Cat::Enumeration,
            STy::Entity(_) => Cat::Entity,
            STy::AggregateOf(_) => Cat::Aggregate,
            STy::Select(_) | STy::Unknown => return None,
        })
    }

    fn describe(&self) -> &'static str {
        match self {
            STy::Integer => "INTEGER",
            STy::Real => "REAL",
            STy::Number => "NUMBER",
            STy::String => "STRING",
            STy::Binary => "BINARY",
            STy::Logical => "LOGICAL",
            STy::Enumeration => "an enumeration",
            STy::Entity(_) => "an entity",
            STy::AggregateOf(_) => "an aggregate",
            STy::Select(_) | STy::Unknown => "a value",
        }
    }

    fn from_simple(t: &ast::SimpleType) -> STy {
        match t {
            ast::SimpleType::Binary { .. } => STy::Binary,
            ast::SimpleType::Boolean | ast::SimpleType::Logical => STy::Logical,
            ast::SimpleType::Integer => STy::Integer,
            ast::SimpleType::Number => STy::Number,
            ast::SimpleType::Real { .. } => STy::Real,
            ast::SimpleType::String { .. } => STy::String,
        }
    }
}

/// Whether a value of type `value` can be assigned to (or returned as) a
/// variable of type `target` (ISO 10303-11, 12.11 and 13.3).
fn assignable(target: &STy, value: &STy) -> bool {
    match (target.cat(), value.cat()) {
        (Some(a), Some(b)) if a != b => false,
        // INTEGER is a specialization of REAL, not the other way round.
        _ => !(*target == STy::Integer && *value == STy::Real),
    }
}

fn op_symbol(op: ast::BinaryOp) -> &'static str {
    use ast::BinaryOp as B;
    match op {
        B::Lt => "<",
        B::Gt => ">",
        B::Le => "<=",
        B::Ge => ">=",
        B::Ne => "<>",
        B::Eq => "=",
        B::InstanceNe => ":<>:",
        B::InstanceEq => ":=:",
        B::In => "IN",
        B::Like => "LIKE",
        B::Add => "+",
        B::Sub => "-",
        B::Or => "OR",
        B::Xor => "XOR",
        B::Mul => "*",
        B::RealDiv => "/",
        B::IntDiv => "DIV",
        B::Mod => "MOD",
        B::And => "AND",
        B::Combine => "||",
        B::Pow => "**",
    }
}

/// Result type of a built-in function, from its arguments.
fn builtin_result(name: &str, args: &[STy]) -> STy {
    match name.to_ascii_uppercase().as_str() {
        "ABS" => match args.first() {
            Some(t @ (STy::Integer | STy::Real | STy::Number)) => t.clone(),
            _ => STy::Unknown,
        },
        "ACOS" | "ASIN" | "ATAN" | "COS" | "EXP" | "LOG" | "LOG2" | "LOG10" | "SIN" | "SQRT"
        | "TAN" => STy::Real,
        "BLENGTH" | "HIBOUND" | "HIINDEX" | "LENGTH" | "LOBOUND" | "LOINDEX" | "SIZEOF" => {
            STy::Integer
        }
        "EXISTS" | "ODD" | "VALUE_IN" | "VALUE_UNIQUE" => STy::Logical,
        "FORMAT" => STy::String,
        "ROLESOF" | "TYPEOF" => STy::AggregateOf(Box::new(STy::String)),
        "USEDIN" => STy::AggregateOf(Box::new(STy::Unknown)),
        "VALUE" => STy::Number,
        _ => STy::Unknown,
    }
}

/// A name visible in a local scope.
#[derive(Debug, Clone)]
enum Local {
    Var(STy),
    /// A constant declared in an algorithm head.
    Const,
    /// A type, entity or algorithm declared inside an algorithm head.
    Decl,
}

/// Kind of algorithm whose body is being checked.
#[derive(Clone, Copy, PartialEq)]
enum Algo {
    Function,
    Procedure,
    Rule,
}

#[derive(Clone, Copy)]
enum Global<'a> {
    Type(TypeId),
    Entity(EntityId),
    Function(&'a ast::FunctionDecl),
    Procedure(&'a ast::ProcedureDecl),
    Rule,
    Constant,
}

pub(crate) fn check(ir: &SchemaIr) -> Vec<Diagnostic> {
    let mut c = Checker::new(ir);
    c.run();
    c.diags
}

struct Checker<'a> {
    ir: &'a SchemaIr,
    globals: HashMap<String, Global<'a>>,
    /// Unqualified enumeration items, visible schema-wide.
    enum_items: HashMap<String, ()>,
    /// Per entity: every attribute visible in it (own and inherited, by
    /// visible name) with its static type.
    attributes: Vec<HashMap<String, STy>>,
    /// Per entity: arity of its partial entity constructor.
    constructor_arity: Vec<usize>,
    scopes: Vec<HashMap<String, Local>>,
    /// Innermost algorithm being checked and the REPEAT nesting in its body.
    algo: Option<Algo>,
    /// Name of that algorithm, where statements without a position of
    /// their own (ESCAPE, SKIP, RETURN) are reported.
    algo_span: Span,
    loops: u32,
    /// Declared result of the innermost function.
    returns: STy,
    /// Entity whose attributes are visible unqualified (WHERE, DERIVE).
    entity: Option<EntityId>,
    diags: Vec<Diagnostic>,
}

fn key(s: &str) -> String {
    s.to_ascii_uppercase()
}

impl<'a> Checker<'a> {
    fn new(ir: &'a SchemaIr) -> Self {
        let mut globals = HashMap::new();
        for t in &ir.types {
            globals.insert(key(&t.name), Global::Type(t.id));
        }
        for e in &ir.entities {
            globals.insert(key(&e.name), Global::Entity(e.id));
        }
        for f in &ir.functions {
            globals.insert(key(&f.name.name), Global::Function(f));
        }
        for p in &ir.procedures {
            globals.insert(key(&p.name.name), Global::Procedure(p));
        }
        for r in &ir.rules {
            globals.insert(key(&r.name.name), Global::Rule);
        }
        for k in &ir.constants {
            globals.insert(key(&k.name.name), Global::Constant);
        }
        for a in &ir.aliases {
            if let Some(g) = globals.get(&key(&a.target)).copied() {
                globals.entry(key(&a.alias)).or_insert(g);
            }
        }
        let mut enum_items = HashMap::new();
        for t in &ir.types {
            if let Underlying::Enumeration { items, .. } = &t.underlying {
                for i in items {
                    enum_items.insert(key(i), ());
                }
            }
        }
        let mut c = Self {
            ir,
            globals,
            enum_items,
            attributes: Vec::new(),
            constructor_arity: ir
                .entities
                .iter()
                .map(|e| e.explicit.iter().filter(|a| a.redeclares.is_none()).count())
                .collect(),
            scopes: Vec::new(),
            algo: None,
            algo_span: Span::default(),
            loops: 0,
            returns: STy::Unknown,
            entity: None,
            diags: Vec::new(),
        };
        c.attributes = (0..ir.entities.len())
            .map(|i| c.visible_attributes(i as EntityId))
            .collect();
        c
    }

    fn error(&mut self, span: Span, message: String) {
        self.diags.push(Diagnostic { message, span });
    }

    fn visible_attributes(&self, id: EntityId) -> HashMap<String, STy> {
        let mut out = HashMap::new();
        let mut stack = vec![id];
        let mut seen = Vec::new();
        // Nearest declarations first: subtypes may rename or redeclare.
        while let Some(e) = stack.pop() {
            if seen.contains(&e) {
                continue;
            }
            seen.push(e);
            let ent = &self.ir.entities[e as usize];
            for s in &ent.layout {
                out.entry(key(&s.name))
                    .or_insert_with(|| self.sty(&s.ty, 0));
            }
            for d in &ent.derived {
                out.entry(key(&d.name))
                    .or_insert_with(|| self.sty(&d.ty, 0));
            }
            for i in &ent.inverse {
                let target = STy::Entity(i.entity.id);
                let ty = match i.aggregate {
                    Some(_) => STy::AggregateOf(Box::new(target)),
                    None => target,
                };
                out.entry(key(&i.name)).or_insert(ty);
            }
            stack.extend(ent.supertypes.iter().rev().map(|s| s.id));
        }
        out
    }

    fn sty(&self, ty: &TypeRef, depth: u32) -> STy {
        if depth > 64 {
            return STy::Unknown;
        }
        match ty {
            TypeRef::Entity { id, .. } => STy::Entity(*id),
            TypeRef::Integer => STy::Integer,
            TypeRef::Real { .. } => STy::Real,
            TypeRef::Number => STy::Number,
            TypeRef::String { .. } => STy::String,
            TypeRef::Binary { .. } => STy::Binary,
            TypeRef::Boolean | TypeRef::Logical => STy::Logical,
            TypeRef::Aggregation(a) => STy::AggregateOf(Box::new(self.sty(&a.element, depth + 1))),
            TypeRef::Aggregate { of, .. } => STy::AggregateOf(Box::new(self.sty(of, depth + 1))),
            TypeRef::Defined { id, .. } => match &self.ir.types[*id as usize].underlying {
                Underlying::Alias { ultimate, .. } => self.sty(ultimate, depth + 1),
                // Extensible selects may gain entities elsewhere: unknown.
                Underlying::Select {
                    leaves,
                    extensible: false,
                    generic_entity: false,
                    ..
                } => {
                    let mut entities = Vec::new();
                    for l in leaves {
                        match self.sty(l, depth + 1) {
                            STy::Entity(e) => entities.push(e),
                            // An aggregate leaf may hide anything.
                            STy::AggregateOf(_) | STy::Select(_) => return STy::Unknown,
                            _ => {}
                        }
                    }
                    if entities.is_empty() {
                        STy::Unknown
                    } else {
                        STy::Select(entities)
                    }
                }
                Underlying::Enumeration { .. } => STy::Enumeration,
                _ => STy::Unknown,
            },
            _ => STy::Unknown,
        }
    }

    /// Static type of a type written in an algorithm, checking its names.
    fn spec(&mut self, spec: &TypeSpec) -> STy {
        match spec {
            TypeSpec::Named { name } => {
                if let Some(Local::Decl) = self.local(&name.name) {
                    return STy::Unknown;
                }
                match self.globals.get(&key(&name.name)).copied() {
                    Some(Global::Entity(id)) => STy::Entity(id),
                    Some(Global::Type(id)) => self.sty(
                        &TypeRef::Defined {
                            id,
                            name: String::new(),
                        },
                        0,
                    ),
                    _ => {
                        self.error(name.span, format!("unknown type '{}'", name.name));
                        STy::Unknown
                    }
                }
            }
            TypeSpec::Aggregation(a) => {
                if let Some(b) = &a.bounds {
                    self.expr(&b.lower);
                    self.expr(&b.upper);
                }
                STy::AggregateOf(Box::new(self.spec(&a.element)))
            }
            TypeSpec::Aggregate { of, .. } => STy::AggregateOf(Box::new(self.spec(of))),
            TypeSpec::Simple(t) => STy::from_simple(t),
            TypeSpec::Enumeration(_) => STy::Enumeration,
            TypeSpec::Generic { .. } | TypeSpec::GenericEntity { .. } | TypeSpec::Select(_) => {
                STy::Unknown
            }
        }
    }

    /// Static type of a declared type, without checking it (its names
    /// were checked where it is declared).
    fn declared(&self, spec: &TypeSpec) -> STy {
        match spec {
            TypeSpec::Named { name } => match self.globals.get(&key(&name.name)).copied() {
                Some(Global::Entity(id)) => STy::Entity(id),
                Some(Global::Type(id)) => self.sty(
                    &TypeRef::Defined {
                        id,
                        name: String::new(),
                    },
                    0,
                ),
                _ => STy::Unknown,
            },
            TypeSpec::Aggregation(a) => STy::AggregateOf(Box::new(self.declared(&a.element))),
            TypeSpec::Aggregate { of, .. } => STy::AggregateOf(Box::new(self.declared(of))),
            TypeSpec::Simple(t) => STy::from_simple(t),
            _ => STy::Unknown,
        }
    }

    /// Whether `name` is an attribute of `id` or, since attribute references
    /// are resolved on the actual instance, of one of its subtypes.
    fn has_attribute_in_family(&self, id: EntityId, name: &str) -> bool {
        let k = key(name);
        let mut stack = vec![id];
        let mut seen = Vec::new();
        while let Some(e) = stack.pop() {
            if seen.contains(&e) {
                continue;
            }
            seen.push(e);
            if self.attributes[e as usize].contains_key(&k) {
                return true;
            }
            stack.extend(self.ir.entities[e as usize].subtypes.iter().map(|s| s.id));
        }
        false
    }

    /// Whether `a` and `b` are the same entity or one inherits from the other.
    fn related(&self, a: EntityId, b: EntityId) -> bool {
        self.ir.is_subtype_of(a, b) || self.ir.is_subtype_of(b, a)
    }

    fn local(&self, name: &str) -> Option<&Local> {
        let k = key(name);
        self.scopes.iter().rev().find_map(|s| s.get(&k))
    }

    /// Declares `name` in the innermost scope (ISO 10303-11, clause 10:
    /// a name is declared at most once per scope).
    fn bind(&mut self, name: &ast::Ident, value: Local) {
        let Some(scope) = self.scopes.last_mut() else {
            return;
        };
        if scope.insert(key(&name.name), value).is_some() {
            self.error(
                name.span,
                format!("'{}' is declared more than once in this scope", name.name),
            );
        }
    }

    /// Runs `f` for the body of an algorithm of kind `kind`.
    fn in_algorithm(&mut self, kind: Algo, name: &ast::Ident, f: impl FnOnce(&mut Self)) {
        let saved = (
            self.algo.replace(kind),
            std::mem::replace(&mut self.algo_span, name.span),
            std::mem::take(&mut self.loops),
            std::mem::replace(&mut self.returns, STy::Unknown),
        );
        self.scopes.push(HashMap::new());
        f(self);
        self.scopes.pop();
        (self.algo, self.algo_span, self.loops, self.returns) = saved;
    }

    // -----------------------------------------------------------------
    // Declarations
    // -----------------------------------------------------------------

    fn run(&mut self) {
        let ir = self.ir;
        for k in &ir.constants {
            self.expr(&k.value);
        }
        for t in &ir.types {
            self.scopes.push(HashMap::new());
            for r in &t.where_rules {
                self.condition(&r.expr);
            }
            self.scopes.pop();
        }
        for e in &ir.entities {
            self.entity = Some(e.id);
            self.scopes.push(HashMap::new());
            for d in &e.derived {
                let value = self.expr(&d.expr);
                let target = self.sty(&d.ty, 0);
                self.check_assignment(&target, &value, d.expr.span, "derived attribute");
            }
            for r in &e.where_rules {
                self.condition(&r.expr);
            }
            self.scopes.pop();
            self.entity = None;
        }
        for f in &ir.functions {
            self.function(f);
        }
        for p in &ir.procedures {
            self.procedure(p);
        }
        for r in &ir.rules {
            self.rule(r);
        }
    }

    fn params(&mut self, params: &[ast::FormalParam]) {
        for p in params {
            let ty = self.spec(&p.ty);
            for n in &p.names {
                self.bind(n, Local::Var(ty.clone()));
            }
        }
    }

    /// Declares the names of an algorithm head, then checks its contents.
    fn head(&mut self, head: &ast::AlgorithmHead) {
        for d in &head.declarations {
            self.bind(d.name(), Local::Decl);
        }
        for k in &head.constants {
            self.expr(&k.value);
            self.bind(&k.name, Local::Const);
        }
        for l in &head.locals {
            let ty = self.spec(&l.ty);
            if let Some(init) = &l.init {
                let value = self.expr(init);
                self.check_assignment(&ty, &value, init.span, "variable");
            }
            for n in &l.names {
                self.bind(n, Local::Var(ty.clone()));
            }
        }
        for d in &head.declarations {
            match d {
                ast::Declaration::Function(f) => self.function(f),
                ast::Declaration::Procedure(p) => self.procedure(p),
                ast::Declaration::Rule(r) => self.rule(r),
                _ => {}
            }
        }
    }

    fn function(&mut self, f: &ast::FunctionDecl) {
        self.in_algorithm(Algo::Function, &f.name, |c| {
            c.params(&f.params);
            let returns = c.spec(&f.return_type);
            c.head(&f.head);
            c.returns = returns;
            c.stmts(&f.body);
        });
    }

    fn procedure(&mut self, p: &ast::ProcedureDecl) {
        self.in_algorithm(Algo::Procedure, &p.name, |c| {
            c.params(&p.params);
            c.head(&p.head);
            c.stmts(&p.body);
        });
    }

    fn rule(&mut self, r: &ast::RuleDecl) {
        self.in_algorithm(Algo::Rule, &r.name, |c| c.rule_body(r));
    }

    fn rule_body(&mut self, r: &ast::RuleDecl) {
        // In a rule, each entity of the FOR list stands for its population.
        for e in &r.entities {
            let ty = match self.globals.get(&key(&e.name)) {
                Some(Global::Entity(id)) => STy::AggregateOf(Box::new(STy::Entity(*id))),
                _ => {
                    self.error(e.span, format!("unknown entity '{}'", e.name));
                    STy::Unknown
                }
            };
            self.bind(e, Local::Var(ty));
        }
        self.head(&r.head);
        self.stmts(&r.body);
        for w in &r.where_rules {
            self.condition(&w.expr);
        }
    }

    // -----------------------------------------------------------------
    // Statements
    // -----------------------------------------------------------------

    fn stmts(&mut self, body: &[Stmt]) {
        for s in body {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Alias { name, target, body } => {
                let ty = self.expr(target);
                self.scopes.push(HashMap::new());
                self.bind(name, Local::Var(ty));
                self.stmts(body);
                self.scopes.pop();
            }
            Stmt::Assign { target, value } => {
                let t = self.expr(target);
                let v = self.expr(value);
                if self.check_assignable(target) {
                    self.check_assignment(&t, &v, value.span, "variable");
                }
            }
            Stmt::Case {
                selector,
                actions,
                otherwise,
            } => {
                self.expr(selector);
                for a in actions {
                    for l in &a.labels {
                        self.expr(l);
                    }
                    self.stmt(&a.stmt);
                }
                if let Some(o) = otherwise {
                    self.stmt(o);
                }
            }
            Stmt::Compound { body } => self.stmts(body),
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.condition(condition);
                self.stmts(then_branch);
                self.stmts(else_branch);
            }
            Stmt::Call { procedure, args } => {
                for a in args {
                    self.expr(a);
                }
                let arity = match self.local(&procedure.name) {
                    Some(_) => None,
                    None => match self.globals.get(&key(&procedure.name)).copied() {
                        Some(Global::Procedure(p)) => Some(param_count(&p.params)),
                        _ => match builtin(BUILTIN_PROCEDURES, &procedure.name) {
                            Some(n) => Some(n),
                            None => {
                                self.error(
                                    procedure.span,
                                    format!("unknown procedure '{}'", procedure.name),
                                );
                                None
                            }
                        },
                    },
                };
                if let Some(n) = arity {
                    self.check_arity(procedure, n, args.len());
                }
            }
            Stmt::Repeat { control, body } => {
                self.loops += 1;
                self.scopes.push(HashMap::new());
                if let Some(inc) = &control.increment {
                    self.expr(&inc.from);
                    self.expr(&inc.to);
                    if let Some(by) = &inc.by {
                        self.expr(by);
                    }
                    self.bind(&inc.var, Local::Var(STy::Integer));
                }
                if let Some(w) = &control.while_cond {
                    self.condition(w);
                }
                if let Some(u) = &control.until_cond {
                    self.condition(u);
                }
                self.stmts(body);
                self.scopes.pop();
                self.loops -= 1;
            }
            Stmt::Return { value } => {
                if let Some(v) = value {
                    let ty = self.expr(v);
                    if self.algo == Some(Algo::Function) {
                        let returns = self.returns.clone();
                        self.check_assignment(&returns, &ty, v.span, "function result");
                    }
                }
                // ISO 10303-11, 13.10.
                let problem = match (self.algo, value) {
                    (Some(Algo::Function), None) => Some("RETURN in a function must give a value"),
                    (Some(Algo::Procedure), Some(_)) => {
                        Some("RETURN in a procedure cannot give a value")
                    }
                    (Some(Algo::Rule) | None, _) => {
                        Some("RETURN is only allowed in functions and procedures")
                    }
                    _ => None,
                };
                if let Some(m) = problem {
                    let span = value.as_ref().map_or(self.algo_span, |v| v.span);
                    self.error(span, m.to_owned());
                }
            }
            // ISO 10303-11, 13.6 and 13.11.
            Stmt::Escape | Stmt::Skip if self.loops == 0 => {
                let what = if matches!(s, Stmt::Escape) {
                    "ESCAPE"
                } else {
                    "SKIP"
                };
                self.error(
                    self.algo_span,
                    format!("{what} is only allowed inside REPEAT"),
                );
            }
            Stmt::Escape | Stmt::Null | Stmt::Skip => {}
        }
    }

    /// ISO 10303-11, 13.3: the target of an assignment is a variable (a
    /// parameter, local variable or alias), possibly qualified.
    fn check_assignable(&mut self, target: &Expr) -> bool {
        let mut root = target;
        while let ExprKind::Attribute { base, .. }
        | ExprKind::Group { base, .. }
        | ExprKind::Index { base, .. } = &root.kind
        {
            root = base;
        }
        let problem = match &root.kind {
            ExprKind::Ref { name } => match self.local(&name.name) {
                Some(Local::Var(_)) => None,
                Some(Local::Const) => Some(format!("cannot assign to constant '{}'", name.name)),
                Some(Local::Decl) => Some(format!("cannot assign to '{}'", name.name)),
                None => match self.globals.get(&key(&name.name)) {
                    Some(Global::Constant) => {
                        Some(format!("cannot assign to constant '{}'", name.name))
                    }
                    // Unknown names are already reported.
                    None => None,
                    Some(_) => Some(format!("cannot assign to '{}': not a variable", name.name)),
                },
            },
            _ => Some("the target of an assignment must be a variable".to_owned()),
        };
        let ok = problem.is_none();
        if let Some(m) = problem {
            self.error(root.span, m);
        }
        ok
    }

    /// ISO 10303-11, 12.11: `value` must be assignment compatible with
    /// `target`.
    fn check_assignment(&mut self, target: &STy, value: &STy, span: Span, what: &str) {
        if !assignable(target, value) {
            self.error(
                span,
                format!(
                    "{} cannot be used as {what} of type {}",
                    value.describe(),
                    target.describe()
                ),
            );
        }
    }

    /// A condition (IF, REPEAT, WHERE, query): a LOGICAL expression.
    fn condition(&mut self, e: &Expr) {
        let ty = self.expr(e);
        if ty.cat().is_some_and(|c| c != Cat::Logical) {
            self.error(
                e.span,
                format!("a condition must be LOGICAL, found {}", ty.describe()),
            );
        }
    }

    /// Requires a numeric operand; reports and returns false otherwise.
    fn numeric(&mut self, ty: &STy, span: Span, what: &str) -> bool {
        if ty.cat().is_some_and(|c| c != Cat::Numeric) {
            self.error(
                span,
                format!("{what} needs a number, found {}", ty.describe()),
            );
            return false;
        }
        true
    }

    /// Type of a binary operation (ISO 10303-11, 12.2 to 12.7).
    fn binary(&mut self, op: ast::BinaryOp, l: &STy, r: &STy, span: Span) -> STy {
        use ast::BinaryOp as B;
        let sym = op_symbol(op);
        let (lc, rc) = (l.cat(), r.cat());
        let mismatch = |c: &mut Self| {
            c.error(
                span,
                format!(
                    "'{sym}' cannot be applied to {} and {}",
                    l.describe(),
                    r.describe()
                ),
            )
        };
        match op {
            B::Lt | B::Gt | B::Le | B::Ge | B::Eq | B::Ne => {
                if let (Some(a), Some(b)) = (lc, rc) {
                    let ordered = matches!(
                        a,
                        Cat::Numeric | Cat::String | Cat::Binary | Cat::Logical | Cat::Enumeration
                    );
                    let equality = matches!(op, B::Eq | B::Ne);
                    // `<=` and `>=` on aggregates: subset and superset.
                    let subset = matches!(op, B::Le | B::Ge) && a == Cat::Aggregate;
                    if a != b || !(ordered || equality || subset) {
                        mismatch(self);
                    }
                }
                STy::Logical
            }
            B::InstanceEq | B::InstanceNe => STy::Logical,
            B::In => {
                if rc.is_some_and(|c| c != Cat::Aggregate) {
                    self.error(
                        span,
                        format!("'IN' needs an aggregate, found {}", r.describe()),
                    );
                }
                STy::Logical
            }
            B::Like => {
                if lc.is_some_and(|c| c != Cat::String) || rc.is_some_and(|c| c != Cat::String) {
                    mismatch(self);
                }
                STy::Logical
            }
            B::And | B::Or | B::Xor => {
                if lc.is_some_and(|c| c != Cat::Logical) || rc.is_some_and(|c| c != Cat::Logical) {
                    mismatch(self);
                }
                STy::Logical
            }
            B::Add | B::Sub | B::Mul => {
                // Aggregate union, difference and intersection.
                if lc == Some(Cat::Aggregate) {
                    return l.clone();
                }
                if rc == Some(Cat::Aggregate) {
                    return if op == B::Add {
                        r.clone()
                    } else {
                        STy::Unknown
                    };
                }
                // String and binary concatenation.
                if op == B::Add && lc == rc && matches!(lc, Some(Cat::String | Cat::Binary)) {
                    return l.clone();
                }
                if lc.is_some_and(|c| c != Cat::Numeric) || rc.is_some_and(|c| c != Cat::Numeric) {
                    // `entity + entity` is not EXPRESS either, but `+` on
                    // selects and generic values is resolved at run time.
                    mismatch(self);
                    return STy::Unknown;
                }
                match (l, r) {
                    (STy::Integer, STy::Integer) => STy::Integer,
                    (STy::Real, _) | (_, STy::Real) if lc.is_some() && rc.is_some() => STy::Real,
                    _ if lc.is_some() && rc.is_some() => STy::Number,
                    _ => STy::Unknown,
                }
            }
            B::RealDiv | B::IntDiv | B::Mod | B::Pow => {
                let ok = self.numeric(l, span, &format!("'{sym}'"));
                if ok {
                    self.numeric(r, span, &format!("'{sym}'"));
                }
                match op {
                    B::RealDiv => STy::Real,
                    B::IntDiv | B::Mod => STy::Integer,
                    _ => STy::Number,
                }
            }
            B::Combine => STy::Unknown,
        }
    }

    fn check_arity(&mut self, name: &ast::Ident, expected: usize, found: usize) {
        if expected != found {
            self.error(
                name.span,
                format!(
                    "'{}' takes {expected} argument{}, {found} given",
                    name.name,
                    if expected == 1 { "" } else { "s" }
                ),
            );
        }
    }

    // -----------------------------------------------------------------
    // Expressions
    // -----------------------------------------------------------------

    /// Checks `e` and returns what is statically known about its type.
    fn expr(&mut self, e: &Expr) -> STy {
        match &e.kind {
            ExprKind::Integer { .. } => STy::Integer,
            ExprKind::Real { .. } | ExprKind::ConstE | ExprKind::Pi => STy::Real,
            ExprKind::String { .. } => STy::String,
            ExprKind::BinaryLiteral { .. } => STy::Binary,
            ExprKind::Logical { .. } => STy::Logical,
            ExprKind::Indeterminate => STy::Unknown,
            ExprKind::SelfRef => self.entity.map_or(STy::Unknown, STy::Entity),
            ExprKind::Ref { name } => self.reference(name),
            ExprKind::Call { function, args } => self.call(function, args),
            ExprKind::Attribute { base, name } => self.attribute(base, name),
            ExprKind::Group { base, entity } => {
                let base_ty = self.expr(base);
                match self.globals.get(&key(&entity.name)).copied() {
                    Some(Global::Entity(id)) => {
                        // The group must be a partial entity of the instance:
                        // a supertype of its type (or a subtype, when the
                        // instance may be of a more specific type).
                        if let STy::Entity(b) = base_ty {
                            if !self.related(b, id) {
                                self.error(
                                    entity.span,
                                    format!(
                                        "'{}' is not a supertype of '{}'",
                                        entity.name, self.ir.entities[b as usize].name
                                    ),
                                );
                            }
                        }
                        STy::Entity(id)
                    }
                    _ => {
                        self.error(entity.span, format!("unknown entity '{}'", entity.name));
                        STy::Unknown
                    }
                }
            }
            ExprKind::Index { base, low, high } => {
                let ty = self.expr(base);
                self.expr(low);
                if let Some(h) = high {
                    self.expr(h);
                }
                match ty {
                    STy::AggregateOf(el) if high.is_none() => *el,
                    STy::String | STy::Binary => ty,
                    _ => STy::Unknown,
                }
            }
            ExprKind::Unary { op, operand } => {
                let ty = self.expr(operand);
                match op {
                    ast::UnaryOp::Not => {
                        if ty.cat().is_some_and(|c| c != Cat::Logical) {
                            self.error(
                                e.span,
                                format!("'NOT' needs a LOGICAL, found {}", ty.describe()),
                            );
                        }
                        STy::Logical
                    }
                    ast::UnaryOp::Plus | ast::UnaryOp::Minus => {
                        let sign = if *op == ast::UnaryOp::Minus { "-" } else { "+" };
                        if self.numeric(&ty, e.span, &format!("unary '{sign}'")) {
                            ty
                        } else {
                            STy::Unknown
                        }
                    }
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let l = self.expr(lhs);
                let r = self.expr(rhs);
                self.binary(*op, &l, &r, e.span)
            }
            ExprKind::Aggregate { elements } => {
                for el in elements {
                    self.expr(&el.value);
                    if let Some(r) = &el.repeat {
                        self.expr(r);
                    }
                }
                STy::AggregateOf(Box::new(STy::Unknown))
            }
            ExprKind::Interval {
                low, item, high, ..
            } => {
                self.expr(low);
                self.expr(item);
                self.expr(high);
                STy::Logical
            }
            ExprKind::Query {
                var,
                source,
                condition,
            } => {
                let src = self.expr(source);
                let element = match &src {
                    STy::AggregateOf(el) => (**el).clone(),
                    _ => STy::Unknown,
                };
                self.scopes.push(HashMap::new());
                self.bind(var, Local::Var(element));
                self.condition(condition);
                self.scopes.pop();
                src
            }
        }
    }

    fn reference(&mut self, name: &ast::Ident) -> STy {
        if let Some(local) = self.local(&name.name) {
            return match local {
                Local::Var(ty) => ty.clone(),
                Local::Const | Local::Decl => STy::Unknown,
            };
        }
        if let Some(id) = self.entity {
            if let Some(ty) = self.attributes[id as usize].get(&key(&name.name)) {
                return ty.clone();
            }
        }
        match self.globals.get(&key(&name.name)).copied() {
            // A function without parameters may be called without parentheses.
            Some(Global::Function(f)) => {
                self.check_arity(name, param_count(&f.params), 0);
                self.declared(&f.return_type)
            }
            Some(_) => STy::Unknown,
            None if self.enum_items.contains_key(&key(&name.name)) => STy::Unknown,
            None => {
                self.error(name.span, format!("unknown name '{}'", name.name));
                STy::Unknown
            }
        }
    }

    fn call(&mut self, function: &ast::Ident, args: &[Expr]) -> STy {
        let types: Vec<STy> = args.iter().map(|a| self.expr(a)).collect();
        if self.local(&function.name).is_some() {
            return STy::Unknown;
        }
        match self.globals.get(&key(&function.name)).copied() {
            Some(Global::Function(f)) => {
                self.check_arity(function, param_count(&f.params), args.len());
                self.declared(&f.return_type)
            }
            Some(Global::Entity(id)) => {
                self.check_arity(function, self.constructor_arity[id as usize], args.len());
                STy::Entity(id)
            }
            Some(Global::Type(id)) => {
                self.check_arity(function, 1, args.len());
                self.sty(
                    &TypeRef::Defined {
                        id,
                        name: String::new(),
                    },
                    0,
                )
            }
            Some(_) => {
                self.error(
                    function.span,
                    format!("'{}' cannot be called", function.name),
                );
                STy::Unknown
            }
            None => match builtin(BUILTIN_FUNCTIONS, &function.name) {
                Some(n) => {
                    self.check_arity(function, n, args.len());
                    builtin_result(&function.name, &types)
                }
                None => {
                    self.error(
                        function.span,
                        format!("unknown function '{}'", function.name),
                    );
                    STy::Unknown
                }
            },
        }
    }

    fn attribute(&mut self, base: &Expr, name: &ast::Ident) -> STy {
        // `type.item`: an enumeration item qualified by its type.
        if let ExprKind::Ref { name: ty } = &base.kind {
            let is_local = self.local(&ty.name).is_some()
                || self
                    .entity
                    .is_some_and(|id| self.attributes[id as usize].contains_key(&key(&ty.name)));
            if !is_local {
                if let Some(Global::Type(id)) = self.globals.get(&key(&ty.name)).copied() {
                    if let Underlying::Enumeration { all_items, .. } =
                        &self.ir.types[id as usize].underlying
                    {
                        if !all_items.iter().any(|i| i.eq_ignore_ascii_case(&name.name)) {
                            self.error(
                                name.span,
                                format!("'{}' is not an item of '{}'", name.name, ty.name),
                            );
                        }
                    }
                    return STy::Unknown;
                }
            }
        }
        match self.expr(base) {
            STy::Entity(id) => match self.attributes[id as usize].get(&key(&name.name)) {
                Some(ty) => ty.clone(),
                None if self.has_attribute_in_family(id, &name.name) => STy::Unknown,
                None => {
                    self.error(
                        name.span,
                        format!(
                            "'{}' has no attribute '{}'",
                            self.ir.entities[id as usize].name, name.name
                        ),
                    );
                    STy::Unknown
                }
            },
            STy::Select(entities) => {
                if !entities
                    .iter()
                    .any(|&e| self.has_attribute_in_family(e, &name.name))
                {
                    self.error(
                        name.span,
                        format!("no entity of the select has an attribute '{}'", name.name),
                    );
                }
                STy::Unknown
            }
            _ => STy::Unknown,
        }
    }
}

fn param_count(params: &[ast::FormalParam]) -> usize {
    params.iter().map(|p| p.names.len()).sum()
}

fn builtin(table: &[(&str, usize)], name: &str) -> Option<usize> {
    table
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, a)| *a)
}
