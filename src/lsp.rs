mod analysis;
mod check;
mod edits;
mod positions;
mod watch;
use edits::Buffer;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, BufRead, Write},
};
use watch::Watches;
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

type Saved = Result<analysis::Snapshot, Value>;

fn analyze_saved(uri: &str, watched: &mut Watches) -> Option<Saved> {
    let path = positions::path(uri)?;
    let mut files = HashMap::new();
    files.insert(path.clone(), stamp(&path));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        analysis::analyze(&path, |file| {
            files.insert(file.to_owned(), stamp(file));
        })
    }))
    .unwrap_or_else(|_| Err("Semantic analysis failed".into()));
    watched.insert(uri.to_owned(), files);
    Some(result.map_err(|report| {
        analysis::diagnostic_report(
            &report,
            &path,
            &std::fs::read_to_string(&path).unwrap_or_default(),
        )
    }))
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
    let mut watched = Watches::new();
    let mut renames = analysis::rename::Cache::default();
    let stdout = io::stdout();
    let mut writer = stdout.lock();
    let mut snapshots = HashMap::<String, Saved>::new();
    let mut buffers = HashMap::<String, Buffer>::new();
    let mut checks = check::Checks::default();
    let mut shutdown = false;
    let mut initialized = false;
    let mut refresh_tokens = false;
    let mut refresh_hints = false;
    let mut refresh_diagnostics = false;
    let mut refresh_id = 0u64;
    loop {
        let active = !shutdown && (!buffers.is_empty() || !watched.is_empty());
        let incoming = if !active {
            input.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            input.recv_timeout(std::time::Duration::from_millis(300))
        };
        if active {
            let mut changed = false;
            for uri in watched.changes() {
                renames.invalidate(&watched);
                checks.changed(&uri);
                snapshots.remove(&uri);
                changed = true;
            }
            let checked = checks.poll();
            if changed || checked {
                refresh(
                    &mut writer,
                    &mut refresh_id,
                    changed && refresh_tokens,
                    changed && refresh_hints,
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
                    json!({"jsonrpc":"2.0","id":id,"result":{"capabilities":{"positionEncoding":"utf-16","textDocumentSync":{"openClose":true,"change":2,"save":true},"completionProvider":{"triggerCharacters":[":",">","."]},"hoverProvider":true,"diagnosticProvider":{"identifier":"mlc","interFileDependencies":true,"workspaceDiagnostics":false},"renameProvider":{"prepareProvider":true},"definitionProvider":true,"documentFormattingProvider":true,"inlayHintProvider":true,"semanticTokensProvider":{"legend":{"tokenTypes":LEGEND,"tokenModifiers":[]},"full":true}},"serverInfo":{"name":"mlc-lsp","version":env!("CARGO_PKG_VERSION")}}}),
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
        if matches!(
            method,
            "textDocument/didOpen"
                | "textDocument/didChange"
                | "textDocument/didSave"
                | "textDocument/didClose"
        ) {
            renames.invalidate(&watched);
        }
        if method == "textDocument/didChange" {
            if let Some(uri) = params["textDocument"]["uri"].as_str() {
                let buffer = buffers
                    .entry(uri.into())
                    .or_insert_with(|| Buffer::open(uri));
                for change in params["contentChanges"].as_array().into_iter().flatten() {
                    if buffer.change(change).is_none() {
                        break;
                    }
                }
            }
            continue;
        }
        if matches!(method, "textDocument/didSave" | "textDocument/didClose") {
            if let Some(uri) = params["textDocument"]["uri"].as_str() {
                checks.close(uri);
                buffers.remove(uri);
                watched.remove(uri);
                snapshots.remove(uri);
                if method == "textDocument/didSave" {
                    // Imports are read from disk. Invalidate only consumers of this file.
                    if let Some(path) = positions::path(uri) {
                        let canonical = path.canonicalize().ok();
                        snapshots.retain(|key, _| {
                            !watched.depends(key, &path)
                                && !canonical.as_ref().is_some_and(|p| watched.depends(key, p))
                        });
                        if path.is_file()
                            && let Some(saved) = analyze_saved(uri, &mut watched)
                        {
                            checks.saved(uri, &path, &saved);
                            buffers.insert(uri.into(), Buffer::open(uri));
                            snapshots.insert(uri.into(), saved);
                        }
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
                    let mut buffer = Buffer::open(uri);
                    if let Some(text) = params["textDocument"]["text"].as_str() {
                        buffer.full(mlc_syntax::lexer::without_utf8_bom(text));
                    }
                    buffers.insert(uri.into(), buffer);
                    if path.is_file()
                        && let Some(saved) = analyze_saved(uri, &mut watched)
                    {
                        checks.saved(uri, &path, &saved);
                        snapshots.insert(uri.into(), saved);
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
                | "textDocument/completion"
                | "textDocument/hover"
                | "textDocument/rename"
                | "textDocument/prepareRename"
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
        if !buffers.contains_key(uri) && watched.disk_changed(uri) {
            watched.remove(uri);
            snapshots.remove(uri);
            renames.invalidate(&watched);
            checks.changed(uri);
            refresh(
                &mut writer,
                &mut refresh_id,
                refresh_tokens,
                refresh_hints,
                refresh_diagnostics,
            )?;
        }
        if matches!(method, "textDocument/prepareRename" | "textDocument/rename") {
            let response = match renames.request(
                uri,
                &params,
                method == "textDocument/prepareRename",
                &buffers,
                &snapshots,
                &watched,
            ) {
                Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
                Err(message) => {
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32803,"message":message}})
                }
            };
            send(&mut writer, response)?;
            continue;
        }
        if matches!(
            method,
            "textDocument/formatting" | "textDocument/completion"
        ) {
            let disk;
            let source = match buffers.get(uri) {
                Some(buffer) => Some(buffer.text.as_str()),
                None => {
                    disk = positions::path(uri).and_then(|path| std::fs::read_to_string(path).ok());
                    disk.as_deref().map(mlc_syntax::lexer::without_utf8_bom)
                }
            };
            let result = match source {
                Some(text) if method == "textDocument/completion" => {
                    let snapshot = snapshots.get(uri).and_then(|s| s.as_ref().ok());
                    match positions::path(uri) {
                        Some(path) => {
                            analysis::complete(&path, text, &params["position"], snapshot)
                        }
                        None => json!([]),
                    }
                }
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
        let buffer = buffers.get(uri);
        if !buffer.is_some_and(Buffer::dirty)
            && !snapshots.contains_key(uri)
            && let Some(saved) = analyze_saved(uri, &mut watched)
        {
            snapshots.insert(uri.into(), saved);
        }
        if method == "textDocument/semanticTokens/full" {
            let snapshot = snapshots.get(uri).and_then(|s| s.as_ref().ok());
            let disk;
            let text = if let Some(buffer) = buffer {
                &buffer.text
            } else if let Some(snapshot) = snapshot {
                snapshot.source()
            } else {
                disk = positions::path(uri)
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .unwrap_or_default();
                &disk
            };
            let result = analysis::tokens(text, snapshot, buffer);
            send(
                &mut writer,
                json!({"jsonrpc":"2.0","id":id,"result":result}),
            )?;
            continue;
        }
        let mut result = match snapshots.get(uri) {
            Some(Ok(snapshot)) => snapshot.query(method, params, buffer),
            Some(Err(report)) if method == "textDocument/diagnostic" => report.clone(),
            _ => match method {
                "textDocument/diagnostic" => json!({"kind":"full","items":[]}),
                "textDocument/inlayHint" => json!([]),
                _ => Value::Null,
            },
        };
        if method == "textDocument/definition" && !edits::location(&buffers, &mut result) {
            result = Value::Null;
        }
        if method == "textDocument/diagnostic"
            && let Some(items) = result["items"].as_array_mut()
        {
            checks.merge(uri, items);
            items.retain_mut(|item| {
                if let Some(buffer) = buffer.filter(|b| b.dirty()) {
                    let Some(range) = buffer.map_range(&item["range"]) else {
                        return false;
                    };
                    item["range"] = range;
                }
                if let Some(related) = item["relatedInformation"].as_array_mut() {
                    related.retain_mut(|r| edits::location(&buffers, &mut r["location"]));
                    if related.is_empty() {
                        return false;
                    }
                }
                true
            });
        }
        send(
            &mut writer,
            json!({"jsonrpc":"2.0","id":id,"result":result}),
        )?;
    }
    Ok(())
}
