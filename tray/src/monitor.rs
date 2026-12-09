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
use std::sync::{Arc, Mutex};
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
                ("Opera".into(), groups.remove(&AppGroup::Opera).unwrap_or_default()),
                ("Zed".into(), groups.remove(&AppGroup::Zed).unwrap_or_default()),
                ("Qwen4".into(), qwen4.clone()),
                ("WSL / Ubuntu".into(), groups.remove(&AppGroup::Wsl).unwrap_or_default()),
            ],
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
            system.refresh_processes_specifics(
                ProcessesToUpdate::All,
                false,
                ProcessRefreshKind::nothing().with_gpu_memory(),
            );
            if let Some(g) = &mut gpus {
                g.refresh(false);
            }
            let first = gpus.as_ref().and_then(|g| g.first());
            let proc_vram: u64 = system
                .processes()
                .iter()
                .filter_map(|(_, p)| p.gpu_memory())
                .sum();
            let _ = tx.send(MenuSummary {
                ram_used: system.used_memory(),
                ram_total: system.total_memory(),
                vram_used: if proc_vram > 0 {
                    Some(proc_vram)
                } else {
                    first.and_then(|g| g.used_memory())
                },
                vram_total: first.and_then(|g| g.total_memory()),
            });
        }
    });
}

// ---------------------------------------------------------------------------
// Janela do monitor (tema escuro, basedo nas referencias de docs/references/)
//
// Bloco 1 (topo): painel de telemetria em 3 colunas — PERFORMANCE | CONTEXT |
//   ENGRAMS / EXPERTS (inference-telemetry.png).
// Bloco 2 (baixo): memoria alocada em arvore + lista de processos com swatches
//   e rodape "TOTAL DO SISTEMA" (memory-allocation.png).
// ---------------------------------------------------------------------------

fn gb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0 * 1024.0)
}

/// Alinha o texto a direita dentro de uma largura fixa de colunas (padrao
/// das referencias visuais).
fn rpad(text: &str, width: usize) -> String {
    format!("{:>width$}", text)
}

/// Formata bytes como "7.92 GB" ou "360 MB", como nas referencias.
fn fmt_size(bytes: u64) -> String {
    let b = bytes as f64;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    if b >= GB { format!("{:.2} GB", b / GB) } else { format!("{:.0} MB", b / (1024.0 * 1024.0)) }
}

/// Formata um valor de memoria opcional ("--" quando ausente).
fn fmt_size_opt(mb: Option<u64>) -> String {
    mb.map(|v| fmt_size(v * 1024 * 1024)).unwrap_or_else(|| "--".into())
}

/// 4897 -> "4,897" (separador de milhares com virgula).
fn fmt_tokens(n: u64) -> String {
    let s = n.to_string();
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + 1);
    for (i, &c) in b.iter().enumerate() {
        if i > 0 && (b.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c as char);
    }
    out
}

