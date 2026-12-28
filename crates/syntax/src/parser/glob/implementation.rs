//! An impl supplies the owner to each independent interface declaration.
use super::*;

pub(super) fn parser<'tokens, I>()
-> impl Parser<'tokens, I, Vec<DocumentedItem>, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let owner = super::super::func::interface_owner();
    let method = attributes()
        .then(visibility())
        .then(
            super::super::macros::binding(true)
                .map(TempGlobalStmt::MacroBinding)
                .or(interface_parser().map(TempGlobalStmt::Interface)),
        )
        .map_with(|((attrs, visibility), mut item), extra| {
            let (conditions, attributes): (Vec<_>, Vec<_>) =
                attrs.into_iter().partition(|a| target_attribute(a));
            let symbol = symbol(&mut item);
            symbol.visibility = visibility;
            symbol.attributes = attributes;
            (conditions, (item, extra.span()))
        });
    let member = super::super::documentation::parser()
        .or_not()
        .then(method)
        .map_with(|(doc, (conditions, item)), extra| {
            let lifted = std::mem::take(&mut **extra.state());
            (doc, conditions, item, lifted)
        });
    keyword(Token::Impl)
        .ignore_then(owner)
        .then(
            member
                .repeated()
                .collect::<Vec<_>>()
                .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace)),
        )
        .map(|((path, args), members)| {
            let mut items = Vec::with_capacity(members.len());
            for (doc, conditions, (mut item, span), lifted) in members {
                let symbol = symbol(&mut item);
                symbol.owner = Some(path.clone());
                symbol.owner_args = args.clone();
                items.extend(lifted.into_iter().map(|f| (None, (conditions.clone(), f))));
                items.push((doc, (conditions, (item, span))));
            }
            items
        })
        .boxed()
}

fn symbol(item: &mut TempGlobalStmt) -> &mut super::super::out::TempInterfaceSymbol {
    match item {
        TempGlobalStmt::Interface(f) => &mut f.symbol,
        TempGlobalStmt::MacroBinding(b) => &mut b.symbol,
        _ => unreachable!(),
    }
}
