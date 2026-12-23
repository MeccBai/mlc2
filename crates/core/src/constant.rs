use crate::TypeIndex;
use mlc_syntax::parser::out::{Spanned, TempType};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstParam {
    pub name: String,
    pub ty: Spanned<TempType>,
}
pub type ConstantData = crate::ir::ConstantData<TypeIndex, ConstValue>;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumValue {
    pub enum_type: TypeIndex,
    pub value: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConstValue {
    pub value: String,
    pub ty: TypeIndex,
}

impl ConstValue {
    pub fn null() -> Self {
        ConstValue {
            value: String::new(),
            ty: TypeIndex::empty(),
        }
    }
}
impl AsRef<str> for ConstValue {
    fn as_ref(&self) -> &str {
        &self.value
    }
}
pub type ConstArguments = std::collections::HashMap<String, (TypeIndex, ConstantData)>;
