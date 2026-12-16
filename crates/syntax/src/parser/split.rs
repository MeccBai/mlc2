use chumsky::{input::ValueInput, prelude::*};

use crate::lexer::{TokenPack, token::Token};

use super::{GenericParam, ParseError, Path, Spanned, TypeExpr, Visibility, out::Span};

pub fn keyword<'tokens, I>(
    token: Token,
) -> impl Parser<'tokens, I, (), extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    just(TokenPack::KeyWord(token)).ignored()
}

pub fn operator<'tokens, I>(
    token: Token,
) -> impl Parser<'tokens, I, (), extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    just(TokenPack::Operator(token)).ignored()
}

pub fn ident<'tokens, I>()
-> impl Parser<'tokens, I, String, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    select! { TokenPack::Ident(name) => name }.labelled("identifier")
}

pub fn spanned_ident<'tokens, I>()
-> impl Parser<'tokens, I, Spanned<String>, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    ident().map_with(|name, extra| (name, extra.span()))
}

pub fn path<'tokens, I>() -> impl Parser<'tokens, I, Path, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let segment = choice((
        ident(),
        keyword(Token::Generic).to("generic".to_owned()),
        keyword(Token::Macro).to("macro".to_owned()),
    ));

    segment
        .separated_by(operator(Token::ColonColon))
        .at_least(1)
        .collect::<Vec<_>>()
        .map(|segments| Path { segments })
        .labelled("path")
}

pub fn visibility<'tokens, I>()
-> impl Parser<'tokens, I, Visibility, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    choice((
        keyword(Token::Public).to(Visibility::Public),
        keyword(Token::Export).to(Visibility::Export),
        keyword(Token::Api).to(Visibility::Api),
    ))
    .or_not()
    .map(Option::unwrap_or_default)
}

pub fn attributes<'tokens, I>()
-> impl Parser<'tokens, I, Vec<String>, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    ident()
        .then(
            ident()
                .separated_by(operator(Token::Comma))
                .at_least(1)
                .collect::<Vec<_>>()
                .map(|args| args.join(","))
                .delimited_by(keyword(Token::LParen), keyword(Token::RParen))
                .or_not(),
        )
        .try_map(|(name, argument), span| match argument {
            Some(argument) if argument.contains(',') && !super::glob::target_attribute(&name) => {
                Err(Rich::custom(
                    span,
                    "Only target attributes accept multiple arguments",
                ))
            }
            Some(argument) => Ok(format!("{name}({argument})")),
            None => Ok(name),
        })
        .separated_by(operator(Token::Comma))
        .allow_trailing()
        .collect::<Vec<_>>()
        .delimited_by(keyword(Token::AttributeStart), keyword(Token::AttributeEnd))
        .repeated()
        .collect::<Vec<_>>()
        .map(|groups| groups.into_iter().flatten().collect())
}

pub fn generic_params<'tokens, I>()
-> impl Parser<'tokens, I, Vec<GenericParam>, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let constant = keyword(Token::Constant)
        .ignore_then(spanned_ident())
        .then_ignore(operator(Token::Colon))
        .then(type_parser())
        .map(|((name, name_span), ty)| GenericParam {
            const_type: Some(ty),
            name,
            name_span,
            allow_reference: false,
            constraint: None,
            constraint_args: vec![],
        });
    let ty = spanned_ident()
        .then(
            operator(Token::Colon)
                .ignore_then(type_parser().try_map(|(ty, span), _| match ty {
                    TypeExpr::Path(path) => Ok(((path, span), vec![])),
                    TypeExpr::Generic { base, args } => Ok(((base, span), args)),
                    _ => Err(Rich::custom(span, "expected a named constraint")),
                }))
                .or_not(),
        )
        .map(|((name, name_span), constraint)| {
            let (constraint, constraint_args) = constraint
                .map(|(path, args)| (Some(path), args))
                .unwrap_or_default();
            GenericParam {
                const_type: None,
                allow_reference: false,
                name,
                name_span,
                constraint,
                constraint_args,
            }
        });
    constant
        .or(ty)
        .separated_by(operator(Token::Comma))
        .at_least(1)
        .allow_trailing()
        .collect::<Vec<_>>()
        .try_map(|params, span| {
            if params
                .windows(2)
                .any(|pair| pair[0].const_type.is_some() && pair[1].const_type.is_none())
            {
                Err(Rich::custom(
                    span,
                    "type parameters must precede constant parameters",
                ))
            } else {
                Ok(params)
            }
        })
        .delimited_by(operator(Token::LAngle), operator(Token::RAngle))
        .or_not()
        .map(Option::unwrap_or_default)
}

pub(super) fn const_argument<'tokens, I>()
-> impl Parser<'tokens, I, Spanned<TypeExpr>, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    operator(Token::Minus)
        .or_not()
        .then(select! { TokenPack::Data { kind, text } => (kind, text) })
        .try_map(|(negative, (kind, text)), span| {
            use super::{Expr, LiteralKind};
            let kind = match kind {
                Token::IntLiteral => LiteralKind::Integer,
                Token::FloatLiteral => LiteralKind::Float,
                Token::StringLiteral => LiteralKind::String,
                Token::True | Token::False => LiteralKind::Boolean,
                Token::Null => LiteralKind::Null,
                _ => unreachable!(),
            };
            if negative.is_some() && !matches!(kind, LiteralKind::Integer | LiteralKind::Float) {
                return Err(Rich::custom(span, "expected a numeric literal after '-'"));
            }
            let text = if negative.is_some() {
                format!("-{text}")
            } else {
                text
            };
            Ok((
                TypeExpr::ConstArgument(Box::new(Expr::Literal { kind, text })),
                span,
            ))
        })
}

pub fn type_parser<'tokens, I>()
-> impl Parser<'tokens, I, Spanned<TypeExpr>, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    recursive(|ty| {
        let generic_args = const_argument()
            .or(ty.clone())
            .separated_by(operator(Token::Comma))
            .at_least(1)
            .allow_trailing()
            .collect::<Vec<_>>()
            .delimited_by(operator(Token::LAngle), operator(Token::RAngle));

        let named = path()
            .then(generic_args.or_not())
            .map(|(base, args)| match args {
                Some(args) => TypeExpr::Generic { base, args },
                None => TypeExpr::Path(base),
            });

        let reference = operator(Token::Dereference)
            .then(keyword(Token::Mut).or_not())
            .then(ty.clone())
            .map(|((_, mutable), inner)| TypeExpr::Reference {
                inner: Box::new(inner),
                mutable: mutable.is_some(),
            });

        let length = select! { TokenPack::Data { kind: Token::IntLiteral, text } => text }.try_map(
            |text, span| {
                text.parse::<usize>()
                    .map_err(|_| Rich::custom(span, "Array length exceeds usize"))
            },
        );
        use super::out::TempArrayLength;
        let meta_length = path()
            .then(
                choice((
                    path()
                        .delimited_by(keyword(Token::LParen), keyword(Token::RParen))
                        .map(Ok),
                    operator(Token::Dot).ignore_then(ident()).map(Err),
                ))
                .or_not(),
            )
            .map_with(|(path, suffix), extra| {
                let value = match suffix {
                    Some(Ok(argument)) => TempArrayLength::Call(path, argument),
                    Some(Err(member)) => TempArrayLength::Member(path, member),
                    None => TempArrayLength::Path(path),
                };
                (value, extra.span())
            });
        let array = ty
            .clone()
            .then_ignore(operator(Token::Colon))
            .then(length.map(Ok).or(meta_length.map(Err)))
            .delimited_by(keyword(Token::LeftBracket), keyword(Token::RightBracket))
            .map(|(element, length)| match length {
                Ok(length) => TypeExpr::Array {
                    element: Box::new(element),
                    length,
                },
                Err(length) => TypeExpr::MetaArray {
                    element: Box::new(element),
                    length,
                },
            });

        let policy = path()
            .then(operator(Token::Comma).ignore_then(ty.clone()).or_not())
            .map(|(base, argument)| match argument {
                Some(argument) => TypeExpr::Generic {
                    base,
                    args: vec![argument],
                },
                None => TypeExpr::Path(base),
            });
        let resource = keyword(Token::Resource)
            .ignore_then(
                reference
                    .clone()
                    .or(reference
                        .clone()
                        .or(policy)
                        .delimited_by(operator(Token::LAngle), operator(Token::RAngle)))
                    .map_with(|ty, extra| (ty, extra.span())),
            )
            .map(|inner| TypeExpr::Resource {
                inner: Box::new(inner),
            });

        let const_reference = keyword(Token::Constant)
            .ignore_then(reference.clone())
            .try_map(|ty, span| match ty {
                TypeExpr::Reference { mutable: false, .. } => Ok(ty),
                _ => Err(Rich::custom(
                    span,
                    "const reference must be read-only; use const $T",
                )),
            });
        let str_name = spanned_ident().try_map(|(name, _), span| {
            if name == "str" {
                Ok(())
            } else {
                Err(Rich::custom(span, "expected str"))
            }
        });
        let mutable_str = keyword(Token::Mut)
            .ignore_then(str_name.clone())
            .to(TypeExpr::MutableStr);
        let const_str = keyword(Token::Constant)
            .ignore_then(str_name)
            .to(TypeExpr::ConstStr);
        let inferred_resource = keyword(Token::Resource).to(TypeExpr::InferredResource);
        let function = keyword(Token::Function)
            .ignore_then(
                choice((ty.clone().map(Some), keyword(Token::VarList).to(None)))
                    .separated_by(operator(Token::Comma))
                    .allow_trailing()
                    .collect::<Vec<_>>()
                    .delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
            )
            .then(operator(Token::Arrow).ignore_then(ty).or_not())
            .try_map(|(params, returns), span| {
                if params
                    .iter()
                    .take(params.len().saturating_sub(1))
                    .any(Option::is_none)
                {
                    return Err(Rich::custom(span, "... must be the last parameter"));
                }
                let variadic = params.last().is_some_and(Option::is_none);
                Ok(TypeExpr::Function {
                    params: params.into_iter().flatten().collect(),
                    returns: returns.map(Box::new),
                    variadic,
                })
            });
        choice((
            function,
            const_reference,
            mutable_str,
            const_str,
            resource,
            inferred_resource,
            reference,
            array,
            named,
        ))
        .map_with(|ty, extra| (ty, extra.span()))
        .labelled("type")
    })
    .boxed()
}
