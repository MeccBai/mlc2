use super::*;
use crate::ast::{
    attribute::FuncAttribute,
    builtins::Builtin,
    symbols::{EnumBool, Resolution},
};

pub(super) fn check(body: &[Statement], symbols: &dyn Resolution) -> bool {
    let Some(tail) = body.iter().rfind(|stmt| !matches!(stmt, Statement::SourcePosition(_))) else {
        return false;
    };
    match tail {
        Statement::IfBlock(branch) => {
            check(&branch.then_branch, symbols)
                && branch.else_branch.as_ref().is_some_and(|body| check(body, symbols))
        }
        Statement::WhileBlock(loop_) => contains_exit(&loop_.stmts, symbols),
        Statement::ForBlock(loop_) => contains_exit(&loop_.stmts, symbols),
        Statement::AnonymousBlock(block) => check(&block.statements, symbols),
        Statement::VariantMatch(branch) => {
            !branch.branches.is_empty()
                && branch.branches.iter().all(|(_, _, body)| check(body, symbols))
                && branch.default.as_ref().is_none_or(|body| check(body, symbols))
        }
        Statement::MatchBlock(branch) => {
            !branch.branches.is_empty() && branch.branches.iter().all(|(_, body)| check(body, symbols))
        }
        _ => exits(tail, symbols),
    }
}

fn exits(statement: &Statement, symbols: &dyn Resolution) -> bool {
    let call = match statement {
        Statement::ReturnBlock(_) => return true,
        Statement::FuncCall(call) | Statement::Expression(Expression::FuncCallE(call, ..)) => call,
        _ => return false,
    };
    if call.callee.is_some() {
        return false;
    }
    let attributes = match call.func {
        EnumBool::False(index) => &symbols.get_function_regular(index).attributes,
        EnumBool::True(index) => &symbols.get_interface_regular(index).attributes,
    };
    attributes.iter().any(|attribute| matches!(attribute,
        FuncAttribute::Abort | FuncAttribute::Builtin(Builtin::Abort | Builtin::Panic | Builtin::Todo)
    ))
}

fn contains_exit(body: &[Statement], symbols: &dyn Resolution) -> bool {
    body.iter().any(|stmt| match stmt {
        Statement::IfBlock(branch) => {
            contains_exit(&branch.then_branch, symbols)
                || branch
                    .else_branch
                    .as_ref()
                    .is_some_and(|body| contains_exit(body, symbols))
        }
        Statement::WhileBlock(loop_) => contains_exit(&loop_.stmts, symbols),
        Statement::ForBlock(loop_) => contains_exit(&loop_.stmts, symbols),
        Statement::AnonymousBlock(block) => contains_exit(&block.statements, symbols),
        Statement::MatchBlock(branch) => branch
            .branches
            .iter()
            .any(|(_, body)| contains_exit(body, symbols)),
        Statement::VariantMatch(branch) => {
            branch
                .branches
                .iter()
                .any(|(_, _, body)| contains_exit(body, symbols))
                || branch
                    .default
                    .as_ref()
                    .is_some_and(|body| contains_exit(body, symbols))
        }
        _ => exits(stmt, symbols),
    })
}
