// Crewdeck Lite (2026-12-23): sin agentes no hay Chat (ni nada «con una computadora»), el almacenamiento muestra una sola barra
// y la Tienda lleva a «Apps del teléfono». En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-lite-arreglos.cjs
const { chromium } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
let fallos = 0;
const ok = (c, t) => { console.log((c ? '  bien · ' : '  MAL  · ') + t); if (!c) fallos++; };
(async () => {
  const s = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', '8851', '--listo', '--usuarios', '--monitoreo', '--telefono', '--android', '--android-apps'], { stdio: ['ignore', 'pipe', 'inherit'] });
  await new Promise((r) => { s.stdout.on('data', r); setTimeout(r, 1500); });
  const U = 'http://localhost:8851', b = await chromium.launch(), errores = [];
  const c = await b.newContext({ viewport: { width: 412, height: 900 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true });
  const p = await c.newPage(); p.on('pageerror', (e) => errores.push(e.message));
  await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
  await p.goto(U + '/#/inicio'); await p.waitForSelector('#t-discos'); await p.waitForTimeout(600);
  const barra = await p.locator('nav.abajo a[data-ruta]').evaluateAll((l) => l.map((a) => a.dataset.ruta));
  ok(!barra.includes('chat') && barra.includes('archivos'), 'barra de abajo: ' + JSON.stringify([...new Set(barra)]));
  const discos = await p.locator('#t-discos').locator('xpath=ancestor::section').locator('.disco').allInnerTexts();
  ok(discos.length === 1 && /Almacenamiento del teléfono/.test(discos[0]), 'almacenamiento: ' + JSON.stringify(discos));
  await p.locator('#t-discos').locator('xpath=ancestor::section').screenshot({ path: `${SAL}/lite-almacen.png` });
  await p.goto(U + '/#/chat'); await p.waitForTimeout(600);
  await p.waitForTimeout(300); ok(/#\/inicio$/.test(p.url()) && !/computadora/i.test(await p.locator('#contenido').innerText()), 'Chat no existe: lleva a Inicio');
  await p.screenshot({ path: `${SAL}/lite-chat.png` });
  await p.goto(U + '/#/tienda'); await p.waitForURL(/#\/equipos\/apps\//, { timeout: 5000 }).catch(() => {});
  ok(/#\/equipos\/apps\//.test(p.url()), 'Tienda lleva a: ' + p.url().replace(U, ''));
  await p.waitForTimeout(1500); await p.screenshot({ path: `${SAL}/lite-tienda.png` });
  ok(!errores.length, 'sin errores de página ' + JSON.stringify(errores));
  await b.close(); s.kill(); console.log(fallos ? `${fallos} MAL` : 'todo bien'); process.exit(fallos ? 1 : 0);
})();
