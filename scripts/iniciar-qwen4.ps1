# === OPCOES RAPIDAS DE EXECUCAO (8V16D + RustingStrata + Pi no WSL) ===
$QuantNome       = "GSQ-RCO-IQ2_S"      # "GSQ-RCO-IQ2_S" (exotico 96.8%, 13.39GB) | "UD-IQ2_XXS" (11.9GB)
$ModoRapido      = $false           # $true = Non-thinking | $false = Thinking (codigo/raciocinio)
$UsarMTP         = $true            # Decodificacao especulativa nativa
$MtpDrafts       = 1   # 2 p/ GSQ-RCO-IQ2_S (calibrado) | 1 p/ UD-IQ2_XXS
$ChunkSize       = "1024"           # 1024 mantem folga de VRAM em 65K + Visao (evite "dynamic" em 16GB RAM)
$VramMarginMB    = 0                # 0 = nao passa --vram-margin (mantem pool maior de experts com Visao)
$Threads         = 10      # 10 p/ GSQ-RCO-IQ2_S (calibrado) | 6 p/ UD-IQ2_XXS
$ThinkingBudget  = 3072             # Corta overthinking travando </think> em 3072 tokens (0 = sem limite)
$KvCache         = "turbo4"         # "turbo4" (atencao TurboQuant 4-bit) ou "q4" (max velocidade pura)
$Contexto        = 65536            # 65536 tokens para o Pi
$CacheRamMB      = 1024    # 1024 p/ GSQ-RCO-IQ2_S | 2048 p/ UD-IQ2_XXS
$UsarVisao       = $true   # $true carrega o mmproj (reconhecimento de imagens do proprio Qwen4)
$UsarPromptCache = $false           # $true persiste cache em disco no uso diario; $false p/ benchmark limpo
$Porta           = 8081
$ExporParaWSL    = $true            # Escuta em 0.0.0.0 + --allowed-hosts "*" (sem chamar wsl.exe)

$BaseDir        = Split-Path $PSScriptRoot -Parent
$StrataDir      = Join-Path $BaseDir "tools\rustingstrata"
$StrataExe      = Join-Path $StrataDir "rustingstrata.exe"
$QuantDir       = Join-Path $BaseDir "tools\Qwen4-35B-A3B-GGUF\$QuantNome"
$ModelObj       = Get-ChildItem -Path $QuantDir -Filter "*-00001-of-*.gguf" -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $ModelObj) { throw "Modelo -00001-of-*.gguf nao encontrado em $QuantDir" }
$ModelFile      = $ModelObj.FullName
$MmprojFile     = Join-Path $BaseDir "tools\Qwen4-35B-A3B-GGUF\mmproj-BF16.gguf"
$PromptCacheDir = Join-Path $StrataDir "prompt-cache"

$BindHost = if ($ExporParaWSL) { "0.0.0.0" } else { "127.0.0.1" }
$env:PATH = "$StrataDir;$env:PATH"

if ($UsarVisao -and -not (Test-Path $MmprojFile)) {
    Write-Host "Reconhecimento de imagens: baixando mmproj-BF16.gguf (~0.90 GB)..." -ForegroundColor Yellow
    New-Item -ItemType Directory -Force -Path (Split-Path $MmprojFile -Parent) | Out-Null
    curl.exe -L -C - --fail -o $MmprojFile "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/main/mmproj-BF16.gguf"
    if (-not (Test-Path $MmprojFile)) {
        Write-Warning "Nao foi possivel baixar $MmprojFile; iniciando sem reconhecimento de imagens."
    }
}

$ArgsList = @(
    "serve",
    "--model", $ModelFile,
    "--alias", "qwen4-35b",
    "--addr", "${BindHost}:$Porta",
    "--gpu", "--backend", "cuda",
    "--ctx", "$Contexto",
    "--kv", $KvCache,
    "--parallel", "1",
    "--chunk", "$ChunkSize",
    "--cache-ram", "$CacheRamMB",
    "--threads", "$Threads",
    "--mtp", $(if ($UsarMTP) { "$MtpDrafts" } else { "0" })
)

if ($ThinkingBudget -gt 0 -and -not $ModoRapido) { $ArgsList += @("--thinking-budget", "$ThinkingBudget") }
if ($VramMarginMB -gt 0) { $ArgsList += @("--vram-margin", "$VramMarginMB") }
if ($UsarPromptCache) {
    New-Item -ItemType Directory -Force -Path $PromptCacheDir | Out-Null
    $ArgsList += @("--prompt-cache", $PromptCacheDir)
}
if ($ExporParaWSL) { $ArgsList += @("--allowed-hosts", "*") }
if ($UsarVisao -and (Test-Path $MmprojFile)) { $ArgsList += @("--mmproj", $MmprojFile, "--max-body", "64") }

# presence-penalty mantido em 0.0 (padrao) p/ nao quebrar identificadores de codigo, JSON e tool edit no Pi
if ($ModoRapido) {
    $ArgsList += @("--temp", "0.7", "--top-p", "0.80", "--top-k", "20", "--min-p", "0.0")
} else {
    $ArgsList += @("--temp", "0.6", "--top-p", "0.95", "--top-k", "20", "--min-p", "0.0")
}

Write-Host "Iniciando RustingStrata | $QuantNome | chunk=$ChunkSize | KV=$KvCache | threads=$Threads | mtp=$(if ($UsarMTP) { $MtpDrafts } else { 0 }) | http://${BindHost}:$Porta" -ForegroundColor Green
& $StrataExe @ArgsList
