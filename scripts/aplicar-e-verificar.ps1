# Troca o exe e roda a verificacao visual (print da janela + logs).
# Uso: powershell -ExecutionPolicy Bypass -File scripts\aplicar-e-verificar.ps1
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

# 1. Encerra instancia antiga
Stop-Process -Name "qwen4-tray" -Force -ErrorAction SilentlyContinue
Start-Sleep -Seconds 2

# 2. Troca o exe
if (Test-Path "qwen4-tray-new.exe") {
    Remove-Item "qwen4-tray.exe" -Force -ErrorAction SilentlyContinue
    Rename-Item "qwen4-tray-new.exe" "qwen4-tray.exe"
    Write-Host "Exe atualizado." -ForegroundColor Green
} else {
    Write-Host "Atencao: qwen4-tray-new.exe nao encontrado; usando o exe atual." -ForegroundColor Yellow
}

# 3. Limpa o log para a captura ficar limpa
Remove-Item "qwen4-tray.log" -Force -ErrorAction SilentlyContinue

# 4. Roda a verificacao (abre o app, tira 2 prints: ~4 s e ~14 s)
& powershell -ExecutionPolicy Bypass -File "scripts\verificar-ui.ps1"