//! Linear body construction, graph analysis and traversal.
pub use mlc_core::ir::*;
use mlc_syntax::{operators::Operator, parser::out::Span};
use std::ops::Range;
mod body;
pub use body::{Body, LowerStatements, move_source};
pub mod graph;
mod lower;
mod tail_return;
pub mod visitor;
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExpressionInfo<M: Model> {
    block_temporaries: bool,
    result: ExprResult<M>,
    span: Span,
    temps: Range<usize>,
    instructions: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinearBody<M: Model> {
    pub contract: M::Contract,
    pub return_type: Option<M::TypeIndex>,
    pub guard_divide: bool,
    pub source_file: Option<mlc_core::FileId>,
    instructions: Vec<ExprInst<M>>,
    statements: Vec<Stmt<M>>,
    temp_count: usize,
    expressions: Vec<ExpressionInfo<M>>,
    pub parameters: Vec<VariableId<M>>,
}

impl<M: Model> Default for LinearBody<M> {
    fn default() -> Self {
        Self {
            contract: Default::default(),
            return_type: None,
            guard_divide: false,
            source_file: None,
            instructions: vec![],
            statements: vec![],
            temp_count: 0,
            expressions: vec![],
            parameters: vec![],
        }
    }
}
impl<M: Model> LinearBody<M> {
    pub fn retain_temporaries(&mut self, expr: Expr) {
        self.expressions[expr.0].block_temporaries = true;
    }
    pub fn append_normalized(&mut self, input: OperandInput<M>) -> Expr {
        let start = self.instructions.len();
        let temp_start = self.temp_count;
        let (result, span) = self.lower_input(input);
        let index = self.expressions.len();
        self.expressions.push(ExpressionInfo {
            block_temporaries: false,
            result,
            span,
            temps: temp_start..self.temp_count,
            instructions: start..self.instructions.len(),
        });
        Expr(index)
    }

    /// Lowered compound assignments retain the place until their synthetic block ends.
    pub fn block_temporaries(&self, expr: Expr) -> bool {
        self.expressions[expr.0].block_temporaries
    }

    pub fn range(&self, expr: Expr) -> Range<usize> {
        self.expressions[expr.0].instructions.clone()
    }

    pub fn temp_range(&self, expr: Expr) -> Range<usize> {
        self.expressions[expr.0].temps.clone()
    }

    pub fn span(&self, expr: Expr) -> Span {
        self.expressions[expr.0].span
    }

    pub fn result(&self, expr: Expr) -> &ExprResult<M> {
        &self.expressions[expr.0].result
    }

    pub fn visit_globals(&self, mut visit: impl FnMut(&VariableId<M>)) {
        let mut record = |value: &ExprResult<M>| {
            if let ExprResult::Global { id, .. } = value {
                visit(id);
            }
            None::<()>
        };
        for inst in &self.instructions {
            inst.find_operand(&mut record);
        }
        for expr in &self.expressions {
            record(&expr.result);
        }
    }

    pub fn global_read(&self, value: Expr) -> Option<Span> {
        self.result(value).mutable_global_span().or_else(|| {
            self.instructions(value)
                .iter()
                .find_map(ExprInst::mutable_global_span)
        })
    }

    pub fn mutable_global_span(&self) -> Option<Span> {
        self.instructions
            .iter()
            .find_map(ExprInst::mutable_global_span)
            .or_else(|| {
                self.expressions
                    .iter()
                    .find_map(|expr| expr.result.mutable_global_span())
            })
    }

    /// Source parameters in declaration order, including the receiver first when present.
    pub fn parameters(&self) -> &[VariableId<M>] {
        &self.parameters
    }

    pub fn statements(&self) -> &[Stmt<M>] {
        &self.statements
    }

    pub fn statements_mut(&mut self) -> &mut Vec<Stmt<M>> {
        &mut self.statements
    }

    pub fn expressions(&self) -> impl Iterator<Item = Expr> + '_ {
        (0..self.expressions.len()).map(Expr)
    }

    /// Replace a proven pure expression with a scalar and discard its instructions.
    pub fn fold_scalars(&mut self, constants: Vec<(Expr, M::ConstValue)>) {
        let mut keep = vec![true; self.instructions.len()];
        for (expression, literal) in constants {
            let info = &mut self.expressions[expression.0];
            keep[info.instructions.clone()].fill(false);
            info.result = ExprResult::Const {
                literal,
                span: info.span,
            };
        }
        self.retain_instructions(|index, _| keep[index]);
    }

    pub fn retain_instructions(&mut self, mut keep: impl FnMut(usize, &ExprInst<M>) -> bool) {
        let original = std::mem::take(&mut self.instructions);
        let mut boundaries = Vec::with_capacity(original.len() + 1);
        for (offset, instruction) in original.into_iter().enumerate() {
            boundaries.push(self.instructions.len());
            if keep(offset, &instruction) {
                self.instructions.push(instruction);
            }
        }
        boundaries.push(self.instructions.len());
        self.remap_instruction_offsets(&boundaries);
    }

    /// Insert before existing instructions. A jump to an instruction also runs its insertions.
    pub fn insert_instructions_before(&mut self, mut insertions: Vec<(usize, ExprInst<M>)>) {
        if insertions.is_empty() {
            return;
        }
        insertions.sort_by_key(|(offset, _)| *offset);
        let mut insertions = insertions.into_iter().peekable();
        let original = std::mem::take(&mut self.instructions);
        let mut boundaries = Vec::with_capacity(original.len() + 1);
        for (offset, instruction) in original.into_iter().enumerate() {
            boundaries.push(self.instructions.len());
            while let Some((_, inserted)) = insertions.next_if(|(position, _)| *position == offset)
            {
                self.instructions.push(inserted);
            }
            self.instructions.push(instruction);
        }
        assert!(
            insertions.next().is_none(),
            "invalid instruction insertion offset"
        );
        boundaries.push(self.instructions.len());
        self.remap_instruction_offsets(&boundaries);
    }

    fn remap_instruction_offsets(&mut self, boundaries: &[usize]) {
        for expression in &mut self.expressions {
            let range = &mut expression.instructions;
            *range = boundaries[range.start]..boundaries[range.end];
        }
        for instruction in &mut self.instructions {
            if let ExprInst::ShortCircuit { target, .. } = instruction {
                *target = boundaries[*target];
            }
        }
    }

    pub fn instructions(&self, expression: Expr) -> &[ExprInst<M>] {
        &self.instructions[self.range(expression)]
    }

    pub fn instruction_stream_mut(&mut self) -> &mut [ExprInst<M>] {
        &mut self.instructions
    }

    pub fn instruction_stream(&self) -> &[ExprInst<M>] {
        &self.instructions
    }

    pub fn temp_count(&self) -> usize {
        self.temp_count
    }

    pub fn push_instruction(&mut self, instruction: ExprInst<M>) {
        self.instructions.push(instruction)
    }

    fn temp(&mut self) -> TempId {
        let id = TempId(self.temp_count);
        self.temp_count += 1;
        id
    }

    pub fn get_instructions(&self) -> &Vec<ExprInst<M>> {
        &self.instructions
    }
}

/// Evaluation order for a checked composite. Operand indices refer to its member list.
pub enum InfixStep<'a> {
    Operand(usize),
    BeforeRight(&'a Operator),
    Apply(&'a Operator),
}

pub fn infix_steps(operators: &[Operator]) -> Vec<InfixStep<'_>> {
    let mut steps = Vec::with_capacity(1 + operators.len() * 3);
    let mut pending: Vec<&Operator> = Vec::new();
    steps.push(InfixStep::Operand(0));
    for (index, op) in operators.iter().enumerate() {
        while pending
            .last()
            .is_some_and(|left| left.precedence() >= op.precedence())
        {
            steps.push(InfixStep::Apply(pending.pop().unwrap()));
        }
        steps.push(InfixStep::BeforeRight(op));
        steps.push(InfixStep::Operand(index + 1));
        pending.push(op);
    }
    steps.extend(pending.into_iter().rev().map(InfixStep::Apply));
    steps
}
