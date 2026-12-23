//! Checked statement data before linear lowering.
use crate::{
    TypeIndex,
    binding::Binding,
    ir::{EirError, Model, OperandInput},
};
use mlc_syntax::parser::out;
use std::sync::Arc;
pub trait StatementModel: Model {
    type Recipe: Clone + std::fmt::Debug + Eq;
}
#[derive(Debug, PartialEq, Eq)]
pub struct ResultSlot<M: StatementModel> {
    pub expected: Option<TypeIndex>,
    pub binding: std::sync::OnceLock<Arc<Binding<M>>>,
    pub span: out::Span,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment<M: StatementModel> {
    pub variable: OperandInput<M>,
    pub value: OperandInput<M>,
    pub target_type: TypeIndex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfStatement<M: StatementModel> {
    pub selector: M::Recipe,
    pub condition: OperandInput<M>,
    pub then_branch: Vec<Statement<M>>,
    pub else_branch: Option<Vec<Statement<M>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhileStatement<M: StatementModel> {
    pub boolean: TypeIndex,
    pub condition: OperandInput<M>,
    pub stmts: Vec<Statement<M>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForStatement<M: StatementModel> {
    pub init: Option<Box<Statement<M>>>,
    pub condition: OperandInput<M>,
    pub execution: Option<Box<Statement<M>>>,
    pub stmts: Vec<Statement<M>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchStatement<M: StatementModel> {
    pub selector: M::Recipe,
    pub value: OperandInput<M>,
    pub branches: Vec<(MatchPattern<M>, Vec<Statement<M>>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchPattern<M: StatementModel> {
    Default,
    Value(OperandInput<M>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnStatement<M: StatementModel> {
    pub value: Option<OperandInput<M>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnonymousBlock<M: StatementModel> {
    pub statements: Vec<Statement<M>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Statement<M: StatementModel> {
    /// A source statement boundary retained for debug builds only.
    SourcePosition(out::Span),
    VariantMatch(VariantMatch<M>),
    VariableDecl(Arc<Binding<M>>, OperandInput<M>),
    /// The place and the assignment share a single source statement lifetime.
    Initialize(Arc<Binding<M>>, OperandInput<M>, M::Recipe),
    CompoundPlace(Arc<Binding<M>>, OperandInput<M>),
    Assignment(Assignment<M>),
    IfBlock(IfStatement<M>),
    WhileBlock(WhileStatement<M>),
    ForBlock(ForStatement<M>),
    ReturnBlock(ReturnStatement<M>),
    MatchBlock(MatchStatement<M>),
    AnonymousBlock(AnonymousBlock<M>),
    Evaluate(OperandInput<M>),
    Continue,
    Break,
    LoweringError(EirError),
    Poison,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantMatch<M: StatementModel> {
    pub owned: bool,
    pub value: OperandInput<M>,
    pub owner: TypeIndex,
    pub branches: Vec<(usize, Arc<Binding<M>>, Vec<Statement<M>>)>,
    pub default: Option<Vec<Statement<M>>>,
}
