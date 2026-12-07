# Qwen4 no Windows

Roda o **Qwen4-35B-A3B** localmente no Windows via **llama.cpp (CUDA)** com API compatível com OpenAI em `http://127.0.0.1:8081`.  
Perfil base testado: **8 GB VRAM + 16 GB RAM**.

## Instalação e Uso

No **PowerShell** (dentro da pasta do repositório):

```powershell
# 1. Baixa llama.cpp + modelo (~24 GB) em %USERPROFILE%\Qwen4 e gera os caminhos do usuário
powershell -ExecutionPolicy Bypass -File .\instalar-qwen4.ps1

# 2. Inicia o servidor (mantenha aberto)
powershell -ExecutionPolicy Bypass -File .\iniciar-qwen4.ps1

# 3. Em outro PowerShell, roda o benchmark e gera o benchmark-qwen4.md
powershell -ExecutionPolicy Bypass -File .\benchmark-qwen4.ps1
```

> Rode `instalar-qwen4.ps1` primeiro em qualquer máquina nova, pois ele reescreve o `iniciar-qwen4.ps1` com os caminhos locais.

## Como calibrar para o seu PC (com sua IA)

Se quiser que sua IA (Claude Code, Codex, Cursor, etc.) ajuste tudo para a sua máquina, mande este prompt para ela:

> *"Verifique minha CPU, RAM e VRAM disponível. Leia `instalar-qwen4.ps1`, `iniciar-qwen4.ps1` e `benchmark-qwen4.ps1`, ajuste os parâmetros para maximizar tok/s mantendo de 0,5 a 1 GB de folga na VRAM, e rode o benchmark antes e depois para comparar TTFT, prefill e decode."*

### Referência rápida de parâmetros

- **`instalar-qwen4.ps1`**:
  - `$Quant`: `UD-IQ2_XXS` (menos memória), `UD-IQ2_XS` (padrão), `UD-IQ3_XXS` (mais RAM/VRAM).
  - `$BaixarVisao`: `$true` inclui suporte a imagem (`mmproj-BF16.gguf`, +~0,9 GB).
- **`iniciar-qwen4.ps1`**:
  - `$ModoRapido`: `$true` (respostas diretas) | `$false` (raciocínio/código).
  - `$UsarMTP`: decodificação especulativa (testar ligado/desligado).
  - `$UsarMoECache` / `$MoECacheMiB`: cache MoE na VRAM (reduza de `2560` para `2048` ou `1536` se travar/estourar VRAM).
  - `-c`: contexto (`65536`, `32768`, `16384`).
  - `-t` / `-tb`: threads da CPU (testar próximo aos núcleos físicos).
  - `-b` / `-ub`: batch size (reduzir se o prefill ficar instável).
- **`benchmark-qwen4.ps1`**:
  - Flags opcionais: `-Runs 5 -LongReps 800 -OutputFile .\meu-benchmark.md`.