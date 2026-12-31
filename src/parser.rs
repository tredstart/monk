use crate::ast::*;
use crate::lexer::{Token, TokenKind, lex};
use crate::span::{Error, Span};

pub fn parse(src: &str) -> Result<Program, Error> {
    let tokens = lex(src)?;
    Parser::new(tokens).program()
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn program(mut self) -> Result<Program, Error> {
        let mut items = Vec::new();
        while !self.at_eof() {
            let annotations = self.annotations()?;
            if self.at_eof() {
                if annotations.is_empty() {
                    break;
                }
                return Err(self.error("annotation has nothing to annotate"));
            }
            items.push(self.item(annotations)?);
        }
        Ok(Program { items })
    }

    fn annotations(&mut self) -> Result<Vec<TypeExpr>, Error> {
        let mut out = Vec::new();
        while self.check(&TokenKind::Annotation) {
            let line = self.bump().span.line;
            let before = out.len();
            while !self.at_eof() && self.peek().span.line == line {
                out.push(self.parse_type()?);
            }
            if out.len() == before {
                return Err(self.error("annotation needs at least one type"));
            }
        }
        Ok(out)
    }

    fn item(&mut self, annotations: Vec<TypeExpr>) -> Result<Item, Error> {
        let start = self.peek().span;
        if self.at_word("import") {
            return Err(self.error("imports must be bound: `name = import \"path\"`"));
        }
        let kind = if self.at_word("test")
            && matches!(
                self.tokens.get(self.pos + 1).map(|token| &token.kind),
                Some(TokenKind::Str(_))
            )
        {
            self.test_decl()?
        } else if self.at_word("type") {
            self.type_decl()?
        } else if self.at_word("union") {
            self.union_decl()?
        } else if self.at_word("enum") {
            self.enum_decl()?
        } else if self.at_word("extern") {
            self.extern_decl()?
        } else {
            self.definition()?
        };
        Ok(Item {
            annotations,
            module: None,
            kind,
            span: self.span_from(start),
        })
    }

    fn definition(&mut self) -> Result<ItemKind, Error> {
        let name = self.expect_ident("definition name")?.0;
        let params = self.params()?;
        let eq = self.expect(&TokenKind::Eq, "`=`")?.span;
        if params.is_empty() && self.at_word("import") {
            self.bump();
            let path = self.import_path()?;
            return Ok(ItemKind::Import { path, alias: name });
        }
        if !params.is_empty() || self.peek().span.line > eq.line {
            let body = self.block_until(&["end"])?;
            self.expect_word("end")?;
            return Ok(ItemKind::Fn { name, params, body });
        }
        let value = self.expr(true)?;
        if self.eat_word("end") {
            let span = self.span_from(value.span);
            let body = Block {
                stmts: vec![Stmt {
                    annotations: Vec::new(),
                    kind: StmtKind::Expr(value),
                    span,
                }],
                span,
            };
            return Ok(ItemKind::Fn { name, params, body });
        }
        Ok(ItemKind::Let { name, value })
    }


    fn test_decl(&mut self) -> Result<ItemKind, Error> {
        let start = self.peek().span;
        self.expect_word("test")?;
        let name = match self.peek().kind.clone() {
            TokenKind::Str(name) => {
                self.bump();
                name
            }
            _ => return Err(self.error("test needs a string name")),
        };
        let eq = self.expect(&TokenKind::Eq, "`=`")?.span;
        let body = if self.at_word("end") {
            self.bump();
            Block {
                stmts: Vec::new(),
                span: self.span_from(start),
            }
        } else if self.peek().span.line > eq.line {
            let body = self.block_until(&["end"])?;
            self.expect_word("end")?;
            body
        } else {
            let value = self.expr(true)?;
            self.expect_word("end")?;
            let span = self.span_from(value.span);
            Block {
                stmts: vec![Stmt {
                    annotations: Vec::new(),
                    kind: StmtKind::Expr(value),
                    span,
                }],
                span,
            }
        };
        Ok(ItemKind::Test { name, body })
    }

    fn extern_decl(&mut self) -> Result<ItemKind, Error> {
        self.expect_word("extern")?;
        let (name, _) = self.expect_ident("extern name")?;
        let params = self.params()?;
        self.expect(&TokenKind::Eq, "`=`")?;
        let symbol = match self.peek().kind.clone() {
            TokenKind::Str(symbol) => {
                self.bump();
                symbol
            }
            _ => return Err(self.error("extern needs a string symbol name")),
        };
        Ok(ItemKind::Extern {
            name,
            symbol,
            params,
        })
    }

    fn type_decl(&mut self) -> Result<ItemKind, Error> {
        let head = self.type_head("type", true)?;
        let body = if self.at_word("fn") {
            self.fn_type()?
        } else {
            let mut fields = Vec::new();
            while !self.at_word("end") {
                if self.at_eof() {
                    return Err(self.error("type is missing `end`"));
                }
                let name = self.expect_ident("field name")?.0;
                let ty = self.parse_type()?;
                fields.push(Field { name, ty });
            }
            self.expect_word("end")?;
            TypeBody::Fields(fields)
        };
        Ok(ItemKind::Type { head, body })
    }

    fn union_decl(&mut self) -> Result<ItemKind, Error> {
        let head = self.type_head("union", false)?;
        let mut variants = Vec::new();
        while !self.at_word("end") {
            if self.at_eof() {
                return Err(self.error("union is missing `end`"));
            }
            let name = self.expect_ident("variant name")?;
            let payload = if !self.peek().starts_line && !self.at_word("end") {
                Some(self.parse_type()?)
            } else {
                None
            };
            variants.push(Variant {
                name: name.0,
                payload,
            });
        }
        self.expect_word("end")?;
        Ok(ItemKind::Union { head, variants })
    }

    fn enum_decl(&mut self) -> Result<ItemKind, Error> {
        let head = self.type_head("enum", false)?;
        let mut variants = Vec::new();
        while !self.at_word("end") {
            if self.at_eof() {
                return Err(self.error("enum is missing `end`"));
            }
            variants.push(self.expect_ident("variant name")?.0);
        }
        self.expect_word("end")?;
        Ok(ItemKind::Enum { head, variants })
    }

    fn type_head(&mut self, keyword: &str, allow_owning: bool) -> Result<TypeHead, Error> {
        self.expect_word(keyword)?;
        let mut owning = false;
        let mut params = Vec::new();
        let name = if self.eat(&TokenKind::LParen) {
            owning = allow_owning && self.eat_word("owning");
            let name = self.expect_ident("type name")?.0;
            while !self.eat(&TokenKind::RParen) {
                if self.at_eof() {
                    return Err(self.error("type head is missing `)`"));
                }
                params.push(self.expect_ident("type parameter")?.0);
            }
            name
        } else {
            self.expect_ident("type name")?.0
        };
        self.expect(&TokenKind::Eq, "`=`")?;
        Ok(TypeHead {
            name,
            params,
            owning,
        })
    }

    fn fn_type(&mut self) -> Result<TypeBody, Error> {
        self.expect_word("fn")?;
        let mut types = Vec::new();
        while !self.at_word("end") {
            if self.at_eof() {
                return Err(self.error("function type is missing `end`"));
            }
            types.push(self.parse_type()?);
        }
        self.expect_word("end")?;
        let Some(ret) = types.pop() else {
            return Err(self.error("function type needs a return type"));
        };
        Ok(TypeBody::Fn {
            params: types,
            ret: Box::new(ret),
        })
    }

    fn parse_type(&mut self) -> Result<TypeExpr, Error> {
        let start = self.peek().span;
        let kind = if self.eat(&TokenKind::LBracket) {
            if self.eat_growable_marker() {
                TypeExprKind::Growable(Box::new(self.parse_type()?))
            } else if let TokenKind::Int(value) = self.peek().kind {
                let len_span = self.peek().span;
                self.bump();
                if value <= 0 {
                    return Err(Error::new(
                        "fixed array length must be greater than zero",
                        len_span,
                    ));
                }
                self.expect(&TokenKind::RBracket, "`]`")?;
                let elem = self.parse_type()?;
                TypeExprKind::Fixed {
                    len: value as u64,
                    elem: Box::new(elem),
                }
            } else {
                self.expect(&TokenKind::RBracket, "`]`")?;
                TypeExprKind::Slice(Box::new(self.parse_type()?))
            }
        } else if self.eat(&TokenKind::LParen) {
            let name = self.name_path()?;
            let mut args = Vec::new();
            while !self.eat(&TokenKind::RParen) {
                if self.at_eof() {
                    return Err(self.error("type application is missing `)`"));
                }
                args.push(self.parse_type()?);
            }
            TypeExprKind::Apply { name, args }
        } else {
            TypeExprKind::Name(self.name_path()?)
        };
        Ok(TypeExpr {
            kind,
            span: self.span_from(start),
        })
    }

    fn name_path(&mut self) -> Result<String, Error> {
        let mut name = self.expect_ident("name")?.0;
        while self.check(&TokenKind::Dot) {
            self.bump();
            name.push('.');
            name.push_str(&self.expect_ident("name after `.`")?.0);
        }
        Ok(name)
    }

    fn params(&mut self) -> Result<Vec<Param>, Error> {
        let mut params = Vec::new();
        while !self.check(&TokenKind::Eq) {
            if self.at_eof() {
                return Err(self.error("parameter list is missing `=`"));
            }
            let start = self.peek().span;
            let (name, consume) = if self.eat(&TokenKind::LParen) {
                self.expect_word("consume")?;
                let name = self.expect_ident("consumed parameter")?.0;
                self.expect(&TokenKind::RParen, "`)`")?;
                (name, true)
            } else {
                (self.expect_ident("parameter")?.0, false)
            };
            params.push(Param {
                name,
                consume,
                span: self.span_from(start),
            });
        }
        Ok(params)
    }

    fn block_until(&mut self, stops: &[&str]) -> Result<Block, Error> {
        let start = self.peek().span;
        let mut stmts = Vec::new();
        loop {
            if self.at_eof() {
                return Err(self.error("block is missing `end`"));
            }
            if stops.iter().any(|stop| self.at_word(stop)) {
                break;
            }
            stmts.push(self.stmt()?);
        }
        Ok(Block {
            stmts,
            span: self.span_from(start),
        })
    }

    fn match_body(&mut self) -> Result<Block, Error> {
        let start = self.peek().span;
        let mut stmts = Vec::new();
        loop {
            if self.at_eof() {
                return Err(self.error("match is missing `end`"));
            }
            if self.at_word("end") || self.arm_start() {
                break;
            }
            stmts.push(self.stmt()?);
        }
        Ok(Block {
            stmts,
            span: self.span_from(start),
        })
    }

    fn stmt(&mut self) -> Result<Stmt, Error> {
        let start = self.peek().span;
        let annotations = if self.check(&TokenKind::Annotation) {
            self.annotations()?
        } else {
            Vec::new()
        };
        if !annotations.is_empty() && self.at_eof() {
            return Err(self.error("annotation has nothing to annotate"));
        }
        let kind = if self.at_word("mut") && (self.binding_after(1) || self.binding_eq_after(1)) {
            self.bump();
            let name = self.expect_ident("binding name")?.0;
            if !self.eat(&TokenKind::ColonEq) {
                self.expect(&TokenKind::Eq, "`:=` or `=`")?;
            }
            let value = self.expr(true)?;
            StmtKind::Let {
                name,
                mutable: true,
                value,
            }
        } else if self.next_is_binding() {
            let name = self.expect_ident("binding name")?.0;
            self.expect(&TokenKind::ColonEq, "`:=`")?;
            let value = self.expr(true)?;
            StmtKind::Let {
                name,
                mutable: false,
                value,
            }
        } else {
            let target = self.expr(true)?;
            if self.eat(&TokenKind::Eq) {
                let value = self.expr(true)?;
                StmtKind::Assign { target, value }
            } else {
                StmtKind::Expr(target)
            }
        };
        Ok(Stmt {
            annotations,
            kind,
            span: self.span_from(start),
        })
    }

    fn expr(&mut self, allow_variant_payload: bool) -> Result<Expr, Error> {
        let value = self.postfix(allow_variant_payload)?;
        if self.at_word("or") {
            let start = value.span;
            self.bump();
            let fallback = self.expr(allow_variant_payload)?;
            return Ok(Expr {
                kind: ExprKind::Or {
                    value: Box::new(value),
                    fallback: Box::new(fallback),
                },
                span: self.span_from(start),
            });
        }
        Ok(value)
    }

    fn postfix(&mut self, allow_variant_payload: bool) -> Result<Expr, Error> {
        let mut value = self.primary(allow_variant_payload)?;
        if matches!(value.kind, ExprKind::Type(_)) {
            return Ok(value);
        }
        loop {
            if self.check(&TokenKind::Dot)
                && !self.peek().starts_line
                && self.peek().span.start == value.span.end
            {
                let start = value.span;
                self.bump();
                let name = self.expect_ident("field name")?.0;
                value = Expr {
                    kind: ExprKind::Field {
                        target: Box::new(value),
                        name,
                    },
                    span: self.span_from(start),
                };
            } else if self.check(&TokenKind::LBracket)
                && !self.peek().starts_line
                && !matches!(
                    self.tokens.get(self.pos + 1).map(|token| &token.kind),
                    Some(TokenKind::RBracket)
                )
                && !self.growable_marker_at(self.pos + 1)
            {
                let start = value.span;
                self.bump();
                let first = if self.check(&TokenKind::Colon) {
                    None
                } else {
                    Some(Box::new(self.expr(true)?))
                };
                if self.eat(&TokenKind::Colon) {
                    let end = if self.check(&TokenKind::RBracket) {
                        None
                    } else {
                        Some(Box::new(self.expr(true)?))
                    };
                    self.expect(&TokenKind::RBracket, "`]`")?;
                    value = Expr {
                        kind: ExprKind::Slice {
                            target: Box::new(value),
                            start: first,
                            end,
                        },
                        span: self.span_from(start),
                    };
                } else {
                    let Some(index) = first else {
                        return Err(self.error("index needs an expression"));
                    };
                    self.expect(&TokenKind::RBracket, "`]`")?;
                    value = Expr {
                        kind: ExprKind::Index {
                            target: Box::new(value),
                            index,
                        },
                        span: self.span_from(start),
                    };
                }
            } else {
                break;
            }
        }
        Ok(value)
    }

    fn primary(&mut self, allow_variant_payload: bool) -> Result<Expr, Error> {
        let token = self.peek().clone();
        let start = token.span;
        let kind = match token.kind {
            TokenKind::Int(value) => {
                self.bump();
                ExprKind::Int(value)
            }
            TokenKind::Float(value) => {
                self.bump();
                ExprKind::Float(value)
            }
            TokenKind::Str(value) => {
                self.bump();
                ExprKind::Str(value)
            }
            TokenKind::Char(value) => {
                self.bump();
                ExprKind::Char(value)
            }
            TokenKind::Ident(name) => {
                match name.as_str() {
                    "if" => return self.if_expr(start),
                    "while" => return self.while_expr(start),
                    "match" => return self.match_expr(start),
                    "region" => return self.region_expr(start),
                    "subregion" => return self.subregion_expr(start),
                    "using" => return self.using_expr(start),
                    "fn" => return self.fn_expr(start),
                    _ => {}
                }
                self.bump();
                match name.as_str() {
                    "true" => ExprKind::Bool(true),
                    "false" => ExprKind::Bool(false),
                    "null" => ExprKind::Null,
                    "fail" => ExprKind::Fail,
                    _ => ExprKind::Name(name),
                }
            }
            TokenKind::LParen => return self.paren_expr(start),
            TokenKind::LBracket => return self.bracket_expr(start),
            TokenKind::Dot => return self.variant_expr(start, allow_variant_payload),
            _ => return Err(self.error("expected an expression")),
        };
        Ok(Expr {
            kind,
            span: self.span_from(start),
        })
    }

    fn bracket_expr(&mut self, start: Span) -> Result<Expr, Error> {
        self.expect(&TokenKind::LBracket, "`[`")?;
        if self.eat_growable_marker() {
            let inner = self.parse_type()?;
            let ty = TypeExpr {
                kind: TypeExprKind::Growable(Box::new(inner)),
                span: self.span_from(start),
            };
            return Ok(Expr {
                kind: ExprKind::Type(ty),
                span: self.span_from(start),
            });
        }
        if self.fixed_array_type_at(self.pos) {
            let TokenKind::Int(value) = self.peek().kind else {
                unreachable!();
            };
            let len_span = self.peek().span;
            self.bump();
            if value <= 0 {
                return Err(Error::new(
                    "fixed array length must be greater than zero",
                    len_span,
                ));
            }
            self.expect(&TokenKind::RBracket, "`]`")?;
            let elem = self.parse_type()?;
            let ty = TypeExpr {
                kind: TypeExprKind::Fixed {
                    len: value as u64,
                    elem: Box::new(elem),
                },
                span: self.span_from(start),
            };
            return Ok(Expr {
                kind: ExprKind::Type(ty),
                span: self.span_from(start),
            });
        }
        if self.eat(&TokenKind::RBracket) {
            let inner = self.parse_type()?;
            let ty = TypeExpr {
                kind: TypeExprKind::Slice(Box::new(inner)),
                span: self.span_from(start),
            };
            return Ok(Expr {
                kind: ExprKind::Type(ty),
                span: self.span_from(start),
            });
        }
        let mut values = Vec::new();
        loop {
            if self.check(&TokenKind::RBracket) {
                break;
            }
            if self.at_eof() {
                return Err(self.error("list is missing `]`"));
            }
            if self.check(&TokenKind::Comma) {
                return Err(self.error("list elements are separated by spaces, not commas"));
            }
            values.push(self.expr(true)?);
        }
        self.expect(&TokenKind::RBracket, "`]`")?;
        if values.is_empty() {
            return Err(self.error("list needs at least one value"));
        }
        Ok(Expr {
            kind: ExprKind::List(values),
            span: self.span_from(start),
        })
    }

    fn paren_expr(&mut self, start: Span) -> Result<Expr, Error> {
        self.expect(&TokenKind::LParen, "`(`")?;
        if self.at_word("fn") {
            let value = self.fn_expr(self.peek().span)?;
            self.expect(&TokenKind::RParen, "`)`")?;
            return Ok(value);
        }
        if self.check(&TokenKind::Dot) {
            let dot = self.bump().span;
            let name = self.expect_ident("variant name")?.0;
            let mut payload = Vec::new();
            while !self.check(&TokenKind::RParen) {
                if self.at_eof() {
                    return Err(self.error("variant is missing `)`"));
                }
                payload.push(self.expr(false)?);
            }
            self.expect(&TokenKind::RParen, "`)`")?;
            return Ok(Expr {
                kind: ExprKind::Variant { name, payload },
                span: self.span_from(dot),
            });
        }
        let callee = self.form_head()?;
        let is_new = matches!(&callee.kind, ExprKind::Name(name) if name == "new");
        let mut args = Vec::new();
        while !self.check(&TokenKind::RParen) {
            if self.at_eof() {
                return Err(self.error("call is missing `)`"));
            }
            if is_new && !args.is_empty() && self.named_fields_ahead() {
                let start = self.peek().span;
                args.push(self.named_fields_expr(start)?);
            } else {
                args.push(self.expr(false)?);
            }
        }
        self.expect(&TokenKind::RParen, "`)`")?;
        Ok(Expr {
            kind: ExprKind::Call {
                callee: Box::new(callee),
                args,
            },
            span: self.span_from(start),
        })
    }

    fn named_fields_ahead(&self) -> bool {
        self.check(&TokenKind::LParen)
            && matches!(
                self.tokens.get(self.pos + 1).map(|token| &token.kind),
                Some(TokenKind::Dot)
            )
    }

    fn named_fields_expr(&mut self, start: Span) -> Result<Expr, Error> {
        self.expect(&TokenKind::LParen, "`(`")?;
        let mut fields = Vec::new();
        while !self.check(&TokenKind::RParen) {
            if self.at_eof() {
                return Err(self.error("named initializer is missing `)`"));
            }
            self.expect(&TokenKind::Dot, "`.field`")?;
            let name = self.expect_ident("field name")?.0;
            if self.check(&TokenKind::RParen) {
                return Err(self.error(format!("field `{name}` needs a value")));
            }
            let value = self.expr(false)?;
            fields.push((name, value));
        }
        self.expect(&TokenKind::RParen, "`)`")?;
        if fields.is_empty() {
            return Err(self.error("named initializer needs at least one field"));
        }
        Ok(Expr {
            kind: ExprKind::NamedFields(fields),
            span: self.span_from(start),
        })
    }

    fn form_head(&mut self) -> Result<Expr, Error> {
        if self.check(&TokenKind::LBracket) {
            let start = self.peek().span;
            return self.bracket_expr(start);
        }
        let start = self.peek().span;
        let name = match self.peek().kind.clone() {
            TokenKind::Ident(name) => {
                self.bump();
                name
            }
            TokenKind::Eq => {
                self.bump();
                "=".to_string()
            }
            _ => return Err(self.error("expected a function or operator name")),
        };
        let mut end = start.end;
        let mut value = Expr {
            kind: ExprKind::Name(name),
            span: start,
        };
        while self.check(&TokenKind::Dot) && self.peek().span.start == end {
            self.bump();
            let (field, span) = self.expect_ident("field name")?;
            end = span.end;
            let start = value.span;
            value = Expr {
                kind: ExprKind::Field {
                    target: Box::new(value),
                    name: field,
                },
                span: self.span_from(start),
            };
        }
        Ok(value)
    }

    fn variant_expr(&mut self, start: Span, allow_payload: bool) -> Result<Expr, Error> {
        self.expect(&TokenKind::Dot, "`.`")?;
        let name = self.expect_ident("variant name")?.0;
        let mut payload = Vec::new();
        if allow_payload
            && !self.peek().starts_line
            && self.can_start_expr()
            && !self.at_word("or")
            && !self.at_word("end")
            && !self.at_word("else")
        {
            payload.push(self.postfix(false)?);
        }
        Ok(Expr {
            kind: ExprKind::Variant { name, payload },
            span: self.span_from(start),
        })
    }

    fn if_expr(&mut self, start: Span) -> Result<Expr, Error> {
        self.bump();
        let cond = self.expr(true)?;
        let body = self.block_until(&["else", "end"])?;
        let mut branches = vec![IfBranch { cond, body }];
        let mut otherwise = None;
        loop {
            if !self.at_word("else") {
                break;
            }
            let else_span = self.bump().span;
            if self.at_word("if") && self.peek().span.line == else_span.line {
                self.bump();
                let cond = self.expr(true)?;
                let body = self.block_until(&["else", "end"])?;
                branches.push(IfBranch { cond, body });
            } else {
                otherwise = Some(self.block_until(&["end"])?);
                break;
            }
        }
        self.expect_word("end")?;
        Ok(Expr {
            kind: ExprKind::If {
                branches,
                otherwise,
            },
            span: self.span_from(start),
        })
    }

    fn while_expr(&mut self, start: Span) -> Result<Expr, Error> {
        self.bump();
        let cond = self.expr(true)?;
        let body = self.block_until(&["end"])?;
        self.expect_word("end")?;
        Ok(Expr {
            kind: ExprKind::While {
                cond: Box::new(cond),
                body,
            },
            span: self.span_from(start),
        })
    }

    fn match_expr(&mut self, start: Span) -> Result<Expr, Error> {
        self.bump();
        let value = self.expr(true)?;
        let mut arms = Vec::new();
        while !self.at_word("end") {
            if self.at_eof() {
                return Err(self.error("match is missing `end`"));
            }
            let pattern = self.pattern()?;
            let body = self.match_body()?;
            arms.push(MatchArm { pattern, body });
        }
        self.expect_word("end")?;
        Ok(Expr {
            kind: ExprKind::Match {
                value: Box::new(value),
                arms,
            },
            span: self.span_from(start),
        })
    }

    fn pattern(&mut self) -> Result<Pattern, Error> {
        let start = self.peek().span;
        if self.at_word("_") {
            self.bump();
            return Ok(Pattern {
                kind: PatternKind::Wildcard,
                span: start,
            });
        }
        self.expect(&TokenKind::Dot, "`.pattern`")?;
        let name = self.expect_ident("variant name")?.0;
        let mut fields = Vec::new();
        while !self.peek().starts_line && !self.at_eof() {
            if self.check(&TokenKind::Dot) {
                fields.push(self.pattern()?);
            } else if let TokenKind::Ident(name) = self.peek().kind.clone() {
                let field_span = self.bump().span;
                if name == "_" {
                    fields.push(Pattern {
                        kind: PatternKind::Wildcard,
                        span: field_span,
                    });
                } else {
                    fields.push(Pattern {
                        kind: PatternKind::Bind(name),
                        span: field_span,
                    });
                }
            } else {
                break;
            }
        }
        Ok(Pattern {
            kind: PatternKind::Variant { name, fields },
            span: self.span_from(start),
        })
    }

    fn region_expr(&mut self, start: Span) -> Result<Expr, Error> {
        self.bump();
        let name = if !self.peek().starts_line {
            if let TokenKind::Ident(value) = self.peek().kind.clone() {
                self.bump();
                Some(value)
            } else {
                None
            }
        } else {
            None
        };
        let body = self.block_until(&["end"])?;
        self.expect_word("end")?;
        Ok(Expr {
            kind: ExprKind::Region { name, body },
            span: self.span_from(start),
        })
    }

    fn subregion_expr(&mut self, start: Span) -> Result<Expr, Error> {
        self.bump();
        let name = if !self.peek().starts_line {
            if let TokenKind::Ident(value) = self.peek().kind.clone() {
                self.bump();
                Some(value)
            } else {
                None
            }
        } else {
            None
        };
        let body = self.block_until(&["end"])?;
        self.expect_word("end")?;
        Ok(Expr {
            kind: ExprKind::Subregion { name, body },
            span: self.span_from(start),
        })
    }

    fn using_expr(&mut self, start: Span) -> Result<Expr, Error> {
        self.bump();
        let target = self.postfix(true)?;
        let body = self.block_until(&["end"])?;
        self.expect_word("end")?;
        Ok(Expr {
            kind: ExprKind::Using {
                target: Box::new(target),
                body,
            },
            span: self.span_from(start),
        })
    }

    fn fn_expr(&mut self, start: Span) -> Result<Expr, Error> {
        self.bump();
        let params = self.params()?;
        self.expect(&TokenKind::Eq, "`=`")?;
        let body = self.block_until(&["end"])?;
        self.expect_word("end")?;
        Ok(Expr {
            kind: ExprKind::Fn { params, body },
            span: self.span_from(start),
        })
    }

    fn arm_start(&self) -> bool {
        self.peek().starts_line && (self.check(&TokenKind::Dot) || self.at_word("_"))
    }

    fn can_start_expr(&self) -> bool {
        matches!(
            self.peek().kind,
            TokenKind::Int(_)
                | TokenKind::Float(_)
                | TokenKind::Str(_)
                | TokenKind::Char(_)
                | TokenKind::Ident(_)
                | TokenKind::LParen
                | TokenKind::Dot
        )
    }

    fn next_is_binding(&self) -> bool {
        self.binding_after(0)
    }

    fn binding_eq_after(&self, offset: usize) -> bool {
        matches!(
            self.tokens.get(self.pos + offset).map(|token| &token.kind),
            Some(TokenKind::Ident(_))
        ) && matches!(
            self.tokens
                .get(self.pos + offset + 1)
                .map(|token| &token.kind),
            Some(TokenKind::Eq)
        )
    }

    fn binding_after(&self, offset: usize) -> bool {
        matches!(
            self.tokens.get(self.pos + offset).map(|token| &token.kind),
            Some(TokenKind::Ident(_))
        ) && matches!(
            self.tokens
                .get(self.pos + offset + 1)
                .map(|token| &token.kind),
            Some(TokenKind::ColonEq)
        )
    }

    fn at_word(&self, word: &str) -> bool {
        matches!(&self.peek().kind, TokenKind::Ident(value) if value == word)
    }

    fn fixed_array_type_at(&self, pos: usize) -> bool {
        let Some(Token {
            kind: TokenKind::Int(_),
            ..
        }) = self.tokens.get(pos)
        else {
            return false;
        };
        let Some(rbracket) = self.tokens.get(pos + 1) else {
            return false;
        };
        if rbracket.kind != TokenKind::RBracket {
            return false;
        }
        let Some(next) = self.tokens.get(pos + 2) else {
            return false;
        };
        matches!(
            next.kind,
            TokenKind::Ident(_) | TokenKind::LBracket | TokenKind::LParen
        ) && next.span.start == rbracket.span.end
    }

    fn growable_marker_at(&self, pos: usize) -> bool {
        matches!(
            self.tokens.get(pos).map(|token| &token.kind),
            Some(TokenKind::Dot)
        ) && matches!(
            self.tokens.get(pos + 1).map(|token| &token.kind),
            Some(TokenKind::Dot)
        ) && matches!(
            self.tokens.get(pos + 2).map(|token| &token.kind),
            Some(TokenKind::RBracket)
        )
    }

    fn eat_growable_marker(&mut self) -> bool {
        if !self.growable_marker_at(self.pos) {
            return false;
        }
        self.bump();
        self.bump();
        self.bump();
        true
    }

    fn eat_word(&mut self, word: &str) -> bool {
        if self.at_word(word) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect_word(&mut self, word: &str) -> Result<Span, Error> {
        if self.at_word(word) {
            Ok(self.bump().span)
        } else {
            Err(self.error(format!("expected `{word}`")))
        }
    }

    fn import_path(&mut self) -> Result<String, Error> {
        let path = match self.peek().kind.clone() {
            TokenKind::Str(path) | TokenKind::Ident(path) => path,
            _ => return Err(self.error("expected module path")),
        };
        self.bump();
        Ok(path)
    }

    fn expect_ident(&mut self, what: &str) -> Result<(String, Span), Error> {
        if let TokenKind::Ident(name) = self.peek().kind.clone() {
            let span = self.bump().span;
            Ok((name, span))
        } else {
            Err(self.error(format!("expected {what}")))
        }
    }

    fn check(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(kind)
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind, what: &str) -> Result<Token, Error> {
        if self.check(kind) {
            Ok(self.bump())
        } else {
            Err(self.error(format!("expected {what}")))
        }
    }

    fn at_eof(&self) -> bool {
        self.check(&TokenKind::Eof)
    }

    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn bump(&mut self) -> Token {
        let token = self.peek().clone();
        if !matches!(token.kind, TokenKind::Eof) {
            self.pos += 1;
        }
        token
    }

    fn span_from(&self, start: Span) -> Span {
        let end = if self.pos == 0 {
            start.end
        } else {
            self.tokens[self.pos - 1].span.end
        };
        Span::new(start.start, end, start.line, start.column)
    }

    fn error(&self, message: impl Into<String>) -> Error {
        Error::new(message, self.peek().span)
    }
}
