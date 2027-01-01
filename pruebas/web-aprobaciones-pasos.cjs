// Comandos partidos en pasos en la tarjeta de aprobación (idea de WaveMascot, ene-2027).
// En la caja: NODE_PATH=$(npm root -g) node crewdeck/pruebas/web-aprobaciones-pasos.cjs
const { chromium } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
(async () => {
  let fallos = 0;
  const ok = (c, t) => { if (!c) fallos++; console.log((c ? '  bien · ' : '  MAL  · ') + t); };
  const s = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', '8834', '--listo', '--usuarios'], { stdio: 'ignore' });
  await new Promise((r) => setTimeout(r, 1500));
  const b = await chromium.launch(), errores = [];
  const c = await b.newContext({ viewport: { width: 1280, height: 900 } }), p = await c.newPage();
  p.on('pageerror', (e) => errores.push(e.message));
  try {
    await p.request.post('http://localhost:8834/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    await p.goto('http://localhost:8834/#/chat/2'); await p.waitForSelector('#ch-texto'); await p.waitForTimeout(800);
    await p.fill('#ch-texto', '!ssh nas-casa | Poner jq y mirar Docker | sudo apt-get update && sudo apt-get install -y jq; systemctl status docker && journalctl -u docker -n 20');
    await p.click('#ch-enviar');
    await p.waitForSelector('#ch-hilo .ap .ap-varios', { timeout: 15000 });
    const t = p.locator('#ch-hilo .ap').last();
    ok(await t.locator('.ap-p').count() === 4, 'cuatro pasos en renglones');
    ok((await t.locator('.ap-op').allTextContents()).join(' ') === '&& ; &&', 'con sus operadores');
    ok(/Programas: apt-get systemctl journalctl/.test(await t.locator('.ap-progs').textContent()), 'lista de programas sin repetir y sin sudo');
    await t.screenshot({ path: `${SAL}/93-aprob-pasos.png` });
  } catch (e) { fallos++; console.log('  MAL  · ' + e.message.split('\n')[0]); }
  ok(!errores.length, 'sin errores de JavaScript ' + errores.join(' | '));
  await b.close(); s.kill();
  console.log(fallos ? `${fallos} fallos` : 'TODO BIEN');
  process.exit(fallos ? 1 : 0);
})();
