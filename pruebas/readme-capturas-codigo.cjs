// Capturas del README para «Desde GitHub o Forgejo», «Instalar en…» y las versiones de las apps desde código, con la
// API falsa. Los datos de ejemplo de los equipos se cambian por otros neutros (sin nombres ni direcciones de casa).
//   caja -w <crewdeck> sh -c 'NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/readme-capturas-codigo.cjs'
const { chromium } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/tmp';
const neutro = () => {
  const cambiar = (t) => t.replace(/axel@192\.168\.\d+\.\d+/g, 'ana@nas-casa.local').replace(/\/home\/axel/g, '/home/ana').replace(/\baxel\b/g, 'ana').replace(/192\.168\.\d+\.\d+/g, 'nas-casa.local');
  const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n; (n = w.nextNode());) { const t = cambiar(n.nodeValue); if (t !== n.nodeValue) n.nodeValue = t; }
};
(async () => {
  const s = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', '8837', '--listo', '--tienda'], { stdio: ['ignore', 'pipe', 'inherit'] });
  await new Promise((ok) => { s.stdout.on('data', ok); setTimeout(ok, 1500); });
  const U = 'http://localhost:8837', b = await chromium.launch();
  const nueva = async (opc) => { const c = await b.newContext(opc), p = await c.newPage(); await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } }); return [c, p]; };
  try {
    let [c, p] = await nueva({ viewport: { width: 1280, height: 900 } });
    await p.goto(U + '/#/tienda/codigo'); await p.waitForSelector('[data-td-cod] [name=url]');
    await p.fill('[data-td-cod] [name=url]', 'https://github.com/dueno/app-sin-licencia');
    await p.click('[data-td-cod] [type=submit]'); await p.waitForSelector('[data-td-cod-i] [name=donde][value="1"]');
    await p.evaluate(neutro);
    await p.locator('.td-cod-inf').scrollIntoViewIfNeeded(); await p.evaluate(() => window.scrollTo(0, 0));
    await p.screenshot({ path: `${SAL}/r1-codigo.png` });
    await c.close();
    [c, p] = await nueva({ viewport: { width: 1280, height: 900 } });
    await p.goto(U + '/#/tienda/app/1/Dashy');
    await p.waitForSelector('[data-td=instalar]'); await p.click('[data-td=instalar]');
    await p.waitForSelector('.td-capa .td-donde:not([hidden])');
    await p.check('.td-capa [name=donde][value="1"]');
    await p.waitForFunction(() => /portero/.test((document.querySelector('.td-capa .td-donde-nota') || {}).textContent || ''));
    await p.evaluate(neutro);
    await p.screenshot({ path: `${SAL}/r2-instalar-en.png` });
    await c.close();
    [c, p] = await nueva({ viewport: { width: 1280, height: 900 } });
    await p.goto(U + '/#/tienda/codigo'); await p.waitForSelector('[data-td-ca-p="whoami"]');
    await p.click('[data-td-ca-p="whoami"] [data-td-ca=revisar]'); await p.waitForSelector('[data-td-ca-act]');
    await p.locator('.td-ca-diff summary').first().click();
    await p.locator('.td-cod-apps').screenshot({ path: `${SAL}/r3-versiones.png` });
    await c.close();
  } finally { await b.close(); s.kill(); }
})();
