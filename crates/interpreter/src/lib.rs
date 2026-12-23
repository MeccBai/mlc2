//! Bounded execution of checked ELIR with constant inputs.
use mlc_semantic::ast::{
    AbstractSyntaxTree, Function, TypeIndex,
    attribute::FuncAttribute,
    linear::{Callable, Callee, ConstantData, Expr, LinearBody},
    operand::ConstValue,
    symbols::PackageSymbolTable,
    types::base_type::DataType,
};

mod context;
mod instruction;
mod numeric;

use context::Execution;

const STEP_LIMIT: usize = 100_000;
const CALL_LIMIT: usize = 64;

pub struct Interpreter<'a> {
    module: Option<&'a AbstractSyntaxTree>,
    file: mlc_semantic::ast::config::FileId,
    symbols: &'a PackageSymbolTable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    ExternalCall,
    BudgetExceeded,
    Invalid(&'static str),
    Undefined(&'static str),
    Unsupported(&'static str),
    Aborted(String),
}

impl std::fmt::Display for EvalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ExternalCall => {
                f.write_str("interpreter calls must target this module or a builtin")
            }
            Self::BudgetExceeded => f.write_str("interpreter execution budget exceeded"),
            Self::Invalid(message) => write!(f, "invalid ELIR execution: {message}"),
            Self::Undefined(message) => write!(f, "undefined ELIR execution: {message}"),
            Self::Unsupported(message) => write!(f, "unsupported ELIR execution: {message}"),
            Self::Aborted(message) => write!(f, "ELIR execution aborted: {message}"),
        }
    }
}

impl std::error::Error for EvalError {}

impl<'a> Interpreter<'a> {
    pub fn new(module: &'a AbstractSyntaxTree, symbols: &'a PackageSymbolTable) -> Self {
        Self {
            module: Some(module),
            file: module.config.file_id(),
            symbols,
        }
    }

    /// Evaluate standalone expressions without access to any callable bodies.
    pub fn for_constants(
        file: mlc_semantic::ast::config::FileId,
        symbols: &'a PackageSymbolTable,
    ) -> Self {
        Self {
            module: None,
            file,
            symbols,
        }
    }

    /// Execute a function in this interpreter's module with constant arguments.
    pub fn execute(
        &self,
        function: &Function,
        args: &[ConstantData],
    ) -> Result<Option<ConstantData>, EvalError> {
        let callee = match function {
            Function::Func(function) => Callee::Function(function.symbol),
            Function::Interface(function) => Callee::Interface(function.symbol),
        };
        Execution::new(self)
            .execute(&callee, args)?
            .map(Value::constant)
            .transpose()
    }

    /// Evaluate the expression with an empty local environment. References to
    /// runtime locals or mutable globals cannot produce a folded value.
    pub fn fold(&self, body: &LinearBody, expression: Expr) -> Result<ConstantData, EvalError> {
        Execution::new(self).fold(body, expression)?.constant()
    }

    fn base(&self, data: DataType, bits: usize, signed: bool) -> TypeIndex {
        self.symbols
            .file(self.file)
            .expect("analyzed module")
            .get_base(data, bits, signed)
    }

    fn function(&self, callee: &Callee) -> Result<CallFrame<'_>, EvalError> {
        let target = Callable::from_call(callee)
            .filter(|target| target.file() == self.file)
            .ok_or(EvalError::ExternalCall)?;
        let body = self
            .module
            .ok_or(EvalError::ExternalCall)?
            .body
            .iter()
            .find(|function| Callable::of(function) == target)
            .ok_or(EvalError::ExternalCall)?;
        let (params, receiver, returns, attributes) = match body {
            Function::Func(function) => {
                let symbol = self.symbols.get_function(function.symbol, false);
                (&symbol.params, None, symbol.ret_type, &symbol.attributes)
            }
            Function::Interface(function) => {
                let symbol = self.symbols.get_interface(function.symbol, false);
                (
                    &symbol.params,
                    symbol.receiver_type,
                    symbol.ret_type,
                    &symbol.attributes,
                )
            }
        };
        if attributes.iter().any(FuncAttribute::uses_c_abi)
            || attributes
                .iter()
                .any(|attr| matches!(attr, FuncAttribute::Interrupt(_)))
            || params.iter().any(|(_, name)| name == "...")
        {
            return Err(EvalError::ExternalCall);
        }
        let elir = body
            .elir()
            .map_err(|_| EvalError::Invalid("function has no ELIR"))?;
        Ok(CallFrame {
            elir,
            params,
            receiver,
            returns,
        })
    }
}

struct CallFrame<'a> {
    elir: &'a LinearBody,
    params: &'a [(TypeIndex, String)],
    receiver: Option<TypeIndex>,
    returns: Option<TypeIndex>,
}

#[derive(Clone)]
enum Value {
    Scalar(ConstValue),
    String(String),
    StringPointer(String),
    Aggregate {
        ty: TypeIndex,
        structure: bool,
        values: Vec<Value>,
    },
    Variant {
        tag: i128,
        payload: Box<Value>,
    },
    Wide(i128),
    Reference(Place),
    Void,
    Moved,
}

#[derive(Clone)]
struct Place {
    slot: usize,
    path: Vec<usize>,
}

impl Place {
    fn project(mut self, index: usize) -> Self {
        self.path.push(index);
        self
    }
}

impl Value {
    fn scalar(ty: TypeIndex, value: String) -> Self {
        Self::Scalar(ConstValue { ty, value })
    }

    fn scalar_value(self) -> Result<ConstValue, EvalError> {
        match self {
            Self::Scalar(value) if !value.ty.is_empty() => Ok(value),
            _ => Err(EvalError::Invalid("expected a scalar value")),
        }
    }

    fn reference(self) -> Result<Place, EvalError> {
        match self {
            Self::Reference(place) => Ok(place),
            _ => Err(EvalError::Undefined("expected a live reference")),
        }
    }

    fn constant(self) -> Result<ConstantData, EvalError> {
        Ok(match self {
            Self::Scalar(value) => ConstantData::Scalar(value),
            Self::String(value) => ConstantData::String(value),
            Self::StringPointer(value) => ConstantData::StringPointer(value),
            Self::Aggregate {
                ty,
                structure,
                values,
            } => {
                let values = values
                    .into_iter()
                    .map(Self::constant)
                    .collect::<Result<_, _>>()?;
                if structure {
                    ConstantData::Unit { ty, values }
                } else {
                    ConstantData::Array { ty, values }
                }
            }
            _ => {
                return Err(EvalError::Unsupported(
                    "result cannot be represented as a constant",
                ));
            }
        })
    }
}

impl From<ConstantData> for Value {
    fn from(value: ConstantData) -> Self {
        match value {
            ConstantData::Scalar(value) => Self::Scalar(value),
            ConstantData::String(value) => Self::String(value),
            ConstantData::StringPointer(value) => Self::StringPointer(value),
            ConstantData::Array { ty, values } => Self::Aggregate {
                ty,
                structure: false,
                values: values.into_iter().map(Self::from).collect(),
            },
            ConstantData::Unit { ty, values } => Self::Aggregate {
                ty,
                structure: true,
                values: values.into_iter().map(Self::from).collect(),
            },
        }
    }
}

#[cfg(test)]
mod tests;
