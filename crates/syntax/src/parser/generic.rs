use chumsky::{input::ValueInput, prelude::*};

use crate::lexer::{TokenPack, token::Token};

use super::{
    GenericRequirement, ParseExtra,
    func::interface_symbol_parser,
    out::{CapabilityExpr, Span, Spanned, TempGeneric},
    split::{generic_params, keyword, operator, path, spanned_ident, visibility},
};

mod capability;

pub fn requirement_parser<'tokens, I>()
-> impl Parser<'tokens, I, Spanned<GenericRequirement>, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let interface = visibility()
        .then(interface_symbol_parser(true))
        .then_ignore(keyword(Token::Semicolon))
        .map(|(visibility, mut symbol)| {
            symbol.visibility = visibility;
            GenericRequirement::Interface(symbol)
        });

    let argument = select! {
        TokenPack::Ident(name) => name,
        TokenPack::Data { kind: Token::IntLiteral, text } => text,
    }
    .delimited_by(operator(Token::LAngle), operator(Token::RAngle));

    let type_requirement = path()
        .then(argument.or_not())
        .then_ignore(keyword(Token::Semicolon))
        .map(|(path, argument)| GenericRequirement::Type { path, argument });

    let alias = keyword(Token::Using)
        .ignore_then(spanned_ident())
        .then_ignore(keyword(Token::Semicolon))
        .map(|(name, _)| GenericRequirement::Using(name));
    let assertion = select! { TokenPack::Ident(name) if name == "generic_assert" => () }
        .ignore_then(
            super::split::type_parser()
                .then_ignore(operator(Token::Comma))
                .then(super::split::type_parser())
                .delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
        )
        .then_ignore(keyword(Token::Semicolon))
        .map(|pair| GenericRequirement::Assert(Box::new(pair)));
    choice((alias, interface, assertion, type_requirement))
        .map_with(|requirement, extra| (requirement, extra.span()))
        .labelled("generic requirement")
        .boxed()
}

pub fn generic_parser<'tokens, I>()
-> impl Parser<'tokens, I, TempGeneric, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>
        + chumsky::input::SliceInput<'tokens, Slice = &'tokens [crate::lexer::SpannedToken]>,
{
    let terms = recursive(|terms| {
        let terms = super::stack_check().ignore_then(terms);
        let named = path().map_with(|path, extra| {
            vec![(
                GenericRequirement::Type {
                    path,
                    argument: None,
                },
                extra.span(),
            )]
        });
        choice((
            named,
            terms.delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
        ))
        .separated_by(operator(Token::LogicalAnd))
        .at_least(1)
        .collect::<Vec<_>>()
        .map(|groups| groups.into_iter().flatten().collect::<Vec<_>>())
    });
    let composition = operator(Token::Assign)
        .ignore_then(terms)
        .then_ignore(keyword(Token::Semicolon));
    let body = requirement_parser()
        .repeated()
        .collect::<Vec<_>>()
        .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace));
    let legacy = generic_params()
        .then(choice((
            composition,
            body,
            keyword(Token::Semicolon).to(vec![]),
        )))
        .map(|(parameters, requirements)| (parameters, requirements, None));
    let current = super::split::parameter_list(false)
        .delimited_by(keyword(Token::LParen), keyword(Token::RParen))
        .then(capability::body())
        .map(|(parameters, expression): (_, Spanned<CapabilityExpr>)| {
            (parameters, vec![], Some(expression))
        });
    keyword(Token::Generic)
        .ignore_then(spanned_ident())
        .then(current.or(legacy))
        .map(
            |((name, name_span), (parameters, requirements, expression))| TempGeneric {
                name,
                name_span,
                parameters,
                requirements,
                expression,
                visibility: Default::default(),
                attributes: vec![],
            },
        )
        .labelled("generic declaration")
        .boxed()
}
