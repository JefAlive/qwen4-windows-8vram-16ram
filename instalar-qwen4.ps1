$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

# === CONFIGURACAO ===
$BaseDir   = Join-Path $HOME "Qwen4"
$LlamaDir  = Join-Path $BaseDir "llama"
$StrataDir = Join-Path $BaseDir "rustingstrata"
$ModelDir  = Join-Path $BaseDir "Qwen4-35B-A3B-GGUF"
$LoraDir   = Join-Path $BaseDir "loras"

# Opcoes para 8GB VRAM + 16GB RAM (8V16D):
#   "UD-IQ2_XXS" -> 23.4 GB download | 11.9 GB ativos | ~93.6% precisao (padrao atual, mais folga de RAM)
#   "UD-IQ2_XS"  -> 24.5 GB download | 13.0 GB ativos | ~93.8% precisao (um pouco mais de qualidade)
#   "UD-IQ3_XXS" -> 28.7 GB download | 17.2 GB ativos | muito apertado em 16 GB no Windows
$Quant = "UD-IQ2_XXS"

$BaixarVisao     = $true   # $true baixa o mmproj (~0.90 GB) e habilita o reconhecimento de imagens do proprio Qwen4
$BaixarLlamaCpp  = $true   # Mantem llama.cpp como fallback / uso com LoRA
$BaixarLoRAPi    = $true   # Baixa Qwen4-35B-A3B-Pi-Agent-v2-LoRA-F16.gguf (~88.7 MB)
$ConfigurarPiWSL = $false   # Instala Node 22+ e @earendil-works/pi-coding-agent no Ubuntu WSL
$WslDistro       = ""      # Vazio = distro padrao do WSL (ex: "Ubuntu")
$CalibrarStrata  = $false   # Calibra o RustingStrata para a sua 4060 Ti (1x por modelo)
$Porta           = 8081

New-Item -ItemType Directory -Force -Path $BaseDir, $LlamaDir, $StrataDir, $ModelDir, $LoraDir | Out-Null

function Get-HostNvrtc {
    $candidates = @("nvrtc64_130_0.dll", "nvrtc64_120_0.dll")
    foreach ($name in $candidates) {
        if (Test-Path (Join-Path $StrataDir $name)) { return $true }
        $cmd = Get-Command $name -ErrorAction SilentlyContinue
        if ($cmd) { return $true }
        if ($env:CUDA_PATH -and (Test-Path (Join-Path $env:CUDA_PATH "bin\$name"))) { return $true }
    }
    $cudaRoot = "C:\Program Files\NVIDIA GPU Computing Toolkit\CUDA"
    if (Test-Path $cudaRoot) {
        $found = Get-ChildItem -Path $cudaRoot -Filter "nvrtc64_1*.dll" -Recurse -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($found) {
            Copy-Item -Path (Join-Path $found.DirectoryName "nvrtc*.dll") -Destination $StrataDir -Force -ErrorAction SilentlyContinue
            return $true
        }
    }
    return $false
}

# 1. RustingStrata + NVRTC
Write-Host "[1/6] Verificando RustingStrata (CUDA)..." -ForegroundColor Cyan
$strataExe = Join-Path $StrataDir "rustingstrata.exe"
if (-not (Test-Path $strataExe)) {
    $sReleases = Invoke-RestMethod "https://api.github.com/repos/RustingStudio/RustingStrata/releases?per_page=10"
    $sAsset = $null
    foreach ($rel in $sReleases) {
        foreach ($asset in $rel.assets) {
            if ($asset.name -eq "rustingstrata-windows-x86_64.exe") {
                $sRelease = $rel
                $sAsset = $asset
                break
            }
        }
        if ($sAsset) { break }
    }
    if (-not $sAsset) { throw "Nao encontrei rustingstrata-windows-x86_64.exe nas releases do GitHub." }
    Write-Host "  Baixando RustingStrata $($sRelease.tag_name)..." -ForegroundColor Yellow
    curl.exe -L --fail -o $strataExe $sAsset.browser_download_url
} else {
    Write-Host "  [OK] rustingstrata.exe ja presente." -ForegroundColor DarkGreen
}

