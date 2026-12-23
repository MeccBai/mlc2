//! Structural types store opaque indices. Name lookup, declaration and instance requests belong to the host.
use crate::{CompileType, Lookup, Model, Storage};

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct UnitMember<I> {
    pub name: String,
    pub member_type: I,
    pub public: bool,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct RefType<M: Model> {
    pub base: M::TypeIndex,
    pub mut_base: bool,
    pub level: usize,
    pub ownership: bool,
}
impl<M: Model> RefType<M> {
    pub fn new(base: M::TypeIndex, level: usize, mut_base: bool) -> Self {
        Self {
            base,
            level,
            mut_base,
            ownership: false,
        }
    }
    pub fn owned(mut self) -> Self {
        self.ownership = true;
        self
    }
    pub fn borrowed(mut self, mutable: bool) -> Self {
        self.ownership = false;
        self.mut_base &= mutable;
        self
    }
    pub fn format(&self, types: &(impl Lookup<M> + ?Sized)) -> String {
        self.format_base(&types.get_type(self.base).format(types))
    }
    pub fn format_base(&self, base: &str) -> String {
        let prefix = "$".repeat(self.level);
        let access = if self.mut_base { "mut " } else { "" };
        let resource = if self.ownership { "res " } else { "" };
        if base.starts_with('$') {
            format!("{resource}{prefix}{access}({base})")
        } else {
            format!("{resource}{prefix}{access}{base}")
        }
    }
    pub fn dump(&self, types: &(impl Lookup<M> + ?Sized)) -> String {
        self.format(types)
    }
    pub fn deref(self, types: &mut (impl Storage<M> + ?Sized)) -> Option<M::TypeIndex> {
        match self.level {
            0 => None,
            1 => Some(self.base),
            _ => {
                let inner = self.deref_reference()?;
                Some(types.insert_type(inner.format(types), CompileType::Ref(inner)))
            }
        }
    }
    pub fn deref_reference(&self) -> Option<Self> {
        (self.level > 1).then(|| Self::new(self.base, self.level - 1, self.mut_base))
    }
    // Coalesce only adjacent borrows with identical access.
    pub fn substitute_base(&self, child: M::TypeIndex, types: &(impl Lookup<M> + ?Sized)) -> Self {
        let mut result = Self {
            base: child,
            ..*self
        };
        if !self.ownership
            && let CompileType::Ref(inner) = types.get_type(child)
            && !inner.ownership
            && inner.mut_base == self.mut_base
        {
            result.base = inner.base;
            result.level += inner.level;
        }
        result
    }
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct ListType<M: Model> {
    pub element_type: M::TypeIndex,
    pub length: usize,
}
impl<M: Model> ListType<M> {
    pub fn new(element_type: M::TypeIndex, length: usize) -> Self {
        Self {
            element_type,
            length,
        }
    }
    pub fn element_type(&self) -> M::TypeIndex {
        self.element_type
    }
    pub fn length(&self) -> usize {
        self.length
    }
    pub fn format(&self, types: &(impl Lookup<M> + ?Sized)) -> String {
        format!(
            "[{},{}]",
            types.get_type(self.element_type).format(types),
            self.length
        )
    }
    pub fn dump(&self, types: &(impl Lookup<M> + ?Sized)) -> String {
        self.format(types)
    }
    pub fn is_generic(&self, types: &(impl Lookup<M> + ?Sized)) -> bool {
        types.get_type(self.element_type).is_generic(types)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumType<M: Model> {
    pub propagate: bool,
    pub name: String,
    pub exported: bool,
    pub variants: Vec<String>,
    pub underlying: M::TypeIndex,
    pub values: Vec<M::ConstantData>,
}
impl<M: Model> EnumType<M> {
    pub fn format(&self) -> String {
        self.name.clone()
    }
    pub fn dump(&self) -> String {
        format!("enum:{},variants:{:?}", self.name, self.variants)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnionType<M: Model> {
    pub propagate: bool,
    pub candidates: Vec<M::TypeIndex>,
}
impl<M: Model> UnionType<M> {
    pub fn tag_for_index(index: usize) -> i128 {
        index as i128 + 1
    }
}

#[derive(Debug, Clone, Eq)]
pub struct FunctionType<M: Model> {
    pub contract: M::Contract,
    pub params: Vec<M::TypeIndex>,
    pub returns: Option<M::TypeIndex>,
    pub c_abi: bool,
    pub variadic: bool,
    pub signature: M::FuncIndex,
}
impl<M: Model> PartialEq for FunctionType<M> {
    fn eq(&self, other: &Self) -> bool {
        self.contract == other.contract && self.same_signature(other)
    }
}
impl<M: Model> FunctionType<M> {
    pub fn accepts(&self, actual: &Self, types: &(impl Lookup<M> + ?Sized)) -> bool {
        self.same_signature(actual)
            && actual.contract.as_ref().fits::<M>(
                self.contract.as_ref(),
                self.params.iter().copied().map(Some),
                self.returns,
                types,
            )
    }
    fn same_signature(&self, other: &Self) -> bool {
        self.params == other.params
            && self.returns == other.returns
            && self.c_abi == other.c_abi
            && self.variadic == other.variadic
    }
    pub fn is_generic(&self, types: &(impl Lookup<M> + ?Sized)) -> bool {
        self.params
            .iter()
            .chain(self.returns.iter())
            .any(|ty| types.get_type(*ty).is_generic(types))
    }
    pub fn format(&self, types: &(impl Lookup<M> + ?Sized)) -> String {
        self.format_with(|ty| types.get_type(ty).format(types))
    }
    pub fn format_with(&self, format: impl Fn(M::TypeIndex) -> String) -> String {
        let contract = self.contract.as_ref();
        let mut params = self
            .params
            .iter()
            .enumerate()
            .map(|(i, ty)| contract.format_input(i, format(*ty)))
            .collect::<Vec<_>>();
        if self.variadic {
            params.push("...".into())
        }
        format!(
            "{}func({})->{}",
            if self.c_abi { "c_abi " } else { "" },
            params.join(","),
            self.returns
                .map(|ty| contract.format_output(format(ty)))
                .unwrap_or_else(|| "void".into())
        )
    }
}
