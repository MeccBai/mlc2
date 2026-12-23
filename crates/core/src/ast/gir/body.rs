//! Adapter from bound GIR to the same structured statements used by ordinary
//! functions. Type conversions and ownership decisions stay in the EIR builder.
use super::{Body, Config, Resolution, Span, TypeIndex};
use crate::ast::{
    linear::{ExprResult, OperandInput, OperandSource, VariableId, build},
    semantic,
    statement::{BranchRecipe, IfStatement, ReturnStatement, Statement},
    symbols::StatementContext,
    types::base_type::DataType,
};
use crate::diagnostic::error::{CompileError, IllegalUseError};

struct Frame<'a> {
    config: &'a mut Config,
    parameters: &'a [VariableId],
    returns: TypeIndex,
    context: &'a StatementContext,
    symbols: &'a dyn Resolution,
}

impl mlc_gir::Target for Frame<'_> {
    type Value = build::ResolvedOperand;
    type Condition = OperandInput;
    type Statement = Statement;

    fn read(&mut self, slot: usize, span: Span) -> Self::Value {
        let id = &self.parameters[slot];
        self.context.lookup(&id.name).unwrap().usage.increment();
        semantic::value(
            self.config,
            self.symbols,
            span,
            id.ty,
            "parameter",
            Some(id.declaration),
        );
        let value = ExprResult::Variable {
            id: id.clone(),
            span,
        };
        build::ResolvedOperand::value(OperandSource::Result { value, span }, id.ty)
    }

    fn transfer(&mut self, value: Self::Value, span: Span) -> Option<Statement> {
        let input = build::prepare(self.config, value, self.returns, span, self.symbols);
        if self.config.take_poison() {
            return None;
        }
        let (input, _) = input.ok()?;
        Some(Statement::ReturnBlock(ReturnStatement {
            value: Some(input),
        }))
    }

    fn condition(&mut self, value: Self::Value, span: Span) -> Option<OperandInput> {
        let boolean = self.symbols.get_base(DataType::Boolean, 1, false);
        if value.ty.is_empty() || !value.ty.type_check(false, &boolean, self.symbols) {
            self.config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ExpressionMustConditional),
                span,
            );
            self.config.take_poison();
            return None;
        }
        Some(value.into_input(span).unwrap())
    }

    fn branch(
        &mut self,
        condition: OperandInput,
        then_branch: Vec<Statement>,
        else_branch: Option<Vec<Statement>>,
    ) -> Statement {
        Statement::IfBlock(IfStatement {
            condition,
            selector: BranchRecipe(None),
            then_branch,
            else_branch,
        })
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
    symbols: &dyn Resolution,
    context: &StatementContext,
    parameters: &[VariableId],
) -> Option<(Vec<Statement>, Option<Span>)> {
    if config.is_poisoned()
        || !config.const_arguments.is_empty()
        || !template
            .parameters()
            .iter()
            .eq(parameters.iter().map(|p| &p.name))
        || !parameters
            .iter()
            .all(|p| context.lookup(&p.name).is_some_and(|b| !b.is_poisoned()))
    {
        return None;
    }
    let returns = Statement::enclosing_return_type(Some(context), symbols)??;
    let mut frame = Frame {
        config,
        parameters,
        returns,
        context,
        symbols,
    };
    // None on the outer API means the template cannot be used. Diagnosed
    // errors must not re-enter the syntax path and report a second time.
    let statements = template.interpret(&mut frame).unwrap_or_else(|| {
        config.propagate_poison();
        vec![Statement::Poison]
    });
    Some((statements, template.tail()))
}
