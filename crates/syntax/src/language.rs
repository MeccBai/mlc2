//! Definitions shared by temporary syntax and semantic ASTs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ValueType {
    Flex,
    Final,
    Constant,
}
impl ValueType {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Flex => "",
            Self::Final => "val ",
            Self::Constant => "const ",
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ImportModule {
    path: Vec<String>,
    export: bool,
}
impl ImportModule {
    pub fn new(path: Vec<String>, export: bool) -> Self {
        Self { path, export }
    }
    pub fn path(&self) -> &[String] {
        &self.path
    }
    pub fn exported(&self) -> bool {
        self.export
    }
}

pub const MACRO_DIAGNOSTIC_PREFIX: &str = "__mlc_macro_diagnostic_";

// '$' cannot occur in a user identifier.
pub const MACRO_BODY_PREFIX: &str = "__mlc_macro_$";

fn identifier(symbol: &str) -> &str {
    // Generic arguments can themselves contain qualified names.
    symbol
        .split('<')
        .next()
        .unwrap()
        .rsplit("::")
        .next()
        .unwrap()
}

pub fn is_macro_diagnostic(symbol: &str) -> bool {
    identifier(symbol).starts_with(MACRO_DIAGNOSTIC_PREFIX)
}

pub fn is_macro_body(symbol: &str) -> bool {
    identifier(symbol).starts_with(MACRO_BODY_PREFIX)
}

pub fn is_macro_internal(symbol: &str) -> bool {
    let name = identifier(symbol);
    name.starts_with(MACRO_BODY_PREFIX) || name.starts_with(MACRO_DIAGNOSTIC_PREFIX)
}
