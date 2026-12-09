// ---------------------------------------------------------------------------
// Monitor do sistema (janela egui em tema escuro + coletor para o menu)
//
// - O tray sobe uma thread leve que envia um resumo abreviado (VRAM/RAM) via
//   canal, drenado no evento loop para atualizar o item do menu.
// - O clique em "Monitor" abre uma segunda instancia deste .exe com
//   --monitor <log>, que roda um coletor completo (processos, GPU, disco) e
//   mostra um painel estilo gerenciador de tarefas em tema escuro.
// ---------------------------------------------------------------------------

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;
use sysinfo::{Gpus, MemoryRefreshKind, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
const MENU_INTERVAL: Duration = Duration::from_secs(2);
const LOG_TAIL_BYTES: u64 = 128 * 1024;

// ---------------------------------------------------------------------------
// Tipos compartilhados
// ---------------------------------------------------------------------------

/// Resumo leve enviado pela thread do tray para o item de menu.
pub struct MenuSummary {
    pub ram_used: u64,
    pub ram_total: u64,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
}

impl MenuSummary {
    pub fn ram_pct(&self) -> f32 {
        if self.ram_total == 0 {
            0.0
        } else {
            self.ram_used as f32 / self.ram_total as f32 * 100.0
        }
    }

    pub fn vram_pct(&self) -> Option<f32> {
        match (self.vram_used, self.vram_total) {
            (Some(u), Some(t)) if t > 0 => Some(u as f32 / t as f32 * 100.0),
            _ => None,
        }
    }
}

#[derive(Default, Clone)]
struct GlobalStats {
    cpu_pct: f32,
    ram_used: u64,
    ram_total: u64,
    gpu_util: Option<f32>,
    vram_used: Option<u64>,
    vram_total: Option<u64>,
}

#[derive(Default, Clone)]
struct GroupStats {
    cpu_pct: f32,
    gpu_pct: Option<f32>,
    ram_bytes: u64,
    vram_bytes: Option<u64>,
    disk_read_bps: f64,
    disk_write_bps: f64,
    count: usize,
}

#[derive(Clone)]
struct ProcRow {
    label: String,
    cpu_pct: f32,
    gpu_pct: Option<f32>,
    ram_bytes: u64,
    vram_bytes: Option<u64>,
}

/// Estatisticas do modelo extraidas do log (rustingstrata/llama.cpp).
#[derive(Clone)]
struct ModelStats {
    uptime: Duration,
    tok_s: Option<f32>,
    ttft_secs: Option<f32>,
    ctx_used: Option<u64>,
    ctx_size: Option<u64>,
    kv_mb: Option<u64>,
    weights_mb: Option<u64>,
    prefill_mb: Option<u64>,
    experts_on_gpu: Option<(usize, usize)>,
    expert_hit_pct: Option<f32>,
    mtp_acc_pct: Option<f32>,
}

#[derive(Clone)]
#[derive(Default)]
struct Snapshot {
    global: GlobalStats,
    groups: Vec<(String, GroupStats)>,
    qwen4_rows: Vec<ProcRow>,
    others: GroupStats,
    model: Option<ModelStats>,
}

// ---------------------------------------------------------------------------
// Classificacao de processos
// ---------------------------------------------------------------------------

#[derive(PartialEq, Eq, Clone, Copy, Hash)]
enum AppGroup {
    Qwen4,
    Opera,
    Zed,
    Wsl,
    Other,
}

fn classify(exe: &str, name: &str) -> AppGroup {
    let hay = format!("{} {}", exe.to_lowercase(), name.to_lowercase());
    if hay.contains("rustingstrata")
        || hay.starts_with("llama")
        || hay.contains("llama-server")
        || hay.contains("\\qwen4\\")
    {
        AppGroup::Qwen4
    } else if name.to_lowercase().starts_with("opera") {
        AppGroup::Opera
    } else if name.to_lowercase().starts_with("zed") {
        AppGroup::Zed
    } else if name.to_lowercase().starts_with("wsl")
        || name.to_lowercase().starts_with("vmmem")
        || hay.contains("wslhost")
    {
        AppGroup::Wsl
    } else {
        AppGroup::Other
    }
}

// ---------------------------------------------------------------------------
// Parser do log (sem regex, apenas substring/split)
// ---------------------------------------------------------------------------

fn read_tail(path: &Path) -> String {
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(LOG_TAIL_BYTES);
    use std::io::{Read, Seek, SeekFrom};
    let _ = f.seek(SeekFrom::Start(start));
    let mut buf = String::with_capacity((len.saturating_sub(start)) as usize + 1);
    let _ = f.read_to_string(&mut buf);
    buf
}

fn num_after(line: &str, marker: &str) -> Option<f64> {
    let idx = line.find(marker)?;
    let rest = &line[idx + marker.len()..];
    let tok: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    tok.parse::<f64>().ok()
}

fn parse_int(line: &str, marker: &str) -> Option<u64> {
    num_after(line, marker).map(|v| v.round() as u64)
}

fn parse_model_stats(log_path: &Path, server_start: Option<SystemTime>) -> Option<ModelStats> {
    let text = read_tail(log_path);
    if text.is_empty() {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();

    // ultima linha "done:" completa
    let done = lines
        .iter()
        .rev()
        .find(|l| l.contains("] done:") || l.contains("done:"))?;
    let mut stats = ModelStats {
        uptime: server_start
            .and_then(|s| SystemTime::now().duration_since(s).ok())
            .unwrap_or(Duration::ZERO),
        tok_s: num_after(done, "decode ").map(|v| v as f32),
        ttft_secs: None,
        ctx_used: None,
        ctx_size: None,
        kv_mb: None,
        weights_mb: None,
        prefill_mb: None,
        experts_on_gpu: None,
        expert_hit_pct: None,
        mtp_acc_pct: None,
    };

    if stats.tok_s.is_none() {
        // fallback: ultima linha "decode:" curta (geracao em andamento)
        if let Some(line) = lines
            .iter()
            .rev()
            .find(|l| l.contains("] decode:") && !l.contains("done:"))
        {
            stats.tok_s = num_after(line, "decode: ").map(|v| v as f32);
        }
    }

    // prompt=N tok (M cached) -> G tok in T s, decode X tok/s, prefill Y tok/s
    if let Some(prompt) = parse_int(done, "prompt=") {
        stats.ctx_used = Some(prompt);
        if let Some(paren) = done.find(" (") {
            let inner = &done[paren + 2..];
            if let Some(close) = inner.find(')') {
                let cached = inner[..close].parse::<u64>().unwrap_or(0);
                let uncached = prompt.saturating_sub(cached);
                if uncached > 0 {
                    if let Some(prefill) = num_after(done, "prefill ") {
                        if prefill > 0.0 {
                            stats.ttft_secs = Some((uncached as f64 / prefill) as f32);
                        }
                    }
                }
            }
        }
    }

    stats.expert_hit_pct = num_after(done, "expert hit rate ").map(|v| v as f32);
    if let Some(acc) = done.find("MTP drafts accepted ") {
        let rest = &done[acc + 20..];
        if let Some(paren) = rest.find('(') {
            let inner = &rest[paren + 1..];
            if let Some(pct) = inner.find('%') {
                stats.mtp_acc_pct = inner[..pct].trim().parse::<f32>().ok();
            }
        }
    }

    // ultima linha "GPU memory: <W> MB for weights and state (KV <K> MB for
    // <C> tokens, prefill <P> MB), <E> of <T> experts on the GPU in <X> MB"
    if let Some(gpu_line) = lines.iter().rev().find(|l| l.contains("GPU memory:")) {
        stats.weights_mb = parse_int(gpu_line, "GPU memory: ");
        if let Some(kv_open) = gpu_line.find("(KV ") {
            let inner = &gpu_line[kv_open + 4..];
            if let Some(mb_idx) = inner.find(" MB") {
                stats.kv_mb = inner[..mb_idx].trim().parse::<u64>().ok();
            }
            if let Some(tok_idx) = inner.find(" for ") {
                let after = &inner[tok_idx + 5..];
                if let Some(space) = after.find(' ') {
                    stats.ctx_size = after[..space].parse::<u64>().ok();
                }
            }
        }
        if let Some(p) = gpu_line.find(", prefill ") {
            let rest = &gpu_line[p + 10..];
            if let Some(mb_idx) = rest.find(" MB") {
                stats.prefill_mb = rest[..mb_idx].trim().parse::<u64>().ok();
            }
        }
        // "N of M experts on the GPU"
        if let Some(on_idx) = gpu_line.find(" of ") {
            let before = gpu_line[..on_idx].rsplit(", ").next().unwrap_or("");
            let after = &gpu_line[on_idx + 4..];
            if let Some(space) = after.find(' ') {
                let total: usize = after[..space].parse().ok()?;
                let on_gpu: usize = before.trim().parse().ok()?;
                if after[space + 1..].starts_with("experts") {
                    stats.experts_on_gpu = Some((on_gpu, total));
                }
            }
        }
    }

    // ultima linha "settings: ctx <C>" (fallback do tamanho de contexto)
    if stats.ctx_size.is_none() {
        if let Some(line) = lines.iter().rev().find(|l| l.contains("settings:")) {
            stats.ctx_size = parse_int(line, "ctx ");
        }
    }

    Some(stats)
}

// ---------------------------------------------------------------------------
// Coletador (thread) do painel do monitor
// ---------------------------------------------------------------------------

struct Collector {
    system: System,
    gpus: Option<Gpus>,
    prev_disk: HashMap<usize, (u64, u64)>,
    last_sample: Instant,
    log_path: PathBuf,
}

impl Collector {
    fn new(log_path: PathBuf) -> Self {
        let system = System::new_with_specifics(
            RefreshKind::nothing()
                .with_processes(ProcessRefreshKind::everything())
                .with_memory(MemoryRefreshKind::everything()),
        )
        .unwrap_or_else(|e| panic!("sysinfo init: {e}"));
        let gpus = Gpus::new_with_refreshed_list().ok();
        Self {
            system,
            gpus,
            prev_disk: HashMap::new(),
            last_sample: Instant::now(),
            log_path,
        }
    }

    fn sample(&mut self) -> Snapshot {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::everything(),
        );
        self.system.refresh_memory();
        if let Some(gpus) = &mut self.gpus {
            gpus.refresh(false);
        }
        let dt = self.last_sample.elapsed().as_secs_f64().max(0.001);
        self.last_sample = Instant::now();

        // ---- metricas globais ----
        let first_gpu = self.gpus.as_ref().and_then(|g| g.first());
        let global = GlobalStats {
            cpu_pct: self
                .system
                .cpus()
                .iter()
                .map(|c| c.usage())
                .sum::<f32>()
                / self.system.cpus().len().max(1) as f32,
            ram_used: self.system.used_memory(),
            ram_total: self.system.total_memory(),
            gpu_util: first_gpu.and_then(|g| g.usage()),
            vram_used: first_gpu.and_then(|g| g.used_memory()),
            vram_total: first_gpu.and_then(|g| g.total_memory()),
        };

        // ---- grupos ----
        let mut groups: HashMap<AppGroup, GroupStats> = HashMap::new();
        let mut rows_qwen4: Vec<ProcRow> = Vec::new();
        let mut disk_now: HashMap<usize, (u64, u64)> = HashMap::new();

        for (pid, p) in self.system.processes() {
            let name = p.name().to_string_lossy().into_owned();
            let exe = p
                .exe()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default();
            let group = classify(&exe, &name);
            let pid_us = usize::from(*pid);

            let g = groups.entry(group).or_default();
            g.count += 1;
            g.cpu_pct += p.cpu_usage();
            if let Some(u) = p.gpu_usage() {
                *g.gpu_pct.get_or_insert(0.0) += u;
            }
            g.ram_bytes += p.memory();
            if let Some(v) = p.gpu_memory() {
                *g.vram_bytes.get_or_insert(0) += v;
            }

            // delta de disco entre refreshes (sysinfo ja faz saturating_sub
            // dos contadores antigos, entao usamos o valor direto / dt)
            let du = p.disk_usage();
            disk_now.insert(pid_us, (du.read_bytes, du.written_bytes));
            if let Some((pr, pw)) = self.prev_disk.get(&pid_us) {
                let dr = du.read_bytes.saturating_sub(*pr);
                let dw = du.written_bytes.saturating_sub(*pw);
                g.disk_read_bps += dr as f64 / dt;
                g.disk_write_bps += dw as f64 / dt;
            }

            if group == AppGroup::Qwen4 {
                rows_qwen4.push(ProcRow {
                    label: name,
                    cpu_pct: p.cpu_usage(),
                    gpu_pct: p.gpu_usage(),
                    ram_bytes: p.memory(),
                    vram_bytes: p.gpu_memory(),
                });
            }
        }
        self.prev_disk = disk_now;

        // uptime do servidor: primeiro processo rustingstrata/llama encontrado
        let server_start = self
            .system
            .processes()
            .iter()
            .find(|(_, p)| {
                let n = p.name().to_string_lossy().to_lowercase();
                n.contains("rustingstrata") || n.starts_with("llama")
            })
            .map(|(_, p)| UNIX_EPOCH + Duration::from_secs(p.start_time()));

        let model = parse_model_stats(&self.log_path, server_start);

        let qwen4 = groups.remove(&AppGroup::Qwen4).unwrap_or_default();
        let others = groups.remove(&AppGroup::Other).unwrap_or_default();

        Snapshot {
            global,
            groups: vec![
                ("Opera".into(), groups.remove(&AppGroup::Opera).unwrap_or_default()),
                ("Zed".into(), groups.remove(&AppGroup::Zed).unwrap_or_default()),
                ("Qwen4".into(), qwen4.clone()),
                ("WSL / Ubuntu".into(), groups.remove(&AppGroup::Wsl).unwrap_or_default()),
            ],
            qwen4_rows: rows_qwen4,
            others,
            model,
        }
    }
}

fn run_collector(tx: Sender<Snapshot>, log_path: PathBuf) {
    let mut c = Collector::new(log_path);
    // O primeiro refresh do sysinfo so registra os contadores PDH; o segundo
    // ja traz valores validos (especialmente para GPU por processo).
    c.sample();
    loop {
        std::thread::sleep(SAMPLE_INTERVAL);
        let snap = c.sample();
        if tx.send(snap).is_err() {
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// Thread leve para o menu do tray (sem varredura de processos)
// ---------------------------------------------------------------------------

pub fn spawn_menu_sampler(tx: Sender<MenuSummary>) {
    std::thread::spawn(move || {
        let Ok(mut system) =
            System::new_with_specifics(RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()))
        else {
            return;
        };
        let mut gpus = Gpus::new_with_refreshed_list().ok();
        loop {
            std::thread::sleep(MENU_INTERVAL);
            system.refresh_memory();
            if let Some(g) = &mut gpus {
                g.refresh(false);
            }
            let first = gpus.as_ref().and_then(|g| g.first());
            let _ = tx.send(MenuSummary {
                ram_used: system.used_memory(),
                ram_total: system.total_memory(),
                vram_used: first.and_then(|g| g.used_memory()),
                vram_total: first.and_then(|g| g.total_memory()),
            });
        }
    });
}

// ---------------------------------------------------------------------------
// Janela do monitor (tema escuro, estilo gerenciador de tarefas)
// ---------------------------------------------------------------------------

fn gb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0 * 1024.0)
}

fn mbps(bps: f64) -> f64 {
    bps / (1024.0 * 1024.0)
}

/// Alinha o texto a direita dentro de uma largura fixa (funciona bem com fonte
/// monoespacada, imitando as colunas alinhadas do gerenciador de tarefas).
fn rpad(text: &str, width: usize) -> String {
    format!("{:>width$}", text)
}

struct MonitorApp {
    rx: Receiver<Snapshot>,
    latest: Option<Snapshot>,
}

impl MonitorApp {
    fn new(rx: Receiver<Snapshot>) -> Self {
        Self {
            rx,
            latest: None,
        }
    }

    fn metric_row(
        ui: &mut egui::Ui,
        name: &str,
        g: &GroupStats,
        ram_total: u64,
        vram_total: Option<u64>,
        strong: bool,
    ) {
        let dim = g.count == 0;
        let text_color = if dim {
            egui::Color32::from_gray(130)
        } else {
            egui::Color32::LIGHT_GRAY
        };

        let ram_pct = if ram_total > 0 {
            g.ram_bytes as f32 / ram_total as f32 * 100.0
        } else {
            0.0
        };
        let vram_txt = match (g.vram_bytes, vram_total) {
            (Some(v), Some(t)) if t > 0 => {
                format!("{:.2} GB ({:.0}%)", gb(v), v as f32 / t as f32 * 100.0)
            }
            (Some(v), _) => format!("{:.2} GB", gb(v)),
            _ => "--".into(),
        };
        let disk = format!(
            "{:.1} / {:.1}",
            mbps(g.disk_read_bps),
            mbps(g.disk_write_bps)
        );
        let gpu = g
            .gpu_pct
            .map(|v| format!("{:.1}%", v))
            .unwrap_or_else(|| "--".into());
        let ram = format!("{:.2} GB ({:.0}%)", gb(g.ram_bytes), ram_pct);
        let cpu = format!("{:.1}%", g.cpu_pct);

        let name_color = if strong {
            egui::Color32::from_rgb(235, 236, 240)
        } else {
            text_color
        };
        let mut name_rt = egui::RichText::new(name).size(13.0).color(name_color);
        if strong {
            name_rt = name_rt.strong();
        }
        ui.label(name_rt);

        let cell = |ui: &mut egui::Ui, text: String, width: usize| {
            let mut rt = egui::RichText::new(rpad(&text, width)).monospace().size(12.0);
            if dim {
                rt = rt.color(egui::Color32::from_gray(130));
            }
            ui.add(egui::Label::new(rt));
        };
        cell(ui, cpu, 6);
        cell(ui, ram, 17);
        cell(ui, vram_txt, 17);
        cell(ui, gpu, 6);
        cell(ui, disk, 16);
        ui.end_row();
    }
}

impl eframe::App for MonitorApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        use egui::{Color32, RichText};

        while let Ok(snap) = self.rx.try_recv() {
            self.latest = Some(snap);
        }

        let Some(snap) = self.latest.clone() else {
            ui.centered_and_justified(|ui| ui.label("Coletando dados do sistema..."));
            ui.ctx().request_repaint_after(Duration::from_millis(300));
            return;
        };

        let ram_total = snap.global.ram_total;
        let vram_total = snap.global.vram_total;

        // ---- header com metricas globais ----
        ui.horizontal(|ui| {
            ui.heading("Qwen4 - Monitor do sistema");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let vram = snap
                    .global
                    .vram_used
                    .zip(vram_total)
                    .map(|(u, t)| {
                        if t > 0 {
                            format!(
                                "VRAM {:.2}/{:.2} GB ({:.0}%)",
                                gb(u),
                                gb(t),
                                u as f32 / t as f32 * 100.0
                            )
                        } else {
                            "VRAM --".into()
                        }
                    })
                    .unwrap_or_else(|| "VRAM --".into());
                let gpu_u = snap
                    .global
                    .gpu_util
                    .map(|v| format!("GPU {:.0}%", v))
                    .unwrap_or_else(|| "GPU --".into());
                let ram = if ram_total > 0 {
                    format!(
                        "RAM {:.1}/{:.1} GB ({:.0}%)",
                        gb(snap.global.ram_used),
                        gb(ram_total),
                        snap.global.ram_used as f32 / ram_total as f32 * 100.0
                    )
                } else {
                    "RAM --".into()
                };
                ui.label(
                    RichText::new(vram)
                        .color(Color32::from_rgb(96, 205, 120))
                        .monospace()
                        .size(13.0),
                );
                ui.separator();
                ui.label(RichText::new(gpu_u).monospace().size(13.0));
                ui.separator();
                ui.label(RichText::new(ram).monospace().size(13.0));
                ui.separator();
                ui.label(RichText::new(format!("CPU {:.0}%", snap.global.cpu_pct)).monospace().size(13.0));
            });
        });
        ui.separator();

        // ---- tabela de processos (estilo gerenciador de tarefas) ----
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("proc_table")
                .num_columns(6)
                .spacing([8.0, 3.0])
                .striped(true)
                .min_row_height(19.0)
                .show(ui, |ui| {
                    // cabecalho das colunas numericas (mesma largura que as celulas)
                    let head = |ui: &mut egui::Ui, t: &str, w: usize| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(rpad(t, w)).weak().monospace().size(12.0),
                            ),
                        );
                    };
                    ui.label(RichText::new("Processo").strong().size(13.0));
                    head(ui, "CPU %", 6);
                    head(ui, "Memória", 17);
                    head(ui, "VRAM", 17);
                    head(ui, "GPU", 6);
                    head(ui, "Disco R/W MB/s", 16);
                    ui.end_row();

                    for (label, g) in &snap.groups {
                        let name = if g.count > 0 {
                            format!("{} · {} proc", label, g.count)
                        } else {
                            format!("{} · 0 proc", label)
                        };
                        Self::metric_row(ui, &name, g, ram_total, vram_total, true);

                        // subitens do Qwen4 (processos individuais)
                        if label == "Qwen4" {
                            for row in &snap.qwen4_rows {
                                let sub = GroupStats {
                                    cpu_pct: row.cpu_pct,
                                    gpu_pct: row.gpu_pct,
                                    ram_bytes: row.ram_bytes,
                                    vram_bytes: row.vram_bytes,
                                    disk_read_bps: 0.0,
                                    disk_write_bps: 0.0,
                                    count: 0,
                                };
                                Self::metric_row(
                                    ui,
                                    &format!("    {}", row.label),
                                    &sub,
                                    ram_total,
                                    vram_total,
                                    false,
                                );
                            }
                            if let Some(m) = &snap.model {
                                let mut parts: Vec<String> = Vec::new();
                                if let Some(w) = m.weights_mb {
                                    parts.push(format!("modelos {} MB", w));
                                }
                                if let Some(kv) = m.kv_mb {
                                    parts.push(format!("contexto (KV) {} MB", kv));
                                }
                                if let Some(p) = m.prefill_mb {
                                    parts.push(format!("prefill {} MB", p));
                                }
                                if let Some((on, total)) = m.experts_on_gpu {
                                    parts.push(format!("experts {} / {} na GPU", on, total));
                                }
                                if !parts.is_empty() {
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new(format!("GPU: {}", parts.join(" · ")))
                                            .weak()
                                            .size(12.0),
                                    );
                                    ui.end_row();
                                }
                            }
                        }
                    }

                    // outros processos (somados)
                    ui.add_space(4.0);
                    Self::metric_row(
                        ui,
                        &format!("Outros processos · {} proc", snap.others.count),
                        &snap.others,
                        ram_total,
                        vram_total,
                        true,
                    );
                });

            // ---- estatisticas do modelo ----
            ui.add_space(10.0);
            ui.separator();
            ui.label(RichText::new("Modelo (Qwen4)").strong().size(14.0));
            if let Some(m) = &snap.model {
                let fmt_time = |d: Duration| {
                    format!(
                        "{}h {:02}m {:02}s",
                        d.as_secs() / 3600,
                        (d.as_secs() / 60) % 60,
                        d.as_secs() % 60
                    )
                };
                let mut rows: Vec<(String, String)> = vec![
                    (
                        "uptime".into(),
                        if m.uptime.is_zero() {
                            "--".into()
                        } else {
                            fmt_time(m.uptime)
                        },
                    ),
                    ("tokens/s".into(), m.tok_s.map(|v| format!("{:.1}", v)).unwrap_or_else(|| "--".into())),
                    ("TTFT (est.)".into(), m.ttft_secs.map(|v| format!("{:.2} s", v)).unwrap_or_else(|| "--".into())),
                    ("expert hit rate".into(), m.expert_hit_pct.map(|v| format!("{:.1}%", v)).unwrap_or_else(|| "--".into())),
                    ("MTP aceitos".into(), m.mtp_acc_pct.map(|v| format!("{:.1}%", v)).unwrap_or_else(|| "--".into())),
                ];
                if let (Some(used), Some(size)) = (m.ctx_used, m.ctx_size) {
                    let pct = used as f32 / size as f32 * 100.0;
                    rows.push((
                        "contexto usado".into(),
                        format!("{} / {} tok ({:.0}%)", used, size, pct),
                    ));
                }
                if let Some(kv) = m.kv_mb {
                    rows.push(("cache KV".into(), format!("{} MB", kv)));
                }
                for (k, v) in rows {
                    if !v.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::Label::new(RichText::new(k).weak())
                                    .wrap_mode(egui::TextWrapMode::Extend),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(v).monospace());
                            });
                        });
                    }
                }
            } else {
                ui.label(RichText::new("sem dados de modelo no log").weak());
            }
        });

        ui.ctx().request_repaint_after(SAMPLE_INTERVAL / 4);
    }
}

pub fn run_monitor(log_path: PathBuf) -> eframe::Result {
    let (tx, rx) = channel::<Snapshot>();
    std::thread::spawn(move || run_collector(tx, log_path));

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 620.0])
            .with_min_inner_size([700.0, 360.0])
            .with_title("Qwen4 - Monitor do sistema"),
        ..Default::default()
    };

    eframe::run_native(
        "Qwen4 - Monitor",
        options,
        Box::new(move |cc| {
            let mut visuals = egui::Visuals::dark();
            // tema mais escuro, quase preto, como na referencia (task manager)
            visuals.panel_fill = egui::Color32::from_rgb(17, 18, 23);
            visuals.window_fill = egui::Color32::from_rgb(17, 18, 23);
            visuals.extreme_bg_color = egui::Color32::from_rgb(11, 12, 16);
            visuals.faint_bg_color = egui::Color32::from_rgb(25, 27, 33); // faixas zebradas
            visuals.selection.bg_fill = egui::Color32::from_rgb(56, 97, 203);
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(MonitorApp::new(rx)) as Box<dyn eframe::App>)
        }),
    )
}