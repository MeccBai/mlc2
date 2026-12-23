use crate::UnitMember;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contract<G, I> {
    pub template: G,
    pub args: Vec<I>,
    pub name: String,
    pub slots: Vec<UnitMember<I>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pointer<G, I> {
    pub contract: Contract<G, I>,
    pub mutable: bool,
    pub policy: Option<String>,
    pub row: I,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row<I, M> {
    pub name: String,
    pub concrete: I,
    pub methods: Vec<M>,
    pub resource: Option<I>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table<G, I, M> {
    pub exported: bool,
    pub contract: Contract<G, I>,
    pub rows: Vec<Row<I, M>>,
    pub policy: Option<String>,
}

impl<G: Eq, I> Pointer<G, I> {
    pub fn accepts(&self, src: &Self) -> bool {
        self.contract.template == src.contract.template
            && self.contract.name == src.contract.name
            && (!self.mutable || src.mutable)
            && (self.policy.is_none()
                || (self.policy == src.policy
                    && (self.mutable == src.mutable || self.policy.as_deref() == Some("Mem"))))
    }
}

use crate::{CompileType, Lookup, Model, builtin::Builtin};
impl<G, I: Eq, M> Table<G, I, M> {
    pub fn check_kind(&self, kind: Builtin) -> Result<(), &'static str> {
        match (kind == Builtin::ResVPtr, self.policy.is_some()) {
            (true, false) => Err("ResVPtr requires a ResVTable"),
            (false, true) => Err("a resource table requires ResVPtr"),
            _ => Ok(()),
        }
    }
    pub fn select<T: Model<TypeIndex = I>>(
        &self,
        kind: Builtin,
        owner: I,
        types: &(impl Lookup<T> + ?Sized),
        unqualify: impl Fn(I) -> I,
    ) -> Result<(bool, String), &'static str>
    where
        I: Copy,
    {
        let owned = self.policy.is_some();
        let mem = self.policy.as_deref() == Some("Mem");
        if T::is_empty(owner) {
            return Err("expected a reference");
        }
        let handle = match types.get_type(owner).unqualified(types) {
            CompileType::Unit(u) if owned && !mem && T::unit(u).resource_policy => {
                T::unit(u).members[0].member_type
            }
            _ => owner,
        };
        let CompileType::Ref(reference) = types.get_type(handle).unqualified(types) else {
            return Err("expected a reference");
        };
        if reference.level != 1 {
            return Err("expected a reference to a concrete value, not a nested reference");
        }
        if reference.ownership != mem {
            return Err(if mem {
                "this table requires a resource owned by Mem"
            } else {
                "expected a borrowed reference, found a Mem resource"
            });
        }
        if kind == Builtin::VMutPtr && !reference.mut_base {
            return Err("VMutPtr requires a writable reference (use @mut)");
        }
        let mutable = kind == Builtin::VMutPtr || (owned && reference.mut_base);
        let concrete = unqualify(reference.base);
        let row = self
            .rows
            .iter()
            .find(|row| {
                row.concrete == concrete
                    && (mem || !owned || row.resource == Some(unqualify(owner)))
            })
            .ok_or("type or policy not in this table")?;
        Ok((mutable, row.name.clone()))
    }
}
