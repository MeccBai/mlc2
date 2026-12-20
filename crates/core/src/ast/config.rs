use crate::ast::symbol_name::SymbolName;
use crate::diagnostic::{
    error::{self, ErrorHandle},
    warning::{self, WarningHandle},
};
use crate::parser::out::Span;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

/// Assigned by the entry unit; also identifies the file's future arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId(usize);

impl FileId {
    pub const TYPES: Self = Self(0);
    pub const fn from_target(index: usize) -> Self {
        Self(index + 1)
    }
    pub const fn target_index(self) -> usize {
        self.0
            .checked_sub(1)
            .expect("reserved type table has no build target")
    }

    pub const fn new(value: usize) -> Self {
        Self(value)
    }

    pub const fn index(self) -> usize {
        self.0
    }
}

/// Share one allocator across the entry unit and all recursively loaded files.
#[derive(Debug, Clone, Default)]
pub struct GlobalConfig {
    next_file_id: Arc<AtomicUsize>,
}

impl GlobalConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn next_file_id(&self) -> FileId {
        let next = self
            .next_file_id
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .expect("file identity space exhausted");
        FileId::from_target(next)
    }

    pub fn config(
        &self,
        system_path: Vec<String>,
        project_path: String,
        current_file: String,
        err_h: ErrorHandle,
        warning_h: WarningHandle,
    ) -> Config {
        Config::new(
            self.next_file_id(),
            system_path,
            project_path,
            current_file,
            err_h,
            warning_h,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub(crate) const_arguments: super::const_generic::ConstArguments,
    pub semantic: Option<super::semantic::SemanticIndex>,
    layout: TargetLayout,
    suppress_pointer_warning: bool,
    suppress_warnings: bool,
    statement_locations: bool,
    pub release_build: bool,
    pub(crate) result_count: usize,
    pub(crate) diagnostic_file: Option<String>,
    pub(crate) macro_site: Option<(String, Span)>,
    pub ctfe_worker: bool,
    pub builtin_module: Option<super::builtins::BuiltinModule>,
    file_id: FileId,
    system_path: Vec<String>,
    project_path: String,
    current_file: String,
    err_h: ErrorHandle,
    warning_h: WarningHandle,
    poisoned: bool,
    source_lines: Option<Arc<mlc_syntax::lexer::LineTable>>,
}

impl Config {
    /// Keep the source context but collect this body's effects independently.
    pub(crate) fn worker(&self) -> Self {
        Self {
            err_h: ErrorHandle::new(self.err_h.file.clone()),
            warning_h: WarningHandle::new(self.warning_h.file.clone()),
            poisoned: false,
            semantic: self.semantic.as_ref().map(|_| Default::default()),
            ..self.clone()
        }
    }

    /// Invoked by the owner in lexical order, after the worker has finished.
    pub(crate) fn merge_worker(&mut self, worker: Self) {
        assert_eq!(self.file_id, worker.file_id);
        self.poisoned |= worker.poisoned;
        self.err_h.merge(worker.err_h);
        self.warning_h.warnings.extend(worker.warning_h.warnings);
        if let (Some(index), Some(body)) = (&self.semantic, worker.semantic) {
            index.append(body);
        }
    }
    pub fn new(
        file_id: FileId,
        system_path: Vec<String>,
        project_path: String,
        current_file: String,
        err_h: ErrorHandle,
        warning_h: WarningHandle,
    ) -> Self {
        let poisoned = !err_h.is_empty();
        Self {
            const_arguments: Default::default(),
            semantic: None,
            layout: TargetLayout::default(),
            suppress_pointer_warning: false,
            suppress_warnings: false,
            statement_locations: false,
            release_build: false,
            result_count: 0,
            diagnostic_file: None,
            macro_site: None,
            ctfe_worker: false,
            builtin_module: None,
            file_id,
            system_path,
            project_path,
            current_file,
            err_h,
            warning_h,
            poisoned,
            source_lines: None,
        }
    }

    pub(crate) fn suppress_pointer_warning(&self) -> bool {
        self.suppress_pointer_warning
    }
    pub(crate) fn set_suppress_pointer_warning(&mut self, value: bool) {
        self.suppress_pointer_warning = value;
    }
    pub fn set_target_layout(&mut self, layout: TargetLayout) {
        assert!(layout.ptr_size > 0 && layout.ptr_align.is_power_of_two());
        self.layout = layout;
    }
    pub fn target_layout(&self) -> TargetLayout {
        self.layout
    }

    pub fn symbol_prefix(&self) -> String {
        SymbolName::prefix(&self.system_path, &self.project_path)
    }

    pub fn file_id(&self) -> FileId {
        self.file_id
    }

    pub fn set_source_lines(&mut self, lines: mlc_syntax::lexer::LineTable) {
        self.source_lines = Some(Arc::new(lines));
    }

    pub fn set_statement_locations(&mut self, enabled: bool) {
        self.statement_locations = enabled;
    }

    pub fn statement_locations(&self) -> bool {
        self.statement_locations
    }

    pub fn source_lines(&self) -> Option<&mlc_syntax::lexer::LineTable> {
        self.source_lines.as_deref()
    }

    pub fn source_position(&self, span: Span) -> Option<mlc_syntax::lexer::SourcePosition> {
        self.source_lines()?.span_start(span)
    }

    pub fn symbol_name(&self, name: &str) -> String {
        SymbolName::qualified(&self.system_path, &self.project_path, name)
    }

    pub fn current_file(&self) -> &String {
        &self.current_file
    }

    pub fn submit_error(&mut self, error: error::CompileError, span: Span) {
        if self.poisoned {
            return;
        }
        let (file, span) = match &self.macro_site {
            Some((file, call)) => (Some(file.clone()), *call),
            None => (self.diagnostic_file.clone(), span),
        };
        self.err_h.submit_error_at(error, span, file);
        self.poisoned = true;
    }

    pub(crate) fn with_warning_scope<T>(
        &mut self,
        suppressed: bool,
        work: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let previous = std::mem::replace(&mut self.suppress_warnings, suppressed);
        let result = work(self);
        self.suppress_warnings = previous;
        result
    }

    pub fn submit_warning(&mut self, warning: warning::Warning, span: Span) {
        if self.suppress_warnings {
            return;
        }
        self.warning_h.submit_warning(warning, span);
    }

    /// The current semantic operation cannot continue safely.
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    pub(crate) fn take_poison(&mut self) -> bool {
        std::mem::take(&mut self.poisoned)
    }

    pub(crate) fn propagate_poison(&mut self) {
        self.poisoned = true;
    }

    pub fn error_handle(&self) -> &ErrorHandle {
        &self.err_h
    }

    pub fn warning_handle(&self) -> &WarningHandle {
        &self.warning_h
    }

    pub fn into_error_handle(self) -> ErrorHandle {
        self.err_h
    }
}

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetLayout {
    pub ptr_size: usize,
    pub ptr_align: usize,
}
impl Default for TargetLayout {
    fn default() -> Self {
        Self {
            ptr_size: std::mem::size_of::<usize>(),
            ptr_align: std::mem::align_of::<usize>(),
        }
    }
}
