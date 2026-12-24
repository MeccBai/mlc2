pub mod diagnostic;
pub mod documentation;
mod expr;
mod func;
mod generic;
mod glob;
mod macros;
pub mod out;
mod split;
mod stmt;
pub mod visit;

use chumsky::{input::Input, prelude::*};

use crate::lexer::{SpannedToken, TokenPack};

use self::out::Span;

pub use glob::module_parser;
pub use out::{
    Spanned, TempConstraints as GenericRequirement, TempExpr as Expr, TempFunc as FunctionDecl,
    TempGenericParam as GenericParam, TempLiteralKind as LiteralKind,
    TempMatchPattern as MatchPattern, TempParam as Param, TempPath as Path, TempScope as Scope,
    TempStmt as Statement, TempType as TypeExpr, TempVisibility as Visibility,
};
pub use out::{TempGlobalStmt, TempModule};

pub type ParseError<'tokens> = Rich<'tokens, TokenPack, Span>;

// Chumsky restores this list on backtracking, including failed alternatives
// that have already parsed a nested anonymous function.
type Lifted = chumsky::inspector::TruncateState<Spanned<TempGlobalStmt>>;
type ParseExtra<'tokens> = extra::Full<ParseError<'tokens>, Lifted, ()>;

fn stack_check<'tokens, I>() -> impl Parser<'tokens, I, (), ParseExtra<'tokens>> + Clone
where
    I: chumsky::input::ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    custom(|_| {
        crate::stack::syntax();
        Ok(())
    })
}

pub fn parse(
    tokens: &[SpannedToken],
    source_len: usize,
) -> (Option<TempModule>, Vec<ParseError<'_>>) {
    let (module, _, errors) = parse_with_docs(tokens, source_len);
    (module, errors)
}

pub fn parse_with_docs(
    tokens: &[SpannedToken],
    source_len: usize,
) -> (
    Option<TempModule>,
    documentation::DocPool,
    Vec<ParseError<'_>>,
) {
    parse_filtered(tokens, source_len, |_| Ok(true))
}

pub fn parse_filtered<'a>(
    tokens: &'a [SpannedToken],
    source_len: usize,
    include: impl Fn(&[String]) -> Result<bool, String>,
) -> (
    Option<TempModule>,
    documentation::DocPool,
    Vec<ParseError<'a>>,
) {
    let end_span: Span = (source_len..source_len).into();
    let input = tokens.map(end_span, |(token, span)| (token, span));
    // Deeply nested expressions can exhaust the Windows main thread stack in debug builds.
    let (items, mut errors) = stacker::maybe_grow(2 * 1024 * 1024, 8 * 1024 * 1024, || {
        glob::documented_module_parser()
            .parse(input)
            .into_output_errors()
    });
    let mut docs = documentation::DocPool::default();
    let module: Option<TempModule> = items.map(|items| {
        items
            .into_iter()
            .filter_map(|(doc, (conditions, item))| {
                match include(&conditions) {
                    Ok(true) => {}
                    Ok(false) => return None,
                    Err(message) => {
                        errors.push(Rich::custom(item.1, message));
                        return None;
                    }
                }
                if let Some(doc) = doc {
                    if let Err((span, reason)) = docs.insert(&item, doc) {
                        errors.push(Rich::custom(span, reason));
                    }
                }
                Some(item)
            })
            .collect()
    });
    if let Some(module) = &module {
        for (item, span) in module {
            let attributes = match item {
                TempGlobalStmt::Func(function) if function.body.is_none() => {
                    Some(&function.symbol.attributes)
                }
                TempGlobalStmt::Interface(interface) if interface.body.is_none() => {
                    Some(&interface.symbol.attributes)
                }
                _ => None,
            };
            if attributes
                .is_some_and(|attributes| attributes.iter().any(|attribute| attribute == "c_abi"))
            {
                errors.push(Rich::custom(
                    *span,
                    "C declarations must be imported from .sym; use mlc symbols header.h",
                ));
            }
        }
    }
    (module, docs, errors)
}

#[cfg(test)]
mod tests;
