// Capturas de «Instalar Docker» en otro equipo (DISENO §5.35) con la API falsa: el formulario (variantes y aviso),
// la cuenta sin sudo (aviso del agente de equipo) y la orden para hacerlo allí; también en el teléfono.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-docker-equipos.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const s = await falsa(8835, ['--listo', '--usuarios', '--monitoreo', '--equipo-sin-docker']);
  const b = await chromium.launch(), errores = [];
  const U = 'http://localhost:8835';
  const nueva = async (opc) => { const c = await b.newContext(opc), p = await c.newPage(); p.on('pageerror', (e) => errores.push(e.message)); await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } }); return [c, p]; };
  try {
    const [c, p] = await nueva({ viewport: { width: 1280, height: 1000 } });
    const pc = (await (await p.request.get(U + '/api/equipos')).json()).equipos.find((x) => x.nombre === 'pc-taller').id;
    await p.goto(U + `/#/monitoreo/equipo/${pc}`); await p.waitForSelector('#mo-docker [data-idk=abrir]');
    await p.locator('#mo-docker').scrollIntoViewIfNeeded();
    await p.screenshot({ path: `${SAL}/d1-sin-docker.png` });
    await p.click('#mo-docker [data-idk=abrir]'); await p.waitForSelector('#mo-docker [data-idk-f]');
    await p.locator('#mo-docker').scrollIntoViewIfNeeded();
    await p.screenshot({ path: `${SAL}/d2-instalar-docker.png` });
    await p.fill('#mo-docker [name=contrasena]', 'sinsudo'); await p.click('#mo-docker [data-idk-f] [type=submit]');
    await p.waitForSelector('#mo-docker [data-idk-ag]');
    await p.locator('#mo-docker').scrollIntoViewIfNeeded();
    await p.screenshot({ path: `${SAL}/d3-sin-sudo-agente.png` });
    await p.click('#mo-docker [data-idk=orden]'); await p.waitForSelector('#mo-docker .eq-copiable');
    await p.screenshot({ path: `${SAL}/d4-orden-agente.png` });
    await c.close();
    const [c2, m] = await nueva({ ...devices['Pixel 7'] });
    await m.goto(U + `/#/monitoreo/equipo/${pc}`); await m.waitForSelector('#mo-docker [data-idk=abrir]');
    await m.click('#mo-docker [data-idk=abrir]'); await m.waitForSelector('#mo-docker [data-idk-f]');
    await m.locator('#mo-docker [data-idk-f]').scrollIntoViewIfNeeded();
    await m.screenshot({ path: `${SAL}/d5-movil.png` });
    await c2.close();
  } finally {
    console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores de la página');
    await b.close(); s.kill();
  }
})();
