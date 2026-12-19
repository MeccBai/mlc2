use super::*;
use crate::ast::statement::{MatchPattern, Statement};

impl LinearBody {
    // Normalize structured operands before allocating any linear instruction indices.
    pub(super) fn hoist(&mut self, source: &mut OperandSource) {
        use OperandSource::*;
        match source {
            Control {
                binding,
                body,
                span,
            } => {
                let id = binding.clone();
                let span = *span;
                let stmt = std::mem::replace(body.as_mut(), Statement::Poison);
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

    fn hoist_arguments(&mut self, values: &mut [OperandInput]) {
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

    pub(super) fn scope(&mut self, statements: Vec<Statement>) -> Result<Vec<Stmt>, EirError> {
        let outer = std::mem::take(&mut self.pending);
        let mut result = Vec::with_capacity(statements.len());
        for stmt in statements {
            let stmt = self.statement(stmt)?;
            result.append(&mut self.pending);
            result.push(stmt);
        }
        self.pending = outer;
        Ok(result)
    }

    fn statement(&mut self, stmt: Statement) -> Result<Stmt, EirError> {
        Ok(match stmt {
            Statement::Initialize(var, input, _) => Stmt::Initialize {
                binding: var.as_ref().into(),
                initializer: self.append_operand(input),
            },
            Statement::SourcePosition(span) => Stmt::SourcePosition(span),
            Statement::LoweringError(error) => return Err(error),
            Statement::Poison => unreachable!("poisoned statement reached linear lowering"),
            Statement::CompoundPlace(var, place) => {
                let initializer = self.append_operand(place);
                self.expressions[initializer.0].block_temporaries = true;
                Stmt::Declare {
                    binding: var.as_ref().into(),
                    initializer,
                }
            }
            Statement::VariableDecl(var, initializer) => Stmt::Declare {
                binding: var.as_ref().into(),
                initializer: self.append_operand(initializer),
            },
            Statement::Assignment(assign) => {
                let target_type = assign.target_type;
                Stmt::Assign {
                    left: self.append_operand(assign.variable),
                    right: self.append_operand(assign.value),
                    target_type,
                }
            }
            Statement::Evaluate(input) => Stmt::Evaluate(self.append_operand(input)),
            Statement::ReturnBlock(stmt) => {
                let value = stmt.value.map(|value| self.append_operand(value));
                Stmt::Return(value)
            }
            Statement::IfBlock(stmt) => Stmt::If {
                condition: self.append_operand(stmt.condition),
                then_branch: self.scope(stmt.then_branch)?,
                else_branch: stmt.else_branch.map(|body| self.scope(body)).transpose()?,
            },
            Statement::WhileBlock(stmt) => {
                let condition = self.append_operand(stmt.condition);
                let body = self.scope(stmt.stmts)?;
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
                                literal: ConstValue {
                                    value: "true".into(),
                                    ty: stmt.boolean,
                                },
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
            Statement::ForBlock(stmt) => Stmt::For {
                init: stmt
                    .init
                    .map(|init| self.statement(*init).map(Box::new))
                    .transpose()?,
                condition: self.append_operand(stmt.condition),
                body: self.scope(stmt.stmts)?,
                execution: stmt
                    .execution
                    .map(|exec| self.statement(*exec).map(Box::new))
                    .transpose()?,
            },
            Statement::MatchBlock(stmt) => Stmt::Match {
                value: self.append_operand(stmt.value),
                branches: stmt
                    .branches
                    .into_iter()
                    .map(|(pattern, body)| {
                        let value = match pattern {
                            MatchPattern::Default => None,
                            MatchPattern::Value(value) => Some(self.append_operand(value)),
                        };
                        Ok((value, self.scope(body)?))
                    })
                    .collect::<Result<_, EirError>>()?,
            },
            Statement::VariantMatch(stmt) => Stmt::VariantMatch {
                owned: stmt.owned,
                value: self.append_operand(stmt.value),
                owner: stmt.owner,
                branches: stmt
                    .branches
                    .into_iter()
                    .map(|(tag, binding, body)| {
                        Ok((tag, binding.as_ref().into(), self.scope(body)?))
                    })
                    .collect::<Result<_, EirError>>()?,
                default: stmt.default.map(|body| self.scope(body)).transpose()?,
            },
            Statement::AnonymousBlock(stmt) => Stmt::Block(self.scope(stmt.statements)?),
            Statement::Break => Stmt::Break,
            Statement::Continue => Stmt::Continue,
        })
    }
}
