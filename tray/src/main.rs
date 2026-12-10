#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod monitor;
mod server;

use monitor::{MenuSummary, SharedSnapshot};
use muda::{Icon as MenuIcon, IconMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const MAX_LOG_LINES: usize = 4000;
// Tempo em que o servidor é considerado "subindo" (bolinha amarela) depois do spawn,
// antes de virar "rodando" (verde). Model grande pode demorar para carregar.
const START_GRACE: Duration = Duration::from_secs(30);
const SINGLE_INSTANCE_NAME: &str = "Local\\qwen4-tray-instance";
const ERROR_ALREADY_EXISTS: u32 = 183;

#[derive(Clone, Deserialize)]
struct Config {
    #[serde(default = "default_script")]
    script: String,
    #[serde(default = "default_name")]
    name: String,
    #[serde(default = "default_autostart")]
    autostart: bool,
}

fn default_script() -> String {
    "scripts\\iniciar-qwen4.ps1".into()
}
fn default_name() -> String {
    "Qwen4".into()
}
fn default_autostart() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            script: default_script(),
            name: default_name(),
            autostart: default_autostart(),
        }
    }
}

// ---------------------------------------------------------------------------
// Status (verde = rodando, amarelo = subindo, cinza = parado)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Stopped,
    Starting,
    Running,
}

impl Status {
    fn label(&self) -> &'static str {
        match self {
            Status::Stopped => "parado",
            Status::Starting => "subindo...",
            Status::Running => "rodando",
        }
    }

    fn dot_color(&self) -> [u8; 3] {
        match self {
            Status::Stopped => [148, 163, 184], // cinza (slate-400)
            Status::Starting => [234, 179, 8],  // amarelo
            Status::Running => [34, 197, 94],   // verde
        }
    }

    fn color_hex(&self) -> String {
        let c = self.dot_color();
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    }
}

// Estrutura servida pelo HTTP em /api/status.
#[derive(Clone, Serialize)]
pub(crate) struct StatusInfo {
    label: String,
    color: String,
}

struct State {
    cfg: Config,
    base_dir: PathBuf,
    log_path: PathBuf,
    child: Mutex<Option<Child>>,
    started_at: Mutex<Option<Instant>>,
}

pub(crate) fn write_log(log_path: &Path, msg: &str) {
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = writeln!(f, "[{}] {}", now(), msg);
    }
}

impl State {
    fn log(&self, msg: &str) {
        write_log(&self.log_path, msg);
    }

    fn script_path(&self) -> PathBuf {
        let p = PathBuf::from(&self.cfg.script);
        if p.is_absolute() {
            p
        } else {
            self.base_dir.join(p)
        }
    }

    // Maquina de estados: child ausente -> Stopped; child vivo e novo -> Starting;
    // child vivo ha mais que START_GRACE -> Running.
    pub(crate) fn status(&self) -> Status {
        let mut g = self.child.lock().unwrap();
        if let Some(child) = g.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) => {
                    *g = None;
                    *self.started_at.lock().unwrap() = None;
                    Status::Stopped
                }
                Ok(None) => {
                    let started = *self.started_at.lock().unwrap();
                    let started = started.unwrap_or_else(Instant::now);
                    if started.elapsed() >= START_GRACE {
                        Status::Running
                    } else {
                        Status::Starting
                    }
                }
                Err(_) => {
                    *g = None;
                    Status::Stopped
                }
            }
        } else {
            Status::Stopped
        }
    }

    pub(crate) fn start(&self) {
        if self.status() != Status::Stopped {
            self.log("start ignorado: ja esta rodando ou subindo");
            return;
        }
        let script = self.script_path();
        if !script.exists() {
            self.log(&format!(
                "ERRO: script nao encontrado: {}",
                script.display()
            ));
            return;
        }
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ]);
        cmd.arg(&script);
        cmd.current_dir(script.parent().unwrap_or(&self.base_dir));
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.stdin(Stdio::null());
        // Um unico handle de arquivo, clonado para stdout e stderr (mais previsivel).
        let log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path);
        match log_file {
            Ok(f) => {
                cmd.stdout(Stdio::from(f.try_clone().expect("clone stdout")));
                cmd.stderr(Stdio::from(f));
            }
            Err(_) => {
                cmd.stdout(Stdio::null());
                cmd.stderr(Stdio::null());
            }
        }

        match cmd.spawn() {
            Ok(child) => {
                self.log(&format!(
                    "iniciado pid={} script={}",
                    child.id(),
                    script.display()
                ));
                *self.child.lock().unwrap() = Some(child);
                *self.started_at.lock().unwrap() = Some(Instant::now());
            }
            Err(e) => self.log(&format!("ERRO ao iniciar: {e}")),
        }
    }

    pub(crate) fn stop(&self) {
        // taskkill /T mata a arvore (powershell + servidor filho)
        let pid = self.child.lock().unwrap().as_ref().map(|c| c.id());
        let Some(pid) = pid else {
            self.log("stop ignorado: nao esta rodando");
            return;
        };
        let status = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        match status {
            Ok(s) => self.log(&format!("stop pid={pid} status={s}")),
            Err(e) => self.log(&format!("ERRO ao parar pid={pid}: {e}")),
        }
        if let Some(child) = self.child.lock().unwrap().as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        *self.child.lock().unwrap() = None;
        *self.started_at.lock().unwrap() = None;
    }
}

