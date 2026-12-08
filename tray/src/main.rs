#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use muda::{Icon as MenuIcon, IconMenuItem, Menu, MenuEvent, PredefinedMenuItem};
use serde::Deserialize;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tray_icon::{Icon as TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

const CREATE_NO_WINDOW: u32 = 0x08000000;
const STATUS_POLL: Duration = Duration::from_secs(1);
const LOG_POLL: Duration = Duration::from_millis(300);
const MAX_LOG_LINES: usize = 4000;

#[derive(Clone, Deserialize)]
struct Config {
    #[serde(default = "default_script")]
    script: String,
    #[serde(default = "default_name")]
    name: String,
    #[serde(default = "default_autostart")]
    autostart: bool,
}

fn default_script() -> String { "iniciar-qwen4.ps1".into() }
fn default_name() -> String { "Qwen4".into() }
fn default_autostart() -> bool { true }

impl Default for Config {
    fn default() -> Self {
        Self { script: default_script(), name: default_name(), autostart: default_autostart() }
    }
}

struct State {
    cfg: Config,
    base_dir: PathBuf,
    log_path: PathBuf,
    child: Mutex<Option<Child>>,
}

impl State {
    fn log(&self, msg: &str) {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.log_path) {
            let _ = writeln!(f, "[{}] {}", now(), msg);
        }
    }

    fn script_path(&self) -> PathBuf {
        let p = PathBuf::from(&self.cfg.script);
        if p.is_absolute() { p } else { self.base_dir.join(p) }
    }

    fn is_running(&self) -> bool {
        let mut g = self.child.lock().unwrap();
        if let Some(child) = g.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) => { *g = None; false }
                Ok(None) => true,
                Err(_) => { *g = None; false }
            }
        } else {
            false
        }
    }

    fn start(&self) {
        if self.is_running() {
            self.log("start ignorado: ja esta rodando");
            return;
        }
        let script = self.script_path();
        if !script.exists() {
            self.log(&format!("ERRO: script nao encontrado: {}", script.display()));
            return;
        }
        let log_file = OpenOptions::new().create(true).append(true).open(&self.log_path);
        let err_file = OpenOptions::new().create(true).append(true).open(&self.log_path);
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-ExecutionPolicy", "Bypass",
            "-WindowStyle", "Hidden",
            "-File",
        ]);
        cmd.arg(&script);
        cmd.current_dir(script.parent().unwrap_or(&self.base_dir));
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.stdin(Stdio::null());
        if let Ok(f) = log_file { cmd.stdout(Stdio::from(f)); } else { cmd.stdout(Stdio::null()); }
        if let Ok(f) = err_file { cmd.stderr(Stdio::from(f)); } else { cmd.stderr(Stdio::null()); }

        match cmd.spawn() {
            Ok(child) => {
                self.log(&format!("iniciado pid={} script={}", child.id(), script.display()));
                *self.child.lock().unwrap() = Some(child);
            }
            Err(e) => self.log(&format!("ERRO ao iniciar: {e}")),
        }
    }

    fn stop(&self) {
        let mut g = self.child.lock().unwrap();
        let Some(child) = g.as_mut() else {
            self.log("stop ignorado: nao esta rodando");
            return;
        };
        let pid = child.id();
        // taskkill /T mata a arvore (powershell + servidor filho)
        let status = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .status();
        match status {
            Ok(s) => self.log(&format!("stop pid={pid} status={s}")),
            Err(e) => self.log(&format!("ERRO ao parar pid={pid}: {e}")),
        }
        let _ = child.kill();
        let _ = child.wait();
        *g = None;
    }

    // Abre uma segunda instancia deste .exe em modo viewer de log (janela propia, tail -f).
    fn spawn_log_viewer(&self) {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("qwen4-tray.exe"));
        let _ = Command::new(exe)
            .arg("--log-viewer")
            .arg(&self.log_path)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .spawn();
    }
}

