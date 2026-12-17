# Qwen4 no Windows

Roda o **Qwen4-35B-A3B** localmente no Windows via **RustingStrata (CUDA)**, com API compatível com OpenAI em `http://127.0.0.1:8081` e um app de bandeja (tray) para iniciar/parar o servidor.

**Requisitos:** Windows 10/11, GPU NVIDIA (8 GB+ VRAM recomendado), ~24 GB de disco livre, PowerShell.

## Instalação

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\instalar-qwen4.ps1
```

Baixa o RustingStrata, o modelo e o `mmproj` (visão) para `tools\`, e reescreve o `scripts\iniciar-qwen4.ps1` com os caminhos locais. Rode este script uma vez em cada máquina nova.

## Rodar o servidor

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\iniciar-qwen4.ps1
```

Deixe a janela aberta. A API OpenAI-compatível fica em `http://127.0.0.1:8081` (o próprio servidor também tem uma web UI nesse endereço, com suporte a anexar imagens).

## Benchmark

Requer o servidor já rodando:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\benchmark-qwen4.ps1
```

Gera `benchmark-qwen4.md` com TTFT, prefill e decode. Opções: `-Runs 5`, `-LongReps 800`, `-OutputFile .\meu-benchmark.md`.

## Tray (app de bandeja, Rust)

O tray sobe o servidor com 2 cliques, mostra status na bandeja e serve um monitor do sistema em `http://127.0.0.1:8082`.

**Compilar** (requer Rust/rustup; pode ser feito a partir do WSL/Ubuntu via `cargo-xwin`):

```bash
cargo install cargo-xwin   # uma vez
cd tray
./build-windows.sh         # gera qwen4-tray.exe na raiz do repo
```

**Rodar:** dê 2 cliques em `qwen4-tray.exe` (config em `qwen4-tray.toml`, ao lado do `.exe`). Para iniciar com o Windows: `Win+R` → `shell:startup` → atalho para o `.exe`.

Detalhes (build, dev do frontend, config): [`tray/README.md`](tray/README.md).

## Estrutura

- `scripts\` — instalação, inicialização, benchmark e ferramentas auxiliares
- `tools\` — binários e modelo (não versionados)
- `tray\` — código-fonte do app de bandeja (Rust)

## Calibrar para o seu PC

Os scripts têm opções no topo (`$Quant`, `$UsarVisao`, `$ModoRapido`, `$UsarMTP`, contexto, threads, batch). Para ajustar automaticamente à sua máquina, peça à sua IA:

> *"Verifique minha CPU, RAM e VRAM disponível. Leia `scripts\instalar-qwen4.ps1`, `scripts\iniciar-qwen4.ps1` e `scripts\benchmark-qwen4.ps1`, ajuste os parâmetros para maximizar tok/s mantendo de 0,5 a 1 GB de folga na VRAM, e rode o benchmark antes e depois para comparar."*