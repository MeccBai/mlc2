use crate::{Module, PackageSymbolTable};
use mlc_core::FileId;
use std::collections::HashSet;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveScope {
    pub current: FileId,
    pub imports: HashSet<FileId>,
    definition_site: bool,
    // Lookup follows the macro definition. Storage, self and instances stay
    // in the module that owns the generated body.
    lexical: Option<Box<ResolveScope>>,
}
impl ResolveScope {
    pub fn new(current: FileId, imports: impl IntoIterator<Item = FileId>) -> Self {
        Self {
            current,
            imports: imports.into_iter().collect(),
            definition_site: false,
            lexical: None,
        }
    }

    pub fn visible(&self) -> &Self {
        self.lexical.as_deref().unwrap_or(self)
    }
    pub fn lexical(&self) -> Option<&Self> {
        self.lexical.as_deref()
    }
    pub fn is_definition_site(&self) -> bool {
        self.definition_site
    }
    /// Macro names follow the defining module, but storage stays in the caller.
    /// A nested macro defined by the caller still replaces an outer lexical scope.
    pub fn select_macro<M: Module>(
        &mut self,
        package: &PackageSymbolTable<M>,
        module: &str,
    ) -> Option<Self> {
        let file = *package.modules_by_name.get(module)?;
        self.select_lexical(file, |file| package.resolve_scope(file))
    }

    fn select_lexical(&mut self, file: FileId, load: impl FnOnce(FileId) -> Self) -> Option<Self> {
        if file == self.current && self.lexical.is_none() {
            return None;
        }
        let next = Self {
            current: self.current,
            imports: self.imports.clone(),
            definition_site: self.definition_site,
            lexical: Some(Box::new(load(file))),
        };
        Some(std::mem::replace(self, next))
    }

    /// Enter a file with its own imports, replacing both storage and lookup scope.
    #[must_use]
    pub fn select_file(&mut self, scope: Self) -> Self {
        std::mem::replace(self, scope)
    }

    #[must_use]
    pub fn select_definition_site(&mut self) -> Self {
        let previous = self.clone();
        self.definition_site = true;
        previous
    }

    pub fn restore(&mut self, previous: Self) {
        *self = previous;
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathSymbolKind {
    GenericParameter,
    LocalVariable,
    EnumValue,
    GlobalVariable,
    Interface,
    Function,
    Using,
}

pub const PATH_SEARCH_ORDER: [PathSymbolKind; 7] = [
    PathSymbolKind::GenericParameter,
    PathSymbolKind::LocalVariable,
    PathSymbolKind::EnumValue,
    PathSymbolKind::GlobalVariable,
    PathSymbolKind::Interface,
    PathSymbolKind::Function,
    PathSymbolKind::Using,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_macros_keep_storage_and_restore_lookup() {
        let caller = FileId::new(1);
        let library = FileId::new(2);
        let helper = FileId::new(3);
        let mut scope = ResolveScope::new(caller, [library]);
        assert_eq!(scope.select_lexical(caller, |_| unreachable!()), None);
        let saved = scope
            .select_lexical(library, |id| ResolveScope::new(id, [helper]))
            .unwrap();
        assert_eq!(scope.current, caller);
        assert_eq!(scope.imports, HashSet::from([library]));
        assert_eq!(scope.visible(), &ResolveScope::new(library, [helper]));
        let outer = scope.select_lexical(caller, |_| saved.clone()).unwrap();
        assert_eq!(scope.visible(), &saved);
        scope.restore(outer);
        assert_eq!(scope.visible().current, library);
        scope.restore(saved);
        assert_eq!(scope, ResolveScope::new(caller, [library]));
    }

    #[test]
    fn file_switch_and_definition_site_restore_the_entire_caller_scope() {
        let caller = FileId::new(1);
        let owner = FileId::new(2);
        let mut scope = ResolveScope::new(caller, [owner]);
        let saved = scope.select_definition_site();
        let nested = scope.select_definition_site();
        scope.restore(nested);
        assert!(scope.is_definition_site());
        let before_macro = scope
            .select_lexical(owner, |id| ResolveScope::new(id, []))
            .unwrap();
        assert!(scope.is_definition_site());
        let before_file = scope.select_file(ResolveScope::new(owner, []));
        assert_eq!(scope, ResolveScope::new(owner, []));
        scope.restore(before_file);
        assert_eq!(scope.lexical().unwrap().current, owner);
        assert!(scope.is_definition_site());
        scope.restore(before_macro);
        scope.restore(saved);
        assert_eq!(scope, ResolveScope::new(caller, [owner]));
    }
}
