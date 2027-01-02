//! Inference from result annotations, call arguments, associated owners and fields.
use super::generics::{Bindings, Error, GenericContext, Inference};
use crate::{CompileType, DataType, Model};
use std::hash::Hash;

impl<M: Model<GenericIndex: Hash>, C: GenericContext<M> + ?Sized> Inference<'_, M, C> {
    fn bind(
        &mut self,
        expected: M::TypeIndex,
        actual: M::TypeIndex,
        bindings: &mut Bindings<M>,
    ) -> Result<(), Error<M>> {
        if M::is_empty(actual) {
            return Err(Error::ArgumentCount);
        }
        self.infer(expected, actual, bindings)
    }

    /// Check after the caller has filled any bindings guaranteed by its constraints.
    pub fn complete(
        &self,
        names: &[String],
        bindings: Bindings<M>,
    ) -> Result<Bindings<M>, Error<M>> {
        for name in names {
            if !bindings.contains_key(&self.parameters[name]) {
                return Err(Error::Missing(name.clone()));
            }
        }
        Ok(bindings)
    }

    /// Hints are optional. A partial mismatch must not leak into argument matching.
    pub fn result_bindings(&mut self, ret: M::TypeIndex, expected: M::TypeIndex) -> Bindings<M> {
        let mut hints = Bindings::<M>::new();
        if self.context.get_type(ret).is_generic(self.context)
            && self.infer(ret, expected, &mut hints).is_err()
        {
            hints.clear();
        }
        hints
    }

    fn integer(&self, ty: M::TypeIndex) -> bool {
        matches!(self.context.get_type(ty).unqualified(self.context),
            CompileType::Base(base) if base.data_type() == DataType::Integer)
    }

    pub fn call_bindings(
        &mut self,
        params: &[(M::TypeIndex, String)],
        has_receiver: bool,
        mut bindings: Bindings<M>,
        hints: Bindings<M>,
        mut values: impl ExactSizeIterator<Item = M::TypeIndex>,
    ) -> Result<Bindings<M>, Error<M>> {
        let pack = params
            .last()
            .and_then(|(t, _)| self.context.pack_parameter(*t));
        let variadic = pack.is_some() || params.last().is_some_and(|(_, name)| name == "...");
        let fixed = params.len() - usize::from(variadic);
        if values.len() < fixed || (!variadic && values.len() != fixed) {
            return Err(Error::ArgumentCount);
        }
        let expected = params[..fixed].iter().map(|(ty, _)| *ty);
        for (expected, actual) in expected.zip(values.by_ref()) {
            if has_receiver && bindings.len() == self.parameters.len() {
                break;
            }
            if M::is_empty(actual) && !has_receiver {
                return Err(Error::MissingType);
            }
            if !M::is_empty(actual) && self.integer(expected) && self.integer(actual) {
                continue;
            }
            self.bind(expected, actual, &mut bindings)?;
        }
        if let Some(id) = pack {
            let tail = values.collect::<Vec<_>>();
            if tail.iter().any(|&t| M::is_empty(t)) {
                return Err(Error::CannotInfer);
            }
            // A preceding function pointer fixes the formal types. The concrete
            // call checker validates the tail against them after specialization.
            bindings
                .entry(id)
                .or_insert_with(|| {
                    // Infer each value parameter like a standalone generic argument.
                    let types = tail.into_iter().map(|ty| self.context.mutable_type(ty)).collect();
                    self.context.intern_pack(types)
                });
        }
        for (key, ty) in hints {
            bindings.entry(key).or_insert(ty);
        }
        Ok(bindings)
    }

    pub fn associated_bindings(
        &mut self,
        expected_owner: M::TypeIndex,
        owner: M::TypeIndex,
        params: &[(M::TypeIndex, String)],
        values: impl Iterator<Item = M::TypeIndex>,
    ) -> Result<Bindings<M>, Error<M>> {
        let mut bindings = Bindings::<M>::new();
        self.bind(expected_owner, owner, &mut bindings)?;
        for ((expected, _), actual) in params.iter().zip(values) {
            if bindings.len() == self.parameters.len() {
                break;
            }
            self.bind(*expected, actual, &mut bindings)?;
        }
        Ok(bindings)
    }

    pub fn aggregate_bindings<S>(
        &mut self,
        members: impl Iterator<Item = M::TypeIndex>,
        values: impl Iterator<Item = (S, M::TypeIndex)>,
    ) -> Result<Bindings<M>, (S, Error<M>)> {
        let mut bindings = Bindings::<M>::new();
        for (member, (at, actual)) in members.zip(values) {
            if M::is_empty(actual) {
                return Err((at, Error::CannotInfer));
            }
            if self.context.get_type(member).is_generic(self.context) {
                self.bind(member, actual, &mut bindings)
                    .map_err(|e| (at, e))?;
            }
        }
        Ok(bindings)
    }
}
