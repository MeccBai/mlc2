use super::*;

pub(super) fn constant_data(
    ty: TypeIndex,
    value: &Value,
    symbols: &dyn Resolution,
) -> Result<mlc_core::ast::linear::ConstantData, String> {
    use mlc_core::ast::linear::ConstantData;
    Ok(match symbols.get_type(ty).unqualified(symbols) {
        CompileType::Str => {
            ConstantData::String(value.as_str().ok_or("Invalid string result")?.into())
        }
        CompileType::List(list) => ConstantData::Array {
            ty,
            values: value
                .as_array()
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
                .zip(value.as_array().ok_or("Invalid unit result")?)
                .map(|(m, v)| constant_data(m.member_type, v, symbols))
                .collect::<Result<_, _>>()?,
        },
        _ => ConstantData::Scalar(ConstValue {
            ty,
            value: value.as_str().ok_or("Invalid scalar result")?.into(),
        }),
    })
}
