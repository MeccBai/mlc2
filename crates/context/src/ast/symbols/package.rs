use crate::ast::{
    config::{Config, FileId},
    linear::CompilerModel,
};
pub type PackageSymbolTable = mlc_symbols::target::TargetSymbols<CompilerModel>;
impl mlc_symbols::FileConfig for Config {
    fn file_id(&self) -> FileId {
        self.file_id()
    }
    fn symbol_prefix(&self) -> String {
        self.symbol_prefix()
    }
}
