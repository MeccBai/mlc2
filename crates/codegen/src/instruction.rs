//! Typed instruction collection. Rendering writes directly into one shared buffer.
use std::fmt::{self, Write};

mod format;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlvmType {
    Void,
    Int(u32),
    Float,
    Double,
    Ptr,
    Array {
        element: Box<LlvmType>,
        length: usize,
    },
    Struct(Vec<LlvmType>),
    Named(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrValue {
    /// Printed as %rN, avoiding LLVM's sequential unnamed-value numbering rule.
    Reg(usize),
    Global(String),
    Integer(i128),
    Bool(bool),
    Null,
    ZeroInitializer,
    /// LLVM literal spelling, e.g. a floating-point hex literal. Not source text.
    Val(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedValue {
    pub ty: LlvmType,
    pub value: IrValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    Add,
    Sub,
    Mul,
    SDiv,
    UDiv,
    SRem,
    URem,
    FAdd,
    FSub,
    FMul,
    FDiv,
    FRem,
    And,
    Or,
    Xor,
    Shl,
    LShr,
    AShr,
}

/// Explicit LLVM predicates: signedness and floating-point NaN semantics matter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    Eq,
    Ne,
    SLt,
    SLe,
    SGt,
    SGe,
    ULt,
    ULe,
    UGt,
    UGe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatCondition {
    OEq,
    ONe,
    OLt,
    OLe,
    OGt,
    OGe,
    UEq,
    UNe,
    ULt,
    ULe,
    UGt,
    UGe,
    Ord,
    Uno,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cast {
    Trunc,
    ZExt,
    SExt,
    FPTrunc,
    FPExt,
    FPToUI,
    FPToSI,
    UIToFP,
    SIToFP,
    PtrToInt,
    IntToPtr,
    Bitcast,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DebugEvent {
    Scope(Option<mlc_semantic::parser::out::Span>),
    FunctionExit,
    Variable {
        binding: mlc_semantic::ast::linear::VariableId,
        value: TypedValue,
        address: bool,
        argument: Option<usize>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Instruction {
    Atomic {
        op: mlc_semantic::ast::builtins::AtomicInstruction,
        target: Option<usize>,
        bits: u32,
        pointer: IrValue,
        values: Vec<IrValue>,
    },
    Location {
        span: mlc_semantic::parser::out::Span,
        step_into: bool,
    },
    Debug(DebugEvent),
    Switch {
        value: TypedValue,
        default: String,
        cases: Vec<(IrValue, String)>,
    },
    FunctionAddress {
        func: Box<super::func::LlvmFunc>,
        target: usize,
    },
    IndirectCall {
        func: Box<super::func::LlvmFunc>,
        callee: IrValue,
        target: Option<usize>,
        args: Vec<TypedValue>,
    },
    /// Module resource carried alongside expression code; extracted before rendering a body.
    StringConstant {
        name: String,
        bytes: Vec<u8>,
    },
    MappedCall {
        func: Box<crate::func::LlvmFunc>,
        target: Option<usize>,
        args: Vec<TypedValue>,
    },
    /// Count is an element count, not a byte size. None allocates one element.
    Alloca {
        target: usize,
        ty: LlvmType,
        count: Option<TypedValue>,
        align: Option<usize>,
    },
    Store {
        pointer: IrValue,
        value: TypedValue,
        align: Option<usize>,
    },
    Load {
        target: usize,
        ty: LlvmType,
        pointer: IrValue,
        align: Option<usize>,
    },
    Gep {
        target: usize,
        ty: LlvmType,
        pointer: IrValue,
        indices: Vec<TypedValue>,
        inbounds: bool,
    },
    /// variadic_params contains the fixed signature for a variadic call.
    Call {
        target: Option<usize>,
        func: IrValue,
        return_type: LlvmType,
        args: Vec<TypedValue>,
        variadic_params: Option<Vec<LlvmType>>,
    },
    Operation {
        target: usize,
        op: Operator,
        ty: LlvmType,
        lhs: IrValue,
        rhs: IrValue,
    },
    Compare {
        target: usize,
        condition: Condition,
        ty: LlvmType,
        lhs: IrValue,
        rhs: IrValue,
    },
    FloatCompare {
        target: usize,
        condition: FloatCondition,
        ty: LlvmType,
        lhs: IrValue,
        rhs: IrValue,
    },
    Cast {
        target: usize,
        op: Cast,
        value: TypedValue,
        to: LlvmType,
    },
    Phi {
        target: usize,
        ty: LlvmType,
        incoming: Vec<(IrValue, String)>,
    },
    ExtractValue {
        target: usize,
        aggregate: TypedValue,
        index: usize,
    },
    InsertValue {
        target: usize,
        aggregate: TypedValue,
        value: TypedValue,
        index: usize,
    },
    BasicBlock {
        label: String,
    },
    Branch {
        label: String,
    },
    ConditionalBranch {
        condition: IrValue,
        then_label: String,
        else_label: String,
    },
    Return {
        value: Option<TypedValue>,
    },
    Unreachable,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct InstructionBuffer {
    pub instructions: Vec<Instruction>,
}

impl InstructionBuffer {
    pub fn push(&mut self, instruction: Instruction) {
        self.instructions.push(instruction);
    }

    /// Append without allocating a separate string per instruction.
    pub fn write_to(&self, output: &mut impl Write) -> fmt::Result {
        for instruction in &self.instructions {
            if matches!(
                instruction,
                Instruction::Location { .. } | Instruction::Debug(_)
            ) {
                continue;
            }
            writeln!(output, "{instruction}")?;
        }
        Ok(())
    }

    pub fn write_with_locations(
        &self,
        output: &mut String,
        locations: &mut Vec<(usize, mlc_semantic::parser::out::Span, bool)>,
        debug_events: &mut Vec<(usize, DebugEvent)>,
    ) {
        let mut current = None;
        let mut line = output.lines().count();
        for instruction in &self.instructions {
            if let Instruction::Location { span, step_into } = instruction {
                current = Some((*span, *step_into));
                continue;
            }
            if let Instruction::Debug(event) = instruction {
                debug_events.push((line, event.clone()));
                continue;
            }
            if let Some((span, step_into)) = current {
                if !matches!(instruction, Instruction::BasicBlock { .. }) {
                    locations.push((line, span, step_into));
                }
            }
            let begin = output.len();
            writeln!(output, "{instruction}").expect("String write");
            line += output[begin..]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count();
        }
    }

    pub fn format(&self) -> String {
        let mut output = String::with_capacity(self.instructions.len().saturating_mul(64));
        self.write_to(&mut output)
            .expect("writing to String cannot fail");
        output
    }
}
