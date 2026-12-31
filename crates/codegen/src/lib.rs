#![allow(unused)]
//! AST-to-IR generation, independent of the LLVM runtime.
pub use func::SymbolIr;

#[cfg(test)]
pub use mlc_builder::llvm;
pub use mlc_semantic::ast;
pub use mlc_syntax::{lexer, parser};

use mlc_type::VariantLayout;
use std::collections::HashSet;

use crate::ast::arena::TypeIndex;
use crate::ast::function::{FuncSymbol, InterfaceSymbol};
use crate::ast::symbols;
use crate::ast::{
    Function, GlobalStatement, symbols::PackageSymbolTable, types::CompileType, types::UnitType,
};

pub mod func;
pub mod value;
use mlc_semantic::ast::types;
pub use value::LlvmValue;
mod batch;
mod debug;
mod linkage;
mod deconstruct;

pub use debug::CodegenConfig;
pub mod error;
pub mod expr;
pub mod function;
pub mod globals;
pub mod instruction;
pub mod lowering;
mod memory;
mod union;
pub mod variable_stack;

pub struct IrGenerator {
    debug: Option<debug::DebugInfoBuilder>,
    coff: bool,
    strings: memory::StringPool,
    used_symbols: HashSet<String>,
    symbol_order: Vec<String>,
    header: String,
    defines: String,
    declarations: Vec<(String, std::ops::Range<usize>)>,
    initializers: Vec<String>,
    auxiliary_ir: String,
    bodies: Vec<String>,
    errors: error::GenerationErrorHandle,
}

impl IrGenerator {
    pub fn new(tiplet: String) -> IrGenerator {
        Self::with_config(tiplet, CodegenConfig::default())
    }

    pub fn with_config(tiplet: String, config: CodegenConfig) -> IrGenerator {
        let coff = tiplet.contains("windows");
        let mut header = format!("target triple =  \"{}\"\n", tiplet);

        let auxiliary_ir = String::new();
        header.reserve(1024 * 10);

        IrGenerator {
            debug: config.debug_info.then(|| {
                let mut debug = debug::DebugInfoBuilder::default();
                debug.optimized = config.optimized;
                debug.codeview = coff;
                debug
            }),
            coff,
            strings: memory::StringPool::default(),
            used_symbols: HashSet::new(),
            symbol_order: Vec::new(),
            header,
            defines: String::new(),
            declarations: Vec::new(),
            initializers: Vec::new(),
            auxiliary_ir,
            bodies: Vec::new(),
            errors: error::GenerationErrorHandle::default(),
        }
    }

    pub fn collect<T>(
        &mut self,
        task: impl Into<String>,
        work: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        let lengths = (
            self.header.len(),
            self.defines.len(),
            self.auxiliary_ir.len(),
            self.bodies.len(),
        );
        let symbol_count = self.symbol_order.len();
        let string_count = self.strings.len();
        let declaration_count = self.declarations.len();
        let initializer_count = self.initializers.len();
        let mut errors = std::mem::take(&mut self.errors);
        let output = errors.collect(task, || work(self));
        errors.append(std::mem::take(&mut self.errors));
        self.errors = errors;
        if output.is_none() {
            self.strings.truncate(string_count);
            self.header.truncate(lengths.0);
            self.defines.truncate(lengths.1);
            self.auxiliary_ir.truncate(lengths.2);
            self.bodies.truncate(lengths.3);
            self.declarations.truncate(declaration_count);
            self.initializers.truncate(initializer_count);
            while self.symbol_order.len() > symbol_count {
                if let Some(name) = self.symbol_order.pop() {
                    self.used_symbols.remove(&name);
                }
            }
        }
        output
    }

    pub fn error_handle(&self) -> &error::GenerationErrorHandle {
        &self.errors
    }

    fn remember_symbol(&mut self, name: String) -> bool {
        if !self.used_symbols.insert(name.clone()) {
            return false;
        }
        self.symbol_order.push(name);
        true
    }

    pub fn into_error_handle(self) -> error::GenerationErrorHandle {
        self.errors
    }

    pub fn finish(mut self) -> Result<String, error::GenerationErrors> {
        for (name, range) in &self.declarations {
            if !self.used_symbols.contains(&format!("definition::{name}")) {
                self.header.push_str(&self.defines[range.clone()]);
            }
        }
        self.header
            .reserve(self.auxiliary_ir.len() + self.bodies.iter().map(String::len).sum::<usize>());
        self.header.push_str(&self.auxiliary_ir);
        self.header.extend(self.bodies);
        if let Some(debug) = self.debug {
            self.header.push_str(&debug.finish());
        }
        self.errors.finish(self.header)
    }

    pub fn add_unit(&mut self, unit: &UnitType, symbols: &PackageSymbolTable) {
        let unit_name = Self::unit_lowering(unit, symbols).to_string();
        if !self.remember_symbol(unit_name.clone()) {
            return;
        }

        let members = if let Some(variant) = &unit.variant {
            let layout = variant.layout(symbols);
            let align = layout.payload.align;
            vec![
                instruction::LlvmType::Int((layout.tag.size * 8) as u32),
                instruction::LlvmType::Array {
                    element: Box::new(instruction::LlvmType::Int((align * 8) as u32)),
                    length: layout.payload.size / align,
                },
            ]
        } else {
            unit.members
                .iter()
                .map(|member| Self::type_lowering(member.member_type.clone(), symbols))
                .collect::<Vec<_>>()
        };

        let struct_def = format!(
            "{} = type {{ {} }}\n",
            unit_name,
            members
                .iter()
                .map(|ty| ty.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
        self.header.push_str(&struct_def);
        self.add_deconstruct(unit, symbols);
    }

    pub fn add_func_decl(
        &mut self,
        func: &Function,
        symbols: &PackageSymbolTable,
    ) -> func::LlvmFunc {
        match func {
            Function::Func(func) => {
                let symbol = symbols.get_function(func.symbol.clone(), false);
                self.add_function_decl(symbol, symbols)
            }
            Function::Interface(interface) => {
                let symbol = symbols.get_interface(interface.symbol.clone(), false);
                self.add_interface_decl(symbol, symbols)
            }
        }
    }

    pub fn generate(&mut self, package: &PackageSymbolTable, func: Function) {
        let file = match &func {
            Function::Func(f) => f.symbol.file_id(),
            Function::Interface(f) => f.symbol.file_id(),
        };
        self.generate_globals(file, package);
        self.generate_body(package, func);
    }

    /// Emit a body into a supplementary module without re-defining its owner's globals.
    pub fn generate_body(&mut self, package: &PackageSymbolTable, func: Function) {
        self.generate_module_body(package, func, false);
    }

    fn ensure_type(
        &mut self,
        ty: TypeIndex,
        package: &PackageSymbolTable,
        visited: &mut HashSet<TypeIndex>,
    ) {
        if !visited.insert(ty) {
            return;
        }
        match package.get_type(ty).unqualified(package) {
            types::CompileType::Unit(unit) => {
                self.add_unit(unit, package);
                for member in &unit.members {
                    self.ensure_type(member.member_type, package, visited);
                }
            }
            types::CompileType::List(list) => self.ensure_type(list.element_type, package, visited),
            types::CompileType::Ref(reference) => {
                self.ensure_type(reference.base, package, visited)
            }
            types::CompileType::Function(signature) => {
                for parameter in &signature.params {
                    self.ensure_type(*parameter, package, visited);
                }
                if let Some(result) = signature.returns {
                    self.ensure_type(result, package, visited);
                }
            }
            _ => {}
        }
    }
}
