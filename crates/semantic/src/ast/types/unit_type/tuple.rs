use super::*;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{builtins::Builtin, generic::UnitIndex};
use crate::parser::out::TempPath;

pub(crate) fn is_tuple(config: &Config, path: &TempPath, symbols: &dyn SymbolLookup) -> bool {
    crate::ast::dispatch::builtin(config, path, symbols) == Some(Builtin::Tuple)
}

// Each arity has a distinct template. Concrete types share the ordinary Unit
// instance cache and use the same specialization and drop paths as user Units.
pub(crate) fn template(symbols: &mut dyn Resolution, arity: usize) -> UnitIndex {
    let name = format!("std::meta::Tuple${arity}");
    if let Some(id) = symbols.current_symbols().unit_by_name(&name) {
        return id;
    }
    let mut unit = UnitType::empty();
    unit.name = name.clone();
    unit.exported = true;
    // A new arity may first occur inside a parallel function body, after
    // declarations have been frozen. Publish only fully built instances.

    for i in 0..arity {
        let param = format!("T{i}");
        let key = SymbolName::generic_param("unit", &name, &param);
        let parameter = crate::ast::generic::GenericParameter::empty(key.clone());
        let index = symbols
            .edit_symbols()
            .insert_parameter_instance(key, parameter);
        let ty = symbols.insert_type(
            SymbolName::generic_type(index),
            super::super::CompileType::Generic(index),
        );
        unit.generic_map.insert(param.clone(), index);
        unit.generics.push(param);
        unit.members.push(UnitMember {
            name: format!("_{i}"),
            member_type: ty,
            public: true,
        });
    }
    symbols.edit_symbols().insert_unit_instance(name, unit)
}

pub(crate) fn empty(symbols: &mut dyn Resolution) -> TypeIndex {
    let mut unit = UnitType::empty();
    unit.name = "std::meta::Tuple<>".into();
    unit.exported = true;
    symbols.insert_type(unit.name.clone(), Unit(unit))
}
