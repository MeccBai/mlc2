use super::{Config, FileId, TargetLayout};
use crate::ast::{builtins::BuiltinModule, symbol_name::SymbolName};
use crate::lexer::{LineTable, SourcePosition};
use crate::parser::out::Span;
use std::sync::Arc;

/// Per-module inputs. Worker creation only clones this handle; setup edits
/// detach the session if analysis already holds a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SessionConfig {
    file_id: FileId,
    prefix: String,
    current_file: String,
    layout: TargetLayout,
    source_lines: Option<Arc<LineTable>>,
    statement_locations: bool,
    release_build: bool,
    ctfe_worker: bool,
    builtin_module: Option<BuiltinModule>,
}

impl SessionConfig {
    pub(super) fn new(
        file_id: FileId,
        system_path: &[String],
        project_path: &str,
        current_file: String,
    ) -> Self {
        Self {
            file_id,
            prefix: SymbolName::prefix(system_path, project_path),
            current_file,
            layout: TargetLayout::default(),
            source_lines: None,
            statement_locations: false,
            release_build: false,
            ctfe_worker: false,
            builtin_module: None,
        }
    }
}

pub(crate) trait SourceContext {
    fn current_file(&self) -> &str;
    fn source_lines(&self) -> Option<&LineTable>;
}

impl SourceContext for Config {
    fn current_file(&self) -> &str {
        self.current_file()
    }
    fn source_lines(&self) -> Option<&LineTable> {
        self.source_lines()
    }
}

impl Config {
    pub fn set_target_layout(&mut self, layout: TargetLayout) {
        assert!(layout.ptr_size > 0 && layout.ptr_align.is_power_of_two());
        Arc::make_mut(&mut self.session).layout = layout;
    }
    pub fn target_layout(&self) -> TargetLayout {
        self.session.layout
    }

    pub fn symbol_prefix(&self) -> String {
        self.session.prefix.clone()
    }
    pub fn symbol_name(&self, name: &str) -> String {
        SymbolName::member(&self.session.prefix, name)
    }
    pub fn file_id(&self) -> FileId {
        self.session.file_id
    }
    pub fn current_file(&self) -> &String {
        &self.session.current_file
    }
    pub fn set_source_lines(&mut self, lines: LineTable) {
        Arc::make_mut(&mut self.session).source_lines = Some(Arc::new(lines));
    }
    pub fn source_lines(&self) -> Option<&LineTable> {
        self.session.source_lines.as_deref()
    }
    pub fn source_position(&self, span: Span) -> Option<SourcePosition> {
        self.source_lines()?.span_start(span)
    }
    pub fn set_statement_locations(&mut self, enabled: bool) {
        Arc::make_mut(&mut self.session).statement_locations = enabled;
    }
    pub fn statement_locations(&self) -> bool {
        self.session.statement_locations
    }
    pub fn set_release_build(&mut self, release: bool) {
        Arc::make_mut(&mut self.session).release_build = release;
    }
    pub fn release_build(&self) -> bool {
        self.session.release_build
    }
    pub fn set_ctfe_worker(&mut self, worker: bool) {
        Arc::make_mut(&mut self.session).ctfe_worker = worker;
    }
    pub fn ctfe_worker(&self) -> bool {
        self.session.ctfe_worker
    }
    pub fn set_builtin_module(&mut self, module: Option<BuiltinModule>) {
        Arc::make_mut(&mut self.session).builtin_module = module;
    }
    pub fn builtin_module(&self) -> Option<BuiltinModule> {
        self.session.builtin_module
    }
}
