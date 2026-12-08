#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use serde::Deserialize;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use tray_icon::{Icon, TrayIconBuilder, TrayIconEvent};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Clone, Deserialize)]
struct Config {
    #[serde(default = "default_script")]
    script: String,
    #[serde(default = "default_port")]
    port: u16,
    #[serde(default = "default_name")]
    name: String,
    #[serde(default = "default_autostart")]
    autostart: bool,
}

fn default_script() -> String { "iniciar-qwen4.ps1".into() }
fn default_port() -> u16 { 8081 }
fn default_name() -> String { "Qwen4".into() }
fn default_autostart() -> bool { true }

impl Default for Config {
    fn default() -> Self {
        Self { script: default_script(), port: default_port(), name: default_name(), autostart: default_autostart() }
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

    fn open_ui(&self) {
        let url = format!("http://127.0.0.1:{}/", self.cfg.port);
        let _ = Command::new("cmd.exe")
            .args(["/C", "start", "", &url])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .spawn();
    }

    fn open_log(&self) {
        let _ = Command::new("notepad.exe")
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
# Porta do servidor (usada pelo menu "Abrir UI")
port = 8081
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

fn load_icon() -> Icon {
    // Icone 32x32 RGBA simples (quadrado verde "Q") gerado em codigo para nao depender de arquivo .ico
    let (w, h) = (32u32, 32u32);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let border = x < 2 || x >= w - 2 || y < 2 || y >= h - 2;
            let inner_ring = (x >= 6 && x < w - 6 && y >= 6 && y < h - 6)
                && (x < 9 || x >= w - 9 || y < 9 || y >= h - 9);
            let tail = x >= w - 11 && x < w - 6 && y >= h - 11 && y < h - 6 && x + 5 >= y;
            let on = border || inner_ring || tail;
            if on {
                rgba[idx] = 0x22;     // R
                rgba[idx + 1] = 0xc5; // G
                rgba[idx + 2] = 0x5e; // B
                rgba[idx + 3] = 0xff; // A
            } else {
                rgba[idx] = 0x1a;
                rgba[idx + 1] = 0x1a;
                rgba[idx + 2] = 0x1a;
                rgba[idx + 3] = 0xff;
            }
        }
    }
    Icon::from_rgba(rgba, w, h).expect("icon")
}

struct App {
    state: Arc<State>,
    tray: Option<tray_icon::TrayIcon>,
    start_item: MenuItem,
    stop_item: MenuItem,
    open_item: MenuItem,
    log_item: MenuItem,
    quit_item: MenuItem,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, _id: WindowId, _event: WindowEvent) {}

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // processa eventos de menu
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == self.start_item.id() {
                self.state.start();
            } else if ev.id == self.stop_item.id() {
                self.state.stop();
            } else if ev.id == self.open_item.id() {
                self.state.open_ui();
            } else if ev.id == self.log_item.id() {
                self.state.open_log();
            } else if ev.id == self.quit_item.id() {
                self.state.stop();
                self.tray.take();
                event_loop.exit();
            }
        }
        // consome eventos do tray (clique) para nao acumular
        while let Ok(_ev) = TrayIconEvent::receiver().try_recv() {}

        event_loop.set_control_flow(ControlFlow::Wait);
    }
}

fn main() {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
    let base_dir = exe.parent().unwrap_or(Path::new(".")).to_path_buf();
    let cfg = load_config(&base_dir);
    let log_path = base_dir.join("qwen4-tray.log");
    let state = Arc::new(State { cfg: cfg.clone(), base_dir, log_path, child: Mutex::new(None) });

    state.log("=== Qwen4 Tray iniciando ===");

    let event_loop = EventLoop::new().expect("event loop");

    let start_item = MenuItem::new("Iniciar servidor", true, None);
    let stop_item = MenuItem::new("Parar servidor", true, None);
    let open_item = MenuItem::new(format!("Abrir UI (localhost:{})", cfg.port), true, None);
    let log_item = MenuItem::new("Abrir log", true, None);
    let quit_item = MenuItem::new("Sair (para o servidor)", true, None);
    let menu = Menu::new();
    let _ = menu.append(&start_item);
    let _ = menu.append(&stop_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&open_item);
    let _ = menu.append(&log_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&quit_item);

    let icon = load_icon();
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

    let mut app = App { state, tray: Some(tray), start_item, stop_item, open_item, log_item, quit_item };
    let _ = event_loop.run_app(&mut app);
}
