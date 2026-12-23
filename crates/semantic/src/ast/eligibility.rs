use super::{
    Function,
    attribute::FuncAttribute,
    builtins::Builtin,
    config::{Config, FileId},
    linear::{CallGraph, Callable, Callee, ExprInst, Intrinsic, LinearBody},
    symbols::{PackageSymbolTable, PathSymbol, Resolution},
    types::{TypeLookup, unit_type::resource::releases},
};
use crate::ast::symbols::SymbolLookup;
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::TempPath;
use std::collections::{HashMap, HashSet};

/// Scan an EIR body once for the two independent policies. An implicit
/// resource release is a call even before codegen inserts it.
#[derive(Default)]
pub(super) struct Effects {
    pub edges: Vec<Callable>,
    pub impure: bool,
    pub rejection: Option<&'static str>,
}
impl Effects {
    pub fn of(body: &LinearBody, symbols: &(impl TypeLookup + ?Sized)) -> Self {
        let mut facts = Self::default();
        if body.mutable_global_span().is_some() {
            facts.impure = true;
            facts.rejection = Some("CTFE cannot access global val bindings");
        }
        facts
            .edges
            .extend(releases(body, symbols).into_iter().map(Callable::Function));
        for inst in body.instruction_stream() {
            match inst {
                ExprInst::Call {
                    callee: Callee::Indirect { .. },
                    ..
                } => {
                    facts.impure = true;
                    facts.rejection = Some("CTFE cannot make indirect calls");
                }
                ExprInst::Intrinsic {
                    op: Intrinsic::Atomic { .. },
                    ..
                } => {
                    facts.rejection = Some("CTFE cannot access atomic storage");
                }
                ExprInst::Intrinsic {
                    op: Intrinsic::Create { .. } | Intrinsic::Address { .. },
                    ..
                }
                | ExprInst::Call {
                    callee: Callee::Builtin(Builtin::Address),
                    ..
                } => {
                    facts.rejection = Some("CTFE cannot construct arbitrary addresses");
                }
                ExprInst::Call { callee, .. } => facts.edges.extend(Callable::from_call(callee)),
                _ => {}
            }
        }
        facts
    }
}

fn upstream(package: &PackageSymbolTable, owner: FileId, target: FileId) -> bool {
    let mut seen = HashSet::new();
    let mut pending = vec![owner];
    while let Some(file) = pending.pop() {
        if file == target {
            return true;
        }
        if seen.insert(file) {
            pending.extend(package.resolve_scope(file).imports);
        }
    }
    false
}

/// Query before linkage qualification. Late generic instances may be created
/// after the owning module was sealed, so inspect their actual implementations.
pub fn ctfe_eligible(package: &PackageSymbolTable, root: Callable) -> bool {
    let mut pending = vec![root];
    let mut seen = HashSet::new();
    while let Some(node) = pending.pop() {
        if !seen.insert(node) {
            continue;
        }
        let table = package.file(node.file()).unwrap();
        let name = match node {
            Callable::Function(id) => {
                let symbol = package.get_function(id, false);
                if symbol.attributes.iter().any(FuncAttribute::uses_c_abi) {
                    return false;
                }
                if let Some(builtin) = symbol.builtin() {
                    if builtin == Builtin::Address {
                        return false;
                    }
                    continue;
                }
                &symbol.name
            }
            Callable::Interface(id) => &package.get_interface(id, false).name,
        };
        if let Some(instance) = node.instance(table) {
            let Ok(body) = instance.eir() else {
                return false;
            };
            let facts = Effects::of(body, package);
            if facts.rejection.is_some() {
                return false;
            }
            for child in facts.edges {
                if !upstream(package, node.file(), child.file()) {
                    return false;
                }
                pending.push(child);
            }
        } else if !table.ctfe_eligibility.get(name).copied().unwrap_or(false) {
            return false;
        }
    }
    true
}

