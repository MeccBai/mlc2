//! Per-function storage, control-flow state and future cleanup snapshots.
use super::{
    IrGenerator, LlvmValue,
    error::{fail, unsupported},
    expr::{Destination, ExpressionBindings},
    func::LlvmFunc,
    instruction::{DebugEvent, Instruction, InstructionBuffer, IrValue, LlvmType, TypedValue},
    variable_stack::{ExitKind, ScopeExit, StackPosition, VariableStack},
};
use crate::ast::{Function, arena::TypeIndex, symbols::PackageSymbolTable};
use crate::func::SymbolIr;
use mlc_semantic::ast::ops::*;
use mlc_semantic::{
    ast::linear::{Expr, Stmt, VariableId},
    parser::out::Span,
};
use std::fmt::Write;

mod control;
mod globals;
mod parameters;
mod resources;
mod statements;
#[cfg(test)]
mod tests;
mod variant;

pub struct GeneratedFunction {
    pub debug_helpers: String,
    pub locations: Vec<(usize, Span, bool)>,
    pub(super) debug_events: Vec<(usize, DebugEvent)>,
    pub name: String,
    pub ir: String,
    pub variables: VariableStack,
    pub exits: Vec<ScopeExit>,
    pub calls: Vec<LlvmFunc>,
    pub resources: Vec<Instruction>,
    pub intrinsics: Vec<String>,
}

struct LoopTarget {
    break_label: String,
    continue_label: String,
    break_to: StackPosition,
    continue_to: StackPosition,
}

pub struct FunctionGenerator<'a> {
    package: &'a PackageSymbolTable,
    expressions: &'a mlc_semantic::ast::linear::LinearBody,
    strings: super::memory::StringPool,
    abi: LlvmFunc,
    next_reg: usize,
    temporaries: Vec<(TypeIndex, usize)>,
    next_label: usize,
    entry: Vec<Instruction>,
    code: Vec<Instruction>,
    bindings: ExpressionBindings,
    variables: VariableStack,
    exits: Vec<ScopeExit>,
    loops: Vec<LoopTarget>,
    terminated: bool,
    debug: bool,
    return_slot: Option<LlvmValue>,
    resources: Vec<Instruction>,
}

impl<'a> FunctionGenerator<'a> {
    pub fn generate(function: &'a Function, package: &'a PackageSymbolTable) -> GeneratedFunction {
        let elir = function
            .elir()
            .unwrap_or_else(|error| fail(&error.to_string()));
        Self::lower(
            function,
            elir,
            package,
            false,
            &super::memory::StringPool::default(),
        )
        .render()
    }

    pub(super) fn lower(
        function: &'a Function,
        elir: &'a mlc_semantic::ast::linear::LinearBody,
        package: &'a PackageSymbolTable,
        debug: bool,
        strings: &super::memory::StringPool,
    ) -> LoweredFunction {
        let (abi, params) = match function {
            Function::Func(function) => {
                let symbol = package.get_function(function.symbol, false);
                (symbol.llvm_func(package), &symbol.params)
            }
            Function::Interface(function) => {
                let symbol = package.get_interface(function.symbol, false);
                (symbol.llvm_func(package), &symbol.params)
            }
        };
        let abi = abi.unwrap_or_else(|error| error.abort_generation());
        let debug = debug && super::debug::has_source_body(function, abi.name(), package);
        Self::generate_parts(abi, params, elir, package, debug, strings)
    }

    /// The caller supplies the immutable ABI classification used for this definition.
    pub fn generate_with_abi(
        function: &'a Function,
        package: &'a PackageSymbolTable,
        abi: LlvmFunc,
    ) -> GeneratedFunction {
        let params = match function {
            Function::Func(f) => &package.get_function(f.symbol, false).params,
            Function::Interface(f) => &package.get_interface(f.symbol, false).params,
        };
        let elir = function
            .elir()
            .unwrap_or_else(|error| fail(&error.to_string()));
        Self::generate_parts(
            abi,
            params,
            elir,
            package,
            false,
            &super::memory::StringPool::default(),
        )
        .render()
    }

