use std::collections::HashSet;

use mlc_syntax::lexer::Span;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Warning {
    IgnoredReturnValue { ty: String },
    UnusedVariable { name: String },
    UnnecessaryVarParameter { name: String },
    UnnecessaryVar { name: String },
    UnnecessaryMutBorrow { name: String },
    PossiblyUnnecessaryMutParameter { name: String },
    AttributeNotFound,
    ArrayInitializerZeroFilled { supplied: usize, length: usize },
}

impl std::fmt::Display for Warning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IgnoredReturnValue { ty } => write!(f, "Return value of type `{ty}` is ignored"),
            Self::UnusedVariable { name } => write!(f, "Variable `{name}` is never used"),
            Self::UnnecessaryVarParameter { name } => write!(
                f,
                "Parameter `{name}` does not need to be mutable. Remove `var`"
            ),
            Self::UnnecessaryVar { name } => write!(
                f,
                "Variable `{name}` does not need to be mutable. Use `val` instead of `var`"
            ),
            Self::UnnecessaryMutBorrow { name } => write!(
                f,
                "Reference `{name}` is only read. Use `@` instead of `@mut` and a shared reference type"
            ),
            Self::PossiblyUnnecessaryMutParameter { name } if name == "self" => write!(
                f,
                "This method may only need `$self` instead of `$mut self`. Check the required signature"
            ),
            Self::PossiblyUnnecessaryMutParameter { name } => write!(
                f,
                "Parameter `{name}` may not need `$mut`. Check the required signature before using `$`"
            ),
            Self::AttributeNotFound => write!(f, "Unknown attribute"),
            Self::ArrayInitializerZeroFilled { supplied, length } => write!(
                f,
                "Array initializer supplies {supplied} of {length} elements. Remaining elements use zero for ordinary fields and the declared null value for resources"
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WarningInfo {
    pub warning: Warning,
    pub span: Span,
}

impl WarningInfo {
    pub fn new(warning: Warning, span: Span) -> Self {
        Self {
            warning: warning,
            span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarningHandle {
    pub file: String,
    pub warnings: HashSet<WarningInfo>,
}

impl WarningHandle {
    pub fn new(file: String) -> Self {
        Self {
            file,
            warnings: HashSet::new(),
        }
    }

    pub fn submit_warning(&mut self, warning: Warning, span: Span) {
        self.warnings.insert(WarningInfo::new(warning, span));
    }
}
