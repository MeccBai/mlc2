use chumsky::{input::ValueInput, prelude::*};

use crate::lexer::{TokenPack, token::Token};

use super::{
    ParseError, Spanned,
    func::interface_symbol_parser,
    out::{Span, TempMacroBinding, TempMacroFunc, TempMacroReceiver, TempMacroUnit, TempParam},
    split::{attributes, keyword, operator, path, spanned_ident, type_parser, visibility},
    stmt::scope_parser,
};

pub(super) fn ident<'tokens, I>(
    name: &str,
) -> impl Parser<'tokens, I, (), extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    just(TokenPack::Ident(name.to_owned())).ignored()
}

pub(super) fn precheck_parser<'tokens, I>()
-> impl Parser<'tokens, I, super::out::TempCheck, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let binding = keyword(Token::Pre)
        .ignore_then(spanned_ident())
        .then_ignore(operator(Token::Assign))
        .then(super::expr::expression_parser())
        .map(|((name, name_span), initializer)| super::out::TempVar {
            attributes: Vec::new(),
            exported: false,
            value_type: crate::ValueType::Constant,
            name,
            name_span,
            ty: None,
            initializer,
        });
    binding
        .or_not()
        .then_ignore(keyword(Token::Check))
        .then(super::expr::iterator_expression_parser())
        .then(
            keyword(Token::Override)
                .ignore_then(scope_parser())
                .or_not(),
        )
        .map_with(|((binding, value), handler), extra| super::out::TempCheck {
            span: extra.span(),
            binding,
            value,
            handler,
        })
}

pub(super) fn declaration<'tokens, I>()
-> impl Parser<'tokens, I, TempMacroFunc, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let parameter = super::split::custom_attributes()
        .then(
            spanned_ident()
                .then_ignore(operator(Token::Colon))
                .then(type_parser()),
        )
        .map(|(attributes, ((name, name_span), ty))| TempParam {
            attributes,
            name,
            name_span,
            ty: Some(ty),
            environment: false,
            binding: crate::parser::out::ParamBinding::Macro,
        });
    let typed = operator(Token::LAngle)
        .ignore_then(spanned_ident().map(|(name, _)| name))
        .then_ignore(operator(Token::RAngle));
    let receiver = super::func::receiver().map(|(kind, _)| kind);
    let params = parameter
        .clone()
        .separated_by(operator(Token::Comma))
        .allow_trailing()
        .collect::<Vec<_>>();
    keyword(Token::Macro)
        .ignore_then(typed.or_not())
        .then_ignore(keyword(Token::Function))
        .then(super::split::generic_params())
        .then(spanned_ident())
        .then_ignore(operator(Token::LogicalNot))
        .then(
            receiver
                .then(operator(Token::Comma).ignore_then(params.clone()).or_not())
                .map(|(mutable, params)| (Some(mutable), params.unwrap_or_default()))
                .or(params.map(|params| (None, params)))
                .delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
        )
        .then(operator(Token::Arrow).ignore_then(type_parser()).or_not())
        .then(precheck_parser().or_not())
        .then(scope_parser())
        .try_map(
            |(
                (
                    (
                        (((type_parameter, generics), (name, name_span)), (mutable, params)),
                        return_type,
                    ),
                    pre,
                ),
                body,
            ),
             span| {
                let receiver = match (type_parameter, mutable) {
                    (Some(type_parameter), Some(mutable)) => Some(TempMacroReceiver {
                        type_parameter,
                        kind: mutable,
                    }),
                    (None, None) => None,
                    _ => {
                        return Err(Rich::custom(
                            span,
                            "a type-bound macro requires <T> and self",
                        ));
                    }
                };
                if generics.iter().any(|g| {
                    receiver
                        .as_ref()
                        .is_some_and(|r| r.type_parameter == g.name)
                }) {
                    return Err(Rich::custom(
                        span,
                        "a macro function generic cannot shadow its receiver type",
                    ));
                }
                Ok(TempMacroFunc {
                    attributes: Vec::new(),
                    generics,
                    receiver,
                    visibility: Default::default(),
                    name,
                    name_span,
                    params,
                    return_type,
                    pre,
                    body,
                })
            },
        )
        .boxed()
}

pub(super) fn binding<'tokens, I>(
    owner: bool,
) -> impl Parser<'tokens, I, TempMacroBinding, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let receiver_type = if owner {
        type_parser()
            .delimited_by(operator(Token::LAngle), operator(Token::RAngle))
            .map(Some)
            .boxed()
    } else {
        empty().to(None).boxed()
    };
    interface_symbol_parser(owner)
        .then_ignore(operator(Token::Assign))
        .then(
            path()
                .then_ignore(operator(Token::LogicalNot))
                .then(receiver_type)
                .then_ignore(keyword(Token::LParen))
                .then_ignore(keyword(Token::RParen))
                .map_with(|pair, e| (pair, e.span())),
        )
        .then_ignore(keyword(Token::Semicolon))
        .map(
            |(symbol, ((macro_name, receiver_type), call_span))| TempMacroBinding {
                call_span,
                symbol,
                macro_name,
                receiver_type,
            },
        )
        .boxed()
}

pub(super) fn unit<'tokens, I>()
-> impl Parser<'tokens, I, TempMacroUnit, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let member = attributes()
        .then(visibility())
        .then(binding(false))
        .try_map(|((attributes, visibility), mut binding), span| {
            if binding.symbol.owner.is_some() {
                return Err(Rich::custom(
                    span,
                    "a macro unit member takes its owner from the unit that applies it",
                ));
            }
            binding.symbol.visibility = visibility;
            binding.symbol.attributes = attributes;
            Ok((binding, span))
        });
    keyword(Token::Macro)
        .ignore_then(keyword(Token::Unit))
        .ignore_then(spanned_ident())
        .then(
            member
                .repeated()
                .at_least(1)
                .collect::<Vec<Spanned<_>>>()
                .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace)),
        )
        .then_ignore(keyword(Token::Semicolon))
        .map(|((name, _), bindings)| TempMacroUnit {
            attributes: Vec::new(),
            name,
            bindings,
            visibility: Default::default(),
        })
        .boxed()
}
