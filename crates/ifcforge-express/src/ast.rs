// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Abstract syntax tree for EXPRESS (ISO 10303-11:2004, Annex A).
//!
//! The tree mirrors the grammar faithfully but merges productions that the
//! grammar itself can only tell apart after name resolution (for example
//! `entity_constructor` and `function_call`, or `type_ref` and `entity_ref`).
//! Those are resolved later, by `ifcforge-schema`.
//!
//! Spans are kept for diagnostics but are not serialized.

use serde::{Deserialize, Serialize};

use crate::span::Span;

/// An identifier as written in the source (EXPRESS is case-insensitive:
/// compare with [`Ident::eq_ignore_case`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Ident {
    pub name: String,
    #[serde(skip)]
    pub span: Span,
}

impl Ident {
    pub fn new(name: impl Into<String>, span: Span) -> Self {
        Self {
            name: name.into(),
            span,
        }
    }

    pub fn eq_ignore_case(&self, other: &str) -> bool {
        self.name.eq_ignore_ascii_case(other)
    }
}

/// `syntax = schema_decl { schema_decl }`
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Syntax {
    pub schemas: Vec<Schema>,
}

/// `schema_decl`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Schema {
    pub name: Ident,
    /// `schema_version_id`, the optional string literal after the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interfaces: Vec<Interface>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constants: Vec<Constant>,
    pub declarations: Vec<Declaration>,
    #[serde(skip)]
    pub span: Span,
}

/// `use_clause` / `reference_clause`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Interface {
    pub kind: InterfaceKind,
    pub schema: Ident,
    /// `None` imports every item; otherwise the listed items, each with an
    /// optional `AS` rename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<InterfaceItem>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceKind {
    Use,
    Reference,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InterfaceItem {
    pub name: Ident,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rename: Option<Ident>,
}

/// `constant_body`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Constant {
    pub name: Ident,
    pub ty: TypeSpec,
    pub value: Expr,
}

/// `declaration` plus `rule_decl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decl", rename_all = "snake_case")]
pub enum Declaration {
    Type(TypeDecl),
    Entity(EntityDecl),
    Function(FunctionDecl),
    Procedure(ProcedureDecl),
    Rule(RuleDecl),
    SubtypeConstraint(SubtypeConstraintDecl),
}

impl Declaration {
    pub fn name(&self) -> &Ident {
        match self {
            Declaration::Type(d) => &d.name,
            Declaration::Entity(d) => &d.name,
            Declaration::Function(d) => &d.name,
            Declaration::Procedure(d) => &d.name,
            Declaration::Rule(d) => &d.name,
            Declaration::SubtypeConstraint(d) => &d.name,
        }
    }
}

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// `type_decl`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypeDecl {
    pub name: Ident,
    pub underlying: TypeSpec,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub where_rules: Vec<DomainRule>,
    #[serde(skip)]
    pub span: Span,
}

/// Any type specification: `underlying_type`, `parameter_type`,
/// `instantiable_type`, `base_type`. The parser only accepts in each position
/// the alternatives the grammar allows there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TypeSpec {
    Simple(SimpleType),
    /// `type_ref` or `entity_ref`, resolved later.
    Named {
        name: Ident,
    },
    Aggregation(Box<AggregationType>),
    Enumeration(EnumerationType),
    Select(SelectType),
    /// `AGGREGATE [: type_label] OF parameter_type`
    Aggregate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<Ident>,
        of: Box<TypeSpec>,
    },
    /// `GENERIC [: type_label]`
    Generic {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<Ident>,
    },
    /// `GENERIC_ENTITY [: type_label]`
    GenericEntity {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<Ident>,
    },
}

/// `simple_types`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SimpleType {
    Binary {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<WidthSpec>,
    },
    Boolean,
    Integer,
    Logical,
    Number,
    Real {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        precision: Option<Box<Expr>>,
    },
    String {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<WidthSpec>,
    },
}

/// `width_spec = '(' width ')' [ FIXED ]`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WidthSpec {
    pub width: Box<Expr>,
    pub fixed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AggregationKind {
    Array,
    Bag,
    List,
    Set,
}

/// `array_type`, `bag_type`, `list_type`, `set_type` and their general forms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AggregationType {
    #[serde(rename = "aggregation")]
    pub kind: AggregationKind,
    /// Mandatory for `ARRAY` in a declaration, optional elsewhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Bounds>,
    /// `ARRAY ... OF OPTIONAL`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// `ARRAY`/`LIST ... OF UNIQUE`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unique: bool,
    pub element: TypeSpec,
}

/// `bound_spec = '[' bound_1 ':' bound_2 ']'`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub lower: Expr,
    /// `?` (indeterminate) means unbounded.
    pub upper: Expr,
}

/// `enumeration_type`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnumerationType {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub extensible: bool,
    /// `BASED_ON type_ref` (enumeration extension).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub based_on: Option<Ident>,
    pub items: Vec<Ident>,
}

