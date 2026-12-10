// Dev server do frontend com HMR. O backend Rust (qwen4-tray.exe) serve a
// API em http://127.0.0.1:8082 — em WSL2 o localhost é forwardado para o
// Windows, então o proxy abaixo funciona sem configurar nada extra.
//
// Fluxo de dev:
//   1. rodar o backend (qwen4-tray.exe) — API em :8082
//   2. npm run dev  — UI em http://localhost:5173 com hot reload
//
// O agente edita index.html e o browser atualiza sozinho (HMR), sem rebuild
// do Rust. O build de produção (npm run build) gera dist/ que pode ser
// embutido no .exe via include_str! quando quiser distribuir.
export default {
  server: {
    host: '0.0.0.0',
    port: 5173,
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:8082',
        changeOrigin: true,
      },
    },
  },
  build: {
    outDir: 'dist',
  },
};