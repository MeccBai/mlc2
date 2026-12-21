//! Portable, structural arguments for host specialization. Syntax nodes carry
//! neutral spans so the cache identity is independent of the invocation site.
use super::{ConstantData, CtfeCall, Resolution, TypeIndex};
use crate::ast::{
    config::FileId,
    types::{CompileType, base_type::DataType},
};
use crate::parser::out::{Spanned, TempExpr, TempLiteralKind, TempPath, TempType};

#[derive(Debug, Clone, serde::Serialize)]
pub struct CtfeInstance {
    pub name: String,
    pub(crate) arguments: Vec<Spanned<TempType>>,
}

impl CtfeCall<'_> {
    pub fn instance(&self, symbols: &dyn Resolution) -> Result<Option<CtfeInstance>, String> {
        let Some((name, types, values)) =
            &symbols.get_function_regular(self.function).const_instance
        else {
            return Ok(None);
        };
        let request = Arguments {
            symbols,
            owner: self.function.file_id(),
        };
        Ok(Some(CtfeInstance {
            name: name.clone(),
            arguments: request.collect(types, values.iter())?,
        }))
    }
}

struct Arguments<'a> {
    symbols: &'a dyn Resolution,
    owner: FileId,
}
fn node<T>(value: T) -> Spanned<T> {
    (value, (0..0).into())
}

// Restore nested markers as well as the pointer's ABI when rebuilding host syntax.
fn associated(
    mut ty: Spanned<TempType>,
    marks: &[Vec<crate::ast::contract::Step>],
) -> Result<Spanned<TempType>, String> {
    use crate::ast::contract::Step;
    for path in marks {
        let mut slot = &mut ty;
        for step in path {
            slot = match (step, &mut slot.0) {
                (Step::Inner, TempType::Reference { inner, .. } | TempType::Resource { inner }) => {
                    inner
                }
                (Step::Element, TempType::Array { element, .. }) => element,
                (Step::Arg(i), TempType::Generic { args, .. }) if *i < args.len() => &mut args[*i],
                _ => return Err("Cannot reconstruct callback lifetime contract for CTFE".into()),
            };
        }
        *slot = node(TempType::Associated(Box::new(slot.clone())));
    }
    Ok(ty)
}

impl Arguments<'_> {
    fn path(&self, name: &str) -> TempPath {
        let name = self
            .symbols
            .visible_type_name(self.owner, name)
            .unwrap_or_else(|| name.to_owned());
        TempPath {
            segments: name.split("::").map(str::to_owned).collect(),
        }
    }

    fn collect<'v>(
        &self,
        types: &[TypeIndex],
        values: impl Iterator<Item = &'v ConstantData>,
    ) -> Result<Vec<Spanned<TempType>>, String> {
        let (types, tail) = match types.split_last() {
            Some((&last, fixed))
                if let CompileType::TypePack(items) = self.symbols.get_type(last) =>
            {
                (fixed, items.as_slice())
            }
            _ => (types, &[][..]),
        };
        let mut args = types
            .iter()
            .map(|&ty| self.ty(ty))
            .collect::<Result<Vec<_>, _>>()?;
        for value in values {
            args.push(node(TempType::ConstArgument(Box::new(self.value(value)?))));
        }
        for &t in tail {
            args.push(self.ty(t)?);
        }
        Ok(args)
    }

    fn ty(&self, ty: TypeIndex) -> Result<Spanned<TempType>, String> {
        let symbols = self.symbols;
        Ok(node(
            match symbols.get_type(ty).without_immutability(symbols) {
                CompileType::Base(b) => TempType::Path(self.path(&b.name())),
                CompileType::Str => TempType::Path(self.path("str")),
                CompileType::Qualified { base, immut: false }
                    if matches!(symbols.get_type(*base), CompileType::Str) =>
                {
                    TempType::MutableStr
                }
                CompileType::Enum(e) => TempType::Path(self.path(&e.name)),
                CompileType::Unit(u) if u.is_tuple() => TempType::Generic {
                    base: self.path("std::meta::Tuple"),
                    args: u
                        .members
                        .iter()
                        .map(|m| self.ty(m.member_type))
                        .collect::<Result<_, _>>()?,
                },
                CompileType::Unit(u) => {
                    if let Some(app) = &u.application {
                        let template = symbols.get_generic_unit(app.template);
                        let constants = template
                            .const_generics
                            .iter()
                            .map(|param| &app.constants[&param.name].1);
                        TempType::Generic {
                            base: self.path(&app.template_name),
                            args: {
                                let mut args = self.collect(&app.arguments, constants)?;
                                if !template.const_generics.is_empty()
                                    && crate::ast::types::pack::trailing(
                                        &template.generics,
                                        &template.generic_map,
                                        symbols,
                                    )
                                {
                                    args[template.generics.len() - 1..]
                                        .rotate_right(template.const_generics.len());
                                }
                                args
                            },
                        }
                    } else {
                        TempType::Path(self.path(&u.name))
                    }
                }
                CompileType::List(l) => TempType::Array {
                    element: Box::new(self.ty(l.element_type)?),
                    length: l.length,
                },
                // Function syntax carries no calling convention. Do not silently
                // turn a C function pointer into a different specialization.
                CompileType::Function(f) if f.c_abi => {
                    return Err(
                        "A C ABI function pointer cannot be used as a CTFE type argument".into(),
                    );
                }
                CompileType::Function(f) => TempType::Function {
                    params: f
                        .params
                        .iter()
                        .enumerate()
                        .map(|(i, &ty)| {
                            associated(
                                self.ty(ty)?,
                                f.contract
                                    .inputs
                                    .get(i)
                                    .map(Vec::as_slice)
                                    .unwrap_or_default(),
                            )
                        })
                        .collect::<Result<_, _>>()?,
                    returns: f
                        .returns
                        .map(|ty| associated(self.ty(ty)?, &f.contract.output).map(Box::new))
                        .transpose()?,
                    variadic: f.variadic,
                },
                CompileType::Ref(r) => {
                    let mut inner = self.ty(r.base)?;
                    for _ in 0..r.level {
                        inner = node(TempType::Reference {
                            inner: Box::new(inner),
                            mutable: r.mut_base,
                        });
                    }
                    return Ok(if r.ownership {
                        node(TempType::Resource {
                            inner: Box::new(inner),
                        })
                    } else {
                        inner
                    });
                }
                _ => return Err("CTFE requires a concrete type argument".into()),
            },
        ))
    }

    fn value(&self, value: &ConstantData) -> Result<TempExpr, String> {
        let elements = |values: &[ConstantData]| {
            values
                .iter()
                .map(|v| self.value(v).map(node))
                .collect::<Result<Vec<_>, String>>()
        };
        Ok(match value {
            ConstantData::String(s) => TempExpr::Literal {
                kind: TempLiteralKind::String,
                text: quote(s),
            },
            ConstantData::Unit { ty, values } => TempExpr::Init {
                target: Some(self.ty(*ty)?),
                values: elements(values)?,
            },
            ConstantData::Array { ty, values } if values.is_empty() => TempExpr::Init {
                target: Some(self.ty(*ty)?),
                values: vec![],
            },
            ConstantData::Array { values, .. } => TempExpr::Array(elements(values)?),
            ConstantData::Scalar(v) if !v.ty.is_empty() => {
                match self.symbols.get_type(v.ty).unqualified(self.symbols) {
                    CompileType::Base(base) => {
                        let kind = match base.data_type() {
                            DataType::Integer => TempLiteralKind::Integer,
                            DataType::Boolean => TempLiteralKind::Boolean,
                            DataType::Float => TempLiteralKind::Float,
                        };
                        // Preserve the concrete scalar type even when there is no
                        // contextual type (e.g. the first element of a nested array).
                        TempExpr::MacroLiteral {
                            target: Box::new(self.ty(v.ty)?),
                            literal: Box::new(node(TempExpr::Literal {
                                kind,
                                text: v.value.clone(),
                            })),
                            check_only: false,
                        }
                    }
                    CompileType::Enum(e) => {
                        let variant = e
                            .variants
                            .iter()
                            .zip(&e.values)
                            .find_map(|(name, payload)| match payload {
                                ConstantData::Scalar(payload) if payload.value == v.value => {
                                    Some(name)
                                }
                                _ => None,
                            })
                            .ok_or("Enum constant does not match a declared value")?;
                        let mut path = self.path(&e.name);
                        path.segments.push(variant.clone());
                        TempExpr::Path(path)
                    }
                    _ => return Err("Unsupported CTFE constant argument".into()),
                }
            }
            _ => return Err("Pointer constants cannot cross the CTFE boundary".into()),
        })
    }
}

fn quote(value: &str) -> String {
    let mut text = String::from("\"");
    for c in value.chars() {
        match c {
            '\0' => text.push_str("\\0"),
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            '\\' => text.push_str("\\\\"),
            '"' => text.push_str("\\\""),
            _ => text.push(c),
        }
    }
    text.push('"');
    text
}
