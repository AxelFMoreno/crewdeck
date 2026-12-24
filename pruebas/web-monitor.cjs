// Capturas de la vista de monitor con el diseño de la app Rack (tablet de 1280×800): Inicio, Equipos, ficha de un
// equipo, Avisos, reloj de noche, teléfono en vertical y sin permiso.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-monitor.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const s = await falsa(8838, ['--listo', '--monitoreo', '--android']);
  const b = await chromium.launch(), errores = [];
  const U = 'http://localhost:8838';
  const nueva = async (opc, hora) => {
    const c = await b.newContext(opc), p = await c.newPage();
    p.on('pageerror', (e) => errores.push(e.message));
    if (hora) await p.clock.setFixedTime(new Date(hora));
    return [c, p];
  };
  const tab = { viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 };
  let [c, p] = await nueva(tab, '2026-12-23T16:42:00');
  await p.goto(U + '/api/monitor/entrar?c=prueba-monitor'); await p.waitForSelector('.vm-eq'); await p.waitForTimeout(700);
  await p.screenshot({ path: `${SAL}/160-monitor-inicio.png` });
  await p.click('[data-vm-ir="equipos"]'); await p.waitForSelector('.vm-fila[data-vm-eq]'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/161-monitor-equipos.png` });
  await p.click('.vm-fila[data-vm-eq]'); await p.waitForSelector('.vm-ficha'); await p.waitForTimeout(900);
  await p.screenshot({ path: `${SAL}/162-monitor-ficha.png` });
  await p.click('[data-vm-ir="avisos"]'); await p.waitForSelector('#vm-avisos'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/163-monitor-avisos.png` });
  await p.click('[data-vm-ir="inicio"]'); await p.click('#vm-noche'); await p.waitForSelector('#vm-dormido:not([hidden])'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/164-monitor-noche.png` });
  await p.click('#vm-dormido'); await p.waitForSelector('#vm-dormido', { state: 'hidden' });
  await p.setViewportSize({ width: 800, height: 1280 }); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/165-monitor-tablet-vertical.png` });
  await c.close();
  [c, p] = await nueva({ ...devices['Pixel 7'] }, '2026-12-23T16:42:00');
  await p.goto(U + '/api/monitor/entrar?c=prueba-monitor'); await p.waitForSelector('.vm-eq'); await p.waitForTimeout(700);
  await p.screenshot({ path: `${SAL}/166-monitor-movil.png` });
  await c.close();
  [c, p] = await nueva(tab);
  await p.goto(U + '/?v=monitor'); await p.waitForSelector('.vm-mensaje'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/167-monitor-sin-permiso.png` });
  await c.close();
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill();
})().catch((e) => { console.error(e); process.exit(1); });
