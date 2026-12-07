# === OPCOES RAPIDAS DE EXECUCAO ===
$ModoRapido   = $false  # $true = Non-thinking (respostas rapidas) | $false = Thinking (codigo/raciocinio)
$UsarMTP      = $true   # Testar $true (n-max 1 ou 2) vs $false no seu benchmark
$UsarMoECache = $true   # MoE Cache + CPU Share
$MoECacheMiB  = 2560    # Com -np 1 e --no-mmproj-offload, pode testar 2560 ou 3072

$LlamaServer = "C:\Users\T-GAMER\Qwen4\llama\llama-server.exe"
$ModelFile   = "C:\Users\T-GAMER\Qwen4\Qwen4-35B-A3B-GGUF\UD-IQ2_XS\Qwen4-35B-A3B-UD-IQ2_XS-00001-of-00002.gguf"
$QuantNome   = "UD-IQ2_XS"

$ArgsList = @(
    "-m", $ModelFile,
    "-a", "qwen4-35b",
    "-np", "1",
    "-ngl", "99", "--fit", "off", "-fa", "on", "--jinja",
    "--load-mode", "none", "--lazy-mode", "on",
    "-ot", "per_layer_token_embd=CPU",
    "-c", "65536", "-ctk", "q8_0", "-ctv", "q8_0",
    "-b", "2048", "-ub", "1024",
    "-t", "10", "-tb", "16",
    "--cache-ram", "0",
    "--host", "127.0.0.1", "--port", "8081"
)

if ($UsarMoECache) {
    $ArgsList += @("-cmoe", "--moe-cache-mib", "$MoECacheMiB", "--moe-cache-cpu-share", "0.95")
} else {
    $ArgsList += @("-ot", "blk\.(1[0-9]|2[0-9]|3[0-9]|40)\.ffn_.*_exps\.=CPU")
}

if ($UsarMTP) {
    # Em 8GB VRAM com MoE na CPU, comece testando n-max = 1 (ou 2)
    $ArgsList += @("--spec-type", "draft-mtp", "--spec-draft-n-max", "1", "--spec-draft-n-ubatch", "16")
}

if (Test-Path "C:\Users\T-GAMER\Qwen4\Qwen4-35B-A3B-GGUF\mmproj-BF16.gguf") {
    $ArgsList += @("--mmproj", "C:\Users\T-GAMER\Qwen4\Qwen4-35B-A3B-GGUF\mmproj-BF16.gguf", "--no-mmproj-offload")
}

if ($ModoRapido) {
    $ArgsList += @("--reasoning", "off", "--temp", "0.7", "--top-p", "0.80", "--top-k", "20", "--min-p", "0.0", "--presence-penalty", "1.5")
} else {
    if ($QuantNome -match 'IQ1_|IQ2_XXS') {
        $ArgsList += @("--temp", "1.0", "--top-p", "0.95", "--top-k", "20", "--min-p", "0.01", "--presence-penalty", "1.5")
    } else {
        $ArgsList += @("--temp", "1.0", "--top-p", "0.95", "--top-k", "20", "--min-p", "0.0")
    }
}

Write-Host "Iniciando Qwen4-35B-A3B ($QuantNome) em http://127.0.0.1:8081..." -ForegroundColor Green
& $LlamaServer @ArgsList