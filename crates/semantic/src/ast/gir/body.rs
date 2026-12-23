//! GIR target. Specialization uses the same typed operand builders as ordinary
//! functions. Existing lowering retains ownership of calls, declaration
//! initializers, assignments and type-directed forms such as for and match.
use super::{Body, Config, Resolution, Span, TypeIndex};
use crate::ast::statement::StatementBuilder;
use crate::ast::symbols::StatementScope;
use crate::ast::{
    linear::{OperandInput, build},
    statement::{
        AnonymousBlock, Binding, BranchRecipe, IfStatement, ReturnStatement, Statement,
        WhileStatement,
    },
    symbols::SupperScopeType,
    types::base_type::DataType,
};
use crate::parser::out::{TempExpr, TempPath, TempStmt};
use mlc_gir::{Operand, Operation, Region};
use std::sync::Arc;

struct Frame<'a> {
    config: &'a mut Config,
    symbols: &'a mut dyn Resolution,
    context: &'a mut dyn StatementScope,
    returns: Option<TypeIndex>,
    names: &'a [String],
    slots: Vec<Option<Arc<Binding>>>,
}

impl Frame<'_> {
    fn resolve(
        &mut self,
        operand: &Operand,
        target: Option<TypeIndex>,
    ) -> Option<build::ResolvedOperand> {
        let expr = match operand {
            Operand::Resolve(expr) => expr.as_ref().clone(),
            Operand::Read { slot, span } => {
                if let Some(binding) = &self.slots[*slot] {
                    if binding.is_poisoned() {
                        return None;
                    }
                    binding.usage.increment();
                    return Some(build::binding_input(
                        self.config,
                        self.symbols,
                        Some(self.context),
                        binding,
                        false,
                        *span,
                    ));
                }
                // A type pack can expand away a formal name. Preserve the
                // ordinary unresolved-name diagnostic and source location.
                let name = self.names.get(*slot)?;
                (
                    TempExpr::Path(TempPath {
                        segments: vec![name.clone()],
                    }),
                    *span,
                )
            }
        };
        match target {
            Some(ty) => build::resolve_as(self.config, expr, ty, self.symbols, Some(self.context)),
            None => build::resolve(self.config, expr, self.symbols, Some(self.context)),
        }
        .ok()
    }

    fn lower(&mut self, statement: TempStmt, span: Span) -> Statement {
        StatementBuilder::build(
            self.config,
            (statement, span),
            self.symbols,
            Some(self.context),
        )
    }

    fn emit_one(&mut self, operation: &Operation, span: Span) -> Option<Statement> {
        match operation {
            Operation::Declare { slot, variable } => {
                let stmt = self.lower(TempStmt::Variable(variable.as_ref().clone()), span);
                self.slots[*slot] = self.context.lookup(&variable.name).cloned();
                Some(stmt)
            }
            Operation::Evaluate(operand) => {
                let input = self
                    .resolve(operand, None)?
                    .into_input(operand.span())
                    .ok()?;
                Some(Statement::Evaluate(input))
            }
            Operation::Return(Some(operand)) if self.returns.is_some() => {
                let value = self.resolve(operand, self.returns)?;
                let (input, _) = build::prepare(
                    self.config,
                    value,
                    self.returns.unwrap(),
                    operand.span(),
                    self.symbols,
                )
                .ok()?;
                Some(Statement::ReturnBlock(ReturnStatement {
                    value: Some(input),
                }))
            }
            // Void forwarding (including calls) and missing returns must
            // preserve create_return's behavior and diagnostics.
            Operation::Return(operand) => {
                let expr = match operand {
                    None => None,
                    Some(Operand::Resolve(expr)) => Some(expr.as_ref().clone()),
                    Some(Operand::Read { slot, span }) => {
                        let name = self.slots[*slot]
                            .as_ref()
                            .map(|b| &b.name)
                            .or_else(|| self.names.get(*slot))?;
                        Some((
                            TempExpr::Path(TempPath {
                                segments: vec![name.clone()],
                            }),
                            *span,
                        ))
                    }
                };
                Some(self.lower(TempStmt::Return(expr), span))
            }
            Operation::Lower(stmt) => Some(self.lower(stmt.as_ref().clone(), span)),
        }
    }
}

impl mlc_gir::Target for Frame<'_> {
    type Condition = (OperandInput, BranchRecipe);
    type Statement = Statement;

    fn emit(&mut self, operation: &Operation, span: Span) -> Option<Statement> {
        let statement = self.emit_one(operation, span);
        if self.config.take_poison() {
            None
        } else {
            statement
        }
    }

    fn condition(&mut self, operand: &Operand) -> Option<Self::Condition> {
        let input = self.resolve(operand, None).and_then(|value| {
            build::condition_input(self.config, value, operand.span(), self.symbols, true).ok()
        });
        if self.config.take_poison() {
            None
        } else {
            input
        }
    }

    fn enter(&mut self, region: Region) {
        self.context.push_scope(match region {
            Region::Branch => SupperScopeType::If,
            Region::Loop => SupperScopeType::While,
            Region::Anonymous => SupperScopeType::Anonymous,
        });
    }

    fn leave(&mut self) {
        self.context.pop_frame().unwrap();
    }

    fn branch(
        &mut self,
        (condition, selector): Self::Condition,
        then_branch: Vec<Statement>,
        else_branch: Option<Vec<Statement>>,
    ) -> Statement {
        Statement::IfBlock(IfStatement {
            condition,
            selector,
            then_branch,
            else_branch,
        })
    }

    fn while_loop(&mut self, (condition, _): Self::Condition, stmts: Vec<Statement>) -> Statement {
        Statement::WhileBlock(WhileStatement {
            condition,
            boolean: self.symbols.get_base(DataType::Boolean, 1, false),
            stmts,
        })
    }

    fn anonymous(&mut self, statements: Vec<Statement>) -> Statement {
        Statement::AnonymousBlock(AnonymousBlock { statements })
    }

    fn position(&mut self, span: Span) -> Option<Statement> {
        self.config
            .statement_locations()
            .then_some(Statement::SourcePosition(span))
    }
}

pub(in crate::ast) fn body(
    config: &mut Config,
    template: &Body,
    symbols: &mut dyn Resolution,
    context: &mut dyn StatementScope,
) -> (Vec<Statement>, Option<Span>) {
    if config.is_poisoned() {
        return (Vec::new(), None);
    }
    let names = template.parameters();
    let mut slots = Vec::with_capacity(template.slots());
    slots.extend(names.iter().map(|name| context.lookup(name).cloned()));
    slots.resize(template.slots(), None);
    let returns = StatementBuilder::enclosing_return_type(Some(context), symbols).unwrap();
    let mut frame = Frame {
        config,
        symbols,
        context,
        returns,
        names,
        slots,
    };
    let statements = template.interpret(&mut frame).unwrap_or_else(|| {
        config.propagate_poison();
        vec![Statement::Poison]
    });
    (statements, template.tail())
}
