//! LLVM's Windows response-file syntax for oversized linker and archiver invocations.
use std::{
    ffi::OsString,
    io,
    path::Path,
    process::{Command, Output},
};

pub(super) fn run(command: &Command, staging: &Path) -> io::Result<Output> {
    let path = staging.join("link.rsp");
    let mut contents = String::new();
    for arg in command.get_args() {
        let arg = arg.to_str().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "Non-Unicode linker argument")
        })?;
        quote(&mut contents, arg);
    }
    std::fs::write(&path, contents)?;
    let mut response = OsString::from("@");
    response.push(path);
    Command::new(command.get_program()).arg(response).output()
}

fn quote(out: &mut String, arg: &str) {
    out.push('"');
    let mut slashes = 0;
    for c in arg.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        // A quote consumes one escape and halves its preceding backslashes.
        let count = if c == '"' { 2 * slashes + 1 } else { slashes };
        out.extend(std::iter::repeat_n('\\', count));
        slashes = 0;
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', 2 * slashes));
    out.push_str("\"\n");
}

#[test]
fn quotes_empty_unicode_and_embedded_quotes() {
    let mut text = String::new();
    for arg in ["", "C:\\a b\\路径\\", "a\\\"b"] {
        quote(&mut text, arg);
    }
    assert_eq!(text, "\"\"\n\"C:\\a b\\路径\\\\\"\n\"a\\\\\\\"b\"\n");
}

#[test]
fn oversized_command_is_retried_with_one_response_file() {
    let stage = tempfile::tempdir().unwrap();
    // The test harness treats the response filename as a nonmatching filter.
    let mut command = Command::new(std::env::current_exe().unwrap());
    let long_arg = "a directory\\source.obj".repeat(2000);
    command.arg(&long_arg);
    super::run_linker(&mut command, stage.path(), |_| {}).unwrap();
    let text = std::fs::read_to_string(stage.path().join("link.rsp")).unwrap();
    assert_eq!(text, format!("\"{long_arg}\"\n"));
}
