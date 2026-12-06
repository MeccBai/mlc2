use crate::ast::symbols::Resolution;
pub mod cosnt_fold;
pub mod creator;
mod location;
mod numeric_initialization;
pub mod operators;
mod range_check;
use crate::parser::out;

use std::rc::Rc;

use crate::ast::{
    FuncIndex, TypeIndex,
    arena::{InterfaceIndex, get_ident},
    config::Config,
    statement::Variable,
    symbols::{EnumBool, SymbolTable},
    types::CompileType::{self, List},
    types::ListType,
    types::ValueType,
    types::base_type::DataType,
};

use crate::diagnostic::ice::ice;
use crate::parser::out::TempLiteralKind;

use operators::Operator;

#[derive(Debug, Clone)]
pub enum CompAtom {
    Poison(crate::parser::out::Span),
    VarValueA(Rc<Variable>, crate::parser::out::Span),
    CompositeA(Composite, crate::parser::out::Span),
    FuncCallA(FuncCall, crate::parser::out::Span),
    ConstValueA(ConstValue, crate::parser::out::Span),
    UnaryExprA(UnaryExpr, crate::parser::out::Span),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Composite {
    pub members: Vec<CompAtom>,
    pub operators: Vec<Operator>,
}

/// Evaluation order for a checked composite. Operand indices refer to its member list.
pub enum InfixStep<'a> {
    Operand(usize),
    BeforeRight(&'a Operator),
    Apply(&'a Operator),
}

impl Composite {
    pub(crate) fn root_operator(&self) -> Option<&Operator> {
        self.operators.iter().rev().min_by_key(|op| op.precedence())
    }

    pub fn infix_steps(&self) -> Vec<InfixStep<'_>> {
        infix_steps(&self.operators)
    }
}

pub(super) fn infix_steps(operators: &[Operator]) -> Vec<InfixStep<'_>> {
    let mut steps = Vec::with_capacity(1 + operators.len() * 3);
    let mut pending: Vec<&Operator> = Vec::new();
    steps.push(InfixStep::Operand(0));
    for (index, op) in operators.iter().enumerate() {
        while pending
            .last()
            .is_some_and(|left| left.precedence() >= op.precedence())
        {
            steps.push(InfixStep::Apply(pending.pop().unwrap()));
        }
        steps.push(InfixStep::BeforeRight(op));
        steps.push(InfixStep::Operand(index + 1));
        pending.push(op);
    }
    steps.extend(pending.into_iter().rev().map(InfixStep::Apply));
    steps
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitialList {
    List {
        onwer: Option<TypeIndex>,
        values: Vec<Expression>,
    },
    Array {
        ty: TypeIndex,
        values: Vec<Expression>,
    },
    //BaseArray {
    //    ty: TypeIndex,
    //    values: Vec<Expression>,
    //},
    String {
        value: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncCall {
    pub pipeline: bool,
    pub callee: Option<Box<Expression>>,
    pub func: EnumBool<InterfaceIndex, FuncIndex>,
    pub args: Vec<Expression>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumValue {
    pub enum_type: TypeIndex,
    pub value: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstValue {
    pub value: String,
    pub ty: TypeIndex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    Member {
        base: Box<CompAtom>,
        indirect: bool,
        name: String,
        field: usize,
        projection: Projection,
    },
    Index {
        base: Box<Expression>,
        index: Box<Expression>,
        projection: Projection,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Projection {
    pub owner: TypeIndex,
    pub ty: TypeIndex,
    pub through_ref: bool,
    pub writable: bool,
}

impl ConstValue {
    pub fn null() -> Self {
        ConstValue {
            value: String::new(),
            ty: TypeIndex::empty(),
        }
    }

    pub fn new(value: (TempLiteralKind, String), symbols: &dyn Resolution) -> Self {
        let (kind, text) = value;

        let ty = match kind {
            TempLiteralKind::Integer => symbols.get_base(DataType::Integer, 32, true),
            TempLiteralKind::Float => symbols.get_base(DataType::Float, 64, true),
            TempLiteralKind::String => ice(
                "String literal type cannot be a base type, it must be a reference to a string type!",
            ),
            TempLiteralKind::Boolean => symbols.get_base(DataType::Boolean, 8, false),
            TempLiteralKind::Null => TypeIndex::empty(),
        };

        ConstValue { value: text, ty }
    }
}

impl InitialList {
    pub fn empty() -> Self {
        Self::Array {
            ty: TypeIndex::empty(),
            values: Vec::new(),
        }
    }

    pub fn from_string(text: String) -> Self {
        Self::String { value: text }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnaryExpr {
    Function {
        function: FuncIndex,
        ty: TypeIndex,
    },
    Operator {
        op: Operator,
        value: Box<CompAtom>,
        inferred: crate::infer::Inferred,
    },
    Access(Access),
}

#[derive(Debug, Clone)]
pub enum Expression {
    Poison(out::Span),
    VarValueE(Rc<Variable>, out::Span),
    InitListE(InitialList, out::Span),
    CompositeE(Composite, out::Span),
    FuncCallE(FuncCall, out::Span),
    ConstValueE(ConstValue, out::Span),
    UnaryExprE(UnaryExpr, out::Span),
}

impl CompAtom {
    pub fn from_expr(expr: Expression) -> Self {
        let span = expr.span();
        match expr {
            Expression::Poison(..) => CompAtom::Poison(span),
            Expression::CompositeE(composite, ..) => CompAtom::CompositeA(composite, span),
            Expression::FuncCallE(func_call, ..) => CompAtom::FuncCallA(func_call, span),
            Expression::ConstValueE(const_value, ..) => CompAtom::ConstValueA(const_value, span),
            Expression::VarValueE(var, ..) => CompAtom::VarValueA(var, span),
            Expression::UnaryExprE(unary, ..) => CompAtom::UnaryExprA(unary, span),
            Expression::InitListE(_, ..) => ice("InitialList cannot be computed."),
        }
    }

    pub fn to_expression(self) -> Expression {
        let span = self.span();
        match self {
            CompAtom::Poison(..) => Expression::Poison(span),
            CompAtom::CompositeA(composite, ..) => Expression::CompositeE(composite, span),
            CompAtom::FuncCallA(func_call, ..) => Expression::FuncCallE(func_call, span),
            CompAtom::ConstValueA(const_value, ..) => Expression::ConstValueE(const_value, span),
            CompAtom::VarValueA(var, ..) => Expression::VarValueE(var, span),
            CompAtom::UnaryExprA(unary, ..) => Expression::UnaryExprE(unary, span),
        }
    }

    pub fn type_inference(&self, config: &mut Config, symbols: &mut dyn Resolution) -> TypeIndex {
        crate::TypeInfer::new(config, symbols).atom_type(self)
    }

    pub fn is_condition(&self, config: &mut Config, symbols: &mut dyn Resolution) -> bool {
        let boolean = symbols.get_base(DataType::Boolean, 8, true);
        if self
            .clone()
            .to_expression()
            .contextual_todo(boolean, symbols)
        {
            return true;
        }
        self.clone().to_expression().is_condition(config, symbols)
    }

    pub fn is_left_value(&self, config: &mut Config, symbols: &mut dyn Resolution) -> bool {
        crate::TypeInfer::new(config, symbols).atom_assignable(self)
    }

    pub fn is_const(&self, symbols: &dyn Resolution) -> bool {
        crate::TypeInfer::atom_is_constant(self, symbols)
    }
}

impl Expression {
    pub fn is_poisoned(&self) -> bool {
        matches!(self, Self::Poison(..))
    }

    pub fn type_inference(&self, config: &mut Config, symbols: &mut dyn Resolution) -> TypeIndex {
        crate::TypeInfer::new(config, symbols).type_of(self)
    }

    pub fn is_null(&self) -> bool {
        match self {
            Expression::ConstValueE(const_value, ..) => const_value.ty.is_empty(),
            _ => false,
        }
    }

    pub fn type_check(
        &self,
        target: &TypeIndex,
        config: &mut Config,
        symbols: &mut dyn Resolution,
    ) -> bool {
        crate::TypeInfer::new(config, symbols).compatible(self, *target)
    }

    pub fn is_condition(&self, config: &mut Config, symbols: &mut dyn Resolution) -> bool {
        let boolean = symbols.get_base(DataType::Boolean, 8, true);
        if self.contextual_todo(boolean, symbols) {
            return true;
        }
        let ty = self.type_inference(config, symbols);
        if ty.is_empty() {
            return false;
        }
        ty.type_check(false, &boolean, symbols)
    }

    pub fn assignable(&self, config: &mut Config, symbols: &mut dyn Resolution) -> bool {
        crate::TypeInfer::new(config, symbols).assignable(self)
    }

    pub fn is_const(&self, symbols: &dyn Resolution) -> bool {
        crate::TypeInfer::is_constant(self, symbols)
    }

    pub fn ref_calculate_check(&self) -> bool {
        true
    }
}

impl Composite {
    pub(crate) fn type_inference(
        &self,
        config: &mut Config,
        symbols: &mut dyn Resolution,
    ) -> TypeIndex {
        crate::TypeInfer::new(config, symbols).composite_type(self)
    }
}

impl FuncCall {
    pub(crate) fn type_inference(&self, symbols: &dyn Resolution) -> TypeIndex {
        crate::TypeInfer::call_result(self, symbols)
    }
}

impl UnaryExpr {
    pub(crate) fn checked_operator(
        op: Operator,
        value: CompAtom,
        operand: TypeIndex,
        symbols: &mut dyn Resolution,
    ) -> Self {
        use crate::infer::ValueCategory;
        let mut category = ValueCategory::Value;
        let ty = match op {
            Operator::EnumValue => match symbols.get_type(operand).unqualified() {
                CompileType::Enum(value) => value.underlying,
                _ => unreachable!("enum value requires an enum"),
            },
            Operator::BitPattern => {
                let CompileType::Base(base) = symbols.get_type(operand).unqualified() else {
                    unreachable!("bit pattern requires a base type")
                };
                if base.data_type() == DataType::Boolean {
                    operand.with_immutability(false, symbols)
                } else {
                    symbols.get_base(DataType::Integer, base.bits(), false)
                }
            }
            Operator::AddressOf => operand.make_ref(symbols, false),
            Operator::MutOf => operand.make_ref(symbols, true),
            Operator::Dereference => {
                let CompileType::Ref(reference) = symbols.get_type(operand).unqualified() else {
                    unreachable!("checked dereference requires a reference");
                };
                category = ValueCategory::Place {
                    mutable: reference.mut_base,
                };
                operand.deref(symbols).expect("checked reference base")
            }
            _ => operand,
        };
        Self::Operator {
            op,
            value: Box::new(value),
            inferred: crate::infer::Inferred { ty, category },
        }
    }
    pub(crate) fn type_inference(
        &self,
        config: &mut Config,
        symbols: &mut dyn Resolution,
    ) -> TypeIndex {
        crate::TypeInfer::new(config, symbols).unary_type(self)
    }

    pub(crate) fn is_left_value(&self, config: &mut Config, symbols: &mut dyn Resolution) -> bool {
        crate::TypeInfer::new(config, symbols).unary_assignable(self)
    }

    pub(crate) fn is_const(&self, symbols: &dyn Resolution) -> bool {
        crate::TypeInfer::unary_is_constant(self, symbols)
    }
}

impl Access {
    pub fn projection(&self) -> Projection {
        match self {
            Self::Member { projection, .. } | Self::Index { projection, .. } => *projection,
        }
    }
    pub(crate) fn type_inference(
        &self,
        config: &mut Config,
        symbols: &mut dyn Resolution,
    ) -> TypeIndex {
        crate::TypeInfer::new(config, symbols).access_type(self)
    }

    pub(crate) fn is_left_value(&self, config: &mut Config, symbols: &mut dyn Resolution) -> bool {
        crate::TypeInfer::new(config, symbols).access_assignable(self)
    }

    pub(crate) fn is_const(&self, symbols: &dyn Resolution) -> bool {
        crate::TypeInfer::access_is_constant(self, symbols)
    }
}
