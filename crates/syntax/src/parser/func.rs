use chumsky::{input::ValueInput, prelude::*};

use crate::lexer::{TokenPack, token::Token};

use super::writes::{self, Writes};
use super::{
    FunctionDecl, Param, ParseExtra,
    out::{Span, TempFuncSymbol, TempInterface, TempInterfaceSymbol},
    split::{keyword, operator, path, spanned_ident, type_parser},
    stmt::scope_parser,
};

#[derive(Clone)]
enum ParsedParam {
    Receiver {
        kind: super::out::ReceiverKind,
        slot: Option<(usize, u32)>,
        span: Span,
    },
    Typed(Param),
    Variadic(Span),
}

pub(super) fn receiver<'tokens, I>()
-> impl Parser<'tokens, I, (super::out::ReceiverKind, Span), ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    use super::out::ReceiverKind::*;
    operator(Token::Dereference)
        .or_not()
        .then(keyword(Token::Mut).or_not())
        .then(just(TokenPack::Ident("self".to_owned())).map_with(|_, e| e.span()))
        .map(|((reference, mutable), span)| {
            (
                match (reference.is_some(), mutable.is_some()) {
                    (true, false) => Shared,
                    (true, true) => Exclusive,
                    (false, false) => Value,
                    (false, true) => MutableValue,
                },
                span,
            )
        })
}

fn parameter_parser<'tokens, I>()
-> impl Parser<'tokens, I, ParsedParam, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let typed_param = super::split::custom_attributes()
        .then(
            keyword(Token::Environment)
                .or_not()
                .then(keyword(Token::Variable).or_not())
                .then(spanned_ident())
                .then_ignore(operator(Token::Colon))
                .then(super::split::signature_type()),
        )
        .map(
            |(attributes, (((environment, mutable), (name, name_span)), ty))| {
                ParsedParam::Typed(Param {
                    attributes,
                    name,
                    name_span,
                    ty: Some(ty),
                    environment: environment.is_some(),
                    binding: if mutable.is_some() {
                        super::out::ParamBinding::Var
                    } else {
                        super::out::ParamBinding::Val
                    },
                })
            },
        );

    let variadic = keyword(Token::VarList).map_with(|_, extra| ParsedParam::Variadic(extra.span()));

    let stored = operator(Token::Dereference)
        .ignore_then(keyword(Token::Mut).or_not())
        .then(super::split::slot())
        .then(just(TokenPack::Ident("self".to_owned())).map_with(|_, e| e.span()))
        .map(|((mutable, id), span)| ParsedParam::Receiver {
            kind: if mutable.is_some() {
                super::out::ReceiverKind::Exclusive
            } else {
                super::out::ReceiverKind::Shared
            },
            slot: Some((1, id)),
            span,
        });
    choice((
        stored,
        super::split::slot()
            .or_not()
            .then(receiver())
            .map(|(mark, (kind, span))| ParsedParam::Receiver {
                kind,
                span,
                slot: mark.map(|id| (0, id)),
            }),
        typed_param,
        variadic,
    ))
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
        Writes,
        Option<super::Spanned<super::TypeExpr>>,
    ),
    ParseExtra<'tokens>,
> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    super::split::declaration_params()
        .then(spanned_ident())
        .then(parameters_and_return())
        .map(|((generics, name), (params, writes, ret))| (generics, name, params, writes, ret))
}

fn receiver_slot(params: &[ParsedParam]) -> Option<(usize, u32)> {
    match params.first() {
        Some(ParsedParam::Receiver { slot, .. }) => *slot,
        _ => None,
    }
}

fn parameters_and_return<'tokens, I>() -> impl Parser<
    'tokens,
    I,
    (
        Vec<ParsedParam>,
        Writes,
        Option<super::Spanned<super::TypeExpr>>,
    ),
    ParseExtra<'tokens>,
> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let params = parameter_parser()
        .then(writes::suffix())
        .separated_by(operator(Token::Comma))
        .allow_trailing()
        .collect::<Vec<_>>()
        .delimited_by(keyword(Token::LParen), keyword(Token::RParen));

    params
        .then(
            operator(Token::Arrow)
                .ignore_then(super::split::signature_type())
                .or_not(),
        )
        .try_map(|(params, return_type), _| {
            for (param, mark) in &params {
                if let (ParsedParam::Variadic(_), Some((_, span))) = (param, mark) {
                    return Err(Rich::custom(
                        *span,
                        "Variadic parameters cannot carry write markers",
                    ));
                }
            }
            let writes = writes::routes(params.iter().map(|(param, mark)| {
                (
                    *mark,
                    match param {
                        ParsedParam::Receiver { kind, .. } => {
                            *kind == super::out::ReceiverKind::Exclusive
                        }
                        ParsedParam::Typed(p) => {
                            p.ty.as_ref().is_some_and(|t| writes::writable(&t.0))
                        }
                        ParsedParam::Variadic(_) => false,
                    },
                )
            }))?;
            let params: Vec<_> = params.into_iter().map(|(p, _)| p).collect();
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
            super::split::check_slots(
                receiver_slot(&params).map(|(_, id)| id),
                params.iter().filter_map(|p| match p {
                    ParsedParam::Typed(p) => p.ty.as_ref().map(|t| &t.0),
                    _ => None,
                }),
                return_type.as_ref(),
            )
            .map_err(|(span, msg)| Rich::custom(span, msg))?;
            Ok((params, writes, return_type))
        })
        .boxed()
}

fn body_parser<'tokens, I>()
-> impl Parser<'tokens, I, Option<super::Scope>, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    scope_parser()
        .map(Some)
        .or(keyword(Token::Semicolon).to(None))
        .boxed()
}

pub fn function_parser<'tokens, I>()
-> impl Parser<'tokens, I, FunctionDecl, ParseExtra<'tokens>> + Clone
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
            |(
                ((constant, (generics, (name, name_span), params, writes, return_type)), pre),
                mut body,
            ),
             span| {
                if let Some(check) = pre {
                    if constant.is_none() || body.is_none() {
                        return Err(Rich::custom(
                            span,
                            "check requires a const func with a body",
                        ));
                    }
                    let at = check.span;
                    body.as_mut().unwrap().statements.insert(
                        0,
                        (
                            super::out::TempStmt::Precheck {
                                check: Box::new(check),
                                diagnostic: None,
                                caller: None,
                                function: true,
                            },
                            at,
                        ),
                    );
                }
                let params = function_params(params)?;
                Ok(FunctionDecl {
                    symbol: TempFuncSymbol {
                        writes,
                        primary: body.is_none()
                            && generics
                                .iter()
                                .any(|p| p.const_type.is_some() || p.specialization.is_some()),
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

type InterfaceOwner = (
    super::Spanned<super::out::TempPath>,
    Vec<super::Spanned<super::TypeExpr>>,
);

pub(super) fn interface_owner<'tokens, I>()
-> impl Parser<'tokens, I, InterfaceOwner, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    type_parser().try_map(|(ty, span), _| match ty {
        super::TypeExpr::Path(path) => Ok(((path, span), vec![])),
        super::TypeExpr::Generic { base, args } => Ok(((base, span), args)),
        _ => Err(Rich::custom(span, "expected an interface owner type")),
    })
}

pub fn interface_symbol_parser<'tokens, I>(
    allow_qualified_requirement: bool,
) -> impl Parser<'tokens, I, TempInterfaceSymbol, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let owner = if allow_qualified_requirement {
        interface_owner()
            .then_ignore(operator(Token::ColonColon))
            .or_not()
            .boxed()
    } else {
        empty().to(None).boxed()
    };

    owner
        .then_ignore(keyword(Token::Function))
        .then(signature_parser())
        .try_map(
            |(owner, (generics, (name, name_span), mut params, writes, return_type)), span| {
                let receiver_slot = receiver_slot(&params);
                let receiver = match params.first() {
                    Some(ParsedParam::Receiver { kind, span, .. }) => Some((*kind, *span)),
                    _ => None,
                };
                let has_self = receiver.is_some();
                let kind = receiver.map_or(super::out::ReceiverKind::None, |(kind, _)| kind);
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
                            binding: crate::parser::out::ParamBinding::Val,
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
                    writes,
                    macro_generated: false,
                    visibility: Default::default(),
                    owner_args,
                    owner,
                    receiver: kind,
                    receiver_slot,
                    receiver_span,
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
-> impl Parser<'tokens, I, TempInterface, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    interface_symbol_parser(false)
        .then(body_parser())
        .validate(|(symbol, body), _, emitter| {
            if symbol
                .generics
                .iter()
                .any(|p| p.specialization.is_some() || (body.is_none() && p.const_type.is_some()))
            {
                emitter.emit(Rich::custom(
                    symbol.name_span,
                    "Interfaces cannot be specialized independently",
                ));
            }
            TempInterface { symbol, body }
        })
        .labelled("interface")
        .boxed()
}
fn function_params<'tokens>(
    params: Vec<ParsedParam>,
) -> Result<Vec<Param>, super::ParseError<'tokens>> {
    std::iter::Iterator::collect::<Result<Vec<_>, _>>(params.into_iter().map(|param| match param {
        ParsedParam::Typed(param) => Ok(param),
        ParsedParam::Variadic(name_span) => Ok(Param {
            attributes: vec![],
            name: "...".to_owned(),
            name_span,
            ty: None,
            environment: false,
            binding: crate::parser::out::ParamBinding::Val,
        }),
        ParsedParam::Receiver { span, .. } => {
            Err(Rich::custom(span, "self is only valid in an interface"))
        }
    }))
}

