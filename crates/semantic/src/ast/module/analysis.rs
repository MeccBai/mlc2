use super::*;
use crate::ast::function;
use crate::ast::symbols::SymbolLookup;
use mlc_symbols::resolution::SymbolLookup as _;
mod schedule;
#[derive(Clone)]
enum Job {
    Function(arena::FuncIndex, parser::out::TempScope),
    Interface(arena::InterfaceIndex, parser::out::TempScope),
}
impl Job {
    fn analyze(self, config: &mut Config, package: &mut PackageSymbolTable) -> Function {
        let mut symbols = package.resolve_context(config.file_id());
        let attributes = match &self {
            Self::Function(id, _) => &symbols.get_function_regular(*id).attributes,
            Self::Interface(id, _) => &symbols.get_interface_regular(*id).attributes,
        };
        let suppressed = attributes.contains(&crate::ast::attribute::FuncAttribute::NoWarning);
        config.with_warning_scope(suppressed, |config| match self {
            Self::Function(id, scope) => Function::Func(function::build_function(
                config,
                id,
                Some(scope),
                &mut symbols,
            )),
            Self::Interface(id, scope) => Function::Interface(function::build_interface(
                config,
                id,
                Some(scope),
                &mut symbols,
            )),
        })
    }
}

pub(super) fn parse(
    config: &mut Config,
    package: &mut PackageSymbolTable,
    mut pending: PendingBodies,
) -> Vec<Function> {
    let mut symbols = package.resolve_context(config.file_id());
    global_initializer::declare(config, &mut symbols, std::mem::take(&mut pending.globals));
    if config.is_poisoned() {
        return Vec::new();
    }
    crate::ast::gsir::verify::definitions(config, &mut symbols, &pending);
    if config.is_poisoned() {
        return Vec::new();
    }
    let jobs: Vec<_> = pending
        .functions
        .into_iter()
        .filter_map(|(id, scope)| match id {
            EnumBool::True(id) => Some(Job::Function(id, scope?)),
            _ => None,
        })
        .chain(
            pending
                .interfaces
                .into_iter()
                .filter_map(|(id, scope)| match id {
                    EnumBool::True(id) => Some(Job::Interface(id, scope?)),
                    _ => None,
                }),
        )
        .collect();
    let mut body = schedule::parallel(&jobs, config, package).unwrap_or_else(|| {
        let mut bodies = Vec::new();
        for job in jobs {
            if config.is_poisoned() {
                break;
            }
            bodies.push(job.analyze(config, package));
        }
        bodies
    });
    let mut symbols = package.resolve_context(config.file_id());
    let mut functions = symbols
        .current_symbols()
        .function_instances()
        .cloned()
        .collect::<Vec<_>>();
    functions.sort_by_key(|body| symbols.get_function_regular(body.symbol).name.clone());
    body.extend(functions.into_iter().map(Function::Func));
    let mut interfaces = symbols
        .current_symbols()
        .interface_instances()
        .cloned()
        .collect::<Vec<_>>();
    interfaces.sort_by_key(|body| symbols.get_interface_regular(body.symbol).name.clone());
    body.extend(interfaces.into_iter().map(Function::Interface));

    if !config.is_poisoned() {
        crate::ast::eligibility::check(config, &mut symbols, &body);
    }
    body
}
