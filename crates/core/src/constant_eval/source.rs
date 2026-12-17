use super::{ConstantData, Resolution, TypeIndex};
use crate::ast::{
    operand::ConstValue,
    types::{CompileType, base_type::DataType},
};

fn scalar_source(value: &ConstValue, symbols: &dyn Resolution) -> Result<String, String> {
    Ok(if value.ty.is_empty() {
        "null".into()
    } else {
        match symbols.get_type(value.ty).unqualified(symbols) {
            CompileType::Base(base) if base.data_type() == DataType::Boolean => value.value.clone(),
            // The positive magnitude of MIN cannot be negated in its signed width.
            CompileType::Base(base)
                if base.data_type() == DataType::Integer
                    && base.signed()
                    && value.value.parse::<i128>() == Ok(-(1i128 << (base.bits() - 1))) =>
            {
                format!("{}::min()", base.name())
            }
            CompileType::Base(base) => {
                let mut literal = value.value.clone();
                if base.data_type() == DataType::Float && !literal.contains(['.', 'e', 'E']) {
                    literal.push_str(".0");
                }
                format!("cast<{}>({literal})", base.name())
            }
            CompileType::Enum(enumeration) => {
                let variant = enumeration
                    .variants
                    .iter()
                    .zip(&enumeration.values)
                    .find_map(|(name, payload)| match payload {
                        ConstantData::Scalar(payload) if payload.value == value.value => Some(name),
                        _ => None,
                    })
                    .ok_or("Enum constant does not match a declared value")?;
                format!("{}::{variant}", enumeration.name)
            }
            _ => {
                return Err(
                    "Pointer constant arguments must be constructed inside the const function"
                        .into(),
                );
            }
        }
    })
}

pub(super) fn data_source(
    value: &ConstantData,
    symbols: &dyn Resolution,
) -> Result<String, String> {
    let (ty, values, delimiters) = match value {
        ConstantData::Scalar(literal) => return scalar_source(literal, symbols),
        ConstantData::String(value) => return Ok(quote(value)),
        ConstantData::StringPointer(_) => {
            return Err(
                "Pointer constant arguments must be constructed inside the const function".into(),
            );
        }
        ConstantData::Array { ty, values } if values.is_empty() => {
            return Ok(format!("{}{{}}", type_source(*ty, symbols)));
        }
        ConstantData::Array { values, .. } => (None, values, ('[', ']')),
        ConstantData::Unit { ty, values } => (Some(*ty), values, ('{', '}')),
    };
    let values = values
        .iter()
        .map(|value| data_source(value, symbols))
        .collect::<Result<Vec<_>, _>>()?
        .join(",");
    let prefix = ty.map(|ty| type_source(ty, symbols)).unwrap_or_default();
    let (open, close) = delimiters;
    Ok(format!("{prefix}{open}{values}{close}"))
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

pub(super) fn type_source(ty: TypeIndex, symbols: &dyn Resolution) -> String {
    let ty = symbols.get_type(ty).without_immutability(symbols);
    match ty {
        CompileType::List(list) => format!(
            "[{}:{}]",
            type_source(list.element_type, symbols),
            list.length
        ),
        CompileType::Unit(unit) => {
            if let Some(app) = &unit.application
                && !app.constants.is_empty()
            {
                let template = symbols.get_generic_unit(app.template);
                let mut arguments = app
                    .arguments
                    .iter()
                    .map(|ty| type_source(*ty, symbols))
                    .collect::<Vec<_>>();
                let constants = template
                    .const_generics
                    .iter()
                    .map(|param| generic_literal(&app.constants[&param.name].1, symbols))
                    .collect::<Option<Vec<_>>>();
                if let Some(constants) = constants {
                    arguments.extend(constants);
                    return format!("{}<{}>", app.template_name, arguments.join(","));
                }
            }
            syntax_name(&unit.name)
        }
        _ => syntax_name(&ty.format(symbols)),
    }
}

fn generic_literal(value: &ConstantData, symbols: &dyn Resolution) -> Option<String> {
    match value {
        ConstantData::String(text) => Some(quote(text)),
        ConstantData::Scalar(value) if value.ty.is_empty() => Some("null".into()),
        ConstantData::Scalar(value) => match symbols.get_type(value.ty).unqualified(symbols) {
            CompileType::Base(base) => {
                let mut text = value.value.clone();
                if base.data_type() == DataType::Float && !text.contains(['.', 'e', 'E']) {
                    text.push_str(".0");
                }
                Some(text)
            }
            CompileType::Enum(_) => scalar_source(value, symbols).ok(),
            _ => None,
        },
        _ => None,
    }
}
pub(super) fn syntax_name(name: &str) -> String {
    let mut out = String::new();
    let chars: Vec<_> = name.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let mut j = i + 1;
        while j < chars.len() && chars[j].is_ascii_digit() {
            j += 1;
        }
        out.push(if *c == ',' && j > i + 1 && chars.get(j) == Some(&']') {
            ':'
        } else {
            *c
        });
    }
    out
}
