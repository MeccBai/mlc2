//! Immutable compilation inputs and per-worker analysis effects.
use crate::diagnostic::{
    error::{self, ErrorHandle},
    warning::{self, WarningHandle},
};
use crate::parser::out::Span;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

pub use mlc_type::{FileId, TargetLayout};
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

mod diagnostics;
mod session;
use super::{const_generic::ConstArguments, semantic::SemanticIndex};
use diagnostics::DiagnosticContext;
use session::SessionConfig;
pub(crate) use session::SourceContext;

/// Read access to the current specialization; writes are scoped by with_arguments.
pub(crate) trait Evaluation {
    fn const_arguments(&self) -> &ConstArguments;
}
pub(crate) trait ResultSlots {
    fn next_result(&mut self) -> usize;
}
pub trait SemanticRecorder {
    fn file_id(&self) -> FileId;
    fn semantic_index(&self) -> Option<&SemanticIndex>;
}
pub(crate) trait Warnings: mlc_eval::Diagnostics {
    fn submit_warning(&mut self, warning: warning::Warning, span: Span);
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct EvaluationContext {
    arguments: Arc<ConstArguments>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct AnalysisState {
    result_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    session: Arc<SessionConfig>,
    diagnostics: DiagnosticContext,
    index: Option<SemanticIndex>,
    evaluation: EvaluationContext,
    analysis: AnalysisState,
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
        Self {
            session: Arc::new(SessionConfig::new(
                file_id,
                &system_path,
                &project_path,
                current_file,
            )),
            diagnostics: DiagnosticContext::new(err_h, warning_h),
            index: None,
            evaluation: EvaluationContext::default(),
            analysis: AnalysisState::default(),
        }
    }
    /// Preserve lexical inputs but isolate all effects until the batch commits.
    pub fn worker(&self) -> Self {
        Self {
            session: Arc::clone(&self.session),
            diagnostics: self.diagnostics.worker(),
            index: self.index.as_ref().map(|_| SemanticIndex::default()),
            evaluation: self.evaluation.clone(),
            analysis: self.analysis.clone(),
        }
    }

    /// The owner calls this in lexical order after a successful round.
    pub fn merge_worker(&mut self, worker: Self) {
        assert_eq!(self.file_id(), worker.file_id());
        self.diagnostics.merge(worker.diagnostics);
        if let (Some(index), Some(body)) = (&self.index, worker.index) {
            index.append(body);
        }
    }
    pub fn set_semantic_index(&mut self, index: Option<SemanticIndex>) {
        self.index = index;
    }
    pub fn semantic_index(&self) -> Option<&SemanticIndex> {
        self.index.as_ref()
    }
    pub(crate) fn const_arguments(&self) -> &ConstArguments {
        &self.evaluation.arguments
    }
    pub(crate) fn with_arguments<R>(
        &mut self,
        args: ConstArguments,
        work: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let previous = std::mem::replace(&mut self.evaluation.arguments, Arc::new(args));
        let result = work(self);
        self.evaluation.arguments = previous;
        result
    }
}

impl Warnings for Config {
    fn submit_warning(&mut self, warning: warning::Warning, span: Span) {
        self.submit_warning(warning, span)
    }
}
impl SemanticRecorder for Config {
    fn file_id(&self) -> FileId {
        self.file_id()
    }
    fn semantic_index(&self) -> Option<&SemanticIndex> {
        self.semantic_index()
    }
}
impl Evaluation for Config {
    fn const_arguments(&self) -> &ConstArguments {
        self.const_arguments()
    }
}
impl ResultSlots for Config {
    fn next_result(&mut self) -> usize {
        self.analysis.result_count += 1;
        self.analysis.result_count
    }
}

#[cfg(test)]
mod tests;
