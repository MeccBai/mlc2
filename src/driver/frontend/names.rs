//! Linkage naming is a lowering concern; semantic arena keys remain unchanged.
use mlc_builder::plan::BuildPlan;
use mlc_semantic::ast::{
    arena::{FuncIndex, InterfaceIndex},
    attribute::FuncAttribute,
    config::FileId,
    function::{FuncSymbol, InterfaceSymbol},
    symbols::PackageSymbolTable,
};

#[derive(Default)]
struct ModuleNames {
    functions: Vec<(FuncIndex, FuncSymbol)>,
    interfaces: Vec<(InterfaceIndex, InterfaceSymbol)>,
    handlers: Vec<Result<String, String>>,
}

pub(super) fn qualify(
    package: &mut PackageSymbolTable,
    plan: &BuildPlan,
    embedded: bool,
) -> Result<(), String> {
    let modules = super::ordered_map(&plan.targets, |target| {
        let mut names = ModuleNames::default();
        let Some(file) = package.file(FileId::from_target(target.id.0)) else {
            assert!(package.ctfe_worker, "analyzed file");
            return names;
        };
        for (_, index, symbol) in file.functions.entries() {
            if embedded {
                let mut interrupts =
                    symbol
                        .attributes
                        .iter()
                        .filter_map(|attribute| match attribute {
                            FuncAttribute::Interrupt(name) => Some(name.clone()),
                            _ => None,
                        });
                if let Some(name) = interrupts.next() {
                    if interrupts.next().is_some()
                        || !symbol.params.is_empty()
                        || symbol.ret_type.is_some()
                    {
                        names.handlers.push(Err(format!(
                            "Interrupt handler {} requires one interrupt attribute and a void signature with no parameters",
                            symbol.name
                        )));
                        return names;
                    }
                    names.handlers.push(Ok(name.clone()));
                    let mut linked = symbol.clone();
                    linked.name = name;
                    linked.attributes.insert(FuncAttribute::Cabi);
                    names.functions.push((index, linked));
                    continue;
                }
            }
            if !symbol.attributes.iter().any(FuncAttribute::uses_c_abi)
                && let Some(name) = qualified(&target.module_name, &symbol.name)
            {
                let mut linked = symbol.clone();
                linked.name = name;
                names.functions.push((index, linked));
            }
        }
        for (_, index, symbol) in file.interfaces.entries() {
            if !symbol.attributes.iter().any(FuncAttribute::uses_c_abi)
                && let Some(name) = qualified(&target.module_name, &symbol.name)
            {
                let mut linked = symbol.clone();
                linked.name = name;
                names.interfaces.push((index, linked));
            }
        }
        names
    });
    let mut handlers = std::collections::HashSet::new();
    let mut functions =
        std::collections::HashMap::with_capacity(modules.iter().map(|m| m.functions.len()).sum());
    let mut interfaces =
        std::collections::HashMap::with_capacity(modules.iter().map(|m| m.interfaces.len()).sum());
    // Replay invalid signatures and cross-module duplicates in declaration order.
    for module in modules {
        for handler in module.handlers {
            let name = handler?;
            if !handlers.insert(name.clone()) {
                return Err(format!("Duplicate interrupt handler symbol: {name}"));
            }
        }
        functions.extend(module.functions);
        interfaces.extend(module.interfaces);
    }
    package.install_linkage(functions, interfaces);
    Ok(())
}

fn qualified(module: &str, name: &str) -> Option<String> {
    (!name
        .strip_prefix(module)
        .is_some_and(|tail| tail.starts_with("::")))
    .then(|| format!("{module}::{name}"))
}

#[test]
fn qualification_keeps_semantic_declarations_intact() {
    use mlc_builder::frontend::{Mode, Pipeline};
    let root = tempfile::tempdir().unwrap();
    let entry = root.path().join("main.mml");
    std::fs::write(&entry, "func main()->i32{return 0;}").unwrap();
    let plan = BuildPlan::discover(
        &entry,
        &mlc_builder::plan::ImportResolver { lib_dirs: vec![] },
    )
    .unwrap();
    let mut modules = Pipeline::load(&plan, mlc_manifest::Target::default().triplet()).unwrap();
    let mut package = PackageSymbolTable::new();
    let pipeline = Pipeline::new(&plan, Default::default(), Mode::Compile);
    let ast = pipeline.export(
        &mut package,
        plan.entry,
        modules.remove(&plan.entry.0).unwrap(),
        entry.to_string_lossy().into_owned(),
        false,
        |_| {},
    );
    assert!(!ast.config.is_poisoned());
    let id = ast.config.file_id();
    let (_, index, original) = package
        .file(id)
        .unwrap()
        .functions
        .entries()
        .find(|(_, _, symbol)| symbol.name == "main")
        .unwrap();
    let original = original.clone();
    qualify(&mut package, &plan, false).unwrap();
    assert_eq!(package.get_function(index, false).name, "main::main");
    assert_eq!(package.file(id).unwrap().functions.get(index), &original);
}
