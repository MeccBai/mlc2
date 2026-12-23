//! Bind the shared resolution contracts to the compiler's inference and instantiation implementations.
use crate::ast::{
    FuncIndex, GenericIndex, TypeIndex, arena::InterfaceIndex, config::Config,
    const_generic::ConstArguments, function::instantiate::InstantiationActives,
    linear::CompilerModel,
};
use crate::parser::out::Span;
use mlc_symbols::resolution as shared;
pub use mlc_symbols::{ResolveScope, ScopeControl};
use std::collections::HashMap;
impl shared::Instantiation for CompilerModel {
    fn instantiate_function<S: shared::Resolution<Self>>(
        symbols: &mut S,
        template: FuncIndex,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex {
        config
            .lowering()
            .instantiate_function(symbols, template, config, params, constants, actives, span)
    }
    fn instantiate_interface<S: shared::Resolution<Self>>(
        symbols: &mut S,
        template: InterfaceIndex,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex {
        config
            .lowering()
            .instantiate_interface(symbols, template, config, params, constants, actives, span)
    }
}

/// Concrete frontend bindings for the shared contracts, used by the frontend inference implementations.
pub trait SymbolLookup: shared::SymbolLookup<CompilerModel> {}
impl<T: shared::SymbolLookup<CompilerModel> + ?Sized> SymbolLookup for T {}
pub trait InferenceContext: SymbolLookup + shared::InferenceContext<CompilerModel> {}
impl<T: shared::InferenceContext<CompilerModel> + ?Sized> InferenceContext for T {}
pub trait SymbolStorage: InferenceContext + shared::SymbolStorage<CompilerModel> {}
impl<T: shared::SymbolStorage<CompilerModel> + ?Sized> SymbolStorage for T {}
pub trait InstanceProvider: shared::InstanceProvider<CompilerModel> {}
impl<T: shared::InstanceProvider<CompilerModel> + ?Sized> InstanceProvider for T {}
pub trait Resolution: SymbolStorage + InstanceProvider + shared::Resolution<CompilerModel> {}
impl<T: shared::Resolution<CompilerModel> + ?Sized> Resolution for T {}

pub type ResolveContext<'a> = mlc_symbols::target::ResolveContext<'a, CompilerModel>;
