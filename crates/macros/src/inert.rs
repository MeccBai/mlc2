use mlc_syntax::parser::out::*;

/// True only if expansion cannot affect this module given no macros elsewhere.
pub fn inert(module: &TempModule) -> bool {
    module.iter().all(|(item, _)| match item {
        TempGlobalStmt::Import(_) => true,
        TempGlobalStmt::Func(f) => f.body.as_ref().is_none_or(plain_scope),
        _ => false,
    })
}

fn plain_scope(scope: &TempScope) -> bool {
    scope.statements.iter().all(|(stmt, _)| match stmt {
        TempStmt::Variable(v) => {
            v.value_type != mlc_syntax::ValueType::Constant
                && v.ty
                    .as_ref()
                    .is_none_or(|t| matches!(t.0, TempType::Path(_)))
                && plain(&v.initializer)
        }
        TempStmt::Assignment { target, value }
        | TempStmt::CompoundAssignment { target, value, .. } => plain(target) && plain(value),
        TempStmt::Expression(v) | TempStmt::Tail(v) | TempStmt::Return(Some(v)) => plain(v),
        TempStmt::If {
            condition,
            then_scope,
            else_scope,
        } => {
            plain(condition)
                && plain_scope(then_scope)
                && else_scope.as_ref().is_none_or(plain_scope)
        }
        TempStmt::While { condition, scope } => plain(condition) && plain_scope(scope),
        TempStmt::Anonymous(scope) => plain_scope(scope),
        TempStmt::Break | TempStmt::Continue | TempStmt::Return(None) => true,
        _ => false,
    })
}

fn plain(e: &Spanned<TempExpr>) -> bool {
    match &e.0 {
        TempExpr::Path(_) => true,
        TempExpr::Literal { kind, .. } => *kind != TempLiteralKind::String,
        TempExpr::Binary { operands, .. } | TempExpr::Array(operands) => operands.iter().all(plain),
        TempExpr::Group(e) | TempExpr::Unary { value: e, .. } => plain(e),
        TempExpr::Call { callee, args } => {
            let path = match callee {
                TempCallee::Expr(c) => match &c.0 {
                    TempExpr::Path(path) => path,
                    _ => return false,
                },
                TempCallee::GenericPath { path, args }
                    if args.iter().all(|t| matches!(t.0, TempType::Path(_))) =>
                {
                    path
                }
                _ => return false,
            };
            !matches!(path.segments.as_slice(), [std, meta, ..] if std == "std" && meta == "meta")
                && path.segments != ["str", "len"]
                && args.iter().all(plain)
        }
        _ => false,
    }
}
