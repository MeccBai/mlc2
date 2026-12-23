//! Structural type matching. Only pack interning needs mutable type storage.
use crate::{CompileType, Model, type_check};
use std::{collections::HashMap, hash::Hash};

pub type Bindings<M> = HashMap<<M as Model>::GenericIndex, <M as Model>::TypeIndex>;
pub type Parameters<M> = HashMap<String, <M as Model>::GenericIndex>;

/// Nominal declarations and pack metadata are owned by the caller.
pub trait GenericContext<M: Model>: super::Context<M> {
    fn pack_parameter(&self, ty: M::TypeIndex) -> Option<M::GenericIndex>;
    fn intern_pack(&mut self, types: Vec<M::TypeIndex>) -> M::TypeIndex;
    fn arguments<'a>(&self, unit: &'a M::UnitType) -> Option<&'a [M::TypeIndex]>;
    fn is_tuple(&self, unit: &M::UnitType) -> bool;
    fn same_template(&self, a: &M::UnitType, b: &M::UnitType) -> bool;
}

#[derive(Debug)]
pub enum Error<M: Model> {
    GenericCount,
    ArgumentCount,
    CannotInfer,
    MissingType,
    Missing(String),
    Conflict {
        parameter: M::GenericIndex,
        expected: M::TypeIndex,
        found: M::TypeIndex,
    },
    Mismatch {
        expected: M::TypeIndex,
        found: M::TypeIndex,
    },
}

pub struct Inference<'a, M: Model, C: ?Sized> {
    pub context: &'a mut C,
    pub parameters: &'a Parameters<M>,
}

fn pack_size(pattern: usize, actual: usize, packs: usize) -> Option<usize> {
    let extra = actual.checked_sub(pattern - packs)?;
    if packs == 0 {
        return (extra == 0).then_some(0);
    }
    extra.is_multiple_of(packs).then_some(extra / packs)
}

impl<M: Model<GenericIndex: Hash>, C: GenericContext<M> + ?Sized> Inference<'_, M, C> {
    pub fn sequence(
        &mut self,
        pattern: &[M::TypeIndex],
        actual: &[M::TypeIndex],
        bindings: &mut Bindings<M>,
    ) -> Result<(), Error<M>> {
        let packs = pattern
            .iter()
            .filter(|&&t| self.context.pack_parameter(t).is_some())
            .count();
        let width = pack_size(pattern.len(), actual.len(), packs).ok_or(Error::GenericCount)?;
        let mut at = 0;
        for &t in pattern {
            let ty = if self.context.pack_parameter(t).is_some() {
                let end = at + width;
                let bound = self.context.intern_pack(actual[at..end].to_vec());
                at = end;
                bound
            } else {
                at += 1;
                actual[at - 1]
            };
            self.infer(t, ty, bindings)?;
        }
        Ok(())
    }

    pub fn infer(
        &mut self,
        expected: M::TypeIndex,
        found: M::TypeIndex,
        bindings: &mut Bindings<M>,
    ) -> Result<(), Error<M>> {
        let types = &*self.context;
        let target = types.get_type(expected).unqualified(types).clone();
        let actual = types.get_type(found).unqualified(types).clone();
        match (target, actual) {
            (CompileType::Generic(index), _) if self.parameters.values().any(|&v| v == index) => {
                let found = self.context.mutable_type(found);
                if let Some(&previous) = bindings.get(&index) {
                    if !type_check::<M>(previous, false, found, self.context) {
                        return Err(Error::Conflict {
                            parameter: index,
                            expected: previous,
                            found,
                        });
                    }
                } else {
                    bindings.insert(index, found);
                }
                Ok(())
            }
            (CompileType::Ref(a), CompileType::Ref(b))
                if (!a.ownership || b.ownership)
                    && a.level == b.level
                    && (!a.mut_base || b.mut_base) =>
            {
                self.infer(a.base, b.base, bindings)
            }
            (CompileType::List(a), CompileType::List(b)) if a.length == b.length => {
                self.infer(a.element_type, b.element_type, bindings)
            }
            (CompileType::Function(a), CompileType::Function(b))
                if (a.params.len() == b.params.len()
                    || a.params.iter().any(|&t| types.pack_parameter(t).is_some()))
                    && a.c_abi == b.c_abi
                    && a.variadic == b.variadic
                    && b.contract.as_ref().fits::<M>(
                        a.contract.as_ref(),
                        b.params.iter().copied().map(Some),
                        b.returns,
                        types,
                    )
                    && a.returns.is_some() == b.returns.is_some() =>
            {
                self.sequence(&a.params, &b.params, bindings)?;
                if let Some((expected, found)) = a.returns.zip(b.returns) {
                    self.infer(expected, found, bindings)?;
                }
                Ok(())
            }
            (CompileType::Unit(a), CompileType::Unit(b))
                if types.arguments(&a).is_some()
                    && (types.arguments(&b).is_some()
                        || (types.is_tuple(&a) && types.is_tuple(&b))) =>
            {
                if !(types.is_tuple(&a) && types.is_tuple(&b)) && !types.same_template(&a, &b) {
                    return Err(Error::Mismatch { expected, found });
                }
                self.sequence(
                    types.arguments(&a).unwrap(),
                    types.arguments(&b).unwrap_or_default(),
                    bindings,
                )
            }
            _ if type_check::<M>(expected, false, found, types) => Ok(()),
            _ => Err(Error::Mismatch { expected, found }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::pack_size;
    #[test]
    fn repeated_packs_must_split_the_tail_evenly() {
        assert_eq!(pack_size(3, 5, 2), Some(2));
        assert_eq!(pack_size(3, 1, 2), Some(0));
        assert_eq!(pack_size(3, 2, 2), None);
        assert_eq!(pack_size(3, 0, 2), None);
        assert_eq!(pack_size(2, 2, 0), Some(0));
        assert_eq!(pack_size(2, 3, 0), None);
    }
}
