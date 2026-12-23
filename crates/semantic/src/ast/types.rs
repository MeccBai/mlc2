pub use mlc_context::ast::types::*;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod layout_tests;

#[cfg(test)]
#[path = "types/lookup/tests.rs"]
mod lookup_tests;

#[cfg(test)]
#[path = "types/resolve/tests.rs"]
mod resolve_tests;

#[cfg(test)]
#[path = "types/ref_type/tests.rs"]
mod ref_type_tests;

#[cfg(test)]
#[path = "types/unit_type/tests.rs"]
mod unit_type_tests;