impl Callable {
    fn imported_pure(self, symbols: &dyn SymbolLookup) -> bool {
        let file = match self {
            Self::Function(id) => {
                if symbols
                    .get_function_regular(id)
                    .attributes
                    .contains(&FuncAttribute::Ffi)
                {
                    return true;
                }
                id.file_id()
            }
            Self::Interface(id) => id.file_id(),
        };
        symbols
            .symbols_in(file)
            .purity(self.name(symbols))
            .copied()
            .unwrap_or(false)
    }
}

/// Compute Pure and CTFE facts on the same EIR call graph. Propagate failures backwards
/// so a recursive component cannot cache a premature success.
pub(super) fn check(config: &mut Config, symbols: &mut dyn Resolution, functions: &[Function]) {
    let Ok(init) = symbols.current_symbols().initializers() else {
        return;
    };
    let mut graph = CallGraph::default();
    let mut exports = Vec::new();
    for f in functions {
        if f.eir().is_err() {
            continue;
        }
        let node = graph.insert(f);
        let exported = match node {
            Callable::Function(id) => symbols.get_function_regular(id).exported,
            Callable::Interface(id) => symbols.get_interface_regular(id).exported,
        };
        if exported {
            exports.push(node);
        }
    }
    // A local function can become part of the public surface via an exported alias.
    for alias in symbols.current_symbols().exported_usings() {
        let path = TempPath {
            segments: alias.split("::").map(str::to_owned).collect(),
        };
        let node = match symbols.resolve_path(config, &path, None) {
            Some(PathSymbol::Function {
                index,
                generic: false,
            }) => Callable::Function(index),
            Some(PathSymbol::Interface {
                index,
                generic: false,
            }) => Callable::Interface(index),
            _ => continue,
        };
        if graph.body(node).is_some() {
            exports.push(node);
        }
    }
    let mut pending: Vec<_> = functions.iter().map(Callable::of).collect();
    let mut reads = Vec::new();
    for stmt in init.body.statements() {
        if let crate::ast::linear::Stmt::Assign { right, .. } = stmt {
            reads.push(*right);
        } else {
            crate::ast::linear::visitor::visit_expressions(std::slice::from_ref(stmt), &mut |e| {
                reads.push(e)
            });
        }
    }
    for rhs in reads {
        if let Some(span) = init.body.global_read(rhs) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::GlobalValDependency),
                span,
            );
            return;
        }
    }
    pending.extend(
        init.body
            .calls()
            .filter_map(|call| Callable::from_call(call.callee)),
    );
    let mut seen = HashSet::new();
    let mut callers: HashMap<Callable, Vec<Callable>> = HashMap::new();
    let mut failures = vec![];
    let mut rejected = HashMap::new();
    while let Some(node) = pending.pop() {
        if !seen.insert(node) {
            continue;
        }
        let (attributes, builtin) = match node {
            Callable::Function(id) => {
                let f = symbols.get_function_regular(id);
                (&f.attributes, f.builtin())
            }
            Callable::Interface(id) => (&symbols.get_interface_regular(id).attributes, None),
        };
        if attributes.iter().any(FuncAttribute::uses_c_abi) {
            rejected.insert(node, ("const functions cannot call C functions", None));
        }
        let instance;
        let body = if let Some(body) = graph.body(node) {
            body
        } else if let Some(f) = symbols.symbols_in(node.file()).instance(node) {
            instance = f;
            let Ok(body) = instance.eir() else {
                failures.push(node);
                rejected.insert(node, ("Invalid CTFE instance", None));
                continue;
            };
            body
        } else {
            if !node.imported_pure(symbols) {
                failures.push(node);
            }
            let valid = builtin.map_or_else(
                || {
                    symbols
                        .symbols_in(node.file())
                        .ctfe_eligibility(node.name(symbols))
                        .copied()
                        .unwrap_or(false)
                },
                |b| b != crate::ast::builtins::Builtin::Address,
            );
            if !valid {
                rejected
                    .entry(node)
                    .or_insert(("CTFE implementation unavailable or ineligible", None));
            }
            continue;
        };
        let effects = Effects::of(body, symbols);
        if effects.impure {
            failures.push(node);
        }
        if let Some(reason) = effects.rejection {
            rejected.insert(node, (reason, None));
        }
        for child in effects.edges {
            callers.entry(child).or_default().push(node);
            pending.push(child);
        }
    }
    let mut blocked: Vec<_> = rejected.keys().copied().collect();
    while let Some(node) = blocked.pop() {
        let reason = rejected[&node].0;
        for &parent in callers.get(&node).into_iter().flatten() {
            if let std::collections::hash_map::Entry::Vacant(e) = rejected.entry(parent) {
                e.insert((reason, Some(node)));
                blocked.push(parent);
            }
        }
    }
    for f in functions {
        let node = Callable::of(f);
        let name = node.name(symbols).to_owned();
        symbols
            .edit_symbols()
            .set_ctfe_eligibility(name, !rejected.contains_key(&node));
        if let Callable::Function(id) = node
            && symbols.get_function_regular(id).constant
            && let Some(&(reason, _)) = rejected.get(&node)
        {
            let mut chain = vec![node.name(symbols)];
            let mut at = node;
            while let Some(next) = rejected[&at].1 {
                chain.push(next.name(symbols));
                at = next;
            }
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                    reason: format!("{reason}: {}", chain.join(" -> ")),
                }),
                symbols.get_function_regular(id).span,
            );
        }
    }
    if config.ctfe_worker() {
        return;
    }
    let mut impure = HashSet::new();
    while let Some(node) = failures.pop() {
        if impure.insert(node) {
            failures.extend(callers.remove(&node).unwrap_or_default());
        }
    }
    let init = symbols.current_symbols().initializers().as_ref().unwrap();
    for call in init.body.calls() {
        let (callee, span) = (call.callee, call.span);
        if let Callee::Function(id) = callee
            && symbols.get_function_regular(*id).constant
        {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                    reason: "const functions cannot be called at runtime".into(),
                }),
                span,
            );
            continue;
        }
        let name = match Callable::from_call(callee) {
            Some(node) if impure.contains(&node) => node.name(symbols),
            None if matches!(callee, Callee::Indirect { .. }) => "function pointer",
            _ => continue,
        };
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::ImpureInitializer { name: name.into() }),
            span,
        );
    }
    for node in exports {
        let name = node.name(symbols).to_owned();
        symbols
            .edit_symbols()
            .set_purity(name, !impure.contains(&node));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{AbstractSyntaxTree, config::Config};
    use crate::diagnostic::{error::ErrorHandle, warning::WarningHandle};

    fn analyze(package: &mut PackageSymbolTable, id: usize, name: &str, text: &str) -> Config {
        let config = Config::new(
            FileId::new(id),
            vec![],
            name.into(),
            name.into(),
            ErrorHandle::new(name.into()),
            WarningHandle::new(name.into()),
        );
        let lexed = crate::lexer::tokenize(text).unwrap();
        let (module, errors) = crate::parser::parse(&lexed.tokens, text.len());
        assert!(errors.is_empty(), "{errors:?}");
        let mut ast = AbstractSyntaxTree::new(config, module.unwrap(), Default::default());
        ast.export(package);
        ast.analysis(package);
        ast.config
    }

    #[test]
    fn recursive_components_and_private_helpers_propagate_to_importers() {
        let mut package = PackageSymbolTable::new();
        let a = analyze(
            &mut package,
            1,
            "a",
            "global val g = 1; func helper()->i32{return g;} export func bad()->i32{return helper();} export func good()->i32{return good();}",
        );
        assert!(!a.is_poisoned(), "{:?}", a.error_handle());
        let table = &package.file(FileId::new(1)).unwrap().ctfe_eligibility;
        assert!(table["good"]);
        assert!(!table["helper"]);
        assert!(!table["bad"]);
        package.set_imports(FileId::new(2), [FileId::new(1)]);
        let b = analyze(
            &mut package,
            2,
            "b",
            "import a; export const func test()->i32{return a::bad();}",
        );
        assert!(b.is_poisoned());
        assert!(
            format!("{:?}", b.error_handle()).contains("ineligible"),
            "{:?}",
            b.error_handle()
        );
    }
}
