use crate::ast::builtins::Builtin;
use crate::lexer::Span;
pub(crate) mod validate;
use crate::{ast::config::Config, diagnostic::warning::Warning};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

static FUNC_ATTRIBUTE_MAP: LazyLock<HashMap<&'static str, FuncAttribute>> = LazyLock::new(|| {
    let mut m = HashMap::new();
    m.insert("c_abi", FuncAttribute::Cabi);
    m.insert("abort", FuncAttribute::Abort);
    m
});

static UNIT_ATTRIBUTE_MAP: LazyLock<HashMap<&'static str, UnitAttribute>> = LazyLock::new(|| {
    let mut m = HashMap::new();
    m.insert("c_abi", UnitAttribute::Cabi);
    m
});

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub enum FuncAttribute {
    Empty,
    Cabi,
    Abort,
    Interrupt(String),
    Builtin(Builtin),
}
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub enum UnitAttribute {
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

impl Attribute for FuncAttribute {
    fn new(config: &mut Config, name: &str, span: Span) -> Self {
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
        attribute_parse::<Self>(config, names, span)
    }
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
