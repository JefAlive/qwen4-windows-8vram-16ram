# Benchmark do llama-server (Qwen4) via API OpenAI-compativel.
# Requer o llama-server JA RODANDO (scripts\iniciar-qwen4.ps1).
#
# Uso basico (PowerShell no Windows):
#   powershell -ExecutionPolicy Bypass -File .\scripts\benchmark-qwen4.ps1
#
# Opcoes:
#   -BaseUrl http://127.0.0.1:8081
#   -Model   (vazio = pega o primeiro de /v1/models)
#   -Runs    3        (repeticoes por cenario; usa mediana)
#   -LongReps 500     (repeticoes da frase base; ~24 tok/rep = ~12 mil tokens)
#   -OutputFile .\benchmark-qwen4.md

[CmdletBinding()]
param(
    [string]$BaseUrl = "http://127.0.0.1:8081",
    [string]$Model = "",
    [int]$Runs = 3,
    [int]$LongReps = 500,
    [string]$OutputFile = "",
    [string]$Engine = "auto",
    [string]$QuantHint = "UD-IQ2_XXS",
    [int]$CtxHint = 65536
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
try { Add-Type -AssemblyName System.Net.Http -ErrorAction Stop } catch { }

$BaseUrl = $BaseUrl.TrimEnd('/')
if (-not $OutputFile) {
    $RepoRoot = Split-Path $PSScriptRoot -Parent
    $OutputFile = Join-Path $RepoRoot "benchmark-qwen4.md"
}

function Write-Step($msg) { Write-Host "[bench] $msg" -ForegroundColor Cyan }
function Write-Warn2($msg) { Write-Host "[bench] $msg" -ForegroundColor Yellow }

function Fmt($v, $dec) {
    if ($null -eq $v) { return "n/a" }
    if ($v -is [string]) { return $v }
    try { return ([math]::Round([double]$v, $dec)).ToString([System.Globalization.CultureInfo]::InvariantCulture) }
    catch { return [string]$v }
}

function FmtGB($mb) {
    if ($null -eq $mb) { return "n/a" }
    return (Fmt ($mb / 1024.0) 1) + " GB"
}

function Get-Median($values) {
    $a = @($values | Where-Object { $null -ne $_ } | Sort-Object)
    if ($a.Count -eq 0) { return $null }
    $mid = [int][math]::Floor($a.Count / 2)
    if ($a.Count % 2 -eq 1) { return [double]$a[$mid] }
    return ([double]$a[$mid - 1] + [double]$a[$mid]) / 2.0
}

function Get-GpuInfo {
    $result = @()
    $smi = Get-Command nvidia-smi -ErrorAction SilentlyContinue
    if ($smi) {
        try {
            $csv = & nvidia-smi --query-gpu=index,name,driver_version,memory.total,memory.used,memory.free,temperature.gpu,utilization.gpu --format=csv,noheader,nounits 2>$null
            foreach ($line in @($csv)) {
                if ($line -match '^\s*\d+\s*,') {
                    $p = @($line -split ',')
                    for ($k = 0; $k -lt $p.Count; $k++) { $p[$k] = $p[$k].Trim() }
                    $result += [pscustomobject]@{
                        Index     = $p[0]
                        Name      = $p[1]
                        Driver    = $p[2]
                        MemTotalMB = [double]$p[3]
                        MemUsedMB  = [double]$p[4]
                        MemFreeMB  = [double]$p[5]
                        TempC      = [double]$p[6]
                        UtilPct    = [double]$p[7]
                    }
                }
            }
        } catch { }
    }
    if ($result.Count -eq 0) {
        try {
            foreach ($vc in @(Get-CimInstance Win32_VideoController)) {
                $ram = 0
                if ($vc.AdapterRAM) { $ram = [math]::Round($vc.AdapterRAM / 1MB) }
                $result += [pscustomobject]@{
                    Index = ""; Name = $vc.Name; Driver = $vc.DriverVersion
                    MemTotalMB = $ram; MemUsedMB = $null; MemFreeMB = $null
                    TempC = $null; UtilPct = $null
                }
            }
        } catch { }
    }
    return $result
}

$script:gpuPeak = @{}
function Update-GpuPeak {
    foreach ($g in @(Get-GpuInfo)) {
        $key = "$($g.Index)|$($g.Name)"
        if (-not $script:gpuPeak.ContainsKey($key)) {
            $script:gpuPeak[$key] = [pscustomobject]@{
                Index = $g.Index; Name = $g.Name; Driver = $g.Driver
                TotalMB = $g.MemTotalMB; PeakUsedMB = $g.MemUsedMB
                LastFreeMB = $g.MemFreeMB; PeakTempC = $g.TempC; PeakUtilPct = $g.UtilPct
            }
        } else {
            $p = $script:gpuPeak[$key]
            if ($null -ne $g.MemUsedMB -and ($null -eq $p.PeakUsedMB -or $g.MemUsedMB -gt $p.PeakUsedMB)) { $p.PeakUsedMB = $g.MemUsedMB }
            if ($null -ne $g.MemFreeMB) { $p.LastFreeMB = $g.MemFreeMB }
            if ($null -ne $g.TempC -and ($null -eq $p.PeakTempC -or $g.TempC -gt $p.PeakTempC)) { $p.PeakTempC = $g.TempC }
            if ($null -ne $g.UtilPct -and ($null -eq $p.PeakUtilPct -or $g.UtilPct -gt $p.PeakUtilPct)) { $p.PeakUtilPct = $g.UtilPct }
        }
    }
}

# ---------------- Checagens iniciais ----------------
Write-Step "Verificando servidor em $BaseUrl ..."
try {
    $null = Invoke-RestMethod -Uri "$BaseUrl/health" -TimeoutSec 10
} catch {
    Write-Host "[bench] ERRO: servidor nao respondeu em $BaseUrl/health" -ForegroundColor Red
    Write-Host "[bench] Inicie o llama-server (scripts\iniciar-qwen4.ps1) e tente de novo." -ForegroundColor Red
    Write-Host "[bench] Detalhe: $($_.Exception.Message)" -ForegroundColor Red
    exit 1
}

$props = $null
try { $props = Invoke-RestMethod -Uri "$BaseUrl/props" -TimeoutSec 20 } catch { Write-Warn2 "Nao consegui ler /props (seguindo sem metadados do modelo)." }

if ($props) {
    $detectedEngine = if ($props.build_info -and $props.build_info -match "rustingstrata") { "RustingStrata" } else { "llama.cpp" }
    if (-not $quant) { $quant = $QuantHint }
} else {
    $detectedEngine = if ($Engine -ne "auto") { $Engine } else { "RustingStrata" }
    $nCtx = $CtxHint
    $quant = $QuantHint
}

$script:modelId = $Model
try {
    $models = Invoke-RestMethod -Uri "$BaseUrl/v1/models" -TimeoutSec 10
    if (-not $script:modelId -and $models.data -and @($models.data).Count -gt 0) {
        $script:modelId = @($models.data)[0].id
    }
} catch { }
if (-not $script:modelId) { $script:modelId = "qwen4-35b" }

Update-GpuPeak
Write-Step "Modelo: $script:modelId | Rodando $Runs execucao(oes) por cenario..."

# ---------------- Funcoes de medicao ----------------
function Measure-StreamingChat {
    param([string]$Prompt, [int]$MaxTokens)

    $payload = @{
        model      = $script:modelId
        messages   = @(@{ role = "user"; content = $Prompt })
        max_tokens = $MaxTokens
        temperature = 0.2
        stream     = $true
        stream_options = @{ include_usage = $true }
    } | ConvertTo-Json -Depth 10

    $handler = [System.Net.Http.HttpClientHandler]::new()
    $client = [System.Net.Http.HttpClient]::new($handler)
    $client.Timeout = [TimeSpan]::FromMinutes(20)

    $content = [System.Net.Http.StringContent]::new($payload, [System.Text.Encoding]::UTF8, "application/json")
    $req = [System.Net.Http.HttpRequestMessage]::new([System.Net.Http.HttpMethod]::Post, "$BaseUrl/v1/chat/completions")
    $req.Content = $content

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $ttft = $null
    $usage = $null
    $timings = $null
    $chunks = 0

    try {
        $resp = $client.SendAsync($req, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
        if (-not $resp.IsSuccessStatusCode) {
            $errBody = $resp.Content.ReadAsStringAsync().GetAwaiter().GetResult()
            throw ("HTTP " + [int]$resp.StatusCode + ": " + $errBody)
        }
        $stream = $resp.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
        $reader = [System.IO.StreamReader]::new($stream)

        try {
            while ($true) {
                $line = $reader.ReadLine()
                if ($null -eq $line) { break }
                if (-not $line.StartsWith("data:")) { continue }
                $data = $line.Substring(5).Trim()
                if ($data -eq "[DONE]") { break }
                try { $chunk = $data | ConvertFrom-Json } catch { continue }

                if ($chunk.choices -and @($chunk.choices).Count -gt 0) {
                    $delta = @($chunk.choices)[0].delta
                    if ($null -ne $delta) {
                        $piece = $null
                        if ($delta.content) { $piece = $delta.content }
                        elseif ($delta.reasoning_content) { $piece = $delta.reasoning_content }
                        if ($piece) {
                            $chunks++
                            if ($null -eq $ttft) { $ttft = $sw.Elapsed.TotalMilliseconds }
                        }
                    }
                }
                if ($null -ne $chunk.usage) { $usage = $chunk.usage }
                if ($null -ne $chunk.timings) { $timings = $chunk.timings }
            }
        } finally {
            $reader.Dispose()
            $stream.Dispose()
            $resp.Dispose()
        }
    } finally {
        $sw.Stop()
        $client.Dispose()
    }

    return [pscustomobject]@{
        TTFTMs        = $ttft
        WallMs        = $sw.Elapsed.TotalMilliseconds
        Usage         = $usage
        Timings       = $timings
        ContentChunks = $chunks
    }
}

function Convert-ToMetrics {
    param($Run)

    $usage = $Run.Usage
    $timings = $Run.Timings

    $promptTokens = $null
    $completionTokens = $null
    if ($null -ne $usage) {
        if ($null -ne $usage.prompt_tokens) { $promptTokens = $usage.prompt_tokens }
        if ($null -ne $usage.completion_tokens) { $completionTokens = $usage.completion_tokens }
    }
    if ($null -ne $timings) {
        if ($null -ne $timings.prompt_n) { $promptTokens = $timings.prompt_n }
        if ($null -ne $timings.predicted_n) { $completionTokens = $timings.predicted_n }
    }
    if ($null -eq $completionTokens) { $completionTokens = $Run.ContentChunks }

    $ttft = $Run.TTFTMs
    $wall = $Run.WallMs
    $prefill = $null
    $decode = $null

    if ($null -ne $timings) {
        if ($null -ne $timings.prompt_per_second -and $timings.prompt_per_second -gt 0) { $prefill = $timings.prompt_per_second }
        if ($null -ne $timings.predicted_per_second -and $timings.predicted_per_second -gt 0) { $decode = $timings.predicted_per_second }
    }
    if ($null -eq $prefill -and $ttft -and $promptTokens -and $ttft -gt 0) {
        $prefill = $promptTokens / ($ttft / 1000.0)
    }
    if ($null -eq $decode -and $ttft -and $completionTokens -and $wall -gt $ttft) {
        $n = [math]::Max([int]$completionTokens - 1, 1)
        $decode = $n / (($wall - $ttft) / 1000.0)
    }

    return [pscustomobject]@{
        TTFT_ms          = $ttft
        Prefill_tps      = $prefill
        Decode_tps       = $decode
        Total_ms         = $wall
        PromptTokens     = $promptTokens
        CompletionTokens = $completionTokens
    }
}

# ---------------- Prompts dos cenarios ----------------
# Frase base repetida $LongReps vezes (~24 tokens por repeticao => ~12 mil tokens com 500).
$script:longBase = ("O mecanismo de atencao calcula pesos entre tokens e combina informacoes do contexto para produzir a proxima saida. " * $LongReps)

function New-ShortPrompt($i) {
    $nonce = [guid]::NewGuid().ToString('N').Substring(0, 10)
    return "Sessao $nonce. Explique em um paragrafo curto o que e o WSL2 e para que ele serve."
}

function New-LongPrompt($i) {
    $nonce = [guid]::NewGuid().ToString('N').Substring(0, 10)
    return "Sessao $nonce.`n`nTexto:`n$($script:longBase)`n`nPergunta: resuma o tema do texto em uma frase."
}

function Invoke-Scenario {
    param($Name, [scriptblock]$PromptFactory, [int]$MaxTokens, [int]$Iterations)
    $results = @()
    for ($i = 1; $i -le $Iterations; $i++) {
        Write-Step ("{0}: execucao {1}/{2}" -f $Name, $i, $Iterations)
        $prompt = & $PromptFactory $i
        $run = Measure-StreamingChat -Prompt $prompt -MaxTokens $MaxTokens
        $m = Convert-ToMetrics -Run $run
        $m | Add-Member -NotePropertyName Scenario -NotePropertyValue $Name
        $m | Add-Member -NotePropertyName Run -NotePropertyValue $i
        $results += $m
        Update-GpuPeak
    }
    return $results
}

# ---------------- Warmup ----------------
Write-Step "Warmup (carregando kernels)..."
try { $null = Measure-StreamingChat -Prompt "Diga apenas: ok." -MaxTokens 16 } catch { Write-Warn2 "Warmup falhou: $($_.Exception.Message)" }
Update-GpuPeak

# ---------------- Execucao ----------------
$shortResults = Invoke-Scenario -Name "Curto (geracao)" -PromptFactory ${function:New-ShortPrompt} -MaxTokens 256 -Iterations $Runs
Update-GpuPeak
$longResults = Invoke-Scenario -Name "Longo (prefill)" -PromptFactory ${function:New-LongPrompt} -MaxTokens 64 -Iterations $Runs
Update-GpuPeak

function Get-MedianMetric($results, $prop) {
    return Get-Median (@($results | ForEach-Object { $_.$prop }))
}

# ---------------- Coleta de ambiente ----------------
$cpu = "n/a"
$ramGB = $null
try {
    $proc = @(Get-CimInstance Win32_Processor) | Select-Object -First 1
    if ($proc) { $cpu = $proc.Name.Trim() }
} catch { }
try {
    $cs = Get-CimInstance Win32_ComputerSystem
    if ($cs -and $cs.TotalPhysicalMemory) { $ramGB = [math]::Round($cs.TotalPhysicalMemory / 1GB, 1) }
} catch { }

$modelFile = "n/a"
$nCtx = $null
$nCtxTrain = $null
$slots = $null
$buildInfo = "n/a"
if ($props) {
    if ($props.model_path) { $modelFile = Split-Path $props.model_path -Leaf }
    if ($props.n_ctx) { $nCtx = $props.n_ctx }
    if ($props.n_ctx_train) { $nCtxTrain = $props.n_ctx_train }
    if ($props.total_slots) { $slots = $props.total_slots }
    if ($props.build_info) { $buildInfo = $props.build_info }
    if ($null -eq $nCtx -and $props.default_generation_settings) {
        if ($props.default_generation_settings.n_ctx) { $nCtx = $props.default_generation_settings.n_ctx }
    }
}

if (-not $quant) { $quant = "n/a" }
if ($modelFile -match '(UD-)?(IQ\d[A-Z_]*|Q\d[_A-Z0-9]*)') { $quant = $Matches[0] }

$gpuList = @($script:gpuPeak.Values)
if ($gpuList.Count -eq 0) { $gpuList = @(Get-GpuInfo) }

# ---------------- Monta relatorio ----------------
$md = @()
$md += "# Benchmark - Qwen4-35B-A3B ($quant)"
$md += ""
$md += "- Gerado em: **$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')**"
$md += "- Servidor: ``$BaseUrl``"
$md += "- Modelo (id): ``$script:modelId``"
$md += "- Execucoes por cenario: $Runs (valores = mediana)"
$md += ""

$md += "## Resumo rapido"
$md += ""
$md += "| Metrica | Valor |"
$md += "|---|---|"
$md += "| Geracao (decode) | " + (Fmt (Get-MedianMetric $shortResults 'Decode_tps') 1) + " tokens/s |"
$md += "| Leitura de contexto (prefill) | " + (Fmt (Get-MedianMetric $longResults 'Prefill_tps') 1) + " tokens/s |"
$md += "| Tempo ate o 1o token (TTFT) | " + (Fmt (Get-MedianMetric $shortResults 'TTFT_ms') 0) + " ms |"
$md += "| Latencia total (resposta curta) | " + (Fmt ((Get-MedianMetric $shortResults 'Total_ms') / 1000.0) 2) + " s |"
if ($gpuList.Count -gt 0 -and $null -ne $gpuList[0].PeakUsedMB) {
    $md += "| VRAM em uso (pico) | " + (FmtGB $gpuList[0].PeakUsedMB) + " de " + (FmtGB $gpuList[0].TotalMB) + " |"
}
$md += ""

$md += "## Hardware (GPU e memoria)"
$md += ""
$md += "| Item | Valor |"
$md += "|---|---|"
if ($gpuList.Count -eq 0) {
    $md += "| GPU | n/a |"
} else {
    foreach ($g in $gpuList) {
        $gpuLabel = $g.Name
        if ($g.Index -ne "") { $gpuLabel = "#" + $g.Index + " " + $g.Name }
        $md += "| GPU | " + $gpuLabel + " |"
        if ($g.Driver) { $md += "| Driver NVIDIA | " + $g.Driver + " |" }
        $md += "| VRAM total | " + (FmtGB $g.TotalMB) + " |"
        if ($null -ne $g.PeakUsedMB) { $md += "| VRAM em uso (pico no teste) | " + (FmtGB $g.PeakUsedMB) + " |" }
        if ($null -ne $g.LastFreeMB) { $md += "| VRAM livre (fim do teste) | " + (FmtGB $g.LastFreeMB) + " |" }
        if ($null -ne $g.PeakTempC) { $md += "| Temperatura (pico) | " + (Fmt $g.PeakTempC 0) + " C |" }
        if ($null -ne $g.PeakUtilPct) { $md += "| Uso da GPU (pico) | " + (Fmt $g.PeakUtilPct 0) + " % |" }
    }
}
$md += "| CPU | " + $cpu + " |"
if ($null -ne $ramGB) { $md += "| RAM do sistema | " + $ramGB + " GB |" }
$md += ""

$md += "## Modelo e contexto"
$md += ""
$md += "| Item | Valor |"
$md += "|---|---|"
$md += "| Motor | " + $detectedEngine + " |"
$md += "| Arquivo | " + $modelFile + " |"
$md += "| Quantizacao | " + $quant + " |"
$md += "| Contexto (n_ctx) | " + (Fmt $nCtx 0) + " tokens |"
$md += "| Contexto de treino (n_ctx_train) | " + (Fmt $nCtxTrain 0) + " tokens |"
$md += "| Slots paralelos | " + (Fmt $slots 0) + " |"
$md += "| Build do motor | " + $buildInfo + " |"
if (-not $nCtx) { $nCtx = $CtxHint }
$md += ""

$md += "## Metricas por cenario"
$md += ""
$md += "| Metrica | Curto (geracao) | Longo (prefill) | O que impacta no uso com agentes |"
$md += "|---|---|---|---|"
$md += "| TTFT - tempo ate o 1o token | " + (Fmt (Get-MedianMetric $shortResults 'TTFT_ms') 0) + " ms | " + (Fmt (Get-MedianMetric $longResults 'TTFT_ms') 0) + " ms | Quanto o agente demora para 'comecar a responder'. Alto TTFT = sensacao de travado a cada chamada. |"
$md += "| Prefill - leitura do prompt | " + (Fmt (Get-MedianMetric $shortResults 'Prefill_tps') 1) + " tok/s | " + (Fmt (Get-MedianMetric $longResults 'Prefill_tps') 1) + " tok/s | Velocidade de processar system prompt, arquivos e historico. Cai muito com contexto grande; define o quanto de codigo o agente pode receber. |"
$md += "| Decode - geracao de tokens | " + (Fmt (Get-MedianMetric $shortResults 'Decode_tps') 1) + " tok/s | " + (Fmt (Get-MedianMetric $longResults 'Decode_tps') 1) + " tok/s | Velocidade de escrever a resposta e as chamadas de ferramenta. Afeta o tempo total de tarefas com muitas etapas. |"
$md += "| Latencia total | " + (Fmt ((Get-MedianMetric $shortResults 'Total_ms') / 1000.0) 2) + " s | " + (Fmt ((Get-MedianMetric $longResults 'Total_ms') / 1000.0) 2) + " s | Tempo de ponta a ponta de uma resposta completa (prompt + geracao). |"
$md += "| Tokens de entrada | " + (Fmt (Get-MedianMetric $shortResults 'PromptTokens') 0) + " | " + (Fmt (Get-MedianMetric $longResults 'PromptTokens') 0) + " | Tamanho do contexto enviado. Contextos maiores custam mais prefill. |"
$md += "| Tokens de saida | " + (Fmt (Get-MedianMetric $shortResults 'CompletionTokens') 0) + " | " + (Fmt (Get-MedianMetric $longResults 'CompletionTokens') 0) + " | Quantidade gerada no teste; define o quanto do decode foi exercitado. |"
$md += ""

$md += "## Legenda das metricas (impacto no dia a dia com agentes)"
$md += ""
$md += "- **TTFT (Time To First Token)** - tempo entre enviar o prompt e receber o primeiro token. Impacto: define a responsividade percebida. Em fluxos com agente que faz varias chamadas, um TTFT alto se acumula e faz tudo parecer lento."
$md += "- **Prefill / Prompt processing (tokens/s)** - velocidade com que o modelo 'le' o contexto antes de gerar. Impacto: prompts de sistema grandes, varios arquivos e historico longo aumentam o prefill. Se essa taxa for baixa, usar contexto grande custa caro em tempo."
$md += "- **Decode / Generation (tokens/s)** - velocidade com que o modelo gera tokens novos. Impacto: determina quao rapido o agente escreve respostas e chamadas de ferramentas. E a metrica que mais pesa em tarefas longas de codigo."
$md += "- **Latencia total** - tempo completo do pedido (prefill + decode). Impacto: e o tempo que voce espera por uma resposta inteira."
$md += "- **n_ctx (janela de contexto)** - maximo de tokens que o modelo consegue enxergar de uma vez. Impacto: quanto codigo, documentacao e historico o agente consegue manter. Estourar o limite = perda de contexto e erros."
$md += "- **VRAM (memoria da GPU)** - memoria ocupada pelo modelo e pelo cache KV. Impacto: se encher, partes vao para a RAM/CPU e a velocidade despenca. Deixar folga evita travamentos com o Windows."
$md += "- **Tokens de entrada / saida** - tamanho do que foi enviado e gerado no teste. Ajuda a comparar execucoes e a dimensionar custo de contexto."
$md += ""

$md += "## Detalhe por execucao (curto / geracao)"
$md += ""
$md += "| Run | TTFT (ms) | Prefill (tok/s) | Decode (tok/s) | Total (s) | In | Out |"
$md += "|---|---|---|---|---|---|---|"
foreach ($r in $shortResults) {
    $md += "| " + $r.Run + " | " + (Fmt $r.TTFT_ms 0) + " | " + (Fmt $r.Prefill_tps 1) + " | " + (Fmt $r.Decode_tps 1) + " | " + (Fmt ($r.Total_ms / 1000.0) 2) + " | " + (Fmt $r.PromptTokens 0) + " | " + (Fmt $r.CompletionTokens 0) + " |"
}
$md += ""
$md += "## Detalhe por execucao (longo / prefill)"
$md += ""
$md += "| Run | TTFT (ms) | Prefill (tok/s) | Decode (tok/s) | Total (s) | In | Out |"
$md += "|---|---|---|---|---|---|---|"
foreach ($r in $longResults) {
    $md += "| " + $r.Run + " | " + (Fmt $r.TTFT_ms 0) + " | " + (Fmt $r.Prefill_tps 1) + " | " + (Fmt $r.Decode_tps 1) + " | " + (Fmt ($r.Total_ms / 1000.0) 2) + " | " + (Fmt $r.PromptTokens 0) + " | " + (Fmt $r.CompletionTokens 0) + " |"
}
$md += ""
$md += "---"
$md += ""
$md += "_Observacao: TTFT medido via streaming; prefill/decode usam os timings do proprio llama-server. Numeros variam com temperatura, outros apps usando a GPU e tamanho do contexto._"

Set-Content -Path $OutputFile -Value ($md -join "`r`n") -Encoding UTF8

Write-Host ""
Write-Host "[bench] Relatorio gerado: $OutputFile" -ForegroundColor Green
Write-Host ("[bench] Decode (curto): {0} tok/s | Prefill (longo): {1} tok/s | TTFT: {2} ms" -f (Fmt (Get-MedianMetric $shortResults 'Decode_tps') 1), (Fmt (Get-MedianMetric $longResults 'Prefill_tps') 1), (Fmt (Get-MedianMetric $shortResults 'TTFT_ms') 0)) -ForegroundColor Green
