//! Bridge between GIR capability proofs and the compiler's lexical scopes.
use super::*;
use mlc_gir::{
    capability::Proof,
    solver::{self, Environment},
};
use std::collections::HashSet;
pub(crate) type Summary = mlc_gir::capability::Summary<GenericIndex>;
pub(crate) type Method = mlc_gir::capability::Method<GenericIndex>;

pub(crate) fn summary(c: &Config, s: &mut dyn Resolution, id: GenericIndex) -> Checked<Summary> {
    solver::summary(&mut Scope { c, s }, id)
}
struct Scope<'a> {
    c: &'a Config,
    s: &'a mut dyn Resolution,
}
impl Environment<GenericIndex> for Scope<'_> {
    fn declaration(&self, id: GenericIndex) -> &constraints::Declaration {
        constraints::declaration(id, self.s)
    }
    fn predicate(&self, path: &TempPath) -> Option<&'static str> {
        constraints::predicate(self.c, path, self.s)
    }
    fn in_scope(
        &mut self,
        id: GenericIndex,
        args: Vec<String>,
        active: &mut HashSet<GenericIndex>,
    ) -> Checked<Proof<GenericIndex>> {
        mlc_syntax::stack::instantiation(self.c.current_file());
        scoped(self.c, self.s, id, |c, s, def| {
            let variadic = constraints::declaration(id, s).variadic;
            solver::bind(&mut Scope { c, s }, id, def, variadic, args, active)
        })
    }
    fn find(&self, path: &TempPath) -> Option<GenericIndex> {
        constraints::find(self.c, path, self.s)
    }
}
