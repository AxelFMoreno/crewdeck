// Encargo 45: un solo canal de eventos por pestaña, en un navegador real con cinco pestañas (HTTP/1.1: 6 conexiones por servidor).
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-canal.cjs
const { chromium } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web', U = 'http://localhost:8960';
let fallos = 0;
const ok = (c, t) => { if (!c) fallos++; console.log((c ? '  bien · ' : '  MAL  · ') + t); };
(async () => {
  const s = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', '8960', '--listo', '--usuarios'], { stdio: ['ignore', 'pipe', 'inherit'] });
  await new Promise((si) => { s.stdout.once('data', si); setTimeout(si, 8000); });
  const b = await chromium.launch(), c = await b.newContext({ viewport: { width: 1280, height: 800 } });
  try {
    await c.addInitScript(() => { const E = window.EventSource; window.__c = []; window.EventSource = class extends E { constructor(u) { super(u); window.__c.push(this); } }; });
    await c.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    await c.request.put(U + '/api/yo/avisos', { data: { activo: true } });
    const ps = [];
    for (let i = 0; i < 5; i++) {
      const p = await c.newPage(); p.on('pageerror', (e) => ok(false, 'error de JS: ' + e.message));
      await p.goto(U + '/#/chat/' + (i < 4 ? 1 : 2)); await p.waitForSelector('#ch-msgs > [data-id], .ch-vacio', { timeout: 8000 }); ps.push(p);
    }
    const abiertos = (p) => p.evaluate(() => window.__c.filter((x) => x.readyState !== 2).map((x) => x.url.replace(location.origin, '')).join(' '));
    await ps[4].waitForFunction(() => window.__c.some((x) => x.readyState === 1));
    ok((await Promise.all(ps.map(abiertos))).join('|') === Array(4).fill('/api/eventos?sala=1').concat('/api/eventos?sala=2').join('|'), 'cinco pestañas en el chat, un canal en cada una');
    await c.request.post(U + '/api/salas/1/mensajes', { data: { texto: 'Hola a todas las pestañas' } });
    await Promise.all(ps.slice(0, 4).map((p) => p.waitForFunction(() => /Hola a todas las pestañas/.test(document.querySelector('#ch-msgs').textContent), null, { timeout: 5000 })));
    ok(true, 'el mensaje llega en vivo a las cuatro que tienen esa sala');
    await c.request.post(U + '/api/_prueba/aviso', { data: { tipo: 'respuesta', sala: 1, sala_nombre: 'General', agente: 'Claude', texto: 'Aviso por el mismo canal' } });
    await ps[4].bringToFront(); await ps[4].waitForSelector('.av'); await ps[4].waitForTimeout(300);
    const n = await ps[4].locator('.av', { hasText: 'Aviso por el mismo canal' }).count();
    ok(n === 1, 'en la otra sala llega el aviso, una vez');
    await ps[4].screenshot({ path: `${SAL}/260-canal-unico-pc.png` });
    await ps[4].evaluate(() => { location.hash = '#/docker'; }); await ps[4].waitForTimeout(800);
    ok(await abiertos(ps[4]) === '/api/eventos', 'al salir del chat sigue solo con los avisos');
  } catch (e) { ok(false, e.message.split('\n')[0]); }
  await b.close(); s.kill();
  console.log(fallos ? `${fallos} fallaron` : 'Todo bien'); process.exit(fallos ? 1 : 0);
})();
