use crate::ast::builtins::Builtin;
use crate::lexer::Span;
use mlc_syntax::operators::Operator;
pub(crate) mod validate;
use crate::{ast::config::Config, diagnostic::warning::Warning};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

static FUNC_ATTRIBUTE_MAP: LazyLock<HashMap<&'static str, FuncAttribute>> = LazyLock::new(|| {
    let mut m = HashMap::new();
    m.insert("c_abi", FuncAttribute::Cabi);
    m.insert("ffi", FuncAttribute::Ffi);
    m.insert("unlock", FuncAttribute::Unlock);
    m.insert("abort", FuncAttribute::Abort);
    m.insert("unsafe", FuncAttribute::Unsafe);
    m.insert("no_warning", FuncAttribute::NoWarning);
    m
});

static UNIT_ATTRIBUTE_MAP: LazyLock<HashMap<&'static str, UnitAttribute>> = LazyLock::new(|| {
    let mut m = HashMap::new();
    m.insert("c_abi", UnitAttribute::Cabi);
    m.insert("async", UnitAttribute::Async);
    m.insert("atomic", UnitAttribute::Atomic);
    m
});

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub enum FuncAttribute {
    NoWarning,
    Unlock,
    Unsafe,
    Empty,
    Cabi,
    Abort,
    Interrupt(String),
    Ffi,
    Builtin(Builtin),
    Operator(Operator),
}
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub enum UnitAttribute {
    Async,
    Atomic,
    Unsafe,
    Empty,
    Cabi,
}

pub trait Attribute {
    fn new(config: &mut Config, name: &str, span: Span) -> Self;

    fn empty() -> Self;

    fn parse(config: &mut Config, names: Vec<String>, span: Span) -> HashSet<Self>
    where
        Self: Sized;
}

fn attribute_parse<T: Attribute + PartialEq + Eq + std::hash::Hash>(
    config: &mut Config,
    names: Vec<String>,
    span: Span,
) -> HashSet<T> {
    names
        .into_iter()
        .map(|name| T::new(config, &name, span))
        .filter(|attribute| *attribute != T::empty())
        .collect()
}

const OPERATOR_TAGS: &[(&str, Operator)] = &[
    ("Call", Operator::Call),
    ("CallMut", Operator::CallMut),
    ("CallOnce", Operator::CallOnce),
    ("Deref", Operator::Dereference),
    ("DerefMut", Operator::DerefMut),
    ("Index", Operator::Index),
    ("IndexMut", Operator::IndexMut),
    ("Add", Operator::Add),
    ("Sub", Operator::Subtract),
    ("Mul", Operator::Multiply),
    ("Div", Operator::Divide),
    ("Mod", Operator::Remainder),
    ("Eq", Operator::Equal),
    ("NotEq", Operator::NotEqual),
    ("Great", Operator::Greater),
    ("Less", Operator::Less),
    ("GreatEq", Operator::GreaterOrEqual),
    ("LessEq", Operator::LessOrEqual),
];

pub(crate) fn operator_tag(name: &str) -> Option<Operator> {
    OPERATOR_TAGS
        .iter()
        .find(|(tag, _)| *tag == name)
        .map(|(_, op)| op.clone())
}

pub(crate) fn operator_name(op: &Operator) -> &'static str {
    OPERATOR_TAGS
        .iter()
        .find(|(_, candidate)| candidate == op)
        .expect("declared overload tag")
        .0
}

impl FuncAttribute {
    pub fn uses_c_abi(&self) -> bool {
        matches!(self, Self::Cabi | Self::Ffi)
    }
}

impl Attribute for FuncAttribute {
    fn new(config: &mut Config, name: &str, span: Span) -> Self {
        if name == "operator" {
            invalid_operator(config, span, "operator requires a tag such as Add");
            return Self::Empty;
        }
        if let Some(operator) = name
            .strip_prefix("operator(")
            .and_then(|s| s.strip_suffix(')'))
        {
            return match operator_tag(operator) {
                Some(op) => Self::Operator(op),
                None => {
                    invalid_operator(config, span, "unknown operator tag");
                    Self::Empty
                }
            };
        }
        if let Some(handler) = name
            .strip_prefix("interrupt(")
            .and_then(|s| s.strip_suffix(')'))
        {
            return Self::Interrupt(handler.to_owned());
        }
        match FUNC_ATTRIBUTE_MAP.get(name) {
            Some(attr) => attr.clone(),
            None => {
                config.submit_warning(Warning::AttributeNotFound, span);
                FuncAttribute::Empty
            }
        }
    }
    fn empty() -> Self {
        Self::Empty
    }

    fn parse(config: &mut Config, names: Vec<String>, span: Span) -> HashSet<Self> {
        if names
            .iter()
            .filter(|name| name.starts_with("operator("))
            .count()
            > 1
        {
            invalid_operator(config, span, "a method can overload only one operator");
        }
        attribute_parse::<Self>(config, names, span)
    }
}

pub(super) fn invalid_operator(config: &mut Config, span: Span, reason: impl Into<String>) {
    use crate::diagnostic::error::{CompileError, IllegalUseError};
    config.submit_error(
        CompileError::IllegalUse(IllegalUseError::InvalidOperator {
            reason: reason.into(),
        }),
        span,
    );
}

impl Attribute for UnitAttribute {
    fn new(config: &mut Config, name: &str, span: Span) -> Self {
        match UNIT_ATTRIBUTE_MAP.get(name) {
            Some(attr) => attr.clone(),
            None => {
                config.submit_warning(Warning::AttributeNotFound, span);
                UnitAttribute::Empty
            }
        }
    }
    fn empty() -> Self {
        Self::Empty
    }

    fn parse(config: &mut Config, names: Vec<String>, span: Span) -> HashSet<Self> {
        names
            .into_iter()
            .map(|name| Self::new(config, &name, span))
            .filter(|attribute| *attribute != Self::Empty)
            .collect()
    }
}

#[cfg(test)]
mod tests;
