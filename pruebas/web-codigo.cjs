// Capturas de «Desde GitHub o Forgejo» (DISENO §5.34) con la API falsa: el enlace, el informe de un repo sin licencia
// y con avisos, y los permisos delicados; también en el teléfono.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-codigo.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const s = await falsa(8836, ['--listo', '--tienda']);
  const b = await chromium.launch(), errores = [];
  const U = 'http://localhost:8836';
  const nueva = async (opc) => { const c = await b.newContext(opc), p = await c.newPage(); p.on('pageerror', (e) => errores.push(e.message)); await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } }); return [c, p]; };
  try {
    const [c, p] = await nueva({ viewport: { width: 1280, height: 1100 } });
    await p.goto(U + '/#/tienda'); await p.waitForSelector('a[href="#/tienda/codigo"]');
    await p.screenshot({ path: `${SAL}/c0-tienda-boton.png`, clip: { x: 0, y: 0, width: 1280, height: 260 } });
    await p.click('a[href="#/tienda/codigo"]'); await p.waitForSelector('[data-td-cod] [name=url]');
    await p.fill('[data-td-cod] [name=url]', 'https://github.com/dueno/app-sin-licencia');
    await p.screenshot({ path: `${SAL}/c1-enlace.png` });
    await p.click('[data-td-cod] [type=submit]'); await p.waitForSelector('[data-td-cod-i]');
    await p.locator('.td-cod-inf').scrollIntoViewIfNeeded();
    await p.screenshot({ path: `${SAL}/c2-informe.png`, fullPage: true });
    await p.check('[name=acepto_licencia]'); await p.check('[name=acepto_alto]');
    const y = await p.inputValue('[name=compose]');
    await p.fill('[name=compose]', y.replace('restart:', 'privileged: true\n    restart:'));
    await p.click('[data-td-cod-i] [type=submit]'); await p.waitForSelector('[name=acepto_riesgos]');
    await p.locator('.td-cod-riesgos').scrollIntoViewIfNeeded();
    await p.screenshot({ path: `${SAL}/c3-riesgos.png` });
    // «Instalar en…» (§5.35): el diálogo de la tienda con otro equipo elegido.
    await p.goto(U + '/#/tienda/app/1/Dashy');
    await p.waitForSelector('[data-td=instalar]'); await p.click('[data-td=instalar]');
    await p.waitForSelector('.td-capa .td-donde:not([hidden])');
    await p.check('.td-capa [name=donde][value="1"]');
    await p.waitForFunction(() => /portero/.test((document.querySelector('.td-capa .td-donde-nota') || {}).textContent || ''));
    await p.locator('.td-capa .td-dlg, .td-capa').first().screenshot({ path: `${SAL}/c5-instalar-en.png` });
    await c.close();
    const [c2, m] = await nueva({ ...devices['Pixel 7'] });
    await m.goto(U + '/#/tienda/codigo'); await m.waitForSelector('[data-td-cod] [name=url]');
    await m.fill('[data-td-cod] [name=url]', 'https://github.com/dueno/app-sin-licencia');
    await m.click('[data-td-cod] [type=submit]'); await m.waitForSelector('[data-td-cod-i]');
    await m.locator('.td-cod-inf').scrollIntoViewIfNeeded();
    await m.screenshot({ path: `${SAL}/c4-movil.png` });
    // Versiones de las apps desde su código (§5.34, fase 2): la lista y «qué cambió».
    await m.goto(U + '/#/tienda/codigo'); await m.waitForSelector('[data-td-ca-p="whoami"]');
    await m.click('[data-td-ca-p="whoami"] [data-td-ca=revisar]'); await m.waitForSelector('[data-td-ca-act]');
    await m.locator('.td-cod-apps').screenshot({ path: `${SAL}/c7-versiones-movil.png` });
    await c2.close();
    const [c3, p3] = await nueva({ viewport: { width: 1280, height: 1100 } });
    await p3.goto(U + '/#/tienda/codigo'); await p3.waitForSelector('[data-td-ca-p="whoami"]');
    await p3.click('[data-td-ca-p="whoami"] [data-td-ca=revisar]'); await p3.waitForSelector('[data-td-ca-act]');
    await p3.locator('.td-ca-diff summary').first().click();
    await p3.locator('.td-cod-apps').screenshot({ path: `${SAL}/c6-versiones.png` });
    await c3.close();
  } finally {
    console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores de la página');
    await b.close(); s.kill();
  }
})();
