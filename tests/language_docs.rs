mod support;
use std::{fs, process::Command};

#[test]
fn compile_time_entry_example_uses_a_separate_provider() {
    let document = include_str!("../docs/language/language.md").replace("\r\n", "\n");
    let section = document
        .split_once("例如，`math.mml`")
        .unwrap()
        .1
        .split_once("### 宿主环境")
        .unwrap()
        .0;
    let files = section
        .split("```mml\n")
        .skip(1)
        .map(|block| block.split_once("```").unwrap().0)
        .collect::<Vec<_>>();
    assert_eq!(files.len(), 2);
    let root = tempfile::tempdir().unwrap();
    for (name, text) in ["math.mml", "main.mml"].into_iter().zip(files) {
        fs::write(root.path().join(name), text).unwrap();
    }
    let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["ll", "main.mml"])
        .env("MLC", support::library())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

/// Every standalone language example must still pass the real CLI frontend
/// and LLVM text generation, including its imported declaration modules.
#[test]
fn standalone_language_documentation_examples_compile() {
    let document = include_str!("../docs/language/language.md");
    let lib = support::library();
    let mut example = None;
    let mut examples = Vec::new();
    for line in document.lines() {
        if line == "```mml standalone" {
            example = Some(String::new());
        } else if line == "```" {
            if let Some(source) = example.take() {
                examples.push(source);
            }
        } else if let Some(source) = &mut example {
            source.push_str(line);
            source.push('\n');
        }
    }
    assert!(examples.len() >= 20, "language reference lost its examples");
    for (index, source) in examples.iter().enumerate() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("main.mml"), source).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root.path())
            .args(["ll", "main.mml"])
            .env("MLC", &lib)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "Example {}:\n{source}\n{}",
            index + 1,
            String::from_utf8_lossy(&result.stderr)
        );
    }
}
