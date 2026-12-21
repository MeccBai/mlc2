use super::{CompileType, FileId, HashMap, TypeIndex, config};
use crate::ast::types::{BaseType, FunctionType, ListType, RefType};
use std::sync::{Arc, OnceLock, RwLock};

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
enum Shape {
    TypePack(Vec<TypeIndex>),
    Base(BaseType),
    Str,
    Ref(RefType),
    List(ListType),
    Qualified(TypeIndex, bool),
    Function(
        Vec<TypeIndex>,
        Option<TypeIndex>,
        bool,
        bool,
        crate::ast::contract::Contract,
    ),
}
impl Shape {
    fn function(f: &FunctionType) -> Self {
        Self::Function(
            f.params.clone(),
            f.returns,
            f.c_abi,
            f.variadic,
            f.contract.clone(),
        )
    }
    fn of(ty: &CompileType) -> Option<Self> {
        Some(match ty {
            CompileType::TypePack(items) => Self::TypePack(items.clone()),
            CompileType::Base(b) => Self::Base(b.clone()),
            CompileType::Str => Self::Str,
            CompileType::Ref(r) => Self::Ref(r.clone()),
            CompileType::List(l) => Self::List(l.clone()),
            CompileType::Qualified { base, immut } => Self::Qualified(*base, *immut),
            CompileType::Function(f) => Self::function(f),
            CompileType::Unit(_)
            | CompileType::Enum(_)
            | CompileType::Generic(_)
            | CompileType::MacroType(_) => return None,
        })
    }
}

// Geometrically sized, write-once pages keep references stable while other
// file arenas intern more types. Indexed reads never lock the lookup map.
#[derive(Debug, Default)]
pub(crate) struct TypePool {
    keys: RwLock<HashMap<Shape, TypeIndex>>,
    pages: [OnceLock<Box<[OnceLock<CompileType>]>>; 32],
}
impl PartialEq for TypePool {
    fn eq(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        // Avoid holding locks on two pools at once.
        let keys = self.keys.read().unwrap().clone();
        if keys != *other.keys.read().unwrap() {
            return false;
        }
        (0..keys.len()).all(|i| self.slot(i).get() == other.slot(i).get())
    }
}
impl Eq for TypePool {}
impl TypePool {
    pub(crate) fn checkpoint(&self) -> usize {
        self.keys.read().unwrap().len()
    }

    // A discarded worker round may have interned shapes referencing its
    // private signatures. Keep only the prefix visible before the fork.
    pub(crate) fn prefix(&self, len: usize) -> Arc<Self> {
        let mut pool = Self::default();
        for (shape, &id) in self.keys.read().unwrap().iter() {
            if id.index < len {
                pool.slot(id.index)
                    .set(self.slot(id.index).get().unwrap().clone())
                    .unwrap();
                pool.keys.get_mut().unwrap().insert(shape.clone(), id);
            }
        }
        Arc::new(pool)
    }
    fn slot(&self, index: usize) -> &OnceLock<CompileType> {
        let page = (index + 1).ilog2() as usize;
        let size = 1usize << page;
        &self.pages[page].get_or_init(|| (0..size).map(|_| OnceLock::new()).collect())
            [index + 1 - size]
    }
    fn intern(&self, key: Shape, ty: CompileType) -> TypeIndex {
        if let Some(&id) = self.keys.read().unwrap().get(&key) {
            return id;
        }
        // A competing worker may have published the same shape in the meantime.
        let mut keys = self.keys.write().unwrap();
        let next = keys.len();
        *keys.entry(key).or_insert_with(|| {
            self.slot(next).set(ty).expect("fresh type slot");
            TypeIndex::new(FileId::TYPES, next)
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeArena {
    pub layout: config::TargetLayout,
    file: FileId,
    local: super::NamedArena<CompileType>,
    pub(crate) pool: Arc<TypePool>,
}
impl TypeArena {
    pub(crate) fn function_index(&self, f: &FunctionType) -> Option<TypeIndex> {
        self.pool
            .keys
            .read()
            .unwrap()
            .get(&Shape::function(f))
            .copied()
    }
    pub fn for_file(file: FileId) -> Self {
        Self::with_pool(file, Default::default())
    }
    pub fn empty() -> Self {
        Self::for_file(FileId::new(1))
    }
    pub(crate) fn with_pool(file: FileId, pool: Arc<TypePool>) -> Self {
        Self {
            file,
            pool,
            layout: Default::default(),
            local: super::NamedArena::for_file(file),
        }
    }
    pub fn file_id(&self) -> FileId {
        self.file
    }
    pub(crate) fn begin_workers(&mut self) {
        self.local.begin_workers();
    }
    pub(crate) fn end_workers(&mut self) {
        self.local.end_workers();
    }
    pub(crate) fn insert_holder(&mut self, name: String, ty: CompileType) -> TypeIndex {
        self.local.insert_holder(name, ty)
    }
    pub(crate) fn freeze(&mut self) {
        self.local.freeze();
    }
    pub(crate) fn insert_instance(&mut self, name: String, ty: CompileType) -> TypeIndex {
        assert_ne!(self.file, FileId::TYPES);
        self.local.insert_instance(name, ty)
    }
    pub fn insert(&mut self, name: String, ty: CompileType) -> TypeIndex {
        if let Some(shape) = Shape::of(&ty) {
            let id = self.pool.intern(shape, ty);
            self.local.alias(name, id);
            id
        } else {
            assert_ne!(self.file, FileId::TYPES);
            if self.local.frozen {
                self.local.insert_instance(name, ty)
            } else {
                self.local.insert(name, ty)
            }
        }
    }
    pub fn get(&self, id: TypeIndex) -> &CompileType {
        if id.file_id() == FileId::TYPES {
            return self.pool.slot(id.index).get().expect("interned type");
        }
        assert_eq!(id.file_id(), self.file);
        self.local.get(id)
    }
    pub fn get_mut(&mut self, id: TypeIndex) -> &mut CompileType {
        assert_ne!(id.file_id(), FileId::TYPES, "interned types are immutable");
        assert_eq!(id.file_id(), self.file);
        self.local.get_mut(id)
    }
    pub fn contains(&self, id: TypeIndex) -> bool {
        if id.file_id() == FileId::TYPES {
            id.index < self.pool.keys.read().unwrap().len()
        } else {
            self.local.contains(id)
        }
    }
    pub fn set(&mut self, id: &TypeIndex, ty: CompileType) {
        self.local.set(id, ty);
    }
    pub fn get_by_name(&self, name: &String) -> Option<TypeIndex> {
        self.local.lookup(name)
    }
    pub fn get_by_ident(&self, name: String) -> Option<TypeIndex> {
        self.get_by_name(&name)
    }
    pub fn value_by_ident(&self, name: String) -> Option<&CompileType> {
        self.get_by_name(&name).map(|id| self.get(id))
    }
    pub(crate) fn forget_name(&mut self, name: &str) {
        self.local.forget_name(name);
    }
    pub fn entries(&self) -> impl Iterator<Item = (&String, TypeIndex, &CompileType)> {
        self.local
            .names()
            .map(|(name, id)| (name, *id, self.get(*id)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_type_alias_survives_merge() {
        let mut types = TypeArena::empty();
        types.freeze();
        types.begin_workers();
        let mut worker = types.clone();
        let id = worker.insert("alias".into(), CompileType::Str);
        assert_eq!(types.get_by_ident("alias".into()), Some(id));
        drop(worker);
        types.end_workers();
        assert_eq!(types.get_by_ident("alias".into()), Some(id));
        assert_eq!(types.get(id), &CompileType::Str);
    }

    #[test]
    fn concurrent_interning_publishes_one_stable_slot_per_shape() {
        let pool = Arc::new(TypePool::default());
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            let workers: Vec<_> = (1..=8)
                .map(|file| {
                    let start = &start;
                    let pool = pool.clone();
                    scope.spawn(move || {
                        let mut types = TypeArena::with_pool(FileId::new(file), pool);
                        start.wait();
                        let mut id = types.insert("str".into(), CompileType::Str);
                        for i in 0..64 {
                            let ty = CompileType::Qualified {
                                base: id,
                                immut: true,
                            };
                            id = types.insert(i.to_string(), ty.clone());
                            assert_eq!(types.get(id), &ty);
                        }
                        id
                    })
                })
                .collect();
            let ids: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
            assert!(ids.iter().all(|id| *id == ids[0]));
        });
        assert_eq!(pool.keys.read().unwrap().len(), 65);
    }
}
