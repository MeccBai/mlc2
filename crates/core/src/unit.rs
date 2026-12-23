//! Nominal unit definitions shared by semantic analysis and lowering.
use crate::{
    FuncIndex, GenericIndex, TypeIndex, UnionType, UnitIndex,
    attribute::UnitAttribute,
    constant::{ConstParam, ConstantData},
    dispatch::Pointer,
};
use mlc_syntax::parser::out::{TempResource, TempUnitMember};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, OnceLock},
};

pub type UnitMember = crate::UnitMember<TypeIndex>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitType {
    pub dispatch: Option<Pointer<GenericIndex, TypeIndex>>,
    pub resource: Option<Policy>,
    pub const_generics: Vec<ConstParam>,
    pub const_members: Vec<TempUnitMember>,
    pub variant: Option<UnionType<crate::CompilerTypes>>,
    pub deconstruct: Option<Deconstruct>,
    pub application: Option<UnitApplication>,
    pub name: String,
    pub aliases: Vec<UnitMember>,
    pub members: Vec<UnitMember>,
    pub attributes: HashSet<UnitAttribute>,
    pub generics: Vec<String>,
    pub generic_map: HashMap<String, GenericIndex>,
    pub exported: bool,
}

impl UnitType {
    pub fn empty() -> Self {
        Self {
            dispatch: None,
            resource: None,
            const_generics: vec![],
            const_members: vec![],
            variant: None,
            deconstruct: None,
            application: None,
            name: String::new(),
            aliases: Vec::new(),
            members: Vec::new(),
            attributes: HashSet::new(),
            generics: Vec::new(),
            generic_map: HashMap::new(),
            exported: false,
        }
    }

    pub fn format(&self) -> String {
        self.name.clone()
    }

    pub fn has_generic(&self) -> bool {
        self.application
            .as_ref()
            .is_some_and(|application| !application.concrete)
            || !self.generics.is_empty()
            || !self.const_generics.is_empty()
    }

    pub fn get_member(&self, name: &str) -> Option<&UnitMember> {
        self.members.iter().find(|member| member.name == name)
    }
}
/// A type application whose arguments are still symbolic. Keep the template
/// identity and arguments even when the Unit is empty or ignores an argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitApplication {
    pub template: UnitIndex,
    pub template_name: String,
    pub arguments: Vec<TypeIndex>,
    pub constants: HashMap<String, (TypeIndex, ConstantData)>,
    pub const_keys: Vec<String>,
    /// Retain provenance for inference without treating a concrete instance as generic.
    pub concrete: bool,
}

impl UnitApplication {
    pub fn same_template(&self, other: &Self) -> bool {
        self.template == other.template
            || (self.template_name.starts_with("std::meta::Tuple$")
                && self.template_name == other.template_name)
    }
}
impl UnitType {
    pub fn is_tuple(&self) -> bool {
        self.name.starts_with("std::meta::Tuple$") || self.name.starts_with("std::meta::Tuple<")
    }
}

/// Qualified copies of one concrete policy share its resolved release function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub declaration: TempResource,
    release: Arc<OnceLock<FuncIndex>>,
}

impl From<TempResource> for Policy {
    fn from(declaration: TempResource) -> Self {
        Self {
            declaration,
            release: Default::default(),
        }
    }
}

impl Policy {
    pub fn bound_release(&self) -> Option<FuncIndex> {
        self.release.get().copied()
    }

    pub fn bind_release(&self, index: FuncIndex) {
        assert_eq!(
            *self.release.get_or_init(|| index),
            index,
            "inconsistent release binding"
        );
    }

    pub fn release(&self) -> FuncIndex {
        self.bound_release().expect("unbound resource policy")
    }
}

/// 解析阶段生成的内部析构体；不允许用户提供实现。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deconstruct {
    /// (field containing a function record, index of the release callback).
    pub indirect: Option<(usize, usize)>,
    pub name: String,
    pub members: Vec<DropMember>,
}

impl Deconstruct {
    pub const VISIBILITY: mlc_syntax::parser::out::TempVisibility =
        mlc_syntax::parser::out::TempVisibility::Public;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropMember {
    pub index: usize,
    pub ty: TypeIndex,
}

/// Concrete release operations shared by dependency analysis and lowering.
/// Members already follow the destruction order chosen by Core.
pub enum DropAction<'a> {
    Release(&'a Policy),
    Fields(&'a [DropMember]),
    Variant(&'a [DropMember]),
}

impl UnitType {
    pub fn drop_action(&self) -> Option<DropAction<'_>> {
        if let Some(policy) = &self.resource {
            return Some(DropAction::Release(policy));
        }
        let fields = &self.deconstruct.as_ref()?.members;
        Some(if self.variant.is_some() {
            DropAction::Variant(fields)
        } else {
            DropAction::Fields(fields)
        })
    }
}