    fn generate_parts(
        mut abi: LlvmFunc,
        params: &[(TypeIndex, String)],
        elir: &'a mlc_semantic::ast::linear::LinearBody,
        package: &'a PackageSymbolTable,
        debug: bool,
        strings: &super::memory::StringPool,
    ) -> LoweredFunction {
        abi.apply_borrow_contract(package);
        let mut generator = Self::new(abi, package, elir);
        generator.strings = strings.clone();
        generator.debug = debug;
        generator.parameters(params);
        generator.statements(elir.statements());
        if !generator.terminated {
            if generator.return_slot.is_some() {
                // No definite-return check exists yet: never return uninitialized storage.
                generator.code.push(Instruction::Unreachable);
                generator.terminated = true;
            } else {
                generator.exit(
                    ExitKind::Return,
                    StackPosition::default(),
                    "function.return".into(),
                );
            }
        }
        generator.finish(debug)
    }

    fn new(
        abi: LlvmFunc,
        package: &'a PackageSymbolTable,
        expressions: &'a mlc_semantic::ast::linear::LinearBody,
    ) -> Self {
        Self {
            next_reg: abi.parameters().count(),
            temporaries: Vec::new(),
            abi,
            package,
            expressions,
            strings: super::memory::StringPool::default(),
            next_label: 0,
            entry: vec![],
            code: vec![],
            bindings: ExpressionBindings::new(),
            variables: VariableStack::default(),
            exits: vec![],
            loops: vec![],
            terminated: false,
            debug: false,
            return_slot: None,
            resources: vec![],
        }
    }

    fn allocate(&mut self) -> usize {
        let reg = self.next_reg;
        self.next_reg = reg
            .checked_add(1)
            .unwrap_or_else(|| fail("Function register space exhausted"));
        reg
    }

    fn label(&mut self, prefix: &str) -> String {
        let id = self.next_label;
        self.next_label = id
            .checked_add(1)
            .unwrap_or_else(|| fail("Function label space exhausted"));
        format!("function.{prefix}.{id}")
    }

    fn block(&mut self, label: String) {
        if !self.terminated && !self.code.is_empty() {
            fail("Basic block was not terminated before opening another block");
        }
        self.code.push(Instruction::BasicBlock { label });
        self.terminated = false;
    }

    fn branch(&mut self, label: String) {
        if self.terminated {
            fail("Attempted to append a second block terminator");
        }
        self.code.push(Instruction::Branch { label });
        self.terminated = true;
    }

    fn exit(&mut self, kind: ExitKind, to: StackPosition, target: String) {
        let from = self.variables.position();
        self.variables.between(from, to);
        self.exits.push(ScopeExit {
            kind,
            from,
            to,
            target: target.clone(),
        });
        let resources: Vec<_> = self
            .variables
            .between(from, to)
            .iter()
            .filter(|variable| variable.ty.has_res(self.package))
            .map(|variable| (variable.ty, variable.storage.clone()))
            .collect();
        for (ty, storage) in resources {
            self.drop_owned(ty, &storage);
        }
        self.branch(target);
    }

    fn scope(&mut self, statements: &[Stmt], target: String) -> bool {
        self.scope_from(statements, target, self.variables.position())
    }

    fn scope_from(&mut self, statements: &[Stmt], target: String, mark: StackPosition) -> bool {
        let debug_scope = self.begin_debug_scope(Self::scope_span(statements));
        self.statements(statements);
        let falls_through = !self.terminated;
        if falls_through {
            self.exit(ExitKind::Scope, mark, target);
        }
        let names: Vec<_> = self
            .variables
            .between(self.variables.position(), mark)
            .iter()
            .map(|v| v.name.clone())
            .collect();
        for name in names {
            self.bindings.remove(&name);
        }
        self.variables.restore(mark);
        self.end_debug_scope(debug_scope);
        falls_through
    }

    fn scope_span(statements: &[Stmt]) -> Option<Span> {
        statements.iter().find_map(|statement| match statement {
            Stmt::SourcePosition(span) => Some(*span),
            Stmt::Declare { binding, .. } => Some(binding.declaration),
            _ => None,
        })
    }

    fn begin_debug_scope(&mut self, span: Option<Span>) -> bool {
        let Some(span) = span.filter(|span| self.debug && span.start < span.end) else {
            return false;
        };
        self.code
            .push(Instruction::Debug(DebugEvent::Scope(Some(span))));
        true
    }

    fn end_debug_scope(&mut self, active: bool) {
        if active {
            self.code.push(Instruction::Debug(DebugEvent::Scope(None)));
        }
    }

