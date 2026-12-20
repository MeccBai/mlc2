use super::*;

fn rename(expr: &mut TempExpr, names: &HashMap<String, String>) {
    match expr {
        TempExpr::Path(p) if p.segments.len() == 1 => {
            if let Some(name) = names.get(&p.segments[0]) {
                p.segments[0] = name.clone();
            }
        }
        _ => {}
    }
}

pub(super) fn rewrite_expr(node: &mut Spanned<TempExpr>, rewrite: &impl Fn(&mut TempExpr)) {
    rewrite(&mut node.0);
    match &mut node.0 {
        TempExpr::Control(stmt) => {
            let mut block = TempScope {
                origin: None,
                statements: vec![((**stmt).clone(), node.1)],
            };
            rewrite_scope(&mut block, rewrite);
            **stmt = block.statements.remove(0).0;
        }
        TempExpr::Group(v)
        | TempExpr::Unary { value: v, .. }
        | TempExpr::Member { base: v, .. } => rewrite_expr(v, rewrite),
        TempExpr::MacroMember { base, binding, .. } => {
            rewrite_expr(base, rewrite);
            rewrite_expr(binding, rewrite);
        }
        TempExpr::Binary { operands, .. }
        | TempExpr::Array(operands)
        | TempExpr::Init {
            values: operands, ..
        } => {
            for v in operands {
                rewrite_expr(v, rewrite)
            }
        }
        TempExpr::Call { callee, args } => {
            if let TempCallee::Expr(v) = callee {
                rewrite_expr(v, rewrite)
            }
            for v in args {
                rewrite_expr(v, rewrite)
            }
        }
        TempExpr::MacroCall { args, .. } => {
            for v in args {
                rewrite_expr(v, rewrite)
            }
        }
        _ => {}
    }
}
pub(super) fn substitute_scope(scope: &mut TempScope, names: &HashMap<String, String>) {
    rewrite_scope(scope, &|expr| rename(expr, names));
}

pub(super) fn rewrite_scope(scope: &mut TempScope, rewrite: &impl Fn(&mut TempExpr)) {
    for (statement, _) in &mut scope.statements {
        match statement {
            TempStmt::Variable(v) => rewrite_expr(&mut v.initializer, rewrite),
            TempStmt::Yield(v)
            | TempStmt::MacroAssert(v)
            | TempStmt::Tail(v)
            | TempStmt::Expression(v)
            | TempStmt::Return(Some(v)) => rewrite_expr(v, rewrite),
            TempStmt::Precheck { check, .. } => {
                if let Some(binding) = &mut check.binding {
                    rewrite_expr(&mut binding.initializer, rewrite);
                }
                rewrite_expr(&mut check.value, rewrite);
                if let Some(block) = &mut check.handler {
                    rewrite_scope(block, rewrite);
                }
            }
            TempStmt::Assignment { target, value }
            | TempStmt::CompoundAssignment { target, value, .. } => {
                rewrite_expr(target, rewrite);
                rewrite_expr(value, rewrite)
            }
            TempStmt::Environment { bindings, scope } => {
                for binding in bindings {
                    rewrite_expr(&mut binding.value, rewrite);
                }
                rewrite_scope(scope, rewrite);
            }
            TempStmt::MacroFor {
                sequence, scope, ..
            } => {
                rewrite_expr(sequence, rewrite);
                rewrite_scope(scope, rewrite)
            }
            TempStmt::Anonymous(scope) => rewrite_scope(scope, rewrite),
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
                rewrite_expr(condition, rewrite);
                rewrite_scope(then_scope, rewrite);
                if let Some(scope) = else_scope {
                    rewrite_scope(scope, rewrite)
                }
            }
            TempStmt::While { condition, scope } => {
                rewrite_expr(condition, rewrite);
                rewrite_scope(scope, rewrite)
            }
            TempStmt::For {
                iterator, scope, ..
            } => {
                rewrite_expr(iterator, rewrite);
                rewrite_scope(scope, rewrite)
            }
            TempStmt::StaticMatch { value, branches } | TempStmt::Match { value, branches } => {
                rewrite_expr(value, rewrite);
                for (_, scope) in branches {
                    rewrite_scope(scope, rewrite)
                }
            }
            TempStmt::VariantMatch {
                value, branches, ..
            } => {
                rewrite_expr(value, rewrite);
                for (_, scope) in branches {
                    rewrite_scope(scope, rewrite)
                }
            }
            _ => {}
        }
    }
}
