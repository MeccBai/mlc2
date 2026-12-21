//! Compile the single lifetime group to parameter/field projections, never inspecting a callee body.
use super::*;
use mlc_core::ast::contract::{Contract, Step};
use mlc_core::ast::types::UnitType;

#[derive(Clone, Default)]
struct Slot {
    depth: usize,
    path: Vec<SourceStep>,
}

fn members(unit: &UnitType) -> Vec<(Option<usize>, TypeIndex)> {
    match &unit.variant {
        Some(u) => u.candidates.iter().map(|t| (None, *t)).collect(),
        None => unit
            .members
            .iter()
            .enumerate()
            .map(|(i, m)| (Some(i), m.member_type))
            .collect(),
    }
}

// Find each occurrence of an argument in the declaration, even when two
// arguments have the same concrete type or the fields are reordered.
fn occurrences(
    ty: TypeIndex,
    key: mlc_core::ast::GenericIndex,
    s: &dyn TypeLookup,
) -> Vec<Vec<Step>> {
    if ty.is_empty() {
        return vec![];
    }
    let mut paths = vec![];
    let mut visit = |child, step: Step| {
        for mut path in occurrences(child, key, s) {
            path.insert(0, step.clone());
            paths.push(path);
        }
    };
    match s.get_type(ty).unqualified(s) {
        CompileType::Generic(k) if *k == key => return vec![vec![]],
        CompileType::Ref(r) => visit(r.base, Step::Inner),
        CompileType::List(l) => visit(l.element_type, Step::Element),
        CompileType::Unit(u) => {
            if let Some(a) = &u.application {
                for (i, t) in a.arguments.iter().enumerate() {
                    visit(*t, Step::Arg(i));
                }
            }
        }
        _ => {}
    }
    paths
}

fn slots(ty: TypeIndex, steps: &[Step], slot: Slot, s: &dyn TypeLookup, out: &mut Vec<Slot>) {
    if ty.is_empty() {
        return;
    }
    let Some((head, tail)) = steps.split_first() else {
        if expr::carries(ty, s) {
            out.push(slot);
        }
        return;
    };
    match (head, s.get_type(ty).unqualified(s)) {
        (Step::Element, CompileType::List(l)) => {
            let mut slot = slot;
            slot.path.push(SourceStep::Index(None));
            slots(l.element_type, tail, slot, s, out);
        }
        (Step::Inner, CompileType::Ref(r)) => {
            let mut slot = slot;
            let count = 1 + tail
                .iter()
                .take_while(|step| **step == Step::Inner)
                .count()
                .min(r.level - 1);
            slot.depth += count;
            if count < r.level {
                out.push(slot);
            } else {
                slots(r.base, &tail[count - 1..], slot, s, out);
            }
        }
        (Step::Arg(i), CompileType::Unit(u)) => {
            let Some(app) = &u.application else { return };
            let Some(template) = s.template(app.template) else {
                return;
            };
            let Some(name) = template.generics.get(*i) else {
                return;
            };
            let key = template.generic_map[name];
            for ((field, symbolic), (_, actual)) in members(template).into_iter().zip(members(u)) {
                for mut path in occurrences(symbolic, key, s) {
                    let mut slot = slot.clone();
                    if let Some(i) = field {
                        slot.path.push(SourceStep::Field(i));
                    }
                    path.extend_from_slice(tail);
                    slots(actual, &path, slot, s, out);
                }
            }
        }
        _ => {}
    }
}
pub(super) fn routes(
    c: &Contract,
    params: impl Iterator<Item = TypeIndex>,
    ret: Option<TypeIndex>,
    s: &dyn TypeLookup,
) -> Vec<ReturnSource> {
    let mut routes = vec![];
    let Some(ret) = ret else {
        return routes;
    };
    let mut outputs = vec![];
    for mark in &c.output {
        slots(ret, mark, Slot::default(), s, &mut outputs);
    }
    if outputs.is_empty() {
        return routes;
    }
    for (i, (ty, marks)) in params.zip(&c.inputs).enumerate() {
        let mut inputs = vec![];
        for mark in marks {
            slots(ty, mark, Slot::default(), s, &mut inputs);
        }
        for input in inputs {
            let origin = if input.depth > 0 {
                ReturnOrigin::Stored(i, input.depth)
            } else {
                ReturnOrigin::Direct(i)
            };
            for output in &outputs {
                routes.push(ReturnSource {
                    origin,
                    input: input.path.clone(),
                    output: output.path.clone(),
                    output_depth: output.depth,
                });
            }
        }
    }
    routes
}
fn covered(by: &[SourceStep], actual: &[SourceStep]) -> bool {
    by.len() <= actual.len()
        && by.iter().zip(actual).all(|(a, b)| {
            a == b || matches!((a, b), (SourceStep::Index(None), SourceStep::Index(_)))
        })
}
pub(super) fn permits(routes: &[ReturnSource], actual: &ReturnSource) -> bool {
    routes.iter().any(|r| {
        r.origin == actual.origin
            && r.output_depth == actual.output_depth
            && covered(&r.input, &actual.input)
            && covered(&r.output, &actual.output)
    })
}
