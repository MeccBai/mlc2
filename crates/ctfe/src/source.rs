use super::*;

pub(super) fn constant_data(
    ty: TypeIndex,
    value: &Value,
    symbols: &dyn SymbolLookup,
) -> Result<mlc_semantic::ast::linear::ConstantData, String> {
    use mlc_semantic::ast::linear::ConstantData;
    // The worker result was verified against the complete signature on entry.
    // Enum storage follows its underlying type, including non-scalar payloads.
    Ok(match symbols.get_type(ty).unqualified(symbols) {
        CompileType::Enum(e) => {
            let mut payload = constant_data(e.underlying, value, symbols)?;
            if let ConstantData::Scalar(literal) = &mut payload {
                literal.ty = ty;
            }
            payload
        }
        CompileType::Str => {
            ConstantData::String(value.as_str().ok_or("Invalid string result")?.into())
        }
        CompileType::List(list) => ConstantData::Array {
            ty,
            values: value
                .as_array()
                .filter(|values| values.len() == list.length)
                .ok_or("Invalid array result")?
                .iter()
                .map(|v| constant_data(list.element_type, v, symbols))
                .collect::<Result<_, _>>()?,
        },
        CompileType::Unit(unit) => ConstantData::Unit {
            ty,
            values: unit
                .members
                .iter()
                .zip(
                    value
                        .as_array()
                        .filter(|values| values.len() == unit.members.len())
                        .ok_or("Invalid unit result")?,
                )
                .map(|(m, v)| constant_data(m.member_type, v, symbols))
                .collect::<Result<_, _>>()?,
        },
        _ => ConstantData::Scalar(ConstValue {
            ty,
            value: value.as_str().ok_or("Invalid scalar result")?.into(),
        }),
    })
}
