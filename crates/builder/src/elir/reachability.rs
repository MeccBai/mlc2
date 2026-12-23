use mlc_semantic::ast::{
    Function,
    attribute::FuncAttribute,
    config::FileId,
    linear::{CallGraph, Callable},
    symbols::{ExportSymbol, PackageSymbolTable},
    types::{CompileType, unit_type::resource::DropAction},
};
use std::collections::HashSet;

pub struct Reachable(HashSet<Callable>);

impl Reachable {
    pub fn contains(&self, function: &Function) -> bool {
        self.0.contains(&Callable::of(function))
    }
}

/// Compute one closure over module bodies and the supplementary instance object.
/// Unoptimized definitions must remain roots because their callers survive intact.
pub fn reachable<'a>(
    functions: impl Iterator<Item = (&'a Function, bool)>,
    package: &PackageSymbolTable,
    entry_file: Option<FileId>,
    macro_providers: impl IntoIterator<Item = FileId>,
) -> Reachable {
    let mut pending = Vec::new();
    let mut ordinary = Vec::new();
    let mut graph = CallGraph::default();
    for (function, keep) in functions {
        let key = graph.insert(function);
        if keep {
            pending.push(key);
        }
        // An instance inherits its template's visibility, but consumers
        // instantiate their own copies. Only actual references root this copy.
        if is_instance(package, function) {
            continue;
        }
        ordinary.push(key);
        let (exported, attributes, entry) = match key {
            Callable::Function(id) => {
                let symbol = package.get_function(id, false);
                let entry = entry_file == Some(id.file_id())
                    && (symbol.name == "main"
                        || package
                            .config(id.file_id())
                            .is_some_and(|config| symbol.name == config.symbol_name("main")));
                (symbol.exported, &symbol.attributes, entry)
            }
            Callable::Interface(id) => {
                let symbol = package.get_interface(id, false);
                (symbol.exported || symbol.public, &symbol.attributes, false)
            }
        };
        if exported
            || entry
            || attributes
                .iter()
                .any(|attr| matches!(attr, FuncAttribute::Cabi | FuncAttribute::Interrupt(_)))
        {
            pending.push(key);
        }
    }

    // Exported macros can introduce calls in a future consumer, after the
    // defining module's object has already been cached.
    let mut exported_templates: HashSet<_> = macro_providers.into_iter().collect();
    for (file_id, file) in package.arenas().iter() {
        for row in file.tables.values().flat_map(|table| &table.rows) {
            pending.extend(row.methods.iter().copied().map(Callable::Interface));
        }
        // Uninstantiated exported templates can still refer to private helpers
        // when a consumer instantiates them in another compilation.
        if file
            .generics
            .functions
            .entries()
            .any(|(_, _, symbol)| symbol.exported)
            || file
                .generics
                .interfaces
                .entries()
                .any(|(_, _, symbol)| symbol.exported)
        {
            exported_templates.insert(file_id);
        }
        let scope = package.resolve_scope(file_id);
        for name in &file.exported_usings {
            match package.lookup_in(name, &scope) {
                Some(ExportSymbol::Function {
                    index,
                    generic: false,
                }) => pending.push(Callable::Function(index)),
                Some(ExportSymbol::Interface {
                    index,
                    generic: false,
                }) => pending.push(Callable::Interface(index)),
                Some(
                    symbol @ (ExportSymbol::Function { generic: true, .. }
                    | ExportSymbol::Interface { generic: true, .. }),
                ) => {
                    exported_templates.insert(symbol.file_id());
                }
                _ => (),
            }
        }
        if let Ok(globals) = &file.global_initializers {
            pending.extend(globals.body.references());
        }
        for (_, _, ty) in file.types.entries() {
            if let CompileType::Unit(unit) = ty.unqualified(package)
                && let Some(DropAction::Release(policy)) = unit.drop_action()
                && let Some(release) = policy.bound_release()
            {
                pending.push(Callable::Function(release));
            }
        }
    }
    pending.extend(
        ordinary
            .into_iter()
            .filter(|symbol| exported_templates.contains(&symbol.file())),
    );
    Reachable(graph.reachable(pending))
}

pub fn is_instance(package: &PackageSymbolTable, function: &Function) -> bool {
    let key = Callable::of(function);
    key.is_instance(package.file(key.file()).expect("analyzed file"))
}
