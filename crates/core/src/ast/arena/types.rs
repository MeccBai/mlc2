use super::{CompileType, FileId, HashMap, TypeIndex, config};
use crate::ast::types::{BaseType, FunctionType, ListType, RefType};
use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

#[derive(Debug, Hash, PartialEq, Eq)]
enum Shape {
    Base(BaseType),
    Str,
    Ref(RefType),
    List(ListType),
    Qualified(TypeIndex, bool),
    Function(Vec<TypeIndex>, Option<TypeIndex>, bool, bool),
}
impl Shape {
    fn function(f: &FunctionType) -> Self {
        Self::Function(f.params.clone(), f.returns, f.c_abi, f.variadic)
    }
    fn of(ty: &CompileType) -> Option<Self> {
        Some(match ty {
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
// file arenas intern more types. Only the lookup map needs a dynamic borrow.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct TypePool {
    keys: RefCell<HashMap<Shape, TypeIndex>>,
    pages: [OnceCell<Box<[OnceCell<CompileType>]>>; 32],
}
impl TypePool {
    fn slot(&self, index: usize) -> &OnceCell<CompileType> {
        let page = (index + 1).ilog2() as usize;
        let size = 1usize << page;
        &self.pages[page].get_or_init(|| (0..size).map(|_| OnceCell::new()).collect())
            [index + 1 - size]
    }
    fn intern(&self, key: Shape, ty: CompileType) -> TypeIndex {
        let mut keys = self.keys.borrow_mut();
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
    names: HashMap<String, TypeIndex>,
    local: Vec<CompileType>,
    pub(crate) pool: Rc<TypePool>,
}
impl TypeArena {
    pub(crate) fn function_index(&self, f: &FunctionType) -> Option<TypeIndex> {
        self.pool.keys.borrow().get(&Shape::function(f)).copied()
    }
    pub fn for_file(file: FileId) -> Self {
        Self::with_pool(file, Default::default())
    }
    pub fn empty() -> Self {
        Self::for_file(FileId::new(1))
    }
    pub(crate) fn with_pool(file: FileId, pool: Rc<TypePool>) -> Self {
        Self {
            file,
            pool,
            layout: Default::default(),
            names: Default::default(),
            local: Vec::new(),
        }
    }
    pub fn file_id(&self) -> FileId {
        self.file
    }
    pub fn insert(&mut self, name: String, ty: CompileType) -> TypeIndex {
        let id = if let Some(shape) = Shape::of(&ty) {
            self.pool.intern(shape, ty)
        } else {
            if let Some(id) = self.names.get(&name) {
                return *id;
            }
            assert_ne!(self.file, FileId::TYPES);
            let id = TypeIndex::new(self.file, self.local.len());
            self.local.push(ty);
            id
        };
        self.names.insert(name, id);
        id
    }
    pub fn get(&self, id: TypeIndex) -> &CompileType {
        if id.file_id() == FileId::TYPES {
            return self.pool.slot(id.index).get().expect("interned type");
        }
        assert_eq!(id.file_id(), self.file);
        &self.local[id.index]
    }
    pub fn get_mut(&mut self, id: TypeIndex) -> &mut CompileType {
        assert_ne!(id.file_id(), FileId::TYPES, "interned types are immutable");
        assert_eq!(id.file_id(), self.file);
        &mut self.local[id.index]
    }
    pub fn contains(&self, id: TypeIndex) -> bool {
        if id.file_id() == FileId::TYPES {
            id.index < self.pool.keys.borrow().len()
        } else {
            id.file_id() == self.file && id.index < self.local.len()
        }
    }
    pub fn set(&mut self, id: &TypeIndex, ty: CompileType) {
        *self.get_mut(*id) = ty;
    }
    pub fn get_by_name(&self, name: &String) -> Option<TypeIndex> {
        self.names.get(name).copied()
    }
    pub fn get_by_ident(&self, name: String) -> Option<TypeIndex> {
        self.get_by_name(&name)
    }
    pub fn value_by_ident(&self, name: String) -> Option<&CompileType> {
        self.get_by_name(&name).map(|id| self.get(id))
    }
    pub(crate) fn forget_name(&mut self, name: &str) {
        self.names.remove(name);
    }
    pub fn entries(&self) -> impl Iterator<Item = (&String, TypeIndex, &CompileType)> {
        self.names
            .iter()
            .map(|(name, id)| (name, *id, self.get(*id)))
    }
}
