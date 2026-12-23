//! Scoped symbol access. Views never expose an arena or the backing table.
use super::*;
use ast::{
    config::FileId,
    constraints::Declaration,
    function::{
        TemplateBody,
        instantiate::{InstanceIndex, InstanceKey},
    },
    generic::UnitIndex,
    types::FunctionType,
};
use std::collections::BTreeMap;
type Operators = HashMap<(String, mlc_syntax::operators::Operator), Vec<(InterfaceIndex, bool)>>;
type Initializers = Result<ast::linear::GlobalInitializers, ast::linear::EirError>;

#[derive(Clone, Copy)]
pub struct FileView<'a>(pub(super) &'a SymbolTable);
impl<'a> FileView<'a> {
    pub(crate) fn file_id(self) -> FileId {
        self.0.types.file_id()
    }
    pub(crate) fn types(self) -> impl Iterator<Item = (&'a String, TypeIndex, &'a CompileType)> {
        self.0.types.entries()
    }
    pub(crate) fn function_index(self, f: &FunctionType) -> Option<TypeIndex> {
        self.0.types.function_index(f)
    }
    pub(crate) fn type_by_name(self, name: &String) -> Option<TypeIndex> {
        self.0.types.get_by_name(name)
    }
    pub(crate) fn unit_by_name(self, name: &String) -> Option<UnitIndex> {
        self.0.generics.units.get_by_name(name)
    }
    pub(crate) fn function_by_name(self, name: &String) -> Option<FuncIndex> {
        self.0.functions.get_by_name(name)
    }
    pub(crate) fn generic_function_by_name(self, name: &String) -> Option<FuncIndex> {
        self.0.generics.functions.get_by_name(name)
    }
    pub(crate) fn parameter_by_name(self, name: &String) -> Option<GenericIndex> {
        self.0.generics.parameters.get_by_name(name)
    }
    pub(crate) fn functions_declared(self) -> bool {
        self.0.functions_declared
    }
    pub(crate) fn instance_key(self, key: &InstanceKey) -> Option<&'a InstanceIndex> {
        self.0.instances.keys.get(key)
    }
    pub(crate) fn instance(self, node: ast::linear::Callable) -> Option<ast::Function> {
        node.instance(self.0)
    }
    pub(crate) fn function_instances(self) -> impl Iterator<Item = &'a FuncBody> {
        self.0.instances.functions.values()
    }
    pub(crate) fn interface_instances(self) -> impl Iterator<Item = &'a Interface> {
        self.0.instances.interfaces.values()
    }
    pub(crate) fn function_template(self, id: &FuncIndex) -> Option<&'a Arc<TemplateBody>> {
        self.0.function_templates.get(id)
    }
    pub(crate) fn interface_template(self, id: &InterfaceIndex) -> Option<&'a Arc<TemplateBody>> {
        self.0.interface_templates.get(id)
    }
    pub(crate) fn contains_name(self, name: &str) -> bool {
        self.0.names.contains(name)
    }
    pub(crate) fn operators(self) -> &'a Operators {
        &self.0.operator_interfaces
    }
    pub(crate) fn initializers(self) -> &'a Initializers {
        &self.0.global_initializers
    }
    pub(crate) fn exported_usings(self) -> &'a HashSet<String> {
        &self.0.exported_usings
    }
    pub(crate) fn dispatch_tables(self) -> &'a BTreeMap<String, ast::dispatch::Table> {
        &self.0.tables
    }
    pub(crate) fn owns_global(self, binding: &Arc<Binding>) -> bool {
        self.0.owns_global(binding)
    }
    pub(crate) fn capability(self, id: GenericIndex) -> Option<&'a Declaration> {
        self.0.capabilities.get(&id)
    }
    pub(crate) fn declaration_span(self, name: &str) -> Option<crate::parser::out::Span> {
        self.0.declaration_span(name)
    }
    pub(crate) fn purity(self, name: &str) -> Option<&'a bool> {
        self.0.purity.get(name)
    }
    pub(crate) fn ctfe_eligibility(self, name: &str) -> Option<&'a bool> {
        self.0.ctfe_eligibility.get(name)
    }
    pub(crate) fn specializations(self) -> &'a ast::specialization::Table {
        &self.0.specializations
    }
}
/// Mutations are confined to the current file; declarations still go through the freeze check.
pub struct FileEdit<'a>(pub(super) &'a mut SymbolTable);
impl<'a> FileEdit<'a> {
    pub(crate) fn insert_parameter(self, name: String, value: GenericParameter) -> GenericIndex {
        self.0.generics.parameters.insert(name, value)
    }
    pub(crate) fn insert_parameter_instance(
        self,
        name: String,
        value: GenericParameter,
    ) -> GenericIndex {
        self.0.generics.parameters.insert_instance(name, value)
    }
    pub(crate) fn insert_unit(self, name: String, value: UnitType) -> UnitIndex {
        self.0.generics.units.insert(name, value)
    }
    pub(crate) fn insert_unit_instance(self, name: String, value: UnitType) -> UnitIndex {
        self.0.generics.units.insert_instance(name, value)
    }
    pub(crate) fn set_parameter(self, id: &GenericIndex, value: GenericParameter) {
        self.0.generics.parameters.set(id, value)
    }
    pub(crate) fn set_unit(self, id: &UnitIndex, value: UnitType) {
        self.0.generics.units.set(id, value);
    }
    pub(crate) fn insert_generic_function(self, name: String, value: FuncSymbol) -> FuncIndex {
        self.0.generics.functions.insert(name, value)
    }
    pub(crate) fn insert_generic_interface(
        self,
        name: String,
        value: InterfaceSymbol,
    ) -> InterfaceIndex {
        self.0.generics.interfaces.insert(name, value)
    }
    pub(crate) fn insert_function(self, name: String, value: FuncSymbol) -> FuncIndex {
        self.0.functions.insert(name, value)
    }
    pub(crate) fn insert_function_instance(self, name: String, value: FuncSymbol) -> FuncIndex {
        self.0.functions.insert_instance(name, value)
    }
    pub(crate) fn forget_function(self, name: &str) {
        self.0.functions.forget_name(name);
    }
    pub(crate) fn insert_interface(self, name: String, value: InterfaceSymbol) -> InterfaceIndex {
        self.0.interfaces.insert(name, value)
    }
    pub(crate) fn insert_interface_instance(
        self,
        name: String,
        value: InterfaceSymbol,
    ) -> InterfaceIndex {
        self.0.interfaces.insert_instance(name, value)
    }
    pub(crate) fn forget_interface(self, name: &str) {
        self.0.interfaces.forget_name(name);
    }
    pub(crate) fn insert_type_instance(self, name: String, value: CompileType) -> TypeIndex {
        self.0.types.insert_instance(name, value)
    }
    pub(crate) fn forget_type(self, name: &str) {
        self.0.types.forget_name(name);
    }
    pub(crate) fn set_type(self, id: &TypeIndex, value: CompileType) {
        self.0.types.set(id, value);
    }
    pub(crate) fn insert_holder(self, name: String, value: CompileType) -> TypeIndex {
        self.0.types.insert_holder(name, value)
    }
    pub(crate) fn register_instance(self, key: InstanceKey, index: InstanceIndex) {
        self.0.instances.keys.insert(key, index);
    }
    pub(crate) fn store_function(self, index: FuncIndex, body: FuncBody) {
        self.0.instances.functions.insert(index, body);
    }
    pub(crate) fn store_interface(self, index: InterfaceIndex, body: Interface) {
        self.0.instances.interfaces.insert(index, body);
    }
    pub(crate) fn store_function_template(self, index: FuncIndex, body: Arc<TemplateBody>) {
        self.0
            .declarations_mut()
            .function_templates
            .insert(index, body);
    }
    pub(crate) fn store_interface_template(self, index: InterfaceIndex, body: Arc<TemplateBody>) {
        self.0
            .declarations_mut()
            .interface_templates
            .insert(index, body);
    }
    pub(crate) fn store_dispatch_table(self, name: String, table: ast::dispatch::Table) {
        self.0.declarations_mut().tables.insert(name, table);
    }
    pub(crate) fn declare_capability(self, id: GenericIndex, declaration: Declaration) {
        self.0
            .declarations_mut()
            .capabilities
            .insert(id, declaration);
    }
    pub(crate) fn store_global(self, name: String, entry: (usize, Arc<Binding>)) {
        self.0.globals.insert(name, entry);
    }
    pub(crate) fn export_global(self, name: String) {
        self.0.exported_globals.insert(name);
    }
    pub(crate) fn set_ctfe_eligibility(self, name: String, eligible: bool) {
        self.0.ctfe_eligibility.insert(name, eligible);
    }
    pub(crate) fn set_purity(self, name: String, pure: bool) {
        self.0.purity.insert(name, pure);
    }
    pub(crate) fn set_specializations(self, table: ast::specialization::Table) {
        self.0.declarations_mut().specializations = table;
    }
    pub(crate) fn take_specializations(self) -> ast::specialization::Table {
        std::mem::take(&mut self.0.declarations_mut().specializations)
    }
    pub(crate) fn initializers(self) -> &'a mut Initializers {
        &mut self.0.global_initializers
    }
    pub(crate) fn declare_functions(self) {
        self.0.declarations_mut().functions_declared = true;
    }
    pub(crate) fn add_operator(
        self,
        key: (String, mlc_syntax::operators::Operator),
        entry: (InterfaceIndex, bool),
    ) {
        self.0
            .declarations_mut()
            .operator_interfaces
            .entry(key)
            .or_default()
            .push(entry);
    }
    pub(crate) fn set_capability_summary(
        self,
        id: GenericIndex,
        summary: mlc_gir::capability::Summary<GenericIndex>,
    ) {
        self.0
            .declarations_mut()
            .capabilities
            .get_mut(&id)
            .unwrap()
            .summary = Some(Arc::new(summary));
    }
}