fn now() -> String {
    // formato simples sem deps de time
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    // converte para um timestamp legivel simples (UTC) manualmente
    let days = secs / 86400;
    let time_of_day = secs % 86400;
    let h = time_of_day / 3600;
    let m = (time_of_day % 3600) / 60;
    let s = time_of_day % 60;
    // dias desde epoch -> data aproximada nao e critica; bom o bastante pra log
    let (year, month, day) = days_to_ymd(days as i64);
    format!("{year:04}-{month:02}-{day:02} {h:02}:{m:02}:{s:02} UTC")
}

fn days_to_ymd(mut days: i64) -> (i64, i64, i64) {
    // algoritmo civil a partir de 1970-01-01 (Howard Hinnant)
    days += 719468;
    let era = if days >= 0 { days } else { days - 146096 } / 146097;
    let doe = days - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

fn load_config(base_dir: &Path) -> Config {
    let path = base_dir.join("qwen4-tray.toml");
    match fs::read_to_string(&path) {
        Ok(s) => toml::from_str(&s).unwrap_or_default(),
        Err(_) => {
            // cria um config padrao para o usuario editar
            let default = r#"# Config do Qwen4 Tray
# Caminho do script (relativo a este .exe ou absoluto)
script = "iniciar-qwen4.ps1"
# Nome exibido no tray
name = "Qwen4"
# Iniciar o servidor automaticamente ao abrir o tray
autostart = true
"#;
            let _ = fs::write(&path, default);
            Config::default()
        }
    }
}

fn decode_png(bytes: &[u8]) -> (Vec<u8>, u32, u32) {
    let decoder = png::Decoder::new(bytes);
    let mut reader = decoder.read_info().expect("png info");
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("png frame");
    let (w, h) = (info.width, info.height);
    let data = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => {
            let mut v = Vec::with_capacity((w * h * 4) as usize);
            for px in data.chunks_exact(3) {
                v.extend_from_slice(px);
                v.push(0xff);
            }
            v
        }
        other => panic!("cor de PNG nao suportada: {other:?}"),
    };
    (rgba, w, h)
}

fn load_tray_icon() -> TrayIcon {
    let (rgba, w, h) = decode_png(include_bytes!("../assets/qwen-32.png"));
    TrayIcon::from_rgba(rgba, w, h).expect("tray icon")
}

fn load_menu_icon(bytes: &[u8]) -> MenuIcon {
    let (rgba, w, h) = decode_png(bytes);
    MenuIcon::from_rgba(rgba, w, h).expect("menu icon")
}

// ---------------------------------------------------------------------------
// Tray
// ---------------------------------------------------------------------------

struct App {
    state: Arc<State>,
    tray: Option<tray_icon::TrayIcon>,
    status_item: IconMenuItem,
    toggle_item: IconMenuItem,
    log_item: IconMenuItem,
    quit_item: IconMenuItem,
    start_icon: MenuIcon,
    stop_icon: MenuIcon,
    green_dot: MenuIcon,
    red_dot: MenuIcon,
    running: bool,
}

impl App {
    // Pinta o status e o botao unico (Iniciar/Parar) conforme o servidor esteja rodando ou nao.
    fn refresh(&mut self) {
        let running = self.state.is_running();
        if running == self.running {
            return;
        }
        self.running = running;
        if running {
            self.status_item.set_text("Status: rodando");
            self.status_item.set_icon(Some(self.green_dot.clone()));
            self.toggle_item.set_text("Parar");
            self.toggle_item.set_icon(Some(self.stop_icon.clone()));
        } else {
            self.status_item.set_text("Status: parado");
            self.status_item.set_icon(Some(self.red_dot.clone()));
            self.toggle_item.set_text("Iniciar");
            self.toggle_item.set_icon(Some(self.start_icon.clone()));
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, _id: WindowId, _event: WindowEvent) {}

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // processa eventos de menu
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == self.toggle_item.id() {
                if self.state.is_running() {
                    self.state.stop();
                } else {
                    self.state.start();
                }
                self.refresh();
            } else if ev.id == self.log_item.id() {
                self.state.spawn_log_viewer();
            } else if ev.id == self.quit_item.id() {
                self.state.stop();
                self.tray.take();
                event_loop.exit();
            }
        }
        // consome eventos do tray (clique) para nao acumular
        while let Ok(_ev) = TrayIconEvent::receiver().try_recv() {}

