use std::collections::HashMap;
use std::sync::Arc;

use super::EnumBool;
use crate::ast::arena::{FuncIndex, GenericIndex, InterfaceIndex};
use crate::ast::statement::Binding;
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;
use mlc_eval::Diagnostics;

pub type ScopeFrame = mlc_symbols::ScopeFrame<Binding>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct FlowState {
    in_override: bool,
    diagnostic_call: Option<crate::lexer::Span>,
    result_slot: Option<Arc<crate::ast::statement::ResultSlot>>,
    /// Current lexical frame index and scope kind; parent scopes retain loop targets.
    current_scope: (usize, SupperScopeType),
    enclosing_scopes: Vec<(usize, SupperScopeType)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementContext {
    flow: FlowState,
    belong: EnumBool<InterfaceIndex, FuncIndex>,
    frames: Vec<ScopeFrame>,
    receiver: Option<Arc<Binding>>,
    environment: HashMap<String, Arc<Binding>>,
    in_environment: bool,
    generic_parameters: HashMap<String, GenericIndex>,
    parameters: HashMap<String, Arc<Binding>>,
    type_bindings: HashMap<String, crate::ast::TypeIndex>,
    instantiation_actives: Option<crate::ast::function::InstantiationActives>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupperScopeType {
    Function,
    If,
    While,
    For,
    Match,
    Anonymous,
}

#[derive(Debug, Clone, Copy)]
pub enum ContextBinding<'a> {
    Variable(&'a Arc<Binding>),
    Generic(GenericIndex),
}

impl StatementContext {
    pub(crate) fn fork_from(parent: Option<&dyn StatementView>) -> Self {
        parent
            .map(StatementView::fork)
            .unwrap_or_else(|| Self::new(EnumBool::False(FuncIndex::empty())))
    }

    pub(crate) fn enter_override(&mut self) {
        self.flow.in_override = true
    }
    pub(crate) fn set_diagnostic_call(&mut self, span: crate::lexer::Span) {
        self.flow.diagnostic_call = Some(span)
    }
    pub(crate) fn set_result_slot(&mut self, slot: Arc<crate::ast::statement::ResultSlot>) {
        self.flow.result_slot = Some(slot)
    }
    pub(crate) fn enter_environment(&mut self) -> bool {
        !std::mem::replace(&mut self.in_environment, true)
    }
    pub(crate) fn bind_environment(&mut self, name: String, binding: Arc<Binding>) {
        self.environment.insert(name, binding);
    }

    pub fn new(belong: EnumBool<InterfaceIndex, FuncIndex>) -> Self {
        Self {
            flow: FlowState {
                in_override: false,
                diagnostic_call: None,
                result_slot: None,
                current_scope: (0, SupperScopeType::Function),
                enclosing_scopes: Vec::new(),
            },
            belong,
            frames: vec![ScopeFrame::new()],
            receiver: None,
            environment: HashMap::new(),
            in_environment: false,
            generic_parameters: HashMap::new(),
            parameters: HashMap::new(),
            type_bindings: HashMap::new(),
            instantiation_actives: None,
        }
    }

    pub(crate) fn register_environment_parameters(
        &mut self,
        parameters: &[crate::ast::linear::VariableId],
        count: usize,
    ) {
        for parameter in parameters.iter().rev().take(count) {
            if let Some(binding) = self.lookup(&parameter.name).cloned() {
                self.environment.insert(parameter.name.clone(), binding);
            }
        }
    }

    pub(crate) fn set_instantiation_actives(
        &mut self,
        actives: crate::ast::function::InstantiationActives,
    ) {
        self.instantiation_actives = Some(actives);
    }

    /// Bind the concrete type of an already registered generic parameter.
    pub fn bind_generic_type(&mut self, name: &str, ty: crate::ast::TypeIndex) {
        assert!(
            self.generic_parameters.contains_key(name),
            "generic must be registered first"
        );
        self.type_bindings.insert(name.to_owned(), ty);
    }

    pub fn frames(&self) -> &[ScopeFrame] {
        &self.frames
    }

    pub fn push_frame(&mut self) {
        self.push_scope(SupperScopeType::Anonymous);
    }

    fn check_insert(&self, config: &mut dyn Diagnostics, variable: &Binding, span: Span) -> bool {
        if config.is_poisoned() || variable.is_poisoned() {
            return false;
        }
        if self.resolve(&variable.name).is_some() {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::DuplicateVariable {
                    name: variable.name.clone(),
                }),
                span,
            );
            return false;
        }
        true
    }

    pub fn insert_self(
        &mut self,
        config: &mut dyn Diagnostics,
        variable: Arc<Binding>,
        span: Span,
    ) -> bool {
        if !self.check_insert(config, &variable, span) {
            return false;
        }
        if variable.name != "self" || self.receiver.is_some() {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidSelfBinding),
                span,
            );
            return false;
        }
        self.receiver = Some(variable);
        true
    }

    pub fn insert_generic_parameter(
        &mut self,
        config: &mut dyn Diagnostics,
        name: String,
        index: GenericIndex,
        span: Span,
    ) -> bool {
        if config.is_poisoned() {
            return false;
        }
        if self.resolve(&name).is_some() {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::DuplicateVariable { name }),
                span,
            );
            return false;
        }
        self.generic_parameters.insert(name, index);
        true
    }

    pub fn insert_parameter(
        &mut self,
        config: &mut dyn Diagnostics,
        variable: Arc<Binding>,
        span: Span,
    ) -> bool {
        if !self.check_insert(config, &variable, span) {
            return false;
        }
        self.parameters.insert(variable.name.clone(), variable);
        true
    }
}

