// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Schema interfaces: `USE FROM` and `REFERENCE FROM` (ISO 10303-11,
//! clause 11).
//!
//! A schema with interfaces is compiled as its *long form*: one schema
//! holding its own declarations, the items it interfaces (renamed with
//! `AS` where requested) and, transitively, every declaration those items
//! depend on (implicit interfacing, 11.4). Global rules of other schemas
//! are included when every entity they apply to is included, and
//! `SUPERTYPE OF` / `SUBTYPE_CONSTRAINT` references to entities left out
//! are pruned, as in a long-form conversion.
//!
//! Declarations keep their original names; an `AS` rename becomes an
//! alias resolving to the original. Two different declarations with the
//! same original name cannot be merged and are reported.

use std::collections::{HashMap, HashSet};

use ifcforge_express::ast::{self, Declaration, Expr, ExprKind, Stmt, SupertypeExpr, TypeSpec};

use crate::compile::Diagnostic;

/// An item of some schema: (schema index, item index), where item indices
/// cover the declarations first, then the constants.
type Item = (usize, usize);

/// Result of [`long_form`].
pub(crate) struct LongForm {
    pub schema: ast::Schema,
    /// `(alias, original name)` for items renamed with `AS`.
    pub aliases: Vec<(String, String)>,
    /// Original names of entities interfaced only with `REFERENCE FROM`
    /// (not independently instantiable in the target schema).
    pub referenced_only: Vec<String>,
}

fn key(s: &str) -> String {
    s.to_ascii_uppercase()
}

struct Builder<'a> {
    schemas: &'a [ast::Schema],
    by_name: HashMap<String, usize>,
    /// Per schema: visible name -> item, once computed.
    visible: Vec<Option<HashMap<String, Item>>>,
    in_progress: Vec<bool>,
    diags: Vec<Diagnostic>,
}

impl<'a> Builder<'a> {
    fn item_count(&self, s: usize) -> usize {
        self.schemas[s].declarations.len() + self.schemas[s].constants.len()
    }

    fn item_name(&self, (s, i): Item) -> &'a ast::Ident {
        let schema = &self.schemas[s];
        match schema.declarations.get(i) {
            Some(d) => d.name(),
            None => &schema.constants[i - schema.declarations.len()].name,
        }
    }

    fn is_entity(&self, (s, i): Item) -> bool {
        matches!(
            self.schemas[s].declarations.get(i),
            Some(Declaration::Entity(_))
        )
    }

    /// Entities and defined types: what `USE FROM` interfaces (11.4.1).
    fn is_named_type(&self, (s, i): Item) -> bool {
        matches!(
            self.schemas[s].declarations.get(i),
            Some(Declaration::Entity(_) | Declaration::Type(_))
        )
    }

    /// Names visible in schema `s`: its own items and those it interfaces.
    fn visible(&mut self, s: usize) -> HashMap<String, Item> {
        if let Some(v) = &self.visible[s] {
            return v.clone();
        }
        let mut out = HashMap::new();
        for i in 0..self.item_count(s) {
            out.insert(key(&self.item_name((s, i)).name), (s, i));
        }
        if self.in_progress[s] {
            // Mutually interfacing schemas: own items only on the cycle.
            return out;
        }
        self.in_progress[s] = true;
        for (name, item, _) in self.interfaced(s) {
            out.entry(name).or_insert(item);
        }
        self.in_progress[s] = false;
        self.visible[s] = Some(out.clone());
        out
    }

    /// Items interfaced by schema `s`: (visible name, item, USE?).
    fn interfaced(&mut self, s: usize) -> Vec<(String, Item, bool)> {
        let mut out = Vec::new();
        for intf in &self.schemas[s].interfaces {
            let Some(&from) = self.by_name.get(&key(&intf.schema.name)) else {
                self.diags.push(Diagnostic {
                    message: format!("unknown schema '{}'", intf.schema.name),
                    span: intf.schema.span,
                });
                continue;
            };
            let is_use = intf.kind == ast::InterfaceKind::Use;
            let source = self.visible(from);
            match &intf.items {
                None => {
                    for (name, item) in source {
                        // USE FROM without a list imports named types only.
                        if !is_use || self.is_named_type(item) {
                            out.push((name, item, is_use));
                        }
                    }
                }
                Some(items) => {
                    for it in items {
                        match source.get(&key(&it.name.name)) {
                            Some(&item) => {
                                if is_use && !self.is_named_type(item) {
                                    self.diags.push(Diagnostic {
                                        message: format!(
                                            "USE FROM can only interface entities and types; '{}' is neither",
                                            it.name.name
                                        ),
                                        span: it.name.span,
                                    });
                                }
                                let visible = it.rename.as_ref().unwrap_or(&it.name);
                                out.push((key(&visible.name), item, is_use));
                            }
                            None => self.diags.push(Diagnostic {
                                message: format!(
                                    "'{}' is not declared in or interfaced into schema '{}'",
                                    it.name.name, intf.schema.name
                                ),
                                span: it.name.span,
                            }),
                        }
                    }
                }
            }
        }
        out
    }

    /// Items referenced by `item`, resolved in its home schema.
    fn dependencies(&mut self, (s, i): Item) -> Vec<Item> {
        let schema = &self.schemas[s];
        let mut names = Vec::new();
        match schema.declarations.get(i) {
            Some(d) => decl_names(d, &mut names),
            None => {
                let k = &schema.constants[i - schema.declarations.len()];
                spec_names(&k.ty, &mut names);
                expr_names(&k.value, &mut names, 0);
            }
        }
        let scope = self.visible(s);
        names
            .iter()
            .filter_map(|n| scope.get(&key(n)).copied())
            .collect()
    }
}

