//! Typed linear instructions. The host supplies opaque symbol identities.
use mlc_syntax::{operators::Operator, parser::out::Span};
use std::{fmt::Debug, hash::Hash};
mod operands;
pub trait Model: 'static + Copy + Debug + Default + Eq + Hash {
    type Node: Copy + Eq + Hash;
    fn function(id: Self::FuncIndex) -> Self::Node;
    fn direct(callee: &Callee<Self>) -> Option<Self::Node>;
    type TypeIndex: Copy + Debug + Eq + Hash;
    type FuncIndex: Copy + Debug + Eq;
    type InterfaceIndex: Copy + Debug + Eq;
    type Statement: Clone + Debug + Eq;
    type Contract: Clone + Default + Debug + Eq;
    type ConstValue: AsRef<str> + Clone + Debug + Eq + Hash;
    fn literal(value: &Self::ConstValue) -> &str;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Expr(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TempId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExprIdent<M: Model> {
    pub id: TempId,
    pub ty: M::TypeIndex,
    pub writable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transfer<M: Model> {
    Discard,
    Move { ty: M::TypeIndex },
    RefCopy { ty: M::TypeIndex, mutable: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperandInput<M: Model> {
    pub source: OperandSource<M>,
    pub target: Option<M::TypeIndex>,
    pub transfer: Option<Transfer<M>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperandSource<M: Model> {
    Control {
        binding: VariableId<M>,
        body: Box<M::Statement>,
        span: Span,
    },
    /// Project or bind fields without duplicating a receiver expression.
    Repack {
        source: Box<OperandInput<M>>,
        owner: M::TypeIndex,
        target: M::TypeIndex,
        reborrow: Option<bool>,
        fields: Vec<(usize, M::TypeIndex)>,
        extra: Option<Box<OperandInput<M>>>,
        span: Span,
    },
    BoundCall {
        base: Box<OperandSource<M>>,
        owner: M::TypeIndex,
        data: M::TypeIndex,
        mutable: bool,
        table: M::TypeIndex,
        row: M::TypeIndex,
        slot: usize,
        method: M::TypeIndex,
        signature: M::FuncIndex,
        values: Vec<OperandInput<M>>,
        result_type: Option<M::TypeIndex>,
        span: Span,
    },
    Result {
        value: ExprResult<M>,
        span: Span,
    },
    FunctionAddress {
        function: M::FuncIndex,
        ty: M::TypeIndex,
        span: Span,
    },
    Composite {
        operands: Vec<OperandSource<M>>,
        operators: Vec<Operator>,
        span: Span,
    },
    Unary {
        op: Operator,
        input: Box<OperandSource<M>>,
        ty: M::TypeIndex,
        span: Span,
    },
    Prepared(Box<OperandInput<M>>, Span),
    WideInt {
        value: i128,
        bits: u32,
        span: Span,
    },
    Intrinsic {
        result_type: Option<M::TypeIndex>,
        op: Intrinsic<M>,
        values: Vec<OperandInput<M>>,
        span: Span,
    },
    Todo {
        message: String,
        result_type: Option<M::TypeIndex>,
        span: Span,
    },
    Index {
        base: Box<OperandSource<M>>,
        owner: M::TypeIndex,
        element_type: M::TypeIndex,
        through_ref: bool,
        writable: bool,
        index: Box<OperandInput<M>>,
        span: Span,
    },
    Member {
        base: Box<OperandSource<M>>,
        owner: M::TypeIndex,
        member_type: M::TypeIndex,
        through_ref: bool,
        writable: bool,
        field: usize,
        span: Span,
    },
    Deref {
        source: Box<OperandSource<M>>,
        pointee: M::TypeIndex,
        writable: bool,
        span: Span,
    },
    Call {
        result_type: Option<M::TypeIndex>,
        callee: Callee<M>,
        pipeline: bool,
        values: Vec<OperandInput<M>>,
        span: Span,
    },
    IndirectCall {
        result_type: Option<M::TypeIndex>,
        pointer: Box<OperandSource<M>>,
        signature: M::FuncIndex,
        pipeline: bool,
        values: Vec<OperandInput<M>>,
        span: Span,
    },
    Aggregate {
        owner: M::TypeIndex,
        structure: bool,
        values: Vec<OperandInput<M>>,
        span: Span,
    },
    Union {
        owner: M::TypeIndex,
        tag: i128,
        payload: Box<OperandInput<M>>,
        span: Span,
    },
    String {
        value: String,
        expected: Option<M::TypeIndex>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VariableId<M: Model> {
    pub name: String,
    pub ty: M::TypeIndex,
    pub declaration: Span,
    pub constant: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprResult<M: Model> {
    Value(TempId),
    TypedValue(ExprIdent<M>),
    Place(TempId),
    TypedPlace(ExprIdent<M>),
    Variable {
        id: VariableId<M>,
        span: Span,
    },
    Global {
        id: VariableId<M>,
        span: Span,
    },
    Const {
        literal: M::ConstValue,
        span: Span,
    },
    ConstantData {
        value: ConstantData<M::TypeIndex, M::ConstValue>,
        span: Span,
    },
    WideInt {
        value: i128,
        bits: u32,
        span: Span,
    },
}

/// Literal data with no evaluated places or temporary identifiers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ConstantData<T, V> {
    Scalar(V),
    String(String),
    StringPointer(String),
    Array {
        ty: T,
        values: Vec<ConstantData<T, V>>,
    },
    Unit {
        ty: T,
        values: Vec<ConstantData<T, V>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intrinsic<M: Model> {
    Atomic {
        op: crate::builtin::AtomicInstruction,
        bits: u32,
        signed: bool,
    },

    Create {
        element_type: M::TypeIndex,
        // Some carries the struct/array flag when the inputs are individual fields.
        aggregate: Option<bool>,
    },
    Alloc {
        element_type: M::TypeIndex,
        null_init: bool,
        raw: bool,
    },
    Dealloc {
        resource_type: M::TypeIndex,
        raw: bool,
    },
    Cast {
        target: M::TypeIndex,
    },
    Address {
        pointee: M::TypeIndex,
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
pub enum Callee<M: Model> {
    Builtin(crate::builtin::Builtin),
    Function(M::FuncIndex),
    Interface(M::InterfaceIndex),
    Indirect {
        pointer: ExprResult<M>,
        signature: M::FuncIndex,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Init<M: Model> {
    Aggregate {
        owner: M::TypeIndex,
        structure: bool,
    },
    String {
        value: String,
        expected: Option<M::TypeIndex>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprInst<M: Model> {
    Intrinsic {
        result_type: Option<M::TypeIndex>,
        dst: TempId,
        op: Intrinsic<M>,
        args: Vec<ExprResult<M>>,
        span: Span,
    },
    Todo {
        dst: TempId,
        message: String,
        result_type: Option<M::TypeIndex>,
        span: Span,
    },
    IndexBase {
        dst: TempId,
        source: ExprResult<M>,
        through_ref: bool,
    },
    IndexAddress {
        dst: ExprIdent<M>,
        pointer: TempId,
        owner: M::TypeIndex,
        through_ref: bool,
        index: ExprResult<M>,
        index_span: Span,
        constant_index: Option<i128>,
        check_bounds: bool,
        span: Span,
    },
    MemberAddress {
        dst: ExprIdent<M>,
        base: ExprResult<M>,
        owner: M::TypeIndex,
        /// An owning repack transfers the complete base into a new representation.
        consumes_base: bool,
        through_ref: bool,
        field: usize,
        span: Span,
    },
    DerefAddress {
        dst: ExprIdent<M>,
        source: ExprResult<M>,
        span: Span,
    },
    Prepare {
        dst: TempId,
        source: ExprResult<M>,
        target: Option<M::TypeIndex>,
    },
    Read {
        dst: TempId,
        source: ExprResult<M>,
    },
    Copy {
        dst: TempId,
        source: ExprResult<M>,
    },
    Binary {
        dst: TempId,
        left: ExprResult<M>,
        op: Operator,
        right: ExprResult<M>,
    },
    Unary {
        dst: ExprIdent<M>,
        op: Operator,
        input: ExprResult<M>,
        span: Span,
    },
    EnumPayload {
        dst: ExprIdent<M>,
        source: ExprResult<M>,
    },
    RefOf {
        dst: ExprIdent<M>,
        place: ExprResult<M>,
        span: Span,
    },
    MutRefOf {
        dst: ExprIdent<M>,
        place: ExprResult<M>,
        span: Span,
    },
    /// Borrow a projected place. Its defining address instruction records the
    /// parent and projection, including the evaluated index for a subscript.
    SubRef {
        dst: ExprIdent<M>,
        place: ExprResult<M>,
        mutable: bool,
        span: Span,
    },
    RefCopy {
        dst: ExprIdent<M>,
        source: ExprResult<M>,
        mutable: bool,
        span: Span,
    },
    Move {
        dst: ExprIdent<M>,
        source: ExprResult<M>,
        span: Span,
    },
    Call {
        result_type: Option<M::TypeIndex>,
        dst: TempId,
        callee: Callee<M>,
        args: Vec<ExprResult<M>>,
        pipeline: bool,
        span: Span,
    },
    FunctionAddress {
        dst: TempId,
        function: M::FuncIndex,
        ty: M::TypeIndex,
        span: Span,
    },
    Initialize {
        dst: TempId,
        init: Init<M>,
        values: Vec<ExprResult<M>>,
        span: Span,
    },
    InitializeUnion {
        dst: TempId,
        owner: M::TypeIndex,
        tag: i128,
        payload: ExprResult<M>,
        span: Span,
    },
    /// Forward jump within the current expression. The target is an arena offset.
    ShortCircuit {
        condition: ExprResult<M>,
        when: bool,
        target: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stmt<M: Model> {
    ValueBlock {
        binding: VariableId<M>,
        body: Vec<Stmt<M>>,
    },
    Initialize {
        binding: VariableId<M>,
        initializer: Expr,
    },
    SourcePosition(Span),
    Declare {
        binding: VariableId<M>,
        initializer: Expr,
    },
    Assign {
        left: Expr,
        right: Expr,
        target_type: M::TypeIndex,
    },
    Evaluate(Expr),
    Return(Option<Expr>),
    If {
        condition: Expr,
        then_branch: Vec<Stmt<M>>,
        else_branch: Option<Vec<Stmt<M>>>,
    },
    While {
        condition: Expr,
        body: Vec<Stmt<M>>,
    },
    For {
        init: Option<Box<Stmt<M>>>,
        condition: Expr,
        execution: Option<Box<Stmt<M>>>,
        body: Vec<Stmt<M>>,
    },
    Match {
        value: Expr,
        branches: Vec<(Option<Expr>, Vec<Stmt<M>>)>,
    },
    VariantMatch {
        owned: bool,
        value: Expr,
        owner: M::TypeIndex,
        branches: Vec<(usize, VariableId<M>, Vec<Stmt<M>>)>,
        default: Option<Vec<Stmt<M>>>,
    },
    Block(Vec<Stmt<M>>),
    Break,
    Continue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElirError {
    pub span: Span,
}

impl std::fmt::Display for ElirError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Checked expression at {:?} has no ELIR lowering",
            self.span
        )
    }
}

impl std::error::Error for ElirError {}
