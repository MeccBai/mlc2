use super::{
    Span, Spanned, TempInterfaceSymbol, TempParam, TempPath, TempScope, TempType, TempVisibility,
};
/// A compile-time function declaration, independent of runtime functions/interfaces.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempMacroFunc {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver: Option<TempMacroReceiver>,
    pub visibility: TempVisibility,
    pub name: String,
    pub name_span: Span,
    pub generics: Vec<super::TempGenericParam>,
    pub params: Vec<TempParam>,
    pub return_type: Option<Spanned<TempType>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre: Option<(super::TempVar, Spanned<super::TempExpr>)>,
    pub body: TempScope,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempMacroReceiver {
    pub type_parameter: String,
    pub kind: super::ReceiverKind,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempMacroBinding {
    pub symbol: TempInterfaceSymbol,
    pub macro_name: TempPath,
    pub receiver_type: Option<Spanned<TempType>>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempMacroUnit {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<String>,
    pub name: String,
    #[serde(default)]
    pub visibility: TempVisibility,
    pub bindings: Vec<Spanned<TempMacroBinding>>,
}
