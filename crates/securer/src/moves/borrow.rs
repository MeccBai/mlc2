//! Forward provenance and backward demand share the move checker's structured traversal.
mod contracts;
mod expr;
mod signature;
mod writes;
pub use expr::carries;
mod generation;
mod incremental;
mod queue;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Solver {
    Cold,
    Warm,
    Queue,
}

#[cfg(feature = "loop-study")]
mod study;
use generation::{Generation, Generations};
mod live;
use live::{Demand, Relation};
mod routes;
use super::*;

use mlc_semantic::ast::types::CompileType;
use std::{cell::RefCell, collections::BTreeSet};

/// How a returned loan reaches a caller's argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ReturnOrigin {
    Direct(usize),
    Stored(usize, usize),
}

/// Relative paths are independent of a function's local variable and loan ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SourceStep {
    Field(usize),
    Index(Option<usize>),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ReturnSource {
    origin: ReturnOrigin,
    input: Vec<SourceStep>,
    output: Vec<SourceStep>,
    output_depth: usize,
}

impl From<ReturnOrigin> for ReturnSource {
    fn from(origin: ReturnOrigin) -> Self {
        Self {
            origin,
            input: Vec::new(),
            output: Vec::new(),
            output_depth: 0,
        }
    }
}

type Origins = BTreeSet<usize>;
#[derive(Clone)]
#[cfg_attr(feature = "loop-study", derive(PartialEq))]
struct Path {
    place: Place,
    via: Option<usize>,
    holder: Option<Box<Place>>,
}
impl Path {
    fn direct(place: Place) -> Self {
        Self {
            place,
            via: None,
            holder: None,
        }
    }
}
#[derive(Clone)]
#[cfg_attr(feature = "loop-study", derive(PartialEq))]
struct Loan {
    generation: Generation,
    site: Option<TempId>,
    place: Place,
    mutable: bool,
    may_parents: Origins,
    must_parents: Origins,
    // All alternatives were reborrowed through this exact scalar slot.
    must_parent_holder: Option<Box<Place>>,
}

impl Loan {
    // Alternative paths can add live ancestors, but only common ancestors
    // authorize access. Both changes are monotone across loop iterations.
    fn merge_parents(&mut self, may: Origins, must: &Origins) -> bool {
        let before = (self.may_parents.len(), self.must_parents.len());
        self.may_parents.extend(may);
        self.must_parents.retain(|id| must.contains(id));
        before != (self.may_parents.len(), self.must_parents.len())
    }
}
#[cfg_attr(feature = "loop-study", derive(PartialEq))]
struct Argument {
    loans: Origins,
    stored: Origins,
    holder: Option<Box<Place>>,
    span: Span,
}

#[cfg_attr(feature = "loop-study", derive(PartialEq))]
enum Effect {
    Use(Demand),
    Store(Place),
    // One access selects one of these addresses. Distinct call arguments
    // instead require their permissions simultaneously.
    Access(Vec<Path>, bool, Span),
    Call(Vec<Argument>),
    Borrow(Origins, Span),
    Activate(Origins, Span),
}
#[derive(Default)]
#[cfg_attr(feature = "loop-study", derive(PartialEq))]
struct Node {
    prev: Vec<Edge>,
    effects: Vec<Effect>,
    result: Origins,
}
#[derive(Default)]
struct Trace {
    loops: incremental::Headers,
    solved: queue::Headers,
    #[cfg(feature = "loop-study")]
    stats: study::Stats,
    parent_revision: usize,
    scopes: HashMap<VariableId, ScopeTag>,
    generations: Generations,
    checking_contract: bool,
    allowed: Vec<ReturnSource>,
    inputs: HashMap<usize, (ReturnSource, TypeIndex)>,
    projected: BTreeMap<ReturnSource, usize>,
    nodes: BTreeMap<Expr, Node>,
    loans: Vec<Loan>,
    sites: HashMap<usize, Vec<usize>>,
}
impl Trace {
    fn local(&self, binding: &VariableId) -> Place {
        Place::scoped(binding, self.scopes[binding])
    }

