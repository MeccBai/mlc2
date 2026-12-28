//! AST-derived delimiter roles: comparisons must never be mistaken for generics.
use crate::layout::Style;
use mlc_syntax::{
    lexer::{Lexed, TokenPack, token::Token},
    parser::out::*,
};
use std::collections::{HashMap, HashSet};

pub(super) struct Wrap {
    pub start: usize,
    pub end: usize,
    pub breaks: Vec<usize>,
}

pub(super) struct Hints<'a> {
    lexed: &'a Lexed,
    lifted: HashSet<Span>,
    pub roles: HashMap<usize, Style>,
    pub wraps: Vec<Wrap>,
    pub lines: Vec<usize>,
    pub postfix: Vec<usize>,
    pub headers: Vec<(usize, usize)>,
}

impl<'a> Hints<'a> {
    pub fn collect(lexed: &'a Lexed, module: &TempModule) -> Self {
        let mut this = Self {
            lexed,
            lifted: module
                .iter()
                .filter(|(item, _)| crate::lifted(item))
                .map(|(_, span)| *span)
                .collect(),
            roles: HashMap::new(),
            wraps: Vec::new(),
            lines: Vec::new(),
            postfix: Vec::new(),
            headers: Vec::new(),
        };
        for (item, span) in module {
            match item {
                TempGlobalStmt::DriverAttribute(_) | TempGlobalStmt::Inject(_) => {}
                TempGlobalStmt::Func(f) | TempGlobalStmt::Driver(f) => {
                    this.signature(
                        f.symbol.name_span,
                        &f.symbol.generics,
                        &f.symbol.params,
                        f.symbol.return_type.as_ref(),
                    );
                    if let Some(body) = &f.body {
                        this.scope(body);
                    }
                }
                TempGlobalStmt::Interface(f) => {
                    this.interface(&f.symbol);
                    if let Some(body) = &f.body {
                        this.scope(body);
                    }
                }
                TempGlobalStmt::MacroFunc(f) => {
                    if f.receiver.is_some() {
                        this.within(
                            span.start,
                            f.name_span.start,
                            Token::LAngle,
                            Style::Vertical,
                        );
                    }
                    this.signature(f.name_span, &f.generics, &f.params, f.return_type.as_ref());
                    if let Some(check) = &f.pre {
                        this.contract(check, *span);
                    }
                    this.scope(&f.body);
                }
                TempGlobalStmt::Unit(unit) => {
                    this.generics(&unit.generics);
                    if let Some(policy) = &unit.resource
                        && let Some(first) = policy.arguments.first()
                    {
                        this.before(first.1.start, Token::LAngle, Style::Vertical);
                        for ty in &policy.arguments {
                            this.ty(ty);
                        }
                    }
                    for member in unit.members.iter().chain(&unit.aliases) {
                        this.ty(&member.ty);
                    }
                }
                TempGlobalStmt::Using(using) => this.ty(&using.target),
                TempGlobalStmt::Variable(var) => this.variable(var),
                TempGlobalStmt::Generic(generic) => {
                    if let Some(expression) = &generic.expression {
                        this.after(generic.name_span.end, Token::LParen, Style::Vertical);
                        this.parameter_types(&generic.parameters);
                        this.capability(expression);
                        continue;
                    }
                    this.generics(&generic.parameters);
                    for (requirement, span) in &generic.requirements {
                        match requirement {
                            TempConstraints::Interface(symbol) => this.interface(symbol),
                            TempConstraints::Assert(pair) => {
                                this.ty(&pair.0);
                                this.ty(&pair.1);
                            }
                            TempConstraints::Type {
                                argument: Some(_), ..
                            } => this.within(span.start, span.end, Token::LAngle, Style::Vertical),
                            _ => {}
                        }
                    }
                }
                TempGlobalStmt::MacroBinding(binding) => this.macro_binding(binding),
                TempGlobalStmt::MacroUnit(unit) => {
                    for (binding, _) in &unit.bindings {
                        this.macro_binding(binding);
                    }
                }
                TempGlobalStmt::Enum(enumeration) => {
                    if let Some(ty) = &enumeration.underlying {
                        this.ty(ty);
                    }
                    for value in enumeration.values.iter().flatten() {
                        this.expr(value);
                    }
                }
                TempGlobalStmt::Import(_) => (),
            }
        }
        this
    }

