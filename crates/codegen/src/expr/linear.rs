use super::*;
use crate::ast::linear::{Callee, Expr, ExprInst, ExprResult, Init, LinearBody};
use crate::func::SymbolIr;
use mlc_semantic::ast::ops::*;
use std::collections::HashSet;

mod projection;

struct TempTable<T> {
    base: usize,
    slots: Vec<Option<T>>,
}

impl<T> TempTable<T> {
    fn new(base: usize, end: usize) -> Self {
        Self {
            base,
            slots: std::iter::repeat_with(|| None).take(end - base).collect(),
        }
    }
}

impl<T> std::ops::Index<usize> for TempTable<T> {
    type Output = Option<T>;

    fn index(&self, id: usize) -> &Self::Output {
        &self.slots[id - self.base]
    }
}

impl<T> std::ops::IndexMut<usize> for TempTable<T> {
    fn index_mut(&mut self, id: usize) -> &mut Self::Output {
        &mut self.slots[id - self.base]
    }
}

impl Expander<'_> {
    pub(super) fn emit_linear_range(
        &mut self,
        body: &LinearBody,
        expr: Expr,
        destination: Option<Destination<'_>>,
    ) -> Lowered {
        let instructions = body.instructions(expr);
        let result_operand = body.result(expr);
        let result = match result_operand {
            ExprResult::Value(id) | ExprResult::Place(id) => Some(*id),
            ExprResult::TypedValue(id) | ExprResult::TypedPlace(id) => Some(id.id),
            _ => None,
        };
        let targets: HashSet<_> = instructions
            .iter()
            .filter_map(|inst| match inst {
                ExprInst::ShortCircuit { target, .. } => Some(*target),
                _ => None,
            })
            .collect();
        let mut code = Vec::new();
        let window = body.temp_range(expr);
        let mut temps = TempTable::new(window.start, window.end);
        let label = format!("expr.linear.r{}", self.next);
        let range = body.range(expr);
        let end = range.end;
        let mut conditional = Vec::new();
        for (index, inst) in range.zip(instructions) {
            if targets.contains(&index) {
                self.finish_conditional(&mut conditional, index, &mut code);
                let label = format!("{label}.{index}");
                code.push(Instruction::Branch {
                    label: label.clone(),
                });
                code.push(Instruction::BasicBlock { label });
            }
            let (dst, mut value) = match inst {
                ExprInst::Copy { dst, source } => {
                    let mut src = self.linear_input(source, &temps);
                    code.append(&mut src.code);
                    let slot = temps[dst.0].get_or_insert_with(|| {
                        let target =
                            destination.filter(|target| target.fresh && result == Some(*dst));
                        let reg = self.initializer_slot(&mut code, &src.value.ty, 1, target);
                        Lowered {
                            signed: src.signed,
                            value: LlvmValue {
                                code: Vec::new(),
                                ty: src.value.ty.clone(),
                                reg: Some(reg),
                                in_reg: false,
                            },
                        }
                    });
                    code.push(Instruction::Store {
                        pointer: IrValue::Reg(slot.value.reg.unwrap()),
                        value: src.value,
                        align: None,
                    });
                    continue;
                }
                ExprInst::ShortCircuit {
                    condition,
                    when,
                    target,
                } => {
                    let mut input = self.linear_input(condition, &temps);
                    if input.value.ty != LlvmType::Int(1) {
                        fail("Checked condition did not lower to i1");
                    }
                    let condition = input.value.value;
                    code.append(&mut input.code);
                    conditional.push((*target, self.borrowed_temporaries.len()));
                    let skip = format!("{label}.{target}");
                    let rhs = format!("{label}.rhs.{index}");
                    let (then_label, else_label) = if *when {
                        (skip, rhs.clone())
                    } else {
                        (rhs.clone(), skip)
                    };
                    code.push(Instruction::ConditionalBranch {
                        condition,
                        then_label,
                        else_label,
                    });
                    code.push(Instruction::BasicBlock { label: rhs });
                    continue;
                }

                ExprInst::IndexAddress { .. }
                | ExprInst::MemberAddress { .. }
                | ExprInst::DerefAddress { .. } => self.emit_linear_projection(inst, &temps),
                _ => {
                    let final_destination = destination.filter(|_| index + 1 == end);
                    self.emit_linear_value(inst, &temps, final_destination.zip(result))
                }
            };
            code.append(&mut value.value.code);
            temps[dst.0] = Some(value);
        }
        if targets.contains(&end) {
            self.finish_conditional(&mut conditional, end, &mut code);
            let label = format!("{label}.{end}");
            code.push(Instruction::Branch {
                label: label.clone(),
            });
            code.push(Instruction::BasicBlock { label });
        }
        let mut result = self.linear_operand(result_operand, &temps);
        if matches!(
            result_operand,
            ExprResult::Value(_) | ExprResult::TypedValue(_)
        ) && result.value.reg.is_some()
            && !destination.is_some_and(|dst| dst.contains(&result.value))
        {
            self.load(&mut result.value);
        }
        code.append(&mut result.value.code);
        result.value.code = code;
        result
    }

    // A skipped RHS never acquired its temporaries. Release them on the
    // fall-through edge, after copying its boolean result to the join slot.
    fn finish_conditional(
        &mut self,
        stack: &mut Vec<(usize, usize)>,
        target: usize,
        code: &mut Vec<Instruction>,
    ) {
        while let Some(&(end, base)) = stack.last()
            && end == target
        {
            stack.pop();
            for (ty, slot) in self.borrowed_temporaries.drain(base..).rev() {
                IrGenerator::append_drop(ty, slot, &mut self.next, code, self.symbols);
            }
        }
    }

    fn emit_linear_value(
        &mut self,
        inst: &ExprInst,
        temps: &TempTable<Lowered>,
        destination: Option<(Destination<'_>, crate::ast::linear::TempId)>,
    ) -> (mlc_semantic::ast::linear::TempId, Lowered) {
        let destination_for = |dst| {
            destination
                .filter(|(_, result)| dst == *result)
                .map(|(target, _)| target)
        };
        match inst {
            ExprInst::Todo {
                dst,
                message,
                result_type,
                ..
            } => (*dst, self.emit_todo(message, *result_type)),
            ExprInst::Intrinsic { dst, op, args, .. } => {
                let args: Vec<_> = args
                    .iter()
                    .map(|arg| self.linear_operand(arg, temps))
                    .collect();
                (*dst, self.emit_intrinsic(*op, args.into_iter()))
            }
            ExprInst::IndexBase {
                dst,
                source,
                through_ref,
            } => (*dst, self.snapshot_index_base(source, *through_ref, temps)),
            ExprInst::Prepare {
                dst,
                source,
                target,
            } => {
                let mut value = self.linear_operand(source, temps);
                let operand = self.load(&mut value.value);
                if let Some(target) = target {
                    let ty = IrGenerator::type_lowering(*target, self.symbols);
                    let operand =
                        self.convert_initializer(&mut value.value, operand, &ty, value.signed);
                    let IrValue::Reg(reg) = operand else {
                        unreachable!()
                    };
                    value.value.reg = Some(reg);
                    value.value.ty = ty;
                    value.signed = self.signed(*target);
                }
                (*dst, value)
            }
            ExprInst::Call {
                dst,
                callee: Callee::Builtin(kind),
                args,
                ..
            } => {
                let values: Vec<_> = args
                    .iter()
                    .map(|arg| self.linear_operand(arg, temps))
                    .collect();
                (*dst, self.emit_value_builtin(*kind, values.into_iter()))
            }
            ExprInst::Call {
                dst,
                callee,
                args,
                pipeline,
                span,
                result_type,
            } => {
                let mut indirect = None;
                let mut direct_mlc = true;
                let mut step_into = !pipeline;
                let func = match callee {
                    Callee::Builtin(_) => unreachable!("builtin is handled before ABI lowering"),
                    Callee::Function(index) => {
                        let symbol = self.symbols.get_function(*index, false);
                        direct_mlc = !symbol
                            .attributes
                            .contains(&crate::ast::attribute::FuncAttribute::Ffi);
                        step_into &= !symbol.name.contains("__mlc_macro_");
                        symbol.llvm_func(self.symbols)
                    }
                    Callee::Interface(index) => {
                        let symbol = self.symbols.get_interface(*index, false);
                        direct_mlc = !symbol
                            .attributes
                            .contains(&crate::ast::attribute::FuncAttribute::Ffi);
                        step_into &= !symbol.macro_generated;
                        symbol.llvm_func(self.symbols)
                    }
                    Callee::Indirect { pointer, signature } => {
                        let mut pointer = self.linear_operand(pointer, temps).value;
                        let target = self.load(&mut pointer);
                        indirect = Some((pointer, target));
                        let symbol = self.symbols.get_function(*signature, false);
                        symbol.llvm_func(self.symbols)
                    }
                };
                let mut func = func.unwrap_or_else(|error| error.abort_generation());
                if direct_mlc && indirect.is_none() {
                    func.apply_borrow_contract(self.symbols);
                }
                let values: Vec<_> = args
                    .iter()
                    .map(|arg| self.linear_operand(arg, temps).value)
                    .collect();
                let previous = std::mem::replace(&mut self.current_span, *span);
                let value = self.emit_call(
                    func,
                    *result_type,
                    &values,
                    indirect,
                    step_into,
                    destination_for(*dst).filter(|target| target.fresh),
                );
                self.current_span = previous;
                (*dst, value)
            }
            ExprInst::Initialize {
                dst,
                init: Init::Aggregate { owner, structure },
                values,
                ..
            } => {
                let fields = values
                    .iter()
                    .map(|source| {
                        let input = self.linear_input(source, temps);
                        (input.code, input.value)
                    })
                    .collect();
                (
                    *dst,
                    self.emit_aggregate(*owner, *structure, fields, destination_for(*dst)),
                )
            }
            ExprInst::Initialize {
                dst,
                init: Init::String { value, expected },
                ..
            } => (
                *dst,
                self.string_into(value, *expected, destination_for(*dst)),
            ),
            ExprInst::InitializeUnion {
                dst,
                owner,
                tag,
                payload,
                ..
            } => {
                let payload = self.linear_operand(payload, temps).value;
                (
                    *dst,
                    self.emit_union(*owner, *tag, payload, destination_for(*dst)),
                )
            }
            ExprInst::Read { dst, source } => {
                let mut value = self.linear_operand(source, temps);
                self.load(&mut value.value);
                (*dst, value)
            }
            ExprInst::Binary {
                dst,
                left,
                op,
                right,
            } => {
                let left = self.linear_input(left, temps);
                let right = self.linear_input(right, temps);
                (*dst, self.binary(left, op, right))
            }
            ExprInst::RefOf { dst, place, .. }
            | ExprInst::MutRefOf { dst, place, .. }
            | ExprInst::SubRef { dst, place, .. } => {
                use mlc_syntax::operators::Operator;
                let temporary = match place {
                    ExprResult::TypedValue(id) if id.ty.has_res(self.symbols) => Some(id.ty),
                    _ => None,
                };
                let place = self.linear_operand(place, temps);
                let op = if matches!(
                    inst,
                    ExprInst::MutRefOf { .. } | ExprInst::SubRef { mutable: true, .. }
                ) {
                    Operator::MutOf
                } else {
                    Operator::AddressOf
                };
                let address = self.emit_unary(&op, place);
                if let Some(ty) = temporary {
                    self.borrowed_temporaries
                        .push((ty, address.value.reg.unwrap()));
                }
                (dst.id, address)
            }
            ExprInst::EnumPayload { dst, source } => (dst.id, self.linear_operand(source, temps)),
            ExprInst::Unary { dst, op, input, .. } => {
                let value = self.linear_operand(input, temps);
                (dst.id, self.emit_unary(op, value))
            }
            ExprInst::FunctionAddress { dst, function, .. } => {
                (*dst, self.emit_function_address(*function))
            }
            ExprInst::RefCopy { dst, source, .. } => {
                let mut value = self.linear_operand(source, temps);
                self.reference_pointer(&mut value.value);
                (dst.id, value)
            }
            ExprInst::Move { dst, source, .. } => {
                let value = self.linear_operand(source, temps);
                (dst.id, self.emit_move(value, dst.ty))
            }
            _ => unreachable!("expected a supported value-producing instruction"),
        }
    }

    fn linear_input(&mut self, operand: &ExprResult, temps: &TempTable<Lowered>) -> Input {
        use crate::ast::linear::ConstantData;
        match operand {
            ExprResult::Const { literal, .. }
            | ExprResult::ConstantData {
                value: ConstantData::Scalar(literal),
                ..
            } => self.literal_input(literal),
            ExprResult::WideInt { value, bits, .. } => Input {
                value: TypedValue {
                    ty: LlvmType::Int(*bits),
                    value: IrValue::Integer(*value),
                },
                signed: *value < 0,
                code: Vec::new(),
            },
            _ => {
                let Lowered { mut value, signed } = self.linear_operand(operand, temps);
                let loaded = self.load(&mut value);
                Input {
                    value: TypedValue {
                        ty: value.ty,
                        value: loaded,
                    },
                    signed,
                    code: value.code,
                }
            }
        }
    }

    fn linear_operand(&mut self, operand: &ExprResult, temps: &TempTable<Lowered>) -> Lowered {
        let (value, signed) = match operand {
            ExprResult::ConstantData { value, .. } => return self.emit_constant_data(value),
            ExprResult::WideInt { value, bits, .. } => {
                return self.emit_wide_integer(*value, *bits);
            }
            ExprResult::Const { literal, .. } => return self.constant(literal),
            ExprResult::Global { id, .. } => return self.emit_global(&id.name, id.ty),
            ExprResult::Variable { id, .. } => (&self.bindings[&id.name], self.signed(id.ty)),
            ExprResult::TypedPlace(ident) | ExprResult::TypedValue(ident) => {
                let temp = temps[ident.id.0].as_ref().unwrap();
                (&temp.value, temp.signed)
            }
            ExprResult::Value(id) | ExprResult::Place(id) => {
                let temp = temps[id.0].as_ref().unwrap();
                (&temp.value, temp.signed)
            }
        };
        Lowered {
            signed,
            value: LlvmValue {
                code: Vec::new(),
                ty: value.ty.clone(),
                reg: value.reg,
                in_reg: value.in_reg,
            },
        }
    }
}
