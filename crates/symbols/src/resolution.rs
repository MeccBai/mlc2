//! Object-safe compiler queries. Each consumer selects the smallest capability it needs.
use crate::{
    ExportSymbol, ScopeControl,
    table::{FileEdit, FileView, SymbolTable, TableModel},
    types::{TypeLookup, TypeStorage},
};
use crate::{
    FileConfig,
    site::PathSymbol,
    statement::{EnumBool, FlowContext, StatementView},
};
use mlc_core::{
    FileId, FuncIndex, GenericIndex, InterfaceIndex, TypeIndex, UnitIndex,
    constant::ConstArguments,
    generic::GenericParameter,
    signature::{FuncSymbol, InterfaceSymbol},
    unit::UnitType,
};
use mlc_instance::signature::{InstanceKey, InstantiationActives};
use mlc_syntax::parser::out::Span;
use mlc_syntax::parser::out::TempPath;
use std::collections::HashMap;
/// Immutable queries shared by standalone files and package-backed workers.
pub trait SymbolLookup<M: TableModel>: TypeLookup {
    /// Distinguish an absent enclosing callable from a callable that returns void.
    fn enclosing_return_type(
        &self,
        context: Option<&dyn FlowContext>,
    ) -> Option<Option<TypeIndex>> {
        match context.map(|context| context.belong()) {
            Some(EnumBool::False(index)) if !index.is_empty() => {
                Some(self.get_function_regular(*index).ret_type)
            }
            Some(EnumBool::True(index)) if !index.is_empty() => {
                Some(self.get_interface_regular(*index).ret_type)
            }
            _ => None,
        }
    }

    fn using_target(&self, config: &M::Config, name: &str) -> Option<String> {
        let (table, config) = self
            .lexical_symbols()
            .unwrap_or((self.current_symbols(), config));
        table.using_target(
            name,
            &config.symbol_name(name),
            &crate::SymbolName::member(&config.symbol_prefix(), ""),
        )
    }

    fn resolve_path(
        &self,
        config: &M::Config,
        path: &TempPath,
        context: Option<&dyn StatementView>,
    ) -> Option<PathSymbol> {
        crate::path::resolve(
            &crate::site::Site::new(self, config),
            &path.segments,
            context.map(|c| c as &dyn crate::statement::BindingLookup),
        )
    }

    fn enum_value(
        &self,
        config: &M::Config,
        path: &TempPath,
    ) -> Result<mlc_core::constant::EnumValue, mlc_diagnostic::error::ResolveError> {
        crate::site::Site::new(self, config).enum_value(&path.segments)
    }

    fn named_export(&self, config: &M::Config, name: &str) -> Option<ExportSymbol> {
        crate::path::named_export(&crate::site::Site::new(self, config), name)
    }

    fn named_type(&self, config: &M::Config, name: &str) -> Option<TypeIndex> {
        crate::path::named_type(&crate::site::Site::new(self, config), name)
    }

    fn generic_associated(&self, template: UnitIndex, method: &str) -> Option<InterfaceIndex> {
        use crate::interface::Lookup;
        let owner = &self.get_generic_unit(template).name;
        let name = crate::SymbolName::callable(Some(owner), method);
        interfaces(self).on_template(template.file_id(), &name)
    }

    fn find_interface(&self, name: &str) -> Option<InterfaceIndex> {
        use crate::interface::Lookup;
        interfaces(self).find(name)
    }

    fn imports_file(&self, _file: FileId) -> bool {
        false
    }
    fn visible_type_name(&self, owner: FileId, name: &str) -> Option<String> {
        (self.declaration_file(name) == Some(owner)).then(|| name.to_owned())
    }
    fn declaration_file(&self, _name: &str) -> Option<FileId> {
        None
    }
    fn current_symbols(&self) -> FileView<'_, M>;
    fn symbols_in(&self, file: FileId) -> FileView<'_, M>;
    fn lookup_export(&self, _name: &str) -> Option<ExportSymbol> {
        None
    }
    fn local_type(&self, name: &str) -> Option<TypeIndex> {
        self.current_symbols().type_by_name(&name.to_owned())
    }
    fn file_config(&self, _file: FileId) -> Option<M::Config> {
        None
    }
    fn lexical_symbols(&self) -> Option<(FileView<'_, M>, &M::Config)> {
        None
    }
    fn get_function(&self, index: FuncIndex, generic: bool) -> &FuncSymbol {
        self.symbols_in(index.file_id())
            .get_function(index, generic)
    }
    fn get_function_regular(&self, index: FuncIndex) -> &FuncSymbol {
        self.get_function(index, false)
    }
    fn get_interface_regular(&self, index: InterfaceIndex) -> &InterfaceSymbol {
        self.get_interface(index, false)
    }
    fn get_interface(&self, index: InterfaceIndex, generic: bool) -> &InterfaceSymbol {
        self.symbols_in(index.file_id())
            .get_interface(index, generic)
    }
    fn get_generic_unit(&self, index: UnitIndex) -> &UnitType {
        self.symbols_in(index.file_id()).get_generic_unit(index)
    }
    fn get_generic(&self, index: GenericIndex) -> &GenericParameter {
        self.symbols_in(index.file_id()).get_generic(index)
    }
    fn get_base(&self, data: mlc_core::DataType, bits: usize, signed: bool) -> TypeIndex {
        self.current_symbols().get_base(data, bits, signed)
    }
    fn associated_interface(&self, owner: TypeIndex, name: &str) -> Option<InterfaceIndex>;
}
/// Inference can intern types without gaining declaration or instance access.
pub trait InferenceContext<M: TableModel>: SymbolLookup<M> + TypeStorage {}
impl<M: TableModel, T: SymbolLookup<M> + TypeStorage + ?Sized> InferenceContext<M> for T {}

pub trait SymbolStorage<M: TableModel>: InferenceContext<M> {
    fn edit_symbols(&mut self) -> FileEdit<'_, M>;
}
/// Claiming an instance is explicit, even though arbitration uses interior mutability.
pub trait InstanceProvider<M: TableModel> {
    fn request_instance(&self, key: &InstanceKey) -> mlc_instance::InstanceRequest;
    fn instance_ready(&mut self, _node: M::Callable) {}
}

pub trait Resolution<M: TableModel>: SymbolStorage<M> + ScopeControl + InstanceProvider<M> {
    fn instantiate_function(
        &mut self,
        template: FuncIndex,
        config: &mut M::Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex;
    fn instantiate_interface(
        &mut self,
        template: InterfaceIndex,
        config: &mut M::Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex;
}
impl<M: TableModel, T: SymbolLookup<M> + ?Sized> SymbolLookup<M> for &mut T {
    fn declaration_file(&self, name: &str) -> Option<FileId> {
        (**self).declaration_file(name)
    }
    fn imports_file(&self, file: FileId) -> bool {
        (**self).imports_file(file)
    }
    fn visible_type_name(&self, owner: FileId, name: &str) -> Option<String> {
        (**self).visible_type_name(owner, name)
    }
    fn associated_interface(&self, owner: TypeIndex, name: &str) -> Option<InterfaceIndex> {
        (**self).associated_interface(owner, name)
    }
    fn current_symbols(&self) -> FileView<'_, M> {
        (**self).current_symbols()
    }
    fn symbols_in(&self, file: FileId) -> FileView<'_, M> {
        (**self).symbols_in(file)
    }
    fn lookup_export(&self, name: &str) -> Option<ExportSymbol> {
        (**self).lookup_export(name)
    }
    fn local_type(&self, name: &str) -> Option<TypeIndex> {
        (**self).local_type(name)
    }
    fn file_config(&self, file: FileId) -> Option<M::Config> {
        (**self).file_config(file)
    }
    fn lexical_symbols(&self) -> Option<(FileView<'_, M>, &M::Config)> {
        (**self).lexical_symbols()
    }
}
impl<M: TableModel, T: SymbolStorage<M> + ?Sized> SymbolStorage<M> for &mut T {
    fn edit_symbols(&mut self) -> FileEdit<'_, M> {
        (**self).edit_symbols()
    }
}
impl<M: TableModel, T: InstanceProvider<M> + ?Sized> InstanceProvider<M> for &mut T {
    fn request_instance(&self, key: &InstanceKey) -> mlc_instance::InstanceRequest {
        (**self).request_instance(key)
    }
    fn instance_ready(&mut self, node: M::Callable) {
        (**self).instance_ready(node);
    }
}
impl<M: TableModel> SymbolStorage<M> for SymbolTable<M> {
    fn edit_symbols(&mut self) -> FileEdit<'_, M> {
        self.edit()
    }
}
impl<M: TableModel> InstanceProvider<M> for SymbolTable<M> {
    fn request_instance(&self, key: &InstanceKey) -> mlc_instance::InstanceRequest {
        self.instances.request(self.types.file_id(), key, None)
    }
}
pub trait Instantiation: TableModel {
    fn instantiate_function<S: Resolution<Self>>(
        symbols: &mut S,
        template: FuncIndex,
        config: &mut Self::Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex;
    fn instantiate_interface<S: Resolution<Self>>(
        symbols: &mut S,
        template: InterfaceIndex,
        config: &mut Self::Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex;
}
impl<M: Instantiation, T: SymbolStorage<M> + ScopeControl + InstanceProvider<M>> Resolution<M>
    for T
{
    fn instantiate_function(
        &mut self,
        template: FuncIndex,
        config: &mut M::Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex {
        M::instantiate_function(self, template, config, params, constants, actives, span)
    }
    fn instantiate_interface(
        &mut self,
        template: InterfaceIndex,
        config: &mut M::Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex {
        M::instantiate_interface(self, template, config, params, constants, actives, span)
    }
}
/// Expose read-only interface indices to the shared lookup policy.
pub fn interfaces<M: TableModel, S: SymbolLookup<M> + ?Sized>(
    symbols: &S,
) -> impl crate::interface::Lookup<Index = InterfaceIndex> + '_ {
    Interfaces(symbols, std::marker::PhantomData::<M>)
}
struct Interfaces<'a, S: ?Sized, M>(&'a S, std::marker::PhantomData<M>);
impl<M: TableModel, S: SymbolLookup<M> + ?Sized> crate::interface::Lookup for Interfaces<'_, S, M> {
    type Index = InterfaceIndex;
    fn local(&self, name: &str, generic: bool) -> Option<InterfaceIndex> {
        self.0.current_symbols().interface_index(name, generic)
    }
    fn declared(&self, file: FileId, name: &str, generic: bool) -> Option<InterfaceIndex> {
        self.0.symbols_in(file).interface_index(name, generic)
    }
    fn imported(&self, name: &str, generic: bool) -> Option<InterfaceIndex> {
        match self.0.lookup_export(name) {
            Some(ExportSymbol::Interface {
                index,
                generic: kind,
            }) if kind == generic => Some(index),
            _ => None,
        }
    }
}

impl<M: TableModel> SymbolLookup<M> for SymbolTable<M> {
    fn current_symbols(&self) -> FileView<'_, M> {
        self.view()
    }
    fn symbols_in(&self, file: FileId) -> FileView<'_, M> {
        assert_eq!(file, self.types.file_id());
        self.view()
    }
    fn associated_interface(&self, owner: TypeIndex, name: &str) -> Option<InterfaceIndex> {
        use crate::interface::Lookup;
        interfaces(self).associated(name, false, || owner.file_id(), || None)
    }
}
