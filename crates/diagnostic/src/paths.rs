use std::borrow::Cow;

/// Hide Windows extended-length prefixes in presentation text, retaining canonical paths internally.
pub fn display_paths(text: &str) -> Cow<'_, str> {
    const PREFIX: &str = r"\\?\";
    if !text.contains(PREFIX) {
        return Cow::Borrowed(text);
    }
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find(PREFIX) {
        output.push_str(&rest[..index]);
        rest = &rest[index + PREFIX.len()..];
        if let Some(unc) = rest.strip_prefix(r"UNC\") {
            output.push_str(r"\\");
            rest = unc;
        } else if !(rest.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && rest.as_bytes().get(1) == Some(&b':')
            && rest.as_bytes().get(2) == Some(&b'\\'))
        {
            output.push_str(PREFIX);
        }
    }
    output.push_str(rest);
    Cow::Owned(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalizes_all_embedded_drive_and_unc_paths_without_changing_other_text() {
        assert_eq!(display_paths("plain message"), "plain message");
        assert_eq!(
            display_paths(r"\\?\C:\Users\用户01\main.mml"),
            r"C:\Users\用户01\main.mml"
        );
        assert_eq!(
            display_paths(r"\\?\UNC\server\share\main.mml"),
            r"\\server\share\main.mml"
        );
        assert_eq!(
            display_paths(
                "import not found\n  \\\\?\\C:\\main.mml\n  \\\\?\\UNC\\server\\main.sym"
            ),
            "import not found\n  C:\\main.mml\n  \\\\server\\main.sym"
        );
        assert_eq!(
            display_paths(r"literal \\?\example"),
            r"literal \\?\example"
        );
    }
}
