use super::out::Span;
use super::{
    ParseExtra, TypeExpr,
    split::{group, slot},
};
use crate::lexer::{TokenPack, token::Token};
use chumsky::{input::ValueInput, prelude::*};
use std::collections::BTreeMap;

pub(super) type Writes = Vec<(usize, usize)>;
#[derive(Clone, Copy)]
pub(super) enum Mark {
    Source(u32),
    Target(u32),
}

pub(super) fn suffix<'a, I>() -> impl Parser<'a, I, Option<(Mark, Span)>, ParseExtra<'a>> + Clone
where
    I: ValueInput<'a, Token = TokenPack, Span = Span>,
{
    group(Token::Multi)
        .map(Mark::Target)
        .or(slot().map(Mark::Source))
        .map_with(|m, e| (m, e.span()))
        .or_not()
}

pub(super) fn writable(ty: &TypeExpr) -> bool {
    match ty {
        TypeExpr::Associated(_, inner) => writable(&inner.0),
        TypeExpr::Reference { mutable: true, .. } => true,
        _ => false,
    }
}

pub(super) fn routes<'a>(
    params: impl Iterator<Item = (Option<(Mark, Span)>, bool)>,
) -> Result<Writes, Rich<'a, TokenPack, Span>> {
    let mut groups = BTreeMap::new();
    for (i, (mark, mutable)) in params.enumerate() {
        let Some((mark, span)) = mark else { continue };
        let (Mark::Source(id) | Mark::Target(id)) = mark;
        let (target, sources, at) = groups.entry(id).or_insert((None, Vec::new(), span));
        match mark {
            Mark::Source(_) => sources.push(i),
            Mark::Target(_) => {
                if !mutable {
                    return Err(Rich::custom(
                        span,
                        "A write target must be a mutable reference",
                    ));
                }
                if target.replace(i).is_some() {
                    return Err(Rich::custom(
                        span,
                        "A write group must have exactly one target",
                    ));
                }
                *at = span;
            }
        }
    }
    let mut writes = vec![];
    for (target, sources, at) in groups.into_values() {
        let Some(target) = target else {
            return Err(Rich::custom(at, "Missing write target for this group"));
        };
        if sources.is_empty() {
            return Err(Rich::custom(at, "Missing write source for this group"));
        }
        writes.extend(sources.into_iter().map(|i| (i, target)));
    }
    writes.sort_unstable();
    Ok(writes)
}
