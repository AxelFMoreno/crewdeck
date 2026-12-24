// Capturas de «Carpetas y SMB» (S4c) con la API falsa. En la caja: NODE_PATH=$(npm root -g) node pruebas/web-compartir.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const fs = require('fs');
const SAL = process.env.SALIDA || process.env.SAL || '/salida/crewdeck-web';
fs.mkdirSync(SAL, { recursive: true });
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const s1 = await falsa(8790, ['--listo']);
  const s2 = await falsa(8791, ['--listo', '--sin-ayudante']);
  const b = await chromium.launch(), errores = [];
  const nueva = async (U, opc) => {
    const c = await b.newContext(opc), p = await c.newPage();
    p.on('pageerror', (e) => errores.push(e.message));
    p.on('console', (m) => { if (m.type() === 'error' && !/403|404|409|503/.test(m.text())) errores.push('consola: ' + m.text()); });
    p.on('dialog', (d) => d.accept());
    await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    return [c, p];
  };
  const U = 'http://localhost:8790';
  // PC: estado inicial (apagado, carpeta con el disco sin montar)
  let [c, p] = await nueva(U, { viewport: { width: 1280, height: 900 } });
  await p.goto(U + '/#/compartir'); await p.waitForSelector('.sm-c'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/61-compartir-pc.png`, fullPage: true });
  // Usuario nuevo
  await p.click('[data-sm=nuevo-u]');
  await p.fill('#sm-nuevo-u [name=nombre]', 'ana');
  await p.fill('#sm-nuevo-u [name=contrasena]', 'una clave larga');
  await p.fill('#sm-nuevo-u [name=repetir]', 'otra');
  await p.click('#sm-nuevo-u [type=submit]'); await p.waitForTimeout(200);
  await p.locator('.sm-usuarios').screenshot({ path: `${SAL}/62-compartir-usuario-nuevo-pc.png` });
  await p.fill('#sm-nuevo-u [name=repetir]', 'una clave larga');
  await p.click('#sm-nuevo-u [type=submit]'); await p.waitForSelector('[data-sm-u="ana"]');
  // Diálogo de compartir
  await p.click('[data-sm=nueva]'); await p.waitForSelector('.sm-capa .ar-mv-c');
  await p.locator('.sm-capa .ar-mv-c', { hasText: 'Fotos' }).click(); await p.waitForTimeout(300);
  await p.locator('.sm-capa [name=us][value=ana]').check();
  await p.waitForTimeout(200);
  await p.screenshot({ path: `${SAL}/63-compartir-dialogo-pc.png` });
  await p.click('.sm-capa [type=submit]'); await p.waitForSelector('.sm-c:has-text("Fotos")'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/64-compartir-encendido-pc.png`, fullPage: true });
  await c.close();
  // Móvil
  [c, p] = await nueva(U, { ...devices['Pixel 7'] });
  await p.goto(U + '/#/compartir'); await p.waitForSelector('.sm-c'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/65-compartir-movil.png`, fullPage: true });
  await p.click('[data-sm=nueva]'); await p.waitForSelector('.sm-capa .ar-mv-c'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/66-compartir-dialogo-movil.png` });
  await c.close();
  // Sin el ayudante
  const U2 = 'http://localhost:8791';
  [c, p] = await nueva(U2, { viewport: { width: 1280, height: 700 } });
  await p.goto(U2 + '/#/compartir'); await p.waitForSelector('.sm-estado'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/67-compartir-sin-ayudante-pc.png` });
  await c.close();
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s1.kill(); s2.kill();
})().catch((e) => { console.error('FALLO', e.message); process.exit(1); });
