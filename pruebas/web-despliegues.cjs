// Capturas del encargo 43 (X5): Despliegues.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-despliegues.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), '--listo', '--usuarios', ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const ss = await Promise.all([falsa(8945, ['--despliegues']), falsa(8946, ['--despliegues-fuera']), falsa(8947, ['--despliegues', '--despliegues-lento'])]);
  const b = await chromium.launch(), errores = [], PC = { viewport: { width: 1280, height: 800 } }, ALTO = { viewport: { width: 1280, height: 1250 } }, MOVIL = devices['Pixel 7'];
  const foto = async (puerto, opc, n, ruta, sel, hacer) => {
    const c = await b.newContext(opc), p = await c.newPage(), u = 'http://localhost:' + puerto;
    p.on('pageerror', (e) => errores.push(n + ': ' + e.message));
    await p.request.post(u + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    await p.goto(u + '/#/despliegues' + ruta); await p.waitForSelector(sel); await p.waitForTimeout(700);
    if (hacer) { await hacer(p); await p.waitForTimeout(400); }
    const d = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (d > 0) errores.push(`${n}: se sale ${d}px`);
    await p.screenshot({ path: `${SAL}/${n}.png` }); await c.close();
  };
  const R = '[data-dp-receta="1"]', desplegar = (p) => p.click(R + ' [data-bk=desplegar]');
  await foto(8945, PC, '229-despliegues-pc', '', R);
  await foto(8946, MOVIL, '230-despliegues-movil', '', R);
  await foto(8946, MOVIL, '231-desplegar-fuera-movil', '', R, desplegar);
  await foto(8947, PC, '232-despliegue-en-vivo-pc', '', R, async (p) => { await desplegar(p); await p.click('.bk-capa button[type=submit]'); await p.waitForSelector('.dp-salida'); await p.waitForTimeout(9000); });
  await foto(8945, MOVIL, '233-despliegue-fallo-movil', '/ver/5', '.dp-salida');
  await foto(8945, PC, '234-despliegues-historial-pc', '/historial', '.dp-hist');
  await foto(8946, PC, '235-despliegues-horario-pc', '/horario', '.dp-horario');
  await foto(8946, { ...MOVIL, colorScheme: 'light' }, '236-despliegues-horario-movil', '/horario', '.dp-horario');
  await foto(8945, ALTO, '237-despliegues-receta-pc', '/editar/2', '.dp-form');
  await foto(8945, MOVIL, '238-despliegues-receta-movil', '/nueva', '.dp-form');
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); ss.forEach((s) => s.kill());
})().catch((e) => { console.error(e); process.exit(1); });
