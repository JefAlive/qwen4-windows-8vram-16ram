# Qwen4 Tray (Windows)

Mini app de bandeja (system tray) para subir o Qwen4 com 2 cliques no Windows.
Ele inicia o `iniciar-qwen4.ps1` oculto, mostra menu na bandeja e para o servidor ao sair.
O monitor do sistema e servido via HTTP proprio em `http://127.0.0.1:8082` (sem Tauri/egui);
clicar no icone da bandeja abre o menu; o monitor (URL abaixo) so abre no navegador
via item explicito "Abrir monitor" — nao ha abertura automatica.

## Dev do frontend (hot reload via npm/vite, sem rebuild do Rust)

Para mexer so na UI, rode o backend (`qwen4-tray.exe`, API em `:8082`) e o vite em paralelo:

```bash
cd tray/ui
npm install   # uma vez
npm run dev   # UI em http://localhost:5173 com HMR
```

O vite faz proxy de `/api/*` para `http://127.0.0.1:8082` (o WSL2 forwarda o localhost do
Windows), entao editar `index.html` atualiza o browser sozinho — agentes podem validar o que
esta servido sem rebuild. O `.exe` continua embutindo `ui/index.html` via `include_str!`
(ou `npm run build` -> `dist/` quando quiser distribuir o build otimizado).

## O que faz
- **Iniciar** / **Parar** (mata a árvore de processos)
- **Logs** (abre `qwen4-tray.log` ao lado do `.exe`)
- **Monitor do sistema** (web em `http://127.0.0.1:8082`, tema escuro, abre no navegador): CPU/GPU/RAM/VRAM/disco por processo (Opera, Zed, Qwen4 com breakdown por processo, WSL, outros) e estatisticas do modelo (uptime, tok/s, TTFT est., expert hit rate, MTP aceito, contexto usado, cache KV). O menu mostra um resumo abreviado `VRAM x% · RAM y%` atualizado a cada 2s.
- **Sair** (para o servidor e fecha o tray)
- `autostart`: sobe o servidor automaticamente ao abrir (configurável)
- **Bolinha de status no ícone da bandeja**: verde = rodando, amarela = subindo (primeiros ~30s após iniciar), cinza = parado; o menu e o tooltip acompanham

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
- Instância única: abrir o `.exe` duas vezes mostra um aviso e não duplica o tray (o monitor e servido em `http://127.0.0.1:8082` e aberto no navegador, não conta como instancia).
- Monitor: usa `sysinfo` (GPU/CPU/RAM por processo via API nativa do Windows) e faz parsing do `qwen4-tray.log` (tail) para as estatisticas do modelo — sem `nvidia-smi`, sem regex. O frontend (`ui/index.html`) e embutido no `.exe` e servido pelo servidor HTTP minimo em `src/server.rs` (rotas: `/`, `/api/snapshot`, `/api/status`, `/api/log`, `/api/start`, `/api/stop`).
- **Editar o frontend sem rebuild**: o servidor procura `ui/index.html` (ou `tray/ui/index.html`) ao lado do `.exe` e, se achar, serve o arquivo do disco (lido a cada request, sem cache) em vez do embutido. Basta editar e dar F5 no navegador.
- Assets de ícone em `assets/` (fonte `.svg`, `.png` renderizados e `qwen.ico`).