    fn debug_variable(
        &mut self,
        binding: &VariableId,
        storage: &LlvmValue,
        argument: Option<usize>,
    ) {
        if !self.debug
            || binding.name.starts_with('$')
            || binding.declaration.start >= binding.declaration.end
        {
            return;
        }
        let Some(reg) = storage.reg else {
            return;
        };
        let address = !storage.in_reg;
        let record = Instruction::Debug(DebugEvent::Variable {
            binding: binding.clone(),
            value: TypedValue {
                ty: if address {
                    LlvmType::Ptr
                } else {
                    storage.ty.clone()
                },
                value: IrValue::Reg(reg),
            },
            address,
            argument,
        });
        if argument.is_some() {
            self.entry.push(record);
        } else {
            self.code.push(record);
        }
    }

    fn debug_parameter(&mut self, name: &str, storage: &LlvmValue, index: usize) {
        if self.debug
            && let Some(binding) = self.expressions.parameters().get(index)
            && binding.name == name
        {
            self.debug_variable(binding, storage, Some(index + 1));
        }
    }

    fn expression(&mut self, expr: Expr) -> LlvmValue {
        self.range_value(expr).0
    }

    fn range_value(&mut self, expr: Expr) -> (LlvmValue, bool) {
        self.range_value_into(expr, None)
    }

    fn range_value_into(
        &mut self,
        expr: Expr,
        destination: Option<Destination<'_>>,
    ) -> (LlvmValue, bool) {
        self.code.push(Instruction::Location {
            span: self.expressions.span(expr),
            step_into: true,
        });
        let (next, value, signed, temps) = IrGenerator::emit_expression_range(
            self.next_reg,
            &self.expressions,
            expr,
            self.package,
            &self.bindings,
            &self.strings,
            destination,
        );
        self.temporaries.extend(temps);
        (self.accept_expression(next, value), signed)
    }

    fn finish_temporaries(&mut self) {
        for (ty, slot) in self.temporaries.drain(..).rev() {
            IrGenerator::append_drop(ty, slot, &mut self.next_reg, &mut self.code, self.package);
        }
    }

    fn accept_expression(&mut self, next: usize, mut value: LlvmValue) -> LlvmValue {
        self.next_reg = next;
        // Fixed storage belongs to entry, not a loop body: otherwise each
        // iteration allocates another slot until the function returns.
        for instruction in value.code.drain(..) {
            if matches!(instruction, Instruction::StringConstant { .. }) {
                self.resources.push(instruction);
            } else if matches!(instruction, Instruction::Alloca { count: None, .. }) {
                self.entry.push(instruction);
            } else {
                self.code.push(instruction);
            }
        }
        value
    }

    fn load(&mut self, value: &LlvmValue) -> IrValue {
        let reg = value
            .reg
            .unwrap_or_else(|| fail("Void value used by a statement"));
        if value.in_reg {
            return IrValue::Reg(reg);
        }
        let target = self.allocate();
        self.code.push(Instruction::Load {
            target,
            ty: value.ty.clone(),
            pointer: IrValue::Reg(reg),
            align: None,
        });
        IrValue::Reg(target)
    }

    fn storage(&mut self, ty: LlvmType) -> LlvmValue {
        self.storage_aligned(ty, None)
    }

    fn storage_aligned(&mut self, ty: LlvmType, align: Option<usize>) -> LlvmValue {
        let target = self.allocate();
        self.entry.push(Instruction::Alloca {
            target,
            ty: ty.clone(),
            count: None,
            align,
        });
        LlvmValue {
            code: vec![],
            ty,
            reg: Some(target),
            in_reg: false,
        }
    }

    fn bind(&mut self, name: String, ty: TypeIndex, value: LlvmValue) {
        if self.bindings.contains_key(&name) {
            fail("Duplicate active variable binding during generation");
        }
        self.variables.push(name.clone(), ty, value.clone());
        self.bindings.insert(name, value);
    }

