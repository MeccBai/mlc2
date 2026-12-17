//! Forward provenance and backward demand share the move checker's structured traversal.
mod contracts;
mod expr;
pub use expr::carries;
mod live;
use super::*;
use mlc_core::ast::{TypeIndex, types::CompileType};
use std::{cell::RefCell, collections::BTreeSet};

type Origins = BTreeSet<usize>;
#[derive(Clone)]
struct Path {
    place: Place,
    via: Option<usize>,
}
impl Path {
    fn direct(place: Place) -> Self {
        Self { place, via: None }
    }
}
struct Loan {
    site: Option<TempId>,
    place: Place,
    mutable: bool,
    parents: Origins,
}
enum Effect {
    Use(Origins),
    Access(Path, bool, Span),
    Borrow(Origins, Span),
    Activate(Origins, Span),
}
#[derive(Default)]
struct Node {
    prev: Vec<Edge>,
    effects: Vec<Effect>,
    result: Origins,
}
#[derive(Default)]
struct Trace {
    summarizing: bool,
    returned: Origins,
    nodes: BTreeMap<Expr, Node>,
    loans: Vec<Loan>,
    sites: HashMap<usize, Vec<usize>>,
}
#[derive(Clone)]
struct Edge {
    from: Expr,
    possible: Option<Origins>,
}
#[derive(Clone, Default)]
struct State {
    tasks: contracts::Obligations,
    slots: Vec<(Place, Origins)>,
    tails: Vec<Edge>,
    expired: Origins,
}
impl State {
    fn store(&mut self, place: Place, ids: &Origins, strong: bool) {
        if strong {
            self.slots.retain(|(p, _)| !p.restored_by(&place));
        }
        if ids.is_empty() {
            return;
        }
        if let Some((_, old)) = self.slots.iter_mut().find(|(p, _)| *p == place) {
            old.extend(ids)
        } else {
            self.slots.push((place, ids.clone()));
        }
    }
    fn load(&self, place: &Place) -> Origins {
        self.slots
            .iter()
            .filter(|(p, _)| p.overlaps(place))
            .flat_map(|(_, ids)| ids.iter().copied())
            .collect()
    }
    fn restrict_edges(&mut self) {
        for edge in &mut self.tails {
            edge.possible.get_or_insert_with(|| {
                self.slots
                    .iter()
                    .flat_map(|(_, s)| s.iter().copied())
                    .collect()
            });
        }
    }
}
impl Domain for State {
    fn merge(&mut self, mut other: Self) {
        // Restrict reverse demand to origins reaching the join along this edge.
        self.restrict_edges();
        other.restrict_edges();
        for edge in other.tails {
            if let Some(old) = self.tails.iter_mut().find(|e| e.from == edge.from) {
                old.possible
                    .as_mut()
                    .unwrap()
                    .extend(edge.possible.unwrap());
            } else {
                self.tails.push(edge)
            }
        }
        for (p, ids) in other.slots {
            self.store(p, &ids, false)
        }
        self.tasks.merge(other.tasks);
        self.expired.extend(other.expired);
    }
    fn size(&self) -> usize {
        self.slots.iter().map(|(_, s)| s.len()).sum::<usize>()
            + self.tasks.size()
            + self.expired.len()
            + self
                .tails
                .iter()
                .map(|e| 1 + e.possible.as_ref().map_or(0, Origins::len))
                .sum::<usize>()
    }
}

#[derive(Clone, Copy)]
struct Analysis<'a> {
    body: &'a LinearBody,
    lifetime_check: bool,
    symbols: &'a dyn TypeLookup,
    trace: &'a RefCell<Trace>,
}
pub(crate) fn check(
    body: &LinearBody,
    symbols: &dyn TypeLookup,
    safe: crate::SafeConfig,
) -> Result<(), SafetyError> {
    let contracts = body.instruction_stream().iter().any(|i| {
        contracts::creates(i, symbols)
            || matches!(i,ExprInst::Call{callee,..} if symbols.unlocks(callee))
    });
    if !contracts
        && (!(safe.lifetime_check || safe.borrow_check)
            || !body.instruction_stream().iter().any(|i| {
                matches!(
                    i,
                    ExprInst::RefOf { .. }
                        | ExprInst::MutRefOf { .. }
                        | ExprInst::SubRef { .. }
                        | ExprInst::RefCopy { .. }
                )
            }))
    {
        return Ok(());
    }
    let trace = analyze(body, symbols, safe.lifetime_check || contracts, false)?;
    if safe.borrow_check || contracts {
        trace.backward()?;
    }
    Ok(())
}

pub fn return_sources(
    body: &LinearBody,
    symbols: &dyn TypeLookup,
) -> Result<Vec<usize>, SafetyError> {
    let trace = analyze(body, symbols, false, true)?;
    Ok(trace.returned.into_iter().collect())
}