if (-not (Get-HostNvrtc)) {
    Write-Host "  NVRTC nao encontrada no PATH. Baixando DLLs do nvidia-cuda-nvrtc-cu12 (PyPI)..." -ForegroundColor Yellow
    $pypi = Invoke-RestMethod "https://pypi.org/pypi/nvidia-cuda-nvrtc-cu12/json"
    $whl = $null
    foreach ($u in $pypi.urls) {
        if ($u.filename -match 'win_amd64\.whl$') { $whl = $u; break }
    }
    if (-not $whl) { throw "Nao foi possivel localizar o wheel win_amd64 do nvidia-cuda-nvrtc-cu12." }
    $whlPath = Join-Path $BaseDir ($whl.filename + ".zip")
    $tmpDir  = Join-Path $BaseDir "_nvrtc_tmp"
    curl.exe -L --fail -o $whlPath $whl.url
    if (Test-Path $tmpDir) { Remove-Item $tmpDir -Recurse -Force }
    Expand-Archive -Path $whlPath -DestinationPath $tmpDir -Force
    Get-ChildItem -Path $tmpDir -Filter "*.dll" -Recurse | ForEach-Object {
        Copy-Item $_.FullName -Destination $StrataDir -Force
    }
    Remove-Item $whlPath, $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host "  [OK] NVRTC copiada para $StrataDir." -ForegroundColor DarkGreen
} else {
    Write-Host "  [OK] NVRTC disponivel para CUDA no RustingStrata." -ForegroundColor DarkGreen
}

# 2. llama.cpp (opcional / fallback / LoRA)
if ($BaixarLlamaCpp) {
    Write-Host "[2/6] Verificando llama.cpp..." -ForegroundColor Cyan
    if (-not (Test-Path (Join-Path $LlamaDir "llama-server.exe"))) {
        $releases = Invoke-RestMethod "https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=15"
        $release = $null
        $llamaAsset = $null
        foreach ($rel in $releases) {
            foreach ($a in $rel.assets) {
                if ($a.name -match '^llama-.*-bin-win-cuda-12\.4-x64\.zip$') {
                    $release = $rel; $llamaAsset = $a; break
                }
            }
            if (-not $llamaAsset) {
                foreach ($a in $rel.assets) {
                    if ($a.name -match '^llama-.*-bin-win-cuda-.*-x64\.zip$') {
                        $release = $rel; $llamaAsset = $a; break
                    }
                }
            }
            if ($llamaAsset) { break }
        }
        if (-not $llamaAsset) { throw "Nao encontrei nenhum release com binario Windows CUDA." }

        if ($llamaAsset.name -match 'bin-win-cuda-([0-9.]+)-x64\.zip') { $cudaVer = $Matches[1] }
        else { throw "Nao foi possivel identificar a versao CUDA em $($llamaAsset.name)" }

        $cudartAsset = $null
        foreach ($a in $release.assets) {
            if ($a.name -match "^cudart-llama-bin-win-cuda-$([regex]::Escape($cudaVer))-x64\.zip$") {
                $cudartAsset = $a; break
            }
        }
        if (-not $cudartAsset) { throw "Nao encontrei o cudart correspondente para CUDA $cudaVer." }

        $llamaZip  = Join-Path $BaseDir $llamaAsset.name
        $cudartZip = Join-Path $BaseDir $cudartAsset.name

        Write-Host "  Baixando llama.cpp $($release.tag_name) (CUDA $cudaVer)..." -ForegroundColor Yellow
        curl.exe -L --fail -o $llamaZip $llamaAsset.browser_download_url
        curl.exe -L --fail -o $cudartZip $cudartAsset.browser_download_url
        Expand-Archive -Path $llamaZip -DestinationPath $LlamaDir -Force
        Expand-Archive -Path $cudartZip -DestinationPath $LlamaDir -Force
        Remove-Item $llamaZip, $cudartZip -Force -ErrorAction SilentlyContinue

        $exe = Get-ChildItem -Path $LlamaDir -Filter "llama-server.exe" -Recurse | Select-Object -First 1
        if ($exe -and $exe.DirectoryName -ne $LlamaDir) {
            Move-Item -Path (Join-Path $exe.DirectoryName "*") -Destination $LlamaDir -Force
        }
    } else {
        Write-Host "  [OK] llama-server.exe ja instalado." -ForegroundColor DarkGreen
    }
}

# 3. Modelo Unsloth Qwen4-35B-A3B
Write-Host "[3/6] Baixando unsloth/Qwen4-35B-A3B-GGUF ($Quant)..." -ForegroundColor Cyan
$quantPath = Join-Path $ModelDir $Quant
New-Item -ItemType Directory -Force -Path $quantPath | Out-Null

