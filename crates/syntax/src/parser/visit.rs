//! Borrowed, exhaustive path traversal for Syntax IR. Generic scopes include
//! bounds, signatures and bodies. Identifiers in text and attributes are opaque.
use super::out::*;

pub trait Visitor {
    fn path(&mut self, path: &TempPath);
    fn enter_generics(&mut self, _params: &[TempGenericParam]) {}
    fn leave_generics(&mut self, _params: &[TempGenericParam]) {}
}

pub trait Visit {
    fn visit(&self, visitor: &mut impl Visitor);
}

impl<T: Visit> Visit for Option<T> {
    fn visit(&self, v: &mut impl Visitor) {
        if let Some(x) = self {
            x.visit(v);
        }
    }
}
impl<T: Visit> Visit for Box<T> {
    fn visit(&self, v: &mut impl Visitor) {
        (**self).visit(v);
    }
}
impl<T: Visit> Visit for Spanned<T> {
    fn visit(&self, v: &mut impl Visitor) {
        self.0.visit(v);
    }
}
impl<T: Visit> Visit for Vec<T> {
    fn visit(&self, v: &mut impl Visitor) {
        for x in self {
            x.visit(v);
        }
    }
}
impl Visit for TempPath {
    fn visit(&self, v: &mut impl Visitor) {
        v.path(self);
    }
}

// Keep generic scopes open across both halves of a declaration.
macro_rules! children {
    ($ty:ty, $($field:ident),+) => {
        impl Visit for $ty {
            fn visit(&self, v: &mut impl Visitor) { $(self.$field.visit(v);)+ }
        }
    };
}
children!(
    TempGenericParam,
    specialization,
    const_type,
    constraint,
    constraint_args
);
children!(TempUnitMember, ty);
children!(TempResource, release, arguments);
children!(TempParam, ty);
children!(TempEnum, underlying, values);
children!(TempVar, ty, initializer);
children!(TempMacroUnit, bindings);
children!(TempScope, statements);
children!(TempCheck, binding, value, handler);
children!(TempEnvBinding, value);
children!(TempUsing, target);

macro_rules! scoped {
    ($ty:ty, $($param:ident).+, $($($field:ident).+),+) => {
        impl Visit for $ty {
            fn visit(&self, v: &mut impl Visitor) {
                let params = &self.$($param).+;
                v.enter_generics(params);
                params.visit(v);
                $(self.$($field).+.visit(v);)+
                v.leave_generics(params);
            }
        }
    };
}
scoped!(TempUnit, generics, resource, macro_units, aliases, members);
scoped!(TempGeneric, parameters, requirements, expression);
impl Visit for CapabilityExpr {
    fn visit(&self, v: &mut impl Visitor) {
        match self {
            Self::And(left, right) | Self::Or(left, right) => {
                left.visit(v);
                right.visit(v);
            }
            Self::MacroUnit { target, unit } => {
                target.visit(v);
                unit.visit(v);
            }
            Self::Equal(left, right) => {
                left.visit(v);
                right.visit(v);
            }
            Self::Call(path, args) => {
                path.visit(v);
                args.visit(v);
            }
            Self::All {
                source, predicate, ..
            } => {
                source.visit(v);
                predicate.visit(v);
            }
            Self::Interface {
                target,
                parameters,
                requirements,
            } => {
                target.visit(v);
                v.enter_generics(parameters);
                parameters.visit(v);
                requirements.visit(v);
                v.leave_generics(parameters);
            }
        }
    }
}
scoped!(TempFuncSymbol, generics, params, return_type);
scoped!(
    TempInterfaceSymbol,
    generics,
    owner,
    owner_args,
    params,
    return_type
);
scoped!(
    TempFunc,
    symbol.generics,
    symbol.params,
    symbol.return_type,
    body
);
scoped!(
    TempInterface,
    symbol.generics,
    symbol.owner,
    symbol.owner_args,
    symbol.params,
    symbol.return_type,
    body
);
scoped!(
    TempMacroBinding,
    symbol.generics,
    symbol.owner,
    symbol.owner_args,
    symbol.params,
    symbol.return_type,
    macro_name,
    receiver_type
);
scoped!(TempMacroFunc, generics, params, return_type, pre, body);
impl Visit for (TempVar, Spanned<TempExpr>) {
    fn visit(&self, v: &mut impl Visitor) {
        self.0.visit(v);
        self.1.visit(v);
    }
}
impl Visit for TempConstraints {
    fn visit(&self, v: &mut impl Visitor) {
        match self {
            Self::Type { path, .. } => path.visit(v),
            Self::Assert(pair) => {
                pair.0.visit(v);
                pair.1.visit(v);
            }
            Self::Using(_) => {}
            Self::Alias(_, ty) => ty.visit(v),
            Self::Interface(i) => i.visit(v),
        }
    }
}
impl Visit for TempGlobalStmt {
    fn visit(&self, v: &mut impl Visitor) {
        use TempGlobalStmt::*;
        match self {
            Import(_) | DriverAttribute(_) => {}
            Driver(x) => x.visit(v),
            Inject(x) => {
                for (arg, _) in &x.args {
                    match arg {
                        TempInjectArg::Value(expr) => expr.visit(v),
                        TempInjectArg::CodeOf(path) => v.path(path),
                    }
                }
            }
            MacroFunc(x) => x.visit(v),
            MacroBinding(x) => x.visit(v),
            MacroUnit(x) => x.visit(v),
            Unit(x) => x.visit(v),
            Func(x) => x.visit(v),
            Interface(x) => x.visit(v),
            Using(x) => x.visit(v),
            Generic(x) => x.visit(v),
            Enum(x) => x.visit(v),
            Variable(x) => x.visit(v),
        }
    }
}
impl Visit for TempType {
    fn visit(&self, v: &mut impl Visitor) {
        use TempType::*;
        match self {
            ConstArgument(e) => e.visit(v),
            Function {
                params, returns, ..
            } => {
                params.visit(v);
                returns.visit(v);
            }
            InferredResource | MutableStr | ConstStr => {}
            Projection(inner, _)
            | Associated(_, inner)
            | Resource { inner }
            | Reference { inner, .. } => inner.visit(v),
            Array { element, .. } => element.visit(v),
            MetaArray { element, length } => {
                element.visit(v);
                match &length.0 {
                    TempArrayLength::Path(p) | TempArrayLength::Member(p, _) => p.visit(v),
                    TempArrayLength::Call(a, b) => {
                        a.visit(v);
                        b.visit(v);
                    }
                }
            }
            Path(p) => p.visit(v),
            Generic { base, args } => {
                base.visit(v);
                args.visit(v);
            }
        }
    }
}
impl Visit for TempExpr {
    fn visit(&self, v: &mut impl Visitor) {
        use TempExpr::*;
        match self {
            Control(stmt) => stmt.visit(v),
            MacroLiteral {
                target, literal, ..
            } => {
                target.visit(v);
                literal.visit(v);
            }
            MacroRequire {
                value, requirement, ..
            } => {
                value.visit(v);
                requirement.visit(v);
            }
            MacroAutoCall { value, .. } | Group(value) | Unary { value, .. } => value.visit(v),
            MacroContain { left, right } => {
                left.visit(v);
                right.visit(v);
            }
            MacroCall {
                generics,
                path,
                args,
            } => {
                path.visit(v);
                generics.visit(v);
                args.visit(v);
            }
            Literal { .. } => {}
            Path(p) => p.visit(v),
            Binary { operands, .. } | Array(operands) => operands.visit(v),
            Call { callee, args } => {
                match callee {
                    TempCallee::Expr(e) => e.visit(v),
                    TempCallee::Associated { owner, .. } => owner.visit(v),
                    TempCallee::PartialPath { path, args }
                    | TempCallee::GenericPath { path, args } => {
                        path.visit(v);
                        args.visit(v);
                    }
                }
                args.visit(v);
            }
            Member { generics, base, .. } => {
                base.visit(v);
                generics.visit(v);
            }
            Init { target, values } => {
                target.visit(v);
                values.visit(v);
            }
            MacroMember { base, binding, .. } => {
                base.visit(v);
                binding.visit(v);
            }
        }
    }
}
impl Visit for TempStmt {
    fn visit(&self, v: &mut impl Visitor) {
        use TempStmt::*;
        match self {
            StaticIf {
                condition,
                then_scope,
                else_scope,
            }
            | If {
                condition,
                then_scope,
                else_scope,
            } => {
                condition.visit(v);
                then_scope.visit(v);
                else_scope.visit(v);
            }
            StaticMatch { value, branches } | Match { value, branches } => {
                value.visit(v);
                for (pat, body) in branches {
                    if let TempMatchPattern::Expression(e) = pat {
                        e.visit(v);
                    }
                    body.visit(v);
                }
            }
            MacroSelect {
                value,
                cases,
                fallback,
                ..
            } => {
                value.visit(v);
                for (p, body) in cases {
                    p.visit(v);
                    body.visit(v);
                }
                fallback.visit(v);
            }
            MacroContain {
                left,
                right,
                then_scope,
                else_scope,
            } => {
                left.visit(v);
                right.visit(v);
                then_scope.visit(v);
                else_scope.visit(v);
            }
            MacroPanic(_) | Continue | Break => {}
            Precheck {
                check, diagnostic, ..
            } => {
                check.visit(v);
                diagnostic.visit(v);
            }
            Yield(e) | Tail(e) | MacroAssert(e) | Expression(e) => e.visit(v),
            MacroFor {
                sequence, scope, ..
            }
            | While {
                condition: sequence,
                scope,
            }
            | For {
                iterator: sequence,
                scope,
                ..
            } => {
                sequence.visit(v);
                scope.visit(v);
            }
            VariantMatch {
                value, branches, ..
            } => {
                value.visit(v);
                for (ty, body) in branches {
                    ty.visit(v);
                    body.visit(v);
                }
            }
            Variable(x) => x.visit(v),
            CompoundAssignment { target, value, .. } | Assignment { target, value } => {
                target.visit(v);
                value.visit(v);
            }
            Return(e) => e.visit(v),
            Anonymous(body) => body.visit(v),
            Environment { bindings, scope } => {
                bindings.visit(v);
                scope.visit(v);
            }
        }
    }
}
