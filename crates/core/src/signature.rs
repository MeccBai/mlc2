//! Declaration signatures and specialization identities. Resolution and binding stay in the frontend.
use mlc_syntax::parser::out::{ParamBinding, ReceiverKind, Span, Spanned, TempParam, TempType};
use std::collections::{HashMap, HashSet};

use crate::{
    GenericIndex, TypeIndex,
    attribute::FuncAttribute,
    builtin::Builtin,
    constant::{ConstParam, ConstantData},
    contract::Contract,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncSymbol {
    /// One slot per trailing Args parameter. Template slots are empty and
    /// cloned into each specialization before its body is analyzed.
    pub macro_reads: Box<[std::sync::OnceLock<bool>]>,
    pub const_generics: Vec<ConstParam>,
    pub const_instance: Option<(String, Vec<TypeIndex>, Vec<ConstantData>)>,
    pub const_signature: Option<(Vec<TempParam>, Option<Spanned<TempType>>)>,
    pub constant: bool,
    pub span: Span,
    pub name: String,
    pub params: Vec<(TypeIndex, String)>,
    pub contract: Contract,
    pub parameter_bindings: Vec<(Span, ParamBinding)>,
    pub environment: usize,
    pub ret_type: Option<TypeIndex>,
    pub generics: Vec<String>,
    pub generic_map: HashMap<String, GenericIndex>,
    pub attributes: HashSet<FuncAttribute>,
    pub exported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceSymbol {
    pub const_generics: Vec<ConstParam>,
    pub macro_generated: bool,
    pub span: Span,
    pub public: bool,
    pub receiver: ReceiverKind,
    pub exported: bool,
    pub owner: TypeIndex,
    /// Implicit first parameter. The owner remains the lookup key.
    pub receiver_type: Option<TypeIndex>,
    pub receiver_span: Option<Span>,
    pub attributes: HashSet<FuncAttribute>,
    pub generics: Vec<String>,
    pub generic_map: HashMap<String, GenericIndex>,
    pub name: String,
    pub params: Vec<(TypeIndex, String)>,
    pub contract: Contract,
    pub parameter_bindings: Vec<(Span, ParamBinding)>,
    pub environment: usize,
    pub ret_type: Option<TypeIndex>,
}

impl FuncSymbol {
    pub fn has_generics(&self) -> bool {
        !self.generics.is_empty() || !self.const_generics.is_empty()
    }
    pub fn builtin(&self) -> Option<Builtin> {
        self.attributes.iter().find_map(|attr| match attr {
            FuncAttribute::Builtin(kind) => Some(*kind),
            _ => None,
        })
    }
}
impl InterfaceSymbol {
    pub fn has_generics(&self) -> bool {
        !self.generics.is_empty() || !self.const_generics.is_empty()
    }
}
