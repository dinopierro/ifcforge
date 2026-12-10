// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Hand-written recursive-descent parser for EXPRESS (ISO 10303-11:2004,
//! Annex A). Each function documents the grammar production it implements.

use crate::ast::*;
use crate::error::{Error, ErrorKind};
use crate::lexer::{self, Kw, Token, TokenKind};
use crate::span::Span;

/// Maximum nesting of expressions, statements and types. Protects against
/// stack overflow on hostile input; real schemas stay far below it.
pub const MAX_DEPTH: u32 = 128;

/// Parses an EXPRESS source text (one or more schemas), strictly following
/// ISO 10303-11.
pub fn parse(source: &str) -> Result<Syntax, Error> {
    parse_with(source, ParseOptions::default()).map(|p| p.syntax)
}

/// Parser settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ParseOptions {
    /// Accept known deviations from ISO 10303-11 found in published schemas,
    /// reporting each one as a [`Warning`] instead of failing:
    /// - a reserved word used as an identifier (`PI : IfcCartesianPoint;`);
    /// - an empty item in an identifier list (`(A, , B)`);
    /// - a missing lower bound (`SET [:?] OF ...`, read as `[0:?]`).
    pub lenient: bool,
}

/// A deviation from the standard accepted in lenient mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub message: String,
    pub span: Span,
}

impl Warning {
    /// Formats the warning as `line:column: message`.
    pub fn display_with(&self, source: &str) -> String {
        let pos = crate::span::LineIndex::new(source).line_col(self.span.start);
        format!("{pos}: {}", self.message)
    }
}

/// Result of [`parse_with`].
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    pub syntax: Syntax,
    /// Empty unless [`ParseOptions::lenient`] is set.
    pub warnings: Vec<Warning>,
}

/// Parses an EXPRESS source text with the given options.
pub fn parse_with(source: &str, options: ParseOptions) -> Result<Parsed, Error> {
    let tokens = lexer::tokenize(source)?;
    let mut p = Parser {
        src: source,
        toks: tokens,
        pos: 0,
        depth: 0,
        lenient: options.lenient,
        warnings: Vec::new(),
    };
    let syntax = p.syntax()?;
    Ok(Parsed {
        syntax,
        warnings: p.warnings,
    })
}

type PResult<T> = Result<T, Error>;

/// Which alternatives of the type grammar are allowed in a position.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TypeCtx {
    /// `underlying_type` (TYPE declarations): enumerations and selects too.
    Underlying,
    /// `instantiable_type` / `base_type` of declarations.
    Instantiable,
    /// `parameter_type`: generalized types, optional array bounds.
    Parameter,
}

struct Parser<'a> {
    src: &'a str,
    toks: Vec<Token>,
    pos: usize,
    depth: u32,
    lenient: bool,
    warnings: Vec<Warning>,
}

