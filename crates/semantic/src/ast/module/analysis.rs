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
    package: &mut PackageSymbolTable,
    modules: &mut [&mut AbstractSyntaxTree],
    publish: Option<&mut (dyn FnMut(&mut PackageSymbolTable) + Send)>,
) {
    let mut jobs = Vec::new();
    let mut owners = Vec::new();
    for ast in modules {
        ast.prepare(package);
        if ast.analyzed || ast.config.is_poisoned() {
            continue;
        }
        ast.analyzed = true;
        let Some(pending) = ast.pending.take() else {
            continue;
        };
        let owner = owners.len();
        prepare_jobs(&mut ast.config, package, pending, owner, &mut jobs);
        owners.push(&mut **ast);
    }
    schedule::run(jobs, &mut owners, package, publish);
    for ast in owners {
        if !ast.config.is_poisoned() {
            finish(&mut ast.config, package, &mut ast.body);
        }
        package.update_config(&ast.config);
    }
}

fn prepare_jobs(
    config: &mut Config,
    package: &mut PackageSymbolTable,
    mut pending: PendingBodies,
    owner: usize,
    jobs: &mut Vec<(usize, Job)>,
) {
    let mut symbols = package.resolve_context(config.file_id());
    global_initializer::declare(config, &mut symbols, std::mem::take(&mut pending.globals));
    if !config.is_poisoned() {
        crate::ast::gsir::verify::definitions(config, &mut symbols, &pending);
    }
    if config.is_poisoned() {
        return;
    }
    jobs.extend(
        pending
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
            .map(|job| (owner, job)),
    );
}

fn finish(config: &mut Config, package: &mut PackageSymbolTable, body: &mut Vec<Function>) {
    let mut symbols = package.resolve_context(config.file_id());
    let mut functions = symbols
        .current_symbols()
        .function_instances()
        .filter(|body| body.expansion.is_none())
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

    crate::ast::eligibility::check(config, &mut symbols, body);
}
