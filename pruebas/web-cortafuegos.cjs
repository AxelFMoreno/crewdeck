// Capturas del cortafuegos en la página Red (S4i) con la API falsa.
// En la caja: NODE_PATH=$(npm root -g) node pruebas/web-cortafuegos.cjs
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
  const s = await falsa(8831, ['--listo', '--usuarios', '--cf-segundos', '60']);
  const U = 'http://localhost:8831';
  const b = await chromium.launch(), errores = [];
  const nueva = async (opc) => {
    const c = await b.newContext(opc), p = await c.newPage();
    p.on('pageerror', (e) => errores.push(e.message));
    p.on('console', (m) => { if (m.type() === 'error' && !/40[0-9]|41[0-9]|50[0-9]/.test(m.text())) errores.push('consola: ' + m.text()); });
    await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    return [c, p];
  };
  const cf = (p) => p.locator('#rd-cf');

  // PC
  let [c, p] = await nueva({ viewport: { width: 1280, height: 860 } });
  await p.goto(U + '/#/red'); await p.waitForSelector('#rd-cf .rd-cf-reglas'); await p.waitForTimeout(400);
  await cf(p).screenshot({ path: `${SAL}/91-cf-apagado-pc.png` });
  await p.click('[data-rd=cf-act]'); await p.waitForSelector('#rd-f-cf:not([hidden])');
  await p.fill('#rd-f-cf [name=mi_contrasena]', 'prueba1234');
  await cf(p).screenshot({ path: `${SAL}/92-cf-activar-pc.png` });
  await p.click('#rd-f-cf button[type=submit]');
  await p.waitForSelector('.rd-cf-cuenta'); await p.waitForTimeout(800);
  await p.screenshot({ path: `${SAL}/93-cf-cuenta-atras-pc.png` });
  await p.waitForSelector('.rd-cf-cuenta', { state: 'detached', timeout: 15000 }); await p.waitForTimeout(600);
  await cf(p).screenshot({ path: `${SAL}/94-cf-activo-pc.png` });
  await p.locator('.rd-puertos').screenshot({ path: `${SAL}/95-cf-puertos-desde-fuera-pc.png` });
  await p.click('[data-rd=cf-nueva]'); await p.waitForSelector('#rd-f-regla:not([hidden])');
  await p.fill('#rd-f-regla [name=puerto]', '8123');
  await p.fill('#rd-f-regla [name=desde]', '192.168.0.0/24');
  await p.fill('#rd-f-regla [name=nota]', 'Home Assistant');
  await cf(p).screenshot({ path: `${SAL}/96-cf-nueva-regla-pc.png` });
  await p.click('#rd-f-regla button[type=submit]'); await p.waitForTimeout(600);
  await p.locator('[data-rd-cf-quitar]').last().click(); await p.waitForSelector('.rd-cf-conf'); await p.waitForTimeout(200);
  await cf(p).screenshot({ path: `${SAL}/97-cf-quitar-pc.png` });
  await p.click('[data-rd=cf-q-no]');
  await c.close();

  // Móvil (el cortafuegos ya quedó activo en la API falsa)
  [c, p] = await nueva({ ...devices['Pixel 7'] });
  await p.goto(U + '/#/red'); await p.waitForSelector('#rd-cf .rd-cf-reglas'); await p.waitForTimeout(400);
  await cf(p).scrollIntoViewIfNeeded(); await p.waitForTimeout(200);
  await p.screenshot({ path: `${SAL}/98-cf-movil.png` });
  await c.close();

  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill();
})().catch((e) => { console.error(e); process.exit(1); });
