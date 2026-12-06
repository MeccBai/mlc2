use super::*;
use crate::ast::statement::{MatchPattern, Statement};

impl LinearBody {
    pub(super) fn scope(&mut self, statements: Vec<Statement>) -> Result<Vec<Stmt>, EirError> {
        statements
            .into_iter()
            .map(|stmt| self.statement(stmt))
            .collect()
    }

    fn statement(&mut self, stmt: Statement) -> Result<Stmt, EirError> {
        Ok(match stmt {
            Statement::SourcePosition(span) => Stmt::SourcePosition(span),
            Statement::LoweringError(error) => return Err(error),
            Statement::Poison => unreachable!("poisoned statement reached linear lowering"),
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
                if self.first_value_return.is_none()
                    && let Some(value) = value
                    && !matches!(
                        self.instructions(value),
                        [.., ExprInst::Todo { .. }, ExprInst::Result { .. }]
                    )
                {
                    self.first_value_return = Some(value);
                }
                Stmt::Return(value)
            }
            Statement::IfBlock(stmt) => Stmt::If {
                condition: self.append_operand(stmt.condition),
                then_branch: self.scope(stmt.then_branch)?,
                else_branch: stmt.else_branch.map(|body| self.scope(body)).transpose()?,
            },
            Statement::WhileBlock(stmt) => Stmt::While {
                condition: self.append_operand(stmt.condition),
                body: self.scope(stmt.stmts)?,
            },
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