pub(super) fn anonymous<'tokens, I>()
-> impl Parser<'tokens, I, super::Spanned<super::Expr>, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    use super::{
        Expr, Path,
        out::{ReceiverKind, TempCallee, TempGlobalStmt, TempType, TempUnit, TempVisibility},
    };
    keyword(Token::Function)
        .ignore_then(super::split::declaration_params())
        .or_not()
        .then(
            parameters_and_return()
                .try_map(|(params, writes, ret), _| Ok((function_params(params)?, writes, ret))),
        )
        .then(custom(|input| input.parse(scope_parser())))
        .map_with(|((generics, (params, writes, return_type)), body), extra| {
            let span: Span = extra.span();
            let name = format!("$lambda${}", span.start);
            let path = |name: String| {
                (
                    Expr::Path(Path {
                        segments: vec![name],
                    }),
                    (span.start..span.start).into(),
                )
            };
            if let Some(generics) = generics.filter(|g| !g.is_empty()) {
                let name_span = (span.start..span.start).into();
                let owner = Path {
                    segments: vec![name.clone()],
                };
                extra.state().push((
                    TempGlobalStmt::Unit(TempUnit {
                        primary: false,
                        resource: None,
                        macro_units: vec![],
                        is_union: false,
                        propagate: false,
                        // The synthesized name cannot be spelled by source code. Its Call
                        // implementation must travel with the value across modules.
                        visibility: TempVisibility::Export,
                        name,
                        name_span,
                        generics: vec![],
                        aliases: vec![],
                        members: vec![],
                        attributes: vec![],
                    }),
                    span,
                ));
                extra.state().push((
                    TempGlobalStmt::Interface(TempInterface {
                        symbol: TempInterfaceSymbol {
                            writes: writes.into_iter().map(|(s, t)| (s + 1, t + 1)).collect(),
                            macro_generated: false,
                            visibility: TempVisibility::Api,
                            owner: Some((owner.clone(), name_span)),
                            owner_args: vec![],
                            receiver_slot: None,
                            receiver: ReceiverKind::Shared,
                            receiver_span: Some(name_span),
                            name: "call".into(),
                            name_span,
                            generics,
                            params,
                            return_type,
                            attributes: vec!["operator(Call)".into()],
                        },
                        body: Some(body),
                    }),
                    span,
                ));
                return (
                    Expr::Init {
                        target: Some((TempType::Path(owner), name_span)),
                        values: vec![],
                    },
                    span,
                );
            }
            extra.state().push((
                TempGlobalStmt::Func(FunctionDecl {
                    symbol: TempFuncSymbol {
                        writes,
                        primary: false,
                        constant: false,
                        visibility: Default::default(),
                        name: name.clone(),
                        name_span: (span.start..span.start).into(),
                        generics: vec![],
                        params,
                        return_type,
                        attributes: vec![],
                    },
                    body: Some(body),
                }),
                span,
            ));
            (
                Expr::Call {
                    callee: TempCallee::Expr(Box::new(path("function_get".into()))),
                    args: vec![path(name)],
                },
                span,
            )
        })
        .boxed()
}
