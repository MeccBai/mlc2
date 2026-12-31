use super::*;
use crate::ast::statement::{MatchPattern, Statement};

impl mlc_elir::LowerStatements for CompilerModel {
    fn poison() -> Statement {
        Statement::Poison
    }
    fn truth(boolean: TypeIndex) -> ConstValue {
        ConstValue {
            value: "true".into(),
            ty: boolean,
        }
    }
    fn lower_statement(builder: &mut LinearBody, stmt: Statement) -> Result<Stmt, ElirError> {
        Ok(match stmt {
            Statement::Initialize(var, input, _) => Stmt::Initialize {
                binding: var.as_ref().into(),
                initializer: builder.append_operand(input),
            },
            Statement::SourcePosition(span) => Stmt::SourcePosition(span),
            Statement::LoweringError(error) => return Err(error),
            Statement::Poison => unreachable!("poisoned statement reached linear lowering"),
            Statement::CompoundPlace(var, place) => {
                let initializer = builder.append_operand(place);
                builder.retain_temporaries(initializer);
                Stmt::Declare {
                    binding: var.as_ref().into(),
                    initializer,
                }
            }
            Statement::VariableDecl(var, initializer) => Stmt::Declare {
                binding: var.as_ref().into(),
                initializer: builder.append_operand(initializer),
            },
            Statement::Assignment(assign) => {
                let target_type = assign.target_type;
                Stmt::Assign {
                    left: builder.append_operand(assign.variable),
                    right: builder.append_operand(assign.value),
                    target_type,
                }
            }
            // A void macro expands to a scope without a value slot.
            Statement::Evaluate(OperandInput {
                source: OperandSource::Control { binding, body, .. },
                ..
            }) if binding.ty.is_empty() => Self::lower_statement(builder, *body)?,
            Statement::Evaluate(input) => Stmt::Evaluate(builder.append_operand(input)),
            Statement::ReturnBlock(stmt) => {
                let value = stmt.value.map(|value| builder.append_operand(value));
                Stmt::Return(value)
            }
            Statement::IfBlock(stmt) => Stmt::If {
                condition: builder.append_operand(stmt.condition),
                then_branch: builder.scope(stmt.then_branch)?,
                else_branch: stmt
                    .else_branch
                    .map(|body| builder.scope(body))
                    .transpose()?,
            },
            Statement::WhileBlock(stmt) => {
                let condition = builder.append_operand(stmt.condition);
                let body = builder.scope(stmt.stmts)?;
                builder.while_loop(condition, body, stmt.boolean)
            }
            Statement::ForBlock(stmt) => Stmt::For {
                init: stmt
                    .init
                    .map(|init| Self::lower_statement(builder, *init).map(Box::new))
                    .transpose()?,
                condition: builder.append_operand(stmt.condition),
                body: builder.scope(stmt.stmts)?,
                execution: stmt
                    .execution
                    .map(|exec| Self::lower_statement(builder, *exec).map(Box::new))
                    .transpose()?,
            },
            Statement::MatchBlock(stmt) => Stmt::Match {
                value: builder.append_operand(stmt.value),
                branches: stmt
                    .branches
                    .into_iter()
                    .map(|(pattern, body)| {
                        let value = match pattern {
                            MatchPattern::Default => None,
                            MatchPattern::Value(value) => Some(builder.append_operand(value)),
                        };
                        Ok((value, builder.scope(body)?))
                    })
                    .collect::<Result<_, ElirError>>()?,
            },
            Statement::VariantMatch(stmt) => Stmt::VariantMatch {
                owned: stmt.owned,
                value: builder.append_operand(stmt.value),
                owner: stmt.owner,
                branches: stmt
                    .branches
                    .into_iter()
                    .map(|(tag, binding, body)| {
                        Ok((tag, binding.as_ref().into(), builder.scope(body)?))
                    })
                    .collect::<Result<_, ElirError>>()?,
                default: stmt.default.map(|body| builder.scope(body)).transpose()?,
            },
            Statement::AnonymousBlock(stmt) => Stmt::Block(builder.scope(stmt.statements)?),
            Statement::Break => Stmt::Break,
            Statement::Continue => Stmt::Continue,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_control_value_is_lowered_before_assignment() {
        let mut body = LinearBody::default();
        let span = (1..4).into();
        let id = VariableId {
            name: "global".into(),
            ty: TypeIndex::empty(),
            declaration: span,
            constant: false,
        };
        let input = OperandInput {
            source: OperandSource::Control {
                binding: VariableId {
                    name: "$result".into(),
                    ..id.clone()
                },
                body: Box::new(Statement::SourcePosition(span)),
                span,
            },
            target: None,
            transfer: None,
        };
        body.initialize_global(id, input);
        assert!(matches!(
            body.statements(),
            [Stmt::ValueBlock { .. }, Stmt::Assign { .. }]
        ));
    }

    #[test]
    fn trailing_source_positions_do_not_hide_branch_returns() {
        let mut body = LinearBody::default();
        body.statements_mut().push(Stmt::If {
            condition: Expr(0),
            then_branch: vec![Stmt::Return(None)],
            else_branch: None,
        });
        body.statements_mut()
            .push(Stmt::SourcePosition((1..4).into()));
        assert!(!body.tail_returns(|_| false));
        let Stmt::If { else_branch, .. } = &mut body.statements_mut()[0] else {
            unreachable!()
        };
        *else_branch = Some(vec![Stmt::Return(None)]);
        assert!(body.tail_returns(|_| false));
    }
}
