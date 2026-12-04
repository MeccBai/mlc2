//! Compile-time values used by reflection macros.
use super::*;
use crate::ast::types::{CompileType, MacroType};
use std::rc::Rc;

pub(crate) enum MacroValue {
    Args(MacroArgs),
    Count(u64),
    Bool(bool),
    Arg(Rc<TempUnitMember>),
    Name(String),
    Generic(Option<TempPath>),
    Type(Rc<TempUnitMember>),
    ConcreteType(Spanned<TempType>),
    Names(Vec<String>),
    Types(Vec<Spanned<TempType>>),
    Values(Vec<MetaLiteral>),
    Value(MetaLiteral),
    Literal(Spanned<TempExpr>),
    Options { names: Vec<String>, values: Vec<MetaLiteral> },
    Str(String),
    Runtime,
}

#[derive(Clone)]
pub(crate) struct MetaLiteral { pub ty: Spanned<TempType>, pub literal: Spanned<TempExpr> }

#[derive(Clone)]
pub(crate) enum MacroArgs {
    Reflected(Vec<Rc<TempUnitMember>>),
    Variadic {
        arguments: Rc<[Spanned<TempExpr>]>,
        requirement: Option<String>,
    },
}

impl MacroArgs {
    fn len(&self) -> usize {
        match self {
            Self::Reflected(fields) => fields.len(),
            Self::Variadic { arguments, .. } => arguments.len(),
        }
    }
}

impl MacroValue {
    fn member(self, name: &str, reflection: Option<&Reflection>) -> Result<Self, String> {
        match (self, name) {
            (Self::Options { names, .. }, "count") | (Self::Names(names), "count") => Ok(Self::Count(names.len() as u64)),
            (Self::Types(types), "count") => Ok(Self::Count(types.len() as u64)),
            (Self::Values(values), "count") => Ok(Self::Count(values.len() as u64)),
            (Self::Options { names, .. }, "names") => Ok(Self::Names(names)),
            (Self::Options { values, .. }, "values") => Ok(Self::Values(values)),
            (Self::Values(values), "types") => Ok(Self::Types(values.into_iter().map(|value| value.ty).collect())),
            (Self::Value(value), "literal") => Ok(Self::Literal(value.literal)),
            (Self::Value(value), "type") => Ok(Self::ConcreteType(value.ty)),
            (Self::Args(args), "count") => Ok(Self::Count(args.len() as u64)),
            (Self::Arg(field), "type") => Ok(Self::Type(field)),
            (Self::Arg(field), "require") => Ok(Self::Generic(
                reflection.and_then(|r| r.requirement(&field)),
            )),
            (Self::Generic(path), "name") => Ok(Self::Name(
                path.and_then(|p| p.segments.last().cloned())
                    .unwrap_or_default(),
            )),
            (Self::Arg(field), "name") => Ok(Self::Name(field.name.clone())),
            (value, _) if matches!(value.ty(), Some(CompileType::MacroType(_))) => {
                Err(format!("{} has no member {name}", value.type_name()))
            }
            _ => Ok(Self::Runtime),
        }
    }

    fn ty(&self) -> Option<CompileType> {
        Some(CompileType::MacroType(match self {
            Self::Args(MacroArgs::Variadic { requirement, .. }) => {
                MacroType::Args(requirement.clone())
            }
            Self::Args(MacroArgs::Reflected(_)) => MacroType::Args(None),
            Self::Count(_) => {
                return Some(crate::ast::types::BaseType::new(
                    crate::ast::types::base_type::DataType::Integer,
                    false,
                    64,
                ));
            }
            Self::Arg(_) => MacroType::Arg(None),
            Self::Type(_) | Self::ConcreteType(_) => MacroType::Type,
            Self::Names(_) => MacroType::Names,
            Self::Types(_) => MacroType::Types,
            Self::Values(_) => MacroType::Values,
            Self::Value(_) => MacroType::Value,
            Self::Options { .. } => MacroType::Options,
            Self::Generic(_) => MacroType::Generic,
            Self::Name(_) => MacroType::Name,
            Self::Str(_) => return Some(CompileType::Str),
            Self::Bool(_) => return Some(crate::ast::types::BaseType::new(crate::ast::types::base_type::DataType::Boolean, false, 1)),
            Self::Runtime | Self::Literal(_) => return None,
        }))
    }

    pub(crate) fn expected(&self, ty: &str, operation: &str) -> String {
        format!("{operation}: expected {ty}, found {}", self.type_name())
    }

    fn type_name(&self) -> String {
        match self.ty() {
            Some(CompileType::MacroType(ty)) => ty.to_string(),
            Some(CompileType::Str) => "const str".into(),
            Some(CompileType::Base(_)) => "u64".into(),
            _ => "a non-macro expression".into(),
        }
    }
}

pub(crate) struct Evaluator<'a> {
    pub generic_names: &'a HashSet<String>,
    pub module: &'a str,
    pub units: &'a HashMap<String, TempUnit>,
    pub enums: &'a HashMap<String, TempEnum>,
    pub reflection: Option<&'a Reflection>,
    pub pack: Option<(&'a str, &'a MacroArgs)>,
    pub constants: &'a HashMap<String, Spanned<TempExpr>>,
}

impl Evaluator<'_> {
    pub(crate) fn array_length(&self, expression: &Spanned<TempExpr>) -> Result<usize, String> {
        let mut value = expression;
        for _ in 0..64 {
            match &value.0 {
                TempExpr::Group(inner) => value = inner,
                TempExpr::Path(path) if path.segments.len() == 1 => {
                    let Some(bound) = self.constants.get(&path.segments[0]) else { break; };
                    value = bound;
                }
                TempExpr::Literal { kind: TempLiteralKind::Integer, text } => {
                    return text.parse().map_err(|_| "Array length exceeds usize".into());
                }
                TempExpr::Call { callee: TempCallee::GenericPath { path, args: types }, args }
                    if path.segments == ["cast"]
                        && matches!(types.as_slice(), [(TempType::Path(path), _)] if path.segments == ["u64"]) =>
                {
                    let [argument] = args.as_slice() else { break; };
                    value = argument;
                }
                _ => break,
            }
        }
        match self.evaluate(value, 0)? {
            MacroValue::Count(length) => usize::try_from(length).map_err(|_| "Array length exceeds usize".into()),
            _ => Err("Array length must be a compile-time integer in this macro".into()),
        }
    }

    pub(crate) fn query_type(&self, callee: &TempCallee, args: &[Spanned<TempExpr>], depth: usize) -> Result<Spanned<TempType>, String> {
        let mut ty = match (callee, args) {
            (TempCallee::GenericPath { args, .. }, []) if args.len() == 1 => args[0].clone(),
            (TempCallee::Expr(_), [argument]) => self.type_value(argument, depth)?,
            _ => return Err("Expected one explicit type argument or one std::meta::Type value".into()),
        };
        if let Some(reflection) = self.reflection { reflection.substitute_type(&mut ty); }
        Ok(ty)
    }

    pub(crate) fn type_value(&self, argument: &Spanned<TempExpr>, depth: usize) -> Result<Spanned<TempType>, String> {
        let value = self.evaluate(argument, depth + 1)?;
        match value {
            MacroValue::Type(field) => {
                let mut ty = field.ty.clone();
                if let Some(reflection) = self.reflection { reflection.substitute_type(&mut ty); }
                Ok(ty)
            }
            MacroValue::ConcreteType(ty) => Ok(ty),
            value => Err(value.expected("std::meta::Type", "type metadata query")),
        }
    }

    fn qualified(&self, path: &TempPath) -> String {
        let name = path.segments.join("::");
        if path.segments.len() == 1 { format!("{}::{name}", self.module) } else { name }
    }

    pub(crate) fn requirement(&self, expression: &Spanned<TempExpr>) -> Result<TempPath, String> {
        match self.evaluate(expression, 0)? {
            MacroValue::Generic(Some(path)) => Ok(path),
            MacroValue::Generic(None) => Err("Argument has no declared generic constraint".into()),
            _ => match &expression.0 {
                TempExpr::Path(path) => Ok(path.clone()),
                _ => Err("Expected a generic constraint".into()),
            },
        }
    }

    pub(crate) fn evaluate(
        &self,
        expression: &Spanned<TempExpr>,
        depth: usize,
    ) -> Result<MacroValue, String> {
        if depth >= 64 {
            return Err("Macro value resolution exceeded 64 nested expressions".into());
        }
        match &expression.0 {
            TempExpr::Group(inner) => self.evaluate(inner, depth + 1),
            TempExpr::Binary { operands, operators } if operators.as_slice() == [mlc_syntax::operators::Operator::Add] => {
                let [left, right] = operands.as_slice() else { return Ok(MacroValue::Runtime); };
                match (self.evaluate(left, depth + 1)?, self.evaluate(right, depth + 1)?) {
                    (MacroValue::Names(names), MacroValue::Values(values)) => {
                        if names.len() != values.len() {
                            return Err("Options requires the same number of names and values".into());
                        }
                        Ok(MacroValue::Options { names, values })
                    }
                    _ => Ok(MacroValue::Runtime),
                }
            }
            TempExpr::Binary { operands, operators } if matches!(operators.as_slice(), [
                mlc_syntax::operators::Operator::Equal | mlc_syntax::operators::Operator::NotEqual |
                mlc_syntax::operators::Operator::Less | mlc_syntax::operators::Operator::LessOrEqual |
                mlc_syntax::operators::Operator::Greater | mlc_syntax::operators::Operator::GreaterOrEqual
            ]) => {
                use mlc_syntax::operators::Operator::*;
                let [left, right] = operands.as_slice() else { return Ok(MacroValue::Runtime); };
                let left_value = self.evaluate(left, depth + 1)?;
                let right_value = self.evaluate(right, depth + 1)?;
                if !matches!(left_value, MacroValue::Count(_)) && !matches!(right_value, MacroValue::Count(_)) {
                    return Ok(MacroValue::Runtime);
                }
                let number = |value, expression: &Spanned<TempExpr>| match (value, &expression.0) {
                    (MacroValue::Count(n), _) => Some(i128::from(n)),
                    (_, TempExpr::Literal { kind: TempLiteralKind::Integer, text }) => text.parse().ok(),
                    _ => None,
                };
                let (Some(a), Some(b)) = (number(left_value, left), number(right_value, right)) else {
                    return Ok(MacroValue::Runtime);
                };
                Ok(MacroValue::Bool(match operators[0] {
                    Equal => a == b,
                    NotEqual => a != b,
                    Less => a < b,
                    LessOrEqual => a <= b,
                    Greater => a > b,
                    GreaterOrEqual => a >= b,
                    _ => unreachable!(),
                }))
            }
            TempExpr::Binary { operands, operators } if operators.as_slice() == [mlc_syntax::operators::Operator::Index] => {
                let [collection, index] = operands.as_slice() else { return Ok(MacroValue::Runtime); };
                let collection = self.evaluate(collection, depth + 1)?;
                if !matches!(collection, MacroValue::Names(_) | MacroValue::Types(_) | MacroValue::Values(_)) {
                    return Ok(MacroValue::Runtime);
                }
                let index = match (&index.0, self.evaluate(index, depth + 1)?) {
                    (_, MacroValue::Count(index)) => usize::try_from(index).ok(),
                    (TempExpr::Literal { kind: TempLiteralKind::Integer, text }, _) => text.parse().ok(),
                    _ => None,
                }.ok_or("Meta collection index must be a compile-time integer")?;
                match collection {
                    MacroValue::Names(names) => names.get(index).cloned().map(MacroValue::Name),
                    MacroValue::Types(types) => types.get(index).cloned().map(MacroValue::ConcreteType),
                    MacroValue::Values(values) => values.get(index).cloned().map(MacroValue::Value),
                    _ => unreachable!(),
                }.ok_or_else(|| "Meta collection index out of range".into())
            }
            TempExpr::Path(path) => {
                if let [name] = path.segments.as_slice() {
                    if let Some((_, args)) = self.pack.filter(|(pack, _)| *pack == name) {
                        return Ok(MacroValue::Args(args.clone()));
                    }
                    if let Some(field) = self.reflection.and_then(|r| r.members.get(name)) {
                        return Ok(MacroValue::Arg(field.clone()));
                    }
                    if let Some(value) = self.constants.get(name) {
                        return self.evaluate(value, depth + 1);
                    }
                }
                let name = path.segments.join("::");
                let qualified = if path.segments.len() == 1 {
                    format!("{}::{name}", self.module)
                } else {
                    name
                };
                if self.generic_names.contains(&qualified) {
                    return Ok(MacroValue::Generic(Some(path.clone())));
                }
                Ok(MacroValue::Runtime)
            }
            TempExpr::Member {
                base,
                name,
                indirect: false,
                ..
            } => {
                let value = self.evaluate(base, depth + 1)?;
                value.member(name, self.reflection)
            }
            TempExpr::Literal {
                kind: TempLiteralKind::String,
                text,
            } => crate::ast::expression::creator::string::decode(text)
                .map(MacroValue::Str)
                .ok_or_else(|| "Invalid string literal in macro expression".into()),
            TempExpr::Call { callee, args } if matches!(intrinsic(callee), Some("members_of" | "options_of" | "type_name")) => {
                let ty = self.query_type(callee, args, depth + 1)?;
                let operation = intrinsic(callee).unwrap();
                if operation == "type_name" { return Ok(MacroValue::Str(ty.0.dump())); }
                let path = match &ty.0 {
                    TempType::Path(path) | TempType::Generic { base: path, .. } => path,
                    _ => return Err(format!("std::meta::{operation} requires a named type")),
                };
                let key = self.qualified(path);
                if operation == "members_of" {
                    if let Some(fields) = self.reflection
                        .filter(|reflection| reflection.receiver_type.0 == ty.0)
                        .and_then(|reflection| reflection.fields.clone())
                    {
                        return Ok(MacroValue::Args(MacroArgs::Reflected(fields)));
                    }
                    let fields = self.units.get(&key).filter(|unit| !unit.is_union).map(|unit| unit.members.iter().cloned().map(Rc::new).collect())
                        .ok_or_else(|| format!("std::meta::members_of requires a Unit, found {}", ty.0.dump()))?;
                    return Ok(MacroValue::Args(MacroArgs::Reflected(fields)));
                }
                let enumeration = self.enums.get(&key).ok_or_else(|| format!("std::meta::options_of requires an enum, found {}", ty.0.dump()))?;
                let names: Vec<_> = enumeration.variants.iter().map(|(name, _)| name.clone()).collect();
                let values = names.iter().map(|name| {
                    let mut variant = path.clone();
                    variant.segments.push(name.clone());
                    MetaLiteral { ty: ty.clone(), literal: (TempExpr::Path(variant), expression.1) }
                }).collect();
                Ok(MacroValue::Options { names, values })
            }
            TempExpr::Call { callee: TempCallee::Expr(callee), args }
                if matches!(&callee.0, TempExpr::Path(path) if path.segments == ["str", "len"]) =>
            {
                match args.as_slice() {
                    [argument] => match self.evaluate(argument, depth + 1)? {
                        MacroValue::Str(value) => Ok(MacroValue::Count(value.len() as u64)),
                        _ => Ok(MacroValue::Runtime),
                    },
                    _ => Ok(MacroValue::Runtime),
                }
            }
            TempExpr::Call { callee, args }
                if matches!(intrinsic(callee), Some("str" | "name")) =>
            {
                let operation = intrinsic(callee).unwrap();
                let [argument] = args.as_slice() else {
                    return Err(format!("std::meta::{operation} expects one argument"));
                };
                let value = self.evaluate(argument, depth + 1)?;
                match (operation, value) {
                    ("str", MacroValue::Name(name)) => Ok(MacroValue::Str(name)),
                    ("name", MacroValue::Str(name)) => Ok(MacroValue::Name(name)),
                    ("str", value) => Err(value.expected("std::meta::Name", "std::meta::str")),
                    (_, value) => Err(value.expected("const str", "std::meta::name")),
                }
            }
            _ => Ok(MacroValue::Runtime),
        }
    }
}
