use crate::ast::{
    AbstractSyntaxTree,
    config::FileId,
    statement::Statement,
    symbols::{ExportSymbol, PackageSymbolTable, Resolution, ResolveContext, ResolveScope},
    types::{CompileType, resolve_type},
};
use crate::diagnostic::{
    error::{CompileError, ErrorHandle, ErrorInfo, IllegalUseError},
    warning::WarningHandle,
};
use crate::parser::out::{TempPath, TempType};
use mlc_type::Lookup;

fn ast(id: usize, module: &str, source: &str) -> AbstractSyntaxTree {
    ast_with_imports(id, module, source, |_| None)
}

fn ast_with_imports(
    id: usize,
    module: &str,
    source: &str,
    upstream: impl Fn(&str) -> Option<String>,
) -> AbstractSyntaxTree {
    let tokens = crate::lexer::tokenize(source).unwrap();
    let (temp, errors) = crate::parser::parse(&tokens.tokens, source.len());
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    let file = format!("{module}.mml");
    let temp = temp.unwrap();
    let usings = crate::ast::symbols::UsingExpander::module(
        module,
        temp.iter().map(|(item, _)| item),
        upstream,
    )
    .unwrap();
    AbstractSyntaxTree::new(
        crate::ast::config::GlobalConfig::for_file(
            FileId::new(id),
            vec![],
            module.into(),
            file.clone(),
            ErrorHandle::new(file.clone()),
            WarningHandle::new(file),
        ),
        temp,
        usings,
    )
}
fn publish(package: &mut PackageSymbolTable, ast: &mut AbstractSyntaxTree) {
    ast.export(package);
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
}
fn analyze(package: &mut PackageSymbolTable, ast: &mut AbstractSyntaxTree) {
    ast.analysis(package);
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
}

mod access;
mod capability;
mod function_pointer;
mod instantiation;
mod operator_overload;
mod union;
mod visibility;
