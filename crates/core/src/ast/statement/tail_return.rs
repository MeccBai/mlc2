use super::*;

pub(super) fn check(body: &[Statement]) -> bool {
    match body
        .iter()
        .rfind(|stmt| !matches!(stmt, Statement::SourcePosition(_)))
    {
        Some(Statement::ReturnBlock(_)) => true,
        Some(Statement::IfBlock(branch)) => {
            check(&branch.then_branch)
                && branch.else_branch.as_ref().is_some_and(|body| check(body))
        }
        Some(Statement::WhileBlock(loop_)) => contains_return(&loop_.stmts),
        Some(Statement::ForBlock(loop_)) => contains_return(&loop_.stmts),
        Some(Statement::AnonymousBlock(block)) => check(&block.statements),
        Some(Statement::VariantMatch(branch)) => {
            !branch.branches.is_empty()
                && branch.branches.iter().all(|(_, _, body)| check(body))
                && branch.default.as_ref().is_none_or(|body| check(body))
        }
        Some(Statement::MatchBlock(branch)) => {
            !branch.branches.is_empty() && branch.branches.iter().all(|(_, body)| check(body))
        }
        _ => false,
    }
}

fn contains_return(body: &[Statement]) -> bool {
    body.iter().any(|stmt| match stmt {
        Statement::ReturnBlock(_) => true,
        Statement::IfBlock(branch) => {
            contains_return(&branch.then_branch)
                || branch
                    .else_branch
                    .as_ref()
                    .is_some_and(|body| contains_return(body))
        }
        Statement::WhileBlock(loop_) => contains_return(&loop_.stmts),
        Statement::ForBlock(loop_) => contains_return(&loop_.stmts),
        Statement::AnonymousBlock(block) => contains_return(&block.statements),
        Statement::MatchBlock(branch) => branch
            .branches
            .iter()
            .any(|(_, body)| contains_return(body)),
        Statement::VariantMatch(branch) => {
            branch
                .branches
                .iter()
                .any(|(_, _, body)| contains_return(body))
                || branch
                    .default
                    .as_ref()
                    .is_some_and(|body| contains_return(body))
        }
        _ => false,
    })
}
