# Qwen4 Tray (Windows)

Mini app de bandeja (system tray) para subir o Qwen4 com 2 cliques no Windows.
Ele inicia o `iniciar-qwen4.ps1` oculto, mostra menu na bandeja e para o servidor ao sair.

## O que faz
- **Iniciar** / **Parar** (mata a árvore de processos)
- **Logs** (abre `qwen4-tray.log` ao lado do `.exe`)
- **Sair** (para o servidor e fecha o tray)
- `autostart`: sobe o servidor automaticamente ao abrir (configurável)

O ícone da bandeja e do `.exe` é o logo do Qwen (`assets/qwen.ico`), e cada opção do menu tem seu próprio ícone (`assets/menu/`).

## Build (cross-compile a partir do Ubuntu/WSL, via cargo-xwin)

```bash
# 1) cargo-xwin (uma vez; baixa o Windows SDK/CRT na primeira build, sem mingw/VS)
cargo install cargo-xwin

# 2) compilar
cd tray
./build-windows.sh
# gera: tray/target/x86_64-pc-windows-msvc/release/qwen4-tray.exe
```

> Requer Rust instalado (`rustup`). O script adiciona o target `x86_64-pc-windows-msvc` automaticamente.
> Para embutir o ícone no `.exe`, é preciso um compilador de recursos (`llvm-rc` ou `rc.exe`; o `build.rs` procura automaticamente, ou respeita a variável `RC`).

## Instalação no Windows

1. Copie `qwen4-tray.exe` para `C:\Users\T-GAMER\Qwen4\` (mesma pasta do `iniciar-qwen4.ps1`).
2. (Opcional) Copie `qwen4-tray.toml` junto e ajuste se quiser.
3. Dê **2 cliques** no `qwen4-tray.exe`. Um ícone "Q" verde aparece na bandeja e o servidor sobe.

Para iniciar com o Windows: `Win+R` → `shell:startup` → crie um atalho para o `qwen4-tray.exe`.

## Config (`qwen4-tray.toml`, ao lado do .exe)
```toml
script = "iniciar-qwen4.ps1"  # relativo ao .exe ou caminho absoluto
name = "Qwen4"
autostart = true               # inicia o servidor ao abrir o tray
```

## Notas
- O script é executado via `powershell.exe -ExecutionPolicy Bypass -WindowStyle Hidden`; edite `iniciar-qwen4.ps1` normalmente para mudar modelo/porta/parâmetros.
- Log em `qwen4-tray.log` (mesma pasta do `.exe`).
- Assets de ícone em `assets/` (fonte `.svg`, `.png` renderizados e `qwen.ico`).
