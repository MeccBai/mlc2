//! Compile a signature's slot edges without inspecting the callee body.
use super::*;
use mlc_semantic::ast::contract::Contract;

// A compressed $T may also end in a distinct qualified reference type.
pub(super) fn stored_depth(mut ty: TypeIndex, s: &dyn TypeLookup) -> usize {
    let mut depth = 0;
    while !ty.is_empty() {
        let CompileType::Ref(r) = s.get_type(ty).unqualified(s) else {
            break;
        };
        if r.ownership {
            break;
        }
        depth += r.level;
        if !carries(r.base, s) {
            return depth - 1;
        }
        ty = r.base;
    }
    depth
}

fn carries_at(mut ty: TypeIndex, mut depth: usize, s: &dyn TypeLookup) -> bool {
    while depth > 0 && !ty.is_empty() {
        let CompileType::Ref(r) = s.get_type(ty).unqualified(s) else {
            return false;
        };
        if depth < r.level {
            return true;
        }
        depth -= r.level;
        ty = r.base;
    }
    !ty.is_empty() && expr::carries(ty, s)
}

pub(super) fn routes(
    c: &Contract,
    params: impl Iterator<Item = TypeIndex>,
    ret: Option<TypeIndex>,
    s: &dyn TypeLookup,
) -> Vec<ReturnSource> {
    let Some(ret) = ret else { return vec![] };
    let params = params.collect::<Vec<_>>();
    c.edges()
        .filter_map(|(i, depth, output_depth)| {
            if !carries_at(*params.get(i)?, depth, s) || !carries_at(ret, output_depth, s) {
                return None;
            }
            Some(ReturnSource {
                origin: if depth == 0 {
                    ReturnOrigin::Direct(i)
                } else {
                    ReturnOrigin::Stored(i, depth)
                },
                input: vec![],
                output: vec![],
                output_depth,
            })
        })
        .collect()
}

pub(super) fn permits(routes: &[ReturnSource], actual: &ReturnSource) -> bool {
    routes
        .iter()
        .any(|r| r.origin == actual.origin && r.output_depth == actual.output_depth)
}
