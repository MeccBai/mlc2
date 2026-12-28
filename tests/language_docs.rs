mod support;
use std::{fs, path::Path, process::Command};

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
    let lib = support::library();
    let mut examples = std::collections::HashSet::new();
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/language");
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "md") {
            continue;
        }
        let document = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        for (offset, _) in document.match_indices("```mml standalone\n") {
            let line = document[..offset].lines().count() + 1;
            let source = document[offset..]
                .split_once('\n')
                .unwrap()
                .1
                .split_once("\n```")
                .expect("unclosed standalone example")
                .0;
            if !examples.insert(source.to_owned()) {
                continue;
            }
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
                "{}:{line}\n{source}\n{}",
                path.display(),
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
    assert!(examples.len() >= 60, "language reference lost its examples");
}