pub trait EnvironmentLookup {
    fn environment(&self, name: &str) -> Option<&Arc<Binding>>;
    fn in_environment(&self) -> bool;
}
impl EnvironmentLookup for StatementContext {
    fn environment(&self, name: &str) -> Option<&Arc<Binding>> {
        self.environment.get(name)
    }
    fn in_environment(&self) -> bool {
        self.in_environment
    }
}
pub trait FlowContext {
    fn in_override(&self) -> bool;
    fn diagnostic_call(&self) -> Option<crate::lexer::Span>;
    fn result_slot(&self) -> Option<&crate::ast::statement::ResultSlot>;
    fn belong(&self) -> &EnumBool<InterfaceIndex, FuncIndex>;
    fn loop_scope(&self) -> Option<(usize, SupperScopeType)>;
}
impl FlowContext for StatementContext {
    fn in_override(&self) -> bool {
        self.flow.in_override
    }
    fn diagnostic_call(&self) -> Option<crate::lexer::Span> {
        self.flow.diagnostic_call
    }
    fn result_slot(&self) -> Option<&crate::ast::statement::ResultSlot> {
        self.flow.result_slot.as_deref()
    }
    fn belong(&self) -> &EnumBool<InterfaceIndex, FuncIndex> {
        &self.belong
    }
    fn loop_scope(&self) -> Option<(usize, SupperScopeType)> {
        std::iter::once(self.flow.current_scope)
            .chain(self.flow.enclosing_scopes.iter().rev().copied())
            .find(|(_, kind)| matches!(kind, SupperScopeType::For | SupperScopeType::While))
    }
}
pub trait BindingLookup: 'static {
    fn lookup(&self, name: &str) -> Option<&Arc<Binding>>;
    fn is_parameter(&self, name: &str) -> bool;
    fn generic_parameter(&self, name: &str) -> Option<GenericIndex>;
    fn resolve(&self, name: &str) -> Option<ContextBinding<'_>>;
}
impl BindingLookup for StatementContext {
    fn lookup(&self, name: &str) -> Option<&Arc<Binding>> {
        match self.resolve(name)? {
            ContextBinding::Variable(variable) => Some(variable),
            ContextBinding::Generic(_) => None,
        }
    }
    fn is_parameter(&self, name: &str) -> bool {
        if name == "self" {
            self.receiver.is_some()
        } else {
            self.parameters.contains_key(name)
        }
    }
    fn generic_parameter(&self, name: &str) -> Option<GenericIndex> {
        self.generic_parameters.get(name).copied()
    }
    fn resolve(&self, name: &str) -> Option<ContextBinding<'_>> {
        self.receiver
            .as_ref()
            .filter(|receiver| receiver.name == name)
            .or_else(|| {
                self.frames
                    .iter()
                    .rev()
                    .find_map(|frame| frame.lookup(name))
            })
            .map(ContextBinding::Variable)
            .or_else(|| {
                self.generic_parameters
                    .get(name)
                    .copied()
                    .map(ContextBinding::Generic)
            })
            .or_else(|| self.parameters.get(name).map(ContextBinding::Variable))
    }
}
/// Read-only access for expression lowering. Fork before entering a nested body.
pub trait StatementView:
    BindingLookup + FlowContext + EnvironmentLookup + crate::ast::types::TypeContext
{
    fn fork(&self) -> StatementContext;
    fn type_bindings(&self) -> &HashMap<String, crate::ast::TypeIndex>;
    fn instantiation_actives(&self) -> Option<&crate::ast::function::InstantiationActives>;
}
impl StatementView for StatementContext {
    fn fork(&self) -> StatementContext {
        self.clone()
    }
    fn type_bindings(&self) -> &HashMap<String, crate::ast::TypeIndex> {
        &self.type_bindings
    }
    fn instantiation_actives(&self) -> Option<&crate::ast::function::InstantiationActives> {
        self.instantiation_actives.as_ref()
    }
}
/// Scope operations available during body lowering. Signature setup stays with the owner.
pub trait StatementScope: StatementView {
    fn push_scope(&mut self, scope_type: SupperScopeType);
    /// Preserve the root frame and return nested bindings in cleanup order.
    fn pop_frame(&mut self) -> Option<ScopeFrame>;
    fn declare(&mut self, config: &mut dyn Diagnostics, variable: Arc<Binding>, span: Span)
    -> bool;
    fn remember_failed_binding(&mut self, name: String, span: Span);
}
impl StatementScope for StatementContext {
    fn push_scope(&mut self, scope_type: SupperScopeType) {
        self.flow.enclosing_scopes.push(self.flow.current_scope);
        self.flow.current_scope = (self.frames.len(), scope_type);
        self.frames.push(ScopeFrame::new());
    }
    fn pop_frame(&mut self) -> Option<ScopeFrame> {
        if self.frames.len() == 1 {
            return None;
        }
        self.flow.current_scope = self
            .flow
            .enclosing_scopes
            .pop()
            .expect("nested frame has parent scope");
        self.frames.pop()
    }
    fn declare(
        &mut self,
        config: &mut dyn Diagnostics,
        variable: Arc<Binding>,
        span: Span,
    ) -> bool {
        if !self.check_insert(config, &variable, span) {
            return false;
        }
        self.frames
            .last_mut()
            .expect("statement context always has a root frame")
            .declare(variable)
            .expect("checked all visible bindings before insertion");
        true
    }
    fn remember_failed_binding(&mut self, name: String, span: Span) {
        if self.resolve(&name).is_none() {
            let mut variable = Binding::poison();
            let binding = Arc::get_mut(&mut variable).expect("new poison binding");
            binding.name = name;
            binding.declaration_span = span;
            let _ = self
                .frames
                .last_mut()
                .expect("root frame")
                .declare(variable);
        }
    }
}

#[cfg(test)]
mod tests;
