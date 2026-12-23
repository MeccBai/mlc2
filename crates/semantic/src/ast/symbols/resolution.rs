//! Search permission and arena access are deliberately separate.
use super::{
    ExportSymbol, FileEdit, FileView, PackageSymbolTable, PathSymbol, StatementView, SymbolTable,
};
use crate::ast::function::instantiate::InstanceKey;
use crate::ast::{
    TypeIndex,
    arena::{FuncIndex, GenericIndex, InterfaceIndex},
    config::{Config, FileId},
    function::{FuncSymbol, InterfaceSymbol},
    generic::{GenericParameter, UnitIndex},
    types::{CompileType, TypeLookup, TypeStorage, UnitType},
};
use crate::ast::{
    const_generic::ConstArguments,
    function::instantiate::{FunctionInstantiation, InstantiationActives, InterfaceInstantiation},
};
use crate::parser::out::Span;
use crate::parser::out::TempPath;
use mlc_type::Lookup;
use std::collections::HashMap;

pub use mlc_symbols::{ResolveScope, ScopeControl};
/// Full semantic context for operations that combine lookup, binding and instantiation.
pub trait Resolution: SymbolStorage + ScopeControl + InstanceProvider {
    fn instantiate_function(
        &mut self,
        template: FuncIndex,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex;
    fn instantiate_interface(
        &mut self,
        template: InterfaceIndex,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex;
}
impl<T: SymbolStorage + ScopeControl + InstanceProvider> Resolution for T {
    fn instantiate_function(
        &mut self,
        template: FuncIndex,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex {
        template.instantiate_with_consts(config, params, constants, self, actives, span)
    }
    fn instantiate_interface(
        &mut self,
        template: InterfaceIndex,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex {
        template.instantiate_with_consts(config, params, constants, self, actives, span)
    }
}

/// Immutable queries shared by standalone files and package-backed workers.
pub trait SymbolLookup: TypeLookup {
    fn imports_file(&self, _file: FileId) -> bool {
        false
    }
    fn visible_type_name(&self, owner: FileId, name: &str) -> Option<String> {
        (self.declaration_file(name) == Some(owner)).then(|| name.to_owned())
    }
    fn declaration_file(&self, _name: &str) -> Option<FileId> {
        None
    }
    fn current_symbols(&self) -> FileView<'_>;
    fn symbols_in(&self, file: FileId) -> FileView<'_>;
    fn lookup_export(&self, _name: &str) -> Option<ExportSymbol> {
        None
    }
    fn local_type(&self, name: &str) -> Option<TypeIndex> {
        self.current_symbols().0.types.get_by_name(&name.to_owned())
    }
    fn file_config(&self, _file: FileId) -> Option<Config> {
        None
    }
    fn lexical_symbols(&self) -> Option<(FileView<'_>, &Config)> {
        None
    }
    fn get_function(&self, index: FuncIndex, generic: bool) -> &FuncSymbol {
        let file = self.symbols_in(index.file_id()).0;
        if generic {
            file.generics.functions.get(index)
        } else {
            file.functions.get(index)
        }
    }
    fn get_function_regular(&self, index: FuncIndex) -> &FuncSymbol {
        self.get_function(index, false)
    }
    fn get_interface_regular(&self, index: InterfaceIndex) -> &InterfaceSymbol {
        self.get_interface(index, false)
    }
    fn get_interface(&self, index: InterfaceIndex, generic: bool) -> &InterfaceSymbol {
        let file = self.symbols_in(index.file_id()).0;
        if generic {
            file.generics.interfaces.get(index)
        } else {
            file.interfaces.get(index)
        }
    }
    fn get_generic_unit(&self, index: UnitIndex) -> &UnitType {
        self.symbols_in(index.file_id()).0.generics.units.get(index)
    }
    fn get_generic(&self, index: GenericIndex) -> &GenericParameter {
        self.symbols_in(index.file_id())
            .0
            .generics
            .parameters
            .get(index)
    }
    fn get_base(
        &self,
        data: crate::ast::types::base_type::DataType,
        bits: usize,
        signed: bool,
    ) -> TypeIndex {
        self.current_symbols().0.get_base(data, bits, signed)
    }
    fn using_target(&self, config: &Config, name: &str) -> Option<String> {
        let (table, config) = self
            .lexical_symbols()
            .unwrap_or((self.current_symbols(), config));
        table.0.using_target(config, name)
    }

    fn resolve_path(
        &self,
        config: &Config,
        path: &TempPath,
        context: Option<&dyn StatementView>,
    ) -> Option<PathSymbol> {
        mlc_symbols::path::resolve(
            &super::path::Site::new(self, config),
            &path.segments,
            context.map(|c| c as &dyn super::BindingLookup),
        )
    }

    fn enum_value(
        &self,
        config: &Config,
        path: &TempPath,
    ) -> Result<crate::ast::operand::EnumValue, crate::diagnostic::error::ResolveError> {
        super::path::Site::new(self, config).enum_value(&path.segments)
    }

    fn named_export(&self, config: &Config, name: &str) -> Option<ExportSymbol> {
        mlc_symbols::path::named_export(&super::path::Site::new(self, config), name)
    }

    fn named_type(&self, config: &Config, name: &str) -> Option<TypeIndex> {
        mlc_symbols::path::named_type(&super::path::Site::new(self, config), name)
    }

    fn generic_associated(&self, template: UnitIndex, method: &str) -> Option<InterfaceIndex> {
        use mlc_symbols::interface::Lookup;
        let owner = &self.get_generic_unit(template).name;
        let name = crate::ast::symbol_name::SymbolName::callable(Some(owner), method);
        super::resolver::Interfaces(self).on_template(template.file_id(), &name)
    }

    fn find_interface(&self, name: &str) -> Option<InterfaceIndex> {
        use mlc_symbols::interface::Lookup;
        super::resolver::Interfaces(self).find(name)
    }

    fn associated_interface(&self, owner: TypeIndex, name: &str) -> Option<InterfaceIndex> {
        use mlc_symbols::interface::Lookup;
        super::resolver::Interfaces(self).associated(name, false, || owner.file_id(), || None)
    }
}
/// Inference can intern types without gaining declaration or instance access.
pub trait InferenceContext: SymbolLookup + TypeStorage {}
impl<T: SymbolLookup + TypeStorage + ?Sized> InferenceContext for T {}

pub trait SymbolStorage: InferenceContext {
    fn edit_symbols(&mut self) -> FileEdit<'_>;
}
/// Claiming an instance is explicit, even though arbitration uses interior mutability.
pub trait InstanceProvider {
    fn request_instance(&self, key: &InstanceKey) -> super::Request;
    fn instance_ready(&mut self, _node: crate::ast::linear::Callable) {}
}

impl mlc_type::Storage<crate::ast::types::CompilerTypes> for SymbolTable {
    fn insert_type(&mut self, name: String, ty: CompileType) -> TypeIndex {
        self.types.insert(name, ty)
    }
}
impl SymbolLookup for SymbolTable {
    fn current_symbols(&self) -> FileView<'_> {
        FileView(self)
    }
    fn symbols_in(&self, file: FileId) -> FileView<'_> {
        assert_eq!(file, self.types.file_id());
        FileView(self)
    }
}
impl SymbolStorage for SymbolTable {
    fn edit_symbols(&mut self) -> FileEdit<'_> {
        FileEdit(self)
    }
}
impl ScopeControl for SymbolTable {}
impl InstanceProvider for SymbolTable {
    fn request_instance(&self, key: &InstanceKey) -> super::Request {
        self.instances.request(self.types.file_id(), key, None)
    }
}

pub struct ResolveContext<'a> {
    package: &'a mut PackageSymbolTable,
    scope: ResolveScope,
}
impl<'a> ResolveContext<'a> {
    pub fn new(package: &'a mut PackageSymbolTable, scope: ResolveScope) -> Self {
        assert!(
            package.file(scope.current).is_some(),
            "registered current file"
        );
        Self { package, scope }
    }
    pub fn scope(&self) -> &ResolveScope {
        &self.scope
    }
}
impl mlc_type::Lookup<crate::ast::types::CompilerTypes> for ResolveContext<'_> {
    fn target_layout(&self) -> crate::ast::config::TargetLayout {
        self.current_symbols().0.types.layout
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        self.package.get_type(index)
    }
}
impl mlc_type::Storage<crate::ast::types::CompilerTypes> for ResolveContext<'_> {
    fn insert_type(&mut self, name: String, ty: CompileType) -> TypeIndex {
        self.edit_symbols().0.types.insert(name, ty)
    }
}
impl SymbolLookup for ResolveContext<'_> {
    fn declaration_file(&self, name: &str) -> Option<FileId> {
        self.package.declared_file(name)
    }
    fn imports_file(&self, file: FileId) -> bool {
        self.scope.visible().imports.contains(&file)
    }
    fn visible_type_name(&self, owner: FileId, name: &str) -> Option<String> {
        self.package.visible_type_name(owner, name)
    }
    fn associated_interface(&self, owner: TypeIndex, name: &str) -> Option<InterfaceIndex> {
        use mlc_symbols::interface::Lookup;
        super::resolver::Interfaces(self).associated(
            name,
            self.scope.is_definition_site(),
            || {
                let ty = self.get_type(owner).unqualified(self).format(self);
                self.package.declared_file(&ty).unwrap_or(owner.file_id())
            },
            || match self.package.searchable.get(name) {
                Some(ExportSymbol::Interface {
                    index,
                    generic: false,
                }) => Some((*index, self.get_interface(*index, false).public)),
                _ => None,
            },
        )
    }

    fn current_symbols(&self) -> FileView<'_> {
        FileView(
            self.package
                .file(self.scope.current)
                .expect("registered current file"),
        )
    }
    fn symbols_in(&self, file: FileId) -> FileView<'_> {
        FileView(self.package.file(file).expect("registered indexed file"))
    }
    fn lookup_export(&self, name: &str) -> Option<ExportSymbol> {
        self.package.lookup_in(name, self.scope.visible())
    }
    fn local_type(&self, name: &str) -> Option<TypeIndex> {
        // Interning a qualified value must not accidentally expose the private
        // source type's name in a different file's declaration search space.
        self.package
            .local_type_name(self.scope.current, name)
            .then(|| self.current_symbols().0.types.get_by_name(&name.to_owned()))
            .flatten()
    }
    fn file_config(&self, file: FileId) -> Option<Config> {
        self.package.config(file).cloned()
    }
    fn lexical_symbols(&self) -> Option<(FileView<'_>, &Config)> {
        let file = self.scope.lexical()?.current;
        Some((self.symbols_in(file), self.package.config(file)?))
    }
}
impl SymbolStorage for ResolveContext<'_> {
    fn edit_symbols(&mut self) -> FileEdit<'_> {
        FileEdit(
            self.package
                .file_mut(self.scope.current)
                .expect("registered current file"),
        )
    }
}
impl ScopeControl for ResolveContext<'_> {
    fn select_macro(&mut self, module: &str) -> Option<ResolveScope> {
        self.scope.select_macro(&self.package.package, module)
    }
    fn select_file(&mut self, file: FileId) -> Option<ResolveScope> {
        Some(self.scope.select_file(self.package.resolve_scope(file)))
    }
    fn restore_scope(&mut self, scope: ResolveScope) {
        self.scope.restore(scope);
    }
    fn select_definition_site(&mut self) -> Option<ResolveScope> {
        Some(self.scope.select_definition_site())
    }
}
impl InstanceProvider for ResolveContext<'_> {
    fn request_instance(&self, key: &InstanceKey) -> super::Request {
        self.current_symbols().0.instances.request(
            self.scope.current,
            key,
            self.package.claims.as_ref(),
        )
    }
    fn instance_ready(&mut self, node: crate::ast::linear::Callable) {
        self.package.completed_instances.push(node);
    }
}

impl<T: SymbolLookup + ?Sized> SymbolLookup for &mut T {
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
    fn current_symbols(&self) -> FileView<'_> {
        (**self).current_symbols()
    }
    fn symbols_in(&self, file: FileId) -> FileView<'_> {
        (**self).symbols_in(file)
    }
    fn lookup_export(&self, name: &str) -> Option<ExportSymbol> {
        (**self).lookup_export(name)
    }
    fn local_type(&self, name: &str) -> Option<TypeIndex> {
        (**self).local_type(name)
    }
    fn file_config(&self, file: FileId) -> Option<Config> {
        (**self).file_config(file)
    }
    fn lexical_symbols(&self) -> Option<(FileView<'_>, &Config)> {
        (**self).lexical_symbols()
    }
}
impl<T: SymbolStorage + ?Sized> SymbolStorage for &mut T {
    fn edit_symbols(&mut self) -> FileEdit<'_> {
        (**self).edit_symbols()
    }
}
impl<T: InstanceProvider + ?Sized> InstanceProvider for &mut T {
    fn request_instance(&self, key: &InstanceKey) -> super::Request {
        (**self).request_instance(key)
    }
    fn instance_ready(&mut self, node: crate::ast::linear::Callable) {
        (**self).instance_ready(node);
    }
}
