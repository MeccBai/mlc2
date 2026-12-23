use super::{Deconstruct, DropMember, UnitType};
use crate::ast::ops::*;
use crate::ast::{
    TypeIndex,
    types::{self, CompileType, TypeLookup},
};

pub(super) trait GenerateDeconstruct: Sized {
    fn generate_deconstruct(&mut self, types: &(impl TypeLookup + ?Sized));
}

impl GenerateDeconstruct for UnitType {
    fn generate_deconstruct(&mut self, types: &(impl TypeLookup + ?Sized)) {
        if self.has_generic() {
            return;
        }
        let members = self
            .members
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, member)| member.member_type.has_res(types))
            .map(|(index, member)| DropMember {
                index,
                ty: member.member_type,
            })
            .collect::<Vec<_>>();
        if self.resource.is_some() || !members.is_empty() {
            self.deconstruct = Some(Deconstruct {
                indirect: None,
                name: crate::ast::symbol_name::SymbolName::deconstruct(&self.name),
                members,
            });
        }
    }
}

/// 等全部声明完成后补齐前向引用；已有具体析构体不重复构建。
pub(crate) fn prepare_deconstructs(symbols: &mut dyn crate::ast::symbols::Resolution) {
    fn visit(
        ty: TypeIndex,
        symbols: &mut dyn crate::ast::symbols::Resolution,
        active: &mut std::collections::HashSet<TypeIndex>,
    ) {
        let ty = ty.unqualified_index(symbols);
        if !active.insert(ty) {
            return;
        }
        if let types::CompileType::List(list) = symbols.get_type(ty).unqualified(symbols) {
            let element = list.element_type;
            visit(element, symbols, active);
            return;
        }
        let types::CompileType::Unit(mut unit) = symbols.get_type(ty).unqualified(symbols).clone()
        else {
            return;
        };
        if unit.has_generic() || unit.deconstruct.is_some() {
            return;
        }
        for member in &unit.members {
            visit(member.member_type, symbols, active);
        }
        unit.generate_deconstruct(symbols);
        if ty.file_id() == symbols.current_symbols().file_id() {
            symbols
                .edit_symbols()
                .set_type(&ty, types::CompileType::Unit(unit));
        }
    }
    let types = symbols
        .current_symbols()
        .types()
        .map(|(_, index, _)| index)
        .collect::<Vec<_>>();
    let mut active = std::collections::HashSet::new();
    for ty in types {
        visit(ty, symbols, &mut active);
    }
}
