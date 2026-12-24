// Capturas de Monitoreo (M1–M7) con la API falsa: tarjetas, ficha con gráficas, avisos, reglas, UPS, agente, móvil.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-monitoreo.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const s = await falsa(8836, ['--listo', '--usuarios', '--monitoreo', '--telegram-vinculado']);
  const b = await chromium.launch(), errores = [];
  const nueva = async (U, opc, usuario = 'admin') => { const c = await b.newContext(opc), p = await c.newPage(); p.on('pageerror', (e) => errores.push(e.message)); p.on('dialog', (d) => d.accept()); await p.request.post(U + '/api/sesion', { data: { usuario, contrasena: 'prueba1234' } }); return [c, p]; };
  const U = 'http://localhost:8836';
  let [c, p] = await nueva(U, { viewport: { width: 1280, height: 900 } });
  await p.goto(U + '/#/monitoreo'); await p.waitForSelector('.mo-eq'); await p.waitForTimeout(600);
  await p.screenshot({ path: `${SAL}/130-monitoreo-equipos-pc.png`, fullPage: true });
  const i5 = await p.$$eval('.mo-eq', (l) => (l.find((x) => /i5-apps/.test(x.textContent)) || {}).dataset.moId);
  await p.goto(U + '/#/monitoreo/equipo/' + i5); await p.waitForSelector('#mo-graficas svg'); await p.waitForTimeout(600);
  const g = p.locator('#mo-graficas svg').first(), bb = await g.boundingBox();
  await p.mouse.move(bb.x + bb.width * 0.7, bb.y + bb.height / 2); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/131-monitoreo-ficha-pc.png`, fullPage: true });
  await p.goto(U + '/#/monitoreo/avisos'); await p.waitForSelector('.mo-aviso'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/132-monitoreo-avisos-pc.png`, fullPage: true });
  await p.goto(U + '/#/monitoreo/reglas'); await p.waitForSelector('.mo-regla'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/133-monitoreo-reglas-pc.png`, fullPage: true });
  await p.goto(U + '/#/monitoreo/ups'); await p.waitForSelector('#mo-cuerpo .tarjeta'); await p.waitForTimeout(600);
  await p.screenshot({ path: `${SAL}/134-monitoreo-ups-pc.png`, fullPage: true });
  await p.goto(U + '/#/equipos'); await p.waitForSelector('[data-eq-ag]'); await p.waitForTimeout(500);
  await p.click('[data-eq="nuevo"]'); await p.click('text=Con el agente de equipo');
  await p.fill('[name=nombre_ag]', 'portatil'); await p.click('[data-eq-ag-manual]');  // «Prefiero pegar una orden yo» (el envío ahora instala por SSH)
  await p.waitForSelector('.eq-ag-orden [data-eq-ag-copiar]'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/135-equipos-agente-pc.png`, fullPage: true });
  await c.close();
  [c, p] = await nueva(U, devices['Pixel 7']);
  await p.goto(U + '/#/monitoreo'); await p.waitForSelector('.mo-eq'); await p.waitForTimeout(600);
  await p.screenshot({ path: `${SAL}/136-monitoreo-movil.png` });
  await p.goto(U + '/#/monitoreo/equipo/' + i5); await p.waitForSelector('#mo-graficas svg'); await p.waitForTimeout(600);
  await p.screenshot({ path: `${SAL}/137-monitoreo-ficha-movil.png` });
  await c.close();
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill();
})().catch((e) => { console.error(e); process.exit(1); });
