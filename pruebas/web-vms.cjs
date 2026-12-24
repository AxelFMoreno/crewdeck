// Capturas de la fase 6 (V1): Máquinas virtuales.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-vms.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), '--listo', '--usuarios', ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const ss = await Promise.all([falsa(8970, ['--vms']), falsa(8971, []), falsa(8972, ['--vms-sin-virt']), falsa(8973, ['--vms-vacia'])]);
  const b = await chromium.launch({ args: ['--ignore-certificate-errors'] }), errores = [], PC = { viewport: { width: 1280, height: 800 } }, ALTO = { viewport: { width: 1280, height: 1250 } }, MOVIL = devices['Pixel 7'];
  const foto = async (puerto, opc, n, ruta, sel, hacer) => {
    const c = await b.newContext(opc), p = await c.newPage(), u = 'http://localhost:' + puerto;
    p.on('pageerror', (e) => errores.push(n + ': ' + e.message));
    await p.request.post(u + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    await p.goto(u + '/#/vms' + ruta); await p.waitForSelector(sel); if (opc.colorScheme === 'light') await p.evaluate(() => { document.documentElement.dataset.tema = 'claro'; }); // el tema lo manda la cuenta
    await p.waitForTimeout(700);
    if (hacer) { await hacer(p); await p.waitForTimeout(400); }
    const d = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (d > 0) errores.push(`${n}: se sale ${d}px`);
    await p.screenshot({ path: `${SAL}/${n}.png` }); await c.close();
  };
  const M = (n) => `[data-mv$="${n}"]`, V = '[data-mv]', claro = { colorScheme: 'light' };
  await foto(8970, ALTO, '271-vms-pc', '', V);
  await foto(8970, { ...ALTO, ...claro }, '272-vms-claro-pc', '', V);
  await foto(8970, MOVIL, '273-vms-movil', '', V);
  await foto(8970, MOVIL, '274-vms-forzar-movil', '', V, async (p) => { await p.click(M(3) + ' [data-bk=forzar]'); });
  await foto(8970, ALTO, '275-vms-apagando-pc', '', V, async (p) => { await p.click(M(3) + ' [data-bk=seguir]'); await p.click(M(3) + ' [data-bk=apagar]'); await p.waitForTimeout(1200); });
  await foto(8971, PC, '276-vms-instalar-pc', '', '.mv-req');
  await foto(8972, { ...MOVIL, ...claro }, '277-vms-sin-virtualizacion-movil', '', '.mv-req');
  await foto(8973, PC, '278-vms-vacia-pc', '', '.vacia');
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); ss.forEach((s) => s.kill());
})().catch((e) => { console.error(e); process.exit(1); });
