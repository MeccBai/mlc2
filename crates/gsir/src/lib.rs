//! Generic bodies bind lexical slots and control flow once. Expressions
//! whose types depend on specialization retain their symbolic structure.
//! No target-specific symbols or concrete variable IDs live in the program.

use mlc_syntax::{
    operators::Operator,
    parser::{
        Scope,
        out::{Span, Spanned, TempForBinding, TempType},
    },
};
mod bind;
mod expression;

pub use expression::{Callee, EnvBinding, Expr, Operand, Pattern, Variable, members_argument};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    Branch,
    Loop,
    Anonymous,
}

/// Type-directed statements keep syntax only for their type
/// inputs. Every lexical body is already bound, including match arms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Declare {
        slot: usize,
        variable: Box<Variable>,
    },
    Return(Option<Operand>),
    Evaluate(Operand),
    Tail(Operand),
    Assign {
        target: Box<Operand>,
        op: Option<Operator>,
        value: Operand,
    },
    Yield(Operand),
    Break,
    Continue,
    For {
        slot: usize,
        binding: Spanned<String>,
        mode: TempForBinding,
        iterator: Operand,
        body: Block,
    },
    Match {
        value: Operand,
        branches: Vec<(Pattern, Block)>,
    },
    VariantMatch {
        kind: mlc_syntax::parser::out::TempVariantBinding,
        slot: usize,
        binding: Spanned<String>,
        value: Operand,
        branches: Vec<(Option<Spanned<TempType>>, Block)>,
    },
    Environment {
        bindings: Vec<EnvBinding>,
        body: Block,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Instruction {
    Emit(Operation),
    Branch {
        condition: Operand,
        yes: Block,
        no: Option<Block>,
    },
    Loop {
        condition: Operand,
        body: Block,
    },
    Scope(Block),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block(Vec<Spanned<Instruction>>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Body {
    parameters: usize,
    slots: Vec<String>,
    block: Block,
}

/// Interpret both arms in lexical order, without running the user program.
/// A failed operation has already emitted a diagnostic. Independent statements
/// are still visited, but the partial result is never published.
pub trait Target {
    type Condition;
    type Statement;

    fn emit(&mut self, operation: &Operation, span: Span) -> Option<Self::Statement>;
    fn condition(&mut self, value: &Operand) -> Option<Self::Condition>;
    fn enter(&mut self, region: Region);
    fn leave(&mut self);
    fn branch(
        &mut self,
        condition: Self::Condition,
        yes: Vec<Self::Statement>,
        no: Option<Vec<Self::Statement>>,
    ) -> Self::Statement;
    fn while_loop(
        &mut self,
        condition: Self::Condition,
        body: Vec<Self::Statement>,
    ) -> Self::Statement;
    fn anonymous(&mut self, body: Vec<Self::Statement>) -> Self::Statement;
    fn position(&mut self, _span: Span) -> Option<Self::Statement> {
        None
    }
}

impl Body {
    pub fn parameters(&self) -> &[String] {
        &self.slots[..self.parameters]
    }

    pub fn slots(&self) -> usize {
        self.slots.len()
    }

    pub fn slot_names(&self) -> &[String] {
        &self.slots
    }

    pub fn tail(&self) -> Option<Span> {
        self.block.0.last().map(|(_, span)| *span)
    }

    pub fn interpret<T: Target>(&self, target: &mut T) -> Option<Vec<T::Statement>> {
        self.block.interpret(target)
    }
}

impl Block {
    pub fn instructions(&self) -> &[Spanned<Instruction>] {
        &self.0
    }
    fn mark_tail(&mut self) {
        if let Some((mut i, span)) = self.0.pop() {
            if let Instruction::Emit(Operation::Tail(value)) = i {
                i = Instruction::Emit(Operation::Yield(value));
            } else {
                i.mark_value()
            }
            self.0.push((i, span));
        }
    }
    fn nested<T: Target>(&self, target: &mut T, region: Region) -> Option<Vec<T::Statement>> {
        target.enter(region);
        let body = self.interpret(target);
        target.leave();
        body
    }

    pub fn interpret<T: Target>(&self, target: &mut T) -> Option<Vec<T::Statement>> {
        let mut statements = Vec::with_capacity(self.0.len());
        let mut failed = false;
        for (instruction, span) in &self.0 {
            if let Some(position) = target.position(*span) {
                statements.push(position);
            }
            match instruction.interpret(target, *span) {
                Some(stmt) => statements.push(stmt),
                None => failed = true,
            }
        }
        (!failed).then_some(statements)
    }
}

impl Instruction {
    // Only the final position of a value-producing arm supplies its result.
    fn mark_value(&mut self) {
        match self {
            Self::Scope(b) => b.mark_tail(),
            Self::Branch { yes, no, .. } => {
                yes.mark_tail();
                if let Some(b) = no {
                    b.mark_tail()
                }
            }
            Self::Emit(Operation::Match { branches, .. }) => {
                for (_, b) in branches {
                    b.mark_tail()
                }
            }
            Self::Emit(Operation::VariantMatch { branches, .. }) => {
                for (_, b) in branches {
                    b.mark_tail()
                }
            }
            _ => {}
        }
    }
    pub fn interpret<T: Target>(&self, target: &mut T, span: Span) -> Option<T::Statement> {
        match self {
            Self::Emit(op) => target.emit(op, span),
            Self::Branch { condition, yes, no } => {
                let test = target.condition(condition)?;
                let yes = yes.nested(target, Region::Branch)?;
                let no = match no {
                    Some(block) => Some(block.nested(target, Region::Branch)?),
                    None => None,
                };
                Some(target.branch(test, yes, no))
            }
            Self::Loop { condition, body } => {
                let test = target.condition(condition)?;
                let body = body.nested(target, Region::Loop)?;
                Some(target.while_loop(test, body))
            }
            Self::Scope(block) => {
                let body = block.nested(target, Region::Anonymous)?;
                Some(target.anonymous(body))
            }
        }
    }
}

pub mod aliases;
pub mod capability;
pub mod constraints;
pub mod evaluate;
pub mod flow;
pub mod interface;
pub mod predicate;
pub mod proof;
pub mod scopes;
pub mod solver;
pub mod specialize;
pub mod verify;
