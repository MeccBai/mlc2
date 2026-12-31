//! GSIR target. Specialization uses the same typed operand builders as ordinary
//! functions. Existing lowering retains ownership of calls, declaration
//! initializers, assignments and type-directed forms such as for and match.
use super::{Body, Config, Resolution, Span, TypeIndex};
use crate::ast::statement::StatementBuilder;
use crate::ast::symbols::StatementScope;
use crate::ast::{
    linear::{OperandInput, build},
    statement::{
        AnonymousBlock, BranchRecipe, IfStatement, ReturnStatement, Statement, WhileStatement,
    },
    symbols::SupperScopeType,
    types::base_type::DataType,
};
use mlc_expression::{Bound, Slot};
use mlc_gsir::Pattern;
use mlc_gsir::{Block, Operand, Operation, Region};

struct Frame<'a> {
    config: &'a mut Config,
    symbols: &'a mut dyn Resolution,
    context: &'a mut dyn StatementScope,

    bound: &'a Bound<'a>,
    cache_declarations: bool,
}

/// The statement builder installs a loop element or variant payload before
/// invoking this block. Sibling arms can bind the same slot to different types.
struct Nested<'a> {
    block: &'a Block,
    bound: &'a Bound<'a>,
    cache_declarations: bool,
}

impl mlc_statement::StatementBody for Nested<'_> {
    fn lower(
        self,
        config: &mut Config,
        symbols: &mut dyn Resolution,
        context: &mut dyn StatementScope,
    ) -> Vec<Statement> {
        let mut frame = Frame {
            config,
            symbols,
            context,

            bound: self.bound,
            cache_declarations: self.cache_declarations,
        };
        self.block.interpret(&mut frame).unwrap_or_else(|| {
            config.propagate_poison();
            vec![Statement::Poison]
        })
    }
}

impl Frame<'_> {
    fn resolve(
        &mut self,
        operand: &Operand,
        target: Option<TypeIndex>,
    ) -> Option<build::ResolvedOperand> {
        let expr = self.bound.input(operand);
        match target {
            Some(ty) => build::resolve_as(self.config, expr, ty, self.symbols, Some(self.context)),
            None => build::resolve(self.config, expr, self.symbols, Some(self.context)),
        }
        .ok()
    }

    fn emit_one(&mut self, operation: &Operation, span: Span) -> Option<Statement> {
        let nested = |block| Nested {
            block,
            bound: self.bound,
            cache_declarations: self.cache_declarations,
        };
        match operation {
            Operation::Declare { slot, variable } => {
                let stmt = StatementBuilder::create_variable(
                    self.config,
                    mlc_statement::variable::Variable {
                        name: variable.name.clone(),
                        name_span: variable.name_span,
                        ty: variable.ty.clone(),
                        value_type: variable.value_type,
                        initializer: self.bound.input(&variable.initializer),
                    },
                    self.symbols,
                    Some(self.context),
                );
                if self.cache_declarations
                    && let Some(binding) = self.context.lookup(&variable.name)
                {
                    self.bound.slots[*slot]
                        .binding
                        .set(binding.clone())
                        .unwrap();
                }
                Some(stmt)
            }
            Operation::Evaluate(operand) | Operation::Tail(operand) => {
                let input = build::evaluate(
                    self.config,
                    self.bound.input(operand),
                    self.symbols,
                    Some(self.context),
                )
                .ok()?;
                Some(Statement::Evaluate(input))
            }
            Operation::Return(Some(operand)) if self.bound.returns.is_some() => {
                let value = self.resolve(operand, self.bound.returns)?;
                let (input, _) = build::prepare(
                    self.config,
                    value,
                    self.bound.returns.unwrap(),
                    operand.1,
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
                let expr = operand.as_ref().map(|o| self.bound.input(o));
                Some(StatementBuilder::create_return(
                    self.config,
                    expr,
                    self.symbols,
                    Some(self.context),
                    span,
                ))
            }
            Operation::Assign { target, op, value } => {
                let value = self.bound.input(value);
                Some(StatementBuilder::create_assignment(
                    self.config,
                    self.bound.input(target),
                    value,
                    self.symbols,
                    Some(self.context),
                    span,
                    op.clone(),
                ))
            }
            Operation::Yield(value) => {
                let value = self.bound.input(value);
                Some(StatementBuilder::create_yield(
                    self.config,
                    value,
                    self.symbols,
                    Some(self.context),
                ))
            }
            Operation::Break | Operation::Continue => Some(StatementBuilder::create_loop_exit(
                self.config,
                matches!(operation, Operation::Break),
                Some(self.context),
                span,
            )),
            Operation::For {
                binding,
                mode,
                iterator,
                body,
                ..
            } => {
                let iterator = self.bound.input(iterator);
                Some(StatementBuilder::create_for(
                    self.config,
                    binding.clone(),
                    *mode,
                    iterator,
                    nested(body),
                    self.symbols,
                    Some(self.context),
                ))
            }
            Operation::Match { value, branches } => {
                let value = self.bound.input(value);
                let arms = branches
                    .iter()
                    .map(|(p, b)| {
                        (
                            match p {
                                Pattern::Default => None,
                                Pattern::Expression(e) => Some(self.bound.input(e)),
                            },
                            nested(b),
                        )
                    })
                    .collect();
                Some(StatementBuilder::create_match(
                    self.config,
                    value,
                    arms,
                    self.symbols,
                    Some(self.context),
                ))
            }
            Operation::VariantMatch {
                kind,
                binding,
                value,
                branches,
                ..
            } => {
                let value = self.bound.input(value);
                let arms = branches
                    .iter()
                    .map(|(p, b)| (p.clone(), nested(b)))
                    .collect();
                Some(StatementBuilder::create_variant_match(
                    self.config,
                    *kind,
                    binding.clone(),
                    value,
                    arms,
                    self.symbols,
                    Some(self.context),
                ))
            }
            Operation::Environment { bindings, body } => Some(mlc_statement::environment::build(
                self.config,
                bindings
                    .iter()
                    .map(|b| ((b.name.clone(), b.name_span), self.bound.input(&b.value))),
                nested(body),
                self.symbols,
                Some(self.context),
                span,
            )),
        }
    }
}

impl mlc_gsir::Target for Frame<'_> {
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
            build::condition_input(self.config, value, operand.1, self.symbols).ok()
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
    let names = template.slot_names();
    let slots = names.iter().map(|name| Slot::new(name)).collect::<Vec<_>>();
    for (slot, name) in slots.iter().zip(template.parameters()) {
        if let Some(binding) = context.lookup(name) {
            slot.binding.set(binding.clone()).unwrap();
        }
    }
    let returns = symbols.enclosing_return_type(Some(context)).unwrap();
    let mut frame = Frame {
        config,
        symbols,
        context,
        bound: &Bound::new(&slots, returns, lower_control),
        cache_declarations: true,
    };
    let statements = template.interpret(&mut frame).unwrap_or_else(|| {
        config.propagate_poison();
        vec![Statement::Poison]
    });
    (statements, template.tail())
}
fn lower_control(
    bound: &Bound<'_>,
    instruction: &mlc_gsir::Instruction,
    span: Span,
    config: &mut Config,
    symbols: &mut dyn Resolution,
    context: &mut dyn StatementScope,
) -> Statement {
    // The child scope inherits outer bindings. A list expansion can lower this
    // same instruction several times with distinct local bindings.

    let mut frame = Frame {
        config,
        symbols,
        context,
        bound,
        cache_declarations: false,
    };
    instruction.interpret(&mut frame, span).unwrap_or_else(|| {
        config.propagate_poison();
        Statement::Poison
    })
}
