//! Bridges between typed numeric conversions, EIR literals and diagnostics.
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    TypeIndex,
    operand::ConstValue,
    symbols::Resolution,
    types::{CompilerTypes, TypeLookup},
};
use crate::diagnostic::error::IllegalUseError;
use mlc_type::infer::numeric::{self, Error};
pub(crate) use numeric::{
    Conversion, accepts_argument, changes_number, deferred_conversion, float_narrows,
    integer_target, is_numeric, narrows_float,
};

pub(crate) fn normalize_scalar(
    literal: &ConstValue,
    target: TypeIndex,
    symbols: &(impl TypeLookup + ?Sized),
) -> Option<ConstValue> {
    numeric::normalize_scalar::<CompilerTypes>(&literal.value, literal.ty, target, symbols)
        .map(|value| ConstValue { value, ty: target })
}

pub(crate) fn comparison_literal(
    literal: &ConstValue,
    symbols: &dyn SymbolLookup,
) -> Option<(i128, TypeIndex)> {
    numeric::comparison_literal::<CompilerTypes>(&literal.value, literal.ty, symbols)
}

fn diagnostic(
    error: Error,
    actual: TypeIndex,
    target: TypeIndex,
    symbols: &dyn SymbolLookup,
) -> IllegalUseError {
    match error {
        Error::TypeMismatched => IllegalUseError::TypeMismatched {
            expected: target.format(symbols),
            found: if actual.is_empty() {
                "void".into()
            } else {
                actual.format(symbols)
            },
        },
        Error::NumericConstantLoss => IllegalUseError::NumericConstantLoss {
            target: target.format(symbols),
        },
        Error::IntegerConstantOutOfRange(value) => IllegalUseError::IntegerConstantOutOfRange {
            value: value.to_string(),
            target: symbols
                .get_type(target)
                .unqualified(symbols)
                .format(symbols),
        },
    }
}
pub(crate) fn initialize_literal(
    literal: &ConstValue,
    actual: TypeIndex,
    target: TypeIndex,
    symbols: &dyn SymbolLookup,
) -> Result<ConstValue, IllegalUseError> {
    numeric::initialize_literal::<CompilerTypes>(
        &literal.value,
        literal.ty,
        actual,
        target,
        symbols,
    )
    .map(|value| ConstValue { value, ty: target })
    .map_err(|e| diagnostic(e, actual, target, symbols))
}

pub(crate) fn integer_range(
    value: i128,
    target: TypeIndex,
    symbols: &dyn SymbolLookup,
) -> Result<(), IllegalUseError> {
    numeric::integer_range::<CompilerTypes>(value, target, symbols)
        .map_err(|e| diagnostic(e, target, target, symbols))
}

pub(crate) fn runtime_conversion(
    actual: TypeIndex,
    target: TypeIndex,
    symbols: &dyn SymbolLookup,
) -> Result<Conversion, IllegalUseError> {
    numeric::runtime_conversion::<CompilerTypes>(actual, target, symbols)
        .map_err(|e| diagnostic(e, actual, target, symbols))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::SymbolTable;
    use mlc_type::DataType;

    #[test]
    fn comparison_literal_selects_the_widened_type_in_the_callers_store() {
        let symbols = SymbolTable::new();
        let int = |bits, signed| symbols.get_base(DataType::Integer, bits, signed);
        let widen = |n: i128| {
            comparison_literal(
                &ConstValue {
                    value: n.to_string(),
                    ty: int(32, true),
                },
                &symbols,
            )
        };
        assert_eq!(widen(i32::MAX as i128), None);
        let signed = i32::MAX as i128 + 1;
        assert_eq!(widen(signed), Some((signed, int(64, true))));
        let unsigned = i64::MAX as i128 + 1;
        assert_eq!(widen(unsigned), Some((unsigned, int(64, false))));
    }
}
