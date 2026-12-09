#![allow(unused)]
//! Semantic analysis and package symbol ownership. No LLVM dependency.
pub mod ast;
pub(crate) use mlc_diagnostic as diagnostic;
pub mod infer;
pub mod visibility;
pub use mlc_syntax::{lexer, parser};

pub mod constant_eval;