    fn finish(mut self, debug: bool) -> LoweredFunction {
        self.block("function.return".into());
        if self.debug {
            self.code.push(Instruction::Debug(DebugEvent::FunctionExit));
        }
        let result = if self.abi.result().ty == LlvmType::Void {
            None
        } else {
            let slot = self
                .return_slot
                .clone()
                .unwrap_or_else(|| fail("Missing return storage"));
            if !self.abi.result().parts.is_empty() {
                let (next, mut code, result) = self.abi.encode_return(self.next_reg, &slot);
                self.next_reg = next;
                self.code.append(&mut code);
                Some(result)
            } else {
                Some(TypedValue {
                    ty: slot.ty.clone(),
                    value: self.load(&slot),
                })
            }
        };
        self.code.push(Instruction::Return { value: result });
        let mut ir = format!(
            "{} {}(",
            self.abi.result().ty,
            IrValue::Global(self.abi.name().into())
        );
        for (index, parameter) in self.abi.parameters().enumerate() {
            if index != 0 {
                ir.push_str(", ");
            }
            write!(ir, "{parameter} %r{index}").expect("String write");
        }
        if self.abi.is_variadic() {
            if self.abi.parameters().next().is_some() {
                ir.push_str(", ");
            }
            ir.push_str("...");
        }
        ir.push_str(") {\nentry:\n");
        let calls = self
            .code
            .iter()
            .filter_map(|instruction| match instruction {
                Instruction::MappedCall { func, .. }
                | Instruction::FunctionAddress { func, .. } => Some((**func).clone()),
                _ => None,
            })
            .collect();
        let intrinsics = self
            .code
            .iter()
            .filter_map(|instruction| match instruction {
                Instruction::Call {
                    func: IrValue::Global(name),
                    ..
                } if name == "__mlc_write_stderr"
                    || name.contains(".with.overflow.i")
                    || super::memory::string_ops::definition(name).is_some()
                    || name == super::memory::TRAP
                    || name == super::memory::MEMSET
                    || name == super::memory::MEMCPY
                    || super::memory::RUNTIME_DECLARATIONS.contains_key(name.as_str()) =>
                {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect();
        LoweredFunction {
            entry: self.entry,
            code: self.code,
            debug,
            ir,
            variables: self.variables,
            exits: self.exits,
            abi: self.abi,
            calls,
            resources: self.resources,
            intrinsics,
        }
    }
}

/// Owned instructions. No arena or pool references.
pub(super) struct LoweredFunction {
    entry: Vec<Instruction>,
    code: Vec<Instruction>,
    pub(super) debug: bool,
    ir: String,
    pub variables: VariableStack,
    exits: Vec<ScopeExit>,
    abi: LlvmFunc,
    pub calls: Vec<LlvmFunc>,
    pub resources: Vec<Instruction>,
    pub intrinsics: Vec<String>,
}

impl LoweredFunction {
    /// Literal pointers are used by GEP (str) and by direct calls (memcpy
    /// and diagnostics). Relocate typed operands, never user-supplied IR text.
    pub(super) fn relocate_strings(&mut self, names: std::collections::HashMap<String, String>) {
        if names.is_empty() {
            return;
        }
        for resource in &mut self.resources {
            if let Instruction::StringConstant { name, .. } = resource
                && let Some(new) = names.get(name)
            {
                name.clone_from(new);
            }
        }
        let relocate = |value: &mut IrValue| {
            if let IrValue::Global(name) = value
                && let Some(new) = names.get(name)
            {
                name.clone_from(new);
            }
        };
        for instruction in self.entry.iter_mut().chain(&mut self.code) {
            match instruction {
                Instruction::Gep { pointer, .. } => relocate(pointer),
                Instruction::Call { args, .. } => {
                    for arg in args {
                        relocate(&mut arg.value);
                    }
                }
                _ => {}
            }
        }
    }

    pub fn render(self) -> GeneratedFunction {
        self.render_definition(false).1
    }

    pub(super) fn render_definition(mut self, dll_export: bool) -> (LlvmFunc, GeneratedFunction) {
        let mut ir = self.ir;
        ir.insert_str(
            0,
            if dll_export {
                "define dllexport "
            } else {
                "define "
            },
        );
        let debug_helpers = if self.debug {
            super::debug::step_over_calls(&mut self.code, self.abi.name())
        } else {
            String::new()
        };
        let mut locations = Vec::new();
        let mut debug_events = Vec::new();
        InstructionBuffer {
            instructions: self.entry,
        }
        .write_with_locations(&mut ir, &mut locations, &mut debug_events);
        InstructionBuffer {
            instructions: self.code,
        }
        .write_with_locations(&mut ir, &mut locations, &mut debug_events);
        ir.push_str("}\n");
        let generated = GeneratedFunction {
            debug_helpers,
            locations,
            debug_events,
            name: self.abi.name().into(),
            ir,
            variables: self.variables,
            exits: self.exits,
            calls: self.calls,
            resources: self.resources,
            intrinsics: self.intrinsics,
        };
        (self.abi, generated)
    }
}
