//! GIR definition-time control flow. Type inference visits each expression once.
//! Ownership edges are independent of visitation order and concrete destructors.
use super::*;
use mlc_gir::{Operand, Operation, Region, Target};
mod graph;
mod lower;
#[cfg(test)]
mod tests;
use graph::{Event, Graph, Place};

#[derive(Default)]
pub(super) struct Flow {
    graph: Graph,
    names: Vec<String>,
    bindings: HashMap<String, usize>,
    slots: HashMap<usize, String>,
    scopes: Vec<(Vec<usize>, Option<usize>)>,
    exits: Vec<Option<usize>>,
    loops: Vec<LoopEdges>,
}

#[derive(Default)]
struct LoopEdges {
    breaks: Vec<Option<usize>>,
    continues: Vec<Option<usize>>,
}

impl Verifier<'_> {
    pub(super) fn declare(&mut self, name: &str, ty: Ty) {
        self.state.locals.insert(name.into(), ty);
        let slot = self.flow.names.len();
        self.flow.names.push(name.into());
        self.flow.bindings.insert(name.into(), slot);
        self.flow.graph.emit(Event::Initialize(Place::root(slot)));
    }

    fn place(&self, expr: &TempExpr) -> Option<Place> {
        match expr {
            TempExpr::Path(path) if path.segments.len() == 1 => self
                .flow
                .bindings
                .get(&path.segments[0])
                .copied()
                .map(Place::root),
            TempExpr::Group(inner) => self.place(&inner.0),
            TempExpr::Member {
                base,
                name,
                indirect: false,
                ..
            } => {
                let mut place = self.place(&base.0)?;
                place.fields.push(name.clone());
                Some(place)
            }
            _ => None,
        }
    }

    fn record(&mut self, place: Place, ty: Ty, consume: bool, span: Span) {
        // Concrete move/borrow rules remain the securer's responsibility.
        let consume = consume
            && ty.is_some_and(|t| !t.is_empty() && t.is_generic(self.s) && !self.copyable(t));
        self.flow.graph.emit(Event::Read {
            place,
            consume,
            span,
        });
    }

    pub(super) fn access(&mut self, name: &str, consume: bool, span: Span) -> Ty {
        let ty = self.state.locals.get(name).copied().flatten();
        if let Some(&slot) = self.flow.bindings.get(name) {
            self.record(Place::root(slot), ty, consume, span);
        }
        ty
    }

    pub(super) fn field_access(&mut self, expr: &Spanned<TempExpr>, ty: Ty, consume: bool) {
        if let TempExpr::Member { base, .. } = &expr.0
            && let Some(place) = self.place(&expr.0)
        {
            self.flow.graph.project(base.1, &place);
            self.record(place, ty, consume, expr.1);
        }
    }

    pub(super) fn finish_flow(&mut self) {
        for (place, span) in self.flow.graph.conflicts() {
            let mut name = self.flow.names[place.slot].clone();
            for field in place.fields {
                name.push('.');
                name.push_str(&field);
            }
            self.error(
                span,
                format!("Repeated use of moved `{name}` requires a Copy constraint"),
            );
        }
    }

    fn operand(&mut self, value: &Operand, consume: bool) -> Ty {
        match value {
            Operand::Read { slot, span } => {
                let name = self
                    .params
                    .get(*slot)
                    .or_else(|| self.flow.slots.get(slot))?
                    .clone();
                self.access(&name, consume, *span)
            }
            Operand::Resolve(expr) => self.expr(expr, consume),
        }
    }
    fn variable(&mut self, var: &TempVar) {
        let actual = self.expr(&var.initializer, true);
        let declared = var.ty.as_ref().and_then(|raw| {
            // Inferred resource policies and const lengths need concrete initializer data.
            if matches!(
                raw.0,
                TempType::InferredResource | TempType::MetaArray { .. }
            ) {
                return actual;
            }
            let t = if matches!(
                raw.0,
                TempType::Path(_)
                    | TempType::Reference { .. }
                    | TempType::Projection(..)
                    | TempType::Array { .. }
                    | TempType::Function { .. }
            ) {
                crate::ast::types::resolve_type_with_bindings(
                    self.c,
                    raw.clone(),
                    self.s,
                    &self.types,
                )?
            } else {
                self.resolve(&raw.0)?
            };
            self.check_projection(t, raw.1, &mut HashSet::new());
            Some(t)
        });
        self.compatible(declared, actual, var.initializer.1);
        self.local(
            &var.name,
            if var.ty.is_some() { declared } else { actual },
            var.name_span,
        );
    }

    fn local(&mut self, name: &str, ty: Ty, span: Span) {
        if self.state.locals.contains_key(name) || self.types.contains_key(name) {
            use crate::diagnostic::error::{CompileError, IllegalUseError};
            self.c.submit_error(
                CompileError::IllegalUse(IllegalUseError::DuplicateVariable { name: name.into() }),
                span,
            );
            return;
        }
        let slot = self.flow.names.len();
        self.declare(name, ty);
        if let Some((introduced, _)) = self.flow.scopes.last_mut() {
            introduced.push(slot);
        }
    }

    fn begin(&mut self, region: Region) {
        self.flow.scopes.push((Vec::new(), self.flow.graph.tail));
        if matches!(region, Region::Loop) {
            self.flow.loops.push(LoopEdges::default());
        }
    }
    fn end(&mut self) -> Option<usize> {
        let (introduced, parent) = self.flow.scopes.pop().unwrap();
        for slot in introduced {
            let name = &self.flow.names[slot];
            self.state.locals.remove(name);
            self.flow.bindings.remove(name);
        }
        std::mem::replace(&mut self.flow.graph.tail, parent)
    }
    fn end_loop(&mut self, start: usize, exit: Option<usize>) {
        let LoopEdges { breaks, continues } = self.flow.loops.pop().unwrap();
        for back in continues.into_iter().chain([exit]).flatten() {
            self.flow.graph.edge(back, start);
        }
        self.flow
            .graph
            .join(breaks.into_iter().chain([self.flow.graph.tail]));
    }
}

