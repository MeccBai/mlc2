use super::{Callee, ExprInst, Intrinsic, LinearBody, Stmt};
use crate::ast::{attribute::FuncAttribute, symbols::Resolution};

pub(in crate::ast) fn check(body: &LinearBody, symbols: &dyn Resolution) -> bool {
    let exits = |statement: &Stmt| match statement {
        Stmt::Return(_) => true,
        Stmt::Evaluate(value) => {
            // The root operation immediately precedes the range's result marker.
            match body.instructions(*value) {
                [
                    ..,
                    ExprInst::Intrinsic {
                        op: Intrinsic::Abort | Intrinsic::Panic,
                        ..
                    },
                    ExprInst::Result { .. },
                ]
                | [.., ExprInst::Todo { .. }, ExprInst::Result { .. }] => true,
                [.., ExprInst::Call { callee, .. }, ExprInst::Result { .. }] => match callee {
                    Callee::Function(index) => symbols
                        .get_function_regular(*index)
                        .attributes
                        .contains(&FuncAttribute::Abort),
                    Callee::Interface(index) => symbols
                        .get_interface_regular(*index)
                        .attributes
                        .contains(&FuncAttribute::Abort),
                    _ => false,
                },
                _ => false,
            }
        }
        _ => false,
    };
    ends_scope(body.statements(), &exits)
}

fn ends_scope(body: &[Stmt], exits: &impl Fn(&Stmt) -> bool) -> bool {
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

fn contains_exit(body: &[Stmt], exits: &impl Fn(&Stmt) -> bool) -> bool {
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
