// Capturas del RAID en Discos (S3b) con la API falsa (--raid).
// En la caja: NODE_PATH=$(npm root -g) node pruebas/web-raid.cjs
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
  const s = await falsa(8790, ['--listo', '--raid']);
  const U = 'http://localhost:8790';
  const b = await chromium.launch(), errores = [];
  const nueva = async (opc) => {
    const c = await b.newContext(opc), p = await c.newPage();
    p.on('pageerror', (e) => errores.push(e.message));
    p.on('console', (m) => { if (m.type() === 'error' && !/40[0-9]|41[0-9]|503/.test(m.text())) errores.push('consola: ' + m.text()); });
    await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    return [c, p];
  };
  const foto = async (p, sel, n) => { await p.locator(sel).first().screenshot({ path: `${SAL}/${n}.png` }); console.log('captura', n); };

  // PC: lista, crear y reparar
  let [c, p] = await nueva({ viewport: { width: 1280, height: 860 } });
  await p.goto(U + '/#/discos'); await p.waitForSelector('.dc-raid'); await p.waitForTimeout(400);
  await foto(p, '.dc-raids', '91-raid-pc');
  await foto(p, '[data-disco="sde"]', '92-raid-disco-miembro-pc');
  await p.click('[data-dc-raid-crear]');
  const f = '[data-dc-form="raid-crear"]';
  await p.waitForSelector(f);
  await p.check(`${f} input[name=disco][value="/dev/vdc"]`, { force: true });
  await p.check(`${f} input[name=disco][value="/dev/vdd"]`, { force: true });
  await p.fill(`${f} [name=nombre]`, 'pruebas');
  await p.fill(`${f} [name=confirmar]`, 'pruebas');
  await p.waitForTimeout(200);
  await foto(p, '[data-dc-panel="raid-nuevo"]', '93-raid-crear-pc');
  await p.click(`${f} [data-dc-cancelar]`);
  await p.click('[data-raid="/dev/md1"] .dc-degradado [data-dc-raid-anadir]');
  await p.waitForSelector('[data-dc-form="raid-anadir"]'); await p.waitForTimeout(200);
  await foto(p, '[data-raid="/dev/md1"]', '94-raid-anadir-pc');
  await p.fill('[data-dc-form="raid-anadir"] [name=contrasena]', 'prueba1234');
  await p.click('[data-dc-form="raid-anadir"] button[type=submit]');
  await p.waitForSelector('[data-raid="/dev/md1"] [data-raid-estado] [role=progressbar]'); await p.waitForTimeout(300);
  await foto(p, '[data-raid="/dev/md1"]', '95-raid-reparando-pc');
  await c.close();

  // Móvil
  [c, p] = await nueva({ ...devices['Pixel 7'] });
  await p.goto(U + '/#/discos'); await p.waitForSelector('.dc-raid'); await p.waitForTimeout(400);
  await p.locator('.dc-raids').scrollIntoViewIfNeeded(); await p.waitForTimeout(200);
  await p.screenshot({ path: `${SAL}/96-raid-movil.png` }); console.log('captura 96-raid-movil');
  await c.close();

  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill();
})().catch((e) => { console.error(e); process.exit(1); });
