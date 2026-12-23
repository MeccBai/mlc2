use super::*;
impl Verifier<'_> {
    pub(super) fn field(&mut self, owner: TypeIndex, name: &str, span: Span) -> Ty {
        if owner.is_empty() {
            return None;
        }
        match self.s.get_type(owner).unqualified(self.s) {
            CompileType::Generic(id) => {
                if self.s.get_generic(*id).projection.is_none() {
                    self.error(
                        span,
                        format!("Cannot access field `{name}` on an opaque type parameter"),
                    );
                }
                None
            }
            CompileType::Unit(u) => {
                if let Some(m) = u.members.iter().find(|m| m.name == name) {
                    return Some(m.member_type);
                }
                if let Some(app) = &u.application {
                    let def = self.s.get_generic_unit(app.template);
                    if let Some(m) = def.members.iter().find(|m| m.name == name) {
                        if let Some(id) = self.generic(m.member_type) {
                            let pos = def
                                .generics
                                .iter()
                                .position(|n| def.generic_map.get(n) == Some(&id))?;
                            return app.arguments.get(pos).copied();
                        }
                        let ty = m.member_type;
                        if !ty.is_generic(self.s) {
                            return Some(ty);
                        }
                        let bindings = def
                            .generics
                            .iter()
                            .zip(&app.arguments)
                            .map(|(name, &t)| (def.generic_map[name], t))
                            .collect();
                        return super::substitute(
                            self.c,
                            ty,
                            &bindings,
                            self.s,
                            &Default::default(),
                            span,
                        );
                    }
                    if app.arguments.iter().any(|t| {
                        self.generic(*t)
                            .is_some_and(|id| self.s.get_generic(id).type_pack)
                    }) && name.starts_with('_')
                    {
                        self.error(span, "A tuple of unknown length requires static for");
                    }
                }
                None
            }
            _ => None,
        }
    }
    fn base(&mut self, base: &Spanned<TempExpr>, indirect: bool) -> Ty {
        let t = self.expr(base, false)?;
        if t.is_empty() {
            return None;
        }
        if !indirect {
            Some(t)
        } else if t.is_ref(self.s) {
            t.deref(self.s)
        } else {
            self.operator(t, &Operator::Dereference, &[], base.1)
        }
    }
    pub(super) fn args(&mut self, args: &[Spanned<TempExpr>]) -> Vec<Ty> {
        args.iter().map(|a| self.expr(a, true)).collect()
    }
    fn invocation(&mut self, callee: &TempCallee, args: &[Spanned<TempExpr>], span: Span) -> Ty {
        if let TempCallee::Expr(e) = callee {
            match &e.0 {
                TempExpr::Member {
                    base,
                    name,
                    indirect,
                    name_span,
                    ..
                } => {
                    let owner = self.base(base, *indirect);
                    if let Some(t) = owner
                        && self.consuming(t, name)
                        && !indirect
                    {
                        self.consume_place(base, t);
                    }
                    let inputs = self.args(args);
                    return self.method(owner?, name, &inputs, *name_span);
                }
                TempExpr::Path(p)
                    if p.segments.len() == 1 && self.state.locals.contains_key(&p.segments[0]) =>
                {
                    let owner = self.expr(e, false);
                    if let Some(t) = owner
                        && self.consuming(t, "")
                    {
                        self.consume_place(e, t);
                    }
                    let inputs = self.args(args);
                    return self.operator(owner?, &Operator::Call, &inputs, span);
                }
                _ => {}
            }
        }
        self.call(callee, args, span)
    }
    fn consume_place(&mut self, e: &Spanned<TempExpr>, t: TypeIndex) {
        match &e.0 {
            TempExpr::Path(p)
                if p.segments.len() == 1 && self.state.locals.contains_key(&p.segments[0]) =>
            {
                self.access(&p.segments[0], true, e.1);
            }
            TempExpr::Member { .. } => self.field_access(e, Some(t), true),
            TempExpr::Group(v) => self.consume_place(v, t),
            _ => {}
        }
    }
    pub(super) fn expr(&mut self, e: &Spanned<TempExpr>, consume: bool) -> Ty {
        let span = e.1;
        match &e.0 {
            TempExpr::Path(p)
                if p.segments.len() == 1 && self.state.locals.contains_key(&p.segments[0]) =>
            {
                self.access(&p.segments[0], consume, span)
            }
            TempExpr::Path(p) => self.path(p, span),
            TempExpr::Literal { kind, .. } => match kind {
                TempLiteralKind::Integer => Some(self.s.get_base(DataType::Integer, 32, true)),
                TempLiteralKind::Float => Some(self.s.get_base(DataType::Float, 64, true)),
                TempLiteralKind::Boolean => Some(self.s.get_base(DataType::Boolean, 8, false)),
                TempLiteralKind::String => self.s.named_type(self.c, "str"),
                TempLiteralKind::Null => None,
            },
            TempExpr::Group(v) => self.expr(v, consume),
            TempExpr::Control(stmt) => self.lower(stmt, span),
            TempExpr::Call { callee, args } => self.invocation(callee, args, span),
            TempExpr::Member {
                base,
                name,
                name_span,
                indirect,
                ..
            } => {
                let owner = self.base(base, *indirect)?;
                let t = self.field(owner, name, *name_span);
                if !indirect {
                    self.field_access(e, t, consume);
                }
                t
            }
            TempExpr::Unary { op, value } => {
                let t = self.expr(value, matches!(op, Operator::ConditionalReturn))?;
                if t.is_empty() {
                    return None;
                }
                match op {
                    Operator::AddressOf | Operator::MutOf => {
                        Some(t.make_ref(self.s, *op == Operator::MutOf))
                    }
                    Operator::Dereference if t.is_ref(self.s) => t.deref(self.s),
                    Operator::ConditionalReturn => None,
                    _ => self.operator(t, op, &[], span),
                }
            }
            TempExpr::Binary {
                operands,
                operators,
            } => {
                let mut lhs = self.expr(operands.first()?, false);
                for (op, rhs) in operators.iter().zip(&operands[1..]) {
                    let right = self.expr(rhs, false);
                    lhs = lhs.and_then(|left| self.operator(left, op, &[right], span));
                }
                lhs
            }
            TempExpr::Init { target, values } => {
                self.args(values);
                target.as_ref().and_then(|(t, _)| self.resolve(t))
            }
            TempExpr::Array(values) => {
                self.args(values);
                None
            }
            // Macro inputs are syntax. Expansion determines their evaluation order and multiplicity.
            TempExpr::MacroCall { .. }
            | TempExpr::MacroAutoCall { .. }
            | TempExpr::MacroLiteral { .. }
            | TempExpr::MacroRequire { .. }
            | TempExpr::MacroContain { .. }
            | TempExpr::MacroMember { .. } => None,
        }
    }
}
