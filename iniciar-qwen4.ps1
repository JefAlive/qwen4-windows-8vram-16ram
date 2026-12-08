# === OPCOES RAPIDAS DE EXECUCAO (8V16D + Pi no WSL) ===
$Motor        = "rustingstrata"  # "rustingstrata" (max vel.) | "llama" (estavel / ideal se ligar LoRA)
$UsarLoRAPi   = $false           # $true ativa a LoRA do Pi (em 8GB VRAM recomenda-se $Motor = "llama")
$ModoRapido   = $false           # $true = Non-thinking | $false = Thinking (codigo/raciocinio)
$UsarMTP      = $true            # Decodificacao especulativa nativa
$KvCache      = "q4"             # "q4" (libera muito mais experts em 8GB VRAM) ou "q8"
$Contexto     = 65536            # 65536 recomendado p/ Pi em 8V16D (KV q4 ~+180MB vs 32k)
$UsarVisao    = $true   # $true carrega o mmproj (reconhecimento de imagens do proprio Qwen4)
$Porta        = 8081
$ExporParaWSL = $true            # Escuta em 0.0.0.0 e atualiza ~/.pi/agent/models.json no Ubuntu WSL
$WslDistro    = "" # Vazio = distro padrao

# Ajustes especificos para fallback llama.cpp (Ryzen 9 7900 + RTX 4060 Ti 8GB)
$UsarMoECache = $true
$MoECacheMiB  = 2560

$StrataDir   = "C:\Users\T-GAMER\Qwen4\rustingstrata"
$StrataExe   = "C:\Users\T-GAMER\Qwen4\rustingstrata\rustingstrata.exe"
$LlamaServer = "C:\Users\T-GAMER\Qwen4\llama\llama-server.exe"
$ModelFile   = "C:\Users\T-GAMER\Qwen4\Qwen4-35B-A3B-GGUF\UD-IQ2_XXS\Qwen4-35B-A3B-UD-IQ2_XXS-00001-of-00002.gguf"
$LoraFile    = "C:\Users\T-GAMER\Qwen4\loras\Qwen4-35B-A3B-Pi-Agent-v2-LoRA-F16.gguf"
$MmprojFile  = "C:\Users\T-GAMER\Qwen4\Qwen4-35B-A3B-GGUF\mmproj-BF16.gguf"
$QuantNome   = "UD-IQ2_XXS"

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

if ($ExporParaWSL -and (Get-Command wsl.exe -ErrorAction SilentlyContinue)) {
    Write-Host "[WSL] Sincronizando baseUrl do Pi (~/.pi/agent/models.json)..." -ForegroundColor Cyan
    $wslArgs = @()
    if ($WslDistro) { $wslArgs += @("-d", $WslDistro) }
    & wsl.exe @wslArgs bash -lc "if [ -f ~/.pi/agent/sync-url.mjs ]; then node ~/.pi/agent/sync-url.mjs $Porta; fi"
}

if ($Motor -eq "rustingstrata") {
    if ($UsarLoRAPi) {
        Write-Warning "AVISO: Em 8GB VRAM, LoRA no RustingStrata pode cair para ~7-8 tok/s (F32). Para LoRA rapida, mude `$Motor = 'llama'."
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
        "--mtp", $(if ($UsarMTP) { "1" } else { "0" })
    )
    if ($ExporParaWSL) { $ArgsList += @("--allowed-hosts", "*") }
    if ($UsarLoRAPi -and (Test-Path $LoraFile)) { $ArgsList += @("--lora", $LoraFile) }
    if ($UsarVisao -and (Test-Path $MmprojFile)) { $ArgsList += @("--mmproj", $MmprojFile, "--max-body", "64") }
    if ($ModoRapido) {
        $ArgsList += @("--temp", "0.7", "--top-p", "0.80", "--top-k", "20", "--min-p", "0.0", "--presence-penalty", "1.5")
    } elseif ($QuantNome -match 'IQ1_|IQ2_XXS') {
        $ArgsList += @("--temp", "1.0", "--top-p", "0.95", "--top-k", "20", "--min-p", "0.01", "--presence-penalty", "1.5")
    } else {
        $ArgsList += @("--temp", "1.0", "--top-p", "0.95", "--top-k", "20", "--min-p", "0.0")
    }

    Write-Host "Iniciando RustingStrata | Qwen4-35B-A3B ($QuantNome) | KV $KvCache | http://${BindHost}:$Porta" -ForegroundColor Green
    & $StrataExe @ArgsList
} else {
    $kvLlama = if ($KvCache -eq "q4") { "q4_0" } else { "q8_0" }
    $moeMiB  = if ($UsarLoRAPi) { 1792 } else { $MoECacheMiB }

    $ArgsList = @(
        "-m", $ModelFile,
        "-a", "qwen4-35b",
        "-np", "1",
        "-ngl", "99", "--fit", "off", "-fa", "on", "--jinja",
        "--load-mode", "none", "--lazy-mode", "on",
        "-ot", "per_layer_token_embd=CPU",
        "-c", "$Contexto", "-ctk", $kvLlama, "-ctv", $kvLlama,
        "-b", "2048", "-ub", "1024",
        "-t", "12", "-tb", "16",
        "--cache-ram", "0",
        "--host", $BindHost, "--port", "$Porta"
    )
    if ($UsarMoECache) {
        $ArgsList += @("-cmoe", "--moe-cache-mib", "$moeMiB", "--moe-cache-cpu-share", "0.95")
    } else {
        $ArgsList += @("-ot", "blk\.(1[0-9]|2[0-9]|3[0-9]|40)\.ffn_.*_exps\.=CPU")
    }
    if ($UsarMTP) {
        $ArgsList += @("--spec-type", "draft-mtp", "--spec-draft-n-max", "1", "--spec-draft-n-ubatch", "16")
    }
    if ($UsarLoRAPi -and (Test-Path $LoraFile)) { $ArgsList += @("--lora", $LoraFile) }
    if ($UsarVisao -and (Test-Path $MmprojFile)) { $ArgsList += @("--mmproj", $MmprojFile, "--no-mmproj-offload") }
    if ($ModoRapido) {
        $ArgsList += @("--reasoning", "off", "--temp", "0.7", "--top-p", "0.80", "--top-k", "20", "--min-p", "0.0", "--presence-penalty", "1.5")
    } else {
        if ($QuantNome -match 'IQ1_|IQ2_XXS') {
            $ArgsList += @("--temp", "1.0", "--top-p", "0.95", "--top-k", "20", "--min-p", "0.01", "--presence-penalty", "1.5")
        } else {
            $ArgsList += @("--temp", "1.0", "--top-p", "0.95", "--top-k", "20", "--min-p", "0.0")
        }
    }

    Write-Host "Iniciando llama.cpp | Qwen4-35B-A3B ($QuantNome) | LoRA=$UsarLoRAPi | http://${BindHost}:$Porta" -ForegroundColor Green
    & $LlamaServer @ArgsList
}