        self.refresh();
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + STATUS_POLL));
    }
}

fn run_tray() {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
    let base_dir = exe.parent().unwrap_or(Path::new(".")).to_path_buf();
    let cfg = load_config(&base_dir);
    let log_path = base_dir.join("qwen4-tray.log");
    let state = Arc::new(State { cfg: cfg.clone(), base_dir, log_path, child: Mutex::new(None) });

    state.log("=== Qwen4 Tray iniciando ===");

    let event_loop = EventLoop::new().expect("event loop");

    let start_icon = load_menu_icon(include_bytes!("../assets/menu/start-32.png"));
    let stop_icon = load_menu_icon(include_bytes!("../assets/menu/stop-32.png"));
    let green_dot = load_menu_icon(include_bytes!("../assets/menu/dot-green-32.png"));
    let red_dot = load_menu_icon(include_bytes!("../assets/menu/dot-red-32.png"));

    let status_item = IconMenuItem::new("Status: parado", false, Some(red_dot.clone()), None);
    let toggle_item = IconMenuItem::new("Iniciar", true, Some(start_icon.clone()), None);
    let log_item = IconMenuItem::new(
        "Logs",
        true,
        Some(load_menu_icon(include_bytes!("../assets/menu/logs-32.png"))),
        None,
    );
    let quit_item = IconMenuItem::new(
        "Sair",
        true,
        Some(load_menu_icon(include_bytes!("../assets/menu/quit-32.png"))),
        None,
    );

    let menu = Menu::new();
    let _ = menu.append(&status_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&toggle_item);
    let _ = menu.append(&log_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&quit_item);

    let icon = load_tray_icon();
    let tooltip = format!("{} - servidor local", cfg.name);
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(tooltip)
        .with_icon(icon)
        .build()
        .expect("tray");

    if cfg.autostart {
        state.start();
    }

    let mut app = App {
        state,
        tray: Some(tray),
        status_item,
        toggle_item,
        log_item,
        quit_item,
        start_icon,
        stop_icon,
        green_dot,
        red_dot,
        running: false,
    };
    let _ = event_loop.run_app(&mut app);
}

// ---------------------------------------------------------------------------
// Viewer de log (janela propria, tail -f)
// ---------------------------------------------------------------------------

struct LogFile {
    path: PathBuf,
    file: Option<fs::File>,
    offset: u64,
    partial: String,
    lines: Vec<String>,
    version: u64,
}

impl LogFile {
    fn new(path: PathBuf) -> Self {
        Self { path, file: None, offset: 0, partial: String::new(), lines: Vec::new(), version: 0 }
    }

    fn poll(&mut self) {
        if self.file.is_none() {
            self.load_initial();
            return;
        }
        let Ok(meta) = fs::metadata(&self.path) else { return; };
        let len = meta.len();
        if len < self.offset {
            // arquivo truncado ou rotacionado
            self.reset();
            self.load_initial();
            return;
        }
        if len == self.offset {
            return;
        }
        if let Some(f) = self.file.as_mut() {
            if f.seek(SeekFrom::Start(self.offset)).is_err() {
                self.file = None;
                return;
            }
            let mut buf = Vec::new();
            if f.read_to_end(&mut buf).is_err() {
                return;
            }
            if !buf.is_empty() {
                self.offset += buf.len() as u64;
                self.append_bytes(&buf);
            }
        }
    }

