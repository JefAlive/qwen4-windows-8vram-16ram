use sysinfo::{ProcessesToUpdate, RefreshKind, System};

fn main() {
    let mut s = System::new_with_specifics(
        RefreshKind::nothing()
            .with_processes(sysinfo::ProcessRefreshKind::everything()),
    );
    std::thread::sleep(std::time::Duration::from_millis(500));
    s.refresh_processes_specifics(ProcessesToUpdate::All, true, sysinfo::ProcessRefreshKind::everything());
    let mut found = false;
    for (pid, p) in s.processes() {
        let n = p.name().to_string_lossy().to_string();
        if n.to_lowercase().starts_with("vmmem") || n.to_lowercase().contains("wsl") {
            found = true;
            println!("pid={} name={} mem={} virt={} exe={:?}", pid, n, p.memory(), p.virtual_memory(), p.exe());
        }
    }
    if !found { println!("NENHUM processo vmmem/wsl encontrado na enumeracao do sysinfo!"); }
    println!("total processos sysinfo: {}", s.processes().len());
}
