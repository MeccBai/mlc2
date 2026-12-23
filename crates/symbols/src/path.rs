//! Read-only lookup. The caller supplies storage and the two name environments:
//! a macro's lexical definition site and the file that owns the emitted code.
use crate::{PATH_SEARCH_ORDER, PathSymbolKind as Kind};
use mlc_core::FileId;

pub trait Names {
    type Type: Copy;
    type Export;

    fn qualify(&self, name: &str) -> String;
    fn lexical_name(&self, name: &str) -> Option<String>;
    fn lexical_type(&self, qualified: &String) -> Option<Self::Type>;
    fn local_type(&self, name: &str) -> Option<Self::Type>;
    fn alias(&self, name: &str) -> Option<String>;
    fn export(&self, name: &str) -> Option<Self::Export>;
    fn as_type(symbol: Self::Export) -> Option<Self::Type>;
    fn variants(&self, ty: Self::Type) -> Option<&[String]>;
}

pub fn named_export<L: Names>(site: &L, name: &str) -> Option<L::Export> {
    site.export(name).or_else(|| {
        let qualified = site
            .lexical_name(name)
            .unwrap_or_else(|| site.qualify(name));
        site.export(&qualified)
    })
}

pub fn named_type<L: Names>(site: &L, name: &str) -> Option<L::Type> {
    let lookup = |name: &str| {
        if let Some(qualified) = site.lexical_name(name)
            && let Some(ty) = site
                .lexical_type(&qualified)
                .or_else(|| named_export(site, name).and_then(L::as_type))
        {
            return Some(ty);
        }
        site.local_type(&site.qualify(name))
            .or_else(|| site.local_type(name))
            .or_else(|| named_export(site, name).and_then(L::as_type))
    };
    lookup(name).or_else(|| site.alias(name).and_then(|target| lookup(&target)))
}

#[derive(Debug, PartialEq, Eq)]
pub enum EnumError {
    Unknown(String),
    NotEnum(String),
    UnknownVariant { owner: String, variant: String },
}

pub fn enum_value<L: Names>(site: &L, path: &[String]) -> Result<(L::Type, usize), EnumError> {
    let owner = path[..path.len().saturating_sub(1)].join("::");
    let variant = path.last().map_or("", String::as_str);
    let Some(ty) = named_type(site, &owner) else {
        return Err(EnumError::Unknown(owner));
    };
    let Some(variants) = site.variants(ty) else {
        return Err(EnumError::NotEnum(owner));
    };
    variants
        .iter()
        .position(|name| name == variant)
        .map(|index| (ty, index))
        .ok_or_else(|| EnumError::UnknownVariant {
            owner,
            variant: variant.to_owned(),
        })
}

pub trait Paths: Names {
    type Context: ?Sized;
    type Value;

    fn prefix(&self) -> String;
    fn local(
        &self,
        name: &String,
        qualified: &String,
        context: Option<&Self::Context>,
        kind: Kind,
    ) -> Option<Self::Value>;
    fn declaration_file(&self, full: &str) -> Option<FileId>;
    fn imports(&self, owner: FileId) -> bool;
    fn exported_global(&self, owner: FileId, name: &str) -> Option<Self::Value>;
    fn callable(export: Self::Export, kind: Kind) -> Option<Self::Value>;
    fn variant(ty: Self::Type, index: usize) -> Self::Value;
    fn template_method(&self, owner: &String, method: &str) -> Option<Self::Value>;
    fn method(&self, owner: Self::Type, method: &str) -> Option<Self::Value>;
}

fn export_path<L: Paths>(site: &L, full: &str, path: &[String], kind: Kind) -> Option<L::Value> {
    match kind {
        Kind::EnumValue => enum_value(site, path)
            .ok()
            .map(|(ty, index)| L::variant(ty, index)),
        Kind::GlobalVariable => {
            let owner = site.declaration_file(full)?;
            if !site.imports(owner) {
                return None;
            }
            site.exported_global(owner, path.last()?)
        }
        Kind::Function | Kind::Interface => L::callable(named_export(site, full)?, kind),
        Kind::GenericParameter | Kind::LocalVariable | Kind::Using => None,
    }
}

