// Evaluate every condition, including those following a false one, to catch typos.
pub(crate) fn matches(triplet: &str, conditions: &[String]) -> Result<bool, String> {
    if conditions.is_empty() {
        return Ok(true);
    }
    let arch = triplet.split('-').next().unwrap_or_default();
    let os = triplet
        .split('-')
        .find_map(|part| match part {
            "windows" | "linux" | "none" => Some(part),
            "darwin" | "macos" => Some("macos"),
            _ => None,
        })
        .unwrap_or("unknown");
    let abi = triplet.rsplit('-').next().unwrap_or_default();
    let mut enabled = true;
    for condition in conditions {
        let (key, args) = condition
            .strip_suffix(')')
            .and_then(|s| s.split_once('('))
            .ok_or_else(|| format!("Expected target values for {condition}"))?;
        let (actual, allowed): (&str, &[&str]) = match key {
            "os" => (os, &["windows", "linux", "macos", "none"]),
            "arch" => (
                arch,
                &[
                    "x86_64",
                    "i686",
                    "aarch64",
                    "arm",
                    "armv7",
                    "armv7r",
                    "armv8",
                    "thumbv6m",
                    "thumbv7a",
                    "thumbv7em",
                    "thumbv7m",
                    "thumbv8m",
                ],
            ),
            "abi" => (abi, &["msvc", "gnu", "musl", "darwin", "eabi", "eabihf"]),
            _ => return Err(format!("Unknown target attribute {key}")),
        };
        let mut hit = false;
        for value in args.split(',') {
            let value = if key == "arch" && value == "x86" {
                "i686"
            } else {
                value
            };
            if !allowed.contains(&value) {
                return Err(format!("Unknown target {key} value: {value}"));
            }
            hit |= value == actual;
        }
        enabled &= hit;
    }
    Ok(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_before_imports_and_symbols() {
        let source = "#[os(linux,macos),arch(aarch64)]# import unix;
            #[os(windows), abi(msvc)]# func f(){}
            #[os(linux,macos)]# func f(){}
            #[os(windows)]# unit U {a:i32;};
            #[arch(aarch64)]# global const a=1;";
        let tokens = mlc_syntax::lexer::tokenize(source).unwrap();
        for (target, count) in [
            ("aarch64-apple-darwin", 3),
            ("x86_64-pc-windows-msvc", 2),
            ("x86_64-unknown-linux-gnu", 1),
        ] {
            let (module, _, errors) =
                mlc_syntax::parser::parse_filtered(&tokens.tokens, source.len(), |attrs| {
                    matches(target, attrs)
                });
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(module.unwrap().len(), count);
        }
        assert!(matches("x86_64-pc-windows-msvc", &["os(linuz)".into()]).is_err());
    }
}
