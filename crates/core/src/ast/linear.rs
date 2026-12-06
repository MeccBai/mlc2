//! Function-local expression instructions with structured statement boundaries.
pub(super) mod build;
pub(super) mod escape;
mod lower;
mod operands;
mod planner;
mod statements;
pub(super) mod tail_return;
pub use planner::EirError;
pub(super) use planner::EirPlanner;

use std::ops::Range;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GlobalInitializers {
    pub body: LinearBody,
    pub assignments: Vec<(Expr, Expr)>,
}

use crate::ast::{
    FuncIndex, TypeIndex,
    arena::InterfaceIndex,
    expression::{ConstValue, operators::Operator},
    statement::Variable,
};
use crate::parser::out::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expr {
    start: usize,
    end: usize,
}

impl Expr {
    pub fn range(self) -> Range<usize> {
        self.start..self.end
    }
}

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

impl From<&Variable> for VariableId {
    fn from(value: &Variable) -> Self {
        Self {
            name: value.name.clone(),
            ty: value.var_type,
            declaration: value.declaration_span,
            constant: value.constant,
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstantData {
    Scalar(ConstValue),
    String(String),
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
    Alloc {
        element_type: TypeIndex,
        zeroed: bool,
    },
    Dealloc {
        resource_type: TypeIndex,
    },
    Cast {
        target: TypeIndex,
    },
    Address {
        pointee: TypeIndex,
    },
    Abort,
    Panic,
    StrLen,
    StrPtr,
    StrFirstByte,
    StrFromParts,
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
    Result {
        value: ExprResult,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stmt {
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
        value: Expr,
        owner: TypeIndex,
        branches: Vec<(usize, VariableId, Vec<Stmt>)>,
        default: Option<Vec<Stmt>>,
    },
    Block(Vec<Stmt>),
    Break,
    Continue,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LinearBody {
    instructions: Vec<ExprInst>,
    statements: Vec<Stmt>,
    first_value_return: Option<Expr>,
    temp_count: usize,
    temp_ranges: Vec<(usize, Range<usize>)>,
}

impl LinearBody {
    pub fn append_operand(&mut self, input: OperandInput) -> Expr {
        let start = self.instructions.len();
        let temp_start = self.temp_count;
        let (value, span) = self.lower_input(input);
        self.instructions.push(ExprInst::Result { value, span });
        self.temp_ranges.push((start, temp_start..self.temp_count));
        Expr {
            start,
            end: self.instructions.len(),
        }
    }

    pub fn temp_range(&self, expr: Expr) -> Range<usize> {
        let index = self
            .temp_ranges
            .binary_search_by_key(&expr.start, |(start, _)| *start)
            .unwrap();
        self.temp_ranges[index].1.clone()
    }

    pub fn span(&self, expr: Expr) -> Span {
        let ExprInst::Result { span, .. } = self.instructions[expr.end - 1] else {
            unreachable!("expression interval ends with Result")
        };
        span
    }
    pub(super) fn from_statements(
        statements: Vec<super::statement::Statement>,
    ) -> Result<Self, EirError> {
        let mut body = Self::default();
        body.statements = body.scope(statements)?;
        Ok(body)
    }

    pub fn statements(&self) -> &[Stmt] {
        &self.statements
    }

    pub fn instructions(&self, expression: Expr) -> &[ExprInst] {
        &self.instructions[expression.range()]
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
}