    fn macro_binding(&mut self, binding: &TempMacroBinding) {
        self.interface(&binding.symbol);
        if let Some(ty) = &binding.receiver_type {
            self.before(ty.1.start, Token::LAngle, Style::Vertical);
            self.ty(ty);
        }
    }

    fn after(&mut self, offset: usize, kind: Token, style: Style) {
        self.within(offset, usize::MAX, kind, style);
    }

    fn within(&mut self, offset: usize, end: usize, kind: Token, style: Style) {
        let first = self
            .lexed
            .tokens
            .partition_point(|(_, span)| span.start < offset);
        if let Some(relative) = self.lexed.tokens[first..]
            .iter()
            .take_while(|(_, span)| span.start < end)
            .position(|(token, _)| crate::render::kind(token) == kind)
        {
            self.roles.insert(first + relative, style);
        }
    }

    fn before(&mut self, offset: usize, kind: Token, style: Style) {
        let end = self
            .lexed
            .tokens
            .partition_point(|(_, span)| span.end <= offset);
        if let Some(index) = self.lexed.tokens[..end]
            .iter()
            .rposition(|(token, _)| crate::render::kind(token) == kind)
        {
            self.roles.insert(index, style);
        }
    }

    fn generics(&mut self, params: &[TempGenericParam]) {
        if let Some(first) = params.first() {
            self.before(first.name_span.start, Token::LAngle, Style::Vertical);
        }
        self.parameter_types(params);
    }

    fn capability(&mut self, (expr, span): &Spanned<CapabilityExpr>) {
        match expr {
            CapabilityExpr::And(left, right) | CapabilityExpr::Or(left, right) => {
                self.capability(left);
                self.capability(right);
            }
            CapabilityExpr::MacroUnit { target, .. } => self.ty(target),
            CapabilityExpr::Equal(left, right) => {
                self.ty(left);
                self.ty(right);
            }
            CapabilityExpr::Call(_, args) => {
                self.within(span.start, span.end, Token::LParen, Style::Vertical);
                for arg in args {
                    self.ty(arg);
                }
            }
            CapabilityExpr::All {
                source,
                members,
                predicate,
            } => {
                self.within(span.start, span.end, Token::LParen, Style::Vertical);
                if *members {
                    self.before(source.1.start, Token::LAngle, Style::Vertical);
                }
                self.ty(source);
                self.ty(predicate);
            }
            CapabilityExpr::Interface {
                target,
                parameters,
                requirements,
            } => {
                self.generics(parameters);
                self.ty(target);
                for (item, _) in requirements {
                    match item {
                        TempConstraints::Interface(method) => self.interface(method),
                        TempConstraints::Alias(_, target) => self.ty(target),
                        _ => {}
                    }
                }
            }
        }
    }

    fn parameter_types(&mut self, params: &[TempGenericParam]) {
        for param in params {
            if let Some(ty) = &param.const_type {
                self.ty(ty);
            }
            if let Some(first) = param.constraint_args.first() {
                self.before(first.1.start, Token::LAngle, Style::Vertical);
            }
            for ty in &param.constraint_args {
                self.ty(ty);
            }
        }
    }

    fn index(&self, offset: usize) -> usize {
        self.lexed
            .tokens
            .partition_point(|(_, span)| span.start < offset)
    }

    fn find(
        &self,
        start: usize,
        end: usize,
        predicate: impl Fn(&TokenPack) -> bool,
    ) -> Option<usize> {
        let first = self.index(start);
        self.lexed.tokens[first..self.index(end)]
            .iter()
            .position(|(token, _)| predicate(token))
            .map(|index| first + index)
    }

    fn wrap(&mut self, span: Span, breaks: Vec<usize>) {
        if !breaks.is_empty() {
            self.wraps.push(Wrap {
                start: self.index(span.start),
                end: self.index(span.end),
                breaks,
            });
        }
    }

