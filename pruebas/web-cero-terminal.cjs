/* Capturas de «cero terminal» con la API falsa: vincular agente, túnel, Telegram y máquinas (escritorio y móvil).
   NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-cero-terminal.cjs */
'use strict';
const { chromium } = require('playwright'), { spawn } = require('child_process'), path = require('path');
const B = 'http://localhost:8991', DIR = process.env.SALIDA || '/tmp';
(async () => {
  const s = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', '8991', '--listo', '--usuarios', '--sin-cloudflared', '--telegram'], { stdio: 'ignore' });
  let mal = 0;
  try {
    await new Promise((ok) => setTimeout(ok, 1500));
    const n = await chromium.launch();
    for (const [t, vp] of [['pc', { width: 1200, height: 900 }], ['movil', { width: 390, height: 844 }]]) {
      const p = await (await n.newContext({ viewport: vp })).newPage();
      p.on('pageerror', (e) => { mal++; console.log('ERROR', e.message); });
      const r = await p.request.post(B + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } }); if (!r.ok()) throw new Error('sesión ' + r.status());
      if (t === 'pc') { const a = await p.request.post(B + '/api/agentes', { data: { nombre: 'Claude A', tipo: 'claude' } }); if (!a.ok()) console.log('agente', a.status()); await p.waitForTimeout(12000); }
      const foto = async (sel, nombre) => { const e = p.locator(sel).first(); await e.scrollIntoViewIfNeeded(); await e.screenshot({ path: `${DIR}/cero-${nombre}-${t}.png` }); const ancho = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (ancho > 0) { mal++; console.log('desborda', nombre, t, ancho); } };
      await p.goto(B + '/#/ajustes/fuera'); await p.waitForSelector('[data-inst=cloudflared] button'); await p.click('[data-inst-b=abrir]'); await foto('section:has(#aj-fuera)', 'tunel');
      await p.waitForSelector('[data-tg=id]'); await foto('section:has(#aj-telegram)', 'telegram');
      await p.goto(B + '/#/vms'); await p.waitForSelector('[data-inst=vms]'); await foto('.mv-req', 'vms');
      await p.goto(B + '/#/agentes'); await p.waitForSelector('article.ag');
      const v = p.locator('[data-acc=vincular]').first();
      if (await v.count()) { await v.click(); await p.click('[data-form=acceso] button[type=submit]'); await p.waitForSelector('[data-form=acceso] [name=codigo]', { timeout: 5000 }).catch(() => { mal++; console.log('sin código'); }); await foto('article.ag:has([data-form=acceso])', 'agente'); } else console.log('no hay agente por vincular');
    }
    await n.close();
  } finally { s.kill(); }
  console.log(mal ? mal + ' MAL' : 'TODO BIEN');
})().catch((e) => { console.log('ERROR', e.message.slice(0, 400)); process.exit(1); });
