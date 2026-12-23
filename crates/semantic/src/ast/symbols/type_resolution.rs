use super::SymbolLookup;
pub(crate) fn generic_unit(
    config: &crate::ast::Config,
    path: &String,
    symbols: &(impl SymbolLookup + ?Sized),
) -> Option<crate::ast::generic::UnitIndex> {
    let (table, config) = symbols
        .lexical_symbols()
        .unwrap_or((symbols.current_symbols(), config));
    let lookup = |name: &String| {
        table
            .unit_by_name(&config.symbol_name(name))
            .or_else(|| table.unit_by_name(name))
            .or_else(|| match symbols.named_export(config, name) {
                Some(crate::ast::symbols::ExportSymbol::GenericUnit(index)) => Some(index),
                _ => None,
            })
    };
    lookup(path)
        .or_else(|| {
            symbols
                .using_target(config, path)
                .and_then(|target| lookup(&target))
        })
        // A reflected concrete receiver can belong to the binding module.
        .or_else(|| {
            symbols
                .lexical_symbols()
                .and_then(|_| symbols.current_symbols().unit_by_name(path))
        })
}
