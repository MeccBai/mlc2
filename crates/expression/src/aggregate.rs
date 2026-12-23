//! Aggregate shape, field preparation and direct union injection.
use mlc_elir::{ElirError, Model, OperandInput, OperandSource};
use mlc_syntax::parser::out::{Span, TempCallee, TempExpr, TempType};

pub fn fields<T: Copy>(
    members: &[mlc_core::UnitMember<T>],
    inside_owner: impl FnOnce() -> bool,
) -> Result<Vec<T>, &str> {
    if let Some(member) = members.iter().find(|m| !m.public)
        && !inside_owner()
    {
        return Err(&member.name);
    }
    Ok(members.iter().map(|m| m.member_type).collect())
}

pub enum ArrayFill {
    Complete,
    ZeroFill,
    MissingPointer,
    TooMany,
}
pub fn array_fill(
    length: usize,
    supplied: usize,
    contains_pointer: impl FnOnce() -> bool,
) -> ArrayFill {
    use std::cmp::Ordering::*;
    match supplied.cmp(&length) {
        Greater => ArrayFill::TooMany,
        Equal => ArrayFill::Complete,
        Less if contains_pointer() => ArrayFill::MissingPointer,
        Less => ArrayFill::ZeroFill,
    }
}

/// Preserve source order and keep an aggregate constant only when every child is constant.
pub fn construct<M: Model, V, C>(
    owner: M::TypeIndex,
    structure: bool,
    fields: Vec<M::TypeIndex>,
    children: Vec<(Span, V)>,
    span: Span,
    mut prepare: impl FnMut(V, M::TypeIndex, Span) -> Result<(OperandInput<M>, Option<C>), ElirError>,
) -> Result<(OperandSource<M>, Option<Vec<C>>), ElirError> {
    assert_eq!(fields.len(), children.len(), "checked field count");
    let mut values = Vec::with_capacity(fields.len());
    let mut constants = Some(Vec::with_capacity(fields.len()));
    for ((at, child), field) in children.into_iter().zip(fields) {
        let (value, constant) = prepare(child, field, at)?;
        values.push(value);
        match constant {
            Some(c) => {
                if let Some(list) = &mut constants {
                    list.push(c);
                }
            }
            None => constants = None,
        }
    }
    Ok((
        OperandSource::Aggregate {
            owner,
            structure,
            values,
            span,
        },
        constants,
    ))
}

/// Narrow by the written constructor, without instantiating alternatives.
pub fn constructor(expr: &TempExpr) -> Option<String> {
    let segments = match expr {
        TempExpr::Group(inner) => return constructor(&inner.0),
        TempExpr::Init {
            target: Some((TempType::Path(path), _)),
            ..
        } => path.segments.as_slice(),
        TempExpr::Call {
            callee: TempCallee::Expr(callee),
            ..
        } => {
            let TempExpr::Path(path) = &callee.0 else {
                return None;
            };
            path.segments.split_last()?.1
        }
        _ => return None,
    };
    if segments.is_empty() {
        return None;
    }

    Some(segments.join("::"))
}

/// Compare direct members only, without numeric promotion, reference weakening or recursive injection.
pub fn candidate<T: Copy>(candidates: &[T], exact: impl Fn(T) -> bool) -> Option<(usize, T)> {
    candidates
        .iter()
        .copied()
        .enumerate()
        .find(|(_, ty)| exact(*ty))
}

pub fn union_child<V>(mut children: Vec<V>, empty: impl Fn(&V) -> bool) -> Result<V, &'static str> {
    if children.len() != 1 {
        return Err("Union construction requires exactly one candidate value");
    }
    let child = children.pop().unwrap();
    if empty(&child) {
        return Err("Union construction requires a candidate value");
    }
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_fields_require_the_owner() {
        let fields = [mlc_core::UnitMember {
            name: "handle".into(),
            member_type: 1,
            public: false,
        }];
        assert_eq!(super::fields(&fields, || false), Err("handle"));
        assert_eq!(super::fields(&fields, || true), Ok(vec![1]));
    }

    #[test]
    fn pointer_elements_must_not_be_zero_filled() {
        assert!(matches!(
            array_fill(2, 1, || true),
            ArrayFill::MissingPointer
        ));
        assert!(matches!(array_fill(2, 1, || false), ArrayFill::ZeroFill));
        assert!(matches!(
            array_fill(2, 2, || unreachable!()),
            ArrayFill::Complete
        ));
    }
}