/// `select_type`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectType {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub extensible: bool,
    /// `EXTENSIBLE GENERIC_ENTITY SELECT`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub generic_entity: bool,
    /// `BASED_ON type_ref` (select extension).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub based_on: Option<Ident>,
    pub items: Vec<Ident>,
}

// ---------------------------------------------------------------------------
// Entities
// ---------------------------------------------------------------------------

/// `entity_decl`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityDecl {
    pub name: Ident,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supertype: Option<SupertypeConstraint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtype_of: Vec<Ident>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub explicit: Vec<ExplicitAttr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub derived: Vec<DerivedAttr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inverse: Vec<InverseAttr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unique: Vec<UniqueRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub where_rules: Vec<DomainRule>,
    #[serde(skip)]
    pub span: Span,
}

/// `supertype_constraint`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "expr", rename_all = "snake_case")]
pub enum SupertypeConstraint {
    /// `ABSTRACT` (abstract_entity_declaration)
    Abstract,
    /// `ABSTRACT SUPERTYPE [OF (...)]`
    AbstractSupertype(Option<SupertypeExpr>),
    /// `SUPERTYPE OF (...)`
    Supertype(SupertypeExpr),
}

/// `supertype_expression`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", content = "operands", rename_all = "snake_case")]
pub enum SupertypeExpr {
    Entity(Ident),
    OneOf(Vec<SupertypeExpr>),
    And(Vec<SupertypeExpr>),
    AndOr(Vec<SupertypeExpr>),
}

/// `attribute_decl`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AttributeName {
    Simple {
        name: Ident,
    },
    /// `SELF \ entity . attribute [RENAMED new_name]`
    Redeclared {
        entity: Ident,
        attribute: Ident,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        renamed: Option<Ident>,
    },
}

impl AttributeName {
    /// The name under which the attribute is visible in this entity.
    pub fn visible_name(&self) -> &Ident {
        match self {
            AttributeName::Simple { name } => name,
            AttributeName::Redeclared {
                attribute, renamed, ..
            } => renamed.as_ref().unwrap_or(attribute),
        }
    }
}

/// One attribute of an `explicit_attr` (a declaration listing several
/// attribute names is split into one `ExplicitAttr` per name).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExplicitAttr {
    pub name: AttributeName,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    pub ty: TypeSpec,
}

/// `derived_attr`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DerivedAttr {
    pub name: AttributeName,
    pub ty: TypeSpec,
    pub expr: Expr,
}

/// `inverse_attr`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InverseAttr {
    pub name: AttributeName,
    /// `SET`/`BAG [bounds] OF`, absent for a single-valued inverse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregate: Option<InverseAggregate>,
    pub entity: Ident,
    /// Optional `entity_ref .` qualifier before the attribute in `FOR`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub for_entity: Option<Ident>,
    pub for_attribute: Ident,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InverseAggregate {
    pub kind: AggregationKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Bounds>,
}

/// `unique_rule`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UniqueRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<Ident>,
    pub attributes: Vec<ReferencedAttribute>,
}

/// `referenced_attribute = attribute_ref | qualified_attribute`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReferencedAttribute {
    /// The entity of a `SELF \ entity . attribute` qualified reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<Ident>,
    pub attribute: Ident,
}

/// `domain_rule = [ rule_label_id ':' ] expression`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DomainRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<Ident>,
    pub expr: Expr,
}

/// `subtype_constraint_decl`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtypeConstraintDecl {
    pub name: Ident,
    pub entity: Ident,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub abstract_supertype: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub total_over: Vec<Ident>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expr: Option<SupertypeExpr>,
    #[serde(skip)]
    pub span: Span,
}

// ---------------------------------------------------------------------------
// Algorithms
// ---------------------------------------------------------------------------

/// `function_decl`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FunctionDecl {
    pub name: Ident,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<FormalParam>,
    pub return_type: TypeSpec,
    #[serde(default, skip_serializing_if = "AlgorithmHead::is_empty")]
    pub head: AlgorithmHead,
    pub body: Vec<Stmt>,
    #[serde(skip)]
    pub span: Span,
}

/// `procedure_decl`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcedureDecl {
    pub name: Ident,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<FormalParam>,
    #[serde(default, skip_serializing_if = "AlgorithmHead::is_empty")]
    pub head: AlgorithmHead,
    pub body: Vec<Stmt>,
    #[serde(skip)]
    pub span: Span,
}

/// `rule_decl`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuleDecl {
    pub name: Ident,
    pub entities: Vec<Ident>,
    #[serde(default, skip_serializing_if = "AlgorithmHead::is_empty")]
    pub head: AlgorithmHead,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body: Vec<Stmt>,
    pub where_rules: Vec<DomainRule>,
    #[serde(skip)]
    pub span: Span,
}

/// `formal_parameter`, with the `VAR` flag of procedures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormalParam {
    pub names: Vec<Ident>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub var: bool,
    pub ty: TypeSpec,
}

