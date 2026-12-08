#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

echo "==> Verificando toolchain..."
command -v cargo >/dev/null || { echo "Instale Rust: https://rustup.rs"; exit 1; }

# Evita um lld-link "shim" quebrado em ~/.local/bin (converte para GNU ld.lld
# e quebra o link MSVC com "undefined symbol: WinMain"). O lld-link correto
# fica em /usr/bin; cargo-xwin chama "lld-link" pelo PATH.
case "$(command -v lld-link 2>/dev/null)" in
  "$HOME/.local/bin/"*)
    echo "==> Aviso: lld-link em ~/.local/bin parece inválido; usando /usr/bin."
    PATH="/usr/bin:$PATH"
    ;;
esac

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
ROOT_DIR="$(cd .. && pwd)"

echo "==> Copiando .exe para a raiz do projeto..."
cp -f "$OUT" "$ROOT_DIR/qwen4-tray.exe"

echo ""
echo "OK: $OUT"
echo "Copiado para: $ROOT_DIR/qwen4-tray.exe"
echo "Depois é só dar 2 cliques no .exe."
