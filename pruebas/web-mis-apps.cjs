// Capturas del encargo 40 (fase 5): Mis apps (menú, ventana, Ajustes, Fijar) y avisos emergentes.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-mis-apps.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const s = await falsa(8914, ['--listo', '--usuarios', '--accesos', '--avisos']);
  const b = await chromium.launch(), errores = [], U = 'http://localhost:8914';
  const nueva = async (opc) => { const c = await b.newContext(opc), p = await c.newPage(); p.on('pageerror', (e) => errores.push(e.message)); await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } }); return [c, p]; };
  const foto = async (p, n, t = 350) => { await p.waitForTimeout(t); const d = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (d > 0) errores.push(`${n}: se sale ${d}px`); await p.screenshot({ path: `${SAL}/${n}.png` }); };
  const ir = (p, k) => p.goto(`${U}/#/${k}`);
  const manda = (p, d) => p.request.post(U + '/api/_prueba/aviso', { data: { sala: 1, sala_nombre: 'General', agente: 'Claude', ...d } });
  const pide = (p, x) => p.request.post(U + '/api/salas/2/mensajes', { data: { texto: '!ssh ' + x } });
  const ventana = async (p) => { await ir(p, 'app/1'); await p.frameLocator('.ma-lienzo iframe').locator('header').waitFor(); await p.waitForSelector('.ma-lienzo .esqueleto', { state: 'detached' }); };
  const avisos = async (p) => {
    await ir(p, 'docker'); await p.waitForSelector('[data-dk-fijar]');
    await pide(p, 'nas-casa | Ver los discos y su espacio | lsblk | df -h'); await p.waitForSelector('.av-aprobacion', { timeout: 15000 });
    await manda(p, { tipo: 'respuesta', texto: 'Ya quedó la copia de Mooi: 2,4 GB en 3 minutos, sin errores.' });
    await p.waitForSelector('.av-respuesta');
  };
  let [c, p] = await nueva({ viewport: { width: 1280, height: 900 } });
  await ir(p, 'docker'); await p.waitForSelector('#nav-apps [data-app]'); await ventana(p); await foto(p, '199-app-ventana-pc');
  await p.click('#plegar'); await p.hover('#nav-apps [data-app="2"]'); await p.waitForTimeout(300); await foto(p, '200-menu-plegado-pc'); await p.click('#plegar');
  await ir(p, 'ajustes/apps'); await p.waitForSelector('.ma-lista li'); await foto(p, '201-ajustes-apps-pc', 800);
  await p.click('[data-ma=nueva]'); await p.waitForSelector('.ma-form'); await foto(p, '202-anadir-app-pc'); await p.keyboard.press('Escape');
  await ir(p, 'docker'); await p.waitForSelector('[data-dk-fijar]'); await p.locator('[data-dk-fijar]:not([disabled])').first().click(); await p.waitForSelector('.ma-form'); await foto(p, '203-fijar-docker-pc'); await p.keyboard.press('Escape');
  await avisos(p); await foto(p, '204-avisos-pc');
  await p.waitForTimeout(600); await p.click('.av-aprobacion [data-av=rechazar]'); await p.waitForSelector('.av-aprobacion', { state: 'detached' });
  await ir(p, 'ajustes/avisos'); await p.waitForSelector('.av-tipos'); await foto(p, '205-ajustes-avisos-pc', 800); await c.close();
  [c, p] = await nueva(devices['Pixel 7']);
  await ir(p, 'docker'); await p.waitForSelector('[data-dk-fijar]'); await ventana(p); await foto(p, '206-app-ventana-movil');
  await p.click('[data-ma-volver]'); await p.click('.abajo button'); await foto(p, '207-mas-apps-movil'); await p.keyboard.press('Escape');
  await ir(p, 'ajustes/apps'); await p.waitForSelector('.ma-lista li'); await foto(p, '208-ajustes-apps-movil', 800);
  await avisos(p); await foto(p, '209-avisos-movil'); await c.close();
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill();
})().catch((e) => { console.error(e); process.exit(1); });
