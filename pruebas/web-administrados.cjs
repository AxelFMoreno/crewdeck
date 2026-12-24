// Capturas del encargo 39 (fase 5): encontrados en tu red, vincular, órdenes del agente y Ajustes > Desinstalar.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-administrados.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const s = await falsa(8891, ['--listo', '--usuarios', '--encontrados', '--monitoreo']), s2 = await falsa(8892, ['--listo']);
  const b = await chromium.launch(), errores = [];
  const nueva = async (U, opc) => { const c = await b.newContext(opc), p = await c.newPage(); p.on('pageerror', (e) => errores.push(e.message)); p.on('dialog', (d) => d.accept()); await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } }); return [c, p]; };
  const U = 'http://localhost:8891', U2 = 'http://localhost:8892', pc = { viewport: { width: 1280, height: 900 } };
  const foto = async (p, n, t = 350) => { await p.waitForTimeout(t); const d = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (d > 0) errores.push(`${n}: se sale ${d}px`); await p.screenshot({ path: `${SAL}/${n}.png` }); };
  const abrir = async (p, u) => { await p.goto(u + '/#/equipos'); await p.click('[data-eq=nuevo]'); await p.waitForSelector('.eq-en .eq-espera'); };
  const desinst = async (p, u) => { await p.goto(u + '/#/ajustes'); await p.waitForSelector('#aj-des'); await p.waitForTimeout(700); await p.locator('[data-aj-des]').scrollIntoViewIfNeeded(); };
  const listos = (p) => p.waitForSelector('[data-eq-en=vincular]');
  let [c, p] = await nueva(U2, pc);
  await abrir(p, U2); await p.waitForSelector('.eq-en-nada'); await foto(p, '189-encontrados-ninguno-pc'); await c.close();
  [c, p] = await nueva(U, pc);
  await abrir(p, U); await foto(p, '190-encontrados-buscando-pc', 50); await listos(p); await foto(p, '191-encontrados-pc');
  await p.click('[data-eq-en=vincular]'); await p.fill('#eq-en-f [name=codigo]', '999999'); await p.click('#eq-en-f [type=submit]'); await p.waitForSelector('#eq-en-f .error:not([hidden])'); await foto(p, '192-vincular-codigo-pc');
  await p.click('.bk-capa .ib'); await p.click('[data-eq=agente]'); await p.locator('.eq-pag:not([hidden])').scrollIntoViewIfNeeded(); await foto(p, '193-agente-ordenes-pc');
  await desinst(p, U); await foto(p, '194-desinstalar-pc'); await c.close();
  [c, p] = await nueva(U, devices['Pixel 7']);
  await abrir(p, U); await listos(p); await p.locator('.eq-en').evaluate((x) => x.scrollIntoView()); await foto(p, '195-encontrados-movil');
  await p.click('[data-eq-en=vincular]'); await foto(p, '196-vincular-movil');
  await p.click('.bk-capa .ib'); await p.click('[data-eq=agente]'); await p.locator('.eq-pag:not([hidden])').scrollIntoViewIfNeeded(); await foto(p, '197-agente-ordenes-movil');
  await desinst(p, U); await foto(p, '198-desinstalar-movil'); await c.close();
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill(); s2.kill();
})().catch((e) => { console.error(e); process.exit(1); });
