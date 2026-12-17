$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

# === CONFIGURACAO ===
$BaseDir   = Split-Path $PSScriptRoot -Parent
$ToolsDir  = Join-Path $BaseDir "tools"
$StrataDir = Join-Path $ToolsDir "rustingstrata"
$ModelDir  = Join-Path $ToolsDir "Qwen4-35B-A3B-GGUF"

# Opcoes para 8GB VRAM + 16GB RAM (8V16D):
#   "QUASAR-IQ2_S"   -> QUASAR-QAT ~24.9 GB (13.38 GB shard 1 + 11.52 GB ngram pareado) | ~96.8%+ / menor KLD
#   "QUASAR-IQ2_XXS" -> QUASAR-QAT ~23.4 GB (11.86 GB shard 1 + 11.52 GB ngram pareado) | mais folga de RAM
#   "UD-IQ2_XXS"     -> Unsloth 23.4 GB | 11.9 GB ativos
#   "GSQ-RCO-IQ2_S"  -> ISTA-DASLab ~35.15 GB
$Quant = "QUASAR-IQ2_S"

$BaixarVisao     = $true   # $true baixa o mmproj (~0.90 GB) p/ visao
$ConfigurarPiWSL = $false  # $true instala Node 22+ e Pi no Ubuntu WSL
$WslDistro       = ""      # Vazio = distro padrao do WSL
$CalibrarStrata  = $false  # $true roda calibracao longa (64K, q4)
$Porta           = 8081

