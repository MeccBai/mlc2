//! Instance identities and active specializations.
use mlc_core::{
    FuncIndex, InterfaceIndex, TypeIndex, UnitIndex,
    constant::{ConstParam, ConstantData},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstanceIndex {
    Type(TypeIndex),
    Function(FuncIndex),
    Interface(InterfaceIndex),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Template {
    Function(FuncIndex),
    Interface(InterfaceIndex),
    Unit(UnitIndex),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InstanceKey {
    pub template: Template,
    pub types: Vec<TypeIndex>,
    pub constants: Vec<(TypeIndex, ConstantData)>,
}
impl InstanceKey {
    pub fn new(
        template: Template,
        types: Vec<TypeIndex>,
        params: &[ConstParam],
        values: &HashMap<String, (TypeIndex, ConstantData)>,
    ) -> Self {
        Self {
            template,
            types,
            constants: params.iter().map(|p| values[&p.name].clone()).collect(),
        }
    }
}

impl Default for InstantiationActives {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(HashMap::new())))
    }
}

/// Local to one worker's recursion chain. Lookups return copies so that parsing
/// a nested body never keeps the registry locked.
#[derive(Debug, Clone)]
pub struct InstantiationActives(Arc<Mutex<HashMap<InstanceKey, InstanceIndex>>>);

impl PartialEq for InstantiationActives {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.0, &other.0) {
            return true;
        }
        let snapshot = self.0.lock().unwrap().clone();
        snapshot == *other.0.lock().unwrap()
    }
}
impl Eq for InstantiationActives {}

impl InstantiationActives {
    pub fn get(&self, key: &InstanceKey) -> Option<InstanceIndex> {
        self.0.lock().unwrap().get(key).copied()
    }
    pub fn insert(&self, key: InstanceKey, value: InstanceIndex) {
        self.0.lock().unwrap().insert(key, value);
    }
    pub fn remove(&self, key: &InstanceKey) {
        self.0.lock().unwrap().remove(key);
    }
    pub fn is_empty(&self) -> bool {
        self.0.lock().unwrap().is_empty()
    }
    pub fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}
