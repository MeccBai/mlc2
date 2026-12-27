use super::{Span, Spanned, TempGenericParam, TempPath, TempScope, TempType, TempVisibility};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ParamBinding {
    #[default]
    Val,
    Var,
    Macro,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TempParam {
    #[serde(default)]
    pub binding: ParamBinding,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<String>,
    pub name: String,
    pub name_span: Span,
    pub ty: Option<Spanned<TempType>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub environment: bool,
}

impl TempParam {
    pub fn dump(&self) -> String {
        match &self.ty {
            Some((ty, _)) => {
                let prefix = if self.environment { "env " } else { "" };
                let binding = if self.binding == ParamBinding::Var {
                    "var "
                } else {
                    ""
                };
                format!("{prefix}{binding}{}: {}", self.name, ty.dump())
            }
            None => self.name.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempFunc {
    pub symbol: TempFuncSymbol,
    pub body: Option<TempScope>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempFuncSymbol {
    #[serde(default)]
    pub writes: Vec<(usize, usize)>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub primary: bool,
    #[serde(default)]
    pub constant: bool,
    pub visibility: TempVisibility,
    pub name: String,
    pub name_span: Span,
    pub generics: Vec<TempGenericParam>,
    pub params: Vec<TempParam>,
    pub return_type: Option<Spanned<TempType>>,
    pub attributes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempInterface {
    pub symbol: TempInterfaceSymbol,
    pub body: Option<TempScope>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ReceiverKind {
    None,
    Shared,
    Exclusive,
    Value,
    MutableValue,
}

impl ReceiverKind {
    pub fn present(self) -> bool {
        self != Self::None
    }
    pub fn mutable(self) -> bool {
        matches!(self, Self::Exclusive | Self::MutableValue)
    }
    pub fn owned(self) -> bool {
        matches!(self, Self::Value | Self::MutableValue)
    }
    pub fn spelling(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Shared => "$self",
            Self::Exclusive => "$mut self",
            Self::Value => "self",
            Self::MutableValue => "mut self",
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempInterfaceSymbol {
    #[serde(default)]
    pub writes: Vec<(usize, usize)>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub macro_generated: bool,
    pub visibility: TempVisibility,
    pub owner: Option<Spanned<TempPath>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owner_args: Vec<Spanned<TempType>>,
    #[serde(default)]
    pub receiver_slot: Option<(usize, u32)>,
    pub receiver: ReceiverKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_span: Option<Span>,
    pub name: String,
    pub name_span: Span,
    pub generics: Vec<TempGenericParam>,
    pub params: Vec<TempParam>,
    pub return_type: Option<Spanned<TempType>>,
    pub attributes: Vec<String>,
}

impl TempFunc {
    pub fn split(self) -> (TempFuncSymbol, Option<TempScope>) {
        (self.symbol, self.body)
    }

    pub fn dump(&self) -> String {
        format!(
            "Function: {}\n    Body: {}",
            self.symbol.dump(),
            self.body.is_some()
        )
    }
}

impl TempInterface {
    pub fn split(self) -> (TempInterfaceSymbol, Option<TempScope>) {
        (self.symbol, self.body)
    }

    pub fn dump(&self) -> String {
        format!(
            "Interface: {}\n    Body: {}",
            self.symbol.dump(),
            self.body.is_some()
        )
    }
}

impl TempFuncSymbol {
    pub fn dump(&self) -> String {
        format!(
            "{}\n    Visibility: {:?}\n    Generics: [{}]\n    Parameters: [{}]\n    Return Type: {}\n    Attributes: {:?}",
            self.name,
            self.visibility,
            self.generics
                .iter()
                .map(TempGenericParam::dump)
                .collect::<Vec<_>>()
                .join(", "),
            self.params
                .iter()
                .enumerate()
                .map(|(i, p)| format!("{}{}", p.dump(), suffix(&self.writes, i, false)))
                .collect::<Vec<_>>()
                .join(", "),
            self.return_type
                .as_ref()
                .map(|(ty, _)| ty.dump())
                .unwrap_or_else(|| "None".into()),
            self.attributes
        )
    }
}

impl TempInterfaceSymbol {
    pub fn dump(&self) -> String {
        format!(
            "{}\n    Owner: {:?}\n    Has self: {}\n    Receiver: {}\n    Mutable: {}\n    Visibility: {:?}\n    Generics: [{}]\n    Parameters: [{}]\n    Return Type: {}\n    Attributes: {:?}",
            self.name,
            self.owner
                .as_ref()
                .map(|(owner, _)| owner.segments.join("::")),
            self.receiver.present(),
            format_args!(
                "{}{}",
                match self.receiver_slot {
                    Some((0, id)) => format!(
                        "{}{}",
                        super::TempType::slot_prefix(id),
                        self.receiver.spelling()
                    ),
                    Some((_, id)) => self
                        .receiver
                        .spelling()
                        .replace("self", &format!("{}self", super::TempType::slot_prefix(id))),
                    None => self.receiver.spelling().to_owned(),
                },
                if self.receiver.present() {
                    suffix(&self.writes, 0, false)
                } else {
                    String::new()
                }
            ),
            self.receiver.mutable(),
            self.visibility,
            self.generics
                .iter()
                .map(TempGenericParam::dump)
                .collect::<Vec<_>>()
                .join(", "),
            self.params
                .iter()
                .enumerate()
                .map(|(i, p)| format!(
                    "{}{}",
                    p.dump(),
                    suffix(
                        &self.writes,
                        i + usize::from(self.receiver.present()),
                        false
                    )
                ))
                .collect::<Vec<_>>()
                .join(", "),
            self.return_type
                .as_ref()
                .map(|(ty, _)| ty.dump())
                .unwrap_or_else(|| "None".into()),
            self.attributes
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn function_constant_metadata_defaults_for_older_declarations() {
        let source = "func f() {}";
        let lexed = crate::lexer::tokenize(source).unwrap();
        let (module, errors) = crate::parser::parse(&lexed.tokens, source.len());
        assert!(errors.is_empty());
        let super::super::TempGlobalStmt::Func(function) = &module.unwrap()[0].0 else {
            panic!("expected a function");
        };
        let mut value = serde_json::to_value(&function.symbol).unwrap();
        value.as_object_mut().unwrap().remove("constant");
        assert!(
            !serde_json::from_value::<TempFuncSymbol>(value.clone())
                .unwrap()
                .constant
        );
        value["constant"] = true.into();
        let symbol: TempFuncSymbol = serde_json::from_value(value).unwrap();
        let encoded = serde_json::to_string(&symbol).unwrap();
        assert!(
            serde_json::from_str::<TempFuncSymbol>(&encoded)
                .unwrap()
                .constant
        );
    }
}

pub fn suffix(writes: &[(usize, usize)], i: usize, numbered: bool) -> String {
    let Some(&(src, dst)) = writes.iter().find(|&&(src, dst)| src == i || dst == i) else {
        return String::new();
    };
    let index = writes
        .iter()
        .enumerate()
        .filter(|(j, (_, d))| !writes[..*j].iter().any(|(_, v)| v == d))
        .position(|(_, (_, d))| *d == dst)
        .unwrap();
    let mark = if src == i { "'" } else { "*" };
    if index == 0 && !numbered {
        mark.into()
    } else {
        format!("{mark}{index}")
    }
}