    fn input(
        &mut self,
        entry: &mut State,
        storage: Place,
        source: ReturnOrigin,
        ty: TypeIndex,
        mutable: bool,
    ) {
        let id = self.loans.len();
        entry.store(storage.clone(), &Origins::from([id]), true);
        if self.checking_contract {
            self.inputs.insert(id, (source.into(), ty));
        }
        self.loans.push(Loan {
            generation: Generation::Current,
            site: None,
            place: storage.project(Projection::Indirect(Element::Fixed(0))),
            mutable,
            may_parents: Origins::new(),
            must_parents: Origins::new(),
            must_parent_holder: None,
        });
    }

    fn permits_return(&self, output_depth: usize, ids: &Origins, params: &[VariableId]) -> bool {
        let mut pending: Vec<_> = ids.iter().copied().collect();
        let mut seen = Origins::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            if let Some((source, _)) = self.inputs.get(&id) {
                if !signature::permits(
                    &self.allowed,
                    &ReturnSource {
                        output_depth,
                        ..source.clone()
                    },
                ) {
                    return false;
                }
                continue;
            }
            let loan = &self.loans[id];
            if loan.may_parents.is_empty() {
                if let Some(index) = params.iter().position(|p| *p == loan.place.root) {
                    if !signature::permits(
                        &self.allowed,
                        &ReturnSource {
                            output_depth,
                            ..ReturnOrigin::Direct(index).into()
                        },
                    ) {
                        return false;
                    }
                }
            } else {
                pending.extend(&loan.may_parents);
            }
        }
        true
    }
}

#[derive(Clone)]
#[cfg_attr(feature = "loop-study", derive(PartialEq))]
struct Edge {
    back: Option<Expr>,
    from: Expr,
    possible: Option<Relation>,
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
            edge.possible
                .get_or_insert_with(|| Relation(self.slots.clone()));
        }
    }
}
impl Domain for State {
    fn merge(&mut self, mut other: Self) {
        // Restrict reverse demand to origins reaching the join along this edge.
        self.restrict_edges();
        other.restrict_edges();
        for edge in other.tails {
            if let Some(old) = self
                .tails
                .iter_mut()
                .find(|e| e.from == edge.from && e.back == edge.back)
            {
                old.possible.as_mut().unwrap().merge(edge.possible.unwrap());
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
                .map(|e| 1 + e.possible.as_ref().map_or(0, Relation::size))
                .sum::<usize>()
    }
}

#[derive(Clone, Copy)]
struct Analysis<'a> {
    solver: Solver,
    scope: ScopeTag,
    enclosing: Option<Expr>,
    body: &'a LinearBody,
    lifetime_check: bool,
    symbols: &'a dyn mlc_semantic::ast::linear::CallLookup,
    trace: &'a RefCell<Trace>,
}
pub(crate) fn check(
    body: &LinearBody,
    symbols: &dyn mlc_semantic::ast::linear::CallLookup,
) -> Result<(), SafetyError> {
    let contracts = body.instruction_stream().iter().any(|i| {
        contracts::creates(i, symbols)
            || matches!(i,ExprInst::Call{callee,..} if symbols.unlocks(callee))
    });
    if !body.contract.implicit() || !body.contract.writes.is_empty() {
        analyze(body, symbols, true)?;
    }
    if !contracts
        && !body
            .parameters()
            .iter()
            .any(|p| !p.ty.is_empty() && p.ty.is_ref(symbols))
        && !body.instruction_stream().iter().any(|i| {
            matches!(
                i,
                ExprInst::RefOf { .. }
                    | ExprInst::MutRefOf { .. }
                    | ExprInst::SubRef { .. }
                    | ExprInst::RefCopy { .. }
            )
        })
    {
        return Ok(());
    }
    analyze(body, symbols, false)?.backward()
}

fn analyze(
    body: &LinearBody,
    symbols: &dyn mlc_semantic::ast::linear::CallLookup,
    checking_contract: bool,
) -> Result<Trace, SafetyError> {
    #[cfg(feature = "loop-study")]
    if let Ok(mode) = std::env::var("MLC_LOOP_STUDY") {
        return study::measure(&mode, |solver| {
            solve(body, symbols, checking_contract, solver)
        });
    }
    solve(body, symbols, checking_contract, Solver::Queue)
}

fn solve(
    body: &LinearBody,
    symbols: &dyn mlc_semantic::ast::linear::CallLookup,
    checking_contract: bool,
    solver: Solver,
) -> Result<Trace, SafetyError> {
    let mut trace = Trace {
        checking_contract,
        allowed: if checking_contract {
            signature::routes(
                &body.contract,
                body.parameters().iter().map(|p| p.ty),
                body.return_type,
                symbols,
            )
        } else {
            vec![]
        },
        ..Trace::default()
    };
    let mut entry = State::default();
    for (index, param) in body.parameters().iter().enumerate() {
        trace.scopes.insert(param.clone(), ScopeTag::OUTSIDE);
        if param.ty.is_empty() {
            continue;
        }
        let reference = match symbols.get_type(param.ty).unqualified(symbols) {
            CompileType::Ref(r) if !r.ownership => Some(r),
            _ => None,
        };
        if reference.is_some() || (checking_contract && expr::carries(param.ty, symbols)) {
            let storage = Place::local(param);
            trace.input(
                &mut entry,
                storage.clone(),
                ReturnOrigin::Direct(index),
                param.ty,
                reference.is_some_and(|r| r.mut_base),
            );
            // Reading a reference from the pointee and borrowing the pointee
            // itself must remain distinguishable throughout contract validation.
            if checking_contract
                && let Some(r) = reference
                && (r.level > 1 || expr::carries(r.base, symbols))
            {
                let mut point = storage;
                let levels = signature::stored_depth(param.ty, symbols);
                for depth in 1..=levels {
                    point = point.project(Projection::Indirect(Element::Fixed(0)));
                    trace.input(
                        &mut entry,
                        point.clone(),
                        ReturnOrigin::Stored(index, depth),
                        r.base,
                        r.mut_base,
                    );
                }
            }
        }
    }
    let trace = RefCell::new(trace);
    Analysis {
        solver,
        scope: ScopeTag::OUTSIDE,
        enclosing: None,
        body,
        symbols,
        trace: &trace,
        lifetime_check: !checking_contract,
    }
    .run(entry)?;
    Ok(trace.into_inner())
}
impl Analysis<'_> {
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
    fn child(&self) -> Self {
        Self {
            scope: self.scope.child(),
            ..*self
        }
    }
    fn bind(&self, binding: &VariableId) {
        self.trace
            .borrow_mut()
            .scopes
            .insert(binding.clone(), self.scope);
    }
    fn iteration(
        &self,
        condition: Expr,
        body: &[Stmt],
        step: Option<&Stmt>,
        entry: &mut State,
    ) -> (Self, bool) {
        let mut trace = self.trace.borrow_mut();
        trace.generations.enter(condition, self.enclosing);
        let solver = if self.enclosing.is_none() {
            self.plan_nest(condition, body, step, entry, &mut trace)
        } else {
            self.solver
        };
        match solver {
            Solver::Warm if self.enclosing.is_some() => trace.loops.resume(condition, entry),
            Solver::Queue => trace.solved.apply(condition, entry),
            _ => {}
        }
        (
            Self {
                solver,
                enclosing: Some(condition),
                ..*self
            },
            false,
        )
    }
    fn converged(&self, condition: Expr, header: State, exit: Option<&mut State>) {
        if self.enclosing.is_none() {
            self.trace.borrow_mut().loops.finish_nest();
        } else if self.solver == Solver::Warm {
            // A cold header always gains its first backedge. Its second
            // condition exit thus materializes the predecessor mask even
            // when a warm start reaches the same fixed point in one pass.
            exit.unwrap().restrict_edges();
            self.trace.borrow_mut().loops.save(condition, header);
        }
    }
    fn revision(&self) -> usize {
        self.trace.borrow().parent_revision
    }
    fn back_edge(
        &self,
        condition: Expr,
        state: &mut State,
        _header: &State,
        exit: Option<&mut State>,
    ) -> bool {
        let mut trace = self.trace.borrow_mut();
        trace.advance(condition, state, self.solver);
        #[cfg(feature = "loop-study")]
        trace.stats.record(state);
        if self.solver != Solver::Queue {
            return false;
        }
        #[cfg(any(debug_assertions, feature = "loop-study"))]
        assert!(
            state.slots.iter().all(|(p, ids)| _header
                .slots
                .iter()
                .find(|(slot, _)| slot == p)
                .is_some_and(|(_, row)| ids.is_subset(row))),
            "unstable loop solution"
        );
        // advance captured the actual pre-rename masks, including pass-through rows.
        trace
            .nodes
            .get_mut(&condition)
            .unwrap()
            .prev
            .append(&mut state.tails);
        exit.unwrap().restrict_edges();
        true
    }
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
        let place = self.trace.borrow().local(b);
        if v.fresh {
            s.tasks.lock(&place);
        }
        if !v.ids.is_empty() {
            self.trace
                .borrow_mut()
                .nodes
                .get_mut(&e)
                .unwrap()
                .effects
                .push(Effect::Store(place.clone()));
        }
        s.store_value(place, &v, true);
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
            s.tasks.lock(&p.place);
        }
        if left.paths.iter().any(|p| self.external(&p.place))
            && carries(
                result_type(self.body.result(l)).expect("typed assignment target"),
                self.symbols,
            )
        {
            let trace = self.trace.borrow();
            for path in &left.paths {
                self.validate_write(&trace, &path.place, &right.ids, self.body.span(r))?;
            }
        }
        let mut trace = self.trace.borrow_mut();
        let node = trace.nodes.get_mut(&r).unwrap();
        let strong = left.paths.len() == 1;
        for path in &left.paths {
            s.store_value(path.place.clone(), &right, strong);
            if strong && !right.ids.is_empty() {
                node.effects.push(Effect::Store(path.place.clone()));
            }
        }
        node.effects
            .push(Effect::Access(left.paths, true, self.body.span(l)));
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
        if self.trace.borrow().checking_contract {
            if self.body.contract.implicit() {
                return Ok(());
            }
            let trace = self.trace.borrow();
            let mut ids = v.ids;
            let layers = self
                .body
                .return_type
                .map_or(0, |ty| signature::stored_depth(ty, self.symbols));
            for depth in 0..=layers {
                if depth > 0 {
                    ids = ids
                        .iter()
                        .flat_map(|&id| s.load(&trace.loans[id].place))
                        .collect();
                }
                if !trace.permits_return(depth, &ids, self.body.parameters()) {
                    return Err(SafetyError {
                        kind: SafetyErrorKind::ReturnContract,
                        span: self.body.span(e),
                    });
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
        // Only the selected payload can carry loans out of a consuming match.
        // In a borrowed match the binding itself is a reference.
        let place = Place::scoped(b, self.scope);
        if expr::carries(b.ty, self.symbols) {
            let mut trace = self.trace.borrow_mut();
            let node = trace.nodes.get_mut(&e).unwrap();
            node.effects.push(Effect::Store(place.clone()));
            s.store(place, &node.result, true);
        } else {
            s.store(place, &Origins::new(), true);
        }
    }
    fn leave(&self, state: &mut State) -> Result<(), SafetyError> {
        state.tasks.leave(self.scope)?;
        state.slots.retain(|(place, _)| place.scope != self.scope);
        if self.lifetime_check {
            let trace = self.trace.borrow();
            for (_, ids) in &state.slots {
                state.expired.extend(
                    ids.iter()
                        .copied()
                        .filter(|&id| trace.loans[id].place.scope == self.scope),
                );
            }
        }
        Ok(())
    }
}