New-Item -ItemType Directory -Force -Path $BaseDir, $ToolsDir, $StrataDir, $ModelDir | Out-Null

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
Write-Host "[1/4] Verificando RustingStrata (CUDA)..." -ForegroundColor Cyan
$strataExe = Join-Path $StrataDir "rustingstrata.exe"
if (-not (Test-Path $strataExe)) {
    $sReleases = Invoke-RestMethod "https://api.github.com/repos/RustingStudio/RustingStrata/releases?per_page=10"
    $sAsset = $null
    foreach ($rel in $sReleases) {
        foreach ($asset in $rel.assets) {
            if ($asset.name -eq "rustingstrata-windows-x86_64.exe") {
                $sRelease = $rel; $sAsset = $asset; break
            }
        }
        if ($sAsset) { break }
    }
    if (-not $sAsset) { throw "Nao encontrei rustingstrata-windows-x86_64.exe nas releases do GitHub." }
    Write-Host "  Baixando RustingStrata $($sRelease.tag_name)..." -ForegroundColor Yellow
    curl.exe -L --fail -o $strataExe $sAsset.browser_download_url
} else {
    Write-Host "  [OK] rustingstrata.exe ja presente. Verificando update..." -ForegroundColor DarkGreen
    try { & $strataExe update } catch { Write-Warning "Nao foi possivel atualizar rustingstrata automaticamente: $($_.Exception.Message)" }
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

# 2. Modelo (QUASAR-QAT, ISTA-DASLab GSQ-RCO ou Unsloth)
$quantPath = Join-Path $ModelDir $Quant
New-Item -ItemType Directory -Force -Path $quantPath | Out-Null

if ($Quant -match '^QUASAR-(.+)$') {
    $qTier = $Matches[1]
    Write-Host "[2/4] Baixando QUASAR-QAT/Qwen4-35B-A3B-GGUF ($qTier)..." -ForegroundColor Cyan
    $s1Name = "Qwen4-35B-A3B-QUASAR-$qTier-00001-of-00002.gguf"
    $s2Name = "Qwen4-35B-A3B-QUASAR-$qTier-00002-of-00002.gguf"
    $s1Path = Join-Path $quantPath $s1Name
    $s2Path = Join-Path $quantPath $s2Name

    $treeAll = Invoke-RestMethod "https://huggingface.co/api/models/QUASAR-QAT/Qwen4-35B-A3B-GGUF/tree/main?recursive=true"
    $f1 = $null; $f2 = $null; $fNgram = $null
    foreach ($i in $treeAll) {
        if ($i.type -ne "file") { continue }
        $leaf = Split-Path $i.path -Leaf
        if ($leaf -eq $s1Name) { $f1 = $i }
        elseif ($leaf -eq $s2Name) { $f2 = $i }
        elseif ($leaf -match '^Qwen4-35B-A3B-ngram-IQ4_NL\.gguf') { $fNgram = $i }
    }
    if (-not $f1) { throw "Nao encontrei $s1Name em QUASAR-QAT/Qwen4-35B-A3B-GGUF." }
    if (-not $f2) {
        if ($fNgram) { $f2 = $fNgram }
        else { throw "Nao encontrei $s2Name nem ngram-IQ4_NL em QUASAR-QAT/Qwen4-35B-A3B-GGUF." }
    }

    $sz1 = if ($f1.lfs -and $f1.lfs.size) { [int64]$f1.lfs.size } else { [int64]$f1.size }
    $sz2 = if ($f2.lfs -and $f2.lfs.size) { [int64]$f2.lfs.size } else { [int64]$f2.size }

    if ((Test-Path $s1Path) -and ((Get-Item $s1Path).Length -eq $sz1)) {
        Write-Host "  [OK] Completo: $s1Name" -ForegroundColor DarkGreen
    } else {
        Write-Host "  Baixando $s1Name ($([math]::Round($sz1 / 1GB, 2)) GB)..." -ForegroundColor Yellow
        curl.exe -L -C - --fail -o $s1Path "https://huggingface.co/QUASAR-QAT/Qwen4-35B-A3B-GGUF/resolve/main/$($f1.path)"
    }
    if ((Test-Path $s2Path) -and ((Get-Item $s2Path).Length -eq $sz2)) {
        Write-Host "  [OK] Completo: $s2Name" -ForegroundColor DarkGreen
    } else {
        Write-Host "  Baixando $s2Name ($([math]::Round($sz2 / 1GB, 2)) GB)..." -ForegroundColor Yellow
        curl.exe -L -C - --fail -o $s2Path "https://huggingface.co/QUASAR-QAT/Qwen4-35B-A3B-GGUF/resolve/main/$($f2.path)"
    }
} elseif ($Quant -eq "GSQ-RCO-IQ2_S") {
    Write-Host "[2/4] Verificando ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF (IQ2_S + ngram Q8_0)..." -ForegroundColor Cyan
    $s1Name = "Qwen4-35B-A3B-GSQ-RCO-IQ2_S-00001-of-00002.gguf"
    $s2Name = "Qwen4-35B-A3B-GSQ-RCO-IQ2_S-00002-of-00002.gguf"
    $s1Path = Join-Path $quantPath $s1Name
    $s2Path = Join-Path $quantPath $s2Name

    $treeRoot  = Invoke-RestMethod "https://huggingface.co/api/models/ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF/tree/main"
    $treeNgram = Invoke-RestMethod "https://huggingface.co/api/models/ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF/tree/main/ngram"

    $f1 = $null; foreach ($i in $treeRoot)  { if ($i.path -eq $s1Name) { $f1 = $i; break } }
    $f2 = $null; foreach ($i in $treeNgram) { if ($i.path -eq "ngram/Qwen4-35B-A3B-ngram-Q8_0.gguf") { $f2 = $i; break } }
    if (-not $f1 -or -not $f2) { throw "Arquivos GSQ-RCO IQ2_S ou ngram-Q8_0 nao encontrados no Hugging Face." }

    $sz1 = if ($f1.lfs -and $f1.lfs.size) { [int64]$f1.lfs.size } else { [int64]$f1.size }
    $sz2 = if ($f2.lfs -and $f2.lfs.size) { [int64]$f2.lfs.size } else { [int64]$f2.size }

    if ((Test-Path $s1Path) -and ((Get-Item $s1Path).Length -eq $sz1)) {
        Write-Host "  [OK] Completo: $s1Name" -ForegroundColor DarkGreen
    } else {
        Write-Host "  Baixando $s1Name ($([math]::Round($sz1 / 1GB, 2)) GB)..." -ForegroundColor Yellow
        curl.exe -L -C - --fail -o $s1Path "https://huggingface.co/ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF/resolve/main/$($f1.path)"
    }
    if ((Test-Path $s2Path) -and ((Get-Item $s2Path).Length -eq $sz2)) {
        Write-Host "  [OK] Completo: $s2Name (ngram Q8_0)" -ForegroundColor DarkGreen
    } else {
        Write-Host "  Baixando ngram Q8_0 como $s2Name ($([math]::Round($sz2 / 1GB, 2)) GB)..." -ForegroundColor Yellow
        curl.exe -L -C - --fail -o $s2Path "https://huggingface.co/ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF/resolve/main/$($f2.path)"
    }
} else {
    Write-Host "[2/4] Verificando unsloth/Qwen4-35B-A3B-GGUF ($Quant)..." -ForegroundColor Cyan
    $hfRaw = Invoke-RestMethod "https://huggingface.co/api/models/unsloth/Qwen4-35B-A3B-GGUF/tree/main/$Quant"
    $hfFiles = @()
    foreach ($item in $hfRaw) {
        if ($item.type -eq "file" -and $item.path -match '\.gguf$') { $hfFiles += $item }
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
            Write-Host "  Baixando $fileName ($([math]::Round($expectedSize / 1GB, 2)) GB)..." -ForegroundColor Yellow
            curl.exe -L -C - --fail -o $destPath $url
        }
    }
}

