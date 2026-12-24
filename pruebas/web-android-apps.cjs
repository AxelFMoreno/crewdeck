// Capturas de la fase 5 (B4): apps de servidor en un teléfono Android.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-android-apps.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), '--listo', '--usuarios', '--android', '--monitoreo', ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const ss = await Promise.all([falsa(8979, ['--android-apps']), falsa(8980, ['--android-apps-vacia']), falsa(8981, ['--android-apps-no'])]);
  const b = await chromium.launch(), errores = [], ALTO = { viewport: { width: 1280, height: 1250 } }, MOVIL = devices['Pixel 7'], claro = { colorScheme: 'light' };
  const foto = async (puerto, opc, n, sel, hacer, entera) => {
    const c = await b.newContext(opc), p = await c.newPage(), u = 'http://localhost:' + puerto;
    p.on('pageerror', (e) => errores.push(n + ': ' + e.message));
    await p.request.post(u + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    const { equipos } = await (await p.request.get(u + '/api/equipos')).json(), id = equipos.find((e) => /^android-/.test(e.version || '')).id;
    await p.goto(u + '/#/equipos/apps/' + id); await p.waitForSelector(sel); if (opc.colorScheme === 'light') await p.evaluate(() => { document.documentElement.dataset.tema = 'claro'; }); // el tema lo manda la cuenta
    await p.waitForTimeout(700);
    if (hacer) { await hacer(p); await p.waitForTimeout(400); }
    const d = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (d > 0) errores.push(`${n}: se sale ${d}px`);
    await p.screenshot({ path: `${SAL}/${n}.png`, fullPage: !!entera }); await c.close();
  };
  const T = '[data-ta]', B = (n, a) => `[data-ta="${n}"] [data-bk=${a}]`;
  await foto(8979, ALTO, '279-tel-apps-pc', T);
  await foto(8979, { ...ALTO, ...claro }, '280-tel-apps-claro-pc', T);
  await foto(8979, MOVIL, '281-tel-apps-movil', T, null, true);
  await foto(8979, MOVIL, '282-tel-apps-quitar-movil', T, (p) => p.click(B('dufs', 'quitar')));
  await foto(8981, { ...MOVIL, ...claro }, '283-tel-apps-no-apto-movil', '#ta .vacia, #ta .mv-req, #ta');
  await foto(8980, MOVIL, '284-tel-apps-instalar-movil', T, (p) => p.click(B('dufs', 'instalar')));
  await foto(8980, ALTO, '285-tel-apps-instalando-pc', T, async (p) => {
    await p.click(B('dufs', 'instalar')); await p.fill('[name=op-usuario]', 'lucas'); await p.fill('[name=op-contrasena]', 'de-prueba'); await p.press('[name=op-contrasena]', 'Enter');
    await p.waitForSelector('[data-ta=dufs] [role=progressbar]', { timeout: 15000 });
  });
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); ss.forEach((s) => s.kill());
})().catch((e) => { console.error(e); process.exit(1); });
