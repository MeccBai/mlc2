//! Shared typed operands and infix evaluation order.
use crate::ast::symbols::SymbolLookup;
use crate::ast::{TypeIndex, symbols::Resolution, types::base_type::DataType};
use crate::diagnostic::ice::ice;
use crate::parser::out::TempLiteralKind;
pub use mlc_core::constant::{ConstValue, EnumValue};
pub use mlc_eir::{InfixStep, infix_steps};
pub type Projection = mlc_expression::projection::Projection<TypeIndex>;
pub fn literal(value: (TempLiteralKind, String), symbols: &dyn SymbolLookup) -> ConstValue {
    let (kind, text) = value;

    let ty = match kind {
        TempLiteralKind::Integer => symbols.get_base(DataType::Integer, 32, true),
        TempLiteralKind::Float => symbols.get_base(DataType::Float, 64, true),
        TempLiteralKind::String => ice(
            "String literal type cannot be a base type, it must be a reference to a string type!",
        ),
        TempLiteralKind::Boolean => symbols.get_base(DataType::Boolean, 8, false),
        TempLiteralKind::Null => TypeIndex::empty(),
    };

    ConstValue { value: text, ty }
}