    fn load_initial(&mut self) {
        let Ok(bytes) = fs::read(&self.path) else { return; };
        self.lines = String::from_utf8_lossy(&bytes)
            .lines()
            .map(str::to_string)
            .collect();
        self.partial.clear();
        self.offset = bytes.len() as u64;
        self.trim();
        self.version = self.version.wrapping_add(1);
        self.file = OpenOptions::new().read(true).open(&self.path).ok();
    }

    fn reset(&mut self) {
        self.file = None;
        self.offset = 0;
        self.partial.clear();
        self.lines.clear();
        self.version = self.version.wrapping_add(1);
    }

    fn append_bytes(&mut self, bytes: &[u8]) {
        let mut combined = std::mem::take(&mut self.partial);
        combined.push_str(&String::from_utf8_lossy(bytes));
        let mut new_lines: Vec<String> = Vec::new();
        let mut rest = 0usize;
        for (i, ch) in combined.char_indices() {
            if ch == '\n' {
                let mut line = &combined[rest..i];
                if let Some(stripped) = line.strip_suffix('\r') {
                    line = stripped;
                }
                new_lines.push(line.to_string());
                rest = i + 1;
            }
        }
        self.partial = combined[rest..].to_string();
        self.lines.extend(new_lines);
        self.trim();
        self.version = self.version.wrapping_add(1);
    }

    fn trim(&mut self) {
        if self.lines.len() > MAX_LOG_LINES {
            let excess = self.lines.len() - MAX_LOG_LINES;
            self.lines.drain(0..excess);
        }
    }

    fn text(&self) -> String {
        let mut s = self.lines.join("\n");
        if !self.partial.is_empty() {
            s.push('\n');
            s.push_str(&self.partial);
        }
        s
    }
}

struct LogViewer {
    path: PathBuf,
    log: LogFile,
    follow: bool,
    last_poll: Instant,
    cached_version: u64,
    cached_text: String,
}

impl LogViewer {
    fn new(path: PathBuf) -> Self {
        let mut log = LogFile::new(path.clone());
        log.poll();
        let cached_text = log.text();
        let cached_version = log.version;
        Self { path, log, follow: true, last_poll: Instant::now(), cached_version, cached_text }
    }
}

impl eframe::App for LogViewer {
    fn ui(&mut self, ui: &mut eframe::egui::Ui, _frame: &mut eframe::Frame) {
        use eframe::egui;

        if self.last_poll.elapsed() >= LOG_POLL {
            self.log.poll();
            self.last_poll = Instant::now();
        }
        if self.cached_version != self.log.version {
            self.cached_text = self.log.text();
            self.cached_version = self.log.version;
        }

        let title = self
            .path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string());

        ui.horizontal(|ui| {
            ui.checkbox(&mut self.follow, "Seguir (tail -f)");
            ui.separator();
            ui.label(format!("{} linhas", self.log.lines.len()));
            ui.separator();
            ui.label(egui::RichText::new(title).monospace());
        });
        ui.separator();

        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .stick_to_bottom(self.follow)
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(&self.cached_text).monospace())
                        .wrap_mode(egui::TextWrapMode::Extend),
                );
            });

        ui.ctx().request_repaint_after(LOG_POLL);
    }
}

fn run_log_viewer(path: PathBuf) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([780.0, 540.0])
            .with_min_inner_size([420.0, 260.0])
            .with_title("Qwen4 - Logs"),
        ..Default::default()
    };

    eframe::run_native(
        "Qwen4 - Logs",
        options,
        Box::new(move |_cc| Ok(Box::new(LogViewer::new(path)) as Box<dyn eframe::App>)),
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    if let Some(flag) = args.next() {
        if flag == "--log-viewer" {
            let path = args
                .next()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("qwen4-tray.log"));
            let _ = run_log_viewer(path);
            return;
        }
    }
    run_tray();
}