/// `algorithm_head = { declaration } [ constant_decl ] [ local_decl ]`
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AlgorithmHead {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declarations: Vec<Declaration>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constants: Vec<Constant>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locals: Vec<LocalVar>,
}

impl AlgorithmHead {
    pub fn is_empty(&self) -> bool {
        self.declarations.is_empty() && self.constants.is_empty() && self.locals.is_empty()
    }
}

/// `local_variable`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalVar {
    pub names: Vec<Ident>,
    pub ty: TypeSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub init: Option<Expr>,
}

/// `stmt`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "stmt", rename_all = "snake_case")]
pub enum Stmt {
    /// `ALIAS id FOR general_ref {qualifier}; stmts END_ALIAS;`
    Alias {
        name: Ident,
        target: Expr,
        body: Vec<Stmt>,
    },
    /// `general_ref {qualifier} := expression;`
    Assign {
        target: Expr,
        value: Expr,
    },
    Case {
        selector: Expr,
        actions: Vec<CaseAction>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        otherwise: Option<Box<Stmt>>,
    },
    Compound {
        body: Vec<Stmt>,
    },
    Escape,
    If {
        condition: Expr,
        then_branch: Vec<Stmt>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        else_branch: Vec<Stmt>,
    },
    Null,
    /// Call of a built-in (`INSERT`, `REMOVE`) or user procedure.
    Call {
        procedure: Ident,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<Expr>,
    },
    Repeat {
        control: Box<RepeatControl>,
        body: Vec<Stmt>,
    },
    Return {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Expr>,
    },
    Skip,
}

/// `case_action`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaseAction {
    pub labels: Vec<Expr>,
    pub stmt: Stmt,
}

/// `repeat_control`
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RepeatControl {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub increment: Option<IncrementControl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub while_cond: Option<Expr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_cond: Option<Expr>,
}

/// `increment_control = variable_id := bound_1 TO bound_2 [BY increment]`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IncrementControl {
    pub var: Ident,
    pub from: Expr,
    pub to: Expr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Expr>,
}

// ---------------------------------------------------------------------------
// Expressions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Expr {
    #[serde(flatten)]
    pub kind: ExprKind,
    #[serde(skip)]
    pub span: Span,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self { kind, span }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogicalLiteral {
    True,
    False,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "expr", rename_all = "snake_case")]
pub enum ExprKind {
    Integer {
        value: i64,
    },
    Real {
        value: f64,
    },
    /// Simple (`'...'`) or encoded (`"..."`) string literal, already decoded.
    String {
        value: String,
    },
    /// Binary literal, the bits after `%`.
    BinaryLiteral {
        bits: String,
    },
    Logical {
        value: LogicalLiteral,
    },
    /// `?`
    Indeterminate,
    /// `CONST_E`
    ConstE,
    /// `PI`
    Pi,
    /// `SELF`
    SelfRef,
    /// A reference to a named item: attribute, variable, parameter, constant,
    /// enumeration item, entity or type. Built-in function names appear only
    /// as the `function` of a [`ExprKind::Call`].
    Ref {
        name: Ident,
    },
    /// `function_call` or `entity_constructor`.
    Call {
        function: Ident,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<Expr>,
    },
    /// `attribute_qualifier`: `base . name` (also a qualified enumeration
    /// reference `type . item`).
    Attribute {
        base: Box<Expr>,
        name: Ident,
    },
    /// `group_qualifier`: `base \ entity`
    Group {
        base: Box<Expr>,
        entity: Ident,
    },
    /// `index_qualifier`: `base [ low [ : high ] ]`
    Index {
        base: Box<Expr>,
        low: Box<Expr>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        high: Option<Box<Expr>>,
    },
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// `aggregate_initializer`
    Aggregate {
        elements: Vec<AggregateElement>,
    },
    /// `interval = { low op item op high }`
    Interval {
        low: Box<Expr>,
        low_op: IntervalOp,
        item: Box<Expr>,
        high_op: IntervalOp,
        high: Box<Expr>,
    },
    /// `QUERY ( var <* source | condition )`
    Query {
        var: Ident,
        source: Box<Expr>,
        condition: Box<Expr>,
    },
}

/// `element = expression [ ':' repetition ]`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AggregateElement {
    pub value: Expr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<Expr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnaryOp {
    Plus,
    Minus,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinaryOp {
    // rel_op_extended
    Lt,
    Gt,
    Le,
    Ge,
    Ne,
    Eq,
    /// `:<>:` instance inequality
    InstanceNe,
    /// `:=:` instance equality
    InstanceEq,
    In,
    Like,
    // add_like_op
    Add,
    Sub,
    Or,
    Xor,
    // multiplication_like_op
    Mul,
    RealDiv,
    IntDiv,
    Mod,
    And,
    /// `||` complex entity instance construction
    Combine,
    /// `**`
    Pow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntervalOp {
    Lt,
    Le,
}
