//! Grammar for positive type requirements. It intentionally does not call the
//! runtime expression parser: capability terms cannot introduce side effects.
use super::super::{
    ParseExtra,
    func::interface_symbol_parser,
    macros::ident,
    out::{CapabilityExpr as Expr, Span, Spanned, TempConstraints},
    split::{
        attributes, const_argument, generic_params, keyword, operator, path, signature_type,
        spanned_ident, type_parser, visibility,
    },
};
use crate::lexer::{TokenPack, token::Token};
use chumsky::{input::ValueInput, prelude::*};

fn interface<'tokens, I>() -> impl Parser<'tokens, I, Expr, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let method = attributes()
        .then(visibility())
        .then(interface_symbol_parser(true))
        .map(|((attributes, visibility), mut symbol)| {
            symbol.attributes = attributes;
            symbol.visibility = visibility;
            TempConstraints::Interface(symbol)
        });
    let alias = keyword(Token::Using)
        .ignore_then(spanned_ident())
        .then(operator(Token::Assign).ignore_then(type_parser()).or_not())
        .map(|((name, _), target)| match target {
            Some(ty) => TempConstraints::Alias(name, ty),
            None => TempConstraints::Using(name),
        });
    let requirements = alias
        .or(method)
        .then_ignore(keyword(Token::Semicolon))
        .map_with(|item, extra| (item, extra.span()))
        .repeated()
        .collect::<Vec<_>>()
        .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace));
    keyword(Token::Interface)
        .ignore_then(generic_params())
        .then(type_parser())
        .then(requirements)
        .map(|((parameters, target), requirements)| Expr::Interface {
            target,
            parameters,
            requirements,
        })
        .boxed()
}

fn all<'tokens, I>() -> impl Parser<'tokens, I, Expr, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let members = ident("members_of")
        .or(ident("std")
            .ignore_then(operator(Token::ColonColon))
            .ignore_then(ident("meta"))
            .ignore_then(operator(Token::ColonColon))
            .ignore_then(ident("members_of")))
        .ignore_then(type_parser().delimited_by(operator(Token::LAngle), operator(Token::RAngle)))
        .then_ignore(keyword(Token::LParen))
        .then_ignore(keyword(Token::RParen));
    let source = members
        .map(|ty| (ty, true))
        .or(type_parser().map(|ty| (ty, false)));
    ident("all")
        .ignore_then(
            source
                .then_ignore(operator(Token::Comma))
                .then(type_parser())
                .delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
        )
        .map(|((source, members), predicate)| Expr::All {
            source,
            members,
            predicate,
        })
        .boxed()
}

pub(super) fn body<'tokens, I>()
-> impl Parser<'tokens, I, Spanned<Expr>, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>
        + chumsky::input::SliceInput<'tokens, Slice = &'tokens [crate::lexer::SpannedToken]>,
{
    let equal = type_parser()
        .then_ignore(operator(Token::Equal))
        .then(type_parser())
        .map(|(left, right)| Expr::Equal(left, right));
    let call = path()
        .try_map(|path, span| {
            if path.segments.len() == 1 && path.segments[0] == "all" {
                Err(Rich::custom(
                    span,
                    "all requires a type sequence and a predicate",
                ))
            } else {
                Ok(path)
            }
        })
        .then(
            const_argument()
                .or(signature_type())
                .separated_by(operator(Token::Comma))
                .at_least(1)
                .allow_trailing()
                .collect::<Vec<_>>()
                .delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
        )
        .map(|(path, args)| Expr::Call(path, args));
    let from_unit = type_parser()
        .then_ignore(operator(Token::Colon))
        .then(path().map_with(|p, extra| (p, extra.span())))
        .map(|(target, unit)| Expr::MacroUnit { target, unit });
    let term = choice((interface(), all(), call, equal, from_unit)).boxed();
    let expression = recursive(|nested| {
        let group = super::super::stack_check()
            .ignore_then(nested)
            .delimited_by(keyword(Token::LParen), keyword(Token::RParen))
            .map(|(expr, _)| expr);
        let atom = term
            .or(group)
            .map_with(|expr, extra| (expr, extra.span()))
            .boxed();
        let and = atom
            .clone()
            .foldl_with(
                operator(Token::LogicalAnd).ignore_then(atom).repeated(),
                |left, right, extra| (Expr::And(Box::new(left), Box::new(right)), extra.span()),
            )
            .boxed();
        and.clone().foldl_with(
            operator(Token::LogicalOr).ignore_then(and).repeated(),
            |left, right, extra| (Expr::Or(Box::new(left), Box::new(right)), extra.span()),
        )
    });
    operator(Token::Assign)
        .ignore_then(super::super::glob::terminated(expression.clone()))
        .or(keyword(Token::Return)
            .ignore_then(expression.then_ignore(keyword(Token::Semicolon)))
            .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace)))
        .boxed()
}