fn analyze(
    body: &LinearBody,
    symbols: &dyn TypeLookup,
    lifetime_check: bool,
    summarizing: bool,
) -> Result<Trace, SafetyError> {
    let mut trace = Trace {
        summarizing,
        ..Trace::default()
    };
    let mut entry = State::default();
    for param in body.parameters() {
        if param.ty.is_empty() {
            continue;
        }
        let reference = match symbols.get_type(param.ty).unqualified(symbols) {
            CompileType::Ref(r) if !r.ownership => Some(r),
            _ => None,
        };
        if reference.is_some() || (summarizing && expr::carries(param.ty, symbols)) {
            let storage = Place::local(param);
            entry.store(storage.clone(), &Origins::from([trace.loans.len()]), true);
            trace.loans.push(Loan {
                site: None,
                place: storage.project(Projection::Indirect(Element::Fixed(0))),
                mutable: reference.is_some_and(|r| r.mut_base),
                parents: Origins::new(),
            });
        }
    }
    let trace = RefCell::new(trace);
    Analysis {
        body,
        symbols,
        trace: &trace,
        lifetime_check,
    }
    .run(entry)?;
    Ok(trace.into_inner())
}
impl Analysis<'_> {
    fn leave_places(&self, s: &mut State, local: impl Fn(&Place) -> bool) {
        s.slots.retain(|(p, _)| !local(p));
        if !self.lifetime_check {
            return;
        }
        let trace = self.trace.borrow();
        for (_, ids) in &s.slots {
            s.expired.extend(
                ids.iter()
                    .copied()
                    .filter(|&i| local(&trace.loans[i].place)),
            );
        }
    }
    fn external(&self, p: &Place) -> bool {
        p.global
            || (matches!(p.projections.first(), Some(Projection::Indirect(_)))
                && self.body.parameters().contains(&p.root)
                && p.root.ty.is_ref(self.symbols)
                && !p.root.ty.is_resource(self.symbols))
    }
}
impl Forward for Analysis<'_> {
    type State = State;
    fn body(&self) -> &LinearBody {
        self.body
    }
    fn read(&self, e: Expr, mut s: State) -> Result<Option<State>, SafetyError> {
        let Some(v) = self.eval(e, &mut s, false)? else {
            return Ok(None);
        };
        if v.fresh {
            return Err(SafetyError {
                kind: SafetyErrorKind::UnboundTask,
                span: self.body.span(e),
            });
        }
        Ok(Some(s))
    }
    fn declare(&self, b: &VariableId, e: Expr, mut s: State) -> Result<Option<State>, SafetyError> {
        let Some(v) = self.eval(e, &mut s, false)? else {
            return Ok(None);
        };
        if v.fresh {
            s.tasks.lock(b);
        }
        s.store(Place::local(b), &v.ids, true);
        Ok(Some(s))
    }
    fn assign(&self, l: Expr, r: Expr, mut s: State) -> Result<Option<State>, SafetyError> {
        let Some(left) = self.eval(l, &mut s, true)? else {
            return Ok(None);
        };
        let Some(right) = self.eval(r, &mut s, false)? else {
            return Ok(None);
        };
        for path in &left.paths {
            s.tasks.ensure_free(&path.place.root, self.body.span(l))?;
        }
        if right.fresh {
            let [p] = left.paths.as_slice() else {
                return Err(SafetyError {
                    kind: SafetyErrorKind::UnboundTask,
                    span: self.body.span(r),
                });
            };
            if !p.place.projections.is_empty() || p.place.global {
                return Err(SafetyError {
                    kind: SafetyErrorKind::UnboundTask,
                    span: self.body.span(r),
                });
            }
            s.tasks.lock(&p.place.root);
        }
        if self.lifetime_check
            && left.paths.iter().any(|path| self.external(&path.place))
            && right
                .ids
                .iter()
                .any(|&id| !self.external(&self.trace.borrow().loans[id].place))
        {
            return Err(SafetyError {
                kind: SafetyErrorKind::EscapingStore,
                span: self.body.span(r),
            });
        }
        let mut trace = self.trace.borrow_mut();
        let node = trace.nodes.get_mut(&r).unwrap();
        let strong = left.paths.len() == 1;
        for path in left.paths {
            s.store(path.place.clone(), &right.ids, strong);
            node.effects
                .push(Effect::Access(path, true, self.body.span(l)));
        }
        Ok(Some(s))
    }
    fn return_void(&self, s: State) -> Result<(), SafetyError> {
        s.tasks.finish()
    }
    fn returned(&self, e: Expr, mut s: State) -> Result<(), SafetyError> {
        let Some(v) = self.eval(e, &mut s, false)? else {
            return Ok(());
        };
        s.tasks.finish()?;
        if self.trace.borrow().summarizing {
            let mut trace = self.trace.borrow_mut();
            for id in v.ids {
                let root = &trace.loans[id].place.root;
                if let Some(index) = self.body.parameters().iter().position(|p| p == root) {
                    trace.returned.insert(index);
                }
            }
            return Ok(());
        }
        if self.lifetime_check
            && v.ids
                .iter()
                .any(|&i| !self.external(&self.trace.borrow().loans[i].place))
        {
            return Err(SafetyError {
                kind: SafetyErrorKind::ReferenceReturnWithoutSource,
                span: self.body.span(e),
            });
        }
        Ok(())
    }
    fn variant(&self, e: Expr, b: &VariableId, s: &mut State) {
        s.store(Place::local(b), &self.trace.borrow().nodes[&e].result, true)
    }
    fn leave_variant(&self, binding: &VariableId, s: &mut State) {
        self.leave_places(s, |place| place.root == *binding);
    }
    fn leave(&self, s: &mut State, stmts: &[Stmt]) -> Result<(), SafetyError> {
        for stmt in stmts {
            if let Stmt::Declare { binding, .. } = stmt {
                s.tasks.leave(binding)?;
            }
        }
        let local = |p: &Place| {
            stmts
                .iter()
                .any(|stmt| matches!(stmt,Stmt::Declare{binding,..} if *binding==p.root))
        };
        self.leave_places(s, local);
        Ok(())
    }
}
