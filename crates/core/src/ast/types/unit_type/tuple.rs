use super::*;
use crate::ast::{builtins::Builtin, generic::UnitIndex};
use crate::parser::out::TempPath;

pub(crate) fn is_tuple(config: &Config, path: &TempPath, symbols: &dyn Resolution) -> bool {
    crate::ast::dispatch::builtin(config, path, symbols) == Some(Builtin::Tuple)
}

// Each arity has a distinct template. Concrete types share the ordinary Unit
// instance cache and use the same specialization and drop paths as user Units.
pub(crate) fn template(symbols: &mut dyn Resolution, arity: usize) -> UnitIndex {
    let name = format!("std::meta::Tuple${arity}");
    if let Some(id) = symbols.local().generics.units.get_by_name(&name) {
        return id;
    }
    let mut unit = UnitType::empty();
    unit.name = name.clone();
    unit.exported = true;
    // A new arity may first occur inside a parallel function body, after
    // declarations have been frozen. Publish only fully built instances.
    let file = symbols.local_mut();
    for i in 0..arity {
        let param = format!("T{i}");
        let key = SymbolName::generic_param("unit", &name, &param);
        let mut requirement = crate::ast::generic::GenericRequire::empty(key.clone());
        requirement.allow_reference = true;
        let index = file.generics.requires.insert_instance(key, requirement);
        let ty = file.types.insert(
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
    file.generics.units.insert_instance(name, unit)
}

pub(crate) fn empty(symbols: &mut dyn Resolution) -> TypeIndex {
    let mut unit = UnitType::empty();
    unit.name = "std::meta::Tuple<>".into();
    unit.exported = true;
    symbols
        .local_mut()
        .types
        .insert(unit.name.clone(), Unit(unit))
}

impl UnitApplication {
    pub(crate) fn same_template(&self, other: &Self) -> bool {
        self.template == other.template
            || (self.template_name.starts_with("std::meta::Tuple$")
                && self.template_name == other.template_name)
    }
}
impl UnitType {
    pub(crate) fn is_tuple(&self) -> bool {
        self.name.starts_with("std::meta::Tuple$") || self.name.starts_with("std::meta::Tuple<")
    }
}
