// ---------------------------------------------------------------------------
// Coleta de metricas do sistema (processos, GPU, RAM/VRAM, estatisticas do
// modelo via log) e thread de amostragem para o servidor HTTP do monitor.
//
// - A thread de amostragem (spawn_snapshot_thread) roda um coletor completo a
//   cada segundo, publica o Snapshot no estado compartilhado (lido pelo
//   servidor HTTP em /api/snapshot) e envia um resumo abreviado (VRAM/RAM) por
//   canal para atualizar o item de menu do tray.
// ---------------------------------------------------------------------------

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sysinfo::{Gpus, MemoryRefreshKind, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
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

#[derive(Default, Clone, Serialize)]
pub struct GlobalStats {
    cpu_pct: f32,
    ram_used: u64,
    ram_total: u64,
    gpu_util: Option<f32>,
    vram_used: Option<u64>,
    vram_total: Option<u64>,
}

#[derive(Default, Clone, Serialize)]
pub struct GroupStats {
    cpu_pct: f32,
    gpu_pct: Option<f32>,
    ram_bytes: u64,
    vram_bytes: Option<u64>,
    disk_read_bps: f64,
    disk_write_bps: f64,
    count: usize,
}

/// Estatisticas do modelo extraidas do log (rustingstrata/llama.cpp).
#[derive(Clone, Serialize)]
pub struct ModelStats {
    uptime_secs: u64,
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

#[derive(Clone, Default, Serialize)]
pub struct NamedGroup {
    name: String,
    stats: GroupStats,
}

#[derive(Clone, Default, Serialize)]
pub struct Snapshot {
    global: GlobalStats,
    groups: Vec<NamedGroup>,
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
    // WSL: lista verificada nesta maquina (Get-Process) — vmmemWSL (a VM em si,
    // Hyper-V Dynamic Memory), wsl.exe/wsl#/wslg (clientes por sessao),
    // wslhost.exe (host por distro) e wslservice.exe — todos cobertos pelo
    // prefixo "wsl"/"vmmem" + wslhost no caminho do exe. NAO somar vmcompute/
    // vmwp: sao servicos Hyper-V compartilhados entre qualquer VM/hipervisor.
    // Obs.: o Working Set do vmmemWSL encolhe sob pressao de RAM no host
    // (ballooning; medido 1 MB <-> ~960 MB em menos de 1 min) — e o mesmo
    // metrico que o Gerenciador de Tarefas mostra, entao bate com ele. A
    // leitura do vmmemWSL vem do watcher WMI (sysinfo retorna 0 p/ ele).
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
        uptime_secs: server_start
            .and_then(|s| SystemTime::now().duration_since(s).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0),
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
// Memoria do vmmemWSL via WMI
//
// O sysinfo CONSEGUE enumerar o vmmemWSL mas falha ao ler seus dados (medido:
// memory=0, virtual=0, exe vazio) — ele roda na Session 0 e o OpenProcess e'
// negado ate para processo elevado (erros 203/5). A classe WMI
// Win32_PerfFormattedData_PerfProc_Process le os mesmos contadores de
// performance que o Gerenciador de Tarefas usa e funciona para processos do
// sistema. Uma thread de fundo consulta a cada 2s e o coletador le o cache.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct VmmemMem {
    working_set: u64,
    private: u64,
}

/// Le uma propriedade de texto do objeto WMI.
fn wmi_str_prop(obj: &windows::Win32::System::Wmi::IWbemClassObject, name: &str) -> Option<String> {
    use windows::core::BSTR;
    use windows::Win32::System::Variant::{VARIANT, VT_BSTR};
    let mut var = VARIANT::default();
    unsafe {
        obj.Get(&BSTR::from(name), 0, &mut var, None, None).ok()?;
        if var.Anonymous.Anonymous.vt.0 == VT_BSTR.0 {
            // NAO criar um BSTR local a partir do pontuador: BSTR tem Drop
            // (SysFreeString) e liberaria memoria pertencente ao WMI — medido,
            // corrompia o heap e derrubava o processo. Convertimos por
            // referencia com TryFrom<&BSTR>, sem transferir ownership.
            let bstr_ref = &var.Anonymous.Anonymous.Anonymous.bstrVal;
            let bstr: &BSTR = &**bstr_ref;
            return String::try_from(bstr).ok();
        }
        None
    }
}

/// Le "WorkingSetPrivate" e "PrivateBytes" do/da(s) processo(s) vmmem*.
fn wmi_u64_prop(obj: &windows::Win32::System::Wmi::IWbemClassObject, name: &str) -> Option<u64> {
    use windows::core::BSTR;
    use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_I2, VT_I4, VT_I8, VT_R8,
        VT_UI1, VT_UI2, VT_UI4, VT_UI8};
    let mut var = VARIANT::default();
    unsafe {
        let hr = obj.Get(&BSTR::from(name), 0, &mut var, None, None);
        match hr {
            Ok(()) => {}
            Err(_) => return None,
        }
        let vt = var.Anonymous.Anonymous.vt.0;
        Some(match vt {
            v if v == VT_BSTR.0 => {
                // Este provider devolve os contadores como BSTR — medido.
                // Igual ao caso do Name: nunca criar BSTR local (Drop = SysFreeString).
                let bstr_ref = &var.Anonymous.Anonymous.Anonymous.bstrVal;
                let bstr: &BSTR = &**bstr_ref;
                let s = String::try_from(bstr).ok()?;
                s.chars().filter(|c| c.is_ascii_digit()).collect::<String>()
                    .parse::<u64>().ok()?
            }
            v if v == VT_I8.0 => var.Anonymous.Anonymous.Anonymous.llVal.max(0) as u64,
            v if v == VT_UI8.0 => var.Anonymous.Anonymous.Anonymous.ullVal,
            v if v == VT_R8.0 => var.Anonymous.Anonymous.Anonymous.dblVal.max(0.0) as u64,
            v if v == VT_I4.0 => var.Anonymous.Anonymous.Anonymous.lVal.max(0) as u64,
            v if v == VT_UI4.0 => var.Anonymous.Anonymous.Anonymous.ulVal as u64,
            v if v == VT_I2.0 => var.Anonymous.Anonymous.Anonymous.iVal.max(0) as u64,
            v if v == VT_UI2.0 => var.Anonymous.Anonymous.Anonymous.uiVal as u64,
            v if v == VT_UI1.0 => var.Anonymous.Anonymous.Anonymous.bVal as u64,
            _ => return None,
        })
    }
}

fn query_vmmem_wmi() -> Option<VmmemMem> {
    use windows::core::BSTR;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx};
    use windows::Win32::System::Wmi::{IWbemClassObject, IWbemLocator, WBEM_FLAG_FORWARD_ONLY};

    // A segurança COM do processo é inicializada uma única vez no início de
    // main() (ver tray/src/main.rs): sem ela, chamadas COM/WMI saem como
    // identidade anônima e o WMI devolve WBEM_E_ACCESS_DENIED (0x80041003),
    // e chamar aqui depois seria rejeitado com 0x80010119.

    // Inicializa o COM para esta thread (o watcher roda em thread própria).
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };

    // CLSID da classe coclass WbemLocator (nao confundir com o IID da
    // interface, que e' 0xdc12a687-...). Fonte: WbemCli.h (SDK Windows),
    // DECLSPEC_UUID("4590f811-1d3a-11d0-891f-00aa004b2e24").
    const CLSID_WBEMLOCATOR: windows::core::GUID = windows::core::GUID {
        data1: 0x4590f811,
        data2: 0x1d3a,
        data3: 0x11d0,
        data4: [0x89, 0x1f, 0x00, 0xaa, 0x00, 0x4b, 0x2e, 0x24],
    };

    let locator: IWbemLocator = match unsafe { CoCreateInstance(&CLSID_WBEMLOCATOR, None, CLSCTX_INPROC_SERVER) } {
        Ok(l) => l,
        Err(_) => return None,
    };
    let services = match unsafe {
        locator
            .ConnectServer(
                &BSTR::from("ROOT\\cimv2"),
                &BSTR::from(""),
                &BSTR::from(""),
                &BSTR::from(""),
                0,
                &BSTR::from(""),
                None,
            )
    } {
        Ok(s) => s,
        Err(_) => return None,
    };
    // Sem WHERE: o filtro server-side WQL nao funciona nesta classe de
    // performance (medido — LIKE 'vmmem%' retornava vazio). Buscamos tudo
    // e filtramos "vmmem" aqui, como o Gerenciador de Tarefas faz.
    let q = "SELECT Name, WorkingSetPrivate, PrivateBytes \
             FROM Win32_PerfFormattedData_PerfProc_Process";
    let enum_ = match unsafe {
        services
            .ExecQuery(&BSTR::from("WQL"), &BSTR::from(q), WBEM_FLAG_FORWARD_ONLY, None)
    } {
        Ok(e) => e,
        Err(_) => return None,
    };
    // IEnumWbemClassObject: le em lotes ate esgotar (ou falhar). Ltimeout
    // longo: a primeira chamada pode levar tempo instanciando os objetos.
    let mut batch = vec![None::<IWbemClassObject>; 32];
    'rounds: for attempt in 0..8 {
        let mut returned = 0u32;
        let hr = unsafe { enum_.Next(3000, &mut batch, &mut returned) };
        if returned > 0 {
            for obj in batch.iter().flatten() {
                let name = match wmi_str_prop(obj, "Name") {
                    Some(n) => n,
                    None => continue,
                };
                if name.to_lowercase().starts_with("vmmem") {
                    let ws = wmi_u64_prop(obj, "WorkingSetPrivate");
                    let private = wmi_u64_prop(obj, "PrivateBytes");
                    if let (Some(ws), Some(private)) = (ws, private) {
                        return Some(VmmemMem { working_set: ws, private });
                    }
                }
            }
        }
        if hr.is_err() {
            break;
        }
        if attempt >= 2 && returned == 0 {
            // duas rodadas seguidas sem objetos: o enumeration realmente
            // esta vazio (ou o provider nao entrega nesta sessao).
            break 'rounds;
        }
    }
    None
}