fn now() -> String {
    // formato simples sem deps de time
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = secs / 86400;
    let time_of_day = secs % 86400;
    let h = time_of_day / 3600;
    let m = (time_of_day % 3600) / 60;
    let s = time_of_day % 60;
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

fn load_config(base_dir: &Path, log_path: &Path) -> Config {
    let path = base_dir.join("qwen4-tray.toml");
    match fs::read_to_string(&path) {
        Ok(s) => match toml::from_str::<Config>(&s) {
            Ok(cfg) => cfg,
            Err(e) => {
                // Nunca engolir erro de config em silencio: usuario precisa saber
                // por que o script/porta mudou para o padrao.
                write_log(
                    log_path,
                    &format!(
                        "ERRO: config invalido em {} ({e}); usando padrao",
                        path.display()
                    ),
                );
                Config::default()
            }
        },
        Err(_) => {
            // cria um config padrao para o usuario editar
            let default = r#"# Config do Qwen4 Tray
# Caminho do script (relativo a este .exe ou absoluto)
script = "scripts\\iniciar-qwen4.ps1"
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

fn load_menu_icon(bytes: &[u8]) -> MenuIcon {
    let (rgba, w, h) = decode_png(bytes);
    MenuIcon::from_rgba(rgba, w, h).expect("menu icon")
}

// ---------------------------------------------------------------------------
// Icone do tray com bolinha de status no canto inferior direito
// ---------------------------------------------------------------------------

fn blend(dst: u8, src: u8, a: f32) -> u8 {
    (dst as f32 * (1.0 - a) + src as f32 * a)
        .round()
        .clamp(0.0, 255.0) as u8
}

fn shade(c: [u8; 3], f: f32) -> [u8; 3] {
    [
        (c[0] as f32 * f) as u8,
        (c[1] as f32 * f) as u8,
        (c[2] as f32 * f) as u8,
    ]
}

// Desenha um circulo (anel escuro + preenchido, borda suavizada) sobre o logo do Qwen.
fn with_dot(base: &[u8], w: u32, h: u32, color: [u8; 3]) -> Icon {
    let mut out = base.to_vec();
    let r_fill = 5.5_f64;
    let r_ring = 7.0_f64;
    let cx = w as f64 - (r_ring + 1.0);
    let cy = h as f64 - (r_ring + 1.0);
    let ring = shade(color, 0.5);
    let span = (r_ring + 1.5).ceil() as i32;
    let cx_i = cx.round() as i32;
    let cy_i = cy.round() as i32;
    for dy in -span..=span {
        for dx in -span..=span {
            let (x, y) = (cx_i + dx, cy_i + dy);
            if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                continue;
            }
            let d = ((dx * dx + dy * dy) as f64).sqrt();
            if d > r_ring + 0.5 {
                continue;
            }
            let a = (r_ring + 0.5 - d).clamp(0.0, 1.0) as f32;
            let c = if d <= r_fill { color } else { ring };
            let i = ((y as usize) * w as usize + (x as usize)) * 4;
            out[i] = blend(out[i], c[0], a);
            out[i + 1] = blend(out[i + 1], c[1], a);
            out[i + 2] = blend(out[i + 2], c[2], a);
            out[i + 3] = blend(out[i + 3], 255, a);
        }
    }
    Icon::from_rgba(out, w, h).expect("tray icon with dot")
}

// ---------------------------------------------------------------------------
// Instancia unica (mutex nomeado) — segunda instancia sai com aviso
// ---------------------------------------------------------------------------

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attributes: *const c_void, initial_owner: i32, name: *const u16)
        -> *mut c_void;
    fn GetLastError() -> u32;
}

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(dialog: *const c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

fn ensure_single_instance() -> bool {
    let name = wide(SINGLE_INSTANCE_NAME);
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            // Falha ao criar o mutex: melhor seguir do que travar o app.
            return true;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let text = wide("O Qwen4 Tray ja esta aberto. Verifique a bandeja do sistema.");
            let caption = wide("Qwen4 Tray");
            // MB_OK | MB_ICONINFORMATION
            MessageBoxW(std::ptr::null(), text.as_ptr(), caption.as_ptr(), 0x40);
            return false;
        } else {
            // O handle do mutex precisa viver ate o processo encerrar; como pontuacao
            // nao tem Drop, o SO fecha tudo junto com o processo (sem forget explicito).
            let _ = handle;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Tail incremental do log (mesma logica do antigo log viewer egui)
// ---------------------------------------------------------------------------

pub(crate) struct LogFile {
    path: PathBuf,
    file: Option<fs::File>,
    offset: u64,
    // Bytes ainda nao atribuidos a uma linha completa (preservados como bytes
    // brutos para nao corromper caracteres multibyte divididos entre chunks).
    partial: Vec<u8>,
    lines: Vec<String>,
    version: u64,
}

impl LogFile {
    pub(crate) fn new(path: PathBuf) -> Self {
        let mut f = Self {
            path,
            file: None,
            offset: 0,
            partial: Vec::new(),
            lines: Vec::new(),
            version: 0,
        };
        f.load_initial();
        f
    }

    pub(crate) fn poll(&mut self) {
        if self.file.is_none() {
            self.load_initial();
            return;
        }
        let Ok(meta) = fs::metadata(&self.path) else {
            return;
        };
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
        let Ok(bytes) = fs::read(&self.path) else {
            return;
        };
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
        combined.extend_from_slice(bytes);
        let mut new_lines: Vec<String> = Vec::new();
        let mut rest = 0usize;
        // Divide apenas em bordas de linha: o resto (possivel char multibyte parcial)
        // fica preservado em bytes brutos para o proximo chunk.
        while let Some(nl) = combined[rest..].iter().position(|&b| b == b'\n') {
            let start = rest;
            let end = rest + nl;
            let line = &combined[start..end];
            let line = if line.ends_with(b"\r") {
                &line[..line.len() - 1]
            } else {
                line
            };
            new_lines.push(String::from_utf8_lossy(line).into_owned());
            rest = end + 1;
        }
        self.partial = combined[rest..].to_vec();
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

    pub(crate) fn text(&self) -> String {
        let mut s = self.lines.join("\n");
        if !self.partial.is_empty() {
            s.push('\n');
            s.push_str(&String::from_utf8_lossy(&self.partial));
        }
        s
    }
}

// ---------------------------------------------------------------------------
// Abrir o monitor no navegador padrao (http://127.0.0.1:8082)
// ---------------------------------------------------------------------------

fn open_monitor_browser() {
    // "start" com titulo vazio evita que a URL ser interpretada como caminho.
    let _ = Command::new("cmd")
        .args(["/c", "start", "", server::URL])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

// ---------------------------------------------------------------------------
// Tray worker
//
// muda e tray-icon usam Rc internamente (nao sao Send/Sync), entao o menu e o
// icone vivem e sao mutados numa UNICA thread — que e a mesma que faz o pump de
// mensagens do Win32 (e onde os WndProcs do tray/muda processam WM_COMMAND e as
// notificacoes da bandeja).
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Default)]
struct WinMsg {
    hwnd: usize,
    msg: u32,
    wparam: usize,
    lparam: isize,
}

#[link(name = "user32")]
extern "system" {
    fn PeekMessageW(
        lp_msg: *mut WinMsg,
        hwnd: usize,
        filter_min: u32,
        filter_max: u32,
        flags: u32,
    ) -> i32;
    fn TranslateMessage(lp_msg: *const WinMsg) -> i32;
    fn DispatchMessageW(lp_msg: *const WinMsg) -> isize;
}

const PM_REMOVE: u32 = 1;

struct TrayUi {
    state: Arc<State>,
    status_item: IconMenuItem,
    toggle_item: IconMenuItem,
    summary_item: MenuItem,
    tray: TrayIcon,
    icon_base: (Vec<u8>, u32, u32),
    start_icon: MenuIcon,
    stop_icon: MenuIcon,
    green_dot: MenuIcon,
    yellow_dot: MenuIcon,
    gray_dot: MenuIcon,
    status: Status,
}

impl TrayUi {
    // Atualiza menu, icone do tray e tooltip conforme o status (verde/amarelo/cinza).
    fn refresh(&mut self) {
        let st = self.state.status();
        if st == self.status {
            return;
        }
        self.status = st;
        let (text, dot) = match st {
            Status::Running => ("Status: rodando", &self.green_dot),
            Status::Starting => ("Status: subindo...", &self.yellow_dot),
            Status::Stopped => ("Status: parado", &self.gray_dot),
        };
        self.status_item.set_text(text);
        self.status_item.set_icon(Some(dot.clone()));
        if st == Status::Stopped {
            self.toggle_item.set_text("Iniciar");
            self.toggle_item.set_icon(Some(self.start_icon.clone()));
        } else {
            self.toggle_item.set_text("Parar");
            self.toggle_item.set_icon(Some(self.stop_icon.clone()));
        }
        let name = self.state.cfg.name.as_str();
        let (base, w, h) = &self.icon_base;
        let _ = self
            .tray
            .set_icon(Some(with_dot(base, *w, *h, st.dot_color())));
        let _ = self
            .tray
            .set_tooltip(Some(format!("{} — {}", name, st.label())));
    }
}

fn run_tray_worker(
    state: Arc<State>,
    menu_rx: std::sync::mpsc::Receiver<MenuSummary>,
    quit: Arc<AtomicBool>,
) {
    let start_icon = load_menu_icon(include_bytes!("../assets/menu/start-32.png"));
    let stop_icon = load_menu_icon(include_bytes!("../assets/menu/stop-32.png"));
    let green_dot = load_menu_icon(include_bytes!("../assets/menu/dot-green-32.png"));
    let yellow_dot = load_menu_icon(include_bytes!("../assets/menu/dot-yellow-32.png"));
    let gray_dot = load_menu_icon(include_bytes!("../assets/menu/dot-gray-32.png"));
    let quit_icon = load_menu_icon(include_bytes!("../assets/menu/quit-32.png"));

    let status_item = IconMenuItem::new("Status: parado", false, Some(gray_dot.clone()), None);
    let toggle_item = IconMenuItem::new("Iniciar", true, Some(start_icon.clone()), None);
    let summary_item = MenuItem::new("VRAM -- · RAM --", false, None);
    let show_item = MenuItem::new("Abrir monitor", true, None);
    let quit_item = IconMenuItem::new("Sair", true, Some(quit_icon), None);

    let menu = Menu::new();
    let _ = menu.append(&status_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&toggle_item);
    let _ = menu.append(&show_item);
    let _ = menu.append(&summary_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&quit_item);

    let icon_base = decode_png(include_bytes!("../assets/qwen-32.png"));
    let (base, w, h) = (&icon_base.0, icon_base.1, icon_base.2);
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(format!("{} — {}", state.cfg.name, Status::Stopped.label()))
        .with_icon(with_dot(base, w, h, Status::Stopped.dot_color()))
        .build()
        .expect("tray");

    let toggle_id = toggle_item.id().clone();
    let quit_id = quit_item.id().clone();
    let show_id = show_item.id().clone();

    let mut ui = TrayUi {
        state: state.clone(),
        status_item,
        toggle_item,
        summary_item,
        tray,
        icon_base: (base.clone(), w, h),
        start_icon,
        stop_icon,
        green_dot,
        yellow_dot,
        gray_dot,
        status: Status::Stopped,
    };

    if ui.state.cfg.autostart {
        ui.state.start();
    }
    ui.refresh();

    loop {
        if quit.load(Ordering::Relaxed) {
            break;
        }

        // Resumo RAM/VRAM do coletor -> texto do menu.
        while let Ok(sum) = menu_rx.try_recv() {
            let vram = sum
                .vram_pct()
                .map(|v| format!("{:.0}%", v))
                .unwrap_or_else(|| "--".into());
            ui.summary_item
                .set_text(format!("VRAM {vram} · RAM {:.0}%", sum.ram_pct()));
        }

        // Cliques em itens do menu (chegam via DispatchMessageW abaixo).
        if let Ok(ev) = MenuEvent::receiver().recv_timeout(Duration::from_millis(1)) {
            let id = ev.id();
            if id == &toggle_id {
                if ui.state.status() == Status::Stopped {
                    ui.state.start();
                } else {
                    ui.state.stop();
                }
            } else if id == &show_id {
                open_monitor_browser();
            } else if id == &quit_id {
                quit.store(true, Ordering::Relaxed);
            }
        }

        // Clique no icone da bandeja: apenas abre o menu (nao abre o navegador
        // automaticamente — o monitor so abre via item explicito "Abrir monitor").
        // (TrayIconEvent::Click e consumido aqui para nao logar/ignorar nada.)
        if let Ok(te) = TrayIconEvent::receiver().recv_timeout(Duration::from_millis(1)) {
            let _ = te;
        }

        ui.refresh();

        // Pump de mensagens: e aqui que as notificacoes da bandeja e os
        // WM_COMMAND dos menus chegam ao WndProc (enviando eventos aos canais).
        let mut msg = WinMsg::default();
        if unsafe { PeekMessageW(&mut msg, 0, 0, 0, PM_REMOVE) } != 0 {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        } else {
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    // Sair: para o servidor e encerra; o SO remove o icone com o processo.
    ui.state.stop();
    std::process::exit(0);
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

fn main() {
    // Configura a seguranca COM do processo ANTES de qualquer chamada COM.
    // Sem isso, chamadas marshalled saem como identidade anonima e o WMI
    // devolve WBEM_E_ACCESS_DENIED (0x80041003) — medido nesta maquina.
    unsafe {
        use windows::Win32::System::Com::{
            CoInitializeEx, CoInitializeSecurity, COINIT_APARTMENTTHREADED, EOAC_NONE,
            RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
        };
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = CoInitializeSecurity(
            None,
            -1,
            None,
            None,
            RPC_C_AUTHN_LEVEL_DEFAULT,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
            None,
        );
    }

    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
    let base_dir = exe.parent().unwrap_or(Path::new(".")).to_path_buf();
    let log_path = base_dir.join("qwen4-tray.log");

    // Marca o inicio ANTES de qualquer outra checagem: se o app nao chegar
    // ate aqui, o log fica vazio/ausente e o problema fica dificil de achar.
    write_log(&log_path, "=== Qwen4 Tray iniciando ===");

    if !ensure_single_instance() {
        write_log(&log_path, "Instancia duplicada detectada - encerrando.");
        std::process::exit(0);
    }

    let cfg = load_config(&base_dir, &log_path);
    let state = Arc::new(State {
        cfg: cfg.clone(),
        base_dir: base_dir.clone(),
        log_path: log_path.clone(),
        child: Mutex::new(None),
        started_at: Mutex::new(None),
    });

    let snapshot: SharedSnapshot = Arc::new(Mutex::new(None));
    let (menu_tx, menu_rx) = channel::<MenuSummary>();

    // Thread coletora: publica Snapshot para o servidor HTTP (/api/snapshot) e
    // envia o resumo abreviado (RAM/VRAM) para o menu do tray.
    monitor::spawn_snapshot_thread(snapshot.clone(), menu_tx, log_path.clone());

    let quit = Arc::new(AtomicBool::new(false));

    // Servidor HTTP do monitor (http://127.0.0.1:8082) — substitui a janela Tauri.
    server::spawn(
        state.clone(),
        snapshot.clone(),
        log_path.clone(),
        base_dir.clone(),
    );

    // A thread do tray e dona do menu muda e do icone (Rc) e faz o pump
    // das mensagens Win32 — tudo single-thread, sem Rc cross-thread.
    std::thread::spawn(move || {
        run_tray_worker(state.clone(), menu_rx, quit);
    });

    // O tray worker chama process::exit(0) ao sair; a main so aguarda.
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}
