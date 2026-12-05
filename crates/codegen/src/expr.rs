use super::error::{fail, unsupported};
use super::{
    IrGenerator, LlvmValue,
    instruction::{Instruction, IrValue, LlvmType, TypedValue},
};
use crate::ast::{
    arena::TypeIndex,
    expression::{CompAtom, ConstValue, Expression, InitialList, UnaryExpr},
    symbols::PackageSymbolTable,
    types::{CompileType, base_type::DataType},
};
use std::collections::HashMap;

mod access;
mod builtins;
mod calls;
mod composite;
mod init;
mod variant;

#[cfg(test)]
mod tests;

pub type ExpressionBindings = HashMap<String, LlvmValue>;

struct Lowered {
    value: LlvmValue,
    signed: bool,
}

struct Expander<'a> {
    strings: &'a super::memory::StringPool,
    current_span: mlc_core::parser::out::Span,
    next: usize,
    symbols: &'a PackageSymbolTable,
    bindings: &'a ExpressionBindings,
}

impl IrGenerator {
    pub(crate) fn expression_type(
        expr: &Expression,
        symbols: &PackageSymbolTable,
    ) -> Option<TypeIndex> {
        let bindings = ExpressionBindings::new();
        Expander {
            current_span: (0..0).into(),
            next: 0,
            symbols,
            bindings: &bindings,
            strings: &super::memory::StringPool::default(),
        }
        .expression_type(expr)
    }

    pub fn expression_expand(
        start_reg: usize,
        expr: &Expression,
        symbols: &PackageSymbolTable,
        bindings: &ExpressionBindings,
    ) -> (usize, LlvmValue) {
        Self::expression_expand_expected(
            start_reg,
            expr,
            symbols,
            bindings,
            None,
            &super::memory::StringPool::default(),
        )
    }

    pub(super) fn expression_expand_expected(
        start_reg: usize,
        expr: &Expression,
        symbols: &PackageSymbolTable,
        bindings: &ExpressionBindings,
        expected: Option<TypeIndex>,
        strings: &super::memory::StringPool,
    ) -> (usize, LlvmValue) {
        let mut expander = Expander {
            current_span: (0..0).into(),
            next: start_reg,
            symbols,
            bindings,
            strings,
        };
        let result = expander.expression_expected(expr, expected);
        (expander.next, result.value)
    }
}