/// Builds the long form of `syntax.schemas[target]`.
pub(crate) fn long_form(syntax: &ast::Syntax, target: usize) -> Result<LongForm, Vec<Diagnostic>> {
    let schemas = &syntax.schemas;
    let n = schemas.len();
    let mut b = Builder {
        schemas,
        by_name: schemas
            .iter()
            .enumerate()
            .map(|(i, s)| (key(&s.name.name), i))
            .collect(),
        visible: vec![None; n],
        in_progress: vec![false; n],
        diags: Vec::new(),
    };

    // Roots: the target's own items and the items it interfaces.
    let mut included: HashSet<Item> = (0..b.item_count(target)).map(|i| (target, i)).collect();
    let mut aliases = Vec::new();
    let mut used = HashSet::new();
    let mut referenced = HashSet::new();
    for (name, item, is_use) in b.interfaced(target) {
        included.insert(item);
        let original = &b.item_name(item).name;
        if key(original) != name {
            aliases.push((name.clone(), original.clone()));
        }
        if b.is_entity(item) {
            if is_use {
                used.insert(item);
            } else {
                referenced.insert(item);
            }
        }
    }
    let referenced_only: Vec<String> = referenced
        .difference(&used)
        .map(|&i| b.item_name(i).name.clone())
        .collect();
    // Implicit interfacing: everything the included items depend on, plus
    // the rules of other schemas whose entities are all included.
    let mut queue: Vec<Item> = included.iter().copied().collect();
    loop {
        while let Some(item) = queue.pop() {
            for dep in b.dependencies(item) {
                if included.insert(dep) {
                    queue.push(dep);
                }
            }
        }
        for (s, schema) in schemas.iter().enumerate() {
            if s == target {
                continue;
            }
            for (i, d) in schema.declarations.iter().enumerate() {
                let Declaration::Rule(r) = d else { continue };
                if included.contains(&(s, i)) {
                    continue;
                }
                let scope = b.visible(s);
                let all_in = r.entities.iter().all(|e| {
                    scope
                        .get(&key(&e.name))
                        .is_some_and(|it| included.contains(it))
                });
                if all_in && !r.entities.is_empty() {
                    included.insert((s, i));
                    queue.push((s, i));
                }
            }
        }
        if queue.is_empty() {
            break;
        }
    }

    // Assemble, target first, then other schemas in source order.
    let mut items: Vec<Item> = included.into_iter().collect();
    items.sort_by_key(|&(s, i)| (s != target, s, i));
    let mut names: HashMap<String, Item> = HashMap::new();
    let mut out = ast::Schema {
        name: schemas[target].name.clone(),
        version: schemas[target].version.clone(),
        interfaces: schemas[target].interfaces.clone(),
        constants: Vec::new(),
        declarations: Vec::new(),
        span: schemas[target].span,
    };
    for &item in &items {
        let ident = b.item_name(item);
        if let Some(&other) = names.get(&key(&ident.name)) {
            if other != item && other.0 != target {
                b.diags.push(Diagnostic {
                    message: format!(
                        "'{}' of schema '{}' clashes with the one of schema '{}'",
                        ident.name, schemas[item.0].name.name, schemas[other.0].name.name
                    ),
                    span: ident.span,
                });
            }
            if item.0 != target {
                continue;
            }
        }
        names.insert(key(&ident.name), item);
        let (s, i) = item;
        match schemas[s].declarations.get(i) {
            Some(d) => out.declarations.push(d.clone()),
            None => out
                .constants
                .push(schemas[s].constants[i - schemas[s].declarations.len()].clone()),
        }
    }
    // Long-form pruning of references to subtypes that were left out.
    let entities: HashSet<String> = out
        .declarations
        .iter()
        .filter(|d| matches!(d, Declaration::Entity(_)))
        .map(|d| key(&d.name().name))
        .collect();
    for d in &mut out.declarations {
        match d {
            Declaration::Entity(e) => {
                e.supertype = match e.supertype.take() {
                    Some(ast::SupertypeConstraint::Supertype(x)) => {
                        prune(x, &entities).map(ast::SupertypeConstraint::Supertype)
                    }
                    Some(ast::SupertypeConstraint::AbstractSupertype(Some(x))) => Some(
                        ast::SupertypeConstraint::AbstractSupertype(prune(x, &entities)),
                    ),
                    other => other,
                };
            }
            Declaration::SubtypeConstraint(c) => {
                c.total_over.retain(|t| entities.contains(&key(&t.name)));
                c.expr = c.expr.take().and_then(|x| prune(x, &entities));
            }
            _ => {}
        }
    }
    if !b.diags.is_empty() {
        return Err(b.diags);
    }
    Ok(LongForm {
        schema: out,
        aliases,
        referenced_only,
    })
}

