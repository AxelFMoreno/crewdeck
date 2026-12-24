// Capturas del encargo 34 (E4): Ajustes > Telegram.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-telegram.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const TOKEN = '123456789:AAFh3kZx_abcdefghijklmnopqrstuvwxyz12'; // el de pruebas/telegram-falso.py
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const ss = await Promise.all([falsa(8925, ['--listo', '--usuarios']), falsa(8926, ['--listo', '--usuarios', '--telegram-vinculado'])]);
  const b = await chromium.launch(), errores = [], U = 'http://localhost:8925', V = 'http://localhost:8926';
  const nueva = async (u, opc) => { const c = await b.newContext(opc), p = await c.newPage(); p.on('pageerror', (e) => errores.push(e.message)); await p.request.post(u + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } }); await p.goto(u + '/#/ajustes/telegram'); await p.waitForSelector('#tg-chip .chip'); return [c, p]; };
  const foto = async (p, n, t = 500) => { await p.waitForTimeout(t); const d = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (d > 0) errores.push(`${n}: se sale ${d}px`); await p.screenshot({ path: `${SAL}/${n}.png` }); };
  const PC = { viewport: { width: 1280, height: 800 } }, MOVIL = devices['Pixel 7'];
  let [c, p] = await nueva(U, PC);
  await foto(p, '210-telegram-pasos-pc', 900);
  const [c2, q] = await nueva(U, MOVIL); await foto(q, '211-telegram-pasos-movil', 900); await c2.close();
  await p.fill('#f-telegram [name=token]', TOKEN); await p.fill('#f-telegram [name=mi_contrasena]', 'prueba1234'); await p.click('#f-telegram [type=submit]');
  await p.click('[data-tg=codigo]'); await p.waitForSelector('.tg-codigo code'); await foto(p, '212-telegram-codigo-pc', 4500);
  const [c3, r] = await nueva(U, MOVIL); await r.click('[data-tg=codigo]'); await r.waitForSelector('.tg-codigo code'); await foto(r, '213-telegram-codigo-movil');
  await r.request.post(U + '/api/_prueba/telegram', { data: { texto: await r.textContent('.tg-codigo code') } });
  await r.waitForSelector('[data-tg=pin]'); await foto(r, '214-telegram-sin-pin-movil', 3500); await c3.close(); await c.close();
  [c, p] = await nueva(V, PC); await foto(p, '215-telegram-vinculado-pc', 900);
  await p.click('[data-tg=pin]'); await foto(p, '216-telegram-pin-pc'); await c.close();
  [c, p] = await nueva(V, { ...MOVIL, colorScheme: 'light' }); await foto(p, '217-telegram-vinculado-movil', 900); await c.close();
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); ss.forEach((s) => s.kill());
})().catch((e) => { console.error(e); process.exit(1); });
