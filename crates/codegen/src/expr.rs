use super::error::{fail, unsupported};
use super::{
    IrGenerator, LlvmValue,
    instruction::{Instruction, IrValue, LlvmType, TypedValue},
};
use crate::ast::{
    arena::TypeIndex,
    operand::ConstValue,
    symbols::PackageSymbolTable,
    types::{CompileType, base_type::DataType},
};
use std::collections::HashMap;

mod access;
mod builtins;
mod calls;
mod composite;
mod init;
mod linear;
mod safety;
mod variant;

#[cfg(test)]
mod tests;

pub type ExpressionBindings = HashMap<String, LlvmValue>;

struct Lowered {
    value: LlvmValue,
    signed: bool,
}

/// A value-only consumer can use an immediate directly. Places and ABI
/// arguments retain their separate storage and address materialization rules.
struct Input {
    value: TypedValue,
    signed: bool,
    code: Vec<Instruction>,
}

struct Expander<'a> {
    guard_divide: bool,
    source: Option<&'a crate::ast::config::Config>,
    strings: &'a super::memory::StringPool,
    current_span: mlc_semantic::parser::out::Span,
    next: usize,
    borrowed_temporaries: Vec<(TypeIndex, usize)>,
    symbols: &'a PackageSymbolTable,
    bindings: &'a ExpressionBindings,
}

#[derive(Clone, Copy)]
pub(super) struct Destination<'a> {
    pub slot: &'a LlvmValue,
    pub fresh: bool,
}

impl Destination<'_> {
    pub(super) fn address(self, ty: &LlvmType) -> Option<usize> {
        (!self.slot.in_reg && &self.slot.ty == ty)
            .then_some(self.slot.reg)
            .flatten()
    }

    pub(super) fn contains(self, value: &LlvmValue) -> bool {
        !value.in_reg && value.reg.is_some() && self.address(&value.ty) == value.reg
    }
}

impl IrGenerator {
    pub(super) fn emit_expression_range(
        start: usize,
        body: &mlc_semantic::ast::linear::LinearBody,
        range: mlc_semantic::ast::linear::Expr,
        symbols: &PackageSymbolTable,
        bindings: &ExpressionBindings,
        strings: &super::memory::StringPool,
        destination: Option<Destination<'_>>,
    ) -> (usize, LlvmValue, bool, Vec<(TypeIndex, usize)>) {
        let mut expander = Expander {
            guard_divide: body.guard_divide,
            source: body.source_file.and_then(|file| symbols.config(file)),
            current_span: body.span(range),
            next: start,
            borrowed_temporaries: Vec::new(),
            symbols,
            bindings,
            strings,
        };
        let value = expander.emit_linear_range(body, range, destination);
        (
            expander.next,
            value.value,
            value.signed,
            expander.borrowed_temporaries,
        )
    }
}

