//! Shared structured forward traversal. A missing state is an unreachable edge.
use super::*;
pub(super) trait Domain: Clone + Default {
    fn merge(&mut self, other: Self);
    fn size(&self) -> usize;
    fn change_indexes(&mut self, _update: impl FnMut(Element) -> Element) {}
}
pub(super) fn join<S: Domain>(destination: &mut Option<S>, incoming: Option<S>) {
    if let Some(incoming) = incoming {
        match destination {
            Some(destination) => destination.merge(incoming),
            None => *destination = Some(incoming),
        }
    }
}

#[derive(Default)]
pub(super) struct Flow<S> {
    next: Option<S>,
    breaks: Option<S>,
    continues: Option<S>,
}

impl<S: Domain> Flow<S> {
    fn next(next: Option<S>) -> Self {
        Self {
            next,
            ..Self::default()
        }
    }

    fn take_next(&mut self) -> S {
        self.next.take().expect("unreachable statement")
    }
    #[inline(never)]
    fn drain_from(&mut self, other: &mut Self) {
        join(&mut self.next, other.next.take());
        join(&mut self.breaks, other.breaks.take());
        join(&mut self.continues, other.continues.take());
    }
}

pub(super) trait Forward: Copy {
    type State: Domain;
    fn child(&self) -> Self {
        *self
    }
    fn bind(&self, _binding: &VariableId) {}
    fn leave(&self, _state: &mut Self::State) -> Result<(), SafetyError> {
        Ok(())
    }
    fn return_void(&self, _state: Self::State) -> Result<(), SafetyError> {
        Ok(())
    }
    fn body(&self) -> &LinearBody;
    fn read(&self, expr: Expr, state: Self::State) -> Result<Option<Self::State>, SafetyError>;
    fn declare(
        &self,
        binding: &VariableId,
        expr: Expr,
        state: Self::State,
    ) -> Result<Option<Self::State>, SafetyError>;
    fn assign(
        &self,
        left: Expr,
        right: Expr,
        state: Self::State,
    ) -> Result<Option<Self::State>, SafetyError>;
    fn returned(&self, expr: Expr, state: Self::State) -> Result<(), SafetyError> {
        self.read(expr, state).map(drop)
    }
    fn variant(&self, expr: Expr, binding: &VariableId, state: &mut Self::State);
    fn iteration(
        &self,
        _condition: Expr,
        _body: &[Stmt],
        _step: Option<&Stmt>,
        _entry: &mut Self::State,
    ) -> (Self, bool) {
        (*self, false)
    }
    fn converged(&self, _condition: Expr, _header: Self::State, _exit: Option<&mut Self::State>) {}
    // Shared loan metadata can change without adding slots to the loop header.
    fn revision(&self) -> usize {
        0
    }
    // A pre-solved loop records its one final traversal here.
    fn back_edge(
        &self,
        _condition: Expr,
        _state: &mut Self::State,
        _header: &Self::State,
        _exit: Option<&mut Self::State>,
    ) -> bool {
        false
    }
    fn run(&self, state: Self::State) -> Result<(), SafetyError> {
        let mut flow = Flow::next(Some(state));
        self.child().block(self.body().statements(), &mut flow)
    }

    // The caller owns one fresh flow per lexical scope. Only its own exits
    // are retired here, never pending breaks from an enclosing sequence.
    #[inline(always)]
    fn block(&self, body: &[Stmt], flow: &mut Flow<Self::State>) -> Result<(), SafetyError> {
        self.sequence(body, flow)?;
        self.finish(flow)
    }

    #[inline(never)]
    fn finish(&self, flow: &mut Flow<Self::State>) -> Result<(), SafetyError> {
        for state in [&mut flow.next, &mut flow.breaks, &mut flow.continues]
            .into_iter()
            .flatten()
        {
            self.leave(state)?;
        }
        Ok(())
    }

    #[inline(never)]
    fn nested(&self, body: &[Stmt], outer: &mut Flow<Self::State>) -> Result<(), SafetyError> {
        let mut local = Flow::next(outer.next.take());
        self.child().block(body, &mut local)?;
        outer.drain_from(&mut local);
        Ok(())
    }

    // Dispatch in the sequence frame. Only transfer functions which consume
    // the current state take ownership, without allocating a result Flow.
    fn sequence(&self, body: &[Stmt], flow: &mut Flow<Self::State>) -> Result<(), SafetyError> {
        for stmt in body {
            if flow.next.is_none() {
                break;
            }
            match stmt {
                Stmt::SourcePosition(_) => (),
                Stmt::Declare {
                    binding,
                    initializer,
                }
                | Stmt::Initialize {
                    binding,
                    initializer,
                } => {
                    if matches!(stmt, Stmt::Declare { .. }) {
                        self.bind(binding)
                    }
                    flow.next = self.declare(binding, *initializer, flow.take_next())?;
                }
                Stmt::Assign { left, right, .. } => {
                    flow.next = self.assign(*left, *right, flow.take_next())?
                }
                Stmt::Evaluate(e) => flow.next = self.read(*e, flow.take_next())?,
                Stmt::Return(Some(e)) => self.returned(*e, flow.take_next())?,
                Stmt::Return(None) => self.return_void(flow.take_next())?,
                Stmt::Break => join(&mut flow.breaks, flow.next.take()),
                Stmt::Continue => join(&mut flow.continues, flow.next.take()),
                Stmt::Block(ss) => self.nested(ss, flow)?,
                Stmt::ValueBlock { binding, body } => {
                    self.bind(binding);
                    self.nested(body, flow)?
                }
                Stmt::If {
                    condition,
                    then_branch,
                    else_branch,
                } => {
                    flow.next = self.read(*condition, flow.take_next())?;
                    if flow.next.is_none() {
                        break;
                    }
                    let other = else_branch.as_deref().unwrap_or_default();
                    match boolean(self.body().result(*condition)) {
                        Some(true) => self.nested(then_branch, flow)?,
                        Some(false) => self.nested(other, flow)?,
                        None => self.branch(then_branch, other, flow)?,
                    }
                }
                Stmt::Match { value, branches } => self.patterns(*value, branches, flow)?,
                Stmt::VariantMatch {
                    value,
                    branches,
                    default,
                    ..
                } => self.variants(*value, branches, default.as_deref(), flow)?,
                Stmt::While { condition, body } => self.loop_body(*condition, body, None, flow)?,
                Stmt::For {
                    init,
                    condition,
                    execution,
                    body,
                } => self.for_loop(
                    init.as_deref(),
                    *condition,
                    execution.as_deref(),
                    body,
                    flow,
                )?,
            }
        }
        Ok(())
    }

    // Keep the branch-local accumulators out of the common recursive frame.
    #[inline(never)]
    fn branch(
        &self,
        yes: &[Stmt],
        no: &[Stmt],
        outer: &mut Flow<Self::State>,
    ) -> Result<(), SafetyError> {
        let mut left = Flow::next(outer.next.clone());
        self.child().block(yes, &mut left)?;
        let mut right = Flow::next(outer.next.take());
        self.child().block(no, &mut right)?;
        left.drain_from(&mut right);
        outer.drain_from(&mut left);
        Ok(())
    }
    #[inline(never)]
    fn patterns(
        &self,
        value: Expr,
        branches: &[(Option<Expr>, Vec<Stmt>)],
        outer: &mut Flow<Self::State>,
    ) -> Result<(), SafetyError> {
        let mut unmatched = self.read(value, outer.take_next())?;
        let mut result = Flow::default();
        for (pat, ss) in branches {
            let Some(input) = unmatched.take() else { break };
            let matched = match pat {
                Some(p) => {
                    unmatched = self.read(*p, input)?;
                    unmatched.clone()
                }
                None => Some(input),
            };
            if matched.is_none() {
                break;
            }
            let mut arm = Flow::next(matched);
            self.child().block(ss, &mut arm)?;
            result.drain_from(&mut arm)
        }
        join(&mut result.next, unmatched);
        outer.drain_from(&mut result);
        Ok(())
    }
    #[inline(never)]
    fn variants(
        &self,
        value: Expr,
        branches: &[(usize, VariableId, Vec<Stmt>)],
        default: Option<&[Stmt]>,
        outer: &mut Flow<Self::State>,
    ) -> Result<(), SafetyError> {
        let Some(input) = self.read(value, outer.take_next())? else {
            return Ok(());
        };
        let mut result = Flow::default();
        for (_, binding, ss) in branches {
            let child = self.child();
            let mut matched = input.clone();
            child.bind(binding);
            child.variant(value, binding, &mut matched);
            let mut arm = Flow::next(Some(matched));
            child.block(ss, &mut arm)?;
            result.drain_from(&mut arm);
        }
        if let Some(ss) = default {
            let mut arm = Flow::next(Some(input));
            self.child().block(ss, &mut arm)?;
            result.drain_from(&mut arm);
        }
        outer.drain_from(&mut result);
        Ok(())
    }
    #[inline(never)]
    fn for_loop(
        &self,
        init: Option<&Stmt>,
        condition: Expr,
        step: Option<&Stmt>,
        body: &[Stmt],
        outer: &mut Flow<Self::State>,
    ) -> Result<(), SafetyError> {
        let child = self.child();
        let mut local = Flow::next(outer.next.take());
        if let Some(s) = init {
            child.sequence(std::slice::from_ref(s), &mut local)?;
        }
        if local.next.is_some() {
            child.loop_body(condition, body, step, &mut local)?;
        }
        child.finish(&mut local)?;
        outer.drain_from(&mut local);
        Ok(())
    }
    #[inline(never)]
    fn loop_body(
        &self,
        condition: Expr,
        statements: &[Stmt],
        execution: Option<&Stmt>,
        outer: &mut Flow<Self::State>,
    ) -> Result<(), SafetyError> {
        let mut header = outer.take_next();
        let (iteration, counter) = self.iteration(condition, statements, execution, &mut header);
        let mut exit = None;
        let known = boolean(self.body().result(condition));
        loop {
            let revision = iteration.revision();
            let Some(tested) = iteration.read(condition, header.clone())? else {
                break;
            };
            if known != Some(true) {
                join(&mut exit, Some(tested.clone()));
            }
            if known == Some(false) {
                break;
            }
            let mut flow = Flow::next(Some(tested));
            iteration.child().block(statements, &mut flow)?;
            join(&mut exit, flow.breaks.take());
            join(&mut flow.next, flow.continues.take());
            if let Some(execution) = execution
                && flow.next.is_some()
            {
                iteration.sequence(std::slice::from_ref(execution), &mut flow)?;
                join(&mut exit, flow.breaks.take());
                join(&mut flow.next, flow.continues.take());
            }
            let Some(mut back) = flow.next else { break };
            if counter {
                back.change_indexes(|element| match element {
                    Element::Current(loop_condition) if loop_condition == condition => {
                        Element::Earlier(condition)
                    }
                    _ => element,
                });
            }
            if iteration.back_edge(condition, &mut back, &header, exit.as_mut()) {
                break;
            }
            let previous_len = header.size();
            header.merge(back);
            if previous_len == header.size() && revision == iteration.revision() {
                self.converged(condition, header, exit.as_mut());
                break;
            }
        }
        if counter && let Some(exit) = &mut exit {
            exit.change_indexes(|element| match element {
                Element::Current(loop_condition) | Element::Earlier(loop_condition)
                    if loop_condition == condition =>
                {
                    Element::Unknown
                }
                _ => element,
            });
        }
        outer.next = exit;
        Ok(())
    }
}
