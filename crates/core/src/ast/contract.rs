//! Anonymous return lifetime. Unmarked signatures relate every input to every output.
use super::{
    TypeIndex,
    types::{CompileType, TypeLookup},
};
use crate::parser::out::{TempParam, TempType};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Step {
    Inner,
    Element,
    Arg(usize),
}
pub type Marks = Vec<Vec<Step>>;
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Contract {
    pub inputs: Vec<Marks>,
    pub output: Marks,
}
fn marks(t: &TempType) -> Marks {
    use TempType::*;
    let child = |ty: &TempType, step: Step| {
        marks(ty).into_iter().map(move |mut p| {
            p.insert(0, step.clone());
            p
        })
    };
    match t {
        Associated(t) => {
            let mut m = marks(&t.0);
            m.push(vec![]);
            m
        }
        Reference { inner, .. } | Resource { inner } => child(&inner.0, Step::Inner).collect(),
        Array { element, .. } | MetaArray { element, .. } => {
            child(&element.0, Step::Element).collect()
        }
        Generic { args, .. } => args
            .iter()
            .enumerate()
            .flat_map(|(i, t)| child(&t.0, Step::Arg(i)))
            .collect(),
        // A function pointer introduces a separate lifetime scope.
        _ => vec![],
    }
}
impl Contract {
    pub fn new<'a>(params: impl Iterator<Item = &'a TempType>, ret: Option<&TempType>) -> Self {
        Self::build(params.map(marks), ret)
    }
    pub fn signature(params: &[TempParam], ret: Option<&TempType>, receiver: Option<bool>) -> Self {
        Self::build(
            receiver
                .into_iter()
                .map(|marked| if marked { vec![vec![]] } else { vec![] })
                .chain(
                    params
                        .iter()
                        .map(|p| p.ty.as_ref().map(|t| marks(&t.0)).unwrap_or_default()),
                ),
            ret,
        )
    }
    fn build(inputs: impl Iterator<Item = Marks>, ret: Option<&TempType>) -> Self {
        let mut inputs: Vec<_> = inputs.collect();
        let output = ret.map(marks).unwrap_or_default();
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
            let all = |marks: &Marks| marks.iter().any(Vec::is_empty);
            return all(&expected.output)
                && params.enumerate().all(|(i, t)| {
                    t.is_some_and(|ty| !carries(ty, types))
                        || expected.inputs.get(i).is_some_and(all)
                });
        }
        if self.inputs.is_empty() || self.output.is_empty() {
            return true;
        }
        let subset = |a: &Marks, b: &Marks| a.iter().all(|p| b.contains(p));
        subset(&self.output, &expected.output)
            && self.inputs.iter().enumerate().all(|(i, m)| {
                m.is_empty() || expected.inputs.get(i).is_some_and(|other| subset(m, other))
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
    let mut positions = vec![];
    for path in paths {
        let mut start = 0;
        for step in path {
            let s = &text[start..];
            start += match step {
                Step::Inner => s.find('$').or_else(|| s.find('<')).map_or(0, |i| i + 1),
                Step::Element => s.find('[').map_or(0, |i| i + 1),
                Step::Arg(n) => {
                    let mut depth = 0;
                    let mut index = 0;
                    let mut offset = 0;
                    for (i, c) in s.char_indices() {
                        match c {
                            '<' | '[' | '(' => depth += 1,
                            '>' | ']' | ')' => depth -= 1,
                            ',' if depth == 1 => index += 1,
                            _ => continue,
                        }
                        if depth == 1 && index == *n {
                            offset = i + 1;
                            break;
                        }
                    }
                    offset
                }
            };
            start += text[start..].len() - text[start..].trim_start().len();
        }
        positions.push(start);
    }
    positions.sort_unstable();
    for i in positions.into_iter().rev() {
        text.insert(i, '\'');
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