pub fn resolve<L: Paths>(
    site: &L,
    path: &[String],
    context: Option<&L::Context>,
) -> Option<L::Value> {
    let full = path.join("::");
    let prefix = format!("{}::", site.prefix());
    let name = full.strip_prefix(&prefix).unwrap_or(&full).to_owned();
    let qualified = format!("{prefix}{name}");
    for kind in PATH_SEARCH_ORDER {
        if kind == Kind::Using {
            // Aliases are terminal paths. A rewritten path cannot capture a local binding.
            if let Some(target) = site.alias(&full) {
                let segments: Vec<_> = target.split("::").map(str::to_owned).collect();
                return resolve(site, &segments, None);
            }
            if let [owner @ .., method] = path
                && !owner.is_empty()
            {
                let owner = owner.join("::");
                if let Some(value) = site.template_method(&owner, method) {
                    return Some(value);
                }
                let owner = site.alias(&owner).unwrap_or(owner);
                let ty = L::as_type(named_export(site, &owner)?)?;
                return site.method(ty, method);
            }
            continue;
        }
        if kind != Kind::EnumValue
            && let Some(local) = site.local(&name, &qualified, context, kind)
        {
            return Some(local);
        }
        if let Some(imported) = export_path(site, &full, path, kind) {
            return Some(imported);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Site {
        variants: Vec<String>,
        imported: bool,
    }
    impl Site {
        fn new() -> Self {
            Self {
                variants: vec!["Low".into(), "High".into()],
                imported: false,
            }
        }
    }

    impl Names for Site {
        type Type = u8;
        type Export = u8;
        fn qualify(&self, name: &str) -> String {
            format!("caller::{name}")
        }
        fn lexical_name(&self, name: &str) -> Option<String> {
            Some(format!("def::{name}"))
        }
        fn lexical_type(&self, qualified: &String) -> Option<u8> {
            (qualified == "def::Level").then_some(1)
        }
        fn local_type(&self, name: &str) -> Option<u8> {
            matches!(name, "caller::Level" | "caller::Local" | "caller::Public").then_some(2)
        }
        fn alias(&self, name: &str) -> Option<String> {
            match name {
                "Alias" => Some("Level".into()),
                "action" => Some("run".into()),
                _ => None,
            }
        }
        fn export(&self, name: &str) -> Option<u8> {
            match name {
                "def::Public" => Some(3),
                "run" => Some(4),
                _ => None,
            }
        }
        fn as_type(symbol: u8) -> Option<u8> {
            (symbol == 3).then_some(symbol)
        }
        fn variants(&self, ty: u8) -> Option<&[String]> {
            (ty == 1).then_some(&self.variants)
        }
    }
    impl Paths for Site {
        type Context = ();
        type Value = u8;
        fn prefix(&self) -> String {
            "def".into()
        }
        fn local(
            &self,
            name: &String,
            qualified: &String,
            ctx: Option<&()>,
            kind: Kind,
        ) -> Option<u8> {
            assert_eq!(qualified, &format!("def::{name}"));
            (name == "run" && ctx.is_some() && kind == Kind::LocalVariable).then_some(5)
        }
        fn declaration_file(&self, name: &str) -> Option<FileId> {
            (name == "pkg::answer").then_some(FileId::new(1))
        }
        fn imports(&self, _: FileId) -> bool {
            self.imported
        }
        fn exported_global(&self, _: FileId, name: &str) -> Option<u8> {
            (name == "answer").then_some(6)
        }
        fn callable(export: u8, kind: Kind) -> Option<u8> {
            (kind == Kind::Function && export == 4).then_some(export)
        }
        fn variant(_: u8, index: usize) -> u8 {
            index as u8
        }
        fn template_method(&self, _: &String, _: &str) -> Option<u8> {
            None
        }
        fn method(&self, _: u8, _: &str) -> Option<u8> {
            None
        }
    }

    #[test]
    fn lexical_type_and_export_precede_caller_fallback() {
        let site = Site::new();
        assert_eq!(named_type(&site, "Level"), Some(1));
        assert_eq!(named_type(&site, "Public"), Some(3));
        assert_eq!(named_type(&site, "Local"), Some(2));
        assert_eq!(
            enum_value(&site, &["Alias".into(), "High".into()]),
            Ok((1, 1))
        );
        assert_eq!(
            enum_value(&site, &["Local".into(), "High".into()]),
            Err(EnumError::NotEnum("Local".into()))
        );
    }

    #[test]
    fn alias_target_cannot_capture_call_site_local() {
        let site = Site::new();
        assert_eq!(resolve(&site, &["run".into()], Some(&())), Some(5));
        assert_eq!(resolve(&site, &["action".into()], Some(&())), Some(4));
    }

    #[test]
    fn qualifying_a_global_does_not_bypass_imports() {
        let mut site = Site::new();
        let path = ["pkg".into(), "answer".into()];
        assert_eq!(resolve(&site, &path, None), None);
        site.imported = true;
        assert_eq!(resolve(&site, &path, None), Some(6));
    }
}
