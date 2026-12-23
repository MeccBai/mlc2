//! Tail termination checks on checked ELIR, including aborting direct calls.
use super::*;

impl<M: Model> LinearBody<M> {
    pub fn tail_returns(&self, aborts: impl Fn(&Callee<M>) -> bool) -> bool {
        let exits = |statement: &Stmt<M>| match statement {
            Stmt::Return(_) => true,
            Stmt::Evaluate(value) => {
                // The root operation is the last instruction in the range.
                match self.instructions(*value) {
                    [
                        ..,
                        ExprInst::Intrinsic {
                            op: Intrinsic::Abort | Intrinsic::Panic,
                            ..
                        },
                    ]
                    | [.., ExprInst::Todo { .. }] => true,
                    [.., ExprInst::Call { callee, .. }] => aborts(callee),
                    _ => false,
                }
            }
            _ => false,
        };
        ends_scope(self.statements(), &exits)
    }
}
fn ends_scope<M: Model>(body: &[Stmt<M>], exits: &impl Fn(&Stmt<M>) -> bool) -> bool {
    let Some(tail) = body
        .iter()
        .rfind(|stmt| !matches!(stmt, Stmt::SourcePosition(_)))
    else {
        return false;
    };
    match tail {
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => {
            ends_scope(then_branch, exits)
                && else_branch
                    .as_ref()
                    .is_some_and(|body| ends_scope(body, exits))
        }
        Stmt::While { body, .. } | Stmt::For { body, .. } => contains_exit(body, exits),
        Stmt::Block(body) => ends_scope(body, exits),
        Stmt::VariantMatch {
            branches, default, ..
        } => {
            !branches.is_empty()
                && branches.iter().all(|(_, _, body)| ends_scope(body, exits))
                && default.as_ref().is_none_or(|body| ends_scope(body, exits))
        }
        Stmt::Match { branches, .. } => {
            !branches.is_empty() && branches.iter().all(|(_, body)| ends_scope(body, exits))
        }
        tail => exits(tail),
    }
}

fn contains_exit<M: Model>(body: &[Stmt<M>], exits: &impl Fn(&Stmt<M>) -> bool) -> bool {
    body.iter().any(|stmt| match stmt {
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => {
            contains_exit(then_branch, exits)
                || else_branch
                    .as_ref()
                    .is_some_and(|body| contains_exit(body, exits))
        }
        Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Block(body) => {
            contains_exit(body, exits)
        }
        Stmt::Match { branches, .. } => branches.iter().any(|(_, body)| contains_exit(body, exits)),
        Stmt::VariantMatch {
            branches, default, ..
        } => {
            branches
                .iter()
                .any(|(_, _, body)| contains_exit(body, exits))
                || default
                    .as_ref()
                    .is_some_and(|body| contains_exit(body, exits))
        }
        stmt => exits(stmt),
    })
}
