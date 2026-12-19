//! Reusable subprocesses. Each request holds an exclusive lease until a complete
//! response arrives. Any protocol, execution or deadline failure retires it.
mod library;
pub use library::Library;
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Condvar, Mutex, mpsc},
    thread,
    time::Duration,
};
const LIMIT: usize = 64 * 1024;
const PRINT: u8 = 1;
const DONE: u8 = 2;
const REQUEST: u8 = 3;
const READY: u8 = 4;
const REJECT: u8 = 5;

fn send(mut w: impl Write, tag: u8, data: &[u8]) -> io::Result<()> {
    let len = u32::try_from(data.len()).map_err(io::Error::other)?;
    w.write_all(&[tag])?;
    w.write_all(&len.to_le_bytes())?;
    w.write_all(data)?;
    w.flush()
}
fn receive(mut r: impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut tag = [0];
    if r.read(&mut tag)? == 0 {
        return Ok(None);
    }
    let mut len = [0; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    let mut data = Vec::new();
    r.take(len as u64).read_to_end(&mut data)?;
    if data.len() != len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some((tag[0], data)))
}

thread_local! {static REMAINING:std::cell::Cell<usize>=const {std::cell::Cell::new(LIMIT)};}
/// # Safety
/// The bridge must pass a valid byte slice for the duration of this callback.
pub unsafe extern "C" fn output(text: *const u8, len: u64, mode: i32) {
    if mode == 3 {
        // Explicit rejection without a default message, after any user output.
        let _ = send(io::stdout().lock(), REJECT, &[]);
        std::process::exit(1);
    }
    let n = REMAINING
        .get()
        .min(usize::try_from(len).unwrap_or(usize::MAX));
    let mut bytes = Vec::new();
    if n > 0 {
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(text, n) })
    }
    if mode != 0 && n < REMAINING.get() {
        bytes.push(b'\n');
    }
    if !bytes.is_empty() {
        REMAINING.set(REMAINING.get() - bytes.len());
        let _ = send(io::stdout().lock(), PRINT, &bytes);
    }
    if mode == 2 {
        // The callback runs only in the leased worker. Never unwind across
        // the generated C ABI. EOF retires this worker after PRINT is flushed.
        std::process::exit(1);
    }
}
pub fn serve(mut run: impl FnMut(&[u8]) -> Result<Vec<u8>, String>) -> Result<(), String> {
    let mut input = io::stdin().lock();
    send(io::stdout().lock(), READY, &[]).map_err(|e| e.to_string())?;
    while let Some((tag, bytes)) = receive(&mut input).map_err(|e| e.to_string())? {
        if tag != REQUEST {
            return Err("Invalid host request".into());
        }
        REMAINING.set(LIMIT);
        let response = run(&bytes)?;
        send(io::stdout().lock(), DONE, &response).map_err(|e| e.to_string())?;
    }
    Ok(())
}

struct Worker {
    child: Child,
    responses: mpsc::Receiver<Option<Vec<u8>>>,
    readers: Vec<thread::JoinHandle<()>>,
    transcript: std::sync::Arc<Mutex<Vec<u8>>>,
}
impl Worker {
    fn spawn(exe: &Path, arg: &str) -> Result<Self, String> {
        let mut child = Command::new(exe)
            .arg(arg)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Cannot launch {}: {e}", exe.display()))?;
        let mut out = io::BufReader::new(child.stdout.take().unwrap());
        let mut err = child.stderr.take().unwrap();
        let (tx, responses) = mpsc::channel();
        let transcript = std::sync::Arc::new(Mutex::new(Vec::new()));
        let stdout = transcript.clone();
        let stderr = transcript.clone();
        let readers = vec![
            thread::spawn(move || {
                while let Ok(Some((tag, data))) = receive(&mut out) {
                    match tag {
                        READY | DONE => {
                            if tx.send(Some(data)).is_err() {
                                break;
                            }
                        }
                        REJECT => {
                            let _ = tx.send(None);
                            break;
                        }
                        PRINT => stdout.lock().unwrap().extend(data),
                        _ => break,
                    }
                }
            }),
            thread::spawn(move || {
                let mut buf = [0; 4096];
                while let Ok(n) = err.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut log = stderr.lock().unwrap();
                    let count = n.min(LIMIT.saturating_sub(log.len()));
                    log.extend_from_slice(&buf[..count]);
                }
            }),
        ];
        let mut worker = Self {
            child,
            responses,
            readers,
            transcript,
        };
        if worker
            .responses
            .recv_timeout(Duration::from_secs(30))
            .is_err()
        {
            return Err(worker.failure("Host worker failed to start"));
        }
        Ok(worker)
    }
    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
    }
    fn failure(&mut self, message: &str) -> String {
        self.stop();
        let bytes = self.transcript.lock().unwrap();
        format!("{message}: {}", String::from_utf8_lossy(&bytes).trim())
            .trim_end_matches(": ")
            .to_string()
    }
    fn run(&mut self, request: &[u8], timeout: Duration) -> Result<(Vec<u8>, Vec<u8>), String> {
        self.transcript.lock().unwrap().clear();
        if let Err(e) = send(self.child.stdin.as_mut().unwrap(), REQUEST, request) {
            return Err(self.failure(&e.to_string()));
        }
        match self.responses.recv_timeout(timeout) {
            Ok(None) => Err(String::new()),
            Ok(Some(data)) => Ok((data, std::mem::take(&mut *self.transcript.lock().unwrap()))),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(self.failure(&format!(
                "Constant evaluation exceeded MaxTime ({:.3}s)",
                timeout.as_secs_f64()
            ))),
            Err(_) => Err(self.failure("Constant worker failed")),
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        if !self.readers.is_empty() {
            self.stop()
        }
    }
}

#[derive(Default)]
struct State {
    idle: Vec<Worker>,
    busy: usize,
}
pub struct Pool {
    exe: PathBuf,
    arg: String,
    limit: usize,
    state: Mutex<State>,
    available: Condvar,
}
impl Pool {
    pub fn new(exe: &Path, arg: &str) -> Self {
        Self {
            exe: exe.into(),
            arg: arg.into(),
            limit: thread::available_parallelism().map_or(1, usize::from),
            state: Mutex::default(),
            available: Condvar::new(),
        }
    }
    pub fn execute(&self, data: &[u8], timeout: Duration) -> Result<(Vec<u8>, Vec<u8>), String> {
        self.execute_with_failure_output(data, timeout, |_| {})
    }
    pub fn execute_with_failure_output(
        &self,
        data: &[u8],
        timeout: Duration,
        report: impl FnOnce(&[u8]),
    ) -> Result<(Vec<u8>, Vec<u8>), String> {
        let mut state = self.state.lock().unwrap();
        while state.busy >= self.limit {
            state = self.available.wait(state).unwrap();
        }
        state.busy += 1;
        let idle = state.idle.pop();
        drop(state);
        let mut worker = idle.map_or_else(|| Worker::spawn(&self.exe, &self.arg), Ok);
        let result = match &mut worker {
            Ok(worker) => worker.run(data, timeout),
            Err(error) => Err(error.clone()),
        };
        if result.is_err()
            && let Ok(worker) = &worker
        {
            report(&worker.transcript.lock().unwrap());
        }
        let mut state = self.state.lock().unwrap();
        state.busy -= 1;
        if result.is_ok() {
            state.idle.push(worker.unwrap())
        }
        self.available.notify_one();
        result
    }
}