    fn chain(&self, expr: &TempExpr, span: Span, breaks: &mut Vec<usize>) {
        match expr {
            TempExpr::Member {
                base, name_span, ..
            } => {
                self.chain(&base.0, base.1, breaks);
                if let Some(index) = self.find(base.1.end, name_span.start, |token| {
                    matches!(token, TokenPack::Operator(Token::Dot | Token::Arrow))
                }) {
                    breaks.push(index);
                }
            }
            TempExpr::Call {
                callee: TempCallee::Expr(callee),
                args,
            } => {
                if callee.1.start > span.start
                    && let Some(index) = self.index(callee.1.start).checked_sub(1)
                    && crate::render::kind(&self.lexed.tokens[index].0) == Token::Pipe
                {
                    if let Some(first) = args.first() {
                        self.chain(&first.0, first.1, breaks);
                    }
                    breaks.push(index);
                } else {
                    self.chain(&callee.0, callee.1, breaks);
                }
            }
            _ => (),
        }
    }

    fn binary_breaks(&self, expr: &TempExpr, breaks: &mut Vec<usize>) {
        let TempExpr::Binary {
            operands,
            operators,
        } = expr
        else {
            return;
        };
        for (position, operand) in operands.iter().enumerate() {
            if position > 0
                && operators[position - 1] != mlc_syntax::operators::Operator::Index
                && let Some(index) =
                    self.find(operands[position - 1].1.end, operand.1.start, |token| {
                        matches!(token, TokenPack::Operator(_))
                    })
            {
                breaks.push(index);
            }
            self.binary_breaks(&operand.0, breaks);
        }
    }

    fn header(&mut self, (expr, span): &Spanned<TempExpr>, statement: Span) {
        self.expr_at(expr, *span);
        if let Some(brace) = self.find(span.end, statement.end, |token| {
            *token == TokenPack::KeyWord(Token::LBrace)
        }) {
            self.headers.push((self.index(span.start), brace));
        }
    }

    fn write_suffix(&mut self, end: usize) {
        let i = self.index(end);
        let tokens = &self.lexed.tokens;
        if matches!(
            tokens.get(i),
            Some((TokenPack::Operator(Token::Association | Token::Multi), _))
        ) {
            self.postfix.push(i);
            if matches!(
                tokens.get(i + 1),
                Some((
                    TokenPack::Data {
                        kind: Token::IntLiteral,
                        ..
                    },
                    _
                ))
            ) {
                self.postfix.push(i + 1);
            }
        }
    }
    fn signature(
        &mut self,
        name: Span,
        generics: &[TempGenericParam],
        params: &[TempParam],
        returns: Option<&Spanned<TempType>>,
    ) {
        self.generics(generics);
        self.after(name.end, Token::LParen, Style::Vertical);
        for param in params {
            if let Some(ty) = &param.ty {
                self.write_suffix(ty.1.end);
                self.ty(ty);
            }
        }
        if let Some(ty) = returns {
            let start = params
                .last()
                .and_then(|param| param.ty.as_ref().map(|ty| ty.1.end))
                .unwrap_or(name.end);
            let breaks = self
                .find(start, ty.1.start, |token| {
                    *token == TokenPack::Operator(Token::Arrow)
                })
                .into_iter()
                .collect();
            self.wrap((name.start..ty.1.end).into(), breaks);
            self.ty(ty);
        }
    }

    fn interface(&mut self, symbol: &TempInterfaceSymbol) {
        if let Some(span) = symbol.receiver_span {
            self.write_suffix(span.end);
        }
        if let Some(first) = symbol.owner_args.first() {
            self.before(first.1.start, Token::LAngle, Style::Vertical);
        }
        for ty in &symbol.owner_args {
            self.ty(ty);
        }
        self.signature(
            symbol.name_span,
            &symbol.generics,
            &symbol.params,
            symbol.return_type.as_ref(),
        );
    }

    fn variable(&mut self, var: &TempVar) {
        if let Some(ty) = &var.ty {
            self.ty(ty);
        }
        self.expr(&var.initializer);
    }

