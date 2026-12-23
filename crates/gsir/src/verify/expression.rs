use super::*;
impl<H: Host> Verifier<'_, H> {
    pub(super) fn call(
        &mut self,
        callee: &TempCallee,
        args: &[Spanned<TempExpr>],
        span: Span,
    ) -> Ty<H> {
        let (path, explicit) = match callee {
            TempCallee::Expr(expr) => match &expr.0 {
                TempExpr::Path(path) => (path, None),
                _ => {
                    let ty = self.expr(expr, false);
                    let actual = self.args(args);
                    return self.host.indirect_call(ty, &actual, span);
                }
            },
            TempCallee::GenericPath { path, args } | TempCallee::PartialPath { path, args } => {
                (path, Some(args.as_slice()))
            }
            TempCallee::Associated { owner, name } => {
                let actual = self.args(args);
                return self.host.associated_call(&owner.0, name, &actual, span);
            }
        };
        if path.segments == ["function_get"] {
            if let [(TempExpr::Path(target), at)] = args {
                self.host.function_address(target, *at);
            }
            return None;
        }
        let actual = self.args(args);

        self.host.named_call(
            path,
            explicit,
            matches!(callee, TempCallee::PartialPath { .. }),
            &actual,
            span,
        )
    }
    fn base(&mut self, base: &Spanned<TempExpr>, indirect: bool) -> Ty<H> {
        let t = self.expr(base, false)?;
        if self.host.empty(t) {
            return None;
        }
        if !indirect {
            Some(t)
        } else if self.host.is_ref(t) {
            self.host.deref(t)
        } else {
            self.host.operator(t, &Operator::Dereference, &[], base.1)
        }
    }
    pub(super) fn args(&mut self, args: &[Spanned<TempExpr>]) -> Vec<Ty<H>> {
        args.iter().map(|a| self.expr(a, true)).collect()
    }
    fn invocation(&mut self, callee: &TempCallee, args: &[Spanned<TempExpr>], span: Span) -> Ty<H> {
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
                        && self.host.consuming(t, name)
                        && !indirect
                    {
                        self.consume_place(base, t);
                    }
                    let inputs = self.args(args);
                    return self.host.method(owner?, name, &inputs, *name_span);
                }
                TempExpr::Path(p)
                    if p.segments.len() == 1 && self.flow.local(&p.segments[0]).is_some() =>
                {
                    let owner = self.expr(e, false);
                    if let Some(t) = owner
                        && self.host.consuming(t, "")
                    {
                        self.consume_place(e, t);
                    }
                    let inputs = self.args(args);
                    return self.host.operator(owner?, &Operator::Call, &inputs, span);
                }
                _ => {}
            }
        }
        self.call(callee, args, span)
    }
    fn consume_place(&mut self, e: &Spanned<TempExpr>, t: H::Type) {
        match &e.0 {
            TempExpr::Path(p)
                if p.segments.len() == 1 && self.flow.local(&p.segments[0]).is_some() =>
            {
                self.access(&p.segments[0], true, e.1);
            }
            TempExpr::Member { .. } => self.field_access(e, Some(t), true),
            TempExpr::Group(v) => self.consume_place(v, t),
            _ => {}
        }
    }
    pub(super) fn expr(&mut self, e: &Spanned<TempExpr>, consume: bool) -> Ty<H> {
        let span = e.1;
        match &e.0 {
            TempExpr::Path(p)
                if p.segments.len() == 1 && self.flow.local(&p.segments[0]).is_some() =>
            {
                self.access(&p.segments[0], consume, span)
            }
            TempExpr::Path(p) => self.host.path(p, span),
            TempExpr::Literal { kind, .. } => self.host.literal(kind),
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
                let t = self.host.field(owner, name, *name_span);
                if !indirect {
                    self.field_access(e, t, consume);
                }
                t
            }
            TempExpr::Unary { op, value } => {
                let t = self.expr(value, matches!(op, Operator::ConditionalReturn))?;
                if self.host.empty(t) {
                    return None;
                }
                match op {
                    Operator::AddressOf | Operator::MutOf => {
                        Some(self.host.make_ref(t, *op == Operator::MutOf))
                    }
                    Operator::Dereference if self.host.is_ref(t) => self.host.deref(t),
                    Operator::ConditionalReturn => self.host.propagation_success(t, span),
                    _ => self.host.operator(t, op, &[], span),
                }
            }
            TempExpr::Binary {
                operands,
                operators,
            } => {
                let mut lhs = self.expr(operands.first()?, false);
                for (op, rhs) in operators.iter().zip(&operands[1..]) {
                    let right = self.expr(rhs, false);
                    lhs = lhs.and_then(|left| self.host.operator(left, op, &[right], span));
                }
                lhs
            }
            TempExpr::Init { target, values } => {
                self.args(values);
                target.as_ref().and_then(|(t, _)| self.host.resolve(t))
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
