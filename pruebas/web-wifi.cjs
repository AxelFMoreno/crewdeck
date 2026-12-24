// Capturas del wifi en la página Red (S4j) con la API falsa.
// En la caja: NODE_PATH=$(npm root -g) node pruebas/web-wifi.cjs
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
  const s = await falsa(8832, ['--listo', '--red-segundos', '20', '--wifi-espera', '700']);
  const U = 'http://localhost:8832';
  const b = await chromium.launch(), errores = [];
  const nueva = async (opc) => {
    const c = await b.newContext(opc), p = await c.newPage();
    p.on('pageerror', (e) => errores.push(e.message));
    p.on('console', (m) => { if (m.type() === 'error' && !/40[0-9]|41[0-9]|50[0-9]/.test(m.text())) errores.push('consola: ' + m.text()); });
    await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    return [c, p];
  };
  const W = (p) => p.locator('article[data-if=wlp2s0]');

  // PC
  let [c, p] = await nueva({ viewport: { width: 1280, height: 900 } });
  await p.goto(U + '/#/red'); await p.waitForSelector('[data-if=wlp2s0] [data-rd=wf-buscar]'); await p.waitForTimeout(400);
  await p.click('[data-if=wlp2s0] [data-rd=wf-buscar]');
  await p.waitForSelector('.rd-wf-busca'); await W(p).screenshot({ path: `${SAL}/101-wifi-buscando-pc.png` });
  await p.waitForSelector('.rd-wf-red'); await p.waitForTimeout(200);
  await W(p).screenshot({ path: `${SAL}/102-wifi-redes-pc.png` });
  await p.locator('.rd-wf-red').first().click(); await p.waitForSelector('#rd-f-wf-wlp2s0');
  await p.fill('#rd-f-wf-wlp2s0 [name=clave]', 'clave-wifi-prueba');
  await p.fill('#rd-f-wf-wlp2s0 [name=mi_contrasena]', 'prueba1234');
  await W(p).screenshot({ path: `${SAL}/103-wifi-conectar-pc.png` });
  await p.click('#rd-f-wf-wlp2s0 button[type=submit]');
  await p.waitForSelector('.rd-cuenta'); await p.waitForTimeout(700);
  await p.screenshot({ path: `${SAL}/104-wifi-conectando-pc.png` });
  await p.waitForSelector('.rd-cuenta', { state: 'detached', timeout: 15000 }); await p.waitForTimeout(700);
  await W(p).screenshot({ path: `${SAL}/105-wifi-conectado-pc.png` });
  // Clave mala: a los 20 s vuelve lo anterior
  await p.click('[data-if=wlp2s0] [data-rd=wf-buscar]'); await p.waitForSelector('.rd-wf-red');
  await p.locator('.rd-wf-red', { hasText: 'CasaPrueba-5G' }).click(); await p.waitForSelector('#rd-f-wf-wlp2s0 [name=clave]');
  await p.fill('#rd-f-wf-wlp2s0 [name=clave]', 'otra-clave-mala');
  await p.fill('#rd-f-wf-wlp2s0 [name=mi_contrasena]', 'prueba1234');
  await p.click('#rd-f-wf-wlp2s0 button[type=submit]');
  await p.waitForFunction(() => /No se pudo conectar/.test((document.querySelector('.rd-cuenta') || {}).textContent || ''), null, { timeout: 30000 });
  await p.screenshot({ path: `${SAL}/106-wifi-clave-mala-pc.png` });
  await p.waitForSelector('.rd-cuenta', { state: 'detached', timeout: 20000 }); await p.waitForTimeout(500);
  await c.close();

  // Móvil: prioridad y olvidar (sigue conectado a CasaPrueba)
  [c, p] = await nueva({ ...devices['Pixel 7'] });
  await p.goto(U + '/#/red'); await p.waitForSelector('[data-if=wlp2s0] [data-rd=wf-prio]'); await p.waitForTimeout(300);
  await p.click('[data-if=wlp2s0] [data-rd=wf-buscar]'); await p.waitForSelector('.rd-wf-red'); await p.waitForTimeout(200);
  await W(p).scrollIntoViewIfNeeded();
  await W(p).screenshot({ path: `${SAL}/107-wifi-movil-redes.png` });
  await p.click('[data-if=wlp2s0] [data-rd=wf-prio]'); await p.waitForSelector('#rd-f-wf-wlp2s0');
  await W(p).screenshot({ path: `${SAL}/108-wifi-movil-prioridad.png` });
  await p.click('#rd-f-wf-wlp2s0 [data-rd=cerrar]');
  await p.click('[data-if=wlp2s0] [data-rd=wf-olvidar]'); await p.waitForSelector('#rd-f-wfq-wlp2s0');
  await p.locator('#rd-f-wfq-wlp2s0').scrollIntoViewIfNeeded();
  await p.screenshot({ path: `${SAL}/109-wifi-movil-olvidar.png` });
  await c.close();

  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill();
})().catch((e) => { console.error(e); process.exit(1); });
