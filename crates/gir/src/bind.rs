use super::*;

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
            slots: names.len(),
        };
        let block = binder.block(scope)?;
        Some(Self {
            parameters: names.to_vec(),
            slots: binder.slots,
            block,
        })
    }
}

struct Binder<'a> {
    visible: Vec<(&'a str, usize)>,
    slots: usize,
}

impl<'a> Binder<'a> {
    fn operand(&self, expr: &Spanned<TempExpr>) -> Operand {
        if let TempExpr::Path(path) = &expr.0
            && let [name] = &path.segments[..]
            && let Some(&(_, slot)) = self.visible.iter().rev().find(|(n, _)| *n == name)
        {
            return Operand::Read { slot, span: expr.1 };
        }
        Operand::Resolve(Box::new(expr.clone()))
    }

    fn block(&mut self, scope: &'a Scope) -> Option<Block> {
        if scope.origin.is_some() {
            return None;
        }
        let start = self.visible.len();
        let mut instructions = Vec::with_capacity(scope.statements.len());
        for (stmt, span) in &scope.statements {
            let op = match stmt {
                TempStmt::Precheck { .. } | TempStmt::MacroAssert(_) => return None,
                TempStmt::Variable(variable) => {
                    let slot = self.slots;
                    self.slots += 1;
                    self.visible.push((&variable.name, slot));
                    Instruction::Emit(Operation::Declare {
                        slot,
                        variable: Box::new(variable.clone()),
                    })
                }
                TempStmt::Return(expr) => Instruction::Emit(Operation::Return(
                    expr.as_ref().map(|value| self.operand(value)),
                )),
                TempStmt::Expression(expr) | TempStmt::Tail(expr) => {
                    Instruction::Emit(Operation::Evaluate(self.operand(expr)))
                }
                TempStmt::If {
                    condition,
                    then_scope,
                    else_scope,
                } => Instruction::Branch {
                    condition: self.operand(condition),
                    yes: self.block(then_scope)?,
                    no: match else_scope {
                        Some(scope) => Some(self.block(scope)?),
                        None => None,
                    },
                },
                TempStmt::While { condition, scope } => Instruction::Loop {
                    condition: self.operand(condition),
                    body: self.block(scope)?,
                },
                TempStmt::Anonymous(scope) => Instruction::Scope(self.block(scope)?),
                _ => Instruction::Emit(Operation::Lower(Box::new(stmt.clone()))),
            };
            instructions.push((op, *span));
        }
        self.visible.truncate(start);
        Some(Block(instructions))
    }
}
