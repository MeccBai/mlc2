mod support;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};
struct Client {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
    refreshes: usize,
}
impl Client {
    fn new() -> Self {
        Self::with_refresh(false)
    }
    fn with_refresh(refresh: bool) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mlc-lsp"))
            .env("MLC", support::library())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut client = Self {
            child,
            input,
            output,
            next: 1,
            refreshes: 0,
        };
        let result = client.request(
            "initialize",
            json!({"capabilities":{"workspace":{"diagnostics":{"refreshSupport":refresh}}}}),
        );
        assert_eq!(result["capabilities"]["textDocumentSync"]["change"], 2);
        assert_eq!(result["capabilities"]["hoverProvider"], true);
        assert_eq!(result["capabilities"]["documentFormattingProvider"], true);
        client
    }
    fn send(&mut self, value: Value) {
        let data = serde_json::to_vec(&value).unwrap();
        write!(self.input, "Content-Length: {}\r\n\r\n", data.len()).unwrap();
        self.input.write_all(&data).unwrap();
        self.input.flush().unwrap();
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        loop {
            let mut length = 0;
            loop {
                let mut line = String::new();
                assert!(self.output.read_line(&mut line).unwrap() > 0, "LSP exited");
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.strip_prefix("Content-Length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut bytes = vec![0; length];
            self.output.read_exact(&mut bytes).unwrap();
            let response: Value = serde_json::from_slice(&bytes).unwrap();
            if response["method"] == "workspace/diagnostic/refresh" {
                self.refreshes += 1;
                self.send(json!({"jsonrpc":"2.0","id":response["id"],"result":null}));
                continue;
            }
            assert_eq!(response["id"], id);
            assert!(response.get("error").is_none(), "{response}");
            return response["result"].clone();
        }
    }
    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params}));
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn uri(path: &std::path::Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    if path.starts_with('/') {
        format!("file://{path}")
    } else {
        format!("file:///{path}")
    }
}
fn position(text: &str, name: &str) -> Value {
    let index = text.find(name).unwrap();
    let prefix = &text[..index];
    let start = prefix.rfind('\n').map_or(0, |i| i + 1);
    json!({"line":prefix.bytes().filter(|b|*b==b'\n').count(),"character":prefix[start..].encode_utf16().count()})
}
#[test]
fn saved_source_provides_hover_hints_definition_and_tokens() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    fs::write(root.path().join("types.mml"),"export unit Pair{pub value:i32;}export enum Color{Red,Blue}export union Number = i32 | f64;export func add(left:i32,right:i32)->i32{return left+right;}").unwrap();
    let text = "import types;\nfunc main()->i32 {\n var pair:types::Pair=types::Pair{1};\n var color:types::Color=types::Color::Red;\n var n:types::Number=types::Number{1};\n var answer=types::add(20,22);\n return answer;\n}";
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    let hover = client.request(
        "textDocument/hover",
        json!({"textDocument":{"uri":uri},"position":position(text,"answer=")}),
    );
    assert!(
        hover["contents"]["value"].as_str().unwrap().contains("i32"),
        "{hover}"
    );
    for name in ["Pair=", "Color=", "Number=", "add("] {
        let definition = client.request(
            "textDocument/definition",
            json!({"textDocument":{"uri":uri},"position":position(text,name)}),
        );
        assert!(
            definition["uri"].as_str().unwrap().ends_with("types.mml"),
            "{name}: {definition}"
        );
    }
    let hints=client.request("textDocument/inlayHint",json!({"textDocument":{"uri":uri},"range":{"start":{"line":0,"character":0},"end":{"line":10,"character":0}}}));
    assert!(
        hints
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["label"] == "left:"),
        "{hints}"
    );
    assert!(
        hints
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["label"] == "right:"),
        "{hints}"
    );
    let tokens = client.request(
        "textDocument/semanticTokens/full",
        json!({"textDocument":{"uri":uri}}),
    );
    assert!(!tokens["data"].as_array().unwrap().is_empty());
    assert!(!root.path().join("build/ctfe").exists());
    assert_eq!(client.request("shutdown", Value::Null), Value::Null);
    client.notify("exit", Value::Null);
    assert!(client.child.wait().unwrap().success());
}
#[test]
fn dirty_and_invalid_files_return_no_analysis_then_recover_on_save() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "func main()->i32{var answer=42;return answer;}";
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let params = json!({"textDocument":{"uri":uri},"position":position(text,"answer=")});
    let mut client = Client::new();
    assert!(
        client
            .request("textDocument/hover", params.clone())
            .is_object()
    );
    client.notify(
        "textDocument/didChange",
        json!({"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":"broken"}]}),
    );
    assert!(
        client
            .request("textDocument/hover", params.clone())
            .is_null()
    );
    client.notify("textDocument/didSave", json!({"textDocument":{"uri":uri}}));
    assert!(
        client
            .request("textDocument/hover", params.clone())
            .is_object()
    );
    for text in ["func main(){var x=;}", "func main(){\u{0001}}"] {
        fs::write(&path, text).unwrap();
        client.notify("textDocument/didSave", json!({"textDocument":{"uri":uri}}));
        assert!(
            client
                .request("textDocument/hover", params.clone())
                .is_null()
        );
    }
    fs::write(&path, text).unwrap();
    client.notify("textDocument/didSave", json!({"textDocument":{"uri":uri}}));
    assert!(client.request("textDocument/hover", params).is_object());
}

#[test]
fn editor_does_not_execute_ctfe_and_todo_fills_expected_types() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    fs::write(
        root.path().join("provider.mml"),
        "export const func spin()->i32{while(true){}return 1;}",
    )
    .unwrap();
    let text = "import provider;func missing()->f64{return todo();}func main()->i32{const answer=provider::spin();return answer;}";
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    let hover = client.request(
        "textDocument/hover",
        json!({"textDocument":{"uri":uri},"position":position(text,"answer=")}),
    );
    assert!(
        hover["contents"]["value"].as_str().unwrap().contains("i32"),
        "{hover}"
    );
    assert!(!root.path().join("build/ctfe").exists());
}

#[test]
fn utf16_positions_and_percent_encoded_paths_match_source_tokens() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("项目 😀");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("main.mml");
    let text = "func main()->i32{\n//😀\nvar answer=42;return answer;}";
    fs::write(&path, text).unwrap();
    let raw = uri(&path);
    let mut uri = String::new();
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || b"/:._-~".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    let mut client = Client::new();
    let hover = client.request(
        "textDocument/hover",
        json!({"textDocument":{"uri":uri},"position":position(text,"answer=")}),
    );
    assert!(
        hover["contents"]["value"].as_str().unwrap().contains("i32"),
        "{hover}"
    );
}

fn hover_value(client: &mut Client, uri: &str, text: &str, needle: &str) -> String {
    let value = client.request(
        "textDocument/hover",
        json!({"textDocument":{"uri":uri},"position":position(text,needle)}),
    );
    value["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("Missing hover for {needle}: {value}"))
        .to_string()
}
#[test]
fn builtin_module_preserves_function_and_enum_docs() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "import std::builtin;func main(){val os:std::builtin::System=std::builtin::host_os();val loc=std::builtin::source_location();if(std::builtin::is_debug()){std::builtin::abort();}}";
    fs::write(&path, text).unwrap();
    let mut client = Client::new();
    for (name, summary) in [
        ("System=", "Operating-system identifier"),
        ("host_os()", "compiler host operating system"),
        ("source_location()", "rendered source location"),
        ("is_debug()", "True for non-release builds"),
        ("abort()", "Terminate the program immediately"),
    ] {
        let doc = hover_value(&mut client, &uri(&path), text, name);
        assert!(doc.contains(summary), "{name}: {doc}");
    }
}

#[test]
fn memory_builtins_show_individual_safety_docs() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "import std::mem;#[unsafe]# func main(){var a:res=std::mem::alloc<i32>(1);var b:res=std::mem::null_alloc<i32>(1);val p=std::mem::address<i32>(8);std::mem::dealloc<i32>(a);}";
    fs::write(&path, text).unwrap();
    let mut client = Client::new();
    for (name, summary) in [
        ("alloc<i32>", "Initialize each"),
        ("null_alloc<i32>", "null sentinel"),
        ("address<i32>", "raw address"),
        ("dealloc<i32>", "consume its owner"),
    ] {
        let doc = hover_value(&mut client, &uri(&path), text, name);
        assert!(
            doc.contains(summary) && doc.contains("no direct memory safety checks"),
            "{doc}"
        );
    }
}

#[test]
fn display_short_types_const_bindings_and_complete_function_signatures() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    fs::write(
        root.path().join("types.mml"),
        "export unit Point{pub x:i32;}",
    )
    .unwrap();
    let text = "import types;func magnitude(point:types::Point)->i32{return point.x;}func main()->i32{const fixed=50;val immutable=50;var p:types::Point=types::Point{1};var array:[types::Point:1]=[p];return magnitude(p)+fixed+immutable;}";
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    assert_eq!(hover_value(&mut client, &uri, text, "fixed="), "const i32");
    assert_eq!(hover_value(&mut client, &uri, text, "fixed+"), "const i32");
    assert_eq!(hover_value(&mut client, &uri, text, "immutable="), "i32");
    assert_eq!(hover_value(&mut client, &uri, text, "immutable;}"), "i32");
    assert_eq!(hover_value(&mut client, &uri, text, "p:types"), "Point");
    let array = hover_value(&mut client, &uri, text, "array:");
    assert!(
        array.contains("Point") && !array.contains("types::"),
        "{array}"
    );
    assert_eq!(
        hover_value(&mut client, &uri, text, "magnitude(point"),
        "func magnitude(point: Point) -> i32"
    );
    assert_eq!(
        hover_value(&mut client, &uri, text, "magnitude(p)"),
        "func magnitude(point: Point) -> i32"
    );
}
#[test]
fn unused_constant_body_reports_borrow_at_definition_without_execution() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "export const func bad(x:i32)->i32 {\nvar y=x;\nval p=@y;\ny=2;\nreturn $p;\n}";
    fs::write(&path, text).unwrap();
    let mut client = Client::new();
    let diagnostics = client.request(
        "textDocument/diagnostic",
        json!({"textDocument":{"uri":uri(&path)}}),
    );
    let conflicts = diagnostics["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| {
            d["message"]
                .as_str()
                .is_some_and(|m| m.contains("Access conflicts with a live borrow"))
        })
        .collect::<Vec<_>>();
    assert_eq!(conflicts.len(), 1, "{diagnostics}");
    assert_eq!(conflicts[0]["range"]["start"]["line"], 3);
    assert!(!root.path().join("build/ctfe").exists());
}

#[test]
fn strict_reclassifies_project_warnings_on_cache_hits_and_in_the_editor() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let file = root.join("helper.mml");
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("app.mml"),
        "import helper;func main()->i32{return helper::read();}",
    )
    .unwrap();
    fs::write(
        &file,
        "#[no_warning]# func destroy(lock:$mut u64) {} export func read()->i32{var n=42;val p=@mut n;return $p;}",
    )
    .unwrap();
    let mut client = Client::new();
    for strict in [false, true, false] {
        fs::write(
            root.join("Project.toml"),
            format!(
                r#"[Project]
Name="demo"
Version="1.0.0"
OutputDir="build"
[[Project.Targets]]
Name="app"
Entry="app.mml"
Type="bin"
Strict={strict}
"#
            ),
        )
        .unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root)
            .env("MLC", support::library())
            .args(["build", "app", "--config", "config.toml"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), !strict, "{stderr}");
        let prefix = if strict { "error:" } else { "warning:" };
        assert!(
            stderr.contains(&format!("{prefix} Reference `p`")),
            "{stderr}"
        );
        let report = client.request(
            "textDocument/diagnostic",
            json!({"textDocument":{"uri":uri(&file)}}),
        );
        assert_eq!(report["items"].as_array().unwrap().len(), 1, "{report}");
        assert_eq!(
            report["items"][0]["severity"],
            if strict { 1 } else { 2 },
            "{report}"
        );
    }
}

#[test]
fn print_macro_reads_the_borrow_in_editor_analysis() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = r#"import std;
func main()->i32 {
    var t = std::sum!(1, 2, 3);
    std::println!("Sum: {}", t);
    val s = @mut t;
    std::println!("Sum: {}", s);
    return 0;
}"#;
    fs::write(&path, text).unwrap();
    let mut client = Client::new();
    let report = client.request(
        "textDocument/diagnostic",
        json!({"textDocument":{"uri":uri(&path)}}),
    );
    let items = report["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{report}");
    assert_eq!(items[0]["severity"], 2);
    assert_eq!(items[0]["range"]["start"], position(text, "s = @mut"));
    assert!(
        items[0]["message"]
            .as_str()
            .unwrap()
            .contains("Reference `s` is only read")
    );
}

#[test]
fn unnecessary_var_is_a_warning_on_the_binding() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "func main()->i32 { var answer=42; var n=0; n+=answer; return n; }";
    fs::write(&path, text).unwrap();
    let mut client = Client::new();
    let report = client.request(
        "textDocument/diagnostic",
        json!({"textDocument":{"uri":uri(&path)}}),
    );
    let items = report["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{report}");
    assert_eq!(items[0]["severity"], 2);
    assert_eq!(items[0]["range"]["start"], position(text, "answer="));
    assert!(items[0]["message"].as_str().unwrap().contains("Use `val`"));
}

#[test]
fn semantic_errors_return_diagnostics_without_discarding_all_results() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "func helper()->i32{return 1;}func main()->i32{var good=50;return unknown;}";
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    let diagnostics = client.request(
        "textDocument/diagnostic",
        json!({"textDocument":{"uri":uri}}),
    );
    assert_eq!(diagnostics["kind"], "full");
    assert!(
        diagnostics["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["severity"] == 1),
        "{diagnostics}"
    );
    assert_eq!(hover_value(&mut client, &uri, text, "good="), "i32");
    assert_eq!(
        hover_value(&mut client, &uri, text, "helper()"),
        "func helper() -> i32"
    );
    let fixed = text.replace("unknown", "good");
    fs::write(&path, &fixed).unwrap();
    client.notify("textDocument/didSave", json!({"textDocument":{"uri":uri}}));
    let clean = client.request(
        "textDocument/diagnostic",
        json!({"textDocument":{"uri":uri}}),
    );
    assert!(
        !clean["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["severity"] == 1),
        "{clean}"
    );
    fs::write(&path, "unit A{}unit A{}func main(){}").unwrap();
    client.notify("textDocument/didSave", json!({"textDocument":{"uri":uri}}));
    let duplicate = client.request(
        "textDocument/diagnostic",
        json!({"textDocument":{"uri":uri}}),
    );
    assert!(
        duplicate["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["severity"] == 1),
        "{duplicate}"
    );
}
#[test]
fn println_uses_source_macro_parameter_names_and_signature() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");

    let text = "import std;using println=std::println;func main(){println!(\"value={}\",50);}";
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    let hover = hover_value(&mut client, &uri, text, "println!(");
    assert!(hover.contains("Compile-time format pattern."), "{hover}");
    assert!(
        hover.contains("macro func println!(pattern: str"),
        "{hover}"
    );
    let hints=client.request("textDocument/inlayHint",json!({"textDocument":{"uri":uri},"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":text.len()}}}));
    assert!(
        hints
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["label"] == "pattern:"),
        "{hints}"
    );
    assert!(
        !hints.to_string().contains("__macro_arg") && !hints.to_string().contains("arg0:"),
        "{hints}"
    );
}

#[test]
fn semantic_tokens_distinguish_declarations_parameters_and_using_aliases() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let chain: String = (0..70)
        .map(|i| format!("using Link{i}=Link{};", i + 1))
        .collect();
    let text = &format!(
        "{chain}using Link70=Point;unit Point{{pub x:i32;}}enum Color{{Red,Blue}}union Number = i32 | f64;using P=Point;using callback=distance;func distance(point:P)->i32{{return point.x;}}func<T> identity(item:T)->T{{return item;}}generic Getter(S)=interface<R> S{{func get($self,offset:i32)->R;}}func main()->i32{{var p=P{{1}};return callback(p);}}"
    );
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    let result = client.request(
        "textDocument/semanticTokens/full",
        json!({"textDocument":{"uri":uri}}),
    );
    let data = result["data"].as_array().unwrap();
    assert!(!data.is_empty(), "{result}");
    let legend = [
        "namespace",
        "type",
        "class",
        "enum",
        "enumMember",
        "function",
        "method",
        "variable",
        "parameter",
        "property",
        "keyword",
        "string",
        "number",
        "comment",
        "operator",
        "typeParameter",
    ];
    let mut tokens = vec![];
    let (mut line, mut column) = (0u64, 0u64);
    for item in data.chunks_exact(5) {
        let delta = item[0].as_u64().unwrap();
        line += delta;
        column = if delta == 0 {
            column + item[1].as_u64().unwrap()
        } else {
            item[1].as_u64().unwrap()
        };
        tokens.push((
            line,
            column,
            item[2].as_u64().unwrap(),
            legend[item[3].as_u64().unwrap() as usize],
        ));
    }
    for (needle, expected) in [
        ("Point{", "class"),
        ("Color{", "enum"),
        ("Red,", "enumMember"),
        ("Number =", "type"),
        ("P=Point", "class"),
        ("Link0=Link1", "class"),
        ("callback=", "function"),
        ("distance(point", "function"),
        ("point:P", "parameter"),
        ("point.x", "parameter"),
        ("x:i32", "property"),
        ("identity(item", "function"),
        ("item:T", "parameter"),
        ("item;", "parameter"),
        ("T> identity", "typeParameter"),
        ("T)->T", "typeParameter"),
        ("S)=interface", "typeParameter"),
        ("R> S", "typeParameter"),
        ("R;}", "typeParameter"),
        ("self,offset", "parameter"),
        ("offset:i32", "parameter"),
        ("callback(p)", "function"),
        ("p=P", "variable"),
        ("P{1}", "class"),
    ] {
        let position = position(text, needle);
        let token = tokens
            .iter()
            .find(|t| {
                t.0 == position["line"].as_u64().unwrap()
                    && t.1 == position["character"].as_u64().unwrap()
            })
            .unwrap_or_else(|| panic!("Missing token for {needle}: {result}"));
        assert_eq!(token.3, expected, "{needle}");
    }
}

#[test]
fn implicit_self_receivers_are_parameters_at_declarations_and_references() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "export unit Point{pub x:i32;}impl Point { api func sq($mut self)->i32{return self->x*self->x;} api func get($self)->i32{return self->x;} api func<T> templated($mut self,value:T)->i32{return self->x;} }func main(){}";
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    let response = client.request(
        "textDocument/semanticTokens/full",
        json!({"textDocument":{"uri":uri}}),
    );
    let data = response["data"].as_array().unwrap();
    assert!(!data.is_empty(), "{response}");
    let mut tokens = vec![];
    let (mut line, mut column) = (0u64, 0u64);
    for item in data.chunks_exact(5) {
        let delta = item[0].as_u64().unwrap();
        line += delta;
        column = if delta == 0 {
            column + item[1].as_u64().unwrap()
        } else {
            item[1].as_u64().unwrap()
        };
        tokens.push((line, column, item[3].as_u64().unwrap()));
    }
    for (offset, _) in text.match_indices("self") {
        let token = tokens
            .iter()
            .find(|t| t.0 == 0 && t.1 == offset as u64)
            .unwrap_or_else(|| panic!("Missing self token at {offset}"));
        assert_eq!(
            token.2, 8,
            "self at {offset} must be parameter, not variable"
        );
    }
    let reference = text.find("return self").unwrap() + 7;
    let definition = client.request(
        "textDocument/definition",
        json!({"textDocument":{"uri":uri},"position":{"line":0,"character":reference}}),
    );
    assert_eq!(
        definition["range"]["start"]["character"],
        text.find("self").unwrap() as u64
    );
}