impl Parser<'_> {
    // -----------------------------------------------------------------
    // Token helpers
    // -----------------------------------------------------------------

    fn tok(&self) -> Token {
        self.toks[self.pos]
    }

    fn peek(&self) -> TokenKind {
        self.toks[self.pos].kind
    }

    fn peek_at(&self, n: usize) -> TokenKind {
        self.toks
            .get(self.pos + n)
            .map_or(TokenKind::Eof, |t| t.kind)
    }

    fn at(&self, kind: TokenKind) -> bool {
        self.peek() == kind
    }

    fn at_kw(&self, kw: Kw) -> bool {
        self.peek() == TokenKind::Keyword(kw)
    }

    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos];
        if t.kind != TokenKind::Eof {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, kind: TokenKind) -> bool {
        if self.at(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn eat_kw(&mut self, kw: Kw) -> bool {
        self.eat(TokenKind::Keyword(kw))
    }

    fn unexpected(&self, expected: impl Into<String>) -> Error {
        let t = self.tok();
        Error::new(
            ErrorKind::Unexpected {
                expected: expected.into(),
                found: t.kind.describe(),
            },
            t.span,
        )
    }

    fn expect(&mut self, kind: TokenKind) -> PResult<Token> {
        if self.at(kind) {
            Ok(self.bump())
        } else {
            Err(self.unexpected(kind.describe()))
        }
    }

    fn expect_kw(&mut self, kw: Kw) -> PResult<Token> {
        self.expect(TokenKind::Keyword(kw))
    }

    fn text(&self, span: Span) -> &str {
        &self.src[span.start as usize..span.end as usize]
    }

    fn ident(&mut self) -> PResult<Ident> {
        if self.at(TokenKind::Ident) {
            let t = self.bump();
            return Ok(Ident::new(self.text(t.span), t.span));
        }
        if self.at_reserved_as_name() {
            let t = self.bump();
            let name = self.text(t.span).to_owned();
            self.warn(
                t.span,
                format!("reserved word '{name}' used as an identifier"),
            );
            return Ok(Ident::new(name, t.span));
        }
        Err(self.unexpected("identifier"))
    }

    /// Lenient mode: a reserved word in a position where only a name can
    /// follow (`PI : type`, `(A, LOG, B)`).
    fn at_reserved_as_name(&self) -> bool {
        self.lenient
            && matches!(self.peek(), TokenKind::Keyword(k) if k != Kw::SelfKw)
            && matches!(
                self.peek_at(1),
                TokenKind::Colon | TokenKind::Comma | TokenKind::RParen
            )
    }

    /// Start of an attribute declaration: a name or `SELF\`.
    fn at_attribute_start(&self) -> bool {
        (self.at(TokenKind::Ident) || self.at_kw(Kw::SelfKw) || self.at_reserved_as_name())
            && !self.at_missing_where()
    }

    /// Lenient mode: a labelled domain rule (`WR1 : expr;`) where an
    /// attribute was expected, i.e. a WHERE clause without its keyword.
    /// Recognized because what follows the colon cannot be a type.
    fn at_missing_where(&self) -> bool {
        if !self.lenient || !self.at(TokenKind::Ident) || self.peek_at(1) != TokenKind::Colon {
            return false;
        }
        // A named type is followed by ';' (explicit), ':=' (derived) or
        // FOR (inverse); anything else after a name starts an expression.
        if self.peek_at(2) == TokenKind::Ident {
            return !matches!(
                self.peek_at(3),
                TokenKind::Semi | TokenKind::Assign | TokenKind::Keyword(Kw::For)
            );
        }
        !matches!(
            self.peek_at(2),
            TokenKind::Keyword(
                Kw::Optional
                    | Kw::Binary
                    | Kw::Boolean
                    | Kw::Integer
                    | Kw::Logical
                    | Kw::Number
                    | Kw::Real
                    | Kw::String
                    | Kw::Array
                    | Kw::Bag
                    | Kw::List
                    | Kw::Set
                    | Kw::Generic
                    | Kw::GenericEntity
                    | Kw::Aggregate
            )
        )
    }

    fn warn(&mut self, span: Span, message: String) {
        self.warnings.push(Warning { message, span });
    }

    /// `id { ',' id }`
    fn ident_list(&mut self) -> PResult<Vec<Ident>> {
        let mut ids = vec![self.ident()?];
        while self.eat(TokenKind::Comma) {
            while self.lenient && self.at(TokenKind::Comma) {
                let span = self.bump().span;
                self.warn(span, "empty item in list".to_owned());
            }
            ids.push(self.ident()?);
        }
        Ok(ids)
    }

    /// `'(' id { ',' id } ')'`
    fn paren_ident_list(&mut self) -> PResult<Vec<Ident>> {
        self.expect(TokenKind::LParen)?;
        let ids = self.ident_list()?;
        self.expect(TokenKind::RParen)?;
        Ok(ids)
    }

    fn span_from(&self, start: Span) -> Span {
        let prev = self.toks[self.pos.saturating_sub(1)].span;
        start.to(prev)
    }

    fn enter(&mut self) -> PResult<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err(Error::new(ErrorKind::TooDeep, self.tok().span))
        } else {
            Ok(())
        }
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    // -----------------------------------------------------------------
    // Schemas and interfaces
    // -----------------------------------------------------------------

    /// `syntax = schema_decl { schema_decl }`
    fn syntax(&mut self) -> PResult<Syntax> {
        let mut schemas = vec![self.schema_decl()?];
        while !self.at(TokenKind::Eof) {
            schemas.push(self.schema_decl()?);
        }
        Ok(Syntax { schemas })
    }

    /// `schema_decl = SCHEMA schema_id [ schema_version_id ] ';' schema_body END_SCHEMA ';'`
    fn schema_decl(&mut self) -> PResult<Schema> {
        let start = self.expect_kw(Kw::Schema)?.span;
        let name = self.ident()?;
        let version = match self.peek() {
            TokenKind::SimpleString | TokenKind::EncodedString => Some(self.string_literal()?),
            _ => None,
        };
        self.expect(TokenKind::Semi)?;

        // schema_body = { interface_specification } [ constant_decl ] { declaration | rule_decl }
        let mut interfaces = Vec::new();
        while self.at_kw(Kw::Use) || self.at_kw(Kw::Reference) {
            interfaces.push(self.interface()?);
        }
        let constants = if self.at_kw(Kw::Constant) {
            self.constant_decl()?
        } else {
            Vec::new()
        };
        let mut declarations = Vec::new();
        while !self.at_kw(Kw::EndSchema) {
            let decl = match self.peek() {
                TokenKind::Keyword(Kw::Rule) => Declaration::Rule(self.rule_decl()?),
                TokenKind::Keyword(
                    Kw::Entity | Kw::Type | Kw::Function | Kw::Procedure | Kw::SubtypeConstraint,
                ) => self.declaration()?,
                _ => {
                    return Err(self.unexpected(
                        "ENTITY, TYPE, FUNCTION, PROCEDURE, RULE, SUBTYPE_CONSTRAINT or END_SCHEMA",
                    ));
                }
            };
            declarations.push(decl);
        }
        self.expect_kw(Kw::EndSchema)?;
        self.expect(TokenKind::Semi)?;
        Ok(Schema {
            name,
            version,
            interfaces,
            constants,
            declarations,
            span: self.span_from(start),
        })
    }

    /// `use_clause = USE FROM schema_ref [ '(' named_type_or_rename { ',' named_type_or_rename } ')' ] ';'`
    /// `reference_clause = REFERENCE FROM schema_ref [ '(' resource_or_rename { ',' resource_or_rename } ')' ] ';'`
    fn interface(&mut self) -> PResult<Interface> {
        let kind = if self.eat_kw(Kw::Use) {
            InterfaceKind::Use
        } else {
            self.expect_kw(Kw::Reference)?;
            InterfaceKind::Reference
        };
        self.expect_kw(Kw::From)?;
        let schema = self.ident()?;
        let items = if self.eat(TokenKind::LParen) {
            let mut items = Vec::new();
            loop {
                let name = self.ident()?;
                let rename = if self.eat_kw(Kw::As) {
                    Some(self.ident()?)
                } else {
                    None
                };
                items.push(InterfaceItem { name, rename });
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen)?;
            Some(items)
        } else {
            None
        };
        self.expect(TokenKind::Semi)?;
        Ok(Interface {
            kind,
            schema,
            items,
        })
    }

    /// `constant_decl = CONSTANT constant_body { constant_body } END_CONSTANT ';'`
    /// `constant_body = constant_id ':' instantiable_type ':=' expression ';'`
    fn constant_decl(&mut self) -> PResult<Vec<Constant>> {
        self.expect_kw(Kw::Constant)?;
        let mut constants = Vec::new();
        loop {
            let name = self.ident()?;
            self.expect(TokenKind::Colon)?;
            let ty = self.type_spec(TypeCtx::Instantiable)?;
            self.expect(TokenKind::Assign)?;
            let value = self.expression()?;
            self.expect(TokenKind::Semi)?;
            constants.push(Constant { name, ty, value });
            if self.at_kw(Kw::EndConstant) {
                break;
            }
        }
        self.expect_kw(Kw::EndConstant)?;
        self.expect(TokenKind::Semi)?;
        Ok(constants)
    }

    /// `declaration = entity_decl | function_decl | procedure_decl | subtype_constraint_decl | type_decl`
    fn declaration(&mut self) -> PResult<Declaration> {
        Ok(match self.peek() {
            TokenKind::Keyword(Kw::Entity) => Declaration::Entity(self.entity_decl()?),
            TokenKind::Keyword(Kw::Type) => Declaration::Type(self.type_decl()?),
            TokenKind::Keyword(Kw::Function) => Declaration::Function(self.function_decl()?),
            TokenKind::Keyword(Kw::Procedure) => Declaration::Procedure(self.procedure_decl()?),
            TokenKind::Keyword(Kw::SubtypeConstraint) => {
                Declaration::SubtypeConstraint(self.subtype_constraint_decl()?)
            }
            _ => return Err(self.unexpected("declaration")),
        })
    }

    // -----------------------------------------------------------------
    // Types
    // -----------------------------------------------------------------

    /// `type_decl = TYPE type_id '=' underlying_type ';' [ where_clause ] END_TYPE ';'`
    fn type_decl(&mut self) -> PResult<TypeDecl> {
        let start = self.expect_kw(Kw::Type)?.span;
        let name = self.ident()?;
        self.expect(TokenKind::Eq)?;
        let underlying = self.type_spec(TypeCtx::Underlying)?;
        self.expect(TokenKind::Semi)?;
        let where_rules = self.opt_where_clause()?;
        self.expect_kw(Kw::EndType)?;
        self.expect(TokenKind::Semi)?;
        Ok(TypeDecl {
            name,
            underlying,
            where_rules,
            span: self.span_from(start),
        })
    }

    fn type_spec(&mut self, ctx: TypeCtx) -> PResult<TypeSpec> {
        self.enter()?;
        let r = self.type_spec_inner(ctx);
        self.leave();
        r
    }

    fn type_spec_inner(&mut self, ctx: TypeCtx) -> PResult<TypeSpec> {
        let kw = match self.peek() {
            TokenKind::Ident => {
                return Ok(TypeSpec::Named {
                    name: self.ident()?,
                });
            }
            TokenKind::Keyword(kw) => kw,
            _ => return Err(self.unexpected("type")),
        };
        match kw {
            Kw::Binary => {
                self.bump();
                Ok(TypeSpec::Simple(SimpleType::Binary {
                    width: self.opt_width_spec()?,
                }))
            }
            Kw::Boolean => {
                self.bump();
                Ok(TypeSpec::Simple(SimpleType::Boolean))
            }
            Kw::Integer => {
                self.bump();
                Ok(TypeSpec::Simple(SimpleType::Integer))
            }
            Kw::Logical => {
                self.bump();
                Ok(TypeSpec::Simple(SimpleType::Logical))
            }
            Kw::Number => {
                self.bump();
                Ok(TypeSpec::Simple(SimpleType::Number))
            }
            // REAL [ '(' precision_spec ')' ]
            Kw::Real => {
                self.bump();
                let precision = if self.eat(TokenKind::LParen) {
                    let e = self.expression()?;
                    self.expect(TokenKind::RParen)?;
                    Some(Box::new(e))
                } else {
                    None
                };
                Ok(TypeSpec::Simple(SimpleType::Real { precision }))
            }
            Kw::String => {
                self.bump();
                Ok(TypeSpec::Simple(SimpleType::String {
                    width: self.opt_width_spec()?,
                }))
            }
            Kw::Array | Kw::Bag | Kw::List | Kw::Set => self.aggregation_type(ctx),
            Kw::Extensible | Kw::Enumeration | Kw::Select if ctx == TypeCtx::Underlying => {
                self.constructed_type()
            }
            // AGGREGATE [ ':' type_label ] OF parameter_type
            Kw::Aggregate if ctx == TypeCtx::Parameter => {
                self.bump();
                let label = self.opt_type_label()?;
                self.expect_kw(Kw::Of)?;
                let of = Box::new(self.type_spec(TypeCtx::Parameter)?);
                Ok(TypeSpec::Aggregate { label, of })
            }
            Kw::Generic if ctx == TypeCtx::Parameter => {
                self.bump();
                Ok(TypeSpec::Generic {
                    label: self.opt_type_label()?,
                })
            }
            Kw::GenericEntity if ctx == TypeCtx::Parameter => {
                self.bump();
                Ok(TypeSpec::GenericEntity {
                    label: self.opt_type_label()?,
                })
            }
            _ => Err(self.unexpected("type")),
        }
    }

    fn opt_type_label(&mut self) -> PResult<Option<Ident>> {
        if self.eat(TokenKind::Colon) {
            Ok(Some(self.ident()?))
        } else {
            Ok(None)
        }
    }

    /// `width_spec = '(' width ')' [ FIXED ]`
    fn opt_width_spec(&mut self) -> PResult<Option<WidthSpec>> {
        if !self.eat(TokenKind::LParen) {
            return Ok(None);
        }
        let width = Box::new(self.expression()?);
        self.expect(TokenKind::RParen)?;
        let fixed = self.eat_kw(Kw::Fixed);
        Ok(Some(WidthSpec { width, fixed }))
    }

    /// `array_type = ARRAY bound_spec OF [ OPTIONAL ] [ UNIQUE ] instantiable_type`
    /// `bag_type = BAG [ bound_spec ] OF instantiable_type`
    /// `list_type = LIST [ bound_spec ] OF [ UNIQUE ] instantiable_type`
    /// `set_type = SET [ bound_spec ] OF instantiable_type`
    /// and the `general_*` forms used in parameter types.
    fn aggregation_type(&mut self, ctx: TypeCtx) -> PResult<TypeSpec> {
        let kind = match self.bump().kind {
            TokenKind::Keyword(Kw::Array) => AggregationKind::Array,
            TokenKind::Keyword(Kw::Bag) => AggregationKind::Bag,
            TokenKind::Keyword(Kw::List) => AggregationKind::List,
            _ => AggregationKind::Set,
        };
        let bounds = if self.at(TokenKind::LBracket) {
            Some(self.bound_spec()?)
        } else if kind == AggregationKind::Array && ctx != TypeCtx::Parameter {
            return Err(self.unexpected("'[' (ARRAY bounds are mandatory)"));
        } else {
            None
        };
        self.expect_kw(Kw::Of)?;
        let optional = kind == AggregationKind::Array && self.eat_kw(Kw::Optional);
        let unique = matches!(kind, AggregationKind::Array | AggregationKind::List)
            && self.eat_kw(Kw::Unique);
        let element_ctx = if ctx == TypeCtx::Parameter {
            TypeCtx::Parameter
        } else {
            TypeCtx::Instantiable
        };
        let element = self.type_spec(element_ctx)?;
        Ok(TypeSpec::Aggregation(Box::new(AggregationType {
            kind,
            bounds,
            optional,
            unique,
            element,
        })))
    }

    /// `bound_spec = '[' bound_1 ':' bound_2 ']'`
    fn bound_spec(&mut self) -> PResult<Bounds> {
        self.expect(TokenKind::LBracket)?;
        let lower = if self.lenient && self.at(TokenKind::Colon) {
            let span = self.tok().span;
            self.warn(span, "missing lower bound, assuming 0".to_owned());
            Expr::new(ExprKind::Integer { value: 0 }, span)
        } else {
            self.expression()?
        };
        self.expect(TokenKind::Colon)?;
        let upper = self.expression()?;
        self.expect(TokenKind::RBracket)?;
        Ok(Bounds { lower, upper })
    }

    /// `enumeration_type = [ EXTENSIBLE ] ENUMERATION [ ( OF enumeration_items ) | enumeration_extension ]`
    /// `select_type = [ EXTENSIBLE [ GENERIC_ENTITY ] ] SELECT [ select_list | select_extension ]`
    fn constructed_type(&mut self) -> PResult<TypeSpec> {
        let extensible = self.eat_kw(Kw::Extensible);
        let generic_entity = extensible && self.eat_kw(Kw::GenericEntity);
        if !generic_entity && self.eat_kw(Kw::Enumeration) {
            let mut based_on = None;
            let mut items = Vec::new();
            if self.eat_kw(Kw::Of) {
                items = self.paren_ident_list()?;
            } else if self.eat_kw(Kw::BasedOn) {
                based_on = Some(self.ident()?);
                if self.eat_kw(Kw::With) {
                    items = self.paren_ident_list()?;
                }
            }
            return Ok(TypeSpec::Enumeration(EnumerationType {
                extensible,
                based_on,
                items,
            }));
        }
        self.expect_kw(Kw::Select)?;
        let mut based_on = None;
        let mut items = Vec::new();
        if self.at(TokenKind::LParen) {
            items = self.paren_ident_list()?;
        } else if self.eat_kw(Kw::BasedOn) {
            based_on = Some(self.ident()?);
            if self.eat_kw(Kw::With) {
                items = self.paren_ident_list()?;
            }
        }
        Ok(TypeSpec::Select(SelectType {
            extensible,
            generic_entity,
            based_on,
            items,
        }))
    }

    // -----------------------------------------------------------------
    // Entities
    // -----------------------------------------------------------------

    /// `entity_decl = entity_head entity_body END_ENTITY ';'`
    /// `entity_head = ENTITY entity_id subsuper ';'`
    /// `entity_body = { explicit_attr } [ derive_clause ] [ inverse_clause ] [ unique_clause ] [ where_clause ]`
    fn entity_decl(&mut self) -> PResult<EntityDecl> {
        let start = self.expect_kw(Kw::Entity)?.span;
        let name = self.ident()?;

        // subsuper = [ supertype_constraint ] [ subtype_declaration ]
        let supertype = self.opt_supertype_constraint()?;
        let subtype_of = if self.eat_kw(Kw::Subtype) {
            self.expect_kw(Kw::Of)?;
            self.paren_ident_list()?
        } else {
            Vec::new()
        };
        self.expect(TokenKind::Semi)?;

        // explicit_attr = attribute_decl { ',' attribute_decl } ':' [ OPTIONAL ] parameter_type ';'
        let mut explicit = Vec::new();
        while self.at_attribute_start() {
            let mut names = vec![self.attribute_decl()?];
            while self.eat(TokenKind::Comma) {
                names.push(self.attribute_decl()?);
            }
            self.expect(TokenKind::Colon)?;
            let optional = self.eat_kw(Kw::Optional);
            let ty = self.type_spec(TypeCtx::Parameter)?;
            self.expect(TokenKind::Semi)?;
            explicit.extend(names.into_iter().map(|name| ExplicitAttr {
                name,
                optional,
                ty: ty.clone(),
            }));
        }

        // derive_clause = DERIVE derived_attr { derived_attr }
        // derived_attr = attribute_decl ':' parameter_type ':=' expression ';'
        let mut derived = Vec::new();
        if self.eat_kw(Kw::Derive) {
            loop {
                let name = self.attribute_decl()?;
                self.expect(TokenKind::Colon)?;
                let ty = self.type_spec(TypeCtx::Parameter)?;
                self.expect(TokenKind::Assign)?;
                let expr = self.expression()?;
                self.expect(TokenKind::Semi)?;
                derived.push(DerivedAttr { name, ty, expr });
                if !self.at_attribute_start() {
                    break;
                }
            }
        }

        // inverse_clause = INVERSE inverse_attr { inverse_attr }
        let mut inverse = Vec::new();
        if self.eat_kw(Kw::Inverse) {
            loop {
                inverse.push(self.inverse_attr()?);
                if !self.at_attribute_start() {
                    break;
                }
            }
        }

        // unique_clause = UNIQUE unique_rule ';' { unique_rule ';' }
        let mut unique = Vec::new();
        if self.eat_kw(Kw::Unique) {
            loop {
                unique.push(self.unique_rule()?);
                self.expect(TokenKind::Semi)?;
                // Labels look like rule labels: no missing-WHERE detection here.
                if !(self.at(TokenKind::Ident) || self.at_kw(Kw::SelfKw)) {
                    break;
                }
            }
        }

        let where_rules = self.opt_where_clause()?;
        self.expect_kw(Kw::EndEntity)?;
        self.expect(TokenKind::Semi)?;
        Ok(EntityDecl {
            name,
            supertype,
            subtype_of,
            explicit,
            derived,
            inverse,
            unique,
            where_rules,
            span: self.span_from(start),
        })
    }

    /// `supertype_constraint = abstract_entity_declaration | abstract_supertype_declaration | supertype_rule`
    fn opt_supertype_constraint(&mut self) -> PResult<Option<SupertypeConstraint>> {
        if self.eat_kw(Kw::Abstract) {
            if self.eat_kw(Kw::Supertype) {
                // abstract_supertype_declaration = ABSTRACT SUPERTYPE [ subtype_constraint ]
                let expr = if self.eat_kw(Kw::Of) {
                    Some(self.paren_supertype_expression()?)
                } else {
                    None
                };
                return Ok(Some(SupertypeConstraint::AbstractSupertype(expr)));
            }
            return Ok(Some(SupertypeConstraint::Abstract));
        }
        if self.eat_kw(Kw::Supertype) {
            // supertype_rule = SUPERTYPE subtype_constraint
            self.expect_kw(Kw::Of)?;
            return Ok(Some(SupertypeConstraint::Supertype(
                self.paren_supertype_expression()?,
            )));
        }
        Ok(None)
    }

    fn paren_supertype_expression(&mut self) -> PResult<SupertypeExpr> {
        self.expect(TokenKind::LParen)?;
        let e = self.supertype_expression()?;
        self.expect(TokenKind::RParen)?;
        Ok(e)
    }

    /// `supertype_expression = supertype_factor { ANDOR supertype_factor }`
    fn supertype_expression(&mut self) -> PResult<SupertypeExpr> {
        self.enter()?;
        let mut items = vec![self.supertype_factor()?];
        while self.eat_kw(Kw::AndOr) {
            items.push(self.supertype_factor()?);
        }
        self.leave();
        Ok(if items.len() == 1 {
            items.pop().unwrap_or(SupertypeExpr::AndOr(Vec::new()))
        } else {
            SupertypeExpr::AndOr(items)
        })
    }

    /// `supertype_factor = supertype_term { AND supertype_term }`
    fn supertype_factor(&mut self) -> PResult<SupertypeExpr> {
        let mut items = vec![self.supertype_term()?];
        while self.eat_kw(Kw::And) {
            items.push(self.supertype_term()?);
        }
        Ok(if items.len() == 1 {
            items.pop().unwrap_or(SupertypeExpr::And(Vec::new()))
        } else {
            SupertypeExpr::And(items)
        })
    }

    /// `supertype_term = entity_ref | one_of | '(' supertype_expression ')'`
    /// `one_of = ONEOF '(' supertype_expression { ',' supertype_expression } ')'`
    fn supertype_term(&mut self) -> PResult<SupertypeExpr> {
        if self.eat_kw(Kw::OneOf) {
            self.expect(TokenKind::LParen)?;
            let mut items = vec![self.supertype_expression()?];
            while self.eat(TokenKind::Comma) {
                items.push(self.supertype_expression()?);
            }
            self.expect(TokenKind::RParen)?;
            return Ok(SupertypeExpr::OneOf(items));
        }
        if self.at(TokenKind::LParen) {
            return self.paren_supertype_expression();
        }
        Ok(SupertypeExpr::Entity(self.ident()?))
    }

    /// `attribute_decl = attribute_id | redeclared_attribute`
    /// `redeclared_attribute = qualified_attribute [ RENAMED attribute_id ]`
    fn attribute_decl(&mut self) -> PResult<AttributeName> {
        if self.at_kw(Kw::SelfKw) {
            let (entity, attribute) = self.qualified_attribute()?;
            let renamed = if self.eat_kw(Kw::Renamed) {
                Some(self.ident()?)
            } else {
                None
            };
            return Ok(AttributeName::Redeclared {
                entity,
                attribute,
                renamed,
            });
        }
        Ok(AttributeName::Simple {
            name: self.ident()?,
        })
    }

    /// `qualified_attribute = SELF group_qualifier attribute_qualifier`
    fn qualified_attribute(&mut self) -> PResult<(Ident, Ident)> {
        self.expect_kw(Kw::SelfKw)?;
        self.expect(TokenKind::Backslash)?;
        let entity = self.ident()?;
        self.expect(TokenKind::Dot)?;
        let attribute = self.ident()?;
        Ok((entity, attribute))
    }

    /// `inverse_attr = attribute_decl ':' [ ( SET | BAG ) [ bound_spec ] OF ] entity_ref FOR [ entity_ref '.' ] attribute_ref ';'`
    fn inverse_attr(&mut self) -> PResult<InverseAttr> {
        let name = self.attribute_decl()?;
        self.expect(TokenKind::Colon)?;
        let aggregate = match self.peek() {
            TokenKind::Keyword(kw @ (Kw::Set | Kw::Bag)) => {
                self.bump();
                let bounds = if self.at(TokenKind::LBracket) {
                    Some(self.bound_spec()?)
                } else {
                    None
                };
                self.expect_kw(Kw::Of)?;
                Some(InverseAggregate {
                    kind: if kw == Kw::Set {
                        AggregationKind::Set
                    } else {
                        AggregationKind::Bag
                    },
                    bounds,
                })
            }
            _ => None,
        };
        let entity = self.ident()?;
        self.expect_kw(Kw::For)?;
        let first = self.ident()?;
        let (for_entity, for_attribute) = if self.eat(TokenKind::Dot) {
            (Some(first), self.ident()?)
        } else {
            (None, first)
        };
        self.expect(TokenKind::Semi)?;
        Ok(InverseAttr {
            name,
            aggregate,
            entity,
            for_entity,
            for_attribute,
        })
    }

    /// `unique_rule = [ rule_label_id ':' ] referenced_attribute { ',' referenced_attribute }`
    fn unique_rule(&mut self) -> PResult<UniqueRule> {
        let label = self.opt_rule_label()?;
        let mut attributes = Vec::new();
        loop {
            if self.at_kw(Kw::SelfKw) {
                let (entity, attribute) = self.qualified_attribute()?;
                attributes.push(ReferencedAttribute {
                    entity: Some(entity),
                    attribute,
                });
            } else {
                attributes.push(ReferencedAttribute {
                    entity: None,
                    attribute: self.ident()?,
                });
            }
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        Ok(UniqueRule { label, attributes })
    }

    /// `[ rule_label_id ':' ]`
    fn opt_rule_label(&mut self) -> PResult<Option<Ident>> {
        if self.at(TokenKind::Ident) && self.peek_at(1) == TokenKind::Colon {
            let label = self.ident()?;
            self.bump();
            Ok(Some(label))
        } else {
            Ok(None)
        }
    }

    /// `where_clause = WHERE domain_rule ';' { domain_rule ';' }`
    fn opt_where_clause(&mut self) -> PResult<Vec<DomainRule>> {
        let mut rules = Vec::new();
        if !self.eat_kw(Kw::Where) {
            if !self.at_missing_where() {
                return Ok(rules);
            }
            let span = self.tok().span;
            self.warn(span, "domain rules without WHERE keyword".to_owned());
        }
        loop {
            let label = self.opt_rule_label()?;
            let expr = self.expression()?;
            self.expect(TokenKind::Semi)?;
            rules.push(DomainRule { label, expr });
            if matches!(
                self.peek(),
                TokenKind::Keyword(Kw::EndEntity | Kw::EndType | Kw::EndRule) | TokenKind::Eof
            ) {
                break;
            }
        }
        Ok(rules)
    }

    /// `subtype_constraint_decl = subtype_constraint_head subtype_constraint_body END_SUBTYPE_CONSTRAINT ';'`
    fn subtype_constraint_decl(&mut self) -> PResult<SubtypeConstraintDecl> {
        let start = self.expect_kw(Kw::SubtypeConstraint)?.span;
        let name = self.ident()?;
        self.expect_kw(Kw::For)?;
        let entity = self.ident()?;
        self.expect(TokenKind::Semi)?;
        // subtype_constraint_body = [ abstract_supertype ] [ total_over ] [ supertype_expression ';' ]
        let abstract_supertype = if self.eat_kw(Kw::Abstract) {
            self.expect_kw(Kw::Supertype)?;
            self.expect(TokenKind::Semi)?;
            true
        } else {
            false
        };
        let total_over = if self.eat_kw(Kw::TotalOver) {
            let ids = self.paren_ident_list()?;
            self.expect(TokenKind::Semi)?;
            ids
        } else {
            Vec::new()
        };
        let expr = if self.at_kw(Kw::EndSubtypeConstraint) {
            None
        } else {
            let e = self.supertype_expression()?;
            self.expect(TokenKind::Semi)?;
            Some(e)
        };
        self.expect_kw(Kw::EndSubtypeConstraint)?;
        self.expect(TokenKind::Semi)?;
        Ok(SubtypeConstraintDecl {
            name,
            entity,
            abstract_supertype,
            total_over,
            expr,
            span: self.span_from(start),
        })
    }

    // -----------------------------------------------------------------
    // Algorithms
    // -----------------------------------------------------------------

    /// `function_decl = function_head algorithm_head stmt { stmt } END_FUNCTION ';'`
    /// `function_head = FUNCTION function_id [ '(' formal_parameter { ';' formal_parameter } ')' ] ':' parameter_type ';'`
    fn function_decl(&mut self) -> PResult<FunctionDecl> {
        let start = self.expect_kw(Kw::Function)?.span;
        let name = self.ident()?;
        let params = self.opt_formal_parameters(false)?;
        self.expect(TokenKind::Colon)?;
        let return_type = self.type_spec(TypeCtx::Parameter)?;
        self.expect(TokenKind::Semi)?;
        let head = self.algorithm_head()?;
        let body = self.stmts_until(&[Kw::EndFunction])?;
        self.expect_kw(Kw::EndFunction)?;
        self.expect(TokenKind::Semi)?;
        Ok(FunctionDecl {
            name,
            params,
            return_type,
            head,
            body,
            span: self.span_from(start),
        })
    }

    /// `procedure_decl = procedure_head algorithm_head { stmt } END_PROCEDURE ';'`
    /// `procedure_head = PROCEDURE procedure_id [ '(' [ VAR ] formal_parameter { ';' [ VAR ] formal_parameter } ')' ] ';'`
    fn procedure_decl(&mut self) -> PResult<ProcedureDecl> {
        let start = self.expect_kw(Kw::Procedure)?.span;
        let name = self.ident()?;
        let params = self.opt_formal_parameters(true)?;
        self.expect(TokenKind::Semi)?;
        let head = self.algorithm_head()?;
        let body = self.stmts_until(&[Kw::EndProcedure])?;
        self.expect_kw(Kw::EndProcedure)?;
        self.expect(TokenKind::Semi)?;
        Ok(ProcedureDecl {
            name,
            params,
            head,
            body,
            span: self.span_from(start),
        })
    }

    /// `rule_decl = rule_head algorithm_head { stmt } where_clause END_RULE ';'`
    /// `rule_head = RULE rule_id FOR '(' entity_ref { ',' entity_ref } ')' ';'`
    fn rule_decl(&mut self) -> PResult<RuleDecl> {
        let start = self.expect_kw(Kw::Rule)?.span;
        let name = self.ident()?;
        self.expect_kw(Kw::For)?;
        let entities = self.paren_ident_list()?;
        self.expect(TokenKind::Semi)?;
        let head = self.algorithm_head()?;
        let body = self.stmts_until(&[Kw::Where])?;
        if !self.at_kw(Kw::Where) {
            return Err(self.unexpected("WHERE (a rule requires a where clause)"));
        }
        let where_rules = self.opt_where_clause()?;
        self.expect_kw(Kw::EndRule)?;
        self.expect(TokenKind::Semi)?;
        Ok(RuleDecl {
            name,
            entities,
            head,
            body,
            where_rules,
            span: self.span_from(start),
        })
    }

    /// `formal_parameter = parameter_id { ',' parameter_id } ':' parameter_type`
    fn opt_formal_parameters(&mut self, allow_var: bool) -> PResult<Vec<FormalParam>> {
        let mut params = Vec::new();
        if !self.eat(TokenKind::LParen) {
            return Ok(params);
        }
        loop {
            let var = allow_var && self.eat_kw(Kw::Var);
            let names = self.ident_list()?;
            self.expect(TokenKind::Colon)?;
            let ty = self.type_spec(TypeCtx::Parameter)?;
            params.push(FormalParam { names, var, ty });
            if !self.eat(TokenKind::Semi) {
                break;
            }
        }
        self.expect(TokenKind::RParen)?;
        Ok(params)
    }

    /// `algorithm_head = { declaration } [ constant_decl ] [ local_decl ]`
    fn algorithm_head(&mut self) -> PResult<AlgorithmHead> {
        let mut head = AlgorithmHead::default();
        while matches!(
            self.peek(),
            TokenKind::Keyword(
                Kw::Entity | Kw::Type | Kw::Function | Kw::Procedure | Kw::SubtypeConstraint
            )
        ) {
            self.enter()?;
            let d = self.declaration();
            self.leave();
            head.declarations.push(d?);
        }
        if self.at_kw(Kw::Constant) {
            head.constants = self.constant_decl()?;
        }
        // local_decl = LOCAL local_variable { local_variable } END_LOCAL ';'
        // local_variable = variable_id { ',' variable_id } ':' parameter_type [ ':=' expression ] ';'
        if self.eat_kw(Kw::Local) {
            loop {
                let names = self.ident_list()?;
                self.expect(TokenKind::Colon)?;
                let ty = self.type_spec(TypeCtx::Parameter)?;
                let init = if self.eat(TokenKind::Assign) {
                    Some(self.expression()?)
                } else {
                    None
                };
                self.expect(TokenKind::Semi)?;
                head.locals.push(LocalVar { names, ty, init });
                if self.at_kw(Kw::EndLocal) {
                    break;
                }
            }
            self.expect_kw(Kw::EndLocal)?;
            self.expect(TokenKind::Semi)?;
        }
        Ok(head)
    }

    // -----------------------------------------------------------------
    // Statements
    // -----------------------------------------------------------------

    /// Parses statements until one of the `end` keywords (not consumed).
    fn stmts_until(&mut self, end: &[Kw]) -> PResult<Vec<Stmt>> {
        let mut body = Vec::new();
        loop {
            match self.peek() {
                TokenKind::Keyword(kw) if end.contains(&kw) => return Ok(body),
                TokenKind::Eof => {
                    let names: Vec<_> = end.iter().map(|k| k.as_str()).collect();
                    return Err(self.unexpected(names.join(" or ")));
                }
                _ => body.push(self.stmt()?),
            }
        }
    }

    fn stmt(&mut self) -> PResult<Stmt> {
        self.enter()?;
        let r = self.stmt_inner();
        self.leave();
        r
    }

    /// `stmt = alias_stmt | assignment_stmt | case_stmt | compound_stmt | escape_stmt | if_stmt
    ///       | null_stmt | procedure_call_stmt | repeat_stmt | return_stmt | skip_stmt`
    fn stmt_inner(&mut self) -> PResult<Stmt> {
        match self.peek() {
            TokenKind::Semi => {
                self.bump();
                Ok(Stmt::Null)
            }
            TokenKind::Keyword(Kw::Alias) => {
                // ALIAS variable_id FOR general_ref { qualifier } ';' stmt { stmt } END_ALIAS ';'
                self.bump();
                let name = self.ident()?;
                self.expect_kw(Kw::For)?;
                let target = self.postfix_expression()?;
                self.expect(TokenKind::Semi)?;
                let body = self.stmts_until(&[Kw::EndAlias])?;
                self.expect_kw(Kw::EndAlias)?;
                self.expect(TokenKind::Semi)?;
                Ok(Stmt::Alias { name, target, body })
            }
            TokenKind::Keyword(Kw::Case) => self.case_stmt(),
            TokenKind::Keyword(Kw::Begin) => {
                // compound_stmt = BEGIN stmt { stmt } END ';'
                self.bump();
                let body = self.stmts_until(&[Kw::End])?;
                self.expect_kw(Kw::End)?;
                self.expect(TokenKind::Semi)?;
                Ok(Stmt::Compound { body })
            }
            TokenKind::Keyword(Kw::Escape) => {
                self.bump();
                self.expect(TokenKind::Semi)?;
                Ok(Stmt::Escape)
            }
            TokenKind::Keyword(Kw::Skip) => {
                self.bump();
                self.expect(TokenKind::Semi)?;
                Ok(Stmt::Skip)
            }
            TokenKind::Keyword(Kw::If) => {
                // if_stmt = IF logical_expression THEN stmt { stmt } [ ELSE stmt { stmt } ] END_IF ';'
                self.bump();
                let condition = self.expression()?;
                self.expect_kw(Kw::Then)?;
                let then_branch = self.stmts_until(&[Kw::Else, Kw::EndIf])?;
                let else_branch = if self.eat_kw(Kw::Else) {
                    self.stmts_until(&[Kw::EndIf])?
                } else {
                    Vec::new()
                };
                self.expect_kw(Kw::EndIf)?;
                self.expect(TokenKind::Semi)?;
                Ok(Stmt::If {
                    condition,
                    then_branch,
                    else_branch,
                })
            }
            TokenKind::Keyword(Kw::Repeat) => self.repeat_stmt(),
            TokenKind::Keyword(Kw::Return) => {
                // return_stmt = RETURN [ '(' expression ')' ] ';'
                self.bump();
                let value = if self.at(TokenKind::Semi) {
                    None
                } else {
                    Some(self.expression()?)
                };
                self.expect(TokenKind::Semi)?;
                Ok(Stmt::Return { value })
            }
            TokenKind::Keyword(kw) if kw.is_builtin_procedure() => {
                let t = self.bump();
                let procedure = Ident::new(kw.as_str(), t.span);
                let args = self.actual_parameters()?;
                self.expect(TokenKind::Semi)?;
                Ok(Stmt::Call { procedure, args })
            }
            TokenKind::Ident | TokenKind::Keyword(Kw::SelfKw) => {
                // assignment_stmt = general_ref { qualifier } ':=' expression ';'
                // procedure_call_stmt = procedure_ref [ actual_parameter_list ] ';'
                let target = self.postfix_expression()?;
                if self.eat(TokenKind::Assign) {
                    let value = self.expression()?;
                    self.expect(TokenKind::Semi)?;
                    return Ok(Stmt::Assign { target, value });
                }
                let stmt = match target.kind {
                    ExprKind::Ref { name } => Stmt::Call {
                        procedure: name,
                        args: Vec::new(),
                    },
                    ExprKind::Call { function, args } => Stmt::Call {
                        procedure: function,
                        args,
                    },
                    _ => return Err(self.unexpected("':='")),
                };
                self.expect(TokenKind::Semi)?;
                Ok(stmt)
            }
            _ => Err(self.unexpected("statement")),
        }
    }

    /// `case_stmt = CASE selector OF { case_action } [ OTHERWISE ':' stmt ] END_CASE ';'`
    /// `case_action = case_label { ',' case_label } ':' stmt`
    fn case_stmt(&mut self) -> PResult<Stmt> {
        self.expect_kw(Kw::Case)?;
        let selector = self.expression()?;
        self.expect_kw(Kw::Of)?;
        let mut actions = Vec::new();
        while !self.at_kw(Kw::Otherwise) && !self.at_kw(Kw::EndCase) {
            let mut labels = vec![self.expression()?];
            while self.eat(TokenKind::Comma) {
                labels.push(self.expression()?);
            }
            self.expect(TokenKind::Colon)?;
            let stmt = self.stmt()?;
            actions.push(CaseAction { labels, stmt });
        }
        let otherwise = if self.eat_kw(Kw::Otherwise) {
            self.expect(TokenKind::Colon)?;
            Some(Box::new(self.stmt()?))
        } else {
            None
        };
        self.expect_kw(Kw::EndCase)?;
        self.expect(TokenKind::Semi)?;
        Ok(Stmt::Case {
            selector,
            actions,
            otherwise,
        })
    }

    /// `repeat_stmt = REPEAT repeat_control ';' stmt { stmt } END_REPEAT ';'`
    /// `repeat_control = [ increment_control ] [ while_control ] [ until_control ]`
    fn repeat_stmt(&mut self) -> PResult<Stmt> {
        self.expect_kw(Kw::Repeat)?;
        let mut control = RepeatControl::default();
        if self.at(TokenKind::Ident) && self.peek_at(1) == TokenKind::Assign {
            // increment_control = variable_id ':=' bound_1 TO bound_2 [ BY increment ]
            let var = self.ident()?;
            self.bump();
            let from = self.expression()?;
            self.expect_kw(Kw::To)?;
            let to = self.expression()?;
            let by = if self.eat_kw(Kw::By) {
                Some(self.expression()?)
            } else {
                None
            };
            control.increment = Some(IncrementControl { var, from, to, by });
        }
        if self.eat_kw(Kw::While) {
            control.while_cond = Some(self.expression()?);
        }
        if self.eat_kw(Kw::Until) {
            control.until_cond = Some(self.expression()?);
        }
        self.expect(TokenKind::Semi)?;
        let body = self.stmts_until(&[Kw::EndRepeat])?;
        self.expect_kw(Kw::EndRepeat)?;
        self.expect(TokenKind::Semi)?;
        Ok(Stmt::Repeat {
            control: Box::new(control),
            body,
        })
    }

    // -----------------------------------------------------------------
    // Expressions
    // -----------------------------------------------------------------

    /// `expression = simple_expression [ rel_op_extended simple_expression ]`
    fn expression(&mut self) -> PResult<Expr> {
        self.enter()?;
        let r = self.expression_inner();
        self.leave();
        r
    }

    fn expression_inner(&mut self) -> PResult<Expr> {
        let lhs = self.simple_expression()?;
        let op = match self.peek() {
            TokenKind::Lt => BinaryOp::Lt,
            TokenKind::Gt => BinaryOp::Gt,
            TokenKind::Le => BinaryOp::Le,
            TokenKind::Ge => BinaryOp::Ge,
            TokenKind::Ne => BinaryOp::Ne,
            TokenKind::Eq => BinaryOp::Eq,
            TokenKind::InstanceNe => BinaryOp::InstanceNe,
            TokenKind::InstanceEq => BinaryOp::InstanceEq,
            TokenKind::Keyword(Kw::In) => BinaryOp::In,
            TokenKind::Keyword(Kw::Like) => BinaryOp::Like,
            _ => return Ok(lhs),
        };
        self.bump();
        let rhs = self.simple_expression()?;
        Ok(binary(op, lhs, rhs))
    }

    /// `simple_expression = term { add_like_op term }`
    fn simple_expression(&mut self) -> PResult<Expr> {
        let mut lhs = self.term()?;
        loop {
            let op = match self.peek() {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                TokenKind::Keyword(Kw::Or) => BinaryOp::Or,
                TokenKind::Keyword(Kw::Xor) => BinaryOp::Xor,
                _ => return Ok(lhs),
            };
            self.bump();
            let rhs = self.term()?;
            lhs = binary(op, lhs, rhs);
        }
    }

    /// `term = factor { multiplication_like_op factor }`
    fn term(&mut self) -> PResult<Expr> {
        let mut lhs = self.factor()?;
        loop {
            let op = match self.peek() {
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::RealDiv,
                TokenKind::Keyword(Kw::Div) => BinaryOp::IntDiv,
                TokenKind::Keyword(Kw::Mod) => BinaryOp::Mod,
                TokenKind::Keyword(Kw::And) => BinaryOp::And,
                TokenKind::Concat => BinaryOp::Combine,
                _ => return Ok(lhs),
            };
            self.bump();
            let rhs = self.factor()?;
            lhs = binary(op, lhs, rhs);
        }
    }

    /// `factor = simple_factor [ '**' simple_factor ]`
    fn factor(&mut self) -> PResult<Expr> {
        let lhs = self.simple_factor()?;
        if self.eat(TokenKind::Pow) {
            let rhs = self.simple_factor()?;
            return Ok(binary(BinaryOp::Pow, lhs, rhs));
        }
        Ok(lhs)
    }

    /// `simple_factor = aggregate_initializer | entity_constructor | enumeration_reference
    ///                | interval | query_expression | ( [ unary_op ] ( '(' expression ')' | primary ) )`
    fn simple_factor(&mut self) -> PResult<Expr> {
        self.enter()?;
        let r = self.simple_factor_inner();
        self.leave();
        r
    }

    fn simple_factor_inner(&mut self) -> PResult<Expr> {
        let start = self.tok().span;
        let unary = match self.peek() {
            TokenKind::Plus => Some(UnaryOp::Plus),
            TokenKind::Minus => Some(UnaryOp::Minus),
            TokenKind::Keyword(Kw::Not) => Some(UnaryOp::Not),
            _ => None,
        };
        if let Some(op) = unary {
            self.bump();
            let operand = self.simple_factor()?;
            return Ok(Expr::new(
                ExprKind::Unary {
                    op,
                    operand: Box::new(operand),
                },
                self.span_from(start),
            ));
        }
        match self.peek() {
            TokenKind::LBracket => self.aggregate_initializer(),
            TokenKind::LBrace => self.interval(),
            TokenKind::Keyword(Kw::Query) => self.query_expression(),
            TokenKind::LParen => {
                self.bump();
                let inner = self.expression()?;
                self.expect(TokenKind::RParen)?;
                // The grammar allows no qualifiers after a parenthesized
                // expression; accepting them is harmless and unambiguous.
                self.qualifiers(inner, start)
            }
            _ => self.postfix_expression(),
        }
    }

    /// `primary = literal | ( qualifiable_factor { qualifier } )`
    fn postfix_expression(&mut self) -> PResult<Expr> {
        let start = self.tok().span;
        let t = self.tok();
        let kind = match t.kind {
            TokenKind::Integer => {
                self.bump();
                let value = self
                    .text(t.span)
                    .parse::<i64>()
                    .map_err(|_| Error::new(ErrorKind::IntegerOverflow, t.span))?;
                return Ok(Expr::new(ExprKind::Integer { value }, t.span));
            }
            TokenKind::Real => {
                self.bump();
                let value = self
                    .text(t.span)
                    .parse::<f64>()
                    .map_err(|_| Error::new(ErrorKind::InvalidNumber, t.span))?;
                return Ok(Expr::new(ExprKind::Real { value }, t.span));
            }
            TokenKind::SimpleString | TokenKind::EncodedString => {
                let value = self.string_literal()?;
                // String literals may be indexed: 'abc'[2].
                return self.qualifiers(Expr::new(ExprKind::String { value }, t.span), start);
            }
            TokenKind::Binary => {
                self.bump();
                let bits = self.text(t.span)[1..].to_owned();
                return Ok(Expr::new(ExprKind::BinaryLiteral { bits }, t.span));
            }
            TokenKind::Keyword(Kw::True) => self.logical(LogicalLiteral::True),
            TokenKind::Keyword(Kw::False) => self.logical(LogicalLiteral::False),
            TokenKind::Keyword(Kw::Unknown) => self.logical(LogicalLiteral::Unknown),
            TokenKind::Question => {
                self.bump();
                ExprKind::Indeterminate
            }
            TokenKind::Keyword(Kw::ConstE) => {
                self.bump();
                ExprKind::ConstE
            }
            TokenKind::Keyword(Kw::Pi) => {
                self.bump();
                ExprKind::Pi
            }
            TokenKind::Keyword(Kw::SelfKw) => {
                self.bump();
                ExprKind::SelfRef
            }
            TokenKind::Keyword(kw) if kw.is_builtin_function() => {
                self.bump();
                let function = Ident::new(kw.as_str(), t.span);
                let args = self.actual_parameters()?;
                ExprKind::Call { function, args }
            }
            TokenKind::Ident => {
                let name = self.ident()?;
                if self.at(TokenKind::LParen) {
                    let args = self.actual_parameters()?;
                    ExprKind::Call {
                        function: name,
                        args,
                    }
                } else {
                    ExprKind::Ref { name }
                }
            }
            _ => return Err(self.unexpected("expression")),
        };
        let base = Expr::new(kind, self.span_from(start));
        self.qualifiers(base, start)
    }

    fn logical(&mut self, value: LogicalLiteral) -> ExprKind {
        self.bump();
        ExprKind::Logical { value }
    }

    /// `{ qualifier }` where
    /// `qualifier = attribute_qualifier | group_qualifier | index_qualifier`
    fn qualifiers(&mut self, mut base: Expr, start: Span) -> PResult<Expr> {
        loop {
            let kind = match self.peek() {
                TokenKind::Dot => {
                    self.bump();
                    let name = self.ident()?;
                    ExprKind::Attribute {
                        base: Box::new(base),
                        name,
                    }
                }
                TokenKind::Backslash => {
                    self.bump();
                    let entity = self.ident()?;
                    ExprKind::Group {
                        base: Box::new(base),
                        entity,
                    }
                }
                TokenKind::LBracket => {
                    self.bump();
                    let low = Box::new(self.expression()?);
                    let high = if self.eat(TokenKind::Colon) {
                        Some(Box::new(self.expression()?))
                    } else {
                        None
                    };
                    self.expect(TokenKind::RBracket)?;
                    ExprKind::Index {
                        base: Box::new(base),
                        low,
                        high,
                    }
                }
                _ => return Ok(base),
            };
            base = Expr::new(kind, self.span_from(start));
        }
    }

    /// `actual_parameter_list = '(' parameter { ',' parameter } ')'`
    /// (an empty list is accepted for entity constructors).
    fn actual_parameters(&mut self) -> PResult<Vec<Expr>> {
        self.expect(TokenKind::LParen)?;
        let mut args = Vec::new();
        if self.eat(TokenKind::RParen) {
            return Ok(args);
        }
        loop {
            args.push(self.expression()?);
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen)?;
        Ok(args)
    }

    /// `aggregate_initializer = '[' [ element { ',' element } ] ']'`
    /// `element = expression [ ':' repetition ]`
    fn aggregate_initializer(&mut self) -> PResult<Expr> {
        let start = self.expect(TokenKind::LBracket)?.span;
        let mut elements = Vec::new();
        if !self.at(TokenKind::RBracket) {
            loop {
                let value = self.expression()?;
                let repeat = if self.eat(TokenKind::Colon) {
                    Some(self.expression()?)
                } else {
                    None
                };
                elements.push(AggregateElement { value, repeat });
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
        }
        self.expect(TokenKind::RBracket)?;
        let base = Expr::new(ExprKind::Aggregate { elements }, self.span_from(start));
        self.qualifiers(base, start)
    }

    /// `interval = '{' interval_low interval_op interval_item interval_op interval_high '}'`
    fn interval(&mut self) -> PResult<Expr> {
        let start = self.expect(TokenKind::LBrace)?.span;
        let low = self.simple_expression()?;
        let low_op = self.interval_op()?;
        let item = self.simple_expression()?;
        let high_op = self.interval_op()?;
        let high = self.simple_expression()?;
        self.expect(TokenKind::RBrace)?;
        Ok(Expr::new(
            ExprKind::Interval {
                low: Box::new(low),
                low_op,
                item: Box::new(item),
                high_op,
                high: Box::new(high),
            },
            self.span_from(start),
        ))
    }

    fn interval_op(&mut self) -> PResult<IntervalOp> {
        if self.eat(TokenKind::Lt) {
            Ok(IntervalOp::Lt)
        } else if self.eat(TokenKind::Le) {
            Ok(IntervalOp::Le)
        } else {
            Err(self.unexpected("'<' or '<='"))
        }
    }

    /// `query_expression = QUERY '(' variable_id '<*' aggregate_source '|' logical_expression ')'`
    fn query_expression(&mut self) -> PResult<Expr> {
        let start = self.expect_kw(Kw::Query)?.span;
        self.expect(TokenKind::LParen)?;
        let var = self.ident()?;
        self.expect(TokenKind::LtStar)?;
        let source = self.simple_expression()?;
        self.expect(TokenKind::Bar)?;
        let condition = self.expression()?;
        self.expect(TokenKind::RParen)?;
        let base = Expr::new(
            ExprKind::Query {
                var,
                source: Box::new(source),
                condition: Box::new(condition),
            },
            self.span_from(start),
        );
        self.qualifiers(base, start)
    }

    /// `string_literal = simple_string_literal | encoded_string_literal`
    fn string_literal(&mut self) -> PResult<String> {
        let t = self.tok();
        let decoded = match t.kind {
            TokenKind::SimpleString => Some(lexer::decode_simple_string(self.text(t.span))),
            TokenKind::EncodedString => lexer::decode_encoded_string(self.text(t.span)),
            _ => return Err(self.unexpected("string literal")),
        };
        self.bump();
        decoded.ok_or_else(|| Error::new(ErrorKind::InvalidEncodedString, t.span))
    }
}

fn binary(op: BinaryOp, lhs: Expr, rhs: Expr) -> Expr {
    let span = lhs.span.to(rhs.span);
    Expr::new(
        ExprKind::Binary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        },
        span,
    )
}
