//! Driver declarations belong to the host target's entry module.
use crate::{
    plan::{BuildPlan, TargetInput},
    project::TargetKind,
};
use mlc_diagnostic::{Diagnostic, Report};
use mlc_syntax::parser::out::TempGlobalStmt;
use std::collections::HashSet;
mod bindings;
pub mod generated;
pub mod immediate;
pub mod index;
pub mod reflection;
pub use bindings::visit_attributes;

/// Syntax already enforces exported, non-generic definitions. Placement and
/// uniqueness depend on the selected target and its resolved module graph.
pub fn validate_target(plan: &BuildPlan, kind: TargetKind) -> Result<(), Report> {
    validate_placement(plan, kind, false)
}

pub fn validate_placement(plan: &BuildPlan, kind: TargetKind, bound: bool) -> Result<(), Report> {
    let mut entry = false;
    let mut attributes = HashSet::new();
    let mut errors = Vec::new();
    for target in &plan.targets {
        let TargetInput::Source { module, text, .. } = &target.input else {
            continue;
        };
        for (item, span) in module {
            if !bound {
                bindings::validate(
                    module,
                    item,
                    &target.file,
                    text,
                    span.start..span.end,
                    &mut errors,
                );
            }
            let msg = match item {
                TempGlobalStmt::Driver(_) | TempGlobalStmt::DriverAttribute(_)
                    if kind != TargetKind::Driver || plan.entry != target.id =>
                {
                    "Driver functions and attribute declarations are only allowed in a driver target Entry".to_owned()
                }
                TempGlobalStmt::Driver(_) if entry => {
                    "Driver Entry requires exactly one exported driver function".to_owned()
                }
                TempGlobalStmt::Driver(_) => {
                    entry = true;
                    continue;
                }
                TempGlobalStmt::DriverAttribute(name) if !attributes.insert(name) => {
                    format!("Duplicate driver attribute {name}")
                }
                _ => continue,
            };
            errors.push(Diagnostic::error(msg).at(
                target.file.to_string_lossy(),
                text.as_str(),
                span.start..span.end,
            ));
        }
    }
    if kind == TargetKind::Driver && !entry && errors.is_empty() {
        return Err("Driver Entry requires exactly one exported driver function".into());
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(Report::new(errors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::GlobalConfig,
        packages::PackageType,
        paths::{HOST_TRIPLET, PathResolver},
        plan::ImportResolver,
        project::{BuildMode, ProjectFile, SafeConfig},
    };
    use std::fs;

    #[test]
    fn driver_profile_and_requirements_are_host_only() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let project = root.join("Project.toml");
        let cfg = "[Safe]\nDivide=false\nArrayBounds=false\n[Project]\nName='test'\nVersion='0.1.0'\nOutputDir='build'\nTriplet='other'\n[[Project.Targets]]\nName='derive'\nType='driver'\nProfile='debug'\n";
        fs::write(&project, cfg).unwrap();
        assert!(
            ProjectFile::load(root)
                .unwrap_err()
                .contains("requires Entry")
        );
        fs::write(&project,format!("{cfg}Entry='main.mml'\n[[Project.Targets.Requires]]\nName='other'\nVersion='1.0.0'\nType='Driver'")).unwrap();
        let paths = PathResolver::new(
            &root.join("mlc.exe"),
            root,
            Some("derive"),
            &GlobalConfig::default(),
        )
        .unwrap();
        assert_eq!(paths.mode, BuildMode::Release);
        assert_eq!(paths.triplet, HOST_TRIPLET);
        assert_eq!(paths.safe(), SafeConfig::default());
        assert_eq!(paths.requirements[0].kind, PackageType::Driver);
        assert_eq!(paths.requirements[0].linkage(), None);
    }

    #[test]
    fn driver_entry_ownership() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("main.mml");
        let plan = |text: &str| {
            fs::write(&path, text).unwrap();
            BuildPlan::discover(&path, &ImportResolver { lib_dirs: vec![] }).unwrap()
        };
        let entry =
            "export attribute regex; export driver func derive()->Code<Module> { return result; }";
        assert!(validate_target(&plan(entry), TargetKind::Driver).is_ok());
        assert!(validate_target(&plan(entry), TargetKind::Bin).is_err());
        assert!(validate_target(&plan("func helper() {}"), TargetKind::Driver).is_err());
        assert!(
            validate_target(
                &plan(&format!(
                    "{entry} export driver func extra()->Code<Module> {{ return result; }}"
                )),
                TargetKind::Driver
            )
            .is_err()
        );
        assert!(
            validate_target(
                &plan(&format!("{entry} export attribute regex;")),
                TargetKind::Driver
            )
            .is_err()
        );
        fs::write(tmp.path().join("other.mml"), entry).unwrap();
        assert!(
            validate_target(&plan("import other;"), TargetKind::Driver)
                .unwrap_err()
                .contains("only allowed")
        );
    }
}
