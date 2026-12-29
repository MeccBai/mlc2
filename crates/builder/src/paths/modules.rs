//! Package boundaries and the module lookup shared by discovery and cache validation.
use super::{PathResolver, packages};
use mlc_syntax::ImportModule;
use std::path::{Path, PathBuf};

impl PathResolver {
    fn components(&self, name: &str) -> impl Iterator<Item = &packages::Resolved> {
        self.packages
            .iter()
            .chain(&self.toolchain_packages)
            .filter(move |p| p.requirement.name == name)
    }

    // The root includes the target's symbol directory. Every part of a package
    // has the same Public/Requires contract, including mixed distributions.
    pub(crate) fn owner(&self, file: &Path) -> Option<&packages::Resolved> {
        let (_, name) = self
            .installed_roots
            .iter()
            .find(|(root, _)| file.starts_with(root))?;
        self.components(name).next()
    }

    fn package_source(
        &self,
        root: &Path,
        relative: &Path,
        targeted: bool,
    ) -> Result<PathBuf, String> {
        let directory = if targeted {
            root.join("targets").join(&self.triplet)
        } else {
            root.to_owned()
        };
        let source = directory
            .join(relative)
            .with_extension(mlc_manifest::SOURCE_EXTENSION);
        let declaration = [
            mlc_manifest::C_HEADER_EXTENSION,
            mlc_manifest::TOML_EXTENSION,
        ]
        .into_iter()
        .any(|ext| source.with_extension(ext).is_file());
        if source.is_file() {
            return Ok(source);
        }
        if declaration {
            let symbol = root
                .join(".compiled/declarations")
                .join(&self.triplet)
                .join(relative)
                .with_extension(mlc_manifest::SYMBOL_EXTENSION);
            if !symbol.is_file() {
                return Err(format!(
                    "Package declaration is not prepared. Run mlc setup.\nExpected path: {}",
                    symbol.display()
                ));
            }
            return Ok(symbol);
        }
        Ok(source)
    }

    pub(crate) fn package_import_roots(&self, import: &ImportModule) -> Vec<PathBuf> {
        let Some(name) = import.path().first() else {
            return vec![];
        };
        let source_roots = |root: &Path| {
            [
                root.to_owned(),
                root.join("targets").join(&self.triplet),
                root.join(".compiled/declarations").join(&self.triplet),
            ]
        };
        if let Some((root, own_name)) = &self.package_identity
            && own_name == name
        {
            return source_roots(root).into();
        }
        let mut roots = vec![];
        for part in self.components(name) {
            if part.target.is_some() {
                roots.push(part.symbols.clone());
            } else {
                roots.extend(source_roots(&part.root));
            }
        }
        roots
    }

    pub(crate) fn is_package_declaration(&self, file: &Path) -> bool {
        self.owner(file).is_some()
            || self
                .package_root
                .join("packages")
                .canonicalize()
                .is_ok_and(|packages| file.starts_with(packages))
    }

    pub fn package_import(
        &self,
        importer: &Path,
        import: &ImportModule,
    ) -> Result<Option<PathBuf>, String> {
        match self.package_import_at(importer, import, true)? {
            Some(path) => Ok(Some(path)),
            None => self.package_import_at(importer, import, false),
        }
    }

    pub(crate) fn package_import_at(
        &self,
        importer: &Path,
        import: &ImportModule,
        targeted: bool,
    ) -> Result<Option<PathBuf>, String> {
        let segments = import.path();
        let Some(name) = segments.first() else {
            return Ok(None);
        };
        let owner = self.owner(importer);
        let relative = segments.iter().collect::<PathBuf>();
        if owner.is_none()
            && let Some((root, own)) = &self.package_identity
            && own == name
        {
            let file = self.package_source(root, &relative, targeted)?;
            return if file.is_file() {
                file.canonicalize().map(Some).map_err(|e| e.to_string())
            } else {
                Ok(None)
            };
        }
        let Some(package) = self.components(name).next() else {
            return Ok(None);
        };
        let internal = owner.is_some_and(|p| p.requirement.name == *name);
        if !internal {
            let direct = owner.map_or(&self.requirements, |p| &p.package.requires);
            if !direct.iter().any(|r| r.name == *name) {
                return Err(format!(
                    "Package {name} is not a direct dependency of this module"
                ));
            }
            let module = segments.join("::");
            if !packages::is_public(&package.package.public, &module) {
                return Err(format!("Cannot import non-public library module: {module}"));
            }
        }

        let mut found = None;
        let mut expected = Vec::new();
        let ambiguous = |left: &Path, right: &Path| {
            format!(
                "Ambiguous package module {}: {} and {}",
                segments.join("::"),
                left.display(),
                right.display()
            )
        };
        for part in self.components(name) {
            let file = if part.target.is_some() {
                part.symbols
                    .join(&relative)
                    .with_extension(mlc_manifest::SYMBOL_EXTENSION)
            } else {
                self.package_source(&part.root, &relative, targeted)?
            };
            if file.is_file() {
                if let Some((_, other)) = found.replace((part, file.clone())) {
                    return Err(ambiguous(&other, &file));
                }
            }
            expected.push(file);
        }
        if let Some((part, path)) = found {
            // A binary target must not silently shadow a portable source module.
            if targeted
                && part.target.is_some()
                && let Some(source) = self.components(name).find(|p| p.target.is_none())
            {
                let portable = self.package_source(&source.root, &relative, false)?;
                if portable.is_file() {
                    return Err(ambiguous(&path, &portable));
                }
            }
            return path.canonicalize().map(Some).map_err(|e| e.to_string());
        }
        if targeted || mlc_semantic::ast::builtins::BuiltinModule::for_import(segments).is_some() {
            return Ok(None);
        }
        let expected = expected
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join("\nExpected path: ");
        Err(format!(
            "Package module not found\nExpected path: {expected}"
        ))
    }
}
