use super::{
    Config, Span,
    error::{self, ErrorHandle},
    warning::{self, WarningHandle},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiagnosticContext {
    errors: ErrorHandle,
    warnings: WarningHandle,
    poisoned: bool,
    suppress_pointer_warning: bool,
    suppress_warnings: bool,
    diagnostic_file: Option<String>,
    macro_site: Option<(String, Span)>,
    instance_sites: Vec<Span>,
}

impl DiagnosticContext {
    pub(super) fn new(errors: ErrorHandle, warnings: WarningHandle) -> Self {
        Self {
            poisoned: !errors.is_empty(),
            errors,
            warnings,
            suppress_pointer_warning: false,
            suppress_warnings: false,
            diagnostic_file: None,
            macro_site: None,
            instance_sites: Vec::new(),
        }
    }
    pub(super) fn worker(&self) -> Self {
        Self {
            errors: ErrorHandle::new(self.errors.file.clone()),
            warnings: WarningHandle::new(self.warnings.file.clone()),
            poisoned: false,
            suppress_pointer_warning: self.suppress_pointer_warning,
            suppress_warnings: self.suppress_warnings,
            diagnostic_file: self.diagnostic_file.clone(),
            macro_site: self.macro_site.clone(),
            instance_sites: self.instance_sites.clone(),
        }
    }
    pub(super) fn merge(&mut self, other: Self) {
        self.poisoned |= other.poisoned;
        self.errors.merge(other.errors);
        self.warnings.warnings.extend(other.warnings.warnings);
    }
    fn error(&mut self, error: error::CompileError, span: Span, mut trace: Vec<(String, Span)>) {
        if self.poisoned {
            return;
        }
        let (file, span) = match &self.macro_site {
            Some((file, call)) => (Some(file.clone()), *call),
            None => (self.diagnostic_file.clone(), span),
        };
        if let Some((&root, rest)) = self.instance_sites.split_first() {
            let mut sites = rest
                .iter()
                .copied()
                .map(|s| (self.errors.file.clone(), s))
                .collect::<Vec<_>>();
            sites.push((file.unwrap_or_else(|| self.errors.file.clone()), span));
            sites.append(&mut trace);
            sites.dedup();
            sites.retain(|(path, s)| *path != self.errors.file || *s != root);
            self.errors.submit_traced(error, root, None, sites);
        } else {
            self.errors.submit_traced(error, span, file, trace);
        }
        self.poisoned = true;
    }
}

impl mlc_diagnostic::Diagnostics for Config {
    fn is_poisoned(&self) -> bool {
        self.is_poisoned()
    }
    fn submit_error(&mut self, error: error::CompileError, span: Span) {
        self.submit_error(error, span);
    }
}

impl Config {
    pub fn replace_macro_site(&mut self, site: Option<(String, Span)>) -> Option<(String, Span)> {
        std::mem::replace(&mut self.diagnostics.macro_site, site)
    }
    pub fn replace_diagnostic_file(&mut self, file: Option<String>) -> Option<String> {
        std::mem::replace(&mut self.diagnostics.diagnostic_file, file)
    }
    pub fn suppress_pointer_warning(&self) -> bool {
        self.diagnostics.suppress_pointer_warning
    }
    pub fn set_suppress_pointer_warning(&mut self, value: bool) {
        self.diagnostics.suppress_pointer_warning = value;
    }
    pub fn submit_error(&mut self, error: error::CompileError, span: Span) {
        self.diagnostics.error(error, span, Vec::new());
    }
    pub(crate) fn submit_instance_error(
        &mut self,
        error: error::CompileError,
        span: Span,
        trace: Vec<(String, Span)>,
    ) {
        self.diagnostics.error(error, span, trace);
    }
    pub fn with_instance_site<T>(&mut self, span: Span, work: impl FnOnce(&mut Self) -> T) -> T {
        self.diagnostics.instance_sites.push(span);
        let result = work(self);
        self.diagnostics.instance_sites.pop();
        result
    }
    pub fn with_warning_scope<T>(
        &mut self,
        suppressed: bool,
        work: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let previous = std::mem::replace(&mut self.diagnostics.suppress_warnings, suppressed);
        let result = work(self);
        self.diagnostics.suppress_warnings = previous;
        result
    }
    pub fn submit_warning(&mut self, warning: warning::Warning, span: Span) {
        if !self.diagnostics.suppress_warnings {
            self.diagnostics.warnings.submit_warning(warning, span);
        }
    }
    pub fn is_poisoned(&self) -> bool {
        self.diagnostics.poisoned
    }
    pub fn take_poison(&mut self) -> bool {
        std::mem::take(&mut self.diagnostics.poisoned)
    }
    pub fn propagate_poison(&mut self) {
        self.diagnostics.poisoned = true;
    }
    pub fn error_handle(&self) -> &ErrorHandle {
        &self.diagnostics.errors
    }
    pub fn warning_handle(&self) -> &WarningHandle {
        &self.diagnostics.warnings
    }
    pub fn into_error_handle(self) -> ErrorHandle {
        self.diagnostics.errors
    }
}
