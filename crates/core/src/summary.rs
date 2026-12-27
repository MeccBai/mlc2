//! Canonical source slots for function signatures. No syntax or symbol dependencies.
use crate::{CompileType, Lookup, Model};
/// (reference depth, canonical signature-local slot), ordered outermost first.
pub type Marks = Vec<(usize, u32)>;
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct SourceSummary {
    pub writes: Vec<(usize, usize)>,
    pub inputs: Vec<Marks>,
    pub output: Marks,
}
impl SourceSummary {
    pub fn new(inputs: impl Iterator<Item = Marks>, mut output: Marks) -> Self {
        let mut inputs: Vec<_> = inputs.collect();

        // Signature identity is independent of the user's choice of numbers.
        let mut ids = std::collections::HashMap::new();
        for (_, id) in inputs.iter_mut().flatten().chain(&mut output) {
            let next = ids.len() as u32;
            *id = *ids.entry(*id).or_insert(next);
        }
        while inputs.last().is_some_and(Vec::is_empty) {
            inputs.pop();
        }
        Self {
            inputs,
            output,
            writes: vec![],
        }
    }
    pub fn implicit(&self) -> bool {
        self.inputs.is_empty() && self.output.is_empty()
    }
    pub fn fits<M: Model>(
        &self,
        expected: &Self,
        params: impl Iterator<Item = Option<M::TypeIndex>>,
        result: Option<M::TypeIndex>,
        types: &(impl Lookup<M> + ?Sized),
    ) -> bool {
        if !self
            .writes
            .iter()
            .all(|edge| expected.writes.contains(edge))
        {
            return false;
        }
        if expected.implicit() || self == expected {
            return true;
        }
        if !result.is_some_and(|ty| carries::<M>(ty, types)) {
            return true;
        }
        if self.implicit() {
            let Some(&(_, slot)) = expected.output.iter().find(|m| m.0 == 0) else {
                return false;
            };
            return params.enumerate().all(|(i, t)| {
                t.is_some_and(|ty| !carries::<M>(ty, types))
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
    fn input(&self, i: usize, ty: String, numbered: bool) -> String {
        let mut text = match self.inputs.get(i) {
            None => ty,
            Some(paths) => decorate(paths, ty, numbered),
        };
        if !self.writes.is_empty() {
            text.push_str(&mlc_syntax::parser::out::func::suffix(
                &self.writes,
                i,
                numbered,
            ));
        }
        text
    }
    pub fn format_input(&self, i: usize, ty: String) -> String {
        self.input(i, ty, false)
    }
    pub fn format_output(&self, ty: String) -> String {
        decorate(&self.output, ty, false)
    }
    /// Show canonical slots without changing compact signature identities.
    pub fn numbered(&self, input: Option<usize>, ty: String) -> String {
        match input {
            Some(i) => self.input(i, ty, true),
            None => decorate(&self.output, ty, true),
        }
    }
}
fn decorate(paths: &Marks, mut text: String, numbered: bool) -> String {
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
        if slot == 0 && !numbered {
            text.insert(start, '\'');
        } else {
            text.insert_str(start, &format!("'{slot} "));
        }
    }
    text
}

pub fn carries<M: Model>(ty: M::TypeIndex, types: &(impl Lookup<M> + ?Sized)) -> bool {
    fn visit<M: Model>(
        ty: M::TypeIndex,
        types: &(impl Lookup<M> + ?Sized),
        active: &mut Vec<M::TypeIndex>,
    ) -> bool {
        if M::is_empty(ty) {
            return false;
        }
        match types.get_type(ty).unqualified(types) {
            CompileType::Ref(r) if r.ownership => {
                if active.contains(&ty) {
                    return false;
                }
                active.push(ty);
                let result = visit::<M>(r.base, types, active);
                active.pop();
                result
            }
            CompileType::Ref(_) => true,
            CompileType::Str | CompileType::Generic(_) => true,
            CompileType::List(l) => visit::<M>(l.element_type, types, active),
            CompileType::Unit(u) => M::unit(u).any_field(|t| visit::<M>(t, types, active)),
            _ => false,
        }
    }
    visit::<M>(ty, types, &mut Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_slots_track_reference_depth() {
        let s = SourceSummary::new(
            [vec![(0, 9), (1, 3)], vec![(0, 3)], vec![]].into_iter(),
            vec![(0, 3), (1, 9)],
        );
        assert_eq!(s.inputs, [vec![(0, 0), (1, 1)], vec![(0, 1)]]);
        assert_eq!(
            s.edges().collect::<Vec<_>>(),
            [(0, 0, 1), (0, 1, 0), (1, 0, 0)]
        );
        assert_eq!(s.format_input(0, "$mut $i32".into()), "'$mut '1 $i32");
        assert_eq!(s.format_output("$$i32".into()), "'1 $'$i32");
    }
}
