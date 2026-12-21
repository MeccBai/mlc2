//! Signature-local reference slots. Unmarked signatures relate every input to every output.
use super::{
    TypeIndex,
    types::{CompileType, TypeLookup},
};
use crate::parser::out::{TempParam, TempType};
use serde::{Deserialize, Serialize};

/// (reference depth, canonical signature-local slot), ordered outermost first.
pub type Marks = Vec<(usize, u32)>;
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Contract {
    pub inputs: Vec<Marks>,
    pub output: Marks,
}
impl Contract {
    pub fn new<'a>(params: impl Iterator<Item = &'a TempType>, ret: Option<&TempType>) -> Self {
        Self::build(params.map(TempType::slot_marks), ret)
    }
    pub fn signature(
        params: &[TempParam],
        ret: Option<&TempType>,
        receiver: Option<Option<u32>>,
    ) -> Self {
        Self::build(
            receiver
                .into_iter()
                .map(|slot| slot.into_iter().map(|id| (0, id)).collect())
                .chain(
                    params
                        .iter()
                        .map(|p| p.ty.as_ref().map(|t| t.0.slot_marks()).unwrap_or_default()),
                ),
            ret,
        )
    }
    fn build(inputs: impl Iterator<Item = Marks>, ret: Option<&TempType>) -> Self {
        let mut inputs: Vec<_> = inputs.collect();
        let mut output = ret.map(TempType::slot_marks).unwrap_or_default();
        // Signature identity is independent of the user's choice of numbers.
        let mut ids = std::collections::HashMap::new();
        for (_, id) in inputs.iter_mut().flatten().chain(&mut output) {
            let next = ids.len() as u32;
            *id = *ids.entry(*id).or_insert(next);
        }
        while inputs.last().is_some_and(Vec::is_empty) {
            inputs.pop();
        }
        Self { inputs, output }
    }
    pub fn implicit(&self) -> bool {
        self.inputs.is_empty() && self.output.is_empty()
    }
    pub fn fits(
        &self,
        expected: &Self,
        params: impl Iterator<Item = Option<TypeIndex>>,
        result: Option<TypeIndex>,
        types: &(impl TypeLookup + ?Sized),
    ) -> bool {
        if expected.implicit() || self == expected {
            return true;
        }
        if !result.is_some_and(|ty| carries(ty, types)) {
            return true;
        }
        if self.implicit() {
            let Some(&(_, slot)) = expected.output.iter().find(|m| m.0 == 0) else {
                return false;
            };
            return params.enumerate().all(|(i, t)| {
                t.is_some_and(|ty| !carries(ty, types))
                    || expected
                        .inputs
                        .get(i)
                        .is_some_and(|m| m.contains(&(0, slot)))
            });
        }
        // Compare edges, not the two endpoint sets: swapped slots must fail.
        self.edges().all(|edge| expected.edges().any(|e| e == edge))
    }
    pub fn edges(&self) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
        self.inputs.iter().enumerate().flat_map(move |(i, marks)| {
            marks.iter().flat_map(move |&(input, slot)| {
                self.output
                    .iter()
                    .filter_map(move |&(output, id)| (slot == id).then_some((i, input, output)))
            })
        })
    }
    pub fn format_input(&self, i: usize, ty: String) -> String {
        match self.inputs.get(i) {
            None => ty,
            Some(paths) => decorate(paths, ty),
        }
    }
    pub fn format_output(&self, ty: String) -> String {
        decorate(&self.output, ty)
    }
}
fn decorate(paths: &Marks, mut text: String) -> String {
    for &(depth, slot) in paths.iter().rev() {
        let mut start = 0;
        for _ in 0..depth {
            let Some(i) = text[start..].find('$') else {
                break;
            };
            start += i + 1;
            if text[start..].starts_with("mut ") {
                start += 4;
            }
        }
        text.insert_str(start, &TempType::slot_prefix(slot));
    }
    text
}

/// Whether values of this type can carry borrowed storage.
pub fn carries(ty: TypeIndex, types: &(impl TypeLookup + ?Sized)) -> bool {
    if ty.is_empty() {
        return false;
    }
    match types.get_type(ty).unqualified(types) {
        CompileType::Ref(r) => !r.ownership,
        CompileType::Str | CompileType::Generic(_) => true,
        CompileType::List(l) => carries(l.element_type, types),
        CompileType::Unit(u) => u.variant.as_ref().map_or_else(
            || u.members.iter().any(|m| carries(m.member_type, types)),
            |v| v.candidates.iter().any(|t| carries(*t, types)),
        ),
        _ => false,
    }
}
