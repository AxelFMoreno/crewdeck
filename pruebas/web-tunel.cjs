// Capturas del encargo 42 (X4): Ajustes > Acceso desde fuera.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-tunel.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), '--listo', '--usuarios', ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const ss = await Promise.all([falsa(8934, ['--sin-cloudflared']), falsa(8935, []), falsa(8936, ['--tunel-abierto']), falsa(8938, ['--tunel'])]);
  const b = await chromium.launch(), errores = [], PC = { viewport: { width: 1280, height: 800 } }, ALTO = { viewport: { width: 1280, height: 1250 } }, MOVIL = devices['Pixel 7'];
  const foto = async (puerto, opc, n, hacer) => {
    const c = await b.newContext(opc), p = await c.newPage(), u = 'http://localhost:' + puerto;
    p.on('pageerror', (e) => errores.push(e.message));
    await p.request.post(u + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    await p.goto(u + '/#/ajustes/fuera'); await p.waitForSelector('#af-chip .chip'); await p.waitForTimeout(900);
    if (hacer) { await hacer(p); await p.waitForTimeout(400); }
    const d = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (d > 0) errores.push(`${n}: se sale ${d}px`);
    await p.screenshot({ path: `${SAL}/${n}.png` }); await c.close();
  };
  await foto(8934, PC, '220-fuera-instalar-pc');
  await foto(8935, ALTO, '221-fuera-pasos-pc');
  await foto(8935, MOVIL, '222-fuera-pasos-movil');
  await foto(8935, MOVIL, '223-fuera-formulario-movil', (p) => p.evaluate(() => document.querySelector('#f-fuera').scrollIntoView({ block: 'start' })));
  await foto(8936, ALTO, '224-fuera-abierto-pc');
  await foto(8936, MOVIL, '225-fuera-abierto-movil');
  await foto(8938, PC, '226-fuera-protegido-pc');
  await foto(8938, PC, '227-fuera-apagar-pc', (p) => p.click('[data-af=apagar]'));
  await foto(8938, { ...MOVIL, colorScheme: 'light' }, '228-fuera-protegido-movil');
  await foto(8938, PC, '259-fuera-cambiar-pc', (p) => p.click('[data-af=cambiar]'));
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); ss.forEach((s) => s.kill());
})().catch((e) => { console.error(e); process.exit(1); });
