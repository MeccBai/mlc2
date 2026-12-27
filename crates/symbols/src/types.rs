//! Per-file nominal declarations and a structural type pool shared by the package.
use mlc_core::{
    BaseType, CompilerTypes, FileId, Lookup, Storage, TargetLayout, TypeIndex, arena::NamedArena,
    contract::Contract,
};
use std::{collections::HashMap, sync::Arc};

type CompileType = mlc_core::CompileType<CompilerTypes>;
type FunctionType = mlc_core::FunctionType<CompilerTypes>;
type ListType = mlc_core::ListType<CompilerTypes>;
type RefType = mlc_core::RefType<CompilerTypes>;

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
enum Shape {
    TypePack(Vec<TypeIndex>),
    Base(BaseType),
    Str,
    Ref(RefType),
    List(ListType),
    Qualified(TypeIndex, bool),
    Function(Vec<TypeIndex>, Option<TypeIndex>, bool, bool, Contract),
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

type TypePool = mlc_core::pool::TypePool<Shape, CompileType, TypeIndex>;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeArena {
    pub layout: TargetLayout,
    file: FileId,
    local: NamedArena<CompileType, TypeIndex>,
    pool: Arc<TypePool>,
}
impl TypeArena {
    pub fn function_index(&self, f: &FunctionType) -> Option<TypeIndex> {
        self.pool.lookup(&Shape::function(f))
    }
    pub fn for_file(file: FileId) -> Self {
        Self::with_pool(file, Default::default())
    }
    pub fn empty() -> Self {
        Self::for_file(FileId::new(1))
    }
    fn with_pool(file: FileId, pool: Arc<TypePool>) -> Self {
        Self {
            file,
            pool,
            layout: Default::default(),
            local: NamedArena::for_file(file),
        }
    }
    /// Start another file with independent names but the same interned types.
    pub fn sibling(&self, file: FileId) -> Self {
        Self::with_pool(file, self.pool.clone())
    }

    pub fn checkpoint(&self) -> usize {
        self.pool.checkpoint()
    }

    /// Restore all package arenas to a shared prefix after a failed worker batch.
    pub fn rollback<'a>(mut arenas: impl Iterator<Item = &'a mut Self>, checkpoint: usize) {
        let first = arenas
            .next()
            .expect("the package owns a reserved type arena");
        let original = first.pool.clone();
        let prefix = original.prefix(checkpoint);
        first.pool = prefix.clone();
        for arena in arenas {
            debug_assert!(Arc::ptr_eq(&arena.pool, &original));
            arena.pool = prefix.clone();
        }
    }

    pub fn file_id(&self) -> FileId {
        self.file
    }
    pub fn begin_workers(&mut self) {
        self.local.begin_workers();
    }
    pub fn has_worker_changes(&self) -> bool {
        self.local.has_worker_changes()
    }
    pub fn end_workers(&mut self) {
        self.local.end_workers();
    }
    pub fn insert_holder(&mut self, name: String, ty: CompileType) -> TypeIndex {
        self.local.insert_holder(name, ty)
    }
    pub fn freeze(&mut self) {
        self.local.freeze();
    }
    pub fn insert_instance(&mut self, name: String, ty: CompileType) -> TypeIndex {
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
            if self.local.frozen() {
                self.local.insert_instance(name, ty)
            } else {
                self.local.insert(name, ty)
            }
        }
    }
    pub fn get(&self, id: TypeIndex) -> &CompileType {
        if id.file_id() == FileId::TYPES {
            return self.pool.get(id);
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
            mlc_core::arena::Index::raw(id) < self.pool.checkpoint()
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
    pub fn forget_name(&mut self, name: &str) {
        self.local.forget_name(name);
    }
    pub fn entries(&self) -> impl Iterator<Item = (&String, TypeIndex, &CompileType)> {
        self.local
            .names()
            .map(|(name, id)| (name, *id, self.get(*id)))
    }
}

impl TypeArena {
    pub fn new() -> (Self, HashMap<usize, TypeIndex>) {
        Self::new_for_file(FileId::new(1))
    }

    pub fn new_for_file(file_id: FileId) -> (Self, HashMap<usize, TypeIndex>) {
        Self::initialize(Self::for_file(file_id))
    }

    pub fn initialize(mut arena: Self) -> (Self, HashMap<usize, TypeIndex>) {
        let mut view = HashMap::<usize, TypeIndex>::new();
        for (index, ty) in BaseType::base_types() {
            let name = ty.name();
            let ty_index = arena.insert_type(name, CompileType::Base(ty));
            view.insert(index, ty_index);
        }
        arena.insert_type("str".to_owned(), CompileType::Str);
        (arena, view)
    }
}

pub trait TypeLookup: Lookup<CompilerTypes> {}
impl<T: Lookup<CompilerTypes> + ?Sized> TypeLookup for T {}
pub trait TypeStorage: TypeLookup + Storage<CompilerTypes> {}
impl<T: Storage<CompilerTypes> + ?Sized> TypeStorage for T {}
impl Storage<CompilerTypes> for TypeArena {
    fn insert_type(&mut self, name: String, ty: CompileType) -> TypeIndex {
        self.insert(name, ty)
    }
}

impl Lookup<CompilerTypes> for TypeArena {
    fn target_layout(&self) -> TargetLayout {
        self.layout
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        self.get(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_preserves_the_shared_prefix_and_discards_worker_shapes() {
        let (mut reserved, _) = TypeArena::new_for_file(FileId::TYPES);
        let mut left = reserved.sibling(FileId::from_target(0));
        let mut right = reserved.sibling(FileId::from_target(1));
        let keep = left.insert("left".into(), CompileType::Str);
        assert_eq!(right.get_by_ident("left".into()), None);
        let checkpoint = reserved.checkpoint();
        let mut worker = right.clone();
        let temporary = worker.insert("temporary".into(), CompileType::TypePack(vec![keep]));
        assert!(reserved.contains(temporary));
        drop(worker);

        TypeArena::rollback(
            [&mut right, &mut reserved, &mut left].into_iter(),
            checkpoint,
        );
        for arena in [&reserved, &left, &right] {
            assert_eq!(arena.get(keep), &CompileType::Str);
            assert!(!arena.contains(temporary));
        }
        let fresh = right.insert("new".into(), CompileType::TypePack(vec![]));
        assert_eq!(left.get(fresh), &CompileType::TypePack(vec![]));
        assert_eq!(reserved.get(fresh), left.get(fresh));
    }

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
        assert_eq!(pool.checkpoint(), 65);
    }
}