impl Target for Verifier<'_> {
    type Condition = usize;
    type Statement = ();

    fn emit(&mut self, op: &Operation, span: Span) -> Option<()> {
        match op {
            Operation::Declare { slot, variable } => {
                self.variable(variable);
                self.flow.slots.insert(*slot, variable.name.clone());
            }
            Operation::Return(value) => {
                if let Some(value) = value {
                    let actual = self.operand(value, true);
                    self.compatible(self.returns, actual, value.span());
                }
                self.flow.graph.tail = None;
            }
            Operation::Evaluate(value) => {
                self.operand(value, false);
            }
            Operation::Lower(stmt) => {
                self.lower(stmt, span);
            }
        }
        Some(())
    }
    fn condition(&mut self, value: &Operand) -> Option<usize> {
        let start = self.flow.graph.emit(Event::Join);
        let ty = self.operand(value, false);
        self.boolean(ty, value.span());
        Some(start)
    }
    fn enter(&mut self, region: Region) {
        self.begin(region);
    }
    fn leave(&mut self) {
        let exit = self.end();
        self.flow.exits.push(exit);
    }
    fn branch(&mut self, _: usize, _: Vec<()>, otherwise: Option<Vec<()>>) {
        let no = if otherwise.is_some() {
            self.flow.exits.pop().unwrap()
        } else {
            self.flow.graph.tail
        };
        let yes = self.flow.exits.pop().unwrap();
        self.flow.graph.join([yes, no]);
    }
    fn while_loop(&mut self, start: usize, _: Vec<()>) {
        let exit = self.flow.exits.pop().unwrap();
        self.end_loop(start, exit);
    }
    fn anonymous(&mut self, _: Vec<()>) {
        self.flow.graph.tail = self.flow.exits.pop().unwrap();
    }
}
