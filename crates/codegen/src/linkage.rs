//! Compact LLVM names without changing semantic identities or C symbols.
use std::{borrow::Cow, cell::RefCell, collections::HashMap};

const LIMIT: usize = 128;

// Bound retention across builds and avoid a shared lock between CGU workers.
thread_local! {
    static NAMES: RefCell<HashMap<String, String>> = RefCell::default();
}

pub(super) fn name(symbol: &str) -> Cow<'_, str> {
    if symbol.len() <= LIMIT + 2 || !symbol.contains('<') {
        return Cow::Borrowed(symbol);
    }
    NAMES.with_borrow_mut(|cache| {
        if let Some(short) = cache.get(symbol) {
            return Cow::Owned(short.clone());
        }
        let Some(short) = compact(symbol) else {
            return Cow::Borrowed(symbol);
        };
        if cache.len() == 1024 {
            cache.clear();
        }
        cache.insert(symbol.to_owned(), short.clone());
        Cow::Owned(short)
    })
}

// Hash each outer argument list as written, before any nested shortening.
// A receiver and its method can each have an independent argument list.
fn compact(symbol: &str) -> Option<String> {
    let mut out = String::new();
    let mut start = 0;
    let mut depth = 0;
    let mut copied = 0;
    for (i, byte) in symbol.bytes().enumerate() {
        match byte {
            b'<' => {
                if depth == 0 {
                    start = i + 1;
                }
                depth += 1;
            }
            // A function type inside the list can contain an arrow.
            b'>' if depth > 0 && symbol.as_bytes()[i - 1] != b'-' => {
                depth -= 1;
                if depth == 0 && i - start > LIMIT {
                    let digest = blake3::hash(&symbol.as_bytes()[start..i]);
                    out.push_str(&symbol[copied..start]);
                    out.push('$');
                    out.push_str(&digest.to_hex()[..32]);
                    copied = i;
                }
            }
            _ => {}
        }
    }
    if copied == 0 {
        return None;
    }
    out.push_str(&symbol[copied..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_argument_bytes_count() {
        let path = "module::".repeat(32);
        let args = "é".repeat(64);
        let symbol = format!("{path}Owner<{args}>::method<{args}>");
        assert!(matches!(name(&symbol), Cow::Borrowed(_)));
        let long = format!("{args}x");
        let hash = blake3::hash(long.as_bytes()).to_hex();
        assert_eq!(
            name(&format!("{path}Owner<{long}>::method<i32>")),
            format!("{path}Owner<${}>::method<i32>", &hash[..32])
        );
    }

    #[test]
    fn nested_types_and_function_arrows_preserve_suffixes() {
        let args = format!("Map<func(i32)->Vec<{}>,u64>", "X".repeat(140));
        let symbol = format!("Owner<{args}>::method<{args}>::deconstruct");
        let hash = blake3::hash(args.as_bytes()).to_hex();
        let expected = format!("Owner<${0}>::method<${0}>::deconstruct", &hash[..32]);
        assert_eq!(name(&symbol), expected);
        assert_eq!(name(&symbol), expected);
        assert_eq!(name(&expected), expected);
    }
}
