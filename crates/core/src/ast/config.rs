use crate::ast::symbol_name::SymbolName;
use crate::diagnostic::{
    error::{self, ErrorHandle},
    warning::{self, WarningHandle},
};
use crate::parser::out::Span;
use std::rc::Rc;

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
    next_file_id: std::rc::Rc<std::cell::Cell<usize>>,
}

impl GlobalConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn next_file_id(&self) -> FileId {
        let next = self.next_file_id.get();
        assert!(next < usize::MAX, "file identity space exhausted");
        self.next_file_id.set(next + 1);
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
    pub semantic: Option<Rc<std::cell::RefCell<Vec<super::semantic::Occurrence>>>>,
    pub ptr_size: usize,
    pub ptr_align: usize,
    suppress_pointer_warning: bool,
    statement_locations: bool,
    pub release_build: bool,
    pub ctfe_worker: bool,
    /// Target-facing size queries in a worker whose execution ABI is the host's.
    pub ctfe_target_layout: Option<TargetLayout>,
    pub builtin_module: Option<super::builtins::BuiltinModule>,
    file_id: FileId,
    system_path: Vec<String>,
    project_path: String,
    current_file: String,
    err_h: ErrorHandle,
    warning_h: WarningHandle,
    poisoned: bool,
    source_lines: Option<Rc<mlc_syntax::lexer::LineTable>>,
}

impl Config {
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
            ptr_size: std::mem::size_of::<usize>(),
            ptr_align: std::mem::align_of::<usize>(),
            suppress_pointer_warning: false,
            statement_locations: false,
            release_build: false,
            ctfe_worker: false,
            ctfe_target_layout: None,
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
        self.ptr_size = layout.ptr_size;
        self.ptr_align = layout.ptr_align;
    }
    pub fn target_layout(&self) -> TargetLayout {
        TargetLayout {
            ptr_size: self.ptr_size,
            ptr_align: self.ptr_align,
        }
    }

    pub fn symbol_prefix(&self) -> String {
        SymbolName::prefix(&self.system_path, &self.project_path)
    }

    pub fn file_id(&self) -> FileId {
        self.file_id
    }

    pub fn set_source_lines(&mut self, lines: mlc_syntax::lexer::LineTable) {
        self.source_lines = Some(std::rc::Rc::new(lines));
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
        self.err_h.submit_error(error, span);
        self.poisoned = true;
    }

    pub fn submit_warning(&mut self, warning: warning::Warning, span: Span) {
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
