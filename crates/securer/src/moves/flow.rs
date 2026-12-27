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

    fn merge(&mut self, other: Self) {
        join(&mut self.next, other.next);
        join(&mut self.breaks, other.breaks);
        join(&mut self.continues, other.continues);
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
    fn iteration(&self, _condition: Expr, _body: &[Stmt], _step: Option<&Stmt>) -> (Self, bool) {
        (*self, false)
    }
    fn back_edge(&self, _condition: Expr, _state: &mut Self::State) {}
    fn run(&self, state: Self::State) -> Result<(), SafetyError> {
        self.block(self.body().statements(), state).map(drop)
    }
    fn block(
        &self,
        statements: &[Stmt],
        moved: Self::State,
    ) -> Result<Flow<Self::State>, SafetyError> {
        self.scoped(|child| child.statements(statements, moved))
    }
    fn statements(
        &self,
        statements: &[Stmt],
        moved: Self::State,
    ) -> Result<Flow<Self::State>, SafetyError> {
        let mut flow = Flow::next(Some(moved));
        for statement in statements {
            let Some(moved) = flow.next.take() else { break };
            flow.merge(self.statement(statement, moved)?);
        }
        Ok(flow)
    }
    fn scoped(
        &self,
        run: impl FnOnce(&Self) -> Result<Flow<Self::State>, SafetyError>,
    ) -> Result<Flow<Self::State>, SafetyError> {
        let child = self.child();
        let mut flow = run(&child)?;
        for state in [&mut flow.next, &mut flow.breaks, &mut flow.continues]
            .into_iter()
            .flatten()
        {
            child.leave(state)?;
        }
        Ok(flow)
    }

    fn statement(
        &self,
        statement: &Stmt,
        moved: Self::State,
    ) -> Result<Flow<Self::State>, SafetyError> {
        let flow = match statement {
            Stmt::SourcePosition(_) => Flow::next(Some(moved)),
            Stmt::Initialize {
                binding,
                initializer,
            } => Flow::next(self.declare(binding, *initializer, moved)?),
            Stmt::Declare {
                binding,
                initializer,
            } => {
                self.bind(binding);
                Flow::next(self.declare(binding, *initializer, moved)?)
            }
            Stmt::Assign { left, right, .. } => Flow::next(self.assign(*left, *right, moved)?),
            Stmt::Evaluate(expr) => Flow::next(self.read(*expr, moved)?),
            Stmt::Return(expr) => {
                if let Some(expr) = expr {
                    self.returned(*expr, moved)?;
                } else {
                    self.return_void(moved)?;
                }
                Flow::default()
            }
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let Some(moved) = self.read(*condition, moved)? else {
                    return Ok(Flow::default());
                };
                let known = boolean(self.body().result(*condition));
                let mut flow = Flow::default();
                if known != Some(false) {
                    flow.merge(self.block(then_branch, moved.clone())?);
                }
                if known != Some(true) {
                    flow.merge(self.block(else_branch.as_deref().unwrap_or_default(), moved)?);
                }
                flow
            }
            Stmt::While { condition, body } => self.loop_body(*condition, body, None, moved)?,
            Stmt::For {
                init,
                condition,
                execution,
                body,
            } => self.scoped(|child| {
                let mut init = match init {
                    Some(init) => child.statement(init, moved)?,
                    None => Flow::next(Some(moved)),
                };
                if let Some(moved) = init.next.take() {
                    init.merge(child.loop_body(*condition, body, execution.as_deref(), moved)?);
                }
                Ok(init)
            })?,
            Stmt::Match { value, branches } => {
                let mut unmatched = self.read(*value, moved)?;
                let mut flow = Flow::default();
                for (pattern, statements) in branches {
                    let Some(moved) = unmatched.take() else { break };
                    let matched = match pattern {
                        Some(pattern) => self.read(*pattern, moved)?,
                        None => Some(moved),
                    };
                    if let Some(matched) = matched {
                        flow.merge(self.block(statements, matched.clone())?);
                        if pattern.is_some() {
                            unmatched = Some(matched);
                        }
                    }
                }
                join(&mut flow.next, unmatched);
                flow
            }
            Stmt::VariantMatch {
                value,
                branches,
                default,
                ..
            } => {
                let Some(moved) = self.read(*value, moved)? else {
                    return Ok(Flow::default());
                };
                let mut flow = Flow::default();
                for (_, binding, statements) in branches {
                    flow.merge(self.scoped(|child| {
                        let mut matched = moved.clone();
                        child.bind(binding);
                        child.variant(*value, binding, &mut matched);
                        child.statements(statements, matched)
                    })?);
                }
                if let Some(default) = default {
                    flow.merge(self.block(default, moved)?);
                }
                flow
            }
            Stmt::ValueBlock { binding, body } => {
                // Initialize writes this outer binding from within a child arm.
                self.bind(binding);
                self.block(body, moved)?
            }
            Stmt::Block(statements) => self.block(statements, moved)?,
            Stmt::Break => Flow {
                breaks: Some(moved),
                ..Flow::default()
            },
            Stmt::Continue => Flow {
                continues: Some(moved),
                ..Flow::default()
            },
        };
        Ok(flow)
    }

    fn loop_body(
        &self,
        condition: Expr,
        statements: &[Stmt],
        execution: Option<&Stmt>,
        entry: Self::State,
    ) -> Result<Flow<Self::State>, SafetyError> {
        let (iteration, counter) = self.iteration(condition, statements, execution);
        let mut header = entry;
        let mut exit = None;
        let known = boolean(self.body().result(condition));
        loop {
            let Some(tested) = iteration.read(condition, header.clone())? else {
                break;
            };
            if known != Some(true) {
                join(&mut exit, Some(tested.clone()));
            }
            if known == Some(false) {
                break;
            }
            let mut flow = iteration.block(statements, tested)?;
            join(&mut exit, flow.breaks);
            join(&mut flow.next, flow.continues);
            if let Some(execution) = execution
                && let Some(moved) = flow.next.take()
            {
                flow = iteration.statement(execution, moved)?;
                join(&mut exit, flow.breaks);
                join(&mut flow.next, flow.continues);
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
            iteration.back_edge(condition, &mut back);
            let previous_len = header.size();
            header.merge(back);
            if previous_len == header.size() {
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
        Ok(Flow::next(exit))
    }
}