if ($BaixarVisao) {
    $mmprojDest = Join-Path $ModelDir "mmproj-BF16.gguf"
    if (-not (Test-Path $mmprojDest)) {
        Write-Host "  Baixando mmproj-BF16.gguf (~0.90 GB)..." -ForegroundColor Yellow
        curl.exe -L -C - --fail -o $mmprojDest "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/main/mmproj-BF16.gguf"
    }
}

$ggufFile = Get-ChildItem -Path $quantPath -Filter "*-00001-of-*.gguf" | Select-Object -First 1
if (-not $ggufFile) { throw "Arquivo -00001-of-*.gguf nao encontrado em $quantPath." }

$isHeavy2S   = ($Quant -eq "GSQ-RCO-IQ2_S" -or $Quant -eq "QUASAR-IQ2_S")
$cacheRamVal = if ($isHeavy2S) { "1024" } else { "2048" }
$threadsVal  = if ($isHeavy2S) { "10" } else { "6" }
$mtpVal      = "1"

# 3. Calibracao do RustingStrata (textos longos reais)
if ($CalibrarStrata) {
    Write-Host "[3/4] Calibrando RustingStrata para a RTX 4060 Ti (--ctx 65536 --kv q4 --pp 512,4096,12000)..." -ForegroundColor Cyan
    $env:PATH = "$StrataDir;$env:PATH"
    & $strataExe calibrate --model $ggufFile.FullName --gpu --ctx 65536 --kv q4 --pp 512,4096,12000 --tg 64 --cache-ram $cacheRamVal --threads $threadsVal
}

