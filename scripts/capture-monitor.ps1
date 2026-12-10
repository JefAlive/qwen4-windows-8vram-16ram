$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $root "qwen4-tray.exe"
$log = Join-Path $root "qwen4-tray.log"
$out = Join-Path $root "monitor-screenshot.png"

Start-Process -FilePath $exe -ArgumentList "--monitor", $log

Start-Sleep -Seconds 5

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

# Localiza a janela do monitor
$proc = Get-Process -Name "qwen4-tray" -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle -like "*Monitor*" }
if (-not $proc) { $proc = Get-Process -Name "qwen4-tray" -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1 }
if (-not $proc) { Write-Host "Janela nao encontrada"; exit 1 }

$hwnd = $proc.MainWindowHandle

Add-Type @"
using System;
using System.Runtime.InteropServices;
public class Win {
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT r);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    public struct RECT { public int L, T, R, B; }
}
"@

$h = [Win]::GetForegroundWindow()
[Win]::SetForegroundWindow($hwnd) | Out-Null
Start-Sleep -Milliseconds 400

$rect = New-Object Win+RECT
[Win]::GetWindowRect($hwnd, [ref]$rect) | Out-Null
$w = $rect.R - $rect.L
$ht = $rect.B - $rect.T

$bmp = New-Object System.Drawing.Bitmap $w, $ht
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($rect.L, $rect.T, 0, 0, (New-Object System.Drawing.Size $w, $ht))
$g.Dispose()
$bmp.Save($out, [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()
Write-Host "OK: $out ($w x $ht)"