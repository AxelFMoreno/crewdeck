// Capturas de Equipos y terminal del servidor (S4a) con la API falsa. En la caja: NODE_PATH=$(npm root -g) node pruebas/web-equipos.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SAL || '/salida/crewdeck-web';
const falsa = (puerto, extra, env) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { env: { ...process.env, ...env }, stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const s1 = await falsa(8790, ['--listo']), s2 = await falsa(8791, [], { CODIGO: 'ABC123' });
  const b = await chromium.launch(), errores = [];
  const U = 'http://localhost:8790';
  const nueva = async (opc) => { const c = await b.newContext(opc), p = await c.newPage(); p.on('pageerror', (e) => errores.push(e.message)); await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } }); return [c, p]; };
  // PC
  let [c, p] = await nueva({ viewport: { width: 1280, height: 860 } });
  await p.goto(U + '/#/equipos'); await p.waitForTimeout(1500);
  await p.screenshot({ path: `${SAL}/40-equipos-pc.png`, fullPage: true });
  await p.click('[data-eq=nuevo]');
  await p.fill('#eq-nuevo [name=nombre]', 'Raspberry'); await p.fill('#eq-nuevo [name=host]', 'solollave.local');
  await p.fill('#eq-nuevo [name=usuario]', 'pi'); await p.fill('#eq-nuevo [name=contrasena]', 'x');
  await p.click('#eq-nuevo [type=submit]'); await p.waitForSelector('#eq-nuevo [data-eq-f=sin]'); await p.waitForTimeout(400);
  await p.locator('#eq-nuevo').screenshot({ path: `${SAL}/41-equipos-llave-pc.png` });
  await p.click('#eq-nuevo [data-eq-f=sin]'); await p.waitForTimeout(1500);
  await p.fill('.eq-este [name=contrasena]', 'buena'); await p.click('.eq-este [type=submit]'); await p.waitForTimeout(1800);
  await p.locator('.eq-equipo').first().locator('[data-eq=probar]').click(); await p.waitForTimeout(900);
  await p.locator('.eq-equipo').nth(1).locator('[data-eq=quitar]').click(); await p.waitForTimeout(200);
  await p.screenshot({ path: `${SAL}/42-equipos-lista-pc.png`, fullPage: true });
  await p.goto(U + '/#/terminal'); await p.waitForTimeout(1500);
  const cod = p.locator('.tp-panel:not([hidden]) [data-tm-form=pase] [name=codigo]');
  if (await cod.count()) await cod.fill('123456'); else await p.fill('.tp-panel:not([hidden]) [data-tm-form=pase] [name=contrasena]', 'prueba1234');
  await p.click('.tp-panel:not([hidden]) [data-tm-form=pase] [type=submit]'); await p.waitForTimeout(2500);
  await p.keyboard.type('whoami\r'); await p.waitForTimeout(800);
  await p.screenshot({ path: `${SAL}/43-terminal-pestanas-pc.png` });
  await c.close();
  // Móvil
  [c, p] = await nueva(devices['Pixel 7']);
  await p.goto(U + '/#/equipos'); await p.waitForTimeout(1500);
  await p.screenshot({ path: `${SAL}/44-equipos-movil.png`, fullPage: true });
  await p.goto(U + '/#/terminal'); await p.waitForTimeout(1500);
  await p.screenshot({ path: `${SAL}/45-terminal-movil.png` });
  await c.close();
  // Asistente, paso 4
  [c, p] = await nueva({ viewport: { width: 1280, height: 860 } });
  await p.goto('http://localhost:8791/'); await p.waitForSelector('#a-codigo');
  await p.fill('#a-codigo', 'ABC123'); await p.click('#asis button[type=submit]');
  await p.waitForSelector('#a-usuario'); await p.fill('#a-usuario', 'lucas'); await p.fill('#a-contrasena', 'frase larga'); await p.fill('#a-repetir', 'frase larga');
  await p.click('#asis button[type=submit]'); await p.waitForSelector('input[name=modo]'); await p.click('#asis button[type=submit]');
  await p.waitForSelector('#asis-eq form'); await p.click('#asis-eq [type=submit]'); await p.waitForSelector('#asis-eq [data-eq-f=sin]'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/46-asistente-terminal-pc.png`, fullPage: true });
  await c.close();
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s1.kill(); s2.kill();
})().catch((e) => { console.error('FALLO', e.message); process.exit(1); });
