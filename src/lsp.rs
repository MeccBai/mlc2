mod analysis;
mod positions;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::{self, BufRead, Write},
};
// Editor URIs may use a percent-encoded drive separator or a different drive case.
fn dirty_destination(target: &str, dirty: &HashSet<String>) -> bool {
    if dirty.is_empty() || dirty.contains(target) {
        return !dirty.is_empty();
    }
    let Some(path) = positions::path(target).and_then(|p| p.canonicalize().ok()) else {
        return false;
    };
    dirty
        .iter()
        .filter_map(|uri| positions::path(uri))
        .any(|p| p.canonicalize().is_ok_and(|p| p == path))
}

pub const LEGEND: &[&str] = &[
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
    "macro",
];
fn read(reader: &mut impl BufRead) -> Result<Option<Value>, String> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Ok(None);
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("Content-Length") {
                length = Some(value.trim().parse::<usize>().map_err(|e| e.to_string())?);
            }
        }
    }
    let length = length.ok_or("Missing Content-Length")?;
    if length > 32 * 1024 * 1024 {
        return Err("Message too large".into());
    }
    let mut data = vec![0; length];
    reader.read_exact(&mut data).map_err(|e| e.to_string())?;
    serde_json::from_slice(&data)
        .map(Some)
        .map_err(|e| e.to_string())
}
fn send(writer: &mut impl Write, value: Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    write!(writer, "Content-Length: {}\r\n\r\n", bytes.len())
        .and_then(|_| writer.write_all(&bytes))
        .and_then(|_| writer.flush())
        .map_err(|e| e.to_string())
}
fn refresh(
    writer: &mut impl Write,
    id: &mut u64,
    tokens: bool,
    hints: bool,
    diagnostics: bool,
) -> Result<(), String> {
    for (enabled, method) in [
        (tokens, "workspace/semanticTokens/refresh"),
        (hints, "workspace/inlayHint/refresh"),
        (diagnostics, "workspace/diagnostic/refresh"),
    ] {
        if enabled {
            *id += 1;
            send(
                writer,
                json!({"jsonrpc":"2.0","id":format!("mlc-refresh-{id}"),"method":method}),
            )?;
        }
    }
    Ok(())
}

type Stamp = Option<(std::time::SystemTime, u64)>;
fn stamp(path: &std::path::Path) -> Stamp {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

pub fn run() -> Result<(), String> {
    // Keep all snapshots and outbound JSON-RPC on this thread. Only input
    // framing blocks, so a completed external build can trigger a refresh.
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};
    let (send_input, input) = sync_channel(1);
    std::thread::spawn(move || {
        let mut reader = io::stdin().lock();
        loop {
            match read(&mut reader) {
                Ok(Some(message)) => {
                    if send_input.send(Ok(message)).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    let _ = send_input.send(Err(e));
                    break;
                }
            }
        }
    });
    let mut watched = HashMap::<String, HashMap<std::path::PathBuf, Stamp>>::new();
    let stdout = io::stdout();
    let mut writer = stdout.lock();
    let mut snapshots = HashMap::<String, analysis::Snapshot>::new();
    let mut buffers = HashMap::<String, String>::new();
    let mut dirty = HashSet::<String>::new();
    let mut shutdown = false;
    let mut initialized = false;
    let mut refresh_tokens = false;
    let mut refresh_hints = false;
    let mut refresh_diagnostics = false;
    let mut refresh_id = 0u64;
    loop {
        let incoming = if watched.is_empty() || shutdown {
            input.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            input.recv_timeout(std::time::Duration::from_millis(400))
        };
        if !shutdown && !watched.is_empty() {
            let mut changed = false;
            for (uri, files) in &mut watched {
                for (path, previous) in files {
                    let current = stamp(path);
                    if current != *previous {
                        *previous = current;
                        snapshots.remove(uri);
                        changed = true;
                    }
                }
            }
            if changed {
                refresh(
                    &mut writer,
                    &mut refresh_id,
                    refresh_tokens,
                    refresh_hints,
                    refresh_diagnostics,
                )?;
            }
        }
        let message = match incoming {
            Ok(value) => value?,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let id = message.get("id").cloned();
        let method = message["method"].as_str().unwrap_or("");
        let params = &message["params"];
        if message.get("method").is_none() {
            continue;
        }
        if method == "exit" {
            return if shutdown {
                Ok(())
            } else {
                Err("exit before shutdown".into())
            };
        }
        if method == "initialize" {
            initialized = true;
            refresh_diagnostics =
                params["capabilities"]["workspace"]["diagnostics"]["refreshSupport"]
                    .as_bool()
                    .unwrap_or(false);
            refresh_tokens =
                params["capabilities"]["workspace"]["semanticTokens"]["refreshSupport"]
                    .as_bool()
                    .unwrap_or(false);
            refresh_hints = params["capabilities"]["workspace"]["inlayHint"]["refreshSupport"]
                .as_bool()
                .unwrap_or(false);
            if let Some(id) = id {
                send(
                    &mut writer,
                    json!({"jsonrpc":"2.0","id":id,"result":{"capabilities":{"positionEncoding":"utf-16","textDocumentSync":{"openClose":true,"change":1,"save":true},"hoverProvider":true,"diagnosticProvider":{"identifier":"mlc","interFileDependencies":true,"workspaceDiagnostics":false},"definitionProvider":true,"documentFormattingProvider":true,"inlayHintProvider":true,"semanticTokensProvider":{"legend":{"tokenTypes":LEGEND,"tokenModifiers":[]},"full":true}},"serverInfo":{"name":"mlc-lsp","version":env!("CARGO_PKG_VERSION")}}}),
                )?;
            }
            continue;
        }
        if method == "shutdown" {
            shutdown = true;
            if let Some(id) = id {
                send(&mut writer, json!({"jsonrpc":"2.0","id":id,"result":null}))?;
            }
            continue;
        }
        if method == "textDocument/didChange" {
            if let Some(uri) = params["textDocument"]["uri"].as_str() {
                if let Some(text) = params["contentChanges"]
                    .as_array()
                    .and_then(|a| a.last())
                    .and_then(|c| c["text"].as_str())
                {
                    buffers.insert(uri.into(), text.into());
                }
                dirty.insert(uri.into());
            }
            continue;
        }
        if matches!(method, "textDocument/didSave" | "textDocument/didClose") {
            if let Some(uri) = params["textDocument"]["uri"].as_str() {
                buffers.remove(uri);
                dirty.remove(uri);
                watched.remove(uri);
                snapshots.remove(uri);
                if method == "textDocument/didSave" {
                    // Imports are read from disk. Invalidate only consumers of this file.
                    if let Some(path) = positions::path(uri) {
                        snapshots.retain(|key, _| {
                            !watched
                                .get(key)
                                .is_some_and(|files| files.contains_key(&path))
                        });
                    }
                }
            }
            refresh(
                &mut writer,
                &mut refresh_id,
                refresh_tokens,
                refresh_hints,
                refresh_diagnostics,
            )?;
            continue;
        }
        if method == "textDocument/didOpen" {
            if let Some(uri) = params["textDocument"]["uri"].as_str() {
                if let Some(path) = positions::path(uri) {
                    let saved = std::fs::read_to_string(path).ok();
                    let without_bom = mlc_syntax::lexer::without_utf8_bom;
                    let provided = params["textDocument"]["text"].as_str();
                    if let Some(text) = provided {
                        buffers.insert(uri.into(), text.into());
                    }
                    if saved.as_deref().map(without_bom) != provided.map(without_bom) {
                        dirty.insert(uri.into());
                    }
                }
            }
            continue;
        }
        let Some(id) = id else {
            continue;
        };
        if !initialized || shutdown {
            send(
                &mut writer,
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32002,"message":"Server not initialized or shut down"}}),
            )?;
            continue;
        }
        if !matches!(
            method,
            "textDocument/diagnostic"
                | "textDocument/hover"
                | "textDocument/definition"
                | "textDocument/formatting"
                | "textDocument/inlayHint"
                | "textDocument/semanticTokens/full"
        ) {
            send(
                &mut writer,
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not supported"}}),
            )?;
            continue;
        }
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        if method == "textDocument/formatting" {
            let disk;
            let source = match buffers.get(uri) {
                Some(buffer) => Some(buffer.as_str()),
                None => {
                    disk = positions::path(uri).and_then(|path| std::fs::read_to_string(path).ok());
                    disk.as_deref().map(mlc_syntax::lexer::without_utf8_bom)
                }
            };
            let result = match source {
                Some(text) => match mlc_formatter::format(text) {
                    Ok(output) if output != text => {
                        json!([{"range":positions::range(text,0,text.len()),"newText":output}])
                    }
                    Ok(_) => json!([]),
                    Err(_) => Value::Null,
                },
                None => Value::Null,
            };
            send(
                &mut writer,
                json!({"jsonrpc":"2.0","id":id,"result":result}),
            )?;
            continue;
        }
        let mut analysis_error = None;
        if !dirty.contains(uri) && !snapshots.get(uri).is_some_and(|s| s.fresh()) {
            snapshots.remove(uri);
            if let Some(path) = positions::path(uri) {
                let mut files = HashMap::new();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    analysis::analyze(&path, |file| {
                        files.insert(file.to_owned(), stamp(file));
                    })
                }))
                .unwrap_or_else(|_| Err("Semantic analysis failed".into()));
                if files.is_empty() {
                    watched.remove(uri);
                } else {
                    watched.insert(uri.to_owned(), files);
                }
                match result {
                    Ok(snapshot) => {
                        snapshots.insert(uri.into(), snapshot);
                    }
                    Err(report) => analysis_error = Some(report),
                }
            }
        }
        // Unsaved buffers affect only positions in the edited document.
        let snapshot = snapshots.get(uri).filter(|_| !dirty.contains(uri));
        let result = match snapshot {
            Some(snapshot) => {
                let result = snapshot.query(method, params);
                if method == "textDocument/definition"
                    && result["uri"]
                        .as_str()
                        .is_some_and(|target| dirty_destination(target, &dirty))
                {
                    Value::Null
                } else {
                    result
                }
            }
            None => match method {
                "textDocument/diagnostic" => analysis_error
                    .as_ref()
                    .and_then(|r| {
                        positions::path(uri).map(|p| {
                            analysis::diagnostic_report(
                                r,
                                &p,
                                &std::fs::read_to_string(&p).unwrap_or_default(),
                            )
                        })
                    })
                    .unwrap_or_else(|| json!({"kind":"full","items":[]})),
                "textDocument/semanticTokens/full" => json!({"data":[]}),
                "textDocument/inlayHint" => json!([]),
                _ => Value::Null,
            },
        };
        send(
            &mut writer,
            json!({"jsonrpc":"2.0","id":id,"result":result}),
        )?;
    }
    Ok(())
}
