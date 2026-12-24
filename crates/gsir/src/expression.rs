//! Expression operands refer to lexical slots or to symbols resolved in the
//! definition context. Type annotations remain inputs to the shared type resolver.
use super::{Block, Instruction, Operator, Span, Spanned, TempType};
use mlc_syntax::{
    language::ValueType,
    parser::out::{TempLiteralKind, TempPath},
};

pub type Operand = Spanned<Expr>;

/// Expression-list expansion has a single source shape, shared by the
/// definition checker and the syntax and GSIR instantiation paths.
pub fn members_argument<'a>(
    path: &TempPath,
    types: &'a [Spanned<TempType>],
    arity: usize,
) -> Option<&'a Spanned<TempType>> {
    match types {
        [ty] if path.segments == ["std", "meta", "members_of"] && arity == 0 => Some(ty),
        _ => None,
    }
}

impl Expr {
    pub fn spread_source(&self) -> Option<&Spanned<TempType>> {
        match self {
            Expr::Call {
                callee: Callee::GenericPath { path, args: types },
                args,
            } => members_argument(path, types, args.len()),
            _ => None,
        }
    }
}

impl Block {
    pub fn spread_value(&self) -> Option<&Operand> {
        match self.instructions() {
            [(Instruction::Emit(super::Operation::Yield(value)), _)] => Some(value),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    pub attributes: Vec<String>,
    pub exported: bool,
    pub name: String,
    pub name_span: Span,
    pub ty: Option<Spanned<TempType>>,
    pub initializer: Operand,
    pub value_type: ValueType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvBinding {
    pub name: String,
    pub name_span: Span,
    pub value: Operand,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pattern {
    Default,
    Expression(Operand),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Callee {
    Named(Spanned<TempPath>),
    Expr(Box<Operand>),
    Associated {
        owner: Spanned<TempType>,
        name: String,
    },
    /// Generated macro helper. The trailing heterogeneous argument types are inferred.
    PartialPath {
        path: TempPath,
        args: Vec<Spanned<TempType>>,
    },
    GenericPath {
        path: TempPath,
        args: Vec<Spanned<TempType>>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    Read(usize),
    Spread {
        slot: usize,
        binding: Spanned<String>,
        sequence: Box<Operand>,
        body: Block,
    },
    Control(Box<Instruction>),
    MacroLiteral {
        target: Box<Spanned<TempType>>,
        literal: Box<Operand>,
        check_only: bool,
    },
    MacroRequire {
        value: Box<Operand>,
        requirement: TempPath,
        allow_reference: bool,
    },
    MacroAutoCall {
        value: Box<Operand>,
        method: String,
        argument_owner: Option<usize>,
    },
    MacroContain {
        left: TempPath,
        right: TempPath,
    },
    MacroCall {
        generics: Vec<Spanned<TempType>>,
        path: TempPath,
        args: Vec<Operand>,
    },
    Literal {
        kind: TempLiteralKind,
        text: String,
    },
    Path(TempPath),
    Group(Box<Operand>),
    Unary {
        op: Operator,
        value: Box<Operand>,
    },
    Binary {
        operands: Vec<Operand>,
        operators: Vec<Operator>,
    },
    Call {
        callee: Callee,
        args: Vec<Operand>,
    },
    Member {
        generics: Vec<Spanned<TempType>>,
        base: Box<Operand>,
        indirect: bool,
        name: String,
        name_span: Span,
    },
    Init {
        target: Option<Spanned<TempType>>,
        values: Vec<Operand>,
    },
    Array(Vec<Operand>),
    MacroMember {
        base: Box<Operand>,
        indirect: bool,
        binding: Box<Operand>,
    },
}
