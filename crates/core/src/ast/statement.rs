use mlc_syntax::parser::out;

use crate::ast::TypeIndex;
use std::rc::Rc;
mod assignment;
mod compound;
mod control;
pub mod creator;
mod environment;
mod exits;
mod iterator;
mod usage;
pub mod variable;
mod variant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub(crate) constant: BindingConstant,
    /// Source references, excluding scope bookkeeping and constant folding.
    pub read_count: std::cell::Cell<usize>,
    pub declaration_span: out::Span,
    pub name: String,
    pub var_type: TypeIndex,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum BindingConstant {
    #[default]
    Runtime,
    Deferred,
    Value(crate::ast::linear::ConstantData),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub variable: crate::ast::linear::OperandInput,
    pub value: crate::ast::linear::OperandInput,
    pub target_type: TypeIndex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfStatement {
    pub condition: crate::ast::linear::OperandInput,
    pub then_branch: Vec<Statement>,
    pub else_branch: Option<Vec<Statement>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhileStatement {
    pub condition: crate::ast::linear::OperandInput,
    pub stmts: Vec<Statement>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForStatement {
    pub init: Option<Box<Statement>>,
    pub condition: crate::ast::linear::OperandInput,
    pub execution: Option<Box<Statement>>,
    pub stmts: Vec<Statement>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchStatement {
    pub value: crate::ast::linear::OperandInput,
    pub branches: Vec<(MatchPattern, Vec<Statement>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchPattern {
    Default,
    Value(crate::ast::linear::OperandInput),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnStatement {
    pub value: Option<crate::ast::linear::OperandInput>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnonymousBlock {
    pub statements: Vec<Statement>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Statement {
    /// A source statement boundary retained for debug builds only.
    SourcePosition(out::Span),
    VariantMatch(VariantMatch),
    VariableDecl(Rc<Binding>, crate::ast::linear::OperandInput),
    Assignment(Assignment),
    IfBlock(IfStatement),
    WhileBlock(WhileStatement),
    ForBlock(ForStatement),
    ReturnBlock(ReturnStatement),
    MatchBlock(MatchStatement),
    AnonymousBlock(AnonymousBlock),
    Evaluate(crate::ast::linear::OperandInput),
    Continue,
    Break,
    LoweringError(crate::ast::linear::EirError),
    Poison,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantMatch {
    pub value: crate::ast::linear::OperandInput,
    pub owner: TypeIndex,
    pub branches: Vec<(usize, Rc<Binding>, Vec<Statement>)>,
    pub default: Option<Vec<Statement>>,
}