impl Expander<'_> {
    fn emit_move(&mut self, mut source: Lowered, ty: TypeIndex) -> Lowered {
        let slot = self.address(&mut source.value);
        self.load(&mut source.value);
        // Reset every nested owner to its policy's empty state.
        source.value.code.push(Instruction::Store {
            pointer: slot,
            value: TypedValue {
                ty: source.value.ty.clone(),
                value: IrGenerator::nonzero_null(ty, self.symbols)
                    .unwrap_or(IrValue::ZeroInitializer),
            },
            align: None,
        });
        source
    }

    fn allocate(&mut self) -> usize {
        let reg = self.next;
        self.next = reg
            .checked_add(1)
            .unwrap_or_else(|| fail("LLVM register identity space exhausted"));
        reg
    }

    fn reference_pointer(&mut self, value: &mut LlvmValue) -> IrValue {
        let operand = self.load(value);
        if matches!(value.ty, LlvmType::Struct(_)) {
            let target = self.allocate();
            value.code.push(Instruction::ExtractValue {
                target,
                aggregate: TypedValue {
                    ty: value.ty.clone(),
                    value: operand,
                },
                index: 0,
            });
            value.ty = LlvmType::Ptr;
            value.reg = Some(target);
            return IrValue::Reg(target);
        }
        operand
    }

    fn signed(&self, ty: TypeIndex) -> bool {
        if let CompileType::Enum(e) = self.symbols.get_type(ty).unqualified(self.symbols) {
            return self.signed(e.underlying);
        }
        matches!(self.symbols.get_type(ty).unqualified(self.symbols), CompileType::Base(base)
            if base.data_type() == DataType::Integer && base.signed())
    }

    fn emit_global(&mut self, name: &str, source: TypeIndex) -> Lowered {
        let ty = IrGenerator::type_lowering(source, self.symbols);
        let target = self.allocate();
        Lowered {
            signed: self.signed(source),
            value: LlvmValue {
                code: vec![Instruction::Gep {
                    target,
                    ty: ty.clone(),
                    pointer: IrValue::Global(name.to_owned()),
                    indices: vec![TypedValue {
                        ty: LlvmType::Int(32),
                        value: IrValue::Integer(0),
                    }],
                    inbounds: true,
                }],
                ty,
                reg: Some(target),
                in_reg: false,
            },
        }
    }

    fn emit_function_address(&mut self, function: crate::ast::FuncIndex) -> Lowered {
        use super::func::SymbolIr;
        let func = self
            .symbols
            .get_function(function, false)
            .llvm_func(self.symbols)
            .unwrap_or_else(|error| error.abort_generation());
        let reg = self.allocate();
        Lowered {
            signed: false,
            value: LlvmValue {
                code: vec![Instruction::FunctionAddress {
                    func: Box::new(func),
                    target: reg,
                }],
                ty: LlvmType::Ptr,
                reg: Some(reg),
                in_reg: true,
            },
        }
    }

    fn literal_input(&self, constant: &ConstValue) -> Input {
        if constant.ty.is_empty() {
            unsupported("untyped null");
        }
        let ty = IrGenerator::type_lowering(constant.ty, self.symbols);
        let value = scalar_literal(constant, &ty, self.symbols);
        Input {
            value: TypedValue { ty, value },
            signed: self.signed(constant.ty),
            code: Vec::new(),
        }
    }

    fn constant(&mut self, constant: &ConstValue) -> Lowered {
        let input = self.literal_input(constant);
        let TypedValue { ty, value } = input.value;
        let reg = self.allocate();
        Lowered {
            signed: input.signed,
            value: LlvmValue {
                code: vec![
                    Instruction::Alloca {
                        target: reg,
                        ty: ty.clone(),
                        count: None,
                        align: None,
                    },
                    Instruction::Store {
                        pointer: IrValue::Reg(reg),
                        value: TypedValue {
                            ty: ty.clone(),
                            value,
                        },
                        align: None,
                    },
                ],
                ty,
                reg: Some(reg),
                in_reg: false,
            },
        }
    }

    fn load(&mut self, value: &mut LlvmValue) -> IrValue {
        let reg = value.reg.unwrap_or_else(|| unsupported("void operand"));
        if value.in_reg {
            return IrValue::Reg(reg);
        }
        let target = self.allocate();
        value.code.push(Instruction::Load {
            target,
            ty: value.ty.clone(),
            pointer: IrValue::Reg(reg),
            align: None,
        });
        value.reg = Some(target);
        value.in_reg = true;
        IrValue::Reg(target)
    }
}
pub(super) fn scalar_literal(
    constant: &ConstValue,
    ty: &LlvmType,
    symbols: &PackageSymbolTable,
) -> IrValue {
    let invalid = || -> ! { fail(&format!("Invalid checked literal: {}", constant.value)) };
    match ty {
        LlvmType::Int(1) => IrValue::Bool(match constant.value.as_str() {
            "true" | "1" => true,
            "false" | "0" => false,
            _ => return invalid(),
        }),
        LlvmType::Int(_) => IrValue::Integer(constant.value.parse().unwrap_or_else(|_| invalid())),
        LlvmType::Float | LlvmType::Double => {
            let number: f64 = constant.value.parse().unwrap_or_else(|_| invalid());
            let number = if *ty == LlvmType::Float {
                number as f32 as f64
            } else {
                number
            };
            IrValue::Val(format!("0x{:016X}", number.to_bits()))
        }
        LlvmType::Ptr => {
            let address: u128 = constant.value.parse().unwrap_or_else(|_| invalid());
            let bits = mlc_type::Lookup::target_layout(symbols).ptr_size * 8;
            IrValue::Val(format!("inttoptr (i{bits} {address} to ptr)"))
        }
        _ => {
            unsupported("non-scalar literal");
        }
    }
}