fn prune(e: SupertypeExpr, keep: &HashSet<String>) -> Option<SupertypeExpr> {
    let group = |v: Vec<SupertypeExpr>| -> Vec<SupertypeExpr> {
        v.into_iter().filter_map(|x| prune(x, keep)).collect()
    };
    match e {
        SupertypeExpr::Entity(i) => keep
            .contains(&key(&i.name))
            .then_some(SupertypeExpr::Entity(i)),
        SupertypeExpr::OneOf(v) => Some(group(v))
            .filter(|v| !v.is_empty())
            .map(SupertypeExpr::OneOf),
        SupertypeExpr::And(v) => Some(group(v))
            .filter(|v| !v.is_empty())
            .map(SupertypeExpr::And),
        SupertypeExpr::AndOr(v) => Some(group(v))
            .filter(|v| !v.is_empty())
            .map(SupertypeExpr::AndOr),
    }
}

// ---------------------------------------------------------------------------
// Names referenced by declarations (over-approximation: every identifier
// that may name a schema item; local names that happen to match one only
// pull in an extra declaration).
// ---------------------------------------------------------------------------

fn decl_names(d: &Declaration, out: &mut Vec<String>) {
    match d {
        Declaration::Type(t) => {
            spec_names(&t.underlying, out);
            for r in &t.where_rules {
                expr_names(&r.expr, out, 0);
            }
        }
        Declaration::Entity(e) => {
            out.extend(e.subtype_of.iter().map(|s| s.name.clone()));
            for a in &e.explicit {
                attr_name(&a.name, out);
                spec_names(&a.ty, out);
            }
            for a in &e.derived {
                attr_name(&a.name, out);
                spec_names(&a.ty, out);
                expr_names(&a.expr, out, 0);
            }
            for a in &e.inverse {
                attr_name(&a.name, out);
                out.push(a.entity.name.clone());
                if let Some(f) = &a.for_entity {
                    out.push(f.name.clone());
                }
                if let Some(b) = a.aggregate.as_ref().and_then(|a| a.bounds.as_ref()) {
                    expr_names(&b.lower, out, 0);
                    expr_names(&b.upper, out, 0);
                }
            }
            for u in &e.unique {
                out.extend(
                    u.attributes
                        .iter()
                        .filter_map(|r| r.entity.as_ref())
                        .map(|e| e.name.clone()),
                );
            }
            for r in &e.where_rules {
                expr_names(&r.expr, out, 0);
            }
        }
        Declaration::Function(f) => {
            for p in &f.params {
                spec_names(&p.ty, out);
            }
            spec_names(&f.return_type, out);
            head_names(&f.head, out);
            stmts_names(&f.body, out, 0);
        }
        Declaration::Procedure(p) => {
            for x in &p.params {
                spec_names(&x.ty, out);
            }
            head_names(&p.head, out);
            stmts_names(&p.body, out, 0);
        }
        Declaration::Rule(r) => {
            out.extend(r.entities.iter().map(|e| e.name.clone()));
            head_names(&r.head, out);
            stmts_names(&r.body, out, 0);
            for w in &r.where_rules {
                expr_names(&w.expr, out, 0);
            }
        }
        Declaration::SubtypeConstraint(c) => {
            out.push(c.entity.name.clone());
        }
    }
}

fn attr_name(n: &ast::AttributeName, out: &mut Vec<String>) {
    if let ast::AttributeName::Redeclared { entity, .. } = n {
        out.push(entity.name.clone());
    }
}

fn head_names(h: &ast::AlgorithmHead, out: &mut Vec<String>) {
    for d in &h.declarations {
        decl_names(d, out);
    }
    for k in &h.constants {
        spec_names(&k.ty, out);
        expr_names(&k.value, out, 0);
    }
    for l in &h.locals {
        spec_names(&l.ty, out);
        if let Some(i) = &l.init {
            expr_names(i, out, 0);
        }
    }
}

fn spec_names(t: &TypeSpec, out: &mut Vec<String>) {
    match t {
        TypeSpec::Named { name } => out.push(name.name.clone()),
        TypeSpec::Aggregation(a) => {
            if let Some(b) = &a.bounds {
                expr_names(&b.lower, out, 0);
                expr_names(&b.upper, out, 0);
            }
            spec_names(&a.element, out);
        }
        TypeSpec::Aggregate { of, .. } => spec_names(of, out),
        TypeSpec::Enumeration(e) => out.extend(e.based_on.iter().map(|b| b.name.clone())),
        TypeSpec::Select(s) => {
            out.extend(s.based_on.iter().map(|b| b.name.clone()));
            out.extend(s.items.iter().map(|i| i.name.clone()));
        }
        TypeSpec::Simple(ast::SimpleType::Real { precision: Some(p) }) => expr_names(p, out, 0),
        TypeSpec::Simple(
            ast::SimpleType::String { width: Some(w) } | ast::SimpleType::Binary { width: Some(w) },
        ) => expr_names(&w.width, out, 0),
        TypeSpec::Simple(_) | TypeSpec::Generic { .. } | TypeSpec::GenericEntity { .. } => {}
    }
}

/// Expressions are trees built by a depth-limited parser; the guard only
/// protects against hand-built ASTs.
fn expr_names(e: &Expr, out: &mut Vec<String>, depth: u32) {
    if depth > 256 {
        return;
    }
    let d = depth + 1;
    match &e.kind {
        ExprKind::Ref { name } => out.push(name.name.clone()),
        ExprKind::Call { function, args } => {
            out.push(function.name.clone());
            for a in args {
                expr_names(a, out, d);
            }
        }
        ExprKind::Attribute { base, .. } => expr_names(base, out, d),
        ExprKind::Group { base, entity } => {
            out.push(entity.name.clone());
            expr_names(base, out, d);
        }
        ExprKind::Index { base, low, high } => {
            expr_names(base, out, d);
            expr_names(low, out, d);
            if let Some(h) = high {
                expr_names(h, out, d);
            }
        }
        ExprKind::Unary { operand, .. } => expr_names(operand, out, d),
        ExprKind::Binary { lhs, rhs, .. } => {
            expr_names(lhs, out, d);
            expr_names(rhs, out, d);
        }
        ExprKind::Aggregate { elements } => {
            for el in elements {
                expr_names(&el.value, out, d);
                if let Some(r) = &el.repeat {
                    expr_names(r, out, d);
                }
            }
        }
        ExprKind::Interval {
            low, item, high, ..
        } => {
            expr_names(low, out, d);
            expr_names(item, out, d);
            expr_names(high, out, d);
        }
        ExprKind::Query {
            source, condition, ..
        } => {
            expr_names(source, out, d);
            expr_names(condition, out, d);
        }
        _ => {}
    }
}

fn stmts_names(body: &[Stmt], out: &mut Vec<String>, depth: u32) {
    if depth > 256 {
        return;
    }
    let d = depth + 1;
    for s in body {
        match s {
            Stmt::Alias { target, body, .. } => {
                expr_names(target, out, 0);
                stmts_names(body, out, d);
            }
            Stmt::Assign { target, value } => {
                expr_names(target, out, 0);
                expr_names(value, out, 0);
            }
            Stmt::Case {
                selector,
                actions,
                otherwise,
            } => {
                expr_names(selector, out, 0);
                for a in actions {
                    for l in &a.labels {
                        expr_names(l, out, 0);
                    }
                    stmts_names(std::slice::from_ref(&a.stmt), out, d);
                }
                if let Some(o) = otherwise {
                    stmts_names(std::slice::from_ref(o), out, d);
                }
            }
            Stmt::Compound { body } => stmts_names(body, out, d),
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                expr_names(condition, out, 0);
                stmts_names(then_branch, out, d);
                stmts_names(else_branch, out, d);
            }
            Stmt::Call { procedure, args } => {
                out.push(procedure.name.clone());
                for a in args {
                    expr_names(a, out, 0);
                }
            }
            Stmt::Repeat { control, body } => {
                if let Some(i) = &control.increment {
                    expr_names(&i.from, out, 0);
                    expr_names(&i.to, out, 0);
                    if let Some(b) = &i.by {
                        expr_names(b, out, 0);
                    }
                }
                for c in [&control.while_cond, &control.until_cond]
                    .into_iter()
                    .flatten()
                {
                    expr_names(c, out, 0);
                }
                stmts_names(body, out, d);
            }
            Stmt::Return { value: Some(v) } => expr_names(v, out, 0),
            Stmt::Return { value: None } | Stmt::Escape | Stmt::Null | Stmt::Skip => {}
        }
    }
}
