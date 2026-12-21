use super::{Config, TypeIndex, linear::ConstantData, symbols::Resolution};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, Spanned, TempGenericParam, TempType};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstParam {
    pub name: String,
    pub ty: Spanned<TempType>,
}

pub(crate) type ConstArguments = HashMap<String, (TypeIndex, ConstantData)>;

pub(crate) fn split(
    config: &mut Config,
    params: Vec<TempGenericParam>,
    symbols: &dyn Resolution,
) -> (Vec<TempGenericParam>, Vec<ConstParam>) {
    let mut seen = HashSet::new();
    let mut types = Vec::new();
    let mut constants = Vec::new();
    let count = params.len();
    for (i, param) in params.into_iter().enumerate() {
        if i + 1 < count
            && let Some((path, span)) = &param.constraint
            && super::dispatch::builtin(config, path, symbols)
                == Some(super::builtins::Builtin::Types)
        {
            invalid(
                config,
                "std::meta::Types must be the final generic parameter",
                *span,
            );
            break;
        }
        if !seen.insert(param.name.clone()) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::DuplicateVariable { name: param.name }),
                param.name_span,
            );
            break;
        }
        if let Some(ty) = param.const_type {
            constants.push(ConstParam {
                name: param.name,
                ty,
            });
        } else {
            types.push(param);
        }
    }
    (types, constants)
}

pub(crate) fn with_arguments<R>(
    config: &mut Config,
    args: ConstArguments,
    work: impl FnOnce(&mut Config) -> R,
) -> R {
    let previous = std::mem::replace(&mut config.const_arguments, args);
    let result = work(config);
    config.const_arguments = previous;
    result
}

pub(crate) fn key(param: &ConstParam, args: &ConstArguments, symbols: &dyn Resolution) -> String {
    fn encode(value: &ConstantData, symbols: &dyn Resolution, out: &mut String) {
        use std::fmt::Write;
        match value {
            ConstantData::Scalar(value) => {
                write!(out, "s{:?}:{:?}", value.ty.format(symbols), value.value).unwrap()
            }
            ConstantData::String(text) => write!(out, "t{text:?}").unwrap(),
            ConstantData::StringPointer(text) => write!(out, "p{text:?}").unwrap(),
            ConstantData::Array { ty, values } | ConstantData::Unit { ty, values } => {
                write!(out, "a{:?}[", ty.format(symbols)).unwrap();
                for value in values {
                    encode(value, symbols, out);
                    out.push(';');
                }
                out.push(']');
            }
        }
    }
    let (ty, data) = &args[&param.name];
    let mut serialized = ty.format(symbols);
    encode(data, symbols, &mut serialized);
    format!("const#{}", blake3::hash(serialized.as_bytes()).to_hex())
}

pub(crate) fn invalid(config: &mut Config, reason: &str, span: Span) {
    config.submit_error(
        CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
            reason: reason.into(),
        }),
        span,
    );
}
