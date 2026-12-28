//! File-owned storage and ordered runtime initialization. The build entry calls
//! each listed initializer once, in its chosen dependency order, before user code.
use super::{IrGenerator, error::fail, function::FunctionGenerator, instruction::IrValue};
use crate::ast::{config::FileId, symbol_name::SymbolName, symbols::PackageSymbolTable};
use mlc_semantic::ast::ops::*;
use std::{collections::HashSet, fmt::Write};

use super::instruction::Instruction;
use mlc_semantic::ast::{arena::TypeIndex, linear::ConstantData, types::CompileType};
impl IrGenerator {
    fn static_literal(
        &mut self,
        data: &ConstantData,
        target: TypeIndex,
        package: &PackageSymbolTable,
    ) -> String {
        match data {
            ConstantData::Scalar(c) => {
                super::expr::scalar_literal(c, &Self::type_lowering(target, package), package)
                    .to_string()
            }
            ConstantData::String(text) | ConstantData::StringPointer(text) => {
                let mut bytes = text.as_bytes().to_vec();
                bytes.push(0);
                let name = self.strings.name(&bytes);
                self.add_resources(
                    &[Instruction::StringConstant {
                        name: name.clone(),
                        bytes,
                    }],
                    &[],
                    package,
                );
                let ptr = IrValue::Global(name);
                if matches!(data, ConstantData::StringPointer(_)) {
                    ptr.to_string()
                } else {
                    format!("{{ ptr {ptr}, i64 {} }}", text.len())
                }
            }
            ConstantData::Unit { ty, values } | ConstantData::Array { ty, values } => {
                if values.is_empty() {
                    return "zeroinitializer".into();
                }
                let kind = package.get_type(*ty).unqualified(package);
                let (open, n, close) = match kind {
                    CompileType::Unit(u) => ("{", u.members.len(), "}"),
                    CompileType::List(a) => ("[", a.length, "]"),
                    _ => unreachable!(),
                };
                let mut fields = Vec::with_capacity(n);
                for i in 0..n {
                    let field = match kind {
                        CompileType::Unit(u) => u.members[i].member_type,
                        CompileType::List(a) => a.element_type,
                        _ => unreachable!(),
                    };
                    let value = values
                        .get(i)
                        .map(|v| self.static_literal(v, field, package))
                        .unwrap_or_else(|| "zeroinitializer".into());
                    fields.push(format!("{} {value}", Self::type_lowering(field, package)));
                }
                format!("{open}{}{close}", fields.join(", "))
            }
        }
    }
    pub(super) fn declare_body_dependencies(
        &mut self,
        body: &mlc_semantic::ast::linear::LinearBody,
        package: &PackageSymbolTable,
    ) {
        let mut visited = HashSet::new();
        // Inline aggregates may have no local binding or ABI signature.
        for inst in body.instruction_stream() {
            if let Some(owner) = inst.aggregate_owner() {
                self.ensure_type(owner, package, &mut visited);
            }
        }
        body.visit_globals(|id| {
            let key = format!("global::{}", id.name);
            if self.remember_symbol(key.clone()) {
                self.ensure_type(id.ty, package, &mut visited);
                let start = self.defines.len();
                writeln!(
                    self.defines,
                    "{} = external {}global {}",
                    IrValue::Global(id.name.clone()),
                    if self.coff && package.imports_data(&id.name) {
                        "dllimport "
                    } else {
                        ""
                    },
                    Self::type_lowering(id.ty, package)
                )
                .unwrap();
                self.declarations.push((key, start..self.defines.len()));
            }
        });
    }

    fn function_record(
        &mut self,
        record: mlc_semantic::ast::linear::FunctionRecord<'_>,
        dll: bool,
        package: &PackageSymbolTable,
    ) {
        let mlc_semantic::ast::linear::FunctionRecord {
            name,
            methods,
            exported,
            release,
        } = record;
        if !self.remember_symbol(format!("definition::global::{name}")) {
            return;
        }
        let mut values = Vec::new();
        let mut visited = HashSet::new();
        for &method in methods {
            let abi = self.add_interface_decl(package.get_interface(method, false), package);
            for ty in abi
                .params()
                .iter()
                .map(|m| m.source)
                .chain(abi.result().source)
            {
                self.ensure_type(ty, package, &mut visited);
            }
            values.push(format!("ptr {}", IrValue::Global(abi.name().into())));
        }
        if let Some(adapter) = release {
            self.ensure_type(adapter.ty, package, &mut visited);
            let drop = IrValue::Global(format!("{name}.release"));
            self.release_thunk(adapter, &drop, package);
            values.push(format!("ptr {drop}"));
        }
        writeln!(
            self.header,
            "{} = {}constant [{} x ptr] [{}]",
            IrValue::Global(name.into()),
            if dll && exported { "dllexport " } else { "" },
            values.len(),
            values.join(", ")
        )
        .unwrap();
    }
    pub fn global_initializers(&self) -> &[String] {
        &self.initializers
    }

    pub fn generate_globals(&mut self, file: FileId, package: &PackageSymbolTable) {
        self.generate_module_globals(file, package, false);
    }

    pub fn generate_module_globals(
        &mut self,
        file: FileId,
        package: &PackageSymbolTable,
        dll: bool,
    ) {
        let name = SymbolName::global_initializer(file);
        self.collect(name.clone(), |generator| {
            let symbols = package
                .file(file)
                .unwrap_or_else(|| fail("Missing global variable arena"));
            if !generator.remember_symbol(format!("definition::{name}")) {
                return;
            }
            for record in symbols.function_records() {
                generator.function_record(record, dll, package);
            }
            if symbols.globals.is_empty() {
                return;
            }
            let initializers = symbols.global_initializers.as_ref().unwrap();
            let mut visited = HashSet::new();
            for variable in symbols.ordered_globals() {
                generator.remember_symbol(format!("definition::global::{}", variable.name));
                generator.ensure_type(variable.var_type, package, &mut visited);
                let value = initializers
                    .static_values
                    .get(&variable.name)
                    .map(|v| generator.static_literal(v, variable.var_type, package))
                    .unwrap_or_else(|| "zeroinitializer".into());
                writeln!(
                    generator.header,
                    "{} = {} {} {value}, align {}",
                    IrValue::Global(variable.name.clone()),
                    if variable.is_constant() {
                        "constant"
                    } else {
                        "global"
                    },
                    Self::type_lowering(variable.var_type, package),
                    variable.var_type.align(package.arenas())
                )
                .expect("String write");
            }
            if initializers.body.statements().is_empty() {
                return;
            }
            generator.declare_body_dependencies(&initializers.body, package);
            let generated = FunctionGenerator::globals(file, package, &generator.strings);
            generator.add_resources(&generated.resources, &generated.intrinsics, package);
            for call in &generated.calls {
                if let Some(ty) = call.result().source {
                    generator.ensure_type(ty, package, &mut visited);
                }
                for mapping in call.params() {
                    generator.ensure_type(mapping.source, package, &mut visited);
                }
                generator.add_declaration(call);
            }
            generator.auxiliary_ir.push_str(&generated.ir);
            generator.initializers.push(name);
        });
    }
}

#[cfg(test)]
mod tests;