#[test]
fn missing_import_diagnostics_hide_windows_extended_path_prefixes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    fs::write(&path, "import std2;func main(){}").unwrap();
    let mut client = Client::new();
    let report = client.request(
        "textDocument/diagnostic",
        json!({"textDocument":{"uri":uri(&path)}}),
    );
    let message = report["items"][0]["message"].as_str().unwrap();
    assert!(message.contains("import std2 not found"), "{report}");
    assert!(message.contains("Expected paths:"), "{report}");
    assert!(!message.contains(r"\\?\"), "{report}");
    assert!(
        message.contains("std2.mml") && message.contains("std2.sym"),
        "{report}"
    );
}

#[test]
fn reflection_macro_binding_indexes_signature_without_expanding_body() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "import std::fmt; import std::meta; unit Point{pub x:i32;} macro<T> func impl_read!($self)->i32{static for member in std::meta::members_of<T>(){std::meta::assert(std::meta::require_check(member.type, std::fmt::Display));self->std::meta::replace(member.name);}return 0;} impl Point { pub func read($self)->i32=impl_read!<Point>(); } func main()->i32{var p=Point{1};return p.read();}";
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    let result = client.request(
        "textDocument/semanticTokens/full",
        json!({"textDocument":{"uri":uri}}),
    );
    let mut column = 0;
    let tokens: std::collections::HashMap<_, _> = result["data"]
        .as_array()
        .unwrap()
        .chunks_exact(5)
        .map(|entry| {
            column += entry[1].as_u64().unwrap() as usize;
            (column, entry[3].as_u64().unwrap())
        })
        .collect();
    for (needle, kind) in [
        ("T> func", 15),
        ("impl_read!($self)", 16),
        ("self)->i32{static", 8),
        ("members_of<T>", 5),
        ("assert(std", 5),
        ("Display));", 1),
        ("replace(member", 5),
        ("impl_read!<Point>", 16),
        ("read();", 6),
    ] {
        assert_eq!(
            tokens.get(&text.find(needle).unwrap()),
            Some(&kind),
            "{needle}: {result}"
        );
    }
}

#[test]
fn bom_files_open_with_bom_free_editor_coordinates() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "func main()->i32{var answer=42;return answer;}";
    fs::write(&path, format!("\u{feff}{text}")).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"text":text,"version":1}}),
    );
    let definition = client.request(
        "textDocument/definition",
        json!({"textDocument":{"uri":uri},"position":position(text,"answer;")}),
    );
    assert_eq!(
        definition["range"]["start"],
        position(text, "answer="),
        "{definition}"
    );
}

#[test]
fn hover_shows_documentation_for_imported_declarations() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let library = root.path().join("helpers.mml");
    let source = r#"doc { summary: "Doubles a number.", param @1: "Input value.", returns: "Twice the input." }
export func twice(x:i32)->i32{return x+x;}
"#;
    fs::write(&library, source).unwrap();
    let text = "import helpers;\nfunc main()->i32{return helpers::twice(21);}";
    fs::write(&path, text).unwrap();
    let mut client = Client::new();
    for (path, text, needle) in [(&library, source, "twice(x"), (&path, text, "twice(21")] {
        let hover = client.request(
            "textDocument/hover",
            json!({"textDocument":{"uri":uri(path)},"position":position(text,needle)}),
        );
        assert_eq!(hover["contents"]["kind"], "markdown", "{hover}");
        let value = hover["contents"]["value"].as_str().unwrap();
        for expected in [
            "func twice",
            "Doubles a number.",
            "Input value.",
            "Twice the input.",
        ] {
            assert!(value.contains(expected), "{hover}");
        }
    }
}

#[test]
fn syntax_diagnostic_points_at_the_unexpected_token() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "func main()->i32 {\r\n    var x = 1;\r\n    return );\r\n}\r\n";
    fs::write(&path, text).unwrap();
    let nested = root.path().join("nested");
    fs::create_dir(&nested).unwrap();
    let alternate = nested.join("..").join("main.mml");
    let mut client = Client::new();
    for path in [&path, &alternate] {
        let report = client.request(
            "textDocument/diagnostic",
            json!({"textDocument":{"uri":uri(path)}}),
        );
        let items = report["items"].as_array().unwrap();
        assert!(
            items.iter().any(|d| {
                d["severity"] == 1
                    && d["range"]["start"] == json!({"line":2,"character":11})
                    && d["range"]["end"] == json!({"line":2,"character":12})
            }),
            "{report}"
        );
    }
}

#[test]
fn module_paths_jump_to_the_resolved_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let directory = root.path().join("tools");
    fs::create_dir(&directory).unwrap();
    fs::write(
        directory.join("math.mml"),
        "export func twice(x:i32)->i32{return x+x;}",
    )
    .unwrap();
    let text = "import tools::math;\nfunc main()->i32{return tools::math::twice(21);}";
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    for needle in ["tools::math;", "math;", "tools::math::twice", "math::twice"] {
        let definition = client.request(
            "textDocument/definition",
            json!({"textDocument":{"uri":uri},"position":position(text,needle)}),
        );
        assert!(
            definition["uri"]
                .as_str()
                .is_some_and(|uri| uri.ends_with("/tools/math.mml")),
            "{needle}: {definition}"
        );
        assert_eq!(
            definition["range"]["start"],
            json!({"line":0,"character":0})
        );
    }
    let symbol = client.request(
        "textDocument/definition",
        json!({"textDocument":{"uri":uri},"position":position(text,"twice(21")}),
    );
    assert_eq!(
        symbol["range"]["start"],
        json!({"line":0,"character":12}),
        "{symbol}"
    );
}

#[cfg(windows)]
#[test]
fn driver_results_refresh_without_lsp_executing_the_provider() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("Project.toml"),
        r#"
[Project]
Name="demo"
Version="1.0.0"
OutputDir="products"
[[Project.Targets]]
Name="app"
Entry="app.mml"
Type="bin"
[[Project.Targets.Requires]]
Name="make"
Type="Driver"
Version="1.0.0"
[[Project.Targets]]
Name="make"
Entry="make.mml"
Type="driver"
Requires=[{Name="std",Version="Latest",Type="Source"}]
"#,
    )
    .unwrap();
    fs::write(root.join("config.toml"), "").unwrap();
    let provider = root.join("make.mml");
    let source = r#"import std::reflection;
