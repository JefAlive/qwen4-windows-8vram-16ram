$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

# === CONFIGURAÇÃO ===
$BaseDir  = Join-Path $HOME "Qwen4"
$LlamaDir = Join-Path $BaseDir "llama"
$ModelDir = Join-Path $BaseDir "Qwen4-35B-A3B-GGUF"

# Opcoes para 8GB VRAM + 16GB RAM:
#   "UD-IQ2_XS"  -> 24.5 GB download | 13.0 GB ativos | ~93.8% precisao (IDEAL c/ --moe-cache-mib)
#   "UD-IQ2_XXS" -> 23.4 GB download | 11.9 GB ativos | mais folga no Windows + WSL
#   "UD-IQ3_XXS" -> 28.7 GB download | 17.2 GB ativos | apertado (usa split estatico)
$Quant    = "UD-IQ2_XS"

$BaixarVisao = $false  # Troque para $true se quiser baixar mmproj-BF16.gguf (+0.90 GB)

New-Item -ItemType Directory -Force -Path $LlamaDir, $ModelDir | Out-Null

if (-not (Test-Path (Join-Path $LlamaDir "llama-server.exe"))) {
    Write-Host "[1/4] Buscando ultima build CUDA (master) do llama.cpp..." -ForegroundColor Cyan
    $releases = Invoke-RestMethod "https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=15"
    $release  = $releases | Where-Object {
        $_.assets | Where-Object { $_.name -match '^llama-.*-bin-win-cuda-.*-x64\.zip$' }
    } | Select-Object -First 1
    if (-not $release) { throw "Nao encontrei nenhum release com binario Windows CUDA." }

    $llamaAsset = $release.assets | Where-Object { $_.name -match '^llama-.*-bin-win-cuda-12\.4-x64\.zip$' } | Select-Object -First 1
    if (-not $llamaAsset) {
        $llamaAsset = $release.assets | Where-Object { $_.name -match '^llama-.*-bin-win-cuda-.*-x64\.zip$' } | Select-Object -First 1
    }

    if ($llamaAsset.name -match 'bin-win-cuda-([0-9.]+)-x64\.zip') { $cudaVer = $Matches[1] }
    else { throw "Nao foi possivel identificar a versao CUDA em $($llamaAsset.name)" }

    $cudartAsset = $release.assets | Where-Object { $_.name -match "^cudart-llama-bin-win-cuda-$([regex]::Escape($cudaVer))-x64\.zip$" } | Select-Object -First 1
    if (-not $cudartAsset) { throw "Nao encontrei o cudart correspondente para CUDA $cudaVer." }

    $llamaZip  = Join-Path $BaseDir $llamaAsset.name
    $cudartZip = Join-Path $BaseDir $cudartAsset.name

    Write-Host "[2/4] Baixando $($release.tag_name) (CUDA $cudaVer)..." -ForegroundColor Cyan
    curl.exe -L --fail -o $llamaZip $llamaAsset.browser_download_url
    curl.exe -L --fail -o $cudartZip $cudartAsset.browser_download_url

    Expand-Archive -Path $llamaZip -DestinationPath $LlamaDir -Force
    Expand-Archive -Path $cudartZip -DestinationPath $LlamaDir -Force
    if (Test-Path $llamaZip -PathType Leaf)  { Remove-Item $llamaZip -Force }
    if (Test-Path $cudartZip -PathType Leaf) { Remove-Item $cudartZip -Force }

    $exe = Get-ChildItem -Path $LlamaDir -Filter "llama-server.exe" -Recurse | Select-Object -First 1
    if (-not $exe) { throw "llama-server.exe nao encontrado apos extracao." }
    if ($exe.DirectoryName -ne $LlamaDir) {
        Move-Item -Path (Join-Path $exe.DirectoryName "*") -Destination $LlamaDir -Force
    }
} else {
    Write-Host "[1/4 e 2/4] llama-server.exe ja instalado em $LlamaDir. Pulando..." -ForegroundColor DarkGreen
}

Write-Host "[3/4] Baixando $Quant direto da Hugging Face via curl (sem precisar de Python)..." -ForegroundColor Cyan
$quantPath = Join-Path $ModelDir $Quant
New-Item -ItemType Directory -Force -Path $quantPath | Out-Null

$hfFiles = Invoke-RestMethod "https://huggingface.co/api/models/unsloth/Qwen4-35B-A3B-GGUF/tree/main/$Quant" |
    Where-Object { $_.type -eq "file" -and $_.path -match '\.gguf$' }

if (-not $hfFiles) { throw "Nao encontrei arquivos GGUF em $Quant na Hugging Face." }

