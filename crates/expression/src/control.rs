use mlc_syntax::parser::out::{TempScope, TempStmt};
// Only the final statement of a value-producing scope contributes a result.
fn mark_tail(scope: &mut TempScope) {
    if let Some((last, _)) = scope.statements.last_mut() {
        if let TempStmt::Tail(e) = last {
            *last = TempStmt::Yield(e.clone());
        } else {
            mark_branches(last);
        }
    }
}
pub fn mark_branches(stmt: &mut TempStmt) {
    match stmt {
        TempStmt::Anonymous(s) => mark_tail(s),
        TempStmt::If {
            then_scope,
            else_scope,
            ..
        } => {
            mark_tail(then_scope);
            if let Some(s) = else_scope {
                mark_tail(s)
            }
        }
        TempStmt::Match { branches, .. } => {
            for (_, s) in branches {
                mark_tail(s)
            }
        }
        TempStmt::VariantMatch { branches, .. } => {
            for (_, s) in branches {
                mark_tail(s)
            }
        }
        _ => {}
    }
}

/// Propagation forwards the failure payload without any conversion.
pub fn same_failure(
    a: crate::ast::TypeIndex,
    b: crate::ast::TypeIndex,
    symbols: &dyn crate::ast::symbols::SymbolLookup,
) -> bool {
    use crate::ast::ops::*;
    a.is_immutable(symbols) == b.is_immutable(symbols)
        && a.type_check(false, &b, symbols)
        && b.type_check(false, &a, symbols)
}
