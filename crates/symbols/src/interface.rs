//! Finding a method's metadata does not grant permission to call it.
use mlc_core::{FileId, signature::InterfaceSymbol};

pub trait Lookup {
    type Index;
    fn local(&self, name: &str, generic: bool) -> Option<Self::Index>;
    fn declared(&self, file: FileId, name: &str, generic: bool) -> Option<Self::Index>;
    fn imported(&self, name: &str, generic: bool) -> Option<Self::Index>;

    fn find(&self, name: &str) -> Option<Self::Index> {
        self.local(name, false)
            .or_else(|| self.imported(name, false))
    }

    /// A template's methods must be declared in the template's own module.
    fn on_template(&self, file: FileId, qualified: &str) -> Option<Self::Index> {
        self.declared(file, qualified, true)
    }

    /// Definition-site queries must not use metadata provided by the caller.
    fn associated(
        &self,
        name: &str,
        definition_site: bool,
        owner: impl FnOnce() -> FileId,
        package: impl FnOnce() -> Option<(Self::Index, bool)>,
    ) -> Option<Self::Index> {
        self.find(name).or_else(|| {
            if definition_site {
                return None;
            }
            self.declared(owner(), name, false)
                .or_else(|| package().and_then(|(index, public)| public.then_some(index)))
        })
    }

    fn candidate(
        &self,
        name: &str,
        owner: FileId,
        concrete: Option<Self::Index>,
        template: impl FnOnce() -> Option<Self::Index>,
    ) -> Option<(Self::Index, bool)> {
        if let Some(index) = concrete {
            return Some((index, false));
        }
        template()
            .or_else(|| self.local(name, true))
            .or_else(|| self.declared(owner, name, true))
            .or_else(|| self.imported(name, true))
            .map(|index| (index, true))
    }
}

pub fn accessible(
    method: &InterfaceSymbol,
    caller: FileId,
    owner: FileId,
    imports: impl FnOnce(FileId) -> bool,
    through_self: bool,
) -> bool {
    (caller == owner || (method.exported && imports(owner)))
        && (!method.receiver.present() || through_self || method.public)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Tables;
    impl Lookup for Tables {
        type Index = usize;
        fn local(&self, name: &str, generic: bool) -> Option<usize> {
            (name == "local").then_some(if generic { 2 } else { 1 })
        }
        fn declared(&self, _: FileId, name: &str, generic: bool) -> Option<usize> {
            (name != "absent").then_some(if generic { 4 } else { 3 })
        }
        fn imported(&self, name: &str, generic: bool) -> Option<usize> {
            (name == "local" || name == "imported").then_some(if generic { 6 } else { 5 })
        }
    }

    #[test]
    fn definition_site_cannot_discover_caller_metadata() {
        assert_eq!(Tables.find("local"), Some(1));
        assert_eq!(Tables.find("imported"), Some(5));
        assert_eq!(
            Tables.associated("owner", true, || panic!(), || panic!()),
            None
        );
        let owner = || FileId::new(2);
        assert_eq!(
            Tables.associated("owner", false, owner, || panic!()),
            Some(3)
        );
        assert_eq!(
            Tables.associated("absent", false, owner, || Some((7, false))),
            None
        );
        assert_eq!(
            Tables.associated("absent", false, owner, || Some((7, true))),
            Some(7)
        );
    }

    #[test]
    fn concrete_precedes_template_then_generic_declarations() {
        let file = FileId::new(1);
        assert_eq!(
            Tables.candidate("local", file, Some(1), || panic!()),
            Some((1, false))
        );
        assert_eq!(
            Tables.candidate("local", file, None, || Tables.on_template(file, "local")),
            Some((4, true))
        );
        assert_eq!(
            Tables.candidate("local", file, None, || None),
            Some((2, true))
        );
        assert_eq!(
            Tables.candidate("imported", file, None, || None),
            Some((4, true))
        );
    }
}
