// Capturas 218–219: copias de otra receta u otro Crewdeck en la ficha de un respaldo.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-copias-ajenas.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web', U = 'http://localhost:8818';
(async () => {
  const s = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', '8818', '--listo', '--usuarios', '--respaldos', '--respaldos-ajenas'], { stdio: ['ignore', 'pipe', 'inherit'] });
  await new Promise((ok) => { s.stdout.once('data', ok); setTimeout(ok, 1500); });
  const b = await chromium.launch(), errores = [];
  for (const [n, opc] of [['218-respaldo-ajenas-pc', { viewport: { width: 1280, height: 900 } }], ['219-respaldo-ajenas-movil', devices['Pixel 7']]]) {
    const c = await b.newContext(opc), p = await c.newPage();
    p.on('pageerror', (e) => errores.push(e.message));
    await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    await p.goto(U + '/#/respaldos/receta/1'); await p.waitForSelector('#bk-copias .bk-ajena');
    await p.evaluate(() => document.querySelector('.bk-ajenas').scrollIntoView({ block: 'center' }));
    await p.waitForTimeout(400);
    const d = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth);
    if (d > 0) errores.push(`${n}: se sale ${d}px`);
    await p.screenshot({ path: `${SAL}/${n}.png` });
    await c.close();
  }
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill();
})().catch((e) => { console.error(e); process.exit(1); });
