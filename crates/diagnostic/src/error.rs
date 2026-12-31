use mlc_syntax::lexer::TokenError;
use mlc_syntax::parser::ParseError;
use mlc_syntax::parser::out::Span;
use std::collections::HashSet;

use std::ops::Range;
mod messages;
mod render;
pub(crate) use render::note;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ConstraintError {
    ConflictingRequirements { reason: String },
    CyclicRequirements { name: String },
    InvalidRequirement,
    InvalidArgument,
    NoRequirements,
    NoArgument,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CompileError {
    Resolve(ResolveError),
    IllegalUse(IllegalUseError),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ResolveError {
    UnknownUsingTarget { name: String },
    UnknownEnum { name: String },
    NotAnEnum { name: String },
    UnknownEnumVariant { owner: String, variant: String },
    UnknownType,
    UnknownGeneric,
    UnknownConstraint,
    LegacyConstraint,
    MissingType,
    UnknownVariable,
    UnknownFunction,
    UnknownInterface,
    ReferenceMethod { name: String },
    Constraint(ConstraintError),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IllegalUseError {
    InvalidOperator {
        reason: String,
    },
    DivisionByZero,
    MacroDiagnostic {
        message: String,
    },
    ConstantEvaluation {
        reason: String,
    },
    ControlValue {
        reason: String,
    },
    BooleanMatch,
    NonConstantMatchCase,
    MissingDefaultBranch,
    NonExhaustiveEnumMatch {
        missing: String,
    },
    ResourceRequiresOwner,
    ResourceInferenceRequiresInitializer,
    UnsupportedResourceOperation,
    ResourceAggregateUnsupported,
    EnumValueRequiresPrefix,
    InvalidStringLiteral,
    ResourceReferenceSource,
    ResourceFfiDenied,
    ExpectedForeignResult,
    InvalidDispatch {
        reason: String,
    },
    InvalidBuiltinArgument {
        name: String,
    },
    IntegerConstantOutOfRange {
        value: String,
        target: String,
    },
    NumericConstantLoss {
        target: String,
    },
    ArrayInitializerRequiresBrackets,
    CAbi(CAbiError),
    InterruptExport,
    InterruptCall,
    InvalidExportTable,
    DuplicateFileId,
    DuplicateSymbol {
        name: String,
    },
    CyclicUsing,
    UnsupportedUsingTarget,
    ReservedDeconstruct,
    RecursiveUnitLayout,
    OwnedReceiverThroughReference,
    InvalidUnion {
        reason: String,
    },
    InvalidFunctionPointerOperation,
    InvalidStringOperation,
    FunctionPointerRequiresInitializer,
    DuplicateVariable {
        name: String,
    },
    InvalidSelfBinding,
    TypeUsedAsValue,
    UnsupportedSymbolValue,
    InvalidResource {
        reason: String,
    },
    UnsafeRequired {
        operation: String,
    },
    SymbolNotCallable,
    EnvironmentOwnsResource,
    InvalidAtomic,
    AtomicOrderConstant,
    InvalidAtomicOrder,
    InvalidFailureOrder,
    InvalidUnlock,
    AsyncStorage,
    ThreadLocalValue {
        name: String,
    },
    MutableGlobal,
    ExportGlobalVal,
    GlobalValDependency,
    ImpureInitializer {
        name: String,
    },
    GlobalReference,
    NestedEnvironment,
    EnvironmentArguments,
    MissingEnvironment {
        name: String,
    },
    EnvironmentTypeMismatch {
        name: String,
        expected: String,
        found: String,
    },
    GenericCountMismatch,
    Capability {
        reason: String,
    },
    GenericInferenceMissing {
        name: String,
    },
    GenericInferenceConflict {
        name: String,
        expected: String,
        found: String,
    },
    NonGenericInstantiation,
    PrivateInstantiation,
    PrivateTypeInExport {
        name: String,
    },
    MemberAccessViolation,
    PrivateUnitInitializer {
        unit: String,
        member: String,
    },
    InvalidIndexAccess,
    ArrayIndexOutOfBounds {
        index: i128,
        length: usize,
    },
    InvalidDereference,
    UnsupportedGenericCall,
    MacroExpansionRequired,
    MacroConstraint {
        field: String,
        ty: String,
        requirement: String,
        reason: String,
        expansion: String,
    },
    IllegalVisibility,
    CannotInferType,
    VariableMustBeInitialized,
    NonConstantInitializer,
    ExpressionMustConditional,
    ReferenceCannotBeCalculated,
    InvalidAssignment,
    LoopControlOutsideLoop,
    ReturnOutsideFunction,
    ReturnValueRequired,
    TailReturnRequired,
    UnexpectedReturnValue,
    InvalidIterator {
        requirement: &'static str,
        reason: String,
    },
    DuplicateDefaultBranch,
    ArgumentCountMismatch,
    CallableArity {
        expected: usize,
        found: usize,
    },
    CallableArgument {
        position: usize,
        expected: String,
        found: String,
    },
    TypeMismatched {
        expected: String,
        found: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CAbiError {
    GenericUnit,
    GenericFunction,
    UnitHasInterface,
    NonCAbiUnitParameter,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ErrorInfo {
    related: Vec<(String, Span)>,
    file: Option<String>,
    error: CompileError,
    span: Span,
}

impl ErrorInfo {
    fn origin<'a>(
        &'a self,
        file: &'a str,
        source: &'a str,
    ) -> (&'a str, std::borrow::Cow<'a, str>) {
        match self.file.as_deref() {
            Some(path) if path != file => (
                path,
                std::fs::read_to_string(path).unwrap_or_default().into(),
            ),
            _ => (file, source.into()),
        }
    }
    pub fn new(error: CompileError, span: Span) -> Self {
        Self {
            related: Vec::new(),
            file: None,
            error,
            span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorHandle {
    pub file: String,
    pub errors: HashSet<ErrorInfo>,
    ctfe_errors: HashSet<ErrorInfo>,
}

impl ErrorHandle {
    pub fn merge(&mut self, other: Self) {
        assert_eq!(self.file, other.file);
        self.errors.extend(other.errors);
        self.ctfe_errors.extend(other.ctfe_errors);
    }

    pub fn first_error(&self) -> Option<CompileError> {
        self.ordered_errors().first().map(|info| info.error.clone())
    }

    pub fn is_empty(&self) -> bool {
        self.errors.is_empty() && self.ctfe_errors.is_empty()
    }

    fn ordered_errors(&self) -> Vec<&ErrorInfo> {
        let mut errors: Vec<_> = self.errors.iter().chain(&self.ctfe_errors).collect();
        errors.sort_by_key(|info| (info.span.start, info.span.end, info.error.to_string()));
        errors
    }

    pub fn new(file: String) -> Self {
        Self {
            file,
            errors: HashSet::new(),
            ctfe_errors: HashSet::new(),
        }
    }

    pub fn get_context(
        &self,
        source: &str,
        pre_lines: usize,
        after_lines: usize,
        span: Range<usize>,
    ) -> String {
        render::context(source, pre_lines, after_lines, span)
    }

    pub fn render_error(&self, source: &str, span: Range<usize>, message: &str) -> String {
        render::diagnostic(&self.file, source, span, message)
    }

    pub fn render_warning(&self, source: &str, span: Range<usize>, message: &str) -> String {
        render::warning(&self.file, source, span, message)
    }

    pub fn render(&self, source: &str) -> String {
        let errors = self.ordered_errors();
        let diagnostics = errors
            .iter()
            .map(|info| {
                let (file, source) = info.origin(&self.file, source);
                render::diagnostic(
                    file,
                    &source,
                    info.span.into_range(),
                    &info.error.to_string(),
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        Self::summarize(&diagnostics, errors.len())
    }

    pub fn summarize(diagnostics: &str, count: usize) -> String {
        format!(
            "{}\n{count} {} generated.",
            diagnostics.trim_end(),
            if count == 1 { "error" } else { "errors" }
        )
    }

    pub fn token_error(&self, token_error: TokenError, source: &str) -> super::Diagnostic {
        super::Diagnostic::error(token_error.message()).at(
            self.file.clone(),
            std::sync::Arc::<str>::from(source),
            token_error.span,
        )
    }
    pub fn parse_error(&self, parse_error: &ParseError<'_>, source: &str) -> super::Diagnostic {
        super::Diagnostic::error(mlc_syntax::parser::diagnostic::message(parse_error)).at(
            self.file.clone(),
            std::sync::Arc::<str>::from(source),
            parse_error.span().into_range(),
        )
    }

    pub fn submit_error(&mut self, error: CompileError, span: Span) {
        self.submit_error_at(error, span, None)
    }

    pub fn submit_error_at(&mut self, error: CompileError, span: Span, file: Option<String>) {
        self.submit_traced(error, span, file, Vec::new());
    }

    pub fn first_trace(&self) -> Option<(CompileError, Vec<(String, Span)>)> {
        let info = *self.ordered_errors().first()?;
        let mut trace = vec![(
            info.file.clone().unwrap_or_else(|| self.file.clone()),
            info.span,
        )];
        trace.extend(info.related.iter().cloned());
        Some((info.error.clone(), trace))
    }

    pub fn submit_traced(
        &mut self,
        error: CompileError,
        span: Span,
        file: Option<String>,
        related: Vec<(String, Span)>,
    ) {
        let error_info = ErrorInfo {
            file,
            error,
            span,
            related,
        };
        match error_info.error {
            CompileError::IllegalUse(
                IllegalUseError::ConstantEvaluation { .. }
                | IllegalUseError::MacroDiagnostic { .. },
            ) => &mut self.ctfe_errors,
            _ => &mut self.errors,
        }
        .insert(error_info);
    }
}

pub(super) fn render_diagnostic(
    file: &str,
    source: &str,
    span: Range<usize>,
    message: &str,
) -> String {
    render::diagnostic(file, source, span, message)
}
pub(super) fn render_warning(
    file: &str,
    source: &str,
    span: Range<usize>,
    message: &str,
) -> String {
    render::warning(file, source, span, message)
}
impl ErrorHandle {
    pub fn diagnostics(&self, source: impl Into<std::sync::Arc<str>>) -> Vec<super::Diagnostic> {
        let source = source.into();
        let errors = self.ordered_errors();
        errors
            .into_iter()
            .map(|info| {
                let (file, text) = info.origin(&self.file, &source);
                let text = match text {
                    std::borrow::Cow::Borrowed(_) => source.clone(),
                    std::borrow::Cow::Owned(s) => s.into(),
                };
                let mut diagnostic = super::Diagnostic::error(info.error.to_string()).at(
                    file.to_string(),
                    text,
                    info.span.into_range(),
                );
                for (i, (path, span)) in info.related.iter().enumerate() {
                    let text = if *path == self.file {
                        source.clone()
                    } else {
                        std::fs::read_to_string(path).unwrap_or_default().into()
                    };
                    if span.end > text.len() {
                        continue;
                    }
                    let message = if i + 1 == info.related.len() {
                        "error in instantiated code"
                    } else {
                        "instantiated here"
                    };
                    diagnostic.related.push((
                        message.into(),
                        super::report::Source {
                            file: path.clone(),
                            text,
                            span: span.into_range(),
                        },
                    ));
                }
                diagnostic
            })
            .collect()
    }
}