    fn ty(&mut self, (ty, span): &Spanned<TempType>) {
        match ty {
            TempType::Generic { args, .. } => {
                self.after(span.start, Token::LAngle, Style::Vertical);
                for arg in args {
                    self.ty(arg);
                }
            }
            TempType::Function {
                params, returns, ..
            } => {
                self.after(span.start, Token::LParen, Style::Vertical);
                for param in params {
                    self.write_suffix(param.1.end);
                    self.ty(param);
                }
                if let Some(ty) = returns {
                    self.ty(ty);
                }
            }
            TempType::Projection(inner, _)
            | TempType::Associated(_, inner)
            | TempType::Reference { inner, .. } => self.ty(inner),
            TempType::Resource { inner } => {
                self.within(span.start, span.end, Token::LAngle, Style::Vertical);
                self.ty(inner);
            }
            TempType::Array { element, .. } | TempType::MetaArray { element, .. } => {
                self.ty(element)
            }
            TempType::ConstArgument(expr) => self.expr_at(expr, *span),
            TempType::Path(_)
            | TempType::InferredResource
            | TempType::MutableStr
            | TempType::ConstStr => (),
        }
    }

    fn expr(&mut self, (expr, span): &Spanned<TempExpr>) {
        self.expr_at(expr, *span);
    }

    fn expr_at(&mut self, expr: &TempExpr, span: Span) {
        // The lifted signature and scope already describe this source range.
        // Its synthetic call or initializer has no delimiters of its own.
        if self.lifted.contains(&span) {
            return;
        }
        let mut chain = Vec::new();
        self.chain(expr, span, &mut chain);
        self.wrap(span, chain);
        match expr {
            TempExpr::Control(stmt) => self.scope(&TempScope {
                origin: None,
                statements: vec![((**stmt).clone(), span)],
            }),
            TempExpr::Init { target, values } => {
                self.after(
                    target.as_ref().map_or(span.start, |(_, span)| span.end),
                    Token::LBrace,
                    Style::Packed,
                );
                if let Some(ty) = target {
                    self.ty(ty);
                }
                for value in values {
                    self.expr(value);
                }
            }
            TempExpr::Array(values) => {
                for value in values {
                    self.expr(value);
                }
            }
            TempExpr::Call { callee, args } => {
                match callee {
                    TempCallee::Expr(expr) => {
                        self.expr(expr);
                        let start = if expr.1.end >= span.end {
                            expr.1.start
                        } else {
                            expr.1.end
                        };
                        self.within(start, span.end, Token::LParen, Style::Vertical);
                    }
                    TempCallee::Associated { owner, .. } => {
                        self.ty(owner);
                        self.within(owner.1.end, span.end, Token::LParen, Style::Vertical);
                    }
                    TempCallee::PartialPath { args: types, .. }
                    | TempCallee::GenericPath { args: types, .. } => {
                        if let Some(first) = types.first() {
                            self.before(first.1.start, Token::LAngle, Style::Vertical);
                        }
                        for ty in types {
                            self.ty(ty);
                        }
                        // The first argument follows the call's opening parenthesis.
                        let offset = types.last().map_or(span.start, |(_, span)| span.end);
                        self.within(offset, span.end, Token::LParen, Style::Vertical);
                    }
                }
                for arg in args {
                    self.expr(arg);
                }
            }
            TempExpr::MacroCall { args, generics, .. } => {
                if let Some(first) = generics.first() {
                    self.before(first.1.start, Token::LAngle, Style::Vertical);
                }
                for ty in generics {
                    self.ty(ty);
                }
                self.after(
                    generics.last().map_or(span.start, |t| t.1.end),
                    Token::LParen,
                    Style::Vertical,
                );
                for arg in args {
                    self.expr(arg);
                }
            }
            TempExpr::Unary {
                op: mlc_syntax::operators::Operator::ConditionalReturn,
                value,
            } => {
                self.expr(value);
                self.postfix.push(self.index(span.end) - 1);
            }
            TempExpr::Group(inner) | TempExpr::Unary { value: inner, .. } => self.expr(inner),
            TempExpr::Binary { operands, .. } => {
                let mut breaks = Vec::new();
                self.binary_breaks(expr, &mut breaks);
                self.wrap(span, breaks);
                for value in operands {
                    self.expr(value);
                }
            }
            TempExpr::Member { base, generics, .. } => {
                self.expr(base);
                if let Some(first) = generics.first() {
                    self.before(first.1.start, Token::LAngle, Style::Vertical);
                }
                for argument in generics {
                    self.ty(argument);
                }
            }
            TempExpr::MacroMember { base, .. } => self.expr(base),
            TempExpr::MacroLiteral { literal, .. } => self.expr(literal),
            TempExpr::MacroRequire { .. }
            | TempExpr::MacroAutoCall { .. }
            | TempExpr::MacroContain { .. }
            | TempExpr::Literal { .. }
            | TempExpr::Path(_) => (),
        }
    }

