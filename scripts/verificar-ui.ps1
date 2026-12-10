# Verifica o Qwen4 Tray de ponta a ponta:
#  1) encerra instancias antigas (inclusive travando o exe)
#  2) apaga o log antigo para ver um log LIMPO
#  3) abre o qwen4-tray.exe
#  4) espera a janela e tira print da tela (salva qwen4-ui.png)
#  5) mostra as primeiras linhas do log novo
# Uso: botao direito em scripts/verificar-ui.ps1 -> "Executar com PowerShell"
#      (ou, num terminal: powershell -ExecutionPolicy Bypass -File scripts\verificar-ui.ps1)

$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$exe  = Join-Path $root "qwen4-tray.exe"
$log  = Join-Path $root "qwen4-tray.log"
$png  = Join-Path $PSScriptRoot "qwen4-ui.png"

Write-Host "== Qwen4: verificacao da UI ==" -ForegroundColor Cyan

# 1) Matar instancias antigas (o exe fica travado enquanto o app roda)
Get-Process qwen4-tray -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Seconds 2

# 2) Log limpo, para conferir que e gravacao NOVA
if (Test-Path $log) { Remove-Item $log -Force }
if (Test-Path $png) { Remove-Item $png -Force }

# 3) Abrir o app
if (-not (Test-Path $exe)) { Write-Host "ERRO: $exe nao encontrado!" -ForegroundColor Red; exit 1 }
Write-Host "Abrindo: $exe"
$proc = Start-Process -FilePath $exe -PassThru

# 4) Esperar a janela aparecer (ate 30 s), coloca-la em primeiro plano em (0,0)
#    e printar exatamente a regioes da janela.
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class Win32 {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int n);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
}
"@
[Win32]::SetProcessDPIAware() | Out-Null

# flags: SWP_NOSIZE(0x0001) | SWP_SHOWWINDOW(0x0040)
$SWP = 0x0001 -bor 0x0040
$SW_RESTORE = 9

$handle = [IntPtr]::Zero
$deadline = (Get-Date).AddSeconds(30)
while (((Get-Date) -lt $deadline) -and ($handle -eq [IntPtr]::Zero)) {
    $proc.Refresh()
    if ($proc.HasExited) { Write-Host "ERRO: o app fechou sozinho (codigo $($proc.ExitCode)). Olhe qwen4-tray.log!" -ForegroundColor Red; exit 1 }
    $handle = $proc.MainWindowHandle
    if ($handle -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 500 }
}

if ($handle -ne [IntPtr]::Zero) {
    [Win32]::ShowWindow($handle, $SW_RESTORE) | Out-Null
    [Win32]::SetForegroundWindow($handle) | Out-Null
    [Win32]::SetWindowPos($handle, [IntPtr]::Zero, 0, 0, 0, 0, $SWP) | Out-Null
    Start-Sleep -Seconds 4  # espera animacao + primeiras amostras do coletor
    [Win32]::SetForegroundWindow($handle) | Out-Null
    Start-Sleep -Milliseconds 800
    $r = New-Object Win32+RECT
    [Win32]::GetWindowRect($handle, [ref]$r) | Out-Null
    $w = $r.R - $r.L; $h = $r.B - $r.T
    if ($w -le 0 -or $h -le 0) { $w = 820; $h = 560 }
    Write-Host "Janela encontrada ($($w)x$($h) px). Tirando print da janela..." -ForegroundColor Green
} else {
    $w = 820; $h = 560
    Write-Host "Janela nao apareceu em 30 s; print da tela inteira (canto superior esquerdo)." -ForegroundColor Yellow
}

Add-Type -AssemblyName System.Drawing
$bmp = New-Object System.Drawing.Bitmap $w, $h
$g   = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen(0, 0, 0, 0, (New-Object System.Drawing.Size($w, $h)))
$bmp.Save($png, [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose(); $bmp.Dispose()
Write-Host "Print salvo em: $png" -ForegroundColor Green

# 5) Conteudo do log novo (prova de que os dados reais estao fluindo)
Start-Sleep -Seconds 3
if (Test-Path $log) {
    Write-Host "`n== Primeiras linhas de qwen4-tray.log ==" -ForegroundColor Cyan
    Get-Content $log -TotalCount 25
} else {
    Write-Host "ERRO: qwen4-tray.log ainda nao foi criado!" -ForegroundColor Red
}

# 6) Segunda captura apos o coletor fazer as primeiras amostras (sysinfo precisa
#    de ~2 ciclos de 1 s; a UI atualiza a cada 2 s).
Write-Host "Aguardando 10 s para o coletor publicar as metricas de sistema..." -ForegroundColor Cyan
Start-Sleep -Seconds 10
[Win32]::SetForegroundWindow($handle) | Out-Null
Start-Sleep -Milliseconds 500
$png2 = Join-Path $PSScriptRoot "qwen4-ui-10s.png"
if ($handle -ne [IntPtr]::Zero) {
    $r2 = New-Object Win32+RECT
    [Win32]::GetWindowRect($handle, [ref]$r2) | Out-Null
    $w2 = $r2.R - $r2.L; $h2 = $r2.B - $r2.T
} else { $w2 = 820; $h2 = 560 }
$bmp2 = New-Object System.Drawing.Bitmap $w2, $h2
$g2   = [System.Drawing.Graphics]::FromImage($bmp2)
$g2.CopyFromScreen(0, 0, 0, 0, (New-Object System.Drawing.Size($w2, $h2)))
$bmp2.Save($png2, [System.Drawing.Imaging.ImageFormat]::Png)
$g2.Dispose(); $bmp2.Dispose()
Write-Host "Segundo print salvo em: $png2" -ForegroundColor Green

Write-Host "`nAbra o app e confirme: tok/s, prefill, context %, RAM/VRAM e logs devem estar PREENCHIDOS."