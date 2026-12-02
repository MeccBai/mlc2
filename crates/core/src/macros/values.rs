//! Compile-time values used by reflection macros.
use super::*;
use crate::ast::types::{CompileType, MacroType};

pub(crate) enum MacroValue {
    Args(MacroArgs),
    Count(u64),
    Arg(std::rc::Rc<TempUnitMember>),
    Name(String),
    Type(std::rc::Rc<TempUnitMember>),
    Str(String),
    Runtime,
}

#[derive(Clone)]
pub(crate) enum MacroArgs {
    Reflected(Vec<std::rc::Rc<TempUnitMember>>),
    Variadic {
        arguments: std::rc::Rc<[Spanned<TempExpr>]>,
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
    fn member(self, name: &str) -> Result<Self, String> {
        match (self, name) {
            (Self::Args(args), "count") => Ok(Self::Count(args.len() as u64)),
            (Self::Arg(field), "type") => Ok(Self::Type(field)),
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
            Self::Type(_) => MacroType::Type,
            Self::Name(_) => MacroType::Name,
            Self::Str(_) => return Some(CompileType::Str),
            Self::Runtime => return None,
        }))
    }

    pub(super) fn expected(&self, ty: &str, operation: &str) -> String {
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
    pub reflection: Option<&'a Reflection>,
    pub pack: Option<(&'a str, &'a MacroArgs)>,
    pub constants: &'a HashMap<String, Spanned<TempExpr>>,
}

impl Evaluator<'_> {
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
                Ok(MacroValue::Runtime)
            }
            TempExpr::Member {
                base,
                name,
                indirect: false,
                ..
            } => {
                let value = self.evaluate(base, depth + 1)?;
                value.member(name)
            }
            TempExpr::Literal {
                kind: TempLiteralKind::String,
                text,
            } => crate::ast::expression::creator::string::decode(text)
                .map(MacroValue::Str)
                .ok_or_else(|| "Invalid string literal in macro expression".into()),
            TempExpr::Call { callee, .. } if intrinsic(callee) == Some("members_of") => {
                let reflection = self
                    .reflection
                    .ok_or("std::meta::members_of requires a type-bound macro")?;
                reflection.check_type_call(expression, "members_of")?;
                reflection
                    .fields
                    .clone()
                    .map(MacroArgs::Reflected)
                    .map(MacroValue::Args)
                    .ok_or_else(|| {
                        format!(
                            "std::meta::members_of requires a Unit, found {}",
                            reflection.type_name
                        )
                    })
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
            TempExpr::Call { callee, .. } if intrinsic(callee) == Some("type_name") => {
                let reflection = self
                    .reflection
                    .ok_or("std::meta::type_name requires a type-bound macro")?;
                reflection.check_type_call(expression, "type_name")?;
                Ok(MacroValue::Str(reflection.type_name.clone()))
            }
            _ => Ok(MacroValue::Runtime),
        }
    }
}