foreach ($file in $hfFiles) {
    $fileName = Split-Path $file.path -Leaf
    $destPath = Join-Path $quantPath $fileName
    $expectedSize = if ($file.lfs -and $file.lfs.size) { [int64]$file.lfs.size } else { [int64]$file.size }
    $url = "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/main/$($file.path)"

    if ((Test-Path $destPath) -and ((Get-Item $destPath).Length -eq $expectedSize)) {
        Write-Host "  [OK] Ja baixado completo: $fileName" -ForegroundColor DarkGreen
    } else {
        $gb = [math]::Round($expectedSize / 1GB, 2)
        Write-Host "  Baixando $fileName ($gb GB)..." -ForegroundColor Yellow
        curl.exe -L -C - --fail -o $destPath $url
    }
}

if ($BaixarVisao) {
    $mmprojDest = Join-Path $ModelDir "mmproj-BF16.gguf"
    if (-not (Test-Path $mmprojDest)) {
        Write-Host "  Baixando mmproj-BF16.gguf (~0.90 GB)..." -ForegroundColor Yellow
        curl.exe -L -C - --fail -o $mmprojDest "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/main/mmproj-BF16.gguf"
    }
}

Write-Host "[4/4] Gerando iniciar-qwen4.ps1 com recomendacoes da Unsloth..." -ForegroundColor Cyan
$ggufFile = Get-ChildItem -Path $quantPath -Filter "*-00001-of-*.gguf" | Select-Object -First 1
if (-not $ggufFile) {
    $ggufFile = Get-ChildItem -Path $quantPath -Filter "*.gguf" | Where-Object { $_.Name -notmatch 'mmproj' } | Select-Object -First 1
}
if (-not $ggufFile) { throw "Arquivo .gguf nao encontrado em $quantPath." }

$mmprojPath = Join-Path $ModelDir "mmproj-BF16.gguf"

$runScript = @"
# === OPCOES RAPIDAS DE EXECUCAO ===
`$ModoRapido   = `$false  # `$true = Non-thinking (respostas rapidas) | `$false = Thinking (codigo/raciocinio)
`$UsarMTP      = `$true   # Decodificacao especulativa (1.3x mais rapido segundo a Unsloth)
`$UsarMoECache = $(if ($Quant -eq "UD-IQ3_XXS") { "`$false" } else { "`$true" })  # Em 8GB+16GB, use MoE Cache para quants 2-bit e split estatico para 3-bit
`$MoECacheMiB  = 2560    # 2.5 GB de cache dinamico na VRAM (deixa ~1.5 GB livre p/ Windows)

`$LlamaServer = "$LlamaDir\llama-server.exe"
`$ModelFile   = "$($ggufFile.FullName)"
`$QuantNome   = "$Quant"

`$ArgsList = @(
    "-m", `$ModelFile,
    "-ngl", "99", "--fit", "off", "-fa", "on", "--jinja",
    "--load-mode", "none", "--lazy-mode", "on",
    "-ot", "per_layer_token_embd=CPU",
    "-c", "32768", "-ctk", "q8_0", "-ctv", "q8_0",
    "--host", "127.0.0.1", "--port", "8081"
)

if (`$UsarMoECache) {
    `$ArgsList += @("-cmoe", "--moe-cache-mib", "`$MoECacheMiB")
} else {
    `$ArgsList += @("-ot", "blk\.(1[0-9]|2[0-9]|3[0-9]|40)\.ffn_.*_exps\.=CPU")
}

if (`$UsarMTP) {
    `$ArgsList += @("--spec-type", "draft-mtp", "--spec-draft-n-max", "2")
}

if (Test-Path "$mmprojPath") {
    `$ArgsList += @("--mmproj", "$mmprojPath")
}

if (`$ModoRapido) {
    `$ArgsList += @("--reasoning", "off", "--temp", "0.7", "--top-p", "0.80", "--top-k", "20", "--min-p", "0.0", "--presence-penalty", "1.5")
} else {
    if (`$QuantNome -match 'IQ1_|IQ2_XXS') {
        `$ArgsList += @("--temp", "1.0", "--top-p", "0.95", "--top-k", "20", "--min-p", "0.01", "--presence-penalty", "1.5")
    } else {
        `$ArgsList += @("--temp", "1.0", "--top-p", "0.95", "--top-k", "20", "--min-p", "0.0")
    }
}

Write-Host "Iniciando Qwen4-35B-A3B (`$QuantNome) em http://127.0.0.1:8081 (sem abrir navegador)..." -ForegroundColor Green
& `$LlamaServer @ArgsList
"@

Set-Content -Path (Join-Path $BaseDir "iniciar-qwen4.ps1") -Value $runScript -Encoding UTF8
Write-Host "`nPRONTO! Para iniciar o servidor, rode:" -ForegroundColor Green
Write-Host "  powershell -ExecutionPolicy Bypass -File `"$BaseDir\iniciar-qwen4.ps1`"" -ForegroundColor Yellow
