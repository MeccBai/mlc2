use mlc_core::ast::types;

use crate::{
    ast::{
        arena::TypeIndex,
        symbols::PackageSymbolTable,
        types::{
            BaseType,
            CompileType::{Base, Enum, List, Ref, Unit},
            EnumType, ListType, UnitType,
            base_type::DataType,
        },
    },
    error::{fail, unsupported},
    instruction::LlvmType,
};

use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use super::IrGenerator;

impl IrGenerator {
    pub fn base_lowering(base: &BaseType) -> LlvmType {
        match base.data_type() {
            DataType::Integer => LlvmType::Int(base.bits() as u32),
            DataType::Float => match base.bits() {
                32 => LlvmType::Float,
                64 => LlvmType::Double,
                _ => unsupported(format!("Unsupported float size: {}", base.size()).as_str()),
            },
            DataType::Boolean => LlvmType::Int(1),
        }
    }

    pub fn list_lowering(list: &ListType, symbols: &PackageSymbolTable) -> LlvmType {
        let element = Self::type_lowering(list.element_type.clone(), symbols);
        LlvmType::Array {
            element: Box::new(element),
            length: list.length,
        }
    }

    pub fn unit_lowering(unit: &UnitType, symbols: &PackageSymbolTable) -> LlvmType {
        LlvmType::Named(format!("struct.{}", unit.name))
    }

    /// Enum identity is semantic; its runtime representation is its underlying type.
    pub fn enum_lowering(enumeration: &EnumType, symbols: &PackageSymbolTable) -> LlvmType {
        Self::type_lowering(enumeration.underlying, symbols)
    }

    pub fn type_lowering(index: TypeIndex, symbols: &PackageSymbolTable) -> LlvmType {
        let ty = symbols.get_type(index);
        match ty.unqualified(symbols) {
            types::CompileType::TypePack(_) | types::CompileType::MacroType(_) => {
                panic!("Macro metadata reached LLVM lowering")
            }
            types::CompileType::Str => LlvmType::Struct(vec![LlvmType::Ptr, LlvmType::Int(64)]),
            Base(base) => Self::base_lowering(base),
            Enum(enumeration) => Self::enum_lowering(enumeration, symbols),
            Ref(ref_ty) if ref_ty.ownership => LlvmType::Struct(vec![
                LlvmType::Ptr,
                LlvmType::Int(
                    (mlc_core::ast::types::TypeLookup::target_layout(symbols).ptr_size * 8) as u32,
                ),
            ]),
            Ref(_) => LlvmType::Ptr,
            types::CompileType::Function(_) => LlvmType::Ptr,
            List(list) => Self::list_lowering(list, symbols),
            Unit(unit) => Self::unit_lowering(unit, symbols),
            _ => fail("Generic type cannot be lowered."),
        }
    }
}
