//! Structured operand normalization shared by local bodies and global initializers.
use super::*;

/// Translate host statements while ELIR owns sequencing and synthetic temporaries.
pub trait LowerStatements: Model {
    fn lower_statement(
        body: &mut Body<Self>,
        stmt: Self::Statement,
    ) -> Result<Stmt<Self>, ElirError>;
    fn poison() -> Self::Statement;
    fn truth(boolean: Self::TypeIndex) -> Self::ConstValue;
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Body<M: Model> {
    ir: LinearBody<M>,
    pending: Vec<Stmt<M>>,
}
impl<M: Model> std::ops::Deref for Body<M> {
    type Target = LinearBody<M>;
    fn deref(&self) -> &Self::Target {
        &self.ir
    }
}
impl<M: Model> std::ops::DerefMut for Body<M> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.ir
    }
}
impl<M: LowerStatements> Body<M> {
    pub fn append_operand(&mut self, mut input: OperandInput<M>) -> Expr {
        self.hoist(&mut input.source);
        self.ir.append_normalized(input)
    }
    pub fn from_statements(statements: Vec<M::Statement>) -> Result<Self, ElirError> {
        let mut body = Self::default();
        let scope = body.scope(statements)?;
        *body.statements_mut() = scope;
        Ok(body)
    }

    // Normalize structured operands before allocating any linear instruction indices.
    fn hoist(&mut self, source: &mut OperandSource<M>) {
        use crate::OperandSource::*;
        match source {
            Control {
                binding,
                body,
                span,
            } => {
                let id = binding.clone();
                let span = *span;
                let stmt = std::mem::replace(body.as_mut(), M::poison());
                let body = self.scope(vec![stmt]).expect("checked value block");
                self.pending.push(Stmt::ValueBlock {
                    binding: id.clone(),
                    body,
                });
                *source = Result {
                    value: ExprResult::Variable { id, span },
                    span,
                };
            }
            Repack { source, extra, .. } => {
                self.hoist(&mut source.source);
                if let Some(input) = extra {
                    self.hoist(&mut input.source)
                }
            }
            BoundCall { base, values, .. }
            | IndirectCall {
                pointer: base,
                values,
                ..
            } => {
                self.hoist(base);
                self.hoist_arguments(values);
            }
            Composite { operands, .. } => {
                for operand in operands {
                    self.hoist(operand)
                }
            }
            Unary { input, .. } | Member { base: input, .. } | Deref { source: input, .. } => {
                self.hoist(input)
            }
            Prepared(input, _) | Union { payload: input, .. } => self.hoist(&mut input.source),
            Call { values, .. } | Aggregate { values, .. } | Intrinsic { values, .. } => {
                self.hoist_arguments(values)
            }
            Index { base, index, .. } => {
                self.hoist(base);
                self.hoist(&mut index.source);
            }
            Result { .. }
            | FunctionAddress { .. }
            | String { .. }
            | WideInt { .. }
            | Todo { .. } => {}
        }
    }

    fn hoist_arguments(&mut self, values: &mut [OperandInput<M>]) {
        let Some(last) = values.iter().rposition(|v| v.source.has_control()) else {
            return;
        };
        for (i, value) in values.iter_mut().enumerate().take(last + 1) {
            if i < last
                && let Some(ty) = value.target
            {
                // Evaluate earlier arguments before the next branch can mutate their sources.
                let initializer = self.append_operand(value.clone());
                let span = self.span(initializer);
                let binding = VariableId {
                    name: format!("$arg.{}", initializer.0),
                    ty,
                    declaration: span,
                    constant: false,
                };
                self.pending.push(Stmt::Declare {
                    binding: binding.clone(),
                    initializer,
                });
                value.source = OperandSource::Result {
                    value: ExprResult::Variable { id: binding, span },
                    span,
                };
                value.transfer = Some(Transfer::Move { ty });
            } else {
                self.hoist(&mut value.source)
            }
        }
    }

    pub fn scope(&mut self, statements: Vec<M::Statement>) -> Result<Vec<Stmt<M>>, ElirError> {
        let outer = std::mem::take(&mut self.pending);
        let mut result = Vec::with_capacity(statements.len());
        for stmt in statements {
            let stmt = M::lower_statement(self, stmt)?;
            result.append(&mut self.pending);
            result.push(stmt);
        }
        self.pending = outer;
        Ok(result)
    }

    pub fn while_loop(
        &mut self,
        condition: Expr,
        body: Vec<Stmt<M>>,
        boolean: M::TypeIndex,
    ) -> Stmt<M> {
        if self.pending.is_empty() {
            Stmt::While { condition, body }
        } else {
            // Reevaluate the full condition, including its scopes, after continue.
            let mut steps = std::mem::take(&mut self.pending);
            steps.push(Stmt::If {
                condition,
                then_branch: body,
                else_branch: Some(vec![Stmt::Break]),
            });
            let span = self.span(condition);
            let always = self.append_operand(OperandInput {
                source: OperandSource::Result {
                    value: ExprResult::Const {
                        literal: M::truth(boolean),
                        span,
                    },
                    span,
                },
                target: None,
                transfer: None,
            });
            Stmt::While {
                condition: always,
                body: steps,
            }
        }
    }
    pub fn initialize_global(&mut self, variable: VariableId<M>, initializer: OperandInput<M>) {
        let target_type = variable.ty;
        let span = variable.declaration;
        let target = self.append_operand(OperandInput {
            source: OperandSource::Result {
                value: ExprResult::Global { id: variable, span },
                span,
            },
            target: None,
            transfer: None,
        });
        let value = self.append_operand(initializer);
        self.ir.statements_mut().append(&mut self.pending);
        self.ir.statements_mut().push(Stmt::Assign {
            left: target,
            right: value,
            target_type,
        });
    }
}

/// A resource transfer consumes a place or a value block with a hidden binding.
pub fn move_source<M: Model>(operand: &OperandSource<M>) -> bool {
    matches!(
        operand,
        OperandSource::Result {
            value: ExprResult::Variable { .. } | ExprResult::Global { .. },
            ..
        } | OperandSource::Control { .. }
            | OperandSource::Member { .. }
            | OperandSource::Index { .. }
            | OperandSource::Deref { .. }
    )
}
