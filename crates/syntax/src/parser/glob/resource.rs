use super::*;
use crate::parser::out::{FfiPolicy, TempResource};

pub(super) fn parser<'tokens, I>()
-> impl Parser<'tokens, I, RawItem, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let null = select! { TokenPack::Data {kind: Token::Null, ..} => () };
    let integer = operator(Token::Minus)
        .or_not()
        .then(select! { TokenPack::Data {kind: Token::IntLiteral, text} => text })
        .try_map(|(sign, text), span| {
            let value = text
                .parse::<i128>()
                .map_err(|_| Rich::custom(span, "Invalid resource sentinel"))?;
            Ok(Some(if sign.is_some() { -value } else { value }))
        });
    let address = path()
        .filter(|p| p.segments == ["std", "mem", "address"])
        .ignore_then(
            integer
                .clone()
                .filter(|v| *v == Some(0))
                .delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
        )
        .to(None);
    let sentinel = null
        .clone()
        .ignore_then(operator(Token::Assign))
        .ignore_then(choice((integer, null.to(None), address)).map_with(|v, e| (v, e.span())))
        .then_ignore(keyword(Token::Semicolon));
    let release = super::super::split::ident()
        .filter(|s| s == "deconstruct")
        .ignore_then(operator(Token::Assign))
        .ignore_then(path().map_with(|p, e| (p, e.span())))
        .then(
            type_parser()
                .separated_by(operator(Token::Comma))
                .at_least(1)
                .collect::<Vec<_>>()
                .delimited_by(operator(Token::LAngle), operator(Token::RAngle))
                .or_not(),
        )
        .then_ignore(
            super::super::split::ident()
                .filter(|s| s == "self")
                .delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
        )
        .then_ignore(keyword(Token::Semicolon));
    #[derive(Clone)]
    enum Flag {
        NoSend(bool),
        Ffi(FfiPolicy),
    }
    let boolean = select! {
        TokenPack::Data { kind: Token::True, .. } => true,
        TokenPack::Data { kind: Token::False, .. } => false,
    };
    let flag = choice((
        super::super::split::ident()
            .filter(|s| s == "no_send")
            .ignore_then(operator(Token::Assign))
            .ignore_then(boolean.clone())
            .map(Flag::NoSend),
        super::super::split::ident()
            .filter(|s| s == "ffi")
            .ignore_then(operator(Token::Assign))
            .ignore_then(
                boolean
                    .map(|b| if b { FfiPolicy::Allow } else { FfiPolicy::Deny })
                    .or(super::super::split::ident()
                        .filter(|s| s == "only")
                        .to(FfiPolicy::Only)),
            )
            .map(Flag::Ffi),
    ))
    .then_ignore(keyword(Token::Semicolon))
    .repeated()
    .collect::<Vec<_>>();
    let body = flag
        .clone()
        .then(sentinel)
        .then(flag.clone())
        .then(release)
        .then(flag)
        .try_map(|((((first, null), middle), release), last), span| {
            let mut no_send = None;
            let mut ffi = None;
            for item in first.into_iter().chain(middle).chain(last) {
                match item {
                    Flag::NoSend(v) => {
                        if no_send.replace(v).is_some() {
                            return Err(Rich::custom(span, "Duplicate no_send in resource policy"));
                        }
                    }
                    Flag::Ffi(v) => {
                        if ffi.replace(v).is_some() {
                            return Err(Rich::custom(span, "Duplicate ffi in resource policy"));
                        }
                    }
                }
            }
            Ok((
                null,
                release,
                no_send.unwrap_or_default(),
                ffi.unwrap_or_default(),
            ))
        });
    keyword(Token::ResourcePolicy)
        .ignore_then(generic_params())
        .then(spanned_ident())
        .then_ignore(operator(Token::Colon))
        .then(type_parser())
        .then(body.delimited_by(keyword(Token::LBrace), keyword(Token::RBrace)))
        .then_ignore(keyword(Token::Semicolon).or_not())
        .try_map(|(((generics, name), ty), (null, (release, arguments), no_send, ffi)), span| {
            if generics.len() > 1 || generics.iter().any(|p| p.const_type.is_some()) {
                return Err(Rich::custom(span, "A resource accepts at most one type parameter"));
            }
            if name.0 == "Mem" {
                return Err(Rich::custom(name.1, "Mem is an intrinsic resource"));
            }
            if let Some(generic) = generics.first() {
                let pattern = match &ty.0 {
                    TempType::Reference { inner, .. } => &inner.0,
                    ty => ty,
                };
                if !matches!(pattern, TempType::Path(path) if path.segments == [generic.name.as_str()]) {
                    return Err(Rich::custom(ty.1, "Resource pattern must use its parameter as T, $T or $mut T"));
                }
            }
            Ok(RawItem::Unit {
                resource: Some(TempResource { ffi, no_send, null, release, arguments: arguments.unwrap_or_default() }),
                members: vec![TempUnitMember {
                    name: "$handle".into(),
                    name_span: name.1,
                    ty,
                    public: false,
                }],
                name,
                generics,
                macro_units: vec![],
                is_union: false,
            })
        }).boxed()
}