    fn contract(&mut self, check: &TempCheck, span: Span) {
        let mut start = span.start;
        if let Some(binding) = &check.binding {
            if let Some(i) = self.find(start, binding.name_span.start, |t| {
                *t == TokenPack::KeyWord(Token::Pre)
            }) {
                self.lines.push(i);
            }
            self.variable(binding);
            start = binding.initializer.1.end;
        }
        if let Some(i) = self.find(start, check.value.1.start, |t| {
            *t == TokenPack::KeyWord(Token::Check)
        }) {
            self.lines.push(i);
        }
        self.expr(&check.value);
        if let Some(block) = &check.handler {
            if let Some(i) = self.find(check.value.1.end, span.end, |t| {
                *t == TokenPack::KeyWord(Token::Override)
            }) {
                self.lines.push(i);
            }
            self.scope(block);
        }
    }
    fn scope(&mut self, scope: &TempScope) {
        for (stmt, span) in &scope.statements {
            match stmt {
                TempStmt::Variable(var) => self.variable(var),
                TempStmt::Assignment { target, value }
                | TempStmt::CompoundAssignment { target, value, .. } => {
                    self.expr(target);
                    self.expr(value);
                }
                TempStmt::Tail(expr)
                | TempStmt::Yield(expr)
                | TempStmt::Expression(expr)
                | TempStmt::Return(Some(expr)) => self.expr(expr),
                TempStmt::StaticIf {
                    condition,
                    then_scope,
                    else_scope,
                }
                | TempStmt::If {
                    condition,
                    then_scope,
                    else_scope,
                } => {
                    self.header(condition, *span);
                    self.scope(then_scope);
                    if let Some(scope) = else_scope {
                        self.scope(scope);
                    }
                }
                TempStmt::While { condition, scope } => {
                    self.header(condition, *span);
                    self.scope(scope);
                }
                TempStmt::For {
                    iterator, scope, ..
                } => {
                    self.header(iterator, *span);
                    self.scope(scope);
                }
                TempStmt::StaticMatch { value, branches } | TempStmt::Match { value, branches } => {
                    self.expr(value);
                    for (pattern, scope) in branches {
                        if let TempMatchPattern::Expression(expr) = pattern {
                            self.expr(expr);
                        }
                        self.scope(scope);
                    }
                }
                TempStmt::VariantMatch {
                    kind,
                    value,
                    branches,
                    ..
                } => {
                    if matches!(kind, mlc_syntax::parser::out::TempVariantBinding::Match) {
                        self.expr(value);
                    } else {
                        self.header(value, *span);
                    }
                    for (ty, scope) in branches {
                        if let Some(ty) = ty {
                            self.ty(ty);
                        }
                        self.scope(scope);
                    }
                }
                TempStmt::Environment { bindings, scope } => {
                    self.within(span.start, span.end, Token::LParen, Style::Vertical);
                    for binding in bindings {
                        self.expr(&binding.value);
                    }
                    self.scope(scope);
                }
                TempStmt::Anonymous(scope) => self.scope(scope),
                TempStmt::MacroFor {
                    sequence, scope, ..
                } => {
                    self.expr(sequence);
                    self.scope(scope);
                }
                TempStmt::MacroSelect { .. }
                | TempStmt::MacroContain { .. }
                | TempStmt::MacroPanic(_) => (),
                TempStmt::Precheck { check, .. } => self.contract(check, *span),
                TempStmt::Continue | TempStmt::Break | TempStmt::Return(None) => (),
                TempStmt::MacroAssert(value) => self.expr(value),
            }
        }
    }
}
