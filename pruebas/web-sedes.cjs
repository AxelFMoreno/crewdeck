// Capturas del encargo 44 (4b): Sedes.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-sedes.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), '--listo', '--usuarios', ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const ss = await Promise.all([falsa(8955, ['--vpn', '--sedes']), falsa(8956, ['--sede']), falsa(8957, ['--sede-caida']), falsa(8958, ['--vpn']), falsa(8959, [])]);
  const b = await chromium.launch(), errores = [], PC = { viewport: { width: 1280, height: 800 } }, ALTO = { viewport: { width: 1280, height: 1250 } }, MOVIL = devices['Pixel 7'];
  const foto = async (puerto, opc, n, ruta, sel, hacer) => {
    const c = await b.newContext(opc), p = await c.newPage(), u = 'http://localhost:' + puerto;
    p.on('pageerror', (e) => errores.push(n + ': ' + e.message));
    await p.request.post(u + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    await p.goto(u + '/#/red/sedes' + ruta); await p.waitForSelector(sel); await p.waitForTimeout(700);
    if (hacer) { await hacer(p); await p.waitForTimeout(400); }
    const d = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (d > 0) errores.push(`${n}: se sale ${d}px`);
    await p.screenshot({ path: `${SAL}/${n}.png` }); await c.close();
  };
  const abrir = (clave) => (p) => p.click(`[data-sd=abrir][data-clave="${clave}"]`), pie = (sel) => (p) => p.locator(sel).scrollIntoViewIfNeeded();
  const invitar = async (p) => {
    await abrir('invitar')(p); await p.fill('.sd-form [name=nombre]', 'Oficina'); await p.fill('.sd-form [name=mi_contrasena]', 'prueba1234');
    await p.click('.sd-form [type=submit]'); await p.waitForSelector('.bk-capa .sd-inv');
  };
  await Promise.all([
    foto(8955, ALTO, '239-sedes-central-pc', '', '.sd-sede'),
    foto(8955, MOVIL, '240-sedes-central-movil', '', '.sd-sede'),
    foto(8955, PC, '241-sedes-editor-pc', '', '.sd-sede', async (p) => { await abrir('ver-1')(p); await p.click('[data-sd=fila-mas]'); await pie('.sd-form')(p); }),
    foto(8955, MOVIL, '242-sedes-editor-movil', '', '.sd-sede', async (p) => { await abrir('ver-1')(p); await pie('.sd-form')(p); }),
  ]);
  await Promise.all([
    foto(8958, PC, '243-sedes-invitacion-pc', '', '.sd-opciones', invitar),
    foto(8956, PC, '245-sede-enlazada-pc', '', '.sd-sede'),
    foto(8957, { ...MOVIL, colorScheme: 'light' }, '246-sede-sin-conexion-movil', '', '.sd-sede'),
    foto(8959, MOVIL, '247-sedes-unirse-movil', '', '.sd-opciones', abrir('unir')),
  ]);
  await foto(8955, MOVIL, '244-sedes-invitacion-movil', '', '.sd-sede', invitar);
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); ss.forEach((s) => s.kill());
})().catch((e) => { console.error(e); process.exit(1); });