/// Thread de fundo: atualiza o cache do vmmem* a cada 2s.
fn spawn_vmmem_watcher(shared: Arc<Mutex<Option<VmmemMem>>>) {
    std::thread::spawn(move || loop {
        match query_vmmem_wmi() {
            Some(m) => *shared.lock().unwrap_or_else(|e| e.into_inner()) = Some(m),
            None => {}
        }
        std::thread::sleep(Duration::from_secs(2));
    });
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
    vmmem: Arc<Mutex<Option<VmmemMem>>>,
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
        let vmmem = Arc::new(Mutex::new(None));
        spawn_vmmem_watcher(Arc::clone(&vmmem));
        Self {
            system,
            gpus,
            prev_disk: HashMap::new(),
            last_sample: Instant::now(),
            log_path,
            vmmem,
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
        let mut proc_vram = 0u64; // soma confiavel de VRAM por processo
        let first_gpu = self.gpus.as_ref().and_then(|g| g.first());
        let mut global = GlobalStats {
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
        let mut disk_now: HashMap<usize, (u64, u64)> = HashMap::new();
        // RAM da VM WSL vem do cache do watcher WMI — o sysinfo lista o
        // vmmemWSL mas retorna 0 bytes para ele (processo da Session 0).
        let vmmem_ws = self
            .vmmem
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|m| m.working_set)
            .unwrap_or(0);
        let mut vmmem_counted = false;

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
            g.ram_bytes += if name.to_lowercase().starts_with("vmmem") {
                // Memoria da VM do WSL via WMI (WorkingSetPrivate — o mesmo
                // dado que o Gerenciador de Tarefas mostra na coluna "Memoria").
                // O sysinfo retorna 0 para este processo; conta apenas uma vez
                // (existe um unico vmmem* por host).
                if vmmem_counted { 0 } else { vmmem_counted = true; vmmem_ws }
            } else {
                p.memory()
            };
            if let Some(v) = p.gpu_memory() {
                *g.vram_bytes.get_or_insert(0) += v;
                proc_vram += v;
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

        }
        self.prev_disk = disk_now;

        // VRAM usada: sysinfo (Gpu::used_memory) lê DXGI QueryVideoMemoryInfo e
        // nesta maquina retorna lixo (medido: 9 MiB com ~7.5 GB em uso no
        // nvidia-smi); a soma por processo (Process::gpu_memory) e a fonte
        // confiavel. O total_memory() via DXGI e correto (~7.9 GB vs 8 GB
        // fisicos) e continua vindo de first_gpu no rodape.
        if proc_vram > 0 {
            global.vram_used = Some(proc_vram);
        }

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
                NamedGroup { name: "Qwen4".into(), stats: qwen4.clone() },
                NamedGroup { name: "Opera".into(), stats: groups.remove(&AppGroup::Opera).unwrap_or_default() },
                NamedGroup { name: "Zed".into(), stats: groups.remove(&AppGroup::Zed).unwrap_or_default() },
                NamedGroup { name: "WSL / Ubuntu".into(), stats: groups.remove(&AppGroup::Wsl).unwrap_or_default() },
            ],
            others,
            model,
        }
    }
}

/// Thread de amostragem: publica um Snapshot completo no estado compartilhado
/// (comandos IPC do Tauri leem daqui) e envia um resumo abreviado para o menu
/// do tray. Substitui o antigo coletor dedicado do painel egui + sampler leve.
fn write_diag(log_path: &Path, msg: String) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = writeln!(f, "[QWEN4-TRAY] {msg}");
    }
}

pub fn spawn_snapshot_thread(shared: Arc<Mutex<Option<Snapshot>>>, menu_tx: Sender<MenuSummary>, log_path: PathBuf) {
    std::thread::spawn(move || {
        // Collector::new pode panicar (init do sysinfo) — sem isto a thread morre
        // em silencio e a UI ficaria com "--" para sempre sem nenhuma pista.
        let mut c = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Collector::new(log_path.clone())
        })) {
            Ok(c) => c,
            Err(e) => {
                let msg = if let Some(s) = e.downcast_ref::<&str>() { (*s).to_string() }
                    else if let Some(s) = e.downcast_ref::<String>() { s.clone() }
                    else { "erro desconhecido".to_string() };
                let _ = write_diag(&log_path, format!("[TRAY] Falha ao iniciar coletor: {msg}"));
                // tenta de novo a cada 5 s
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        Collector::new(log_path.clone())
                    })) {
                        Ok(c) => break c,
                        Err(_) => continue,
                    }
                }
            }
        };
        // O primeiro refresh do sysinfo so registra os contadores PDH; o segundo
        // ja traz valores validos (especialmente para GPU por processo).
        let first = c.sample();
        *shared.lock().unwrap_or_else(|e| e.into_inner()) = Some(first.clone());
        let mut snap = first;
        loop {
            std::thread::sleep(SAMPLE_INTERVAL);
            snap = c.sample();
            {
                let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                *guard = Some(snap.clone());
            }
            let _ = menu_tx.send(MenuSummary {
                ram_used: snap.global.ram_used,
                ram_total: snap.global.ram_total,
                vram_used: snap.global.vram_used,
                vram_total: snap.global.vram_total,
            });
        }
    });
}

/// Estado publico de leitura para os comandos IPC (clone barato via Arc).
pub type SharedSnapshot = Arc<Mutex<Option<Snapshot>>>;

