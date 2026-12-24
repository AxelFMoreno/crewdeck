// Capturas de «Pedir revisión» en Docker (S2c) con la API falsa (--listo).
// En la caja: NODE_PATH=$(npm root -g) node pruebas/web-revisar.cjs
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
  const s = await falsa(8793, ['--listo']);
  const U = 'http://localhost:8793';
  const b = await chromium.launch(), errores = [];
  const nueva = async (opc) => {
    const c = await b.newContext(opc), p = await c.newPage();
    p.on('pageerror', (e) => errores.push(e.message));
    p.on('console', (m) => { if (m.type() === 'error' && !/40[0-9]|41[0-9]|503/.test(m.text())) errores.push('consola: ' + m.text()); });
    await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    return [c, p];
  };
  const foto = async (p, sel, n) => { await p.locator(sel).first().screenshot({ path: `${SAL}/${n}.png` }); console.log('captura', n); };
  const fila = (n) => `.dk-fila:has(.dk-enlace:text-is("${n}"))`;

  // PC: tarjeta de frigate (reiniciándose) con el formulario abierto
  let [c, p] = await nueva({ viewport: { width: 1280, height: 860 } });
  await p.goto(U + '/#/docker'); await p.waitForSelector(fila('frigate')); await p.waitForTimeout(500);
  await foto(p, fila('frigate'), '97-revisar-tarjeta-pc');
  await p.click(`${fila('frigate')} [data-dk-revisar]`);
  await p.waitForSelector('[data-dk-rev-sala]');
  await p.selectOption('[data-dk-rev-agente]', { index: 1 });
  await p.fill('[data-dk-rev-nota]', 'Se cae al arrancar desde ayer.');
  await p.waitForTimeout(200);
  await foto(p, fila('frigate'), '98-revisar-formulario-pc');
  await p.click('[data-dk-rev-enviar]');
  await p.waitForURL(/#\/chat\/\d+/); await p.waitForTimeout(1500);
  await p.screenshot({ path: `${SAL}/99-revisar-sala-pc.png` }); console.log('captura 99-revisar-sala-pc');
  // Ficha de mooi-web: botón en la cabecera
  await p.goto(U + '/#/docker'); await p.waitForSelector(fila('mooi-web'));
  await p.click(`${fila('mooi-web')} .dk-enlace`);
  await p.waitForSelector('#dk-cab [data-dk-revisar]'); await p.waitForTimeout(300);
  await foto(p, '#dk-cab', '100-revisar-ficha-pc');
  await c.close();

  // Móvil: formulario en la ficha de frigate
  [c, p] = await nueva(devices['Pixel 7']);
  await p.goto(U + '/#/docker'); await p.waitForSelector(fila('frigate'));
  await p.click(`${fila('frigate')} .dk-enlace`);
  await p.waitForSelector('#dk-cab [data-dk-revisar]');
  await p.click('#dk-cab [data-dk-revisar]');
  await p.waitForSelector('#dk-cab [data-dk-rev-sala]'); await p.waitForTimeout(300);
  await foto(p, '#dk-cab', '101-revisar-movil');
  await c.close();

  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill();
})();