# 4. Instalar e configurar Pi no Ubuntu WSL
if ($ConfigurarPiWSL) {
    Write-Host "[4/4] Instalando e configurando Pi (@earendil-works/pi-coding-agent) no Ubuntu WSL..." -ForegroundColor Cyan
    $wslArgs = @()
    if ($WslDistro) { $wslArgs += @("-d", $WslDistro) }

    $bashSetup = @'
#!/usr/bin/env bash
set -euo pipefail

NEED_NODE=1
if command -v node >/dev/null 2>&1; then
  NODE_MAJOR=$(node -v | sed -E 's/^v([0-9]+).*/\1/')
  if [ "$NODE_MAJOR" -ge 22 ]; then NEED_NODE=0; fi
fi

if [ "$NEED_NODE" -eq 1 ]; then
  sudo apt-get update -y
  sudo apt-get install -y curl ca-certificates gnupg
  curl -fsSL https://deb.nodesource.com/setup_22.x | sudo -E bash -
  sudo apt-get install -y nodejs
fi

if npm list -g @mariozechner/pi-coding-agent >/dev/null 2>&1; then
  npm uninstall -g @mariozechner/pi-coding-agent || true
fi

if ! command -v pi >/dev/null 2>&1; then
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
try { mode = execSync('wslinfo --networking-mode 2>/dev/null', { encoding: 'utf8' }).trim(); } catch {}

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
      contextWindow: 65536,
      maxTokens: 8192,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
      thinkingLevelMap: {
        off: 'off',
        minimal: null,
        low: 'low',
        medium: null,
        high: 'high',
        xhigh: 'xhigh',
        max: null
      }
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

$mmprojPath = Join-Path $ModelDir "mmproj-BF16.gguf"
$runScript = @'
# === OPCOES RAPIDAS DE EXECUCAO (8V16D + RustingStrata + Pi no WSL) ===
$QuantNome       = "__QUANT__"      # "QUASAR-IQ2_S" | "QUASAR-IQ2_XXS" | "UD-IQ2_XXS"
$ModoRapido      = $false           # $true = Non-thinking | $false = Thinking (codigo/raciocinio)
$UsarMTP         = $true            # Decodificacao especulativa nativa
$MtpDrafts       = __MTP_DRAFTS__   # 1 e o ponto otimo em 64K na 4060 Ti 8GB (pode testar 2 no QUASAR)
$ChunkSize       = "1024"           # 1024 mantem folga de VRAM em 65K + Visao (evite "dynamic" em 16GB RAM)
$VramMarginMB    = 0                # 0 = nao passa --vram-margin (mantem pool maior de experts com Visao)
$Threads         = __THREADS__      # 10 p/ 13.4GB (IQ2_S) | 6 p/ 11.9GB (IQ2_XXS)
$ThinkingBudget  = 3072             # Corta overthinking travando </think> em 3072 tokens (0 = sem limite)
$KvCache         = "q4"             # "q4" (nativo QAT no Qwen4, max velocidade) ou "turbo4"
$Contexto        = 65536            # 65536 tokens para o Pi
$CacheRamMB      = __CACHE_RAM__    # 1024 p/ IQ2_S | 2048 p/ IQ2_XXS
$UsarVisao       = __USAR_VISAO__   # $true carrega o mmproj (reconhecimento de imagens do proprio Qwen4)
$UsarPromptCache = $false           # $true persiste cache em disco no uso diario; $false p/ benchmark limpo
$Porta           = __PORTA__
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
'@

$usarVisaoStr = if (Test-Path $mmprojPath) { '$true' } else { '$false' }
$runScript = $runScript.
    Replace("__QUANT__", $Quant).
    Replace("__PORTA__", "$Porta").
    Replace("__CACHE_RAM__", $cacheRamVal).
    Replace("__THREADS__", $threadsVal).
    Replace("__MTP_DRAFTS__", $mtpVal).
    Replace("__USAR_VISAO__", $usarVisaoStr)

Set-Content -Path (Join-Path $PSScriptRoot "iniciar-qwen4.ps1") -Value $runScript -Encoding UTF8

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
Write-Host "  powershell -ExecutionPolicy Bypass -File `"$PSScriptRoot\iniciar-qwen4.ps1`"" -ForegroundColor Yellow
Write-Host "Depois, dentro do Ubuntu WSL na pasta do seu projeto, rode apenas:" -ForegroundColor Green
Write-Host "  pi" -ForegroundColor Yellow
