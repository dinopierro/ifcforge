// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Turns a parsed EXPRESS schema into the [`SchemaIr`]: resolves every name,
//! checks the schema for semantic errors, flattens inheritance into the
//! Part 21 attribute layout and precomputes select leaves and enumeration
//! items.

use std::collections::HashMap;

use ifcforge_express::Span;
use ifcforge_express::ast::{self, AggregationKind, AttributeName, ExprKind, TypeSpec};

use crate::ir::*;

/// A semantic error found while compiling a schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub message: String,
    pub span: Span,
}

impl Diagnostic {
    /// Formats the diagnostic as `line:column: message`.
    pub fn display_with(&self, source: &str) -> String {
        let pos = ifcforge_express::LineIndex::new(source).line_col(self.span.start);
        format!("{pos}: {}", self.message)
    }
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Compiles a schema that does not interface other schemas, strictly.
/// For schemas with `USE FROM` / `REFERENCE FROM`, use [`compile_in`].
pub fn compile(schema: &ast::Schema) -> Result<SchemaIr, Vec<Diagnostic>> {
    compile_with(schema, false).map(|(ir, _)| ir)
}

/// Compiles schema `name` of a parsed EXPRESS source, resolving its
/// interfaces against the other schemas of `syntax` (long form).
/// `lenient` as in [`compile_with`].
pub fn compile_in(
    syntax: &ast::Syntax,
    name: &str,
    lenient: bool,
) -> Result<(SchemaIr, Vec<Diagnostic>), Vec<Diagnostic>> {
    let Some(target) = syntax
        .schemas
        .iter()
        .position(|s| s.name.name.eq_ignore_ascii_case(name))
    else {
        return Err(vec![Diagnostic {
            message: format!("no schema named '{name}'"),
            span: Span::default(),
        }]);
    };
    let schema = &syntax.schemas[target];
    if schema.interfaces.is_empty() {
        return compile_core(schema, &[], &[], lenient);
    }
    let lf = crate::interface::long_form(syntax, target)?;
    compile_core(&lf.schema, &lf.aliases, &lf.referenced_only, lenient)
}

/// Compiles one schema. With `lenient`, errors found inside expressions
/// (WHERE rules, derived attributes, functions, global rules), which do not
/// affect how instances are read, are returned as warnings instead.
/// Errors in declarations always fail.
///
/// Interfaces to other schemas cannot be resolved here and are reported as
/// unknown schemas: use [`compile_in`] for them.
pub fn compile_with(
    schema: &ast::Schema,
    lenient: bool,
) -> Result<(SchemaIr, Vec<Diagnostic>), Vec<Diagnostic>> {
    if schema.interfaces.is_empty() {
        return compile_core(schema, &[], &[], lenient);
    }
    let syntax = ast::Syntax {
        schemas: vec![schema.clone()],
    };
    compile_in(&syntax, &schema.name.name, lenient)
}

fn compile_core(
    schema: &ast::Schema,
    aliases: &[(String, String)],
    referenced_only: &[String],
    lenient: bool,
) -> Result<(SchemaIr, Vec<Diagnostic>), Vec<Diagnostic>> {
    let mut c = Compiler::new(schema);
    c.aliases = aliases;
    let mut ir = c.run();
    for e in &mut ir.entities {
        e.referenced_only = referenced_only
            .iter()
            .any(|r| r.eq_ignore_ascii_case(&e.name));
    }
    let mut errors = std::mem::take(&mut c.diags);
    let mut warnings = Vec::new();
    // Names inside expressions need the resolved schema; skip the pass if
    // declarations are already broken, to avoid cascades of errors.
    if errors.is_empty() {
        let found = crate::check::check(&ir);
        if lenient {
            warnings = found;
        } else {
            errors = found;
        }
    }
    for d in [&mut errors, &mut warnings] {
        // Attribute types are resolved both for the layout and for the
        // entity itself: report each problem once, in source order.
        d.sort_by(|a, b| (a.span.start, &a.message).cmp(&(b.span.start, &b.message)));
        d.dedup();
    }
    if errors.is_empty() {
        Ok((ir, warnings))
    } else {
        Err(errors)
    }
}

/// Result of evaluating a constant integer expression.
enum Eval {
    Value(i64),
    /// Depends on something only known at run time.
    NotConstant,
    Error(String),
}

#[derive(Clone, Copy)]
enum Named {
    Type(TypeId),
    Entity(EntityId),
    Other,
}

#[derive(Clone, Copy, PartialEq)]
enum Visit {
    No,
    InProgress,
    Done,
}

struct Compiler<'a> {
    schema: &'a ast::Schema,
    /// `(alias, original)` names of items interfaced with `AS`.
    aliases: &'a [(String, String)],
    types: Vec<&'a ast::TypeDecl>,
    entities: Vec<&'a ast::EntityDecl>,
    names: HashMap<String, Named>,
    constants: HashMap<String, &'a ast::Expr>,
    diags: Vec<Diagnostic>,
    /// Per entity: resolved supertypes and layout, filled in dependency order.
    supertypes: Vec<Vec<EntityId>>,
    layouts: Vec<Vec<Slot>>,
    visit: Vec<Visit>,
    /// Resolved defined types, available once entities are processed.
    resolved_types: Vec<DefinedType>,
    /// Name of the declaration being resolved, for diagnostics on type
    /// specifications (which carry no position of their own).
    current_span: Span,
}

fn upper(s: &str) -> String {
    s.to_ascii_uppercase()
}

impl<'a> Compiler<'a> {
    fn new(schema: &'a ast::Schema) -> Self {
        let mut types = Vec::new();
        let mut entities = Vec::new();
        for d in &schema.declarations {
            match d {
                ast::Declaration::Type(t) => types.push(t),
                ast::Declaration::Entity(e) => entities.push(e),
                _ => {}
            }
        }
        types.sort_by(|a, b| cmp_names(&a.name.name, &b.name.name));
        entities.sort_by(|a, b| cmp_names(&a.name.name, &b.name.name));
        let n = entities.len();
        Self {
            schema,
            aliases: &[],
            types,
            entities,
            names: HashMap::new(),
            constants: HashMap::new(),
            diags: Vec::new(),
            supertypes: vec![Vec::new(); n],
            layouts: vec![Vec::new(); n],
            visit: vec![Visit::No; n],
            resolved_types: Vec::new(),
            current_span: Span::default(),
        }
    }

    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.diags.push(Diagnostic {
            message: message.into(),
            span,
        });
    }

    fn run(&mut self) -> SchemaIr {
        self.declare_names();
        self.check_constants();

        let mut types: Vec<DefinedType> = (0..self.types.len())
            .map(|i| self.defined_type(i as TypeId))
            .collect();
        compute_alias_ultimates(&mut types);
        compute_enumeration_items(&mut types);
        compute_select_leaves(&mut types);
        self.resolved_types = types;

        for id in 0..self.entities.len() {
            self.resolve_supertypes(id as EntityId);
        }
        for id in 0..self.entities.len() {
            self.layout(id as EntityId);
        }
        let mut entities: Vec<Entity> = (0..self.entities.len())
            .map(|i| self.entity(i as EntityId))
            .collect();
        for id in 0..entities.len() {
            for sup in entities[id].supertypes.clone() {
                let r = EntityRef {
                    id: id as EntityId,
                    name: entities[id].name.clone(),
                };
                entities[sup.id as usize].subtypes.push(r);
            }
        }

        let mut ir = SchemaIr {
            format: FORMAT_NAME.to_owned(),
            format_version: FORMAT_VERSION,
            name: self.schema.name.name.clone(),
            version: self.schema.version.clone(),
            types: std::mem::take(&mut self.resolved_types),
            entities,
            constants: self.schema.constants.clone(),
            functions: Vec::new(),
            procedures: Vec::new(),
            rules: Vec::new(),
            subtype_constraints: Vec::new(),
            interfaces: self.schema.interfaces.clone(),
            aliases: self
                .aliases
                .iter()
                .map(|(a, t)| NameAlias {
                    alias: a.clone(),
                    target: t.clone(),
                })
                .collect(),
        };
        for d in &self.schema.declarations {
            match d {
                ast::Declaration::Function(f) => ir.functions.push(f.clone()),
                ast::Declaration::Procedure(p) => ir.procedures.push(p.clone()),
                ast::Declaration::Rule(r) => {
                    for e in &r.entities {
                        self.entity_ref(e);
                    }
                    ir.rules.push(r.clone());
                }
                ast::Declaration::SubtypeConstraint(sc) => {
                    if let Some(c) = self.subtype_constraint(sc) {
                        if c.abstract_supertype {
                            ir.entities[c.entity.id as usize].is_abstract = true;
                        }
                        ir.subtype_constraints.push(c);
                    }
                }
                ast::Declaration::Type(_) | ast::Declaration::Entity(_) => {}
            }
        }
        ir
    }

    /// Registers every schema-level name (EXPRESS has a single namespace per
    /// schema) and reports duplicates.
    fn declare_names(&mut self) {
        let mut seen: HashMap<String, Span> = HashMap::new();
        let mut check = |c: &mut Self, ident: &ast::Ident| {
            if seen.insert(upper(&ident.name), ident.span).is_some() {
                c.error(
                    ident.span,
                    format!("'{}' is declared more than once", ident.name),
                );
            }
        };
        for k in &self.schema.constants {
            check(self, &k.name);
        }
        for d in &self.schema.declarations {
            check(self, d.name());
        }
        for (i, t) in self.types.iter().enumerate() {
            self.names
                .insert(upper(&t.name.name), Named::Type(i as TypeId));
        }
        for (i, e) in self.entities.iter().enumerate() {
            self.names
                .insert(upper(&e.name.name), Named::Entity(i as EntityId));
        }
        for d in &self.schema.declarations {
            self.names
                .entry(upper(&d.name().name))
                .or_insert(Named::Other);
        }
        for k in &self.schema.constants {
            self.names
                .entry(upper(&k.name.name))
                .or_insert(Named::Other);
            self.constants.insert(upper(&k.name.name), &k.value);
        }
        for (alias, original) in self.aliases {
            let target = self.names.get(&upper(original)).copied();
            match target {
                Some(t) if !self.names.contains_key(&upper(alias)) => {
                    self.names.insert(upper(alias), t);
                    if let Some(v) = self.constants.get(&upper(original)).copied() {
                        self.constants.insert(upper(alias), v);
                    }
                }
                _ => self.error(
                    self.schema.name.span,
                    format!("alias '{alias}' of '{original}' clashes with another name"),
                ),
            }
        }
    }

    // -----------------------------------------------------------------
    // Types
    // -----------------------------------------------------------------

    fn lookup(&self, name: &str) -> Option<Named> {
        self.names.get(&upper(name)).copied()
    }

    fn named(&mut self, ident: &ast::Ident) -> Option<TypeRef> {
        match self.lookup(&ident.name) {
            Some(Named::Type(id)) => Some(TypeRef::Defined {
                id,
                name: self.types[id as usize].name.name.clone(),
            }),
            Some(Named::Entity(id)) => Some(TypeRef::Entity {
                id,
                name: self.entities[id as usize].name.name.clone(),
            }),
            Some(Named::Other) => {
                self.error(
                    ident.span,
                    format!("'{}' is not a type or entity", ident.name),
                );
                None
            }
            None => {
                self.error(ident.span, format!("unknown type '{}'", ident.name));
                None
            }
        }
    }

    fn entity_ref(&mut self, ident: &ast::Ident) -> Option<EntityRef> {
        match self.lookup(&ident.name) {
            Some(Named::Entity(id)) => Some(EntityRef {
                id,
                name: self.entities[id as usize].name.name.clone(),
            }),
            Some(_) => {
                self.error(ident.span, format!("'{}' is not an entity", ident.name));
                None
            }
            None => {
                self.error(ident.span, format!("unknown entity '{}'", ident.name));
                None
            }
        }
    }

    fn type_id_ref(&mut self, ident: &ast::Ident) -> Option<TypeId> {
        match self.lookup(&ident.name) {
            Some(Named::Type(id)) => Some(id),
            _ => {
                self.error(ident.span, format!("unknown type '{}'", ident.name));
                None
            }
        }
    }

    /// Resolves a type. On error returns `None` after recording a diagnostic.
    fn resolve(&mut self, spec: &TypeSpec) -> Option<TypeRef> {
        Some(match spec {
            TypeSpec::Simple(s) => match s {
                ast::SimpleType::Binary { width } => TypeRef::Binary {
                    width: width.as_ref().map(|w| self.width(w)),
                },
                ast::SimpleType::Boolean => TypeRef::Boolean,
                ast::SimpleType::Integer => TypeRef::Integer,
                ast::SimpleType::Logical => TypeRef::Logical,
                ast::SimpleType::Number => TypeRef::Number,
                ast::SimpleType::Real { precision } => TypeRef::Real {
                    precision: precision.as_ref().map(|p| self.bound(p)),
                },
                ast::SimpleType::String { width } => TypeRef::String {
                    width: width.as_ref().map(|w| self.width(w)),
                },
            },
            TypeSpec::Named { name } => self.named(name)?,
            TypeSpec::Aggregation(a) => {
                let (lower, upper) = match &a.bounds {
                    Some(b) => {
                        let (lower, upper) = (self.bound(&b.lower), self.bound(&b.upper));
                        self.check_bounds(a.kind, b, &lower, &upper);
                        (lower, upper)
                    }
                    // Unspecified bounds mean [0:?] (ISO 10303-11, 8.2).
                    None => (Bound::Fixed(0), Bound::Unbounded),
                };
                TypeRef::Aggregation(Box::new(Aggregation {
                    aggregation: a.kind,
                    lower,
                    upper,
                    optional: a.optional,
                    unique: a.unique,
                    element: self.resolve(&a.element)?,
                }))
            }
            // ISO 10303-11, 8.5: generalized types only type the formal
            // parameters (and related declarations) of algorithms, never
            // attributes or defined types.
            TypeSpec::Generic { label: l }
            | TypeSpec::GenericEntity { label: l }
            | TypeSpec::Aggregate { label: l, .. } => {
                let what = match spec {
                    TypeSpec::Generic { .. } => "GENERIC",
                    TypeSpec::GenericEntity { .. } => "GENERIC_ENTITY",
                    _ => "AGGREGATE",
                };
                let span = l.as_ref().map(|l| l.span).unwrap_or(self.current_span);
                self.error(
                    span,
                    format!("{what} is only allowed for parameters of functions and procedures"),
                );
                return None;
            }
            TypeSpec::Enumeration(_) | TypeSpec::Select(_) => {
                // The parser only produces these as the underlying type of a
                // TYPE declaration, handled by `defined_type`.
                return None;
            }
        })
    }

    /// ISO 10303-11, 8.2: bounds of ARRAY are finite, those of BAG, LIST
    /// and SET are not negative, and the upper bound is not below the lower.
    fn check_bounds(
        &mut self,
        kind: AggregationKind,
        b: &ast::Bounds,
        lower: &Bound,
        upper: &Bound,
    ) {
        if kind == AggregationKind::Array {
            if matches!(lower, Bound::Unbounded) || matches!(upper, Bound::Unbounded) {
                self.error(b.upper.span, "ARRAY bounds must be finite");
            }
        } else if let Bound::Fixed(l) = lower {
            if *l < 0 {
                self.error(b.lower.span, format!("lower bound {l} is negative"));
            }
        } else if matches!(lower, Bound::Unbounded) {
            self.error(b.lower.span, "the lower bound cannot be '?'");
        }
        if let (Bound::Fixed(l), Bound::Fixed(u)) = (lower, upper) {
            if u < l {
                self.error(
                    b.upper.span,
                    format!("upper bound {u} is less than lower bound {l}"),
                );
            }
        }
    }

    fn width(&mut self, w: &ast::WidthSpec) -> Width {
        Width {
            width: self.bound(&w.width),
            fixed: w.fixed,
        }
    }

    fn bound(&mut self, e: &ast::Expr) -> Bound {
        if matches!(e.kind, ExprKind::Indeterminate) {
            return Bound::Unbounded;
        }
        match self.eval_int(e, &mut Vec::new()) {
            Eval::Value(v) => Bound::Fixed(v),
            Eval::NotConstant => Bound::Expr(Box::new(e.clone())),
            Eval::Error(m) => {
                self.error(e.span, m);
                Bound::Expr(Box::new(e.clone()))
            }
        }
    }

    /// Evaluates constant integer expressions (literals, schema constants and
    /// integer arithmetic). Anything else is left for run time; arithmetic
    /// that cannot succeed (division by zero, overflow, circular constants)
    /// is an error.
    fn eval_int(&self, e: &ast::Expr, visiting: &mut Vec<String>) -> Eval {
        if visiting.len() > 64 {
            return Eval::NotConstant;
        }
        let value = |r: Eval| match r {
            Eval::Value(v) => Ok(v),
            other => Err(other),
        };
        match &e.kind {
            ExprKind::Integer { value } => Eval::Value(*value),
            ExprKind::Unary { op, operand } => {
                let v = match value(self.eval_int(operand, visiting)) {
                    Ok(v) => v,
                    Err(other) => return other,
                };
                match op {
                    ast::UnaryOp::Minus => v
                        .checked_neg()
                        .map_or(Eval::Error("integer overflow".into()), Eval::Value),
                    ast::UnaryOp::Plus => Eval::Value(v),
                    ast::UnaryOp::Not => Eval::NotConstant,
                }
            }
            ExprKind::Ref { name } => {
                let k = upper(&name.name);
                let Some(value) = self.constants.get(&k).copied() else {
                    return Eval::NotConstant;
                };
                if visiting.contains(&k) {
                    return Eval::Error(format!(
                        "constant '{}' is defined in terms of itself",
                        name.name
                    ));
                }
                visiting.push(k);
                let r = self.eval_int(value, visiting);
                visiting.pop();
                r
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let a = match value(self.eval_int(lhs, visiting)) {
                    Ok(v) => v,
                    Err(other) => return other,
                };
                let b = match value(self.eval_int(rhs, visiting)) {
                    Ok(v) => v,
                    Err(other) => return other,
                };
                let r = match op {
                    ast::BinaryOp::Add => a.checked_add(b),
                    ast::BinaryOp::Sub => a.checked_sub(b),
                    ast::BinaryOp::Mul => a.checked_mul(b),
                    ast::BinaryOp::IntDiv | ast::BinaryOp::Mod if b == 0 => {
                        return Eval::Error("division by zero".into());
                    }
                    ast::BinaryOp::IntDiv => a.checked_div(b),
                    ast::BinaryOp::Mod => a.checked_rem(b),
                    _ => return Eval::NotConstant,
                };
                r.map_or(Eval::Error("integer overflow".into()), Eval::Value)
            }
            _ => Eval::NotConstant,
        }
    }

    /// Schema constants must not be defined in terms of themselves, and
    /// integer arithmetic on constants must succeed.
    fn check_constants(&mut self) {
        let mut bad = Vec::new();
        for k in &self.schema.constants {
            let mut visiting = vec![upper(&k.name.name)];
            if let Eval::Error(m) = self.eval_int(&k.value, &mut visiting) {
                let m = if m.starts_with("constant") {
                    m
                } else {
                    format!("constant '{}': {m}", k.name.name)
                };
                self.error(k.name.span, m);
                bad.push(upper(&k.name.name));
            }
        }
        // Already reported: uses of these constants are left for run time.
        for b in bad {
            self.constants.remove(&b);
        }
    }

    /// Reports names listed twice (case-insensitively) in `names`.
    fn no_duplicates(&mut self, names: &[ast::Ident], what: &str) {
        let mut seen = std::collections::HashSet::new();
        for n in names {
            if !seen.insert(upper(&n.name)) {
                self.error(n.span, format!("'{}' is listed twice in {what}", n.name));
            }
        }
    }

    fn defined_type(&mut self, id: TypeId) -> DefinedType {
        let decl = self.types[id as usize];
        match &decl.underlying {
            TypeSpec::Enumeration(e) => self.no_duplicates(&e.items, "the enumeration"),
            TypeSpec::Select(s) => self.no_duplicates(&s.items, "the select"),
            _ => {}
        }
        let underlying = match &decl.underlying {
            TypeSpec::Enumeration(e) => Underlying::Enumeration {
                extensible: e.extensible,
                based_on: e.based_on.as_ref().and_then(|b| self.type_id_ref(b)),
                items: e.items.iter().map(|i| i.name.clone()).collect(),
                all_items: Vec::new(),
            },
            TypeSpec::Select(s) => {
                let items = s.items.iter().filter_map(|i| self.named(i)).collect();
                Underlying::Select {
                    extensible: s.extensible,
                    generic_entity: s.generic_entity,
                    based_on: s.based_on.as_ref().and_then(|b| self.type_id_ref(b)),
                    items,
                    leaves: Vec::new(),
                }
            }
            other => {
                self.current_span = decl.name.span;
                let ty = self
                    .resolve(other)
                    .unwrap_or(TypeRef::Generic { label: None });
                Underlying::Alias {
                    ultimate: ty.clone(),
                    ty,
                }
            }
        };
        // BASED_ON must name a type of the same kind.
        let base_ok = match &underlying {
            Underlying::Enumeration {
                based_on: Some(b), ..
            } => matches!(
                &self.types[*b as usize].underlying,
                TypeSpec::Enumeration(_)
            ),
            Underlying::Select {
                based_on: Some(b), ..
            } => matches!(&self.types[*b as usize].underlying, TypeSpec::Select(_)),
            _ => true,
        };
        if !base_ok {
            self.error(
                decl.name.span,
                "BASED_ON must refer to a type of the same kind",
            );
        }
        DefinedType {
            id,
            name: decl.name.name.clone(),
            underlying,
            where_rules: decl.where_rules.clone(),
        }
    }

    // -----------------------------------------------------------------
    // Entities
    // -----------------------------------------------------------------

    fn resolve_supertypes(&mut self, id: EntityId) {
        let decl = self.entities[id as usize];
        let mut sups = Vec::new();
        for s in &decl.subtype_of {
            if let Some(r) = self.entity_ref(s) {
                if sups.contains(&r.id) {
                    self.error(s.span, format!("'{}' listed twice as supertype", s.name));
                } else {
                    sups.push(r.id);
                }
            }
        }
        self.supertypes[id as usize] = sups;
    }

    /// Computes the Part 21 layout of `id`, after those of its supertypes.
    fn layout(&mut self, id: EntityId) {
        match self.visit[id as usize] {
            Visit::Done => return,
            Visit::InProgress => {
                let decl = self.entities[id as usize];
                self.error(
                    decl.name.span,
                    format!("'{}' inherits from itself", decl.name.name),
                );
                return;
            }
            Visit::No => {}
        }
        self.visit[id as usize] = Visit::InProgress;
        let mut slots: Vec<Slot> = Vec::new();
        for sup in self.supertypes[id as usize].clone() {
            self.layout(sup);
            for s in &self.layouts[sup as usize] {
                // An attribute reached through several paths appears once.
                if !slots.iter().any(|x| x.origin == s.origin) {
                    slots.push(s.clone());
                }
            }
        }
        let decl = self.entities[id as usize];
        for attr in &decl.explicit {
            self.current_span = attr.name.visible_name().span;
            let Some(ty) = self.resolve(&attr.ty) else {
                continue;
            };
            match &attr.name {
                AttributeName::Simple { name } => {
                    let clash = slots
                        .iter()
                        .find(|s| s.name.eq_ignore_ascii_case(&name.name))
                        .map(|s| s.origin.entity);
                    if clash == Some(id) {
                        self.error(
                            name.span,
                            format!("attribute '{}' is declared more than once", name.name),
                        );
                    } else if clash.is_some() {
                        self.error(
                            name.span,
                            format!(
                                "attribute '{}' is already inherited; use SELF\\ to redeclare it",
                                name.name
                            ),
                        );
                    }
                    slots.push(Slot {
                        name: name.name.clone(),
                        origin: AttributeOrigin {
                            entity: id,
                            attribute: name.name.clone(),
                        },
                        ty,
                        optional: attr.optional,
                        derived: false,
                    });
                }
                AttributeName::Redeclared { attribute, .. } => {
                    if let Some(i) = self.redeclared_slot(id, &attr.name, &slots) {
                        self.check_redeclaration(attribute, &ty, attr.optional, &slots[i]);
                        let slot = &mut slots[i];
                        slot.ty = ty;
                        slot.optional = attr.optional;
                        slot.name = attr.name.visible_name().name.clone();
                    }
                }
            }
        }
        for d in &decl.derived {
            if let AttributeName::Redeclared { attribute, .. } = &d.name {
                if let Some(i) = self.redeclared_slot(id, &d.name, &slots) {
                    self.current_span = d.name.visible_name().span;
                    let ty = self.resolve(&d.ty);
                    if let Some(ty) = &ty {
                        self.check_redeclaration(attribute, ty, false, &slots[i]);
                    }
                    let slot = &mut slots[i];
                    slot.derived = true;
                    // A derived value is always computed, never omitted.
                    slot.optional = false;
                    slot.name = d.name.visible_name().name.clone();
                    if let Some(ty) = ty {
                        slot.ty = ty;
                    }
                }
            }
        }
        self.layouts[id as usize] = slots;
        self.visit[id as usize] = Visit::Done;
    }

    /// ISO 10303-11, 9.2.3.4: a redeclared attribute keeps or narrows the
    /// inherited type, and may turn OPTIONAL into mandatory but not the
    /// opposite.
    fn check_redeclaration(
        &mut self,
        attribute: &ast::Ident,
        ty: &TypeRef,
        optional: bool,
        inherited: &Slot,
    ) {
        if optional && !inherited.optional {
            self.error(
                attribute.span,
                format!(
                    "'{}' is mandatory in the supertype and cannot be redeclared OPTIONAL",
                    attribute.name
                ),
            );
        }
        if !self.specializes(ty, &inherited.ty, 0) {
            self.error(
                attribute.span,
                format!(
                    "redeclared type of '{}' ({}) is not a specialization of the inherited type ({})",
                    attribute.name,
                    type_name(ty),
                    type_name(&inherited.ty)
                ),
            );
        }
    }

    /// Whether `new` is `old` or a specialization of it (ISO 10303-11,
    /// 9.2.3.4 and the specialization rules of clause 8).
    fn specializes(&self, new: &TypeRef, old: &TypeRef, depth: u32) -> bool {
        if depth > 64 {
            return false;
        }
        if new == old {
            return true;
        }
        let d = depth + 1;
        match (new, old) {
            (_, TypeRef::Generic { .. }) => true,
            (
                TypeRef::Entity { .. } | TypeRef::GenericEntity { .. },
                TypeRef::GenericEntity { .. },
            ) => true,
            // A defined type specializes what its underlying type specializes.
            (TypeRef::Defined { id, .. }, _)
                if matches!(
                    &self.resolved_types[*id as usize].underlying,
                    Underlying::Alias { ty, .. } if self.specializes(ty, old, d)
                ) =>
            {
                true
            }
            (_, TypeRef::Defined { id: o, .. }) => {
                match &self.resolved_types[*o as usize].underlying {
                    // A select is specialized by any specialization of one of its
                    // items, or by a select whose items all qualify.
                    Underlying::Select {
                        leaves,
                        generic_entity,
                        ..
                    } => {
                        if *generic_entity && matches!(self.ultimate(new), TypeRef::Entity { .. }) {
                            return true;
                        }
                        if let TypeRef::Defined { id: n, .. } = new {
                            if let Underlying::Select {
                                leaves: nl,
                                based_on,
                                ..
                            } = &self.resolved_types[*n as usize].underlying
                            {
                                if *based_on == Some(*o)
                                    || nl
                                        .iter()
                                        .all(|l| leaves.iter().any(|ol| self.specializes(l, ol, d)))
                                {
                                    return true;
                                }
                            }
                        }
                        leaves.iter().any(|l| self.specializes(new, l, d))
                    }
                    // An enumeration is specialized by one based on it.
                    Underlying::Enumeration { .. } => self.enum_based_on(new, *o),
                    Underlying::Alias { .. } => false,
                }
            }
            (TypeRef::Entity { id: n, .. }, TypeRef::Entity { id: o, .. }) => self.inherits(*n, *o),
            (TypeRef::Integer | TypeRef::Real { .. }, TypeRef::Number) => true,
            (TypeRef::Integer, TypeRef::Real { .. }) => true,
            (TypeRef::Real { .. }, TypeRef::Real { precision: None }) => true,
            (TypeRef::Boolean, TypeRef::Logical) => true,
            (TypeRef::String { .. }, TypeRef::String { width: None })
            | (TypeRef::Binary { .. }, TypeRef::Binary { width: None }) => true,
            (TypeRef::Aggregation(n), TypeRef::Aggregation(o)) => {
                let kind_ok = n.aggregation == o.aggregation
                    || (n.aggregation == AggregationKind::Set
                        && o.aggregation == AggregationKind::Bag);
                kind_ok
                    && (!n.optional || o.optional)
                    && (n.unique || !o.unique)
                    && bound_within(&n.lower, &o.lower, true)
                    && bound_within(&n.upper, &o.upper, false)
                    && self.specializes(&n.element, &o.element, d)
            }
            (TypeRef::Aggregation(n), TypeRef::Aggregate { of, .. }) => {
                self.specializes(&n.element, of, d)
            }
            _ => false,
        }
    }

    /// Follows defined-type aliases to the underlying type.
    fn ultimate<'t>(&'t self, ty: &'t TypeRef) -> &'t TypeRef {
        match ty {
            TypeRef::Defined { id, .. } => match &self.resolved_types[*id as usize].underlying {
                Underlying::Alias { ultimate, .. } => ultimate,
                _ => ty,
            },
            _ => ty,
        }
    }

    /// Whether `ty` is an enumeration extending (BASED_ON, directly or not) `base`.
    fn enum_based_on(&self, ty: &TypeRef, base: TypeId) -> bool {
        let TypeRef::Defined { id, .. } = ty else {
            return false;
        };
        let mut cur = Some(*id);
        for _ in 0..=self.resolved_types.len() {
            match cur {
                Some(c) if c == base => return true,
                Some(c) => match &self.resolved_types[c as usize].underlying {
                    Underlying::Enumeration { based_on, .. } => cur = *based_on,
                    _ => return false,
                },
                None => return false,
            }
        }
        false
    }

    /// Finds the inherited slot targeted by `SELF\sup.attr` in `slots`.
    fn redeclared_slot(
        &mut self,
        id: EntityId,
        name: &AttributeName,
        slots: &[Slot],
    ) -> Option<usize> {
        let AttributeName::Redeclared {
            entity, attribute, ..
        } = name
        else {
            return None;
        };
        let sup = self.entity_ref(entity)?.id;
        if sup == id || !self.inherits(id, sup) {
            self.error(entity.span, format!("'{}' is not a supertype", entity.name));
            return None;
        }
        let origin = self.layouts[sup as usize]
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(&attribute.name))
            .map(|s| s.origin.clone());
        let Some(origin) = origin else {
            self.error(
                attribute.span,
                format!(
                    "'{}' has no explicit attribute '{}'",
                    entity.name, attribute.name
                ),
            );
            return None;
        };
        slots.iter().position(|s| s.origin == origin)
    }

    fn inherits(&self, id: EntityId, ancestor: EntityId) -> bool {
        let mut stack = self.supertypes[id as usize].clone();
        let mut guard = 0;
        while let Some(s) = stack.pop() {
            if s == ancestor {
                return true;
            }
            guard += 1;
            if guard > 100_000 {
                return false;
            }
            stack.extend_from_slice(&self.supertypes[s as usize]);
        }
        false
    }

    /// For a `SELF\\sup.attr` redeclaration, finds where `attr` was first
    /// declared: an explicit attribute of `sup`'s layout, or a derived or
    /// inverse attribute of `sup` or one of its supertypes.
    fn origin_of(&mut self, name: &AttributeName) -> Option<AttributeOrigin> {
        let AttributeName::Redeclared {
            entity, attribute, ..
        } = name
        else {
            return None;
        };
        let sup = self.entity_ref(entity)?.id;
        if let Some(s) = self.layouts[sup as usize]
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(&attribute.name))
        {
            return Some(s.origin.clone());
        }
        // Breadth-first over the supertype graph, nearest declaration wins.
        let mut queue = std::collections::VecDeque::from([sup]);
        let mut seen = vec![sup];
        while let Some(c) = queue.pop_front() {
            let d = self.entities[c as usize];
            let declared = d
                .derived
                .iter()
                .map(|a| a.name.visible_name())
                .chain(d.inverse.iter().map(|a| a.name.visible_name()))
                .any(|n| n.eq_ignore_case(&attribute.name));
            if declared {
                return Some(AttributeOrigin {
                    entity: c,
                    attribute: attribute.name.clone(),
                });
            }
            for &s in &self.supertypes[c as usize] {
                if !seen.contains(&s) {
                    seen.push(s);
                    queue.push_back(s);
                }
            }
        }
        self.error(
            attribute.span,
            format!("'{}' has no attribute '{}'", entity.name, attribute.name),
        );
        None
    }

    /// `true` if `name` is an explicit or derived attribute visible in `id`.
    fn has_attribute(&self, id: EntityId, name: &str) -> bool {
        if self.layouts[id as usize]
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(name))
        {
            return true;
        }
        let mut stack = vec![id];
        let mut seen = Vec::new();
        while let Some(c) = stack.pop() {
            if seen.contains(&c) {
                continue;
            }
            seen.push(c);
            if self.entities[c as usize]
                .derived
                .iter()
                .any(|d| d.name.visible_name().eq_ignore_case(name))
            {
                return true;
            }
            stack.extend_from_slice(&self.supertypes[c as usize]);
        }
        false
    }

    fn entity(&mut self, id: EntityId) -> Entity {
        let decl = self.entities[id as usize];
        let supertypes = self.supertypes[id as usize]
            .iter()
            .map(|&s| EntityRef {
                id: s,
                name: self.entities[s as usize].name.name.clone(),
            })
            .collect();

        let is_abstract = matches!(
            decl.supertype,
            Some(
                ast::SupertypeConstraint::Abstract | ast::SupertypeConstraint::AbstractSupertype(_)
            )
        );
        let supertype_constraint = match &decl.supertype {
            Some(
                ast::SupertypeConstraint::AbstractSupertype(Some(e))
                | ast::SupertypeConstraint::Supertype(e),
            ) => self.supertype_expr(e, Some(id)),
            _ => None,
        };

        let mut explicit = Vec::new();
        for a in &decl.explicit {
            self.current_span = a.name.visible_name().span;
            let Some(ty) = self.resolve(&a.ty) else {
                continue;
            };
            let redeclares = self.origin_of(&a.name);
            explicit.push(ExplicitAttribute {
                name: a.name.visible_name().name.clone(),
                optional: a.optional,
                ty,
                redeclares,
            });
        }

        let mut derived = Vec::new();
        for d in &decl.derived {
            self.current_span = d.name.visible_name().span;
            let Some(ty) = self.resolve(&d.ty) else {
                continue;
            };
            let redeclares = self.origin_of(&d.name);
            derived.push(DerivedAttribute {
                name: d.name.visible_name().name.clone(),
                ty,
                expr: d.expr.clone(),
                redeclares,
            });
        }

        self.check_attribute_names(id);

        let mut inverse = Vec::new();
        for inv in &decl.inverse {
            if let Some(i) = self.inverse(id, inv) {
                inverse.push(i);
            }
        }

        for u in &decl.unique {
            for r in &u.attributes {
                let target = match &r.entity {
                    Some(e) => match self.entity_ref(e) {
                        Some(e) => e.id,
                        None => continue,
                    },
                    None => id,
                };
                if !self.has_attribute(target, &r.attribute.name) {
                    self.error(
                        r.attribute.span,
                        format!("unknown attribute '{}' in UNIQUE rule", r.attribute.name),
                    );
                }
            }
        }

        Entity {
            id,
            name: decl.name.name.clone(),
            is_abstract,
            referenced_only: false,
            supertypes,
            subtypes: Vec::new(),
            supertype_constraint,
            explicit,
            derived,
            inverse,
            unique: decl.unique.clone(),
            where_rules: decl.where_rules.clone(),
            layout: self.layouts[id as usize].clone(),
        }
    }

    /// ISO 10303-11, 9.2.1: attribute names are unique within an entity and
    /// its supertypes, unless an inherited attribute is redeclared with
    /// `SELF\`. (Explicit attributes are checked while computing layouts.)
    fn check_attribute_names(&mut self, id: EntityId) {
        let decl = self.entities[id as usize];
        let mut inherited = std::collections::HashSet::new();
        for &sup in &self.supertypes[id as usize].clone() {
            let mut stack = vec![sup];
            let mut seen = Vec::new();
            while let Some(e) = stack.pop() {
                if seen.contains(&e) {
                    continue;
                }
                seen.push(e);
                let d = self.entities[e as usize];
                for n in d
                    .explicit
                    .iter()
                    .map(|a| &a.name)
                    .chain(d.derived.iter().map(|a| &a.name))
                    .chain(d.inverse.iter().map(|a| &a.name))
                {
                    inherited.insert(upper(&n.visible_name().name));
                }
                stack.extend_from_slice(&self.supertypes[e as usize]);
            }
        }
        let mut own = std::collections::HashSet::new();
        for a in &decl.explicit {
            if let AttributeName::Simple { name } = &a.name {
                own.insert(upper(&name.name));
            }
        }
        let new_names = decl
            .derived
            .iter()
            .map(|a| &a.name)
            .chain(decl.inverse.iter().map(|a| &a.name))
            .chain(decl.explicit.iter().map(|a| &a.name));
        let mut reported = std::collections::HashSet::new();
        for (i, n) in new_names.enumerate() {
            let AttributeName::Simple { name } = n else {
                continue;
            };
            let k = upper(&name.name);
            let explicit = i >= decl.derived.len() + decl.inverse.len();
            if explicit {
                // Clashes with inherited explicit attributes are reported
                // by the layout; here only derived and inverse ones.
                if inherited.contains(&k) && !self.inherited_explicit(id, &name.name) {
                    self.error(
                        name.span,
                        format!(
                            "attribute '{}' is already inherited; use SELF\\ to redeclare it",
                            name.name
                        ),
                    );
                }
                continue;
            }
            if own.contains(&k) || !reported.insert(k.clone()) {
                self.error(
                    name.span,
                    format!("attribute '{}' is declared more than once", name.name),
                );
            } else if inherited.contains(&k) {
                self.error(
                    name.span,
                    format!(
                        "attribute '{}' is already inherited; use SELF\\ to redeclare it",
                        name.name
                    ),
                );
            }
            own.insert(k);
        }
    }

    /// Whether `name` is an explicit attribute in the inherited layout of `id`.
    fn inherited_explicit(&self, id: EntityId, name: &str) -> bool {
        self.supertypes[id as usize].iter().any(|&s| {
            self.layouts[s as usize]
                .iter()
                .any(|x| x.name.eq_ignore_ascii_case(name))
        })
    }

    fn inverse(&mut self, id: EntityId, inv: &ast::InverseAttr) -> Option<InverseAttribute> {
        let entity = self.entity_ref(&inv.entity)?;
        // The forward attribute lives in `entity`, or in the entity named by
        // an explicit `FOR entity.attribute` qualifier.
        let holder = match &inv.for_entity {
            Some(e) => self.entity_ref(e)?.id,
            None => entity.id,
        };
        let forward = self.layouts[holder as usize]
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(&inv.for_attribute.name))
            .cloned();
        match forward {
            None => self.error(
                inv.for_attribute.span,
                format!(
                    "'{}' has no explicit attribute '{}'",
                    self.entities[holder as usize].name.name, inv.for_attribute.name
                ),
            ),
            Some(slot) if !self.refers_to(&slot.ty, id) => self.error(
                inv.for_attribute.span,
                format!(
                    "'{}.{}' cannot refer to '{}'",
                    self.entities[holder as usize].name.name,
                    inv.for_attribute.name,
                    self.entities[id as usize].name.name
                ),
            ),
            Some(_) => {}
        }
        let aggregate = inv.aggregate.as_ref().map(|a| {
            let (lower, upper) = match &a.bounds {
                Some(b) => (self.bound(&b.lower), self.bound(&b.upper)),
                None => (Bound::Fixed(0), Bound::Unbounded),
            };
            InverseAggregate {
                aggregation: a.kind,
                lower,
                upper,
            }
        });
        let redeclares = self.origin_of(&inv.name);
        if let (Some(origin), AttributeName::Redeclared { attribute, .. }) =
            (&redeclares, &inv.name)
        {
            self.check_inverse_redeclaration(attribute, origin, entity.id, aggregate.as_ref());
        }
        Some(InverseAttribute {
            name: inv.name.visible_name().name.clone(),
            aggregate,
            entity,
            for_attribute: inv.for_attribute.name.clone(),
            redeclares,
        })
    }

    /// A redeclared inverse may only narrow the referencing entity and the
    /// cardinality of the inherited one.
    fn check_inverse_redeclaration(
        &mut self,
        attribute: &ast::Ident,
        origin: &AttributeOrigin,
        entity: EntityId,
        aggregate: Option<&InverseAggregate>,
    ) {
        let decl = self.entities[origin.entity as usize];
        let Some(old) = decl
            .inverse
            .iter()
            .find(|i| i.name.visible_name().eq_ignore_case(&origin.attribute))
        else {
            self.error(
                attribute.span,
                format!(
                    "'{}' redeclares an inverse with a different kind of attribute",
                    attribute.name
                ),
            );
            return;
        };
        let old_entity = self.lookup(&old.entity.name);
        let entity_ok = match old_entity {
            Some(Named::Entity(o)) => o == entity || self.inherits(entity, o),
            _ => true,
        };
        let card_ok = match (aggregate, &old.aggregate) {
            (_, None) => aggregate.is_none(),
            (None, Some(_)) => true,
            (Some(n), Some(o)) => {
                let (ol, ou) = match &o.bounds {
                    Some(b) => (self.bound(&b.lower), self.bound(&b.upper)),
                    None => (Bound::Fixed(0), Bound::Unbounded),
                };
                (n.aggregation == o.kind
                    || (n.aggregation == AggregationKind::Set && o.kind == AggregationKind::Bag))
                    && bound_within(&n.lower, &ol, true)
                    && bound_within(&n.upper, &ou, false)
            }
        };
        if !entity_ok || !card_ok {
            self.error(
                attribute.span,
                format!(
                    "redeclared inverse '{}' does not narrow the inherited one",
                    attribute.name
                ),
            );
        }
    }

    /// Whether a value of type `ty` may reference an instance of `target`
    /// (directly, through aggregates, selects or defined types).
    fn refers_to(&self, ty: &TypeRef, target: EntityId) -> bool {
        self.refers_to_depth(ty, target, 0)
    }

    fn refers_to_depth(&self, ty: &TypeRef, target: EntityId, depth: u32) -> bool {
        if depth > 64 {
            return false;
        }
        match ty {
            // The forward attribute may be typed with a supertype or a
            // subtype of the inverse's owner.
            TypeRef::Entity { id, .. } => {
                *id == target || self.inherits(target, *id) || self.inherits(*id, target)
            }
            TypeRef::Aggregation(a) => self.refers_to_depth(&a.element, target, depth + 1),
            TypeRef::Defined { id, .. } => match &self.resolved_types[*id as usize].underlying {
                Underlying::Alias { ty, .. } => self.refers_to_depth(ty, target, depth + 1),
                // An extensible select may be extended with more entities.
                Underlying::Select {
                    leaves,
                    extensible,
                    generic_entity,
                    ..
                } => {
                    *extensible
                        || *generic_entity
                        || leaves
                            .iter()
                            .any(|l| self.refers_to_depth(l, target, depth + 1))
                }
                Underlying::Enumeration { .. } => false,
            },
            TypeRef::GenericEntity { .. } | TypeRef::Generic { .. } => true,
            _ => false,
        }
    }

    fn supertype_expr(
        &mut self,
        e: &ast::SupertypeExpr,
        owner: Option<EntityId>,
    ) -> Option<SupertypeExpr> {
        Some(match e {
            ast::SupertypeExpr::Entity(ident) => {
                let r = self.entity_ref(ident)?;
                if let Some(owner) = owner {
                    if !self.supertypes[r.id as usize].contains(&owner) {
                        self.error(
                            ident.span,
                            format!(
                                "'{}' is not a subtype of '{}'",
                                ident.name, self.entities[owner as usize].name.name
                            ),
                        );
                    }
                }
                SupertypeExpr::Entity(r)
            }
            ast::SupertypeExpr::OneOf(v) => SupertypeExpr::OneOf(self.supertype_exprs(v, owner)?),
            ast::SupertypeExpr::And(v) => SupertypeExpr::And(self.supertype_exprs(v, owner)?),
            ast::SupertypeExpr::AndOr(v) => SupertypeExpr::AndOr(self.supertype_exprs(v, owner)?),
        })
    }

    fn supertype_exprs(
        &mut self,
        v: &[ast::SupertypeExpr],
        owner: Option<EntityId>,
    ) -> Option<Vec<SupertypeExpr>> {
        let direct: Vec<ast::Ident> = v
            .iter()
            .filter_map(|e| match e {
                ast::SupertypeExpr::Entity(i) => Some(i.clone()),
                _ => None,
            })
            .collect();
        self.no_duplicates(&direct, "the supertype expression");
        let mut out = Vec::with_capacity(v.len());
        for e in v {
            out.push(self.supertype_expr(e, owner)?);
        }
        Some(out)
    }

    fn subtype_constraint(&mut self, sc: &ast::SubtypeConstraintDecl) -> Option<SubtypeConstraint> {
        let entity = self.entity_ref(&sc.entity)?;
        // ISO 10303-11, 9.7.2: TOTAL_OVER lists distinct subtypes of the
        // constrained entity.
        let mut total_over: Vec<EntityRef> = Vec::new();
        for t in &sc.total_over {
            let Some(r) = self.entity_ref(t) else {
                continue;
            };
            if r.id == entity.id || !self.inherits(r.id, entity.id) {
                self.error(
                    t.span,
                    format!("'{}' is not a subtype of '{}'", t.name, entity.name),
                );
            } else if total_over.iter().any(|x| x.id == r.id) {
                self.error(
                    t.span,
                    format!("'{}' is listed twice in TOTAL_OVER", t.name),
                );
            } else {
                total_over.push(r);
            }
        }
        let expr = match &sc.expr {
            Some(e) => Some(self.supertype_expr(e, Some(entity.id))?),
            None => None,
        };
        Some(SubtypeConstraint {
            name: sc.name.name.clone(),
            entity,
            abstract_supertype: sc.abstract_supertype,
            total_over,
            expr,
        })
    }
}

// ---------------------------------------------------------------------------
// Precomputed type information
// ---------------------------------------------------------------------------

/// Follows alias chains (`TYPE a = b; TYPE b = REAL;`) to their end.
fn compute_alias_ultimates(types: &mut [DefinedType]) {
    for i in 0..types.len() {
        let Underlying::Alias { ty, .. } = &types[i].underlying else {
            continue;
        };
        let mut cur = ty.clone();
        let mut steps = 0;
        while let TypeRef::Defined { id, .. } = &cur {
            match &types[*id as usize].underlying {
                Underlying::Alias { ty, .. } if steps < types.len() => {
                    cur = ty.clone();
                    steps += 1;
                }
                _ => break,
            }
        }
        if let Underlying::Alias { ultimate, .. } = &mut types[i].underlying {
            *ultimate = cur;
        }
    }
}

fn compute_enumeration_items(types: &mut [DefinedType]) {
    for i in 0..types.len() {
        let mut chain = Vec::new();
        let mut cur = Some(i as TypeId);
        while let Some(c) = cur.take() {
            if chain.contains(&c) || chain.len() > types.len() {
                break;
            }
            chain.push(c);
            if let Underlying::Enumeration { based_on, .. } = &types[c as usize].underlying {
                cur = *based_on;
            }
        }
        let mut all = Vec::new();
        for &c in chain.iter().rev() {
            if let Underlying::Enumeration { items, .. } = &types[c as usize].underlying {
                all.extend(items.iter().cloned());
            }
        }
        if let Underlying::Enumeration { all_items, .. } = &mut types[i].underlying {
            *all_items = all;
        }
    }
}

fn compute_select_leaves(types: &mut [DefinedType]) {
    for i in 0..types.len() {
        if !matches!(types[i].underlying, Underlying::Select { .. }) {
            continue;
        }
        let mut leaves: Vec<TypeRef> = Vec::new();
        let mut visited: Vec<TypeId> = Vec::new();
        let mut stack = vec![i as TypeId];
        while let Some(s) = stack.pop() {
            if visited.contains(&s) {
                continue;
            }
            visited.push(s);
            if let Underlying::Select {
                items, based_on, ..
            } = &types[s as usize].underlying
            {
                // Push in reverse so items are visited in declaration order.
                for item in items.iter().rev() {
                    match item {
                        TypeRef::Defined { id, .. }
                            if matches!(
                                types[*id as usize].underlying,
                                Underlying::Select { .. }
                            ) =>
                        {
                            stack.push(*id);
                        }
                        other => {
                            if !leaves.contains(other) {
                                leaves.push(other.clone());
                            }
                        }
                    }
                }
                if let Some(b) = based_on {
                    stack.push(*b);
                }
            }
        }
        if let Underlying::Select { leaves: l, .. } = &mut types[i].underlying {
            *l = leaves;
        }
    }
}

/// `true` if bound `new` lies within `old` (`lower`: `new >= old`;
/// otherwise `new <= old`). Bounds computed at run time are accepted.
fn bound_within(new: &Bound, old: &Bound, lower: bool) -> bool {
    match (new, old) {
        (Bound::Fixed(n), Bound::Fixed(o)) => {
            if lower {
                n >= o
            } else {
                n <= o
            }
        }
        (_, Bound::Unbounded) => true,
        (Bound::Unbounded, _) => false,
        _ => true,
    }
}

/// Short human-readable rendering of a type, for diagnostics.
fn type_name(ty: &TypeRef) -> String {
    match ty {
        TypeRef::Binary { .. } => "BINARY".into(),
        TypeRef::Boolean => "BOOLEAN".into(),
        TypeRef::Integer => "INTEGER".into(),
        TypeRef::Logical => "LOGICAL".into(),
        TypeRef::Number => "NUMBER".into(),
        TypeRef::Real { .. } => "REAL".into(),
        TypeRef::String { .. } => "STRING".into(),
        TypeRef::Defined { name, .. } | TypeRef::Entity { name, .. } => name.clone(),
        TypeRef::Aggregation(a) => {
            format!("{:?} OF {}", a.aggregation, type_name(&a.element)).to_uppercase()
        }
        TypeRef::Generic { .. } => "GENERIC".into(),
        TypeRef::GenericEntity { .. } => "GENERIC_ENTITY".into(),
        TypeRef::Aggregate { of, .. } => format!("AGGREGATE OF {}", type_name(of)),
    }
}