$hfRaw = Invoke-RestMethod "https://huggingface.co/api/models/unsloth/Qwen4-35B-A3B-GGUF/tree/main/$Quant"
$hfFiles = @()
foreach ($item in $hfRaw) {
    if ($item.type -eq "file" -and $item.path -match '\.gguf$') {
        $hfFiles += $item
    }
}
if ($hfFiles.Count -eq 0) { throw "Nao encontrei arquivos GGUF em $Quant na Hugging Face." }

foreach ($file in $hfFiles) {
    $fileName = Split-Path $file.path -Leaf
    $destPath = Join-Path $quantPath $fileName
    $expectedSize = [int64]0
    if ($file.lfs -and $file.lfs.size) { $expectedSize = [int64]$file.lfs.size }
    elseif ($file.size) { $expectedSize = [int64]$file.size }

    $url = "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/main/$($file.path)"

    if ((Test-Path $destPath) -and ($expectedSize -gt 0) -and ((Get-Item $destPath).Length -eq $expectedSize)) {
        Write-Host "  [OK] Completo: $fileName" -ForegroundColor DarkGreen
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

# 4. LoRA especifica do Pi (v2.0)
$loraFile = Join-Path $LoraDir "Qwen4-35B-A3B-Pi-Agent-v2-LoRA-F16.gguf"
if ($BaixarLoRAPi) {
    Write-Host "[4/6] Baixando LoRA especifica do Pi (jamesarslan/Qwen4-35B-A3B-Pi-Agent-LoRA v2)..." -ForegroundColor Cyan
    $loraTree = Invoke-RestMethod "https://huggingface.co/api/models/jamesarslan/Qwen4-35B-A3B-Pi-Agent-LoRA/tree/main"
    $loraMeta = $null
    foreach ($item in $loraTree) {
        if ($item.path -eq "Qwen4-35B-A3B-Pi-Agent-v2-LoRA-F16.gguf") {
            $loraMeta = $item
            break
        }
    }
    $loraSize = [int64]0
    if ($null -ne $loraMeta) {
        if ($loraMeta.lfs -and $loraMeta.lfs.size) { $loraSize = [int64]$loraMeta.lfs.size }
        elseif ($loraMeta.size) { $loraSize = [int64]$loraMeta.size }
    }

    if ((Test-Path $loraFile) -and ($loraSize -eq 0 -or (Get-Item $loraFile).Length -eq $loraSize)) {
        Write-Host "  [OK] LoRA ja baixada: $(Split-Path $loraFile -Leaf)" -ForegroundColor DarkGreen
    } else {
        curl.exe -L -C - --fail -o $loraFile "https://huggingface.co/jamesarslan/Qwen4-35B-A3B-Pi-Agent-LoRA/resolve/main/Qwen4-35B-A3B-Pi-Agent-v2-LoRA-F16.gguf"
    }
}

$ggufFile = Get-ChildItem -Path $quantPath -Filter "*-00001-of-*.gguf" | Select-Object -First 1
if (-not $ggufFile) {
    $ggufFile = Get-ChildItem -Path $quantPath -Filter "*.gguf" | Where-Object { $_.Name -notmatch 'mmproj' } | Select-Object -First 1
}
if (-not $ggufFile) { throw "Arquivo .gguf nao encontrado em $quantPath." }

# 5. Calibracao do RustingStrata
if ($CalibrarStrata) {
    Write-Host "[5/6] Calibrando RustingStrata para a RTX 4060 Ti (--ctx 32768 --kv q4)..." -ForegroundColor Cyan
    $env:PATH = "$StrataDir;$env:PATH"
    & $strataExe calibrate --model $ggufFile.FullName --gpu --ctx 32768 --kv q4
}

# 6. Instalar e configurar Pi no Ubuntu WSL
if ($ConfigurarPiWSL) {
    Write-Host "[6/6] Instalando e configurando Pi (@earendil-works/pi-coding-agent) no Ubuntu WSL..." -ForegroundColor Cyan
    $wslArgs = @()
    if ($WslDistro) { $wslArgs += @("-d", $WslDistro) }

    $bashSetup = @'
#!/usr/bin/env bash
set -euo pipefail

NEED_NODE=1
if command -v node >/dev/null 2>&1; then
  NODE_MAJOR=$(node -v | sed -E 's/^v([0-9]+).*/\1/')
  if [ "$NODE_MAJOR" -ge 22 ]; then
    NEED_NODE=0
  fi
fi

if [ "$NEED_NODE" -eq 1 ]; then
  echo "[wsl] Instalando Node.js 22.x..."
  sudo apt-get update -y
  sudo apt-get install -y curl ca-certificates gnupg
  curl -fsSL https://deb.nodesource.com/setup_22.x | sudo -E bash -
  sudo apt-get install -y nodejs
fi

if npm list -g @mariozechner/pi-coding-agent >/dev/null 2>&1; then
  npm uninstall -g @mariozechner/pi-coding-agent || true
fi

if ! command -v pi >/dev/null 2>&1; then
  echo "[wsl] Instalando @earendil-works/pi-coding-agent..."
  if ! npm install -g --ignore-scripts @earendil-works/pi-coding-agent; then
    sudo npm install -g --ignore-scripts @earendil-works/pi-coding-agent
  fi
fi

mkdir -p "$HOME/.pi/agent"

cat > "$HOME/.pi/agent/sync-url.mjs" <<'SYNCEOF'
const fs = require('fs');
const path = require('path');
const os = require('os');
const { execSync } = require('child_process');

const port = process.argv[2] || '8081';
let mode = 'nat';
try {
  mode = execSync('wslinfo --networking-mode 2>/dev/null', { encoding: 'utf8' }).trim();
} catch {}

let host = '127.0.0.1';
if (mode !== 'mirrored') {
  try {
    const gw = execSync("ip route show default | awk '/default/ {print $3; exit}'", { encoding: 'utf8' }).trim();
    if (gw) host = gw;
  } catch {}
}

const modelsPath = path.join(os.homedir(), '.pi', 'agent', 'models.json');
if (fs.existsSync(modelsPath)) {
  const data = JSON.parse(fs.readFileSync(modelsPath, 'utf8'));
  if (data.providers && data.providers['qwen4-local']) {
    const url = `http://${host}:${port}/v1`;
    data.providers['qwen4-local'].baseUrl = url;
    fs.writeFileSync(modelsPath, JSON.stringify(data, null, 2) + '\n', 'utf8');
    console.log('[WSL] Pi configurado para ' + url);
  }
}
SYNCEOF

node - <<'JSEOF'
const fs = require('fs');
const path = require('path');
const os = require('os');

const agentDir = path.join(os.homedir(), '.pi', 'agent');
const modelsPath = path.join(agentDir, 'models.json');
const settingsPath = path.join(agentDir, 'settings.json');

let modelsData = {};
if (fs.existsSync(modelsPath)) {
  try { modelsData = JSON.parse(fs.readFileSync(modelsPath, 'utf8')); } catch {}
}
if (!modelsData.providers || typeof modelsData.providers !== 'object') {
  modelsData.providers = {};
}
modelsData.providers['qwen4-local'] = {
  baseUrl: 'http://127.0.0.1:__PORTA__/v1',
  api: 'openai-completions',
  apiKey: 'local-pi',
  compat: {
    supportsStore: false,
    supportsDeveloperRole: false,
    supportsReasoningEffort: true,
    thinkingFormat: 'qwen',
    maxTokensField: 'max_tokens'
  },
  models: [
    {
      id: 'qwen4-35b',
      name: 'Qwen4-35B-A3B Local (8V16D)',
      reasoning: true,
      input: ['text', 'image'],
      contextWindow: 32768,
      maxTokens: 8192,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }
    }
  ]
};
fs.writeFileSync(modelsPath, JSON.stringify(modelsData, null, 2) + '\n', 'utf8');

let settingsData = {};
if (fs.existsSync(settingsPath)) {
  try { settingsData = JSON.parse(fs.readFileSync(settingsPath, 'utf8')); } catch {}
}
settingsData.defaultProvider = 'qwen4-local';
settingsData.defaultModel = 'qwen4-35b';
settingsData.defaultThinkingLevel = 'low';
if (!settingsData.compaction) {
  settingsData.compaction = { enabled: true, reserveTokens: 4096, keepRecentTokens: 12000 };
}
fs.writeFileSync(settingsPath, JSON.stringify(settingsData, null, 2) + '\n', 'utf8');
JSEOF

node "$HOME/.pi/agent/sync-url.mjs" "__PORTA__"
echo "[wsl] Pi instalado: $(pi --version)"
'@

    $bashSetup = ($bashSetup.Replace("__PORTA__", "$Porta")) -replace "`r`n", "`n"
    $setupShPath = Join-Path $BaseDir "_setup_pi_wsl.sh"
    [System.IO.File]::WriteAllText($setupShPath, $bashSetup, [System.Text.UTF8Encoding]::new($false))
    try {
        $wslShPath = (& wsl.exe @wslArgs wslpath -u ($setupShPath -replace '\\', '/')).Trim()
        & wsl.exe @wslArgs bash $wslShPath
    } finally {
        if (Test-Path $setupShPath) { Remove-Item $setupShPath -Force -ErrorAction SilentlyContinue }
    }
}

# Gera iniciar-qwen4.ps1 (template literal: sem expansao acidental no PowerShell)
$mmprojPath = Join-Path $ModelDir "mmproj-BF16.gguf"
$runScript = @'
# === OPCOES RAPIDAS DE EXECUCAO (8V16D + Pi no WSL) ===
$Motor        = "rustingstrata"  # "rustingstrata" (max vel.) | "llama" (estavel / ideal se ligar LoRA)
$UsarLoRAPi   = $false           # $true ativa a LoRA do Pi (em 8GB VRAM recomenda-se $Motor = "llama")
$ModoRapido   = $false           # $true = Non-thinking | $false = Thinking (codigo/raciocinio)
$UsarMTP      = $true            # Decodificacao especulativa nativa
$KvCache      = "q4"             # "q4" (libera muito mais experts em 8GB VRAM) ou "q8"
$Contexto     = 32768            # 32768 recomendado p/ Pi em 8V16D
$UsarVisao    = __USAR_VISAO__   # $true carrega o mmproj (reconhecimento de imagens do proprio Qwen4)
$Porta        = __PORTA__
$ExporParaWSL = $true            # Escuta em 0.0.0.0 e atualiza ~/.pi/agent/models.json no Ubuntu WSL
$WslDistro    = "__WSL_DISTRO__" # Vazio = distro padrao

# Ajustes especificos para fallback llama.cpp (Ryzen 9 7900 + RTX 4060 Ti 8GB)
$UsarMoECache = __USAR_MOE_CACHE__
$MoECacheMiB  = 2560

$StrataDir   = "__STRATA_DIR__"
$StrataExe   = "__STRATA_EXE__"
$LlamaServer = "__LLAMA_SERVER__"
$ModelFile   = "__MODEL_FILE__"
$LoraFile    = "__LORA_FILE__"
$MmprojFile  = "__MMPROJ_FILE__"
$QuantNome   = "__QUANT__"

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
'@

$usarMoeCacheStr = if ($Quant -eq "UD-IQ3_XXS") { '$false' } else { '$true' }
$usarVisaoStr   = if (Test-Path $mmprojPath) { '$true' } else { '$false' }
$runScript = $runScript.
    Replace("__QUANT__", $Quant).
    Replace("__PORTA__", "$Porta").
    Replace("__WSL_DISTRO__", $WslDistro).
    Replace("__USAR_MOE_CACHE__", $usarMoeCacheStr).
    Replace("__USAR_VISAO__", $usarVisaoStr).
    Replace("__STRATA_DIR__", $StrataDir).
    Replace("__STRATA_EXE__", $strataExe).
    Replace("__LLAMA_SERVER__", "$LlamaDir\llama-server.exe").
    Replace("__MODEL_FILE__", $ggufFile.FullName).
    Replace("__LORA_FILE__", $loraFile).
    Replace("__MMPROJ_FILE__", $mmprojPath)

Set-Content -Path (Join-Path $BaseDir "iniciar-qwen4.ps1") -Value $runScript -Encoding UTF8

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if ($isAdmin) {
    $ruleName = "Qwen4-Local-WSL-$Porta"
    if (-not (Get-NetFirewallRule -DisplayName $ruleName -ErrorAction SilentlyContinue)) {
        New-NetFirewallRule -DisplayName $ruleName -Direction Inbound -LocalPort $Porta -Protocol TCP -Action Allow | Out-Null
        Write-Host "[Firewall] Regra '$ruleName' criada para permitir acesso do WSL2." -ForegroundColor DarkGreen
    }
} else {
    Write-Host "`n[IMPORTANTE - WSL2] Se o Ubuntu WSL nao conseguir conectar na porta $Porta, abra um PowerShell como Administrador e rode:" -ForegroundColor Yellow
    Write-Host "  New-NetFirewallRule -DisplayName `"Qwen4-Local-WSL-$Porta`" -Direction Inbound -LocalPort $Porta -Protocol TCP -Action Allow" -ForegroundColor White
}

Write-Host "`nPRONTO! Para iniciar o servidor:" -ForegroundColor Green
Write-Host "  powershell -ExecutionPolicy Bypass -File `"$BaseDir\iniciar-qwen4.ps1`"" -ForegroundColor Yellow
Write-Host "Depois, dentro do Ubuntu WSL na pasta do seu projeto, rode apenas:" -ForegroundColor Green
Write-Host "  pi" -ForegroundColor Yellow