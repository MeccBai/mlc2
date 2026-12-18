use chumsky::{input::ValueInput, prelude::*};

use crate::lexer::{TokenPack, token::Token};

use super::{
    FunctionDecl, Param, ParseError,
    out::{Span, TempFuncSymbol, TempInterface, TempInterfaceSymbol},
    split::{generic_params, keyword, operator, path, spanned_ident, type_parser},
    stmt::scope_parser,
};

#[derive(Clone)]
enum ParsedParam {
    Receiver { mutable: bool, span: Span },
    Typed(Param),
    Variadic(Span),
}

fn parameter_parser<'tokens, I>()
-> impl Parser<'tokens, I, ParsedParam, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let self_token = just(TokenPack::Ident("self".to_owned())).map_with(|_, extra| extra.span());
    let immutable_self = self_token.clone().map(|span| ParsedParam::Receiver {
        mutable: false,
        span,
    });
    let mutable_self =
        keyword(Token::Mut)
            .ignore_then(self_token)
            .map(|span| ParsedParam::Receiver {
                mutable: true,
                span,
            });

    let typed_param = super::split::custom_attributes()
        .then(
            keyword(Token::Environment)
                .or_not()
                .then(spanned_ident())
                .then_ignore(operator(Token::Colon))
                .then(type_parser()),
        )
        .map(|(attributes, ((environment, (name, name_span)), ty))| {
            ParsedParam::Typed(Param {
                attributes,
                name,
                name_span,
                ty: Some(ty),
                environment: environment.is_some(),
            })
        });

    let variadic = keyword(Token::VarList).map_with(|_, extra| ParsedParam::Variadic(extra.span()));

    choice((mutable_self, immutable_self, typed_param, variadic))
        .labelled("function parameter")
        .boxed()
}

fn signature_parser<'tokens, I>() -> impl Parser<
    'tokens,
    I,
    (
        Vec<super::GenericParam>,
        super::Spanned<String>,
        Vec<ParsedParam>,
        Option<super::Spanned<super::TypeExpr>>,
    ),
    extra::Err<ParseError<'tokens>>,
> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let params = parameter_parser()
        .separated_by(operator(Token::Comma))
        .allow_trailing()
        .collect::<Vec<_>>()
        .delimited_by(keyword(Token::LParen), keyword(Token::RParen));

    generic_params()
        .then(spanned_ident())
        .then(params)
        .then(operator(Token::Arrow).ignore_then(type_parser()).or_not())
        .try_map(|(((generics, name), params), return_type), _| {
            if let Some(ParsedParam::Variadic(span)) = params
                .iter()
                .rev()
                .skip(1)
                .find(|param| matches!(param, ParsedParam::Variadic(_)))
            {
                return Err(Rich::custom(*span, "... must be the last parameter"));
            }
            if let Some(first_env) = params
                .iter()
                .position(|param| matches!(param, ParsedParam::Typed(p) if p.environment))
            {
                for param in &params[first_env + 1..] {
                    let invalid = match param {
                        ParsedParam::Typed(p) if p.environment => continue,
                        ParsedParam::Typed(p) => p.name_span,
                        ParsedParam::Receiver { span, .. } | ParsedParam::Variadic(span) => *span,
                    };
                    return Err(Rich::custom(
                        invalid,
                        "env parameters must follow all ordinary parameters",
                    ));
                }
            }
            Ok((generics, name, params, return_type))
        })
        .boxed()
}

fn body_parser<'tokens, I>()
-> impl Parser<'tokens, I, Option<super::Scope>, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    scope_parser()
        .map(Some)
        .or(keyword(Token::Semicolon).to(None))
        .boxed()
}

