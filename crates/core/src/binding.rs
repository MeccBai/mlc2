//! Shared variable identity, constants and usage counters.
use crate::{
    TypeIndex,
    constant::ConstantData,
    ir::{Model, VariableId},
};
use mlc_syntax::parser::out;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
/// Diagnostic state shared by all scopes that reference the same binding.
#[derive(Debug, Default)]
pub struct BindingUsage {
    reads: AtomicUsize,
    val_candidate: AtomicBool,
    shared_reads: AtomicUsize,
    needs_mut_ref: AtomicBool,
}

impl BindingUsage {
    pub fn local(candidate: bool) -> Self {
        Self {
            reads: AtomicUsize::new(0),
            val_candidate: AtomicBool::new(candidate),
            ..Self::default()
        }
    }

    pub fn shared_read(&self) {
        self.shared_reads.fetch_add(1, Ordering::Relaxed);
    }

    pub fn require_mut_ref(&self) {
        self.needs_mut_ref.store(true, Ordering::Relaxed);
    }

    // Escapes and calls without a known shared parameter do not count as
    // shared reads. Never infer what a callee does with an exclusive borrow.
    pub fn only_shared_reads(&self) -> bool {
        !self.needs_mut_ref.load(Ordering::Relaxed)
            && self.get() == self.shared_reads.load(Ordering::Relaxed)
    }

    pub fn require_mutable(&self) {
        self.val_candidate.store(false, Ordering::Relaxed);
    }

    pub fn can_be_val(&self) -> bool {
        self.val_candidate.load(Ordering::Relaxed)
    }

    pub fn increment(&self) {
        self.reads.fetch_add(1, Ordering::Relaxed);
    }

    pub fn get(&self) -> usize {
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
    pub constant: BindingConstant,
    /// Source references, excluding scope bookkeeping and constant folding.
    pub usage: BindingUsage,
    pub declaration_span: out::Span,
    pub name: String,
    pub var_type: TypeIndex,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum BindingConstant {
    #[default]
    Runtime,
    Deferred,
    Value(ConstantData),
}

impl BindingConstant {
    pub fn new(constant: bool, value: Option<ConstantData>) -> Self {
        match (constant, value) {
            (false, _) => Self::Runtime,
            (true, None) => Self::Deferred,
            (true, Some(value)) => Self::Value(value),
        }
    }
}

impl Binding {
    pub fn is_constant(&self) -> bool {
        !matches!(self.constant, BindingConstant::Runtime)
    }

    pub fn constant_value(&self) -> Option<&ConstantData> {
        match &self.constant {
            BindingConstant::Value(value) => Some(value),
            _ => None,
        }
    }

    pub fn is_poisoned(&self) -> bool {
        self.var_type.is_empty()
    }

    pub fn poison() -> Arc<Self> {
        Arc::new(Self {
            constant: Default::default(),
            usage: Default::default(),
            declaration_span: (0..0).into(),
            name: String::new(),
            var_type: TypeIndex::empty(),
        })
    }
}
impl<M: Model<TypeIndex = TypeIndex>> From<&Binding> for VariableId<M> {
    fn from(value: &Binding) -> Self {
        Self {
            name: value.name.clone(),
            ty: value.var_type,
            declaration: value.declaration_span,
            constant: value.is_constant(),
        }
    }
}
