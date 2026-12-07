# Qwen4 no Windows

Repositório para rodar o **Qwen4-35B-A3B** localmente no Windows com **llama.cpp (CUDA)**. O `iniciar-qwen4.ps1` abre um servidor compatível com a API da OpenAI em `http://127.0.0.1:8081`.

Perfil testado: **8 GB de VRAM + 16 GB de RAM**, com Windows e PowerShell.

## Como rodar no PowerShell

Abra o PowerShell dentro da pasta do repositório:

```powershell
powershell -ExecutionPolicy Bypass -File .\instalar-qwen4.ps1
powershell -ExecutionPolicy Bypass -File .\iniciar-qwen4.ps1
```

Deixe essa janela aberta. Em outro PowerShell, rode o benchmark:

```powershell
powershell -ExecutionPolicy Bypass -File .\benchmark-qwen4.ps1
```

O instalador baixa o llama.cpp e o modelo para `%USERPROFILE%\Qwen4` e reescreve o `iniciar-qwen4.ps1` com os caminhos do seu usuário. Por isso, rode o instalador antes de iniciar em uma máquina nova.

## Os 3 scripts principais

- `instalar-qwen4.ps1`: baixa o llama.cpp com CUDA e o modelo GGUF da Hugging Face (~24 GB) e gera o script de inicialização.
- `iniciar-qwen4.ps1`: inicia o servidor em `http://127.0.0.1:8081`.
- `benchmark-qwen4.ps1`: mede TTFT, prefill, decode e uso de VRAM; salva o relatório em `benchmark-qwen4.md`.

## Como calibrar para o seu PC

Edite as variáveis no começo dos scripts e compare os resultados antes e depois com o benchmark.

### No `instalar-qwen4.ps1`

- `$Quant`: `UD-IQ2_XS` é o padrão equilibrado. Use `UD-IQ2_XXS` se faltar memória, ou `UD-IQ3_XXS` se você tiver mais RAM/VRAM.
- `$BaixarVisao`: mude para `$true` se quiser suporte a imagem (`mmproj-BF16.gguf`, +~0,9 GB).

### No `iniciar-qwen4.ps1`

- `$ModoRapido = $true`: respostas mais rápidas, sem pensamento. Deixe `$false` para código/raciocínio.
- `$UsarMTP`: teste ligado e desligado; a decodificação especulativa costuma acelerar.
- `$UsarMoECache` e `$MoECacheMiB`: se a VRAM encher ou o Windows travar, reduza `2560` para `2048` ou `1536`.
- `-c`: tamanho do contexto. Reduza de `65536` para `32768` ou `16384` se faltar memória; aumente se precisar de mais histórico/arquivos.
- `-t` e `-tb`: número de threads da CPU. Teste valores próximos dos núcleos físicos do processador.
- `-b` e `-ub`: tamanho dos lotes. Reduza se o prefill ficar instável.

### No `benchmark-qwen4.ps1`

```powershell
powershell -ExecutionPolicy Bypass -File .\benchmark-qwen4.ps1 -Runs 5 -LongReps 800 -OutputFile .\meu-benchmark.md
```

- `-Runs`: repetições por cenário; mais repetições dão uma mediana mais estável.
- `-LongReps`: tamanho do prompt longo para medir prefill.

Ao ler `benchmark-qwen4.md`, procure manter folga de VRAM (idealmente 0,5 a 1 GB). Se o pico ficar colado em 8 GB, reduza cache/contexto ou troque a quantização. Compare **decode (tok/s)**, **prefill (tok/s)** e **TTFT** para escolher a melhor configuração para o seu PC.
