use crate::{BaseType, EnumType, FunctionType, ListType, RefType, SourceSummary, TargetLayout};
pub trait Model: std::hash::Hash + 'static + Sized + Clone + std::fmt::Debug + Eq {
    type TypeIndex: std::hash::Hash + Copy + std::fmt::Debug + Eq;
    type FuncIndex: Copy + std::fmt::Debug + Eq;
    type ConstantData: Clone + std::fmt::Debug + Eq;
    type Contract: Clone + std::fmt::Debug + Eq + AsRef<SourceSummary>;
    type UnitType: Clone + std::fmt::Debug + Eq;
    type GenericIndex: Copy + std::fmt::Debug + Eq;
    type UnitIndex: Copy + std::fmt::Debug + Eq;
    fn unit(unit: &Self::UnitType) -> crate::UnitView<'_, Self>;
    fn generic_name(index: Self::GenericIndex) -> String;
    fn is_empty(index: Self::TypeIndex) -> bool;
    fn same_unit(
        a: &Self::UnitType,
        b: &Self::UnitType,
        same_index: bool,
        tolerance: bool,
        same_argument: impl Fn(Self::TypeIndex, Self::TypeIndex) -> bool,
    ) -> bool;
    fn generic_layout() -> !;
}
pub trait Lookup<M: Model> {
    fn template(&self, _index: M::UnitIndex) -> Option<&M::UnitType> {
        None
    }
    fn target_layout(&self) -> TargetLayout;
    fn get_type(&self, index: M::TypeIndex) -> &CompileType<M>;
}
pub trait Storage<M: Model>: Lookup<M> {
    fn insert_type(&mut self, name: String, ty: CompileType<M>) -> M::TypeIndex;
}
impl<M: Model, T: Lookup<M> + ?Sized> Lookup<M> for &mut T {
    fn template(&self, i: M::UnitIndex) -> Option<&M::UnitType> {
        (**self).template(i)
    }
    fn target_layout(&self) -> TargetLayout {
        (**self).target_layout()
    }
    fn get_type(&self, index: M::TypeIndex) -> &CompileType<M> {
        (**self).get_type(index)
    }
}

impl<M: Model, T: Storage<M> + ?Sized> Storage<M> for &mut T {
    fn insert_type(&mut self, name: String, ty: CompileType<M>) -> M::TypeIndex {
        (**self).insert_type(name, ty)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacroType {
    Pack(String),
    Args(Option<String>),
    Arg(Option<String>),
    Name,
    Type,
    Generic,
    Names,
    Types,
    Values,
    Value,
}

impl MacroType {
    pub fn from_path(path: &[String], requirement: Option<String>) -> Option<Self> {
        let [std, module, name] = path else {
            return None;
        };
        if std != "std" || module != "meta" {
            return None;
        }
        match name.as_str() {
            "Pack" => requirement.map(Self::Pack),
            "Args" => Some(Self::Args(requirement)),
            "Arg" => Some(Self::Arg(requirement)),
            "Name" if requirement.is_none() => Some(Self::Name),
            "Type" if requirement.is_none() => Some(Self::Type),
            "Generic" if requirement.is_none() => Some(Self::Generic),
            "Names" if requirement.is_none() => Some(Self::Names),
            "Types" if requirement.is_none() => Some(Self::Types),
            "Values" | "Options" if requirement.is_none() => Some(Self::Values),
            "Value" if requirement.is_none() => Some(Self::Value),
            _ => None,
        }
    }
}

impl std::fmt::Display for MacroType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (name, requirement) = match self {
            Self::Pack(element) => ("Pack", Some(element.as_str())),
            Self::Args(requirement) => ("Args", requirement.as_deref()),
            Self::Arg(requirement) => ("Arg", requirement.as_deref()),
            Self::Name => ("Name", None),
            Self::Type => ("Type", None),
            Self::Generic => ("Generic", None),
            Self::Names => ("Names", None),
            Self::Types => ("Types", None),
            Self::Values => ("Values", None),
            Self::Value => ("Value", None),
        };
        write!(f, "std::meta::{name}")?;
        if let Some(requirement) = requirement {
            write!(f, "<{requirement}>")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileType<M: Model> {
    MacroType(MacroType),
    /// Compile-time binding for a trailing std::meta::Types parameter.
    TypePack(Vec<M::TypeIndex>),
    /// Native UTF-8 view. Writable backing requires the explicit mut str qualification.
    Str,
    Function(FunctionType<M>),
    Base(BaseType),
    Ref(RefType<M>),
    Unit(M::UnitType),
    List(ListType<M>),
    Enum(EnumType<M>),
    Generic(M::GenericIndex),
    /// Write protection only; compile-time availability belongs to values and bindings.
    Qualified {
        base: M::TypeIndex,
        immut: bool,
    },
}

impl<M: Model> CompileType<M> {
    pub fn is_immutable(&self) -> bool {
        match self {
            Self::Qualified { immut, .. } => *immut,
            _ => false,
        }
    }

    pub fn mutable_str(arena: &mut (impl Storage<M> + ?Sized)) -> M::TypeIndex {
        let base = arena.insert_type("str".into(), Self::Str);
        arena.insert_type("mut str".to_owned(), Self::Qualified { base, immut: false })
    }

    pub fn is_mutable_str(&self, arena: &(impl Lookup<M> + ?Sized)) -> bool {
        match self {
            Self::Qualified { base, immut: false }
                if matches!(arena.get_type(*base), Self::Str) =>
            {
                true
            }
            Self::Qualified { base, .. } => arena.get_type(*base).is_mutable_str(arena),
            _ => false,
        }
    }

    pub fn without_immutability<'a>(&'a self, arena: &'a (impl Lookup<M> + ?Sized)) -> &'a Self {
        match self {
            Self::Qualified { base, immut: true } => arena.get_type(*base),
            ty => ty,
        }
    }

    pub fn unqualified<'a>(&'a self, arena: &'a (impl Lookup<M> + ?Sized)) -> &'a Self {
        match self {
            Self::Qualified { base, .. } => arena.get_type(*base).unqualified(arena),
            _ => self,
        }
    }

    pub fn format(&self, types: &(impl Lookup<M> + ?Sized)) -> String {
        self.render(types, false)
    }
    pub fn dump(&self, types: &(impl Lookup<M> + ?Sized)) -> String {
        self.render(types, true)
    }
    pub fn is_generic(&self, types: &(impl Lookup<M> + ?Sized)) -> bool {
        match self.unqualified(types) {
            Self::Generic(_) => true,
            Self::Function(f) => f.is_generic(types),
            Self::Ref(r) => types.get_type(r.base).is_generic(types),
            Self::Unit(u) => M::unit(u).generic,
            Self::List(l) => l.is_generic(types),
            Self::TypePack(_) | Self::MacroType(_) | Self::Str | Self::Base(_) | Self::Enum(_) => {
                false
            }
            Self::Qualified { .. } => unreachable!(),
        }
    }
    fn render(&self, arena: &(impl Lookup<M> + ?Sized), debug: bool) -> String {
        use CompileType::*;
        match self {
            CompileType::Str => "str".into(),
            CompileType::MacroType(ty) => ty.to_string(),
            CompileType::TypePack(items) => format_pack::<M>(items, arena),
            CompileType::Function(function) => function.format(arena),
            CompileType::Qualified { base, immut } => {
                format!(
                    "{}{}",
                    if *immut {
                        "val "
                    } else if matches!(arena.get_type(*base), CompileType::Str) {
                        "mut "
                    } else {
                        ""
                    },
                    arena.get_type(*base).render(arena, debug)
                )
            }
            Base(b) if debug => b.dump(),
            Base(base_type) => base_type.name(),
            Ref(ref_type) => ref_type.format(arena),
            Unit(u) => {
                let view = M::unit(u);
                if debug {
                    format!("unit:{},members: {:?}", view.name, view.members)
                } else {
                    view.name.to_owned()
                }
            }
            List(list_type) => list_type.format(arena),
            Enum(e) if debug => e.dump(),
            Enum(enum_type) => enum_type.name.clone(),
            Generic(index) => M::generic_name(*index),
        }
    }
}

pub fn format_pack<M: Model>(items: &[M::TypeIndex], types: &(impl Lookup<M> + ?Sized)) -> String {
    format!(
        "std::meta::Types<{}>",
        items
            .iter()
            .map(|x| types.get_type(*x).format(types))
            .collect::<Vec<_>>()
            .join(",")
    )
}
