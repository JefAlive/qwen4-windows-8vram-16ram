#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

echo "==> Verificando toolchain..."
command -v cargo >/dev/null || { echo "Instale Rust: https://rustup.rs"; exit 1; }

if ! cargo xwin --version >/dev/null 2>&1; then
  echo "==> cargo-xwin não encontrado. Instale com:"
  echo "    cargo install cargo-xwin"
  exit 1
fi

TARGET="x86_64-pc-windows-msvc"
if ! rustup target list --installed | grep -q "$TARGET"; then
  echo "==> Adicionando target $TARGET..."
  rustup target add "$TARGET"
fi

echo "==> Compilando (release, Windows MSVC via cargo-xwin)..."
# CARGO_BUILD_JOBS=1 evita OOM em WSL com pouca RAM; aumente se quiser
CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}" cargo xwin build --release --target "$TARGET"

OUT="target/$TARGET/release/qwen4-tray.exe"
echo ""
echo "OK: $OUT"
echo "Copie o .exe (e opcionalmente qwen4-tray.toml) para a pasta do projeto no Windows:"
echo "  C:\\Users\\T-GAMER\\Qwen4\\qwen4-tray.exe"
echo "Depois é só dar 2 cliques no .exe."
