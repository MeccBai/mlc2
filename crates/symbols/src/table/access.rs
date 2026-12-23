//! Scoped queries and edits never expose the backing table or its arenas.
use super::*;
#[derive(Clone, Copy)]
pub struct FileView<'a, M: TableModel>(pub(super) &'a SymbolTable<M>);
impl<'a, M: TableModel> FileView<'a, M> {
    pub fn get_function(self, index: FuncIndex, generic: bool) -> &'a FuncSymbol {
        if generic {
            self.0.generics.functions.get(index)
        } else {
            self.0.functions.get(index)
        }
    }
    pub fn get_interface(self, index: InterfaceIndex, generic: bool) -> &'a InterfaceSymbol {
        if generic {
            self.0.generics.interfaces.get(index)
        } else {
            self.0.interfaces.get(index)
        }
    }
    pub fn global(self, name: &str) -> Option<&'a Arc<Binding>> {
        self.0.globals.get(name).map(|(_, binding)| binding)
    }
    pub fn exported_global(self, name: &str) -> Option<&'a Arc<Binding>> {
        if !self.0.exported_globals.contains(name) {
            return None;
        }
        self.global(name)
    }
    pub fn function_named(self, name: &str, generic: bool) -> Option<FuncIndex> {
        if generic {
            self.0.generics.functions.lookup(name)
        } else {
            self.0.functions.lookup(name)
        }
    }
    pub fn interface_index(self, name: &str, generic: bool) -> Option<InterfaceIndex> {
        if generic {
            self.0.generics.interfaces.lookup(name)
        } else {
            self.0.interfaces.lookup(name)
        }
    }
    pub fn get_generic_unit(self, index: UnitIndex) -> &'a UnitType {
        self.0.generics.units.get(index)
    }
    pub fn get_generic(self, index: GenericIndex) -> &'a GenericParameter {
        self.0.generics.parameters.get(index)
    }
    pub fn get_base(self, data: DataType, bits: usize, signed: bool) -> TypeIndex {
        self.0.get_base(data, bits, signed)
    }
    pub fn using_target(self, name: &str, qualified: &str, prefix: &str) -> Option<String> {
        self.0
            .usings
            .get(name)
            .or_else(|| self.0.usings.get(qualified))
            .map(|target| target.strip_prefix(prefix).unwrap_or(&target).to_owned())
    }
    pub fn target_layout(self) -> TargetLayout {
        self.0.target_layout()
    }
    pub fn request_instance(
        self,
        key: &InstanceKey,
        workers: Option<&mlc_instance::InstanceWorkers>,
    ) -> mlc_instance::InstanceRequest {
        self.0.instances.request(self.file_id(), key, workers)
    }
    pub fn file_id(self) -> FileId {
        self.0.types.file_id()
    }
    pub fn types(self) -> impl Iterator<Item = (&'a String, TypeIndex, &'a CompileType)> {
        self.0.types.entries()
    }
    pub fn function_index(self, f: &FunctionType) -> Option<TypeIndex> {
        self.0.types.function_index(f)
    }
    pub fn type_by_name(self, name: &String) -> Option<TypeIndex> {
        self.0.types.get_by_name(name)
    }
    pub fn unit_by_name(self, name: &String) -> Option<UnitIndex> {
        self.0.generics.units.get_by_name(name)
    }
    pub fn parameter_by_name(self, name: &String) -> Option<GenericIndex> {
        self.0.generics.parameters.get_by_name(name)
    }
    pub fn functions_declared(self) -> bool {
        self.0.functions_declared
    }
    pub fn instance_key(self, key: &InstanceKey) -> Option<&'a InstanceIndex> {
        self.0.instances.keys.get(key)
    }
    pub fn function_instance(self, id: FuncIndex) -> Option<&'a M::FuncBody> {
        self.0.instances.functions.get(&id)
    }
    pub fn interface_instance(self, id: InterfaceIndex) -> Option<&'a M::Interface> {
        self.0.instances.interfaces.get(&id)
    }
    pub fn function_instances(self) -> impl Iterator<Item = &'a M::FuncBody> {
        self.0.instances.functions.values()
    }
    pub fn interface_instances(self) -> impl Iterator<Item = &'a M::Interface> {
        self.0.instances.interfaces.values()
    }
    pub fn function_template(self, id: &FuncIndex) -> Option<&'a Arc<M::TemplateBody>> {
        self.0.function_templates.get(id)
    }
    pub fn interface_template(self, id: &InterfaceIndex) -> Option<&'a Arc<M::TemplateBody>> {
        self.0.interface_templates.get(id)
    }
    pub fn contains_name(self, name: &str) -> bool {
        self.0.names.contains(name)
    }
    pub fn operators(self) -> &'a Operators {
        &self.0.operator_interfaces
    }
    pub fn initializers(self) -> &'a Result<M::Initializers, ElirError> {
        &self.0.global_initializers
    }
    pub fn exported_usings(self) -> &'a HashSet<String> {
        &self.0.exported_usings
    }
    pub fn dispatch_tables(self) -> &'a BTreeMap<String, DispatchTable> {
        &self.0.tables
    }
    pub fn owns_global(self, binding: &Arc<Binding>) -> bool {
        self.0.owns_global(binding)
    }
    pub fn capability(self, id: GenericIndex) -> Option<&'a Declaration> {
        self.0.capabilities.get(&id)
    }
    pub fn declaration_span(self, name: &str) -> Option<Span> {
        self.0.declaration_span(name)
    }
    pub fn purity(self, name: &str) -> Option<&'a bool> {
        self.0.purity.get(name)
    }
    pub fn ctfe_eligibility(self, name: &str) -> Option<&'a bool> {
        self.0.ctfe_eligibility.get(name)
    }
    pub fn specializations(self) -> &'a M::Specializations {
        &self.0.specializations
    }
}
/// Mutations are confined to the current file; declarations still go through the freeze check.
pub struct FileEdit<'a, M: TableModel>(pub(super) &'a mut SymbolTable<M>);
impl<'a, M: TableModel> FileEdit<'a, M> {
    pub fn insert_type(self, name: String, ty: CompileType) -> TypeIndex {
        self.0.types.insert(name, ty)
    }
    pub fn insert_parameter(self, name: String, value: GenericParameter) -> GenericIndex {
        self.0.generics.parameters.insert(name, value)
    }
    pub fn insert_parameter_instance(self, name: String, value: GenericParameter) -> GenericIndex {
        self.0.generics.parameters.insert_instance(name, value)
    }
    pub fn insert_unit(self, name: String, value: UnitType) -> UnitIndex {
        self.0.generics.units.insert(name, value)
    }
    pub fn insert_unit_instance(self, name: String, value: UnitType) -> UnitIndex {
        self.0.generics.units.insert_instance(name, value)
    }
    pub fn set_parameter(self, id: &GenericIndex, value: GenericParameter) {
        self.0.generics.parameters.set(id, value)
    }
    pub fn set_unit(self, id: &UnitIndex, value: UnitType) {
        self.0.generics.units.set(id, value);
    }
    pub fn insert_generic_function(self, name: String, value: FuncSymbol) -> FuncIndex {
        self.0.generics.functions.insert(name, value)
    }
    pub fn insert_generic_interface(self, name: String, value: InterfaceSymbol) -> InterfaceIndex {
        self.0.generics.interfaces.insert(name, value)
    }
    pub fn insert_function(self, name: String, value: FuncSymbol) -> FuncIndex {
        self.0.functions.insert(name, value)
    }
    pub fn insert_function_instance(self, name: String, value: FuncSymbol) -> FuncIndex {
        self.0.functions.insert_instance(name, value)
    }
    pub fn forget_function(self, name: &str) {
        self.0.functions.forget_name(name);
    }
    pub fn insert_interface(self, name: String, value: InterfaceSymbol) -> InterfaceIndex {
        self.0.interfaces.insert(name, value)
    }
    pub fn insert_interface_instance(self, name: String, value: InterfaceSymbol) -> InterfaceIndex {
        self.0.interfaces.insert_instance(name, value)
    }
    pub fn forget_interface(self, name: &str) {
        self.0.interfaces.forget_name(name);
    }
    pub fn insert_type_instance(self, name: String, value: CompileType) -> TypeIndex {
        self.0.types.insert_instance(name, value)
    }
    pub fn forget_type(self, name: &str) {
        self.0.types.forget_name(name);
    }
    pub fn set_type(self, id: &TypeIndex, value: CompileType) {
        self.0.types.set(id, value);
    }
    pub fn insert_holder(self, name: String, value: CompileType) -> TypeIndex {
        self.0.types.insert_holder(name, value)
    }
    pub fn register_instance(self, key: InstanceKey, index: InstanceIndex) {
        self.0.instances.keys.insert(key, index);
    }
    pub fn store_function(self, index: FuncIndex, body: M::FuncBody) {
        self.0.instances.functions.insert(index, body);
    }
    pub fn store_interface(self, index: InterfaceIndex, body: M::Interface) {
        self.0.instances.interfaces.insert(index, body);
    }
    pub fn store_function_template(self, index: FuncIndex, body: Arc<M::TemplateBody>) {
        self.0
            .declarations_mut()
            .function_templates
            .insert(index, body);
    }
    pub fn store_interface_template(self, index: InterfaceIndex, body: Arc<M::TemplateBody>) {
        self.0
            .declarations_mut()
            .interface_templates
            .insert(index, body);
    }
    pub fn store_dispatch_table(self, name: String, table: DispatchTable) {
        self.0.declarations_mut().tables.insert(name, table);
    }
    pub fn declare_capability(self, id: GenericIndex, declaration: Declaration) {
        self.0
            .declarations_mut()
            .capabilities
            .insert(id, declaration);
    }
    pub fn store_global(self, name: String, entry: (usize, Arc<Binding>)) {
        self.0.globals.insert(name, entry);
    }
    pub fn export_global(self, name: String) {
        self.0.exported_globals.insert(name);
    }
    pub fn set_ctfe_eligibility(self, name: String, eligible: bool) {
        self.0.ctfe_eligibility.insert(name, eligible);
    }
    pub fn set_purity(self, name: String, pure: bool) {
        self.0.purity.insert(name, pure);
    }
    pub fn set_specializations(self, table: M::Specializations) {
        self.0.declarations_mut().specializations = table;
    }
    pub fn take_specializations(self) -> M::Specializations {
        std::mem::take(&mut self.0.declarations_mut().specializations)
    }
    pub fn initializers(self) -> &'a mut Result<M::Initializers, ElirError> {
        &mut self.0.global_initializers
    }
    pub fn declare_functions(self) {
        self.0.declarations_mut().functions_declared = true;
    }
    pub fn add_operator(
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
    pub fn set_capability_summary(
        self,
        id: GenericIndex,
        summary: mlc_gsir::capability::Summary<GenericIndex>,
    ) {
        self.0
            .declarations_mut()
            .capabilities
            .get_mut(&id)
            .unwrap()
            .summary = Some(Arc::new(summary));
    }
}
