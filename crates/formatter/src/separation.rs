//! Blank lines between top-level declarations, never inside a statement block.
use mlc_syntax::{
    lexer::Lexed,
    parser::out::{TempGlobalStmt, TempModule},
};

pub(super) fn gaps(lexed: &Lexed, module: &TempModule) -> Vec<usize> {
    let mut gaps = vec![0; lexed.tokens.len() + 1];
    let mut group_count = 0;
    let mut previous_category = None;
    let declarations = module.iter().filter(|(item, _)| !crate::lifted(item));
    for ((previous, previous_span), (next, span)) in declarations.clone().zip(declarations.skip(1))
    {
        // A grouped using produces several aliases at one source location.
        if previous_span == span {
            continue;
        }
        let from = owner_start(previous);
        let to = owner_start(next);
        let category = directive(previous);
        if category.is_some() {
            group_count = if previous_category == category {
                group_count + 1
            } else {
                1
            };
        } else {
            group_count = 0;
        }
        previous_category = category;
        let mut blank_lines = match previous {
            TempGlobalStmt::Func(_)
            | TempGlobalStmt::Interface(_)
            | TempGlobalStmt::MacroFunc(_) => 2,
            TempGlobalStmt::Unit(_) | TempGlobalStmt::Generic(_) | TempGlobalStmt::MacroUnit(_) => {
                1
            }
            _ if category.is_some() && category != directive(next) => group_count.min(2),
            _ => 0,
        };
        if from != to && from.is_some() {
            blank_lines = 2;
            previous_category = None;
        }
        let mut index = lexed
            .tokens
            .partition_point(|(_, token_span)| token_span.start < span.start);
        if let Some(start) = to.filter(|_| from != to) {
            index = lexed.tokens.partition_point(|(_, sp)| sp.start < start) - 1;
        }
        gaps[index] = blank_lines;
    }
    gaps
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Directive {
    Import,
    Using,
    Global,
    MacroBinding,
}

fn directive(item: &TempGlobalStmt) -> Option<Directive> {
    match item {
        TempGlobalStmt::Import(_) => Some(Directive::Import),
        TempGlobalStmt::Using(_) => Some(Directive::Using),
        TempGlobalStmt::Variable(_) => Some(Directive::Global),
        TempGlobalStmt::MacroBinding(_) => Some(Directive::MacroBinding),
        _ => None,
    }
}

fn owner_start(item: &TempGlobalStmt) -> Option<usize> {
    let symbol = match item {
        TempGlobalStmt::Interface(f) => &f.symbol,
        TempGlobalStmt::MacroBinding(b) => &b.symbol,
        _ => return None,
    };
    symbol.owner.as_ref().map(|(_, span)| span.start)
}