/// Duracao como "00:57:17" (hh:mm:ss).
fn fmt_uptime(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

// Cores extraidas das imagens de referencia (docs/references/).
const C_HEADING: egui::Color32 = egui::Color32::from_rgb(158, 154, 250); // titulos lilas
const C_LABEL: egui::Color32 = egui::Color32::from_rgb(169, 179, 201);   // labels azul-acinzentados
const C_VALUE: egui::Color32 = egui::Color32::from_rgb(240, 242, 250);   // valores brancos
const C_NAME: egui::Color32 = egui::Color32::from_rgb(216, 221, 235);    // nomes de processos
const C_ACCENT: egui::Color32 = egui::Color32::from_rgb(167, 139, 250);  // violeta (Qwen4)
const C_DIM: egui::Color32 = egui::Color32::from_gray(128);              // cabecalhos/ausentes

// Quadrados coloridos de cada grupo (memory-allocation.png).
const SW_OPERA: egui::Color32 = egui::Color32::from_rgb(239, 68, 68);
const SW_ZED: egui::Color32 = egui::Color32::from_rgb(59, 130, 246);
const SW_WSL: egui::Color32 = egui::Color32::from_rgb(34, 197, 94);
const SW_OTHER: egui::Color32 = egui::Color32::from_rgb(148, 163, 184);
const SW_TOTAL: egui::Color32 = egui::Color32::from_rgb(240, 242, 250); // quadrado branco da linha TOTAL

const RAM_COL: usize = 15; // largura em caracteres da coluna RAM
const VRAM_COL: usize = 13; // largura em caracteres da coluna VRAM

struct MonitorApp {
    rx: Receiver<Snapshot>,
    latest: Option<Snapshot>,
    qwen4_expanded: bool,
}

impl MonitorApp {
    fn new(rx: Receiver<Snapshot>) -> Self {
        Self {
            rx,
            latest: None,
            qwen4_expanded: true,
        }
    }

    /// Uma coluna do painel de telemetria: titulo lilaz + linhas label/valor.
    fn telemetry_column(ui: &mut egui::Ui, title: &str, rows: &[(&str, String)]) {
        ui.label(egui::RichText::new(title).color(C_HEADING).monospace().strong().size(13.5));
        ui.add_space(8.0);
        for (k, v) in rows {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(*k).color(C_LABEL).size(13.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(v)
                            .monospace()
                            .strong()
                            .color(C_VALUE)
                            .size(13.5),
                    );
                });
            });
        }
    }

    /// Celula numerica (RAM / VRAM) com rpad em fonte monoespacada.
    fn value_cell(ui: &mut egui::Ui, text: &str, width: usize, color: egui::Color32, strong: bool) {
        let mut rt = egui::RichText::new(rpad(text, width))
            .monospace()
            .size(13.0)
            .color(color);
        if strong {
            rt = rt.strong();
        }
        ui.label(rt);
    }

    /// Linha de grupo simples (Opera/Zed/WSL/Outros): swatch + nome + RAM/VRAM.
    ///
    /// IMPORTANTE: swatch e nome precisam ficar na MESMA celula da Grade.
    /// O egui 0.38 avanca uma coluna por widget adicionado (sem wrap por
    /// num_columns), entao swatch e nome separados empurram o nome para
    /// baixo do cabecalho "RAM" e os valores para fora da grade.
    fn group_row(
        ui: &mut egui::Ui,
        label: &str,
        swatch_color: egui::Color32,
        g: &GroupStats,
        _vram_total: Option<u64>,
    ) {
        ui.horizontal(|ui| {
            Self::swatch(ui, swatch_color);
            ui.label(egui::RichText::new(label).color(C_NAME).monospace().size(12.5));
        });
        let dim = g.count == 0;
        let name_color = if dim { C_DIM } else { C_NAME };
        let ram = if dim { "--".into() } else { fmt_size(g.ram_bytes) };
        let vram = match g.vram_bytes {
            Some(v) if v > 0 => fmt_size(v),
            _ => "--".into(),
        };
        Self::value_cell(ui, &ram, RAM_COL, name_color, false);
        Self::value_cell(ui, &vram, VRAM_COL, name_color, false);
        ui.end_row();
    }

    /// Quadrado colorido + espaco antes do nome da linha de grupo.
    fn swatch(ui: &mut egui::Ui, color: egui::Color32) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
        ui.painter().rect_filled(rect.shrink(1.0), 1.5, color);
        ui.add_space(7.0);
    }

    /// Traço horizontal pintado (substitui ui.separator): linha cinza com um
    /// trecho roxo proporcional à memória usada pelo Qwen4, como na referencia.
    fn paint_accent_separator(
        painter: &egui::Painter,
        rect: egui::Rect,
        y: f32,
        frac: f32,
    ) {
        // linha cinza completa
        let a = egui::pos2(rect.min.x, y);
        let b = egui::pos2(rect.max.x, y);
        painter.line_segment([a, b], egui::Stroke::new(1.2, egui::Color32::from_gray(58)));
        // trecho roxo ate a fracao indicada
        if frac > 0.02 {
            let end = egui::pos2(rect.min.x + rect.width() * frac.clamp(0.0, 1.0), y);
            painter.line_segment([a, end], egui::Stroke::new(1.8, C_ACCENT));
        }
    }
}

impl eframe::App for MonitorApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        use egui::RichText;

        while let Ok(snap) = self.rx.try_recv() {
            self.latest = Some(snap);
        }


        let Some(snap) = self.latest.clone() else {
            ui.centered_and_justified(|ui| ui.label("Coletando dados do sistema..."));
            ui.ctx().request_repaint_after(Duration::from_millis(300));
            return;
        };

        let mut frame = egui::Frame::default();
        frame.inner_margin = egui::Margin::same(16);
        frame
            .show(ui, |ui: &mut egui::Ui| {
                // clone por frame: permite usar m.map(...) sem problemas de move
                let m = snap.model.clone();
                let dash = || "--".to_string();

                // ============================================================
                // Bloco 1 — telemetria de inferencia (inference-telemetry.png)
                // ============================================================
                let perf_rows = vec![
                    (
                        "Uptime",
                        m.as_ref().map(|m| fmt_uptime(m.uptime)).unwrap_or_else(dash),
                    ),
                    (
                        "Tokens / second",
                        m.as_ref().and_then(|m| m.tok_s.map(|v| format!("{:.1} tok/s", v))).unwrap_or_else(|| dash()),
                    ),
                    (
                        "TTFT",
                        m.as_ref().and_then(|m| m.ttft_secs.map(|v| format!("{:.2} s", v)))
                            .unwrap_or_else(|| dash()),
                    ),
                ];

                let ctx_rows = vec![
                    (
                        "Context usage",
                        match (m.as_ref().and_then(|m| m.ctx_used), m.as_ref().and_then(|m| m.ctx_size)) {
                            (Some(u), Some(t)) if t > 0 => {
                                format!("{:.1}%", u as f32 / t as f32 * 100.0)
                            }
                            _ => dash(),
                        },
                    ),
                    (
                        "Tokens",
                        match (m.as_ref().and_then(|m| m.ctx_used), m.as_ref().and_then(|m| m.ctx_size)) {
                            (Some(u), Some(t)) => format!("{}/{}", fmt_tokens(u), fmt_tokens(t)),
                            _ => dash(),
                        },
                    ),
                    (
                        "KV Cache",
                        m.as_ref().and_then(|m| m.kv_mb).map(|v| format!("{v} MB")).unwrap_or_else(dash),
                    ),
                ];

                let engrams_rows = vec![
                    (
                        "Expert hit rate",
                        m.as_ref().and_then(|m| m.expert_hit_pct.map(|v| format!("{:.1}%", v)))
                            .unwrap_or_else(|| dash()),
                    ),
                    (
                        "MTP accepted",
                        m.as_ref().and_then(|m| m.mtp_acc_pct.map(|v| format!("{:.1}%", v)))
                            .unwrap_or_else(|| dash()),
                    ),
                ];

                let strip_h = 96.0; // altura fixa das 3 colunas (4 linhas de texto)
                ui.horizontal(|ui| {
                    let col = |ui: &mut egui::Ui, title: &str, rows: &[(&str, String)]| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(190.0, strip_h),
                            egui::Layout::top_down_justified(egui::Align::Min),
                            |ui| Self::telemetry_column(ui, title, rows),
                        );
                    };
                    col(ui, "PERFORMANCE", &perf_rows);
                    ui.separator();
                    col(ui, "CONTEXT", &ctx_rows);
                    ui.separator();
                    col(ui, "ENGRAMS / EXPERTS", &engrams_rows);
                });

                ui.add_space(14.0);

                // ============================================================
                // Bloco 2 — memoria alocada (memory-allocation.png)
                // ============================================================
                let ram_total = snap.global.ram_total;
                let vram_total = snap.global.vram_total;

                let qwen4 = snap
                    .groups
                    .iter()
                    .find(|(label, _)| label == "Qwen4")
                    .map(|(_, g)| g)
                    .cloned()
                    .unwrap_or_default();

                egui::Grid::new("mem_table")
                    .num_columns(3)
                    .spacing([8.0, 4.0])
                    .min_row_height(20.0)
                    .show(ui, |ui| {
                        // cabecalho das colunas
                        ui.label(
                            RichText::new("Process / Component")
                                .color(C_NAME)
                                .monospace()
                                .strong()
                                .size(13.0),
                        );
                        Self::value_cell(ui, "RAM", RAM_COL, C_DIM, false);
                        Self::value_cell(ui, "VRAM", VRAM_COL, C_DIM, false);
                        ui.end_row();

                        // ---- arvore do QWEN4 (cabeceira recolhesivel) ----
                        let arrow = if self.qwen4_expanded { "▼" } else { "▶" };
                        let head = ui.label(
                            RichText::new(format!("{arrow} QWEN4"))
                                .color(C_ACCENT)
                                .monospace()
                                .strong()
                                .size(13.5),
                        );
                        if head.clicked() {
                            self.qwen4_expanded = !self.qwen4_expanded;
                        }
                        Self::value_cell(
                            ui,
                            &fmt_size(qwen4.ram_bytes),
                            RAM_COL,
                            C_ACCENT,
                            true,
                        );
                        Self::value_cell(
                            ui,
                            &qwen4.vram_bytes.map(|v| fmt_size(v)).unwrap_or_else(|| "--".into()),
                            VRAM_COL,
                            C_ACCENT,
                            true,
                        );
                        ui.end_row();

                        if self.qwen4_expanded {
                            // valores conhecidos: GPU memory do log (llama.cpp)
                            let weights = m.as_ref().and_then(|m| m.weights_mb);
                            let kv = m.as_ref().and_then(|m| m.kv_mb);
                            let prefill = m.as_ref().and_then(|m| m.prefill_mb);
                            // RAM do processo menos o KV (aproximacao do corpo dos pesos).
                            let weights_ram =
                                qwen4.ram_bytes.saturating_sub(kv.unwrap_or(0) * 1024 * 1024);

                            let tree_rows: [(&str, String, String); 5] = [
                                (
                                    " ├── Model weights",
                                    fmt_size(weights_ram),
                                    fmt_size_opt(weights),
                                ),
                                (" ├── KV Cache", fmt_size_opt(kv), fmt_size_opt(kv)),
                                (" ├── mmproj", dash(), dash()),
                                (
                                    " ├── Context / Prefill",
                                    dash(),
                                    fmt_size_opt(prefill),
                                ),
                                (" └── Engrams", dash(), dash()),
                            ];
                            for (name, ram, vram) in tree_rows {
                                ui.label(
                                    RichText::new(name).color(C_NAME).monospace().size(12.5),
                                );
                                Self::value_cell(ui, &ram, RAM_COL, C_NAME, false);
                                Self::value_cell(ui, &vram, VRAM_COL, C_NAME, false);
                                ui.end_row();
                            }

                        }

                        // ---- outros grupos ----
                        let others_label = format!("Outros ({} processos)", snap.others.count);
                        let default_group = GroupStats::default();
                        let groups_rows: [(&str, Option<egui::Color32>); 3] = [
                            ("Opera", Some(SW_OPERA)),
                            ("Zed", Some(SW_ZED)),
                            ("WSL / Ubuntu", Some(SW_WSL)),
                        ];
                        for (label, swatch_color) in groups_rows {
                            let g = snap
                                .groups
                                .iter()
                                .find(|(l, _)| l == label)
                                .map(|(_, g)| g)
                                .unwrap_or(&default_group);
                            Self::group_row(
                                ui,
                                label,
                                swatch_color.unwrap_or(egui::Color32::DARK_GRAY),
                                g,
                                vram_total,
                            );
                        }
                        Self::group_row(
                            ui,
                            &others_label,
                            SW_OTHER,
                            &snap.others,
                            vram_total,
                        );

                        // ---- rodape (dentro da grade, mesmas colunas) ----
                        // Separador cinza + trecho roxo proporcional a parte do
                        // Qwen4 na memoria total, pintado em largura total do
                        // painel. O egui avanca uma coluna por widget alocado,
                        // entao o espaco do separador ocupa sua propria linha da
                        // grade, fechada com end_row: assim a linha TOTAL volta a
                        // comecar na coluna 0, alinhada com as demais.
                        let sys_frac = if ram_total > 0 {
                            qwen4.ram_bytes as f32 / ram_total as f32
                        } else {
                            0.0
                        };
                        let sep_top = ui.cursor().min.y;
                        let sep_rect = egui::Rect::from_two_pos(
                            egui::pos2(ui.min_rect().min.x, sep_top),
                            egui::pos2(ui.max_rect().max.x, sep_top + 14.0),
                        );
                        ui.allocate_exact_size(egui::vec2(0.0, 14.0), egui::Sense::hover());
                        Self::paint_accent_separator(
                            ui.painter(),
                            sep_rect,
                            sep_top + 9.0,
                            sys_frac,
                        );
                        ui.end_row();

                        // A linha TOTAL DO SISTEMA se comporta como mais um item
                        // da lista (abaixo de "Outros"): mesmo bullet da frente,
                        // mesma celula de nome e tudo em negrito. Em vez de
                        // MB/GB mostra a porcentagem de uso do total.
                        let ram_pct = if ram_total > 0 {
                            gb(snap.global.ram_used) / gb(ram_total) * 100.0
                        } else {
                            0.0
                        };
                        ui.horizontal(|ui| {
                            Self::swatch(ui, SW_TOTAL);
                            ui.label(
                                RichText::new("TOTAL DO SISTEMA")
                                    .color(C_VALUE)
                                    .monospace()
                                    .strong()
                                    .size(12.5),
                            );
                        });
                        Self::value_cell(
                            ui,
                            &format!("{:.1}%", ram_pct),
                            RAM_COL,
                            C_VALUE,
                            true,
                        );
                        Self::value_cell(
                            ui,
                            &match (snap.global.vram_used, vram_total) {
                                (Some(u), Some(t)) if t > 0 => {
                                    format!("{:.1}%", gb(u) / gb(t) * 100.0)
                                }
                                _ => "--".into(),
                            },
                            VRAM_COL,
                            C_VALUE,
                            true,
                        );
                        ui.end_row();
                    });
            });

        ui.ctx().request_repaint_after(SAMPLE_INTERVAL / 4);
    }
}

pub fn run_monitor(log_path: PathBuf) -> eframe::Result {
    let (tx, rx) = channel::<Snapshot>();
    std::thread::spawn(move || run_collector(tx, log_path));

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([920.0, 460.0])
            .with_min_inner_size([760.0, 340.0])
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