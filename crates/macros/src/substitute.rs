use super::*;

pub(super) fn substitute_expr(node: &mut Spanned<TempExpr>, names: &HashMap<String, String>) {
    match &mut node.0 {
        TempExpr::Path(p) if p.segments.len() == 1 => {
            if let Some(name) = names.get(&p.segments[0]) {
                p.segments[0] = name.clone();
            }
        }
        TempExpr::Control(stmt) => {
            let mut block = TempScope {
                statements: vec![((**stmt).clone(), node.1)],
            };
            substitute_scope(&mut block, names);
            **stmt = block.statements.remove(0).0;
        }
        TempExpr::Group(v)
        | TempExpr::Unary { value: v, .. }
        | TempExpr::Member { base: v, .. } => substitute_expr(v, names),
        TempExpr::MacroMember { base, binding, .. } => {
            substitute_expr(base, names);
            substitute_expr(binding, names);
        }
        TempExpr::Binary { operands, .. }
        | TempExpr::Array(operands)
        | TempExpr::Init {
            values: operands, ..
        } => {
            for v in operands {
                substitute_expr(v, names)
            }
        }
        TempExpr::Call { callee, args } => {
            if let TempCallee::Expr(v) = callee {
                substitute_expr(v, names)
            }
            for v in args {
                substitute_expr(v, names)
            }
        }
        TempExpr::MacroCall { args, .. } => {
            for v in args {
                substitute_expr(v, names)
            }
        }
        _ => {}
    }
}
pub(super) fn substitute_scope(scope: &mut TempScope, names: &HashMap<String, String>) {
    for (statement, _) in &mut scope.statements {
        match statement {
            TempStmt::Variable(v) => substitute_expr(&mut v.initializer, names),
            TempStmt::Tail(v) | TempStmt::Expression(v) | TempStmt::Return(Some(v)) => {
                substitute_expr(v, names)
            }
            TempStmt::Precheck { check, .. } => {
                if let Some(binding) = &mut check.binding {
                    substitute_expr(&mut binding.initializer, names);
                }
                substitute_expr(&mut check.value, names);
                if let Some(block) = &mut check.handler {
                    substitute_scope(block, names);
                }
            }
            TempStmt::Assignment { target, value }
            | TempStmt::CompoundAssignment { target, value, .. } => {
                substitute_expr(target, names);
                substitute_expr(value, names)
            }
            TempStmt::Environment { bindings, scope } => {
                for binding in bindings {
                    substitute_expr(&mut binding.value, names);
                }
                substitute_scope(scope, names);
            }
            TempStmt::MacroFor { scope, .. } | TempStmt::Anonymous(scope) => {
                substitute_scope(scope, names)
            }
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
                substitute_expr(condition, names);
                substitute_scope(then_scope, names);
                if let Some(scope) = else_scope {
                    substitute_scope(scope, names)
                }
            }
            TempStmt::While { condition, scope } => {
                substitute_expr(condition, names);
                substitute_scope(scope, names)
            }
            TempStmt::For {
                iterator, scope, ..
            } => {
                substitute_expr(iterator, names);
                substitute_scope(scope, names)
            }
            TempStmt::Match { value, branches } => {
                substitute_expr(value, names);
                for (_, scope) in branches {
                    substitute_scope(scope, names)
                }
            }
            TempStmt::VariantMatch {
                value, branches, ..
            } => {
                substitute_expr(value, names);
                for (_, scope) in branches {
                    substitute_scope(scope, names)
                }
            }
            _ => {}
        }
    }
}