impl Expander<'_> {
    fn expression_expected(&mut self, expr: &Expression, expected: Option<TypeIndex>) -> Lowered {
        if let Expression::FuncCallE(call, ..) = expr {
            if let crate::ast::symbols::EnumBool::False(index) = call.func {
                if self.symbols.get_function(index, false).builtin()
                    == Some(crate::ast::builtins::Builtin::Todo)
                {
                    return self.todo(
                        &call.args[0],
                        expected.or(self.symbols.get_function(index, false).ret_type),
                    );
                }
            }
        }
        if expected.is_some_and(|ty| ty.has_res(self.symbols))
            && matches!(
                expr,
                Expression::VarValueE(..)
                    | Expression::UnaryExprE(
                        UnaryExpr::Access(mlc_core::ast::expression::Access::Index { .. }),
                        ..
                    )
            )
            && self
                .expression_type(expr)
                .is_some_and(|ty| ty.has_res(self.symbols))
        {
            let mut moved = self.expression(expr);
            let slot = self.address(&mut moved.value);
            self.load(&mut moved.value);
            // Clear the entire source, including tags and nested owning fields.
            moved.value.code.push(Instruction::Store {
                pointer: slot,
                value: TypedValue {
                    ty: moved.value.ty.clone(),
                    value: IrValue::ZeroInitializer,
                },
                align: None,
            });
            return moved;
        }
        if let Expression::InitListE(list, ..) = expr {
            self.initializer_expected(list, expected)
        } else if let Some(target) = expected {
            let mut value =
                self.expression(&expr.clone().normalize_initializer(target, self.symbols));
            if target.is_ref(self.symbols) && !target.has_res(self.symbols)
                && self.expression_type(expr).is_some_and(|ty| matches!(self.symbols.get_type(ty).unqualified(), CompileType::Ref(r) if r.ownership))
            {
                self.reference_pointer(&mut value.value);
            }
            value
        } else {
            self.expression(expr)
        }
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
        if let CompileType::Enum(e) = self.symbols.get_type(ty).unqualified() {
            return self.signed(e.underlying);
        }
        matches!(self.symbols.get_type(ty).unqualified(), CompileType::Base(base)
            if base.data_type() == DataType::Integer && base.signed())
    }

    fn expression(&mut self, expr: &Expression) -> Lowered {
        let previous = self.current_span;
        self.current_span = expr.span();
        let result = self.expression_inner(expr);
        self.current_span = previous;
        result
    }

    fn expression_inner(&mut self, expr: &Expression) -> Lowered {
        match expr {
            Expression::Poison(..) => fail("Poisoned AST reached expression lowering"),
            Expression::ConstValueE(value, ..) => self.constant(value),
            Expression::VarValueE(var, ..) => {
                if self.symbols.global_owner(var).is_some() {
                    let ty = IrGenerator::type_lowering(var.var_type, self.symbols);
                    let target = self.allocate();
                    return Lowered {
                        signed: self.signed(var.var_type),
                        value: LlvmValue {
                            code: vec![Instruction::Gep {
                                target,
                                ty: ty.clone(),
                                pointer: IrValue::Global(var.name.clone()),
                                indices: vec![TypedValue {
                                    ty: LlvmType::Int(32),
                                    value: IrValue::Integer(0),
                                }],
                                inbounds: false,
                            }],
                            ty,
                            reg: Some(target),
                            in_reg: false,
                        },
                    };
                }
                let binding = self.bindings.get(&var.name).unwrap_or_else(|| {
                    fail(&format!(
                        "Missing LLVM variable binding: {}",
                        var.name.clone()
                    ))
                });
                if binding.ty != IrGenerator::type_lowering(var.var_type, self.symbols) {
                    fail("Checked expression has inconsistent lowering types");
                }
                Lowered {
                    signed: self.signed(var.var_type),
                    value: LlvmValue {
                        code: vec![],
                        ty: binding.ty.clone(),
                        reg: binding.reg,
                        in_reg: binding.in_reg,
                    },
                }
            }
            Expression::CompositeE(c, ..) => self.composite(c),
            Expression::FuncCallE(call, ..) => self.call(call),
            Expression::UnaryExprE(UnaryExpr::Operator { op, value }, ..) => self.unary(op, value),
            Expression::UnaryExprE(UnaryExpr::Access(access), ..) => self.access(access),
            Expression::UnaryExprE(UnaryExpr::Function { function, .. }, ..) => {
                use super::func::SymbolIr;
                let func = self
                    .symbols
                    .get_function(*function, false)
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
            Expression::InitListE(list, ..) => self.initializer(list),
        }
    }

    fn atom(&mut self, atom: &CompAtom) -> Lowered {
        match atom {
            CompAtom::Poison(..) => fail("Poisoned AST reached expression lowering"),
            CompAtom::ConstValueA(v, ..) => self.constant(v),
            CompAtom::CompositeA(c, ..) => self.composite(c),
            CompAtom::FuncCallA(c, span) => {
                let previous = self.current_span;
                self.current_span = *span;
                let result = self.call(c);
                self.current_span = previous;
                result
            }
            CompAtom::VarValueA(v, span) => {
                self.expression(&Expression::VarValueE(v.clone(), *span))
            }
            CompAtom::UnaryExprA(UnaryExpr::Operator { op, value }, ..) => self.unary(op, value),
            CompAtom::UnaryExprA(UnaryExpr::Access(access), ..) => self.access(access),
            CompAtom::UnaryExprA(function @ UnaryExpr::Function { .. }, span) => {
                self.expression(&Expression::UnaryExprE(function.clone(), *span))
            }
        }
    }

    fn constant(&mut self, constant: &ConstValue) -> Lowered {
        if constant.ty.is_empty() {
            unsupported("untyped null");
        }
        let ty = IrGenerator::type_lowering(constant.ty, self.symbols);
        let invalid = || -> ! { fail(&format!("Invalid checked literal: {}", constant.value)) };
        let value = match ty {
            LlvmType::Int(1) => IrValue::Bool(match constant.value.as_str() {
                "true" | "1" => true,
                "false" | "0" => false,
                _ => return invalid(),
            }),
            LlvmType::Int(_) => {
                IrValue::Integer(constant.value.parse().unwrap_or_else(|_| invalid()))
            }
            LlvmType::Float | LlvmType::Double => {
                let number: f64 = constant.value.parse().unwrap_or_else(|_| invalid());
                let number = if ty == LlvmType::Float {
                    number as f32 as f64
                } else {
                    number
                };
                IrValue::Val(format!("0x{:016X}", number.to_bits()))
            }
            LlvmType::Ptr => {
                let address: u128 = constant.value.parse().unwrap_or_else(|_| invalid());
                let bits =
                    mlc_core::ast::types::TypeLookup::target_layout(self.symbols).ptr_size * 8;
                IrValue::Val(format!("inttoptr (i{bits} {address} to ptr)"))
            }
            _ => {
                unsupported("non-scalar literal");
            }
        };

        let reg = self.allocate();
        Lowered {
            signed: self.signed(constant.ty),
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