import std::base;
export driver func generate()->std::reflection::Code<std::reflection::Function>{
    return std::reflection::Code<std::reflection::Function>{std::base::String::from("func generated()->i32 {return 0;}")};
}"#;
    fs::write(&provider, source).unwrap();
    let file = root.join("app.mml");
    let text = "import make;\ninject make::generate#();\nfunc main()->i32 {val value=generated(); return value;}";
    fs::write(&file, text).unwrap();
    let uri = uri(&file);
    let mut client = Client::with_refresh(true);
    let diagnostics = |client: &mut Client| {
        client.request(
            "textDocument/diagnostic",
            json!({"textDocument":{"uri":uri}}),
        )
    };
    let warn = |d: Value| {
        assert_eq!(d["items"].as_array().unwrap().len(), 1, "{d}");
        assert_eq!(d["items"][0]["severity"], 2, "{d}");
        assert_eq!(d["items"][0]["range"]["start"]["line"], 1, "{d}");
        assert!(
            d["items"][0]["message"]
                .as_str()
                .unwrap()
                .contains("mlc build"),
            "{d}"
        );
    };
    warn(diagnostics(&mut client));
    let out = root.join("products");
    assert!(!out.join("drivers").exists() && !out.join("driver-cache").exists());
    let build = || {
        let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root)
            .env("MLC", support::library())
            .args(["build", "app", "--config", "config.toml"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    build();
    let ready = diagnostics(&mut client);
    assert_eq!(ready["items"], json!([]), "{ready}");
    assert!(client.refreshes > 0);
    let def = client.request(
        "textDocument/definition",
        json!({"textDocument":{"uri":uri},"position":position(text,"generated()")}),
    );
    assert_eq!(def["range"]["start"]["line"], 1, "{def}");
    assert!(hover_value(&mut client, &uri, text, "value=").contains("i32"));
    fs::write(&provider, source.replace("return 0;", "return 42;")).unwrap();
    warn(diagnostics(&mut client));
    build();
    assert_eq!(diagnostics(&mut client)["items"], json!([]));
    let index = fs::read_dir(out.join("driver-cache/index"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&index, "bad cache").unwrap();
    warn(diagnostics(&mut client));
    assert_eq!(fs::read(&index).unwrap(), b"bad cache");
    build();
    assert_eq!(diagnostics(&mut client)["items"], json!([]));
    fs::write(&file, text.replace("generate#()", "generate#(1)")).unwrap();
    warn(diagnostics(&mut client));

    // Opening an imported module directly must use its consumer's Requires.
    let sub = root.join("sub.mml");
    let body = text.replace("func main()", "export func answer()");
    fs::write(&sub, &body).unwrap();
    fs::write(
        &file,
        "import sub; func main()->i32 {return sub::answer();}",
    )
    .unwrap();
    let sub_uri = crate::uri(&sub);
    warn(client.request(
        "textDocument/diagnostic",
        json!({"textDocument":{"uri":sub_uri}}),
    ));
    build();
    assert!(hover_value(&mut client, &sub_uri, &body, "value=").contains("i32"));
}

#[test]
fn formatting_uses_unsaved_text_and_utf16_ranges() {
    let mut client = Client::new();
    let doc = json!({"uri":"untitled:format.mml"});
    let request = json!({"textDocument":doc,"options":{"insertSpaces":true,"tabSize":4}});
    let source = "func f(){val s=\"😀\";}";
    client.notify(
        "textDocument/didChange",
        json!({"textDocument":doc,"contentChanges":[{"text":source}]}),
    );
    let edits = client.request("textDocument/formatting", request.clone());
    assert_eq!(
        edits[0]["range"]["end"],
        json!({"line":0,"character":source.encode_utf16().count()})
    );
    assert_eq!(edits[0]["newText"], mlc_formatter::format(source).unwrap());
    client.notify(
        "textDocument/didChange",
        json!({"textDocument":doc,"contentChanges":[{"text":edits[0]["newText"]}]}),
    );
    assert_eq!(
        client.request("textDocument/formatting", request),
        json!([])
    );
}

#[test]
fn unsaved_import_preserves_saved_consumer_analysis() {
    let root = tempfile::tempdir().unwrap();
    let provider = root.path().join("provider.mml");
    let main = root.path().join("main.mml");
    fs::write(&provider, "export func number()->i32{return 1;}").unwrap();
    let text = "import provider;func main(){val answer=provider::number();}";
    fs::write(&main, text).unwrap();
    let mut client = Client::new();
    let hover = json!({"textDocument":{"uri":uri(&main)},"position":position(text,"answer=")});
    let doc = json!({"uri":uri(&provider).replace("provider.mml","%70rovider.mml")});
    let jump = json!({"textDocument":{"uri":uri(&main)},"position":position(text,"number()")});
    assert!(
        client
            .request("textDocument/definition", jump.clone())
            .is_object()
    );
    client.notify("textDocument/didChange",json!({"textDocument":doc,"contentChanges":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"text":"\n\n"}]}));
    assert_eq!(
        client.request("textDocument/definition", jump.clone())["range"]["start"]["line"],
        2
    );
    let before = client.request("textDocument/hover", hover.clone());
    assert!(
        before["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("i32")
    );
    client.notify(
        "textDocument/didChange",
        json!({"textDocument":doc,"contentChanges":[{"text":"broken"}]}),
    );
    assert_eq!(client.request("textDocument/hover", hover.clone()), before);
    assert!(
        client
            .request("textDocument/definition", jump.clone())
            .is_null()
    );
    fs::write(&provider, "export func number()->bool{return true;}").unwrap();
    client.notify("textDocument/didSave", json!({"textDocument":doc}));
    assert!(client.request("textDocument/definition", jump).is_object());
    let after = client.request("textDocument/hover", hover);
    assert!(
        after["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("bool"),
        "{after}"
    );
}

#[test]
fn edits_track_saved_results_without_parsing_partial_code() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "func id(value:i32)->i32{return value;}\nfunc main()->i32{var answer=id(42);return answer;}";
    fs::write(&path, text).unwrap();
    let doc = json!({"uri":uri(&path)});
    let mut client = Client::new();
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri(&path),"text":text}}),
    );
    let start = position(text, "func id");
    let second = position(&format!("\n{text}"), "var");
    client.notify(
        "textDocument/didChange",
        json!({"textDocument":doc,"contentChanges":[
            {"range":{"start":start,"end":start},"text":"\n"},
            {"range":{"start":second,"end":second},"text":"😀("}
        ]}),
    );
    let live = format!("\n{}", text.replace("var", "😀(var"));
    let at = position(&live, "answer=");
    let jump = json!({"textDocument":doc,"position":position(&live,"answer;")});
    assert_eq!(
        client.request("textDocument/definition", jump.clone())["range"]["start"],
        at
    );
    assert_eq!(
        client.request(
            "textDocument/hover",
            json!({"textDocument":doc,"position":at})
        )["range"]["start"],
        at
    );
    let hints = client.request(
        "textDocument/inlayHint",
        json!({"textDocument":doc,"range":{"start":start,"end":{"line":4,"character":0}}}),
    );
    assert!(
        hints
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["position"] == position(&live, "42")),
        "{hints}"
    );
    let params = json!({"textDocument":doc});
    assert_eq!(
        client.request("textDocument/semanticTokens/full", params.clone())["data"][0],
        1
    );
    let report = client.request("textDocument/diagnostic", params);
    assert_eq!(report["items"][0]["range"]["start"]["line"], 2, "{report}");
    client.notify(
        "textDocument/didChange",
        json!({"textDocument":doc,"contentChanges":[{"text":live.replace("answer=","edited=")}]}),
    );
    assert!(
        client
            .request("textDocument/definition", jump.clone())
            .is_null()
    );
    client.notify(
        "textDocument/didChange",
        json!({"textDocument":doc,"contentChanges":[{"text":text}]}),
    );
    assert_eq!(
        client.request(
            "textDocument/definition",
            json!({"textDocument":doc,"position":position(text,"answer;")})
        )["range"]["start"],
        position(text, "answer=")
    );
}

#[test]
fn macro_failures_preserve_unrelated_semantics() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "unit P {pub x:i32;}\nimpl P { pub func foo($self)=missing!<P>(); }\nfunc main()->i32 {\n    broken!();\n    val answer=42;\n    return answer;\n}";
    fs::write(&path, text).unwrap();
    let doc = json!({"uri":uri(&path)});
    let mut client = Client::new();
    let report = client.request("textDocument/diagnostic", json!({"textDocument":doc}));
    for at in ["missing!", "broken!"] {
        assert!(
            report["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["range"]["start"] == position(text, at)),
            "{report}"
        );
    }
    let params = json!({"textDocument":doc,"position":position(text,"answer;")});
    let hover = client.request("textDocument/hover", params.clone());
    assert!(
        hover["contents"]["value"].as_str().unwrap().contains("i32"),
        "{hover}"
    );
    assert_eq!(
        client.request("textDocument/definition", params)["range"]["start"],
        position(text, "answer=")
    );
}

#[test]
fn reflected_return_alias_preserves_method_in_index() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "import std; import std::reflect; using _ = std::String; unit P {pub x:i32;} impl P { pub func format($self)->String=std::reflect::format!<P>(); } func main(){val p=P{1};val result=p.format();}";
    fs::write(&path, text).unwrap();
    let mut client = Client::new();
    let hover = client.request(
        "textDocument/hover",
        json!({"textDocument":{"uri":uri(&path)},"position":position(text,"result=")}),
    );
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("String")),
        "{hover}"
    );
}

#[test]
fn ordinary_module_inherits_its_importing_targets_packages() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("Project.toml"),
        r#"[Project]
Name="demo"
Version="1.0.0"
OutputDir="build"
[[Project.Targets]]
Name="other"
Entry="other.mml"
Type="bin"
[[Project.Targets]]
Name="app"
Entry="app.mml"
Type="bin"
Requires=[{Name="std",Version="Latest",Type="Source"}]
"#,
    )
    .unwrap();
    fs::write(root.join("other.mml"), "func main(){}").unwrap();
    fs::write(
        root.join("app.mml"),
        "import helper; func main(){helper::show();}",
    )
    .unwrap();
    let file = root.join("helper.mml");
    let text = r#"import std; export func show(){std::println!("hello");}"#;
    fs::write(&file, text).unwrap();
    let mut client = Client::new();
    let hover = hover_value(&mut client, &uri(&file), text, "println!(");
    assert!(hover.contains("macro func println!"), "{hover}");
}

#[test]
fn instance_diagnostic_nested_calls() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = r#"func<T> duplicate(x:T){val a=x;val b=x;}
func<T> wrap(x:T){duplicate(x);}
resource Token:i32 {null=-1;deconstruct=close(self);}
func close(n:i32){}
func main()->i32{
    val a:res<Token> = 7;
    val b:res<Token> = 8;
    wrap(a);
    wrap(b);
    return 0;
}"#;
    fs::write(&path, text).unwrap();
    let diagnostics = Client::new().request(
        "textDocument/diagnostic",
        json!({"textDocument":{"uri":uri(&path)}}),
    );
    let d = &diagnostics["items"][0];
    assert_eq!(d["range"]["start"]["line"], 7, "{diagnostics}");
    for (i, line) in [8, 1, 0].into_iter().enumerate() {
        assert_eq!(
            d["relatedInformation"][i]["location"]["range"]["start"]["line"], line,
            "{diagnostics}"
        );
    }
}

#[test]
fn hover_generic_anonymous_parameter() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = r#"import std;
func main() -> i32 {
    val inner = std::lambda((base:i32,x:i32)->i32{return base+x;},std::tuple!(10));
    val outer = std::lambda(
        func<F: std::Callable<i32, i32>>(f: F, x: i32) -> i32 {return f(x)*2;},
        std::tuple!(inner)
    );
    return outer(5);
}"#;
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    assert_eq!(hover_value(&mut client, &uri, text, "F, x:"), "F");
    let hints = client.request(
        "textDocument/inlayHint",
        json!({"textDocument":{"uri":uri},"range":{
            "start":{"line":0,"character":0},"end":{"line":8,"character":1}
        }}),
    );
    for name in ["outer =", "inner ="] {
        assert_eq!(hover_value(&mut client, &uri, text, name), "Lambda<...>");
        let mut end = position(text, name);
        end["character"] = json!(end["character"].as_u64().unwrap() + 5);
        assert!(
            hints
                .as_array()
                .unwrap()
                .iter()
                .any(|hint| { hint["position"] == end && hint["label"] == ": Lambda<...>" }),
            "{hints}"
        );
    }
}

#[test]
fn hover_shows_effective_source_slots() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = r#"func select(a: $i32, b: $i32, t: bool) -> $i32 {
    return if t { a } else { b };
}
func pick(a:'7 $i32,b:'3 $i32)->'3 $i32{return b;}
func read(a:$i32)->i32{return $a;}
func main()->i32 {
    val x=1;
    val y=2;
    return read(select(@x,@y,true)) + $pick(@x,@y);
}
unit View{pub n:i32;}
impl View { pub func get('7 $self,n:'9 $i32)->'7 $i32{return @self->n;} }"#;
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    let method = hover_value(&mut client, &uri, text, "get('7");
    assert!(
        method.contains("self: '0 $View, n: '1 $i32) -> '0 $i32"),
        "{method}"
    );
    for needle in ["select(a", "select(@"] {
        assert_eq!(
            hover_value(&mut client, &uri, text, needle),
            "func select(a: '0 $i32, b: '0 $i32, t: bool) -> '0 $i32"
        );
    }
    for needle in ["pick(a", "pick(@"] {
        assert_eq!(
            hover_value(&mut client, &uri, text, needle),
            "func pick(a: '0 $i32, b: '1 $i32) -> '1 $i32"
        );
    }
    assert_eq!(
        hover_value(&mut client, &uri, text, "read(select"),
        "func read(a: $i32) -> i32"
    );
}

#[test]
fn saved_project_check_refreshes_ctfe_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("Project.toml"),
        r#"[Project]
Name = "demo"
Version = "1.0.0"
CheckInterval = 1
OutputDir = "build"
[[Project.Targets]]
Name = "demo"
Type = "bin"
Requires=[{Name="std",Version="Latest",Type="Source"}]
Entry = "src/main.mml"
"#,
    )
    .unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    let path = dir.path().join("src/main.mml");
    let text = r#"import std;
func main() -> i32 {
    std::println!("Hello, world!",1);
    return 0;
}"#;
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::with_refresh(true);
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"text":text,"version":1}}),
    );
    let diagnostics = |c: &mut Client| {
        c.request(
            "textDocument/diagnostic",
            json!({"textDocument":{"uri":uri}}),
        )
    };
    let start = std::time::Instant::now();
    loop {
        let report = diagnostics(&mut client);
        let items = report["items"].as_array().unwrap();
        if !items.is_empty() {
            assert_eq!(items.len(), 1, "{report}");
            assert_eq!(
                items[0]["message"], "Format argument count mismatch: expected 0, got 1",
                "{report}"
            );
            assert_eq!(items[0]["range"]["start"], position(text, "std::println!"));
            assert!(client.refreshes > 0);
            break;
        }
        assert!(start.elapsed().as_secs() < 60, "{report}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    fs::write(&path, text.replace(",1)", ")")).unwrap();
    client.notify("textDocument/didSave", json!({"textDocument":{"uri":uri}}));
    assert_eq!(diagnostics(&mut client)["items"], json!([]));
}

#[test]
fn standalone_check_uses_the_open_files_own_main_declaration() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("helper.mml");
    let text = "export func helper() -> i32 { return 1; }";
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::with_refresh(true);
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"text":text,"version":1}}),
    );
    let diagnostics = |c: &mut Client| {
        c.request(
            "textDocument/diagnostic",
            json!({"textDocument":{"uri":uri}}),
        )
    };
    // Wait for the actual check to finish by introducing a check-only
    // diagnostic in the same module before switching its target kind.
    let wait_for = |c: &mut Client, expected: &str| {
        let start = std::time::Instant::now();
        loop {
            let report = diagnostics(c);
            let items = report["items"].as_array().unwrap();
            if !items.is_empty() {
                assert_eq!(items.len(), 1, "{report}");
                assert!(
                    items[0]["message"].as_str().unwrap().contains(expected),
                    "{report}"
                );
                return;
            }
            assert!(start.elapsed().as_secs() < 60, "{report}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    fs::write(&path, "func main(n:i32) -> i32 { return n; }").unwrap();
    client.notify("textDocument/didSave", json!({"textDocument":{"uri":uri}}));
    wait_for(&mut client, "must have no parameters");
    fs::write(
        &path,
        r#"import std;
export func helper() { std::println!("hello", 1); }"#,
    )
    .unwrap();
    client.notify("textDocument/didSave", json!({"textDocument":{"uri":uri}}));
    wait_for(&mut client, "Format argument count mismatch");
}

fn completions(client: &mut Client, path: &std::path::Path, source: &str) -> Vec<String> {
    let uri = uri(path);
    let (before, after) = source.split_once('|').unwrap();
    let text = format!("{before}{after}");
    client.notify(
        "textDocument/didChange",
        json!({"textDocument":{"uri":uri},"contentChanges":[{"text":text}]}),
    );
    let result=client.request("textDocument/completion",json!({"textDocument":{"uri":uri},"position":{
        "line":before.matches('\n').count(),"character":before.rsplit('\n').next().unwrap().encode_utf16().count()
    }}));
    result
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["label"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn completion_resolves_live_receivers_and_chains() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.mml");
    let source = r#"unit Point { pub x:i32; secret:i32; }
impl Point {
    func hidden($self) {}
    pub func read($self)->i32 {return self->x;}
    func new()->Point {return Point{1,2};}
    pub func next($self)->Point {return Point{1,2};}
}
func main(){var p=Point::new();val ptr=@p; HERE }"#;
    let disk = source.replace("HERE", "");
    fs::write(&path, &disk).unwrap();
    let mut client = Client::new();
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri(&path),"text":disk}}),
    );
    for expr in ["p.|", "ptr->|", "Point::new().|", "p.next().next().|"] {
        assert_eq!(
            completions(&mut client, &path, &source.replace("HERE", expr)),
            ["next", "read", "x"],
            "{expr}"
        );
    }
    assert_eq!(
        completions(&mut client, &path, &source.replace("HERE", "Point::|")),
        ["new"]
    );
    assert_eq!(
        completions(&mut client, &path, &source.replace("HERE", "p.re|")),
        ["read"]
    );
    assert!(completions(&mut client, &path, &source.replace("HERE", "ptr.|")).is_empty());
    let private = completions(&mut client, &path, &disk.replace("self->x", "self->|"));
    assert_eq!(private, ["hidden", "next", "read", "secret", "x"]);
    assert_eq!(fs::read_to_string(path).unwrap(), disk);
}

#[test]
fn completion_replaces_entry_and_invalidates_changed_imports() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.mml");
    for (module, field) in [("left", "first"), ("right", "second")] {
        fs::write(
            dir.path().join(format!("{module}.mml")),
            format!("export unit Point {{ pub {field}:i32; }}"),
        )
        .unwrap();
    }
    let disk = "import left; func main(){var p=left::Point{1};}";
    fs::write(&path, disk).unwrap();
    let mut client = Client::new();
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri(&path),"text":disk}}),
    );
    let mut labels = |text: &str| completions(&mut client, &path, text);
    let left = "import left; func main(){var p=left::Point{1};p.|}";
    assert_eq!(labels(left), ["first"]);
    assert_eq!(
        labels("import left; unit Local {pub edited:i32;} func main(){var p=Local{1};p.|}"),
        ["edited"]
    );
    assert_eq!(labels(&left.replace("left", "right")), ["second"]);
    assert_eq!(labels(left), ["first"]);
}

