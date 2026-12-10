# Qwen4 no Windows

Roda o **Qwen4-35B-A3B** localmente no Windows via **RustingStrata (CUDA)** (com fallback para **llama.cpp**) com API compatível com OpenAI em `http://127.0.0.1:8081`.  
Perfil base testado: **8 GB VRAM + 16 GB RAM** (padrão atual: `UD-IQ2_XXS`, com mais folga de RAM).
Inclui o **reconhecimento de imagens do próprio Qwen4** via `mmproj-BF16.gguf` (o mesmo modelo atende texto e imagem).

## Instalação e Uso

No **PowerShell** (dentro da pasta do repositório):

```powershell
# 1. Baixa llama.cpp + modelo + mmproj (~24 GB, UD-IQ2_XXS) em %USERPROFILE%\Qwen4\tools e gera os caminhos do usuário
powershell -ExecutionPolicy Bypass -File .\scripts\instalar-qwen4.ps1

# 2. Inicia o servidor (mantenha aberto)
powershell -ExecutionPolicy Bypass -File .\scripts\iniciar-qwen4.ps1

# 3. Em outro PowerShell, roda o benchmark e gera o benchmark-qwen4.md
powershell -ExecutionPolicy Bypass -File .\scripts\benchmark-qwen4.ps1
```

> Rode `scripts\instalar-qwen4.ps1` primeiro em qualquer máquina nova, pois ele reescreve o `scripts\iniciar-qwen4.ps1` com os caminhos locais e já deixa a visão habilitada.

## Estrutura

- `scripts\` — scripts PowerShell/Python (instalação, inicialização, benchmark, ferramentas de debug)
- `tools\` — artefatos grandes e binários (não versionados): `llama\`, `rustingstrata\`, `Qwen4-35B-A3B-GGUF\`, `loras\`
- `tray\` — código-fonte do app de bandeja (Rust; monitor servido via HTTP em `http://127.0.0.1:8082`) + referências de design

## Reconhecimento de imagens

Com `$UsarVisao = $true`, o servidor carrega o `mmproj-BF16.gguf` e aceita imagens pela mesma API OpenAI em `http://127.0.0.1:8081/v1`:

```json
{
  "model": "qwen4-35b",
  "messages": [{
    "role": "user",
    "content": [
      { "type": "text", "text": "Descreva esta imagem." },
      { "type": "image_url", "image_url": { "url": "data:image/png;base64,..." } }
    ]
  }]
}
```

`image_url` aceita URL `http(s)` ou data URL base64. A página web do próprio servidor (`http://127.0.0.1:8081/`) também permite anexar imagens, e o Pi no WSL já configura o modelo com `input: ['text', 'image']`.

## Como calibrar para o seu PC (com sua IA)

Se quiser que sua IA (Claude Code, Codex, Cursor, etc.) ajuste tudo para a sua máquina, mande este prompt para ela:

> *"Verifique minha CPU, RAM e VRAM disponível. Leia `scripts\instalar-qwen4.ps1`, `scripts\iniciar-qwen4.ps1` e `scripts\benchmark-qwen4.ps1`, ajuste os parâmetros para maximizar tok/s mantendo de 0,5 a 1 GB de folga na VRAM, e rode o benchmark antes e depois para comparar TTFT, prefill e decode."*

### Referência rápida de parâmetros

- **`scripts\instalar-qwen4.ps1`**:
  - `$Quant`: `UD-IQ2_XXS` (padrão, mais folga de RAM), `UD-IQ2_XS` (um pouco mais de qualidade), `UD-IQ3_XXS` (apertado em 16 GB).
  - `$BaixarVisao`: `$true` (padrão) baixa o `mmproj-BF16.gguf` (+~0,9 GB) para análise de imagens.
- **`scripts\iniciar-qwen4.ps1`**:
  - `$UsarVisao`: `$true` (padrão) carrega o mmproj e habilita o reconhecimento de imagens do próprio Qwen4. Use `$false` para economizar ~0,9 GB de VRAM/RAM quando for só código.
  - `$ModoRapido`: `$true` (respostas diretas) | `$false` (raciocínio/código).
  - `$UsarMTP`: decodificação especulativa (testar ligado/desligado).
  - `$UsarMoECache` / `$MoECacheMiB`: cache MoE na VRAM (reduza de `2560` para `2048` ou `1536` se travar/estourar VRAM).
  - `-c`: contexto (`65536` padrão; `32768`/`16384` opcionais) — reduzir ajuda na folga de RAM.
  - `-t` / `-tb`: threads da CPU (testar próximo aos núcleos físicos).
  - `-b` / `-ub`: batch size (reduzir se o prefill ficar instável).
- **`scripts\benchmark-qwen4.ps1`**:
  - Flags opcionais: `-Runs 5 -LongReps 800 -OutputFile .\meu-benchmark.md`.

## Pi no Ubuntu WSL + Atualizacoes aplicadas

- O `scripts\iniciar-qwen4.ps1` nao invoca mais o `wsl.exe` (evita travamentos ao iniciar via terminal ou `qwen4-tray.toml`).
- Para o `pi` no Ubuntu WSL sempre achar o IP atual do Windows automaticamente, adicione ao `~/.bashrc`:

      alias pi='[ -f ~/.pi/agent/sync-url.mjs ] && node ~/.pi/agent/sync-url.mjs 8081 >/dev/null; command pi'

- MTP configurado com `--mtp 2` (`--spec-draft-n-max 2` no `llama.cpp`) para aproveitar a atualizacao oficial do MTP da Qwen4/Unsloth (+15-20% de decode).
- LoRA do Pi atualizada para a **v3** (`Qwen4-35B-A3B-Pi-Agent-v3-LoRA-F16.gguf`). Em 8 GB VRAM, use `$Motor = "llama"` caso ative `$UsarLoRAPi = $true`.
