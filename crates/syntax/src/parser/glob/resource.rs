use super::*;
use crate::parser::out::TempResource;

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
    let no_send = super::super::split::ident()
        .filter(|s| s == "no_send")
        .ignore_then(operator(Token::Assign))
        .ignore_then(select! {
            TokenPack::Data { kind: Token::True, .. } => true,
            TokenPack::Data { kind: Token::False, .. } => false,
        })
        .then_ignore(keyword(Token::Semicolon))
        .or_not();
    let body = no_send
        .clone()
        .then(sentinel)
        .then(no_send.clone())
        .then(release)
        .then(no_send)
        .try_map(|((((first, null), middle), release), last), span| {
            let mut flags = [first, middle, last].into_iter().flatten();
            let no_send = flags.next().unwrap_or(false);
            if flags.next().is_some() {
                return Err(Rich::custom(span, "Duplicate no_send in resource policy"));
            }
            Ok((null, release, no_send))
        });
    keyword(Token::ResourcePolicy)
        .ignore_then(generic_params())
        .then(spanned_ident())
        .then_ignore(operator(Token::Colon))
        .then(type_parser())
        .then(body.delimited_by(keyword(Token::LBrace), keyword(Token::RBrace)))
        .then_ignore(keyword(Token::Semicolon).or_not())
        .try_map(|(((generics, name), ty), (null, (release, arguments), no_send)), span| {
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
                resource: Some(TempResource { no_send, null, release, arguments: arguments.unwrap_or_default() }),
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
