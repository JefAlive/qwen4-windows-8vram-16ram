// Teste E2E do frontend via vite dev (:5173):
//  1. nome do modelo hardcoded no topo
//  2. proxy da API (/api/*) funcionando
//  3. HMR: editar index.html -> pagina atualiza sem reload manual
import { chromium } from 'playwright';
import { readFileSync, writeFileSync } from 'node:fs';

const PAGE = 'http://127.0.0.1:5173/';
const HTML = new URL('./index.html', `file://${process.cwd()}/`);
const orig = readFileSync(HTML, 'utf8');

const browser = await chromium.launch();
const page = await browser.newPage();
await page.goto(PAGE, { waitUntil: 'networkidle' });

// 1. nome do modelo
const modelName = await page.textContent('.model-name');
console.log('model-name:', JSON.stringify(modelName));
console.assert(modelName.trim() === 'QWEN4-35B-A3B', 'FAIL: model-name errado');

// 2. API via proxy (topMeta = quant · endpoint, preenchido pelo parser de logs)
const topMeta = await page.textContent('#topMeta');
console.log('topMeta:', JSON.stringify(topMeta));
const apiStatus = await page.evaluate(() => fetch('/api/status').then(r => r.json()));
console.log('api/status via proxy:', JSON.stringify(apiStatus));

await page.screenshot({ path: '/tmp/ui-top.png', fullPage: false });
console.log('screenshot: /tmp/ui-top.png');

// 3. HMR: troca o nome no arquivo e verifica se a pagina se atualiza sozinha
writeFileSync(HTML, orig.replace('QWEN4-35B-A3B', 'QWEN4-HMR-TEST'));
await page.waitForFunction(
  () => document.querySelector('.model-name')?.textContent.trim() === 'QWEN4-HMR-TEST',
  { timeout: 5000 }
).catch(() => {});
const afterHmr = await page.textContent('.model-name');
console.log('apos edicao do arquivo (sem reload manual):', JSON.stringify(afterHmr));
console.assert(afterHmr.trim() === 'QWEN4-HMR-TEST', 'FAIL: HMR nao atualizou');

// restaura
writeFileSync(HTML, orig);
await page.waitForFunction(
  () => document.querySelector('.model-name')?.textContent.trim() === 'QWEN4-35B-A3B',
  { timeout: 5000 }
).catch(() => {});
console.log('restaurado:', JSON.stringify(await page.textContent('.model-name')));

await browser.close();
console.log('OK');