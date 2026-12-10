// ---------------------------------------------------------------------------
// Servidor HTTP minimo (std, sem deps) que serve o monitor do sistema em
// http://127.0.0.1:8082 — substitui a janela Tauri v2.
//
// Rotas:
//   GET /            -> ui/index.html (embutido no .exe)
//   GET /api/snapshot-> JSON do Snapshot do coletor
//   GET /api/status  -> JSON {label, color} do estado do servidor
//   GET /api/log     -> texto do qwen4-tray.log (tail incremental)
//   POST /api/start  -> inicia o servidor Qwen4
//   POST /api/stop   -> para o servidor Qwen4
// ---------------------------------------------------------------------------

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::monitor::SharedSnapshot;
use crate::{write_log, LogFile, State, StatusInfo};

pub const PORT: u16 = 8082;
pub const URL: &str = "http://127.0.0.1:8082/";

const INDEX_HTML: &str = include_str!("../ui/index.html");
const MAX_REQUEST_BYTES: usize = 16 * 1024;

/// Caminhos candidatos do index.html no disco (lido a cada request, sem cache):
/// permite editar o frontend e dar F5 no navegador sem rebuild ("hot reload"
/// manual). Se nenhum existir, usa o INDEX_HTML embutido no .exe.
fn index_candidates(base_dir: &std::path::Path) -> Vec<PathBuf> {
    vec![
        base_dir.join("ui/index.html"),
        base_dir.join("tray/ui/index.html"),
    ]
}

fn load_index(base_dir: &std::path::Path) -> String {
    for p in index_candidates(base_dir) {
        if let Ok(s) = std::fs::read_to_string(&p) {
            return s;
        }
    }
    INDEX_HTML.to_string()
}

/// Thread do servidor: aceita conexoes e atende cada uma em thread própria.
pub fn spawn(state: Arc<State>, snapshot: SharedSnapshot, log_path: PathBuf, base_dir: PathBuf) {
    std::thread::spawn(move || {
        let listener = match TcpListener::bind(("127.0.0.1", PORT)) {
            Ok(l) => l,
            Err(e) => {
                write_log(
                    &log_path,
                    &format!("ERRO: monitor nao servido em http://127.0.0.1:{PORT} ({e})"),
                );
                return;
            }
        };
        write_log(&log_path, &format!("monitor servido em {URL}"));
        let logs = Arc::new(Mutex::new(LogFile::new(log_path.clone())));
        for stream in listener.incoming() {
            match stream {
                Ok(s) => {
                    let log_path = log_path.clone();
                    let base_dir = base_dir.clone();
                    let state = Arc::clone(&state);
                    let snapshot = Arc::clone(&snapshot);
                    let logs = Arc::clone(&logs);
                    std::thread::spawn(move || {
                        if let Err(e) = handle(s, &state, &snapshot, &logs, &base_dir) {
                            write_log(&log_path, &format!("ERRO no request: {e}"));
                        }
                    });
                }
                Err(_) => {}
            }
        }
    });
}

fn handle(
    mut stream: std::net::TcpStream,
    state: &Arc<State>,
    snapshot: &SharedSnapshot,
    logs: &Arc<Mutex<LogFile>>,
    base_dir: &std::path::Path,
) -> Result<(), Box<dyn std::error::Error>> {
    // Le o request ate o fim dos headers (\r\n\r\n) — o body nao e usado.
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if buf.len() >= MAX_REQUEST_BYTES {
            break;
        }
        stream.read(&mut byte)?;
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            let html = load_index(base_dir);
            respond(&mut stream, 200, "text/html; charset=utf-8", html.as_bytes())?;
        }
        ("GET", "/api/snapshot") => {
            let json = snapshot
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .and_then(|s| serde_json::to_string(&s).ok());
            match json {
                Some(json) => respond(&mut stream, 200, "application/json", json.as_bytes())?,
                None => respond(&mut stream, 503, "application/json", b"null")?,
            }
        }
        ("GET", "/api/status") => {
            let st = state.status();
            let info = StatusInfo { label: st.label().to_string(), color: st.color_hex() };
            let json = serde_json::to_string(&info)?;
            respond(&mut stream, 200, "application/json", json.as_bytes())?;
        }
        ("GET", "/api/log") => {
            let mut l = logs.lock().unwrap_or_else(|e| e.into_inner());
            l.poll();
            let text = l.text();
            respond(&mut stream, 200, "text/plain; charset=utf-8", text.as_bytes())?;
        }
        ("POST", "/api/start") => {
            state.start();
            respond(&mut stream, 200, "text/plain", b"ok")?;
        }
        ("POST", "/api/stop") => {
            state.stop();
            respond(&mut stream, 200, "text/plain", b"ok")?;
        }
        _ => respond(&mut stream, 404, "text/plain", b"not found")?,
    }
    Ok(())
}

fn respond(stream: &mut std::net::TcpStream, code: u16, content_type: &str, body: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    let reason = match code {
        200 => "OK",
        404 => "Not Found",
        503 => "Service Unavailable",
        _ => "OK",
    };
    write!(
        stream,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}
