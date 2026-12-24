// Capturas de Crewdeck Lite (L2): la web cuando el servidor es un teléfono.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-lite.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), '--listo', '--usuarios', ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const s = await falsa(8982, ['--telefono']), u = 'http://localhost:8982';
  const b = await chromium.launch(), errores = [], PC = { viewport: { width: 1280, height: 800 } }, MOVIL = devices['Pixel 7'];
  const foto = async (opc, n, ruta, sel, hacer) => {
    const c = await b.newContext(opc), p = await c.newPage();
    p.on('pageerror', (e) => errores.push(n + ': ' + e.message));
    await p.request.post(u + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    await p.goto(u + '/#/' + ruta); await p.waitForSelector(sel);
    if (opc.colorScheme === 'light') await p.evaluate(() => { document.documentElement.dataset.tema = 'claro'; }); // el tema lo manda la cuenta
    await p.waitForTimeout(700);
    if (hacer) { await hacer(p); await p.waitForTimeout(400); }
    const d = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (d > 0) errores.push(`${n}: se sale ${d}px`);
    await p.screenshot({ path: `${SAL}/${n}.png` }); await c.close();
  };
  const mas = async (p) => {
    await p.click('#btn-mas');
    await p.evaluate(() => [...document.querySelectorAll('.flota-mas .grupo')].find((x) => /computadora/.test(x.textContent)).scrollIntoView({ block: 'start' }));
  };
  await Promise.all([
    foto(PC, '297-lite-inicio-pc', 'inicio', '.disco'),
    foto(MOVIL, '298-lite-inicio-movil', 'inicio', '.disco'),
    foto(MOVIL, '299-lite-mas-movil', 'inicio', '.disco', mas),
  ]);
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill();
})().catch((e) => { console.error(e); process.exit(1); });
