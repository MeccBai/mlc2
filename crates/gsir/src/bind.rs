use super::*;
use mlc_syntax::parser::out::{TempMatchPattern, TempStmt};
mod expression;

impl Body {
    /// Macro-origin scopes and preconditions have their own visibility,
    /// diagnostics and statement-boundary rules. Leave these to their owner.
    pub fn bind(scope: &Scope, names: &[String]) -> Option<Self> {
        let mut binder = Binder {
            visible: names
                .iter()
                .enumerate()
                .map(|(slot, name)| (name.as_str(), slot))
                .collect(),
            slots: names.to_vec(),
        };
        let block = binder.block(scope)?;
        Some(Self {
            parameters: names.len(),
            slots: binder.slots,
            block,
        })
    }
}

struct Binder<'a> {
    visible: Vec<(&'a str, usize)>,
    slots: Vec<String>,
}

impl<'a> Binder<'a> {
    fn slot(&mut self, name: &str) -> usize {
        let slot = self.slots.len();
        self.slots.push(name.to_owned());
        slot
    }

    fn bound_block(&mut self, scope: &'a Scope, name: &'a str, slot: usize) -> Option<Block> {
        self.visible.push((name, slot));
        let block = self.block(scope);
        self.visible.pop();
        block
    }

    fn block(&mut self, scope: &'a Scope) -> Option<Block> {
        if scope.origin.is_some() {
            return None;
        }
        let start = self.visible.len();
        let mut instructions = Vec::with_capacity(scope.statements.len());
        for (stmt, span) in &scope.statements {
            instructions.push((self.instruction(stmt)?, *span));
        }
        self.visible.truncate(start);
        Some(Block(instructions))
    }

    fn instruction(&mut self, stmt: &'a TempStmt) -> Option<Instruction> {
        Some(match stmt {
            TempStmt::Precheck { .. }
            | TempStmt::MacroAssert(_)
            | TempStmt::MacroFor { .. }
            | TempStmt::StaticIf { .. }
            | TempStmt::StaticMatch { .. }
            | TempStmt::MacroSelect { .. }
            | TempStmt::MacroContain { .. }
            | TempStmt::MacroPanic(_) => return None,
            TempStmt::Variable(variable) => {
                // A declaration is visible only after its initializer.
                let initializer = self.operand(&variable.initializer)?;
                let slot = self.slot(&variable.name);
                self.visible.push((&variable.name, slot));
                Instruction::Emit(Operation::Declare {
                    slot,
                    variable: Box::new(Variable {
                        name: variable.name.clone(),
                        name_span: variable.name_span,
                        attributes: variable.attributes.clone(),
                        exported: variable.exported,
                        value_type: variable.value_type,
                        ty: variable.ty.clone(),
                        initializer,
                    }),
                })
            }
            TempStmt::Return(expr) => Instruction::Emit(Operation::Return(match expr {
                Some(expr) => Some(self.operand(expr)?),
                None => None,
            })),
            TempStmt::Expression(expr) => {
                Instruction::Emit(Operation::Evaluate(self.operand(expr)?))
            }
            TempStmt::Tail(expr) => Instruction::Emit(Operation::Tail(self.operand(expr)?)),
            TempStmt::If {
                condition,
                then_scope,
                else_scope,
            } => Instruction::Branch {
                condition: self.operand(condition)?,
                yes: self.block(then_scope)?,
                no: match else_scope {
                    Some(scope) => Some(self.block(scope)?),
                    None => None,
                },
            },
            TempStmt::While { condition, scope } => Instruction::Loop {
                condition: self.operand(condition)?,
                body: self.block(scope)?,
            },
            TempStmt::Anonymous(scope) => Instruction::Scope(self.block(scope)?),
            TempStmt::Assignment { target, value }
            | TempStmt::CompoundAssignment { target, value, .. } => {
                Instruction::Emit(Operation::Assign {
                    target: Box::new(self.operand(target)?),
                    op: if let TempStmt::CompoundAssignment { op, .. } = stmt {
                        Some(op.clone())
                    } else {
                        None
                    },
                    value: self.operand(value)?,
                })
            }
            TempStmt::Yield(expr) => Instruction::Emit(Operation::Yield(self.operand(expr)?)),
            TempStmt::Break => Instruction::Emit(Operation::Break),
            TempStmt::Continue => Instruction::Emit(Operation::Continue),
            TempStmt::For {
                binding,
                mode,
                iterator,
                scope,
            } => {
                let slot = self.slot(&binding.0);
                Instruction::Emit(Operation::For {
                    slot,
                    binding: binding.clone(),
                    mode: *mode,
                    iterator: self.operand(iterator)?,
                    body: self.bound_block(scope, &binding.0, slot)?,
                })
            }
            TempStmt::Match { value, branches } => Instruction::Emit(Operation::Match {
                value: self.operand(value)?,
                branches: branches
                    .iter()
                    .map(|(p, b)| {
                        let pattern = match p {
                            TempMatchPattern::Default => Pattern::Default,
                            TempMatchPattern::Expression(value) => {
                                Pattern::Expression(self.operand(value)?)
                            }
                        };
                        Some((pattern, self.block(b)?))
                    })
                    .collect::<Option<_>>()?,
            }),
            TempStmt::VariantMatch {
                kind,
                binding,
                value,
                branches,
            } => {
                let slot = self.slot(&binding.0);
                let value = self.operand(value)?;
                let branches = branches
                    .iter()
                    .map(|(pattern, scope)| {
                        let body = if pattern.is_some() {
                            self.bound_block(scope, &binding.0, slot)?
                        } else {
                            self.block(scope)?
                        };
                        Some((pattern.clone(), body))
                    })
                    .collect::<Option<_>>()?;
                Instruction::Emit(Operation::VariantMatch {
                    kind: *kind,
                    slot,
                    binding: binding.clone(),
                    value,
                    branches,
                })
            }
            TempStmt::Environment { bindings, scope } => {
                Instruction::Emit(Operation::Environment {
                    bindings: bindings
                        .iter()
                        .map(|b| {
                            Some(EnvBinding {
                                name: b.name.clone(),
                                name_span: b.name_span,
                                value: self.operand(&b.value)?,
                            })
                        })
                        .collect::<Option<_>>()?,
                    body: self.block(scope)?,
                })
            }
        })
    }
}
