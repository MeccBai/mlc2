//! Construct semantic sessions with the compiler's lowering implementation.
pub use mlc_context::ast::config::*;
use mlc_diagnostic::{error::ErrorHandle, warning::WarningHandle};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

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
        Self::for_file(
            self.next_file_id(),
            system_path,
            project_path,
            current_file,
            err_h,
            warning_h,
        )
    }

    /// Use an existing file identity assigned by the build plan.
    pub fn for_file(
        file_id: FileId,
        system_path: Vec<String>,
        project_path: String,
        current_file: String,
        err_h: ErrorHandle,
        warning_h: WarningHandle,
    ) -> Config {
        Config::new(
            file_id,
            system_path,
            project_path,
            current_file,
            err_h,
            warning_h,
            &crate::LOWERING,
        )
    }
}

#[cfg(test)]
mod tests;