pub fn function_parser<'tokens, I>()
-> impl Parser<'tokens, I, FunctionDecl, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    keyword(Token::Constant)
        .or_not()
        .then_ignore(keyword(Token::Function))
        .then(signature_parser())
        .then(super::macros::precheck_parser().or_not())
        .then(body_parser())
        .try_map(
            |(((constant, (generics, (name, name_span), params, return_type)), pre), mut body),
             span| {
                if let Some((binding, value)) = pre {
                    if constant.is_none() || body.is_none() {
                        return Err(Rich::custom(span, "pre requires a const func with a body"));
                    }
                    let at = value.1;
                    body.as_mut().unwrap().statements.insert(
                        0,
                        (
                            super::out::TempStmt::Precheck {
                                binding,
                                value,
                                function: true,
                            },
                            at,
                        ),
                    );
                }
                let params = std::iter::Iterator::collect::<Result<Vec<_>, _>>(
                    params.into_iter().map(|param| match param {
                        ParsedParam::Typed(param) => Ok(param),
                        ParsedParam::Variadic(name_span) => Ok(Param {
                            attributes: vec![],
                            name: "...".to_owned(),
                            name_span,
                            ty: None,
                            environment: false,
                        }),
                        ParsedParam::Receiver { .. } => {
                            Err(Rich::custom(span, "self is only valid in an interface"))
                        }
                    }),
                )?;
                Ok(FunctionDecl {
                    symbol: TempFuncSymbol {
                        constant: constant.is_some(),
                        visibility: Default::default(),
                        name,
                        name_span,
                        generics,
                        params,
                        return_type,
                        attributes: Vec::new(),
                    },
                    body,
                })
            },
        )
        .labelled("function")
        .boxed()
}

pub fn interface_symbol_parser<'tokens, I>(
    require_owner: bool,
) -> impl Parser<'tokens, I, TempInterfaceSymbol, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let owner = type_parser()
        .try_map(|(ty, span), _| match ty {
            super::TypeExpr::Path(path) => Ok(((path, span), vec![])),
            super::TypeExpr::Generic { base, args } => Ok(((base, span), args)),
            _ => Err(Rich::custom(span, "expected an interface owner type")),
        })
        .then_ignore(operator(Token::ColonColon))
        .map(Some);
    let owner = if require_owner {
        owner.boxed()
    } else {
        owner.or_not().map(Option::flatten).boxed()
    };

    owner
        .then_ignore(keyword(Token::Function))
        .then(signature_parser())
        .try_map(
            |(owner, (generics, (name, name_span), mut params, return_type)), span| {
                let receiver = match params.first() {
                    Some(ParsedParam::Receiver { mutable, span }) => Some((*mutable, *span)),
                    _ => None,
                };
                let has_self = receiver.is_some();
                let mutable = receiver.is_some_and(|(mutable, _)| mutable);
                let receiver_span = receiver.map(|(_, span)| span);
                if has_self {
                    params.remove(0);
                }
                let params = std::iter::Iterator::collect::<Result<Vec<_>, _>>(
                    params.into_iter().map(|param| match param {
                        ParsedParam::Typed(param) => Ok(param),
                        ParsedParam::Variadic(name_span) => Ok(Param {
                            attributes: vec![],
                            name: "...".to_owned(),
                            name_span,
                            ty: None,
                            environment: false,
                        }),
                        ParsedParam::Receiver { .. } => Err(Rich::custom(
                            span,
                            "self must be the first interface parameter",
                        )),
                    }),
                )?;
                let (owner, owner_args) = owner
                    .map(|(owner, args)| (Some(owner), args))
                    .unwrap_or_default();
                Ok(TempInterfaceSymbol {
                    macro_generated: false,
                    visibility: Default::default(),
                    owner_args,
                    owner,
                    has_self,
                    receiver_span,
                    mutable,
                    name,
                    name_span,
                    generics,
                    params,
                    return_type,
                    attributes: Vec::new(),
                })
            },
        )
        .labelled("interface symbol")
        .boxed()
}

pub fn interface_parser<'tokens, I>()
-> impl Parser<'tokens, I, TempInterface, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    interface_symbol_parser(true)
        .then(body_parser())
        .map(|(symbol, body)| TempInterface { symbol, body })
        .labelled("interface")
        .boxed()
}
