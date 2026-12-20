use mlc_syntax::parser::out;

use crate::ast::TypeIndex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
mod assignment;
mod compound;
mod control;
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ResultSlot {
    pub expected: Option<TypeIndex>,
    pub binding: std::sync::OnceLock<Arc<Binding>>,
    pub span: out::Span,
}
pub mod creator;
mod environment;
mod exits;
mod iterator;
mod usage;
pub mod variable;
mod variant;

/// Diagnostic state shared by all scopes that reference the same binding.
#[derive(Debug, Default)]
pub struct BindingUsage {
    reads: AtomicUsize,
    val_candidate: AtomicBool,
    shared_reads: AtomicUsize,
    needs_mut_ref: AtomicBool,
}

impl BindingUsage {
    pub(crate) fn local(candidate: bool) -> Self {
        Self {
            reads: AtomicUsize::new(0),
            val_candidate: AtomicBool::new(candidate),
            ..Self::default()
        }
    }

    pub(crate) fn shared_read(&self) {
        self.shared_reads.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn require_mut_ref(&self) {
        self.needs_mut_ref.store(true, Ordering::Relaxed);
    }

    // Escapes and calls without a known shared parameter do not count as
    // shared reads. Never infer what a callee does with an exclusive borrow.
    pub(crate) fn only_shared_reads(&self) -> bool {
        !self.needs_mut_ref.load(Ordering::Relaxed)
            && self.get() == self.shared_reads.load(Ordering::Relaxed)
    }

    pub(crate) fn require_mutable(&self) {
        self.val_candidate.store(false, Ordering::Relaxed);
    }

    pub(crate) fn can_be_val(&self) -> bool {
        self.val_candidate.load(Ordering::Relaxed)
    }

    pub(crate) fn increment(&self) {
        self.reads.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn get(&self) -> usize {
        self.reads.load(Ordering::Relaxed)
    }
}

impl From<usize> for BindingUsage {
    fn from(value: usize) -> Self {
        Self {
            reads: AtomicUsize::new(value),
            ..Self::default()
        }
    }
}

impl Clone for BindingUsage {
    fn clone(&self) -> Self {
        Self {
            reads: AtomicUsize::new(self.get()),
            val_candidate: AtomicBool::new(self.can_be_val()),
            shared_reads: AtomicUsize::new(self.shared_reads.load(Ordering::Relaxed)),
            needs_mut_ref: AtomicBool::new(self.needs_mut_ref.load(Ordering::Relaxed)),
        }
    }
}

impl PartialEq for BindingUsage {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other) || self.get() == other.get()
    }
}

impl Eq for BindingUsage {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub(crate) constant: BindingConstant,
    /// Source references, excluding scope bookkeeping and constant folding.
    pub usage: BindingUsage,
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
pub struct BranchRecipe(pub(crate) Option<crate::constant_eval::ConstantValue>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfStatement {
    pub(crate) selector: BranchRecipe,
    pub condition: crate::ast::linear::OperandInput,
    pub then_branch: Vec<Statement>,
    pub else_branch: Option<Vec<Statement>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhileStatement {
    pub boolean: TypeIndex,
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
    pub(crate) selector: BranchRecipe,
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
    VariableDecl(Arc<Binding>, crate::ast::linear::OperandInput),
    /// The place and the assignment share a single source statement lifetime.
    Initialize(Arc<Binding>, crate::ast::linear::OperandInput, BranchRecipe),
    CompoundPlace(Arc<Binding>, crate::ast::linear::OperandInput),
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
    pub owned: bool,
    pub value: crate::ast::linear::OperandInput,
    pub owner: TypeIndex,
    pub branches: Vec<(usize, Arc<Binding>, Vec<Statement>)>,
    pub default: Option<Vec<Statement>>,
}
