use super::*;
// Read-only ELIR traversal shared by analyses and optimizations.

pub fn visit_expressions<M: Model>(scope: &[Stmt<M>], visit: &mut impl FnMut(Expr)) {
    walk(scope, &mut |_| {}, visit)
}

pub fn visit_statements<M: Model>(scope: &[Stmt<M>], visit: &mut impl FnMut(&Stmt<M>)) {
    walk(scope, visit, &mut |_| {})
}

// Structural order only. Branch-sensitive passes decide their own control flow.
fn walk<M: Model>(
    scope: &[Stmt<M>],
    statement_hook: &mut impl FnMut(&Stmt<M>),
    visit: &mut impl FnMut(Expr),
) {
    for statement in scope {
        statement_hook(statement);
        match statement {
            Stmt::Initialize { initializer, .. } | Stmt::Declare { initializer, .. } => {
                visit(*initializer)
            }
            Stmt::Assign { left, right, .. } => {
                visit(*left);
                visit(*right);
            }
            Stmt::Evaluate(expr) | Stmt::Return(Some(expr)) => visit(*expr),
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                visit(*condition);
                walk(then_branch, statement_hook, visit);
                if let Some(branch) = else_branch {
                    walk(branch, statement_hook, visit);
                }
            }
            Stmt::While { condition, body } => {
                visit(*condition);
                walk(body, statement_hook, visit);
            }
            Stmt::For {
                init,
                condition,
                execution,
                body,
            } => {
                for part in [init, execution].into_iter().flatten() {
                    walk(std::slice::from_ref(part.as_ref()), statement_hook, visit);
                }
                visit(*condition);
                walk(body, statement_hook, visit);
            }
            Stmt::Match { value, branches } => {
                visit(*value);
                for (pattern, body) in branches {
                    if let Some(pattern) = pattern {
                        visit(*pattern);
                    }
                    walk(body, statement_hook, visit);
                }
            }
            Stmt::VariantMatch {
                value,
                branches,
                default,
                ..
            } => {
                visit(*value);
                for (_, _, body) in branches {
                    walk(body, statement_hook, visit);
                }
                if let Some(body) = default {
                    walk(body, statement_hook, visit);
                }
            }
            Stmt::ValueBlock { body, .. } | Stmt::Block(body) => walk(body, statement_hook, visit),
            Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::SourcePosition(_) => {}
        }
    }
}
