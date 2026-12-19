//! Function-local expression instructions with structured statement boundaries.
pub(super) mod build;
pub(crate) use build::const_arguments;
mod call_graph;
pub(super) mod check;
mod globals;
pub mod visitor;
pub use call_graph::{CallGraph, CallSite, Callable};
mod lower;
pub(in crate::ast) mod operands;
mod statements;
pub(super) mod tail_return;
use mlc_syntax::operators::Operator;

use std::ops::Range;

/// Constant record of callable addresses with an optional drop adapter.
pub struct FunctionRecord<'a> {
    pub exported: bool,
    pub name: &'a str,
    pub methods: &'a [InterfaceIndex],
    pub release: Option<ReleaseAdapter>,
}
pub struct ReleaseAdapter {
    pub ty: TypeIndex,
    pub count_field: Option<usize>,
}

/// How a returned loan reaches a caller's argument.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum ReturnOrigin {
    Direct(usize),
    Stored(usize),
}

/// Relative paths are independent of a function's local variable and loan ids.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum SourceStep {
    Field(usize),
    Index(Option<usize>),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct ReturnSource {
    pub origin: ReturnOrigin,
    pub input: Vec<SourceStep>,
    pub output: Vec<SourceStep>,
}

impl From<ReturnOrigin> for ReturnSource {
    fn from(origin: ReturnOrigin) -> Self {
        Self {
            origin,
            input: Vec::new(),
            output: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GlobalInitializers {
    pub static_values: std::collections::HashMap<String, ConstantData>,
    pub body: LinearBody,
}

use crate::ast::{
    FuncIndex, TypeIndex, arena::InterfaceIndex, operand::ConstValue, statement::Binding,
};
use crate::parser::out::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Expr(usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TempId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExprIdent {
    pub id: TempId,
    pub ty: TypeIndex,
    pub writable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transfer {
    Move { ty: TypeIndex },
    RefCopy { ty: TypeIndex, mutable: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperandInput {
    pub source: OperandSource,
    pub target: Option<TypeIndex>,
    pub transfer: Option<Transfer>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperandSource {
    Control {
        binding: VariableId,
        body: Box<crate::ast::statement::Statement>,
        span: Span,
    },
    /// Project or bind fields without duplicating a receiver expression.
    Repack {
        source: Box<OperandInput>,
        owner: TypeIndex,
        target: TypeIndex,
        reborrow: Option<bool>,
        fields: Vec<(usize, TypeIndex)>,
        extra: Option<Box<OperandInput>>,
        span: Span,
    },
    BoundCall {
        base: Box<OperandSource>,
        owner: TypeIndex,
        data: TypeIndex,
        mutable: bool,
        table: TypeIndex,
        row: TypeIndex,
        slot: usize,
        method: TypeIndex,
        signature: FuncIndex,
        values: Vec<OperandInput>,
        result_type: Option<TypeIndex>,
        span: Span,
    },
    Result {
        value: ExprResult,
        span: Span,
    },
    FunctionAddress {
        function: FuncIndex,
        ty: TypeIndex,
        span: Span,
    },
    Composite {
        operands: Vec<OperandSource>,
        operators: Vec<Operator>,
        span: Span,
    },
    Unary {
        op: Operator,
        input: Box<OperandSource>,
        ty: TypeIndex,
        span: Span,
    },
    Prepared(Box<OperandInput>, Span),
    WideInt {
        value: i128,
        bits: u32,
        span: Span,
    },
    Intrinsic {
        result_type: Option<TypeIndex>,
        op: Intrinsic,
        values: Vec<OperandInput>,
        span: Span,
    },
    Todo {
        message: String,
        result_type: Option<TypeIndex>,
        span: Span,
    },
    Index {
        base: Box<OperandSource>,
        owner: TypeIndex,
        element_type: TypeIndex,
        through_ref: bool,
        writable: bool,
        index: Box<OperandInput>,
        span: Span,
    },
    Member {
        base: Box<OperandSource>,
        owner: TypeIndex,
        member_type: TypeIndex,
        through_ref: bool,
        writable: bool,
        field: usize,
        span: Span,
    },
    Deref {
        source: Box<OperandSource>,
        pointee: TypeIndex,
        writable: bool,
        span: Span,
    },
    Call {
        result_type: Option<TypeIndex>,
        callee: Callee,
        pipeline: bool,
        values: Vec<OperandInput>,
        span: Span,
    },
    IndirectCall {
        result_type: Option<TypeIndex>,
        pointer: Box<OperandSource>,
        signature: FuncIndex,
        pipeline: bool,
        values: Vec<OperandInput>,
        span: Span,
    },
    Aggregate {
        owner: TypeIndex,
        structure: bool,
        values: Vec<OperandInput>,
        span: Span,
    },
    Union {
        owner: TypeIndex,
        tag: i128,
        payload: Box<OperandInput>,
        span: Span,
    },
    String {
        value: String,
        expected: Option<TypeIndex>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableId {
    pub name: String,
    pub ty: TypeIndex,
    pub declaration: Span,
    pub constant: bool,
}

impl From<&Binding> for VariableId {
    fn from(value: &Binding) -> Self {
        Self {
            name: value.name.clone(),
            ty: value.var_type,
            declaration: value.declaration_span,
            constant: value.is_constant(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprResult {
    Value(TempId),
    TypedValue(ExprIdent),
    Place(TempId),
    TypedPlace(ExprIdent),
    Variable { id: VariableId, span: Span },
    Global { id: VariableId, span: Span },
    Const { literal: ConstValue, span: Span },
    ConstantData { value: ConstantData, span: Span },
    WideInt { value: i128, bits: u32, span: Span },
}

/// Literal data with no evaluated places or temporary identifiers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ConstantData {
    Scalar(ConstValue),
    String(String),
    StringPointer(String),
    Array {
        ty: TypeIndex,
        values: Vec<ConstantData>,
    },
    Unit {
        ty: TypeIndex,
        values: Vec<ConstantData>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intrinsic {
    Atomic {
        op: super::builtins::AtomicInstruction,
        bits: u32,
        signed: bool,
    },

    Create {
        element_type: TypeIndex,
        // Some carries the struct/array flag when the inputs are individual fields.
        aggregate: Option<bool>,
    },
    Alloc {
        element_type: TypeIndex,
        null_init: bool,
        raw: bool,
    },
    Dealloc {
        resource_type: TypeIndex,
        raw: bool,
    },
    Cast {
        target: TypeIndex,
    },
    Address {
        pointee: TypeIndex,
    },
    Abort,
    Panic,
    RejectCheck,
    StrLen,
    StrPtr,
    StrFirstByte,
    StrFromParts,
    StrEq,
    StrAt,
    StrView,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Callee {
    Builtin(super::builtins::Builtin),
    Function(FuncIndex),
    Interface(InterfaceIndex),
    Indirect {
        pointer: ExprResult,
        signature: FuncIndex,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Init {
    Aggregate {
        owner: TypeIndex,
        structure: bool,
    },
    String {
        value: String,
        expected: Option<TypeIndex>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprInst {
    Intrinsic {
        result_type: Option<TypeIndex>,
        dst: TempId,
        op: Intrinsic,
        args: Vec<ExprResult>,
        span: Span,
    },
    Todo {
        dst: TempId,
        message: String,
        result_type: Option<TypeIndex>,
        span: Span,
    },
    IndexBase {
        dst: TempId,
        source: ExprResult,
        through_ref: bool,
    },
    IndexAddress {
        dst: ExprIdent,
        pointer: TempId,
        owner: TypeIndex,
        through_ref: bool,
        index: ExprResult,
        index_span: Span,
        constant_index: Option<i128>,
        check_bounds: bool,
        span: Span,
    },
    MemberAddress {
        dst: ExprIdent,
        base: ExprResult,
        owner: TypeIndex,
        through_ref: bool,
        field: usize,
        span: Span,
    },
    DerefAddress {
        dst: ExprIdent,
        source: ExprResult,
        span: Span,
    },
    Prepare {
        dst: TempId,
        source: ExprResult,
        target: Option<TypeIndex>,
    },
    Read {
        dst: TempId,
        source: ExprResult,
    },
    Copy {
        dst: TempId,
        source: ExprResult,
    },
    Binary {
        dst: TempId,
        left: ExprResult,
        op: Operator,
        right: ExprResult,
    },
    Unary {
        dst: ExprIdent,
        op: Operator,
        input: ExprResult,
        span: Span,
    },
    EnumPayload {
        dst: ExprIdent,
        source: ExprResult,
    },
    RefOf {
        dst: ExprIdent,
        place: ExprResult,
        span: Span,
    },
    MutRefOf {
        dst: ExprIdent,
        place: ExprResult,
        span: Span,
    },
    /// Borrow a projected place. Its defining address instruction records the
    /// parent and projection, including the evaluated index for a subscript.
    SubRef {
        dst: ExprIdent,
        place: ExprResult,
        mutable: bool,
        span: Span,
    },
    RefCopy {
        dst: ExprIdent,
        source: ExprResult,
        mutable: bool,
        span: Span,
    },
    Move {
        dst: ExprIdent,
        source: ExprResult,
        span: Span,
    },
    Call {
        result_type: Option<TypeIndex>,
        dst: TempId,
        callee: Callee,
        args: Vec<ExprResult>,
        pipeline: bool,
        span: Span,
    },
    FunctionAddress {
        dst: TempId,
        function: FuncIndex,
        ty: TypeIndex,
        span: Span,
    },
    Initialize {
        dst: TempId,
        init: Init,
        values: Vec<ExprResult>,
        span: Span,
    },
    InitializeUnion {
        dst: TempId,
        owner: TypeIndex,
        tag: i128,
        payload: ExprResult,
        span: Span,
    },
    /// Forward jump within the current expression. The target is an arena offset.
    ShortCircuit {
        condition: ExprResult,
        when: bool,
        target: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stmt {
    ValueBlock {
        binding: VariableId,
        body: Vec<Stmt>,
    },
    Initialize {
        binding: VariableId,
        initializer: Expr,
    },
    SourcePosition(Span),
    Declare {
        binding: VariableId,
        initializer: Expr,
    },
    Assign {
        left: Expr,
        right: Expr,
        target_type: TypeIndex,
    },
    Evaluate(Expr),
    Return(Option<Expr>),
    If {
        condition: Expr,
        then_branch: Vec<Stmt>,
        else_branch: Option<Vec<Stmt>>,
    },
    While {
        condition: Expr,
        body: Vec<Stmt>,
    },
    For {
        init: Option<Box<Stmt>>,
        condition: Expr,
        execution: Option<Box<Stmt>>,
        body: Vec<Stmt>,
    },
    Match {
        value: Expr,
        branches: Vec<(Option<Expr>, Vec<Stmt>)>,
    },
    VariantMatch {
        owned: bool,
        value: Expr,
        owner: TypeIndex,
        branches: Vec<(usize, VariableId, Vec<Stmt>)>,
        default: Option<Vec<Stmt>>,
    },
    Block(Vec<Stmt>),
    Break,
    Continue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExpressionInfo {
    block_temporaries: bool,
    result: ExprResult,
    span: Span,
    temps: Range<usize>,
    instructions: Range<usize>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LinearBody {
    pub guard_divide: bool,
    pub source_file: Option<crate::ast::config::FileId>,
    pending: Vec<Stmt>,
    instructions: Vec<ExprInst>,
    statements: Vec<Stmt>,
    temp_count: usize,
    expressions: Vec<ExpressionInfo>,
    pub(super) parameters: Vec<VariableId>,
}

impl LinearBody {
    pub fn append_operand(&mut self, mut input: OperandInput) -> Expr {
        self.hoist(&mut input.source);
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

    pub fn result(&self, expr: Expr) -> &ExprResult {
        &self.expressions[expr.0].result
    }

    pub fn visit_globals(&self, mut visit: impl FnMut(&VariableId)) {
        let mut record = |value: &ExprResult| {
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

    pub(crate) fn global_read(&self, value: Expr) -> Option<Span> {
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

    pub(super) fn from_statements(
        statements: Vec<super::statement::Statement>,
    ) -> Result<Self, EirError> {
        let mut body = Self::default();
        body.statements = body.scope(statements)?;
        Ok(body)
    }

    /// Source parameters in declaration order, including the receiver first when present.
    pub fn parameters(&self) -> &[VariableId] {
        &self.parameters
    }

    pub fn statements(&self) -> &[Stmt] {
        &self.statements
    }

    pub fn statements_mut(&mut self) -> &mut Vec<Stmt> {
        &mut self.statements
    }

    pub fn expressions(&self) -> impl Iterator<Item = Expr> + '_ {
        (0..self.expressions.len()).map(Expr)
    }

    /// Replace a proven pure expression with a scalar and discard its instructions.
    pub fn fold_scalars(&mut self, constants: Vec<(Expr, ConstValue)>) {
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

    pub fn retain_instructions(&mut self, mut keep: impl FnMut(usize, &ExprInst) -> bool) {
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
    pub fn insert_instructions_before(&mut self, mut insertions: Vec<(usize, ExprInst)>) {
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

    pub fn instructions(&self, expression: Expr) -> &[ExprInst] {
        &self.instructions[self.range(expression)]
    }

    pub fn instruction_stream_mut(&mut self) -> &mut [ExprInst] {
        &mut self.instructions
    }

    pub fn instruction_stream(&self) -> &[ExprInst] {
        &self.instructions
    }

    pub fn temp_count(&self) -> usize {
        self.temp_count
    }

    fn temp(&mut self) -> TempId {
        let id = TempId(self.temp_count);
        self.temp_count += 1;
        id
    }

    pub fn get_instructions(&self) -> &Vec<ExprInst> {
        &self.instructions
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EirError {
    pub span: Span,
}

impl std::fmt::Display for EirError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Checked expression at {:?} has no EIR lowering",
            self.span
        )
    }
}

impl std::error::Error for EirError {}
