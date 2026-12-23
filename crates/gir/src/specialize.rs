use std::{collections::HashMap, hash::Hash};

/// Interpret type slots once per signature. In particular, repeated references
/// to a projected type share the same result. A projection may resolve to void.
pub fn signature<T: Copy + Eq + Hash>(
    parameters: &mut [(T, String)],
    returns: &mut Option<T>,
    mut substitute: impl FnMut(T) -> Option<T>,
    empty: impl Fn(T) -> bool,
) -> Option<()> {
    let mut slots = HashMap::new();
    let mut resolve = |ty| {
        if let Some(&resolved) = slots.get(&ty) {
            return Some(resolved);
        }
        let resolved = substitute(ty)?;
        slots.insert(ty, resolved);
        Some(resolved)
    };
    for (ty, _) in parameters {
        *ty = resolve(*ty)?;
    }
    if let Some(ty) = *returns {
        let resolved = resolve(ty)?;
        *returns = (!empty(resolved)).then_some(resolved);
    }
    Some(())
}

#[test]
fn projections_share_a_slot_and_void_disappears() {
    let mut params = [(1, "a".into()), (1, "b".into())];
    let mut result = Some(1);
    let mut calls = 0;
    signature(
        &mut params,
        &mut result,
        |_| {
            calls += 1;
            Some(9)
        },
        |t| t == 0,
    )
    .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(result, Some(9));
    assert_eq!([params[0].0, params[1].0], [9, 9]);
    signature(&mut [], &mut result, |_| Some(0), |t| t == 0).unwrap();
    assert_eq!(result, None);
}
