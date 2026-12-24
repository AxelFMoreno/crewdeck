// Capturas de la página Red (S4e) y la cuenta atrás al cambiar la IP (S4f) con la API falsa.
// En la caja: NODE_PATH=$(npm root -g) node pruebas/web-red.cjs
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
  const s = await falsa(8791, ['--listo', '--usuarios', '--red-segundos', '60']);
  const U = 'http://localhost:8791';
  const b = await chromium.launch(), errores = [];
  const nueva = async (opc) => {
    const c = await b.newContext(opc), p = await c.newPage();
    p.on('pageerror', (e) => errores.push(e.message));
    p.on('console', (m) => { if (m.type() === 'error' && !/40[0-9]|41[0-9]|503/.test(m.text())) errores.push('consola: ' + m.text()); });
    await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    return [c, p];
  };
  const pedirIp = async (p, nombre, modo) => {
    const f = `#rd-f-${nombre}`;
    await p.click(`article[data-if=${nombre}] [data-rd=editar]`);
    await p.waitForSelector(f);
    await p.check(`${f} [name=modo][value=${modo}]`, { force: true });
    if (modo === 'fija') await p.fill(`${f} [name=direccion]`, '192.168.0.60/24');
    await p.fill(`${f} [name=mi_contrasena]`, 'prueba1234');
  };

  // PC
  let [c, p] = await nueva({ viewport: { width: 1280, height: 860 } });
  await p.goto(U + '/#/red'); await p.waitForSelector('.rd-if'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/81-red-pc.png`, fullPage: true });
  await p.click('.rd-virt summary'); await p.waitForTimeout(200);
  await p.click('[data-rd-filtro]'); await p.waitForTimeout(200);
  await p.screenshot({ path: `${SAL}/82-red-virtuales-y-puertos-pc.png`, fullPage: true });
  await p.goto(U + '/#/red'); await p.reload(); await p.waitForSelector('.rd-if'); await p.waitForTimeout(300);
  await pedirIp(p, 'enp3s0', 'fija'); await p.waitForTimeout(200);
  await p.locator('article[data-if=enp3s0]').screenshot({ path: `${SAL}/83-red-cambiar-ip-pc.png` });
  await p.click('#rd-f-enp3s0 button[type=submit]');
  await p.waitForSelector('.rd-cuenta'); await p.waitForTimeout(1200);
  await p.screenshot({ path: `${SAL}/84-red-cuenta-atras-pc.png` });
  await p.click('.rd-cuenta [data-rd-cu=deshacer]'); await p.waitForTimeout(500);
  await c.close();

  // Página de confirmación (como si el navegador ya hubiera llegado a la IP nueva)
  [c, p] = await nueva({ viewport: { width: 1280, height: 860 } });
  await p.goto(U + '/#/red/confirmar/' + 'ab'.repeat(24)); await p.waitForSelector("#rd-conf-ir", { state: "attached" }); await p.waitForTimeout(6000);
  await p.screenshot({ path: `${SAL}/85-red-confirmar-caducado-pc.png` });
  await c.close();

  // Móvil
  [c, p] = await nueva({ ...devices['Pixel 7'] });
  await p.goto(U + '/#/red'); await p.waitForSelector('.rd-if'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/86-red-movil.png` });
  await p.locator('.rd-puertos').scrollIntoViewIfNeeded(); await p.waitForTimeout(200);
  await p.screenshot({ path: `${SAL}/87-red-puertos-movil.png` });
  await pedirIp(p, 'enp3s0', 'dhcp');
  await p.click('#rd-f-enp3s0 button[type=submit]');
  await p.waitForSelector('.rd-cuenta'); await p.waitForTimeout(800);
  await p.screenshot({ path: `${SAL}/88-red-cuenta-atras-movil.png` });
  await p.click('.rd-cuenta [data-rd-cu=deshacer]'); await p.waitForTimeout(500);
  await c.close();

  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill();
})().catch((e) => { console.error(e); process.exit(1); });
