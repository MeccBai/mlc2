//! Temporary changes to the lexical lookup environment.
use crate::ResolveScope;
use mlc_core::FileId;
pub trait ScopeControl {
    fn select_macro(&mut self, _module: &str) -> Option<ResolveScope> {
        None
    }
    fn select_file(&mut self, _file: FileId) -> Option<ResolveScope> {
        None
    }
    fn restore_scope(&mut self, _scope: ResolveScope) {}
    fn select_definition_site(&mut self) -> Option<ResolveScope> {
        None
    }
}
impl<T: ScopeControl + ?Sized> ScopeControl for &mut T {
    fn select_macro(&mut self, module: &str) -> Option<ResolveScope> {
        (**self).select_macro(module)
    }
    fn select_file(&mut self, file: FileId) -> Option<ResolveScope> {
        (**self).select_file(file)
    }
    fn restore_scope(&mut self, scope: ResolveScope) {
        (**self).restore_scope(scope)
    }
    fn select_definition_site(&mut self) -> Option<ResolveScope> {
        (**self).select_definition_site()
    }
}