#[test]
fn completion_modules_enums_and_generic_returns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.mml");
    fs::write(dir.path().join("lib.mml"),"export unit Point {pub x:i32; hidden:i32;} impl Point { api func read($self) {} pub func local($self) {} export func hidden_method($self) {} api func write($mut self) {} } func private() {} export func helper() {}").unwrap();
    let source = "import lib; import std; enum Color { Red, Blue } func main(){var v=std::Vec<lib::Point>::new(); HERE }";
    let disk = source.replace("HERE", "");
    fs::write(&path, &disk).unwrap();
    let mut client = Client::new();
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri(&path),"text":disk}}),
    );
    let mut labels = |expr: &str| completions(&mut client, &path, &source.replace("HERE", expr));
    assert_eq!(labels("lib::|"), ["Point", "helper"]);
    assert_eq!(labels("Color::|"), ["Blue", "Red"]);
    let std = labels("std::|");
    assert!(std.iter().any(|n| n == "println!"), "{std:?}");
    assert!(std.iter().all(|n| !n.starts_with("__mlc_")));
    assert_eq!(labels("v.at(0)->|"), ["read", "x"]);
    assert_eq!(labels("v.at_mut(0)->|"), ["read", "write", "x"]);
    let factory = labels("std::Vec<lib::Point>::|");
    assert!(factory.iter().any(|c| c == "new"), "{factory:?}");
    assert!(labels("v.at(0).|").is_empty());
    let numeric = labels("var count=1; count.|");
    assert!(numeric.iter().any(|n| n == "clone"), "{numeric:?}");
    assert!(labels(" // std::|").is_empty());
    assert!(labels(r#"val t="std::|";"#).is_empty());
}

#[test]
fn live_highlights_survive_invalid_tokens_and_incomplete_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.mml");
    let uri = uri(&path);
    let mut client = Client::new();
    let doc = json!({"uri":uri});
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"text":"","version":1}}),
    );
    let live = "// 😀\r\nfunc run() {\r\n  val s = \"中😀\";\r\n  ^ var n = 42;\r\n  s.to_string(";
    client.notify(
        "textDocument/didChange",
        json!({"textDocument":doc,"contentChanges":[{"text":live}]}),
    );
    let result = client.request(
        "textDocument/semanticTokens/full",
        json!({"textDocument":doc}),
    );
    let mut tokens = Vec::new();
    let (mut line, mut col) = (0, 0);
    for t in result["data"].as_array().unwrap().chunks_exact(5) {
        let dy = t[0].as_u64().unwrap();
        line += dy;
        if dy > 0 {
            col = 0;
        }
        col += t[1].as_u64().unwrap();
        tokens.push((line, col, t[2].as_u64().unwrap(), t[3].as_u64().unwrap()));
    }
    for expected in [
        (0, 0, 5, 13),
        (1, 5, 3, 5),
        (2, 2, 3, 10),
        (2, 10, 5, 11),
        (3, 12, 2, 12),
        (4, 4, 9, 6),
    ] {
        assert!(tokens.contains(&expected), "{expected:?}: {tokens:?}");
    }
    assert!(!path.exists());
}

#[test]
fn rename_tracks_local_bindings_and_unsaved_utf16_positions() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    fs::write(&path, "func main()->i32{return 0;}").unwrap();
    let uri = uri(&path);
    let text = "func other(x:i32)->i32{return x;}
func main()->i32{val note=\"😀 x\";var x=1;return x+x;}";
    let mut client = Client::new();
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"text":text,"version":1}}),
    );
    let params =
        json!({"textDocument":{"uri":uri},"position":position(text,"x+x"),"newName":"total"});
    let prep = client.request("textDocument/prepareRename", params.clone());
    assert_eq!(prep["placeholder"], "x");
    let result = client.request("textDocument/rename", params);
    let edits = result["changes"][&uri].as_array().unwrap();
    assert_eq!(edits.len(), 3, "{result}");
    assert_eq!(edits[0]["range"]["start"], position(text, "x=1"));
    let params =
        json!({"textDocument":{"uri":uri},"position":position(text,"x:i32"),"newName":"input"});
    let result = client.request("textDocument/rename", params);
    assert_eq!(result["changes"][&uri].as_array().unwrap().len(), 2);
}

#[test]
fn rename_from_definition_includes_closed_project_callers() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("math.mml");
    let entry = root.path().join("main.mml");
    fs::write(
        root.path().join("Project.toml"),
        "[Project]
Name='demo'
Version='1.0.0'
[[Project.Targets]]
Name='demo'
Type='bin'
Entry='main.mml'",
    )
    .unwrap();
    let text = "export func value()->i32{return 1;}";
    fs::write(&path, text).unwrap();
    fs::write(
        &entry,
        "import math;func main()->i32{var value=3;return math::value()+value;}",
    )
    .unwrap();
    let mut client = Client::new();
    let result=client.request("textDocument/rename",json!({"textDocument":{"uri":uri(&path)},"position":position(text,"value"),"newName":"answer"}));
    assert_eq!(result["changes"].as_object().unwrap().len(), 2, "{result}");
    for edits in result["changes"].as_object().unwrap().values() {
        assert_eq!(edits.as_array().unwrap().len(), 1, "{result}");
        assert_eq!(edits[0]["newText"], "answer");
    }
}

#[test]
fn rename_distinguishes_same_named_fields_and_methods() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let text = "unit Point{pub x:i32;}unit Other{pub x:i32;}impl Point {pub func get($self)->i32{return self->x;}}func main()->i32{var p=Point{1};var o=Other{2};return p.get()+p.x+o.x;}";
    fs::write(&path, text).unwrap();
    let mut client = Client::new();
    for (name, count) in [("x:i32", 3), ("get()", 2), ("Point{pub", 3)] {
        let result=client.request("textDocument/rename",json!({"textDocument":{"uri":uri(&path)},"position":position(text,name),"newName":"replacement"}));
        assert_eq!(
            result["changes"]
                .as_object()
                .unwrap()
                .values()
                .next()
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            count,
            "{name} {result}"
        );
    }
}

#[test]
fn open_document_reindexes_after_external_dependency_change() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let lib = root.path().join("math.mml");
    let text = "import math;func main(){val n=math::answer();}";
    fs::write(&lib, "export func answer()->i32{return 1;}").unwrap();
    fs::write(&path, text).unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"text":text,"version":1}}),
    );
    assert!(hover_value(&mut client, &uri, text, "answer()").contains("i32"));
    fs::write(&lib, "export func answer()->bool{return true;}").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !hover_value(&mut client, &uri, text, "answer()").contains("bool") {
        assert!(
            std::time::Instant::now() < deadline,
            "stale imported signature"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn rename_invalidates_prepared_overlay_after_edit() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    fs::write(&path, "func main(){}").unwrap();
    let uri = uri(&path);
    let mut client = Client::new();
    let text = "func main()->i32{var a=1;return a;}";
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"text":text,"version":1}}),
    );
    let args =
        json!({"textDocument":{"uri":uri},"position":position(text,"a=1"),"newName":"total"});
    assert_eq!(
        client.request("textDocument/prepareRename", args.clone())["placeholder"],
        "a"
    );
    client.notify("textDocument/didChange",json!({"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":text.replace("return a;", "return a+a;")}]}));
    let changes = client.request("textDocument/rename", args);
    assert_eq!(changes["changes"][&uri].as_array().unwrap().len(), 3);
}

#[test]
fn doc_lint_cross_module() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let code = "import lib; func main() { lib::old(); }";
    fs::write(&path, code).unwrap();
    fs::write(root.path().join("lib.mml"), r#"doc { since:"1", deprecated:"obsolete", replacement:"Use 'read()' or ‘read_async()’.", safety:"read only" } export func old() {}"#).unwrap();
    let mut client = Client::new();
    let report = client.request(
        "textDocument/diagnostic",
        json!({"textDocument":{"uri":uri(&path)}}),
    );
    assert_eq!(report["items"][0]["severity"], 2, "{report}");
    assert_eq!(
        report["items"][0]["message"],
        "Deprecated API: obsolete\n  help: Use 'read()' or ‘read_async()’."
    );
    let hover = client.request(
        "textDocument/hover",
        json!({"textDocument":{"uri":uri(&path)},"position":position(code,"old")}),
    );
    assert!(hover.to_string().contains("read only"), "{hover}");
}
