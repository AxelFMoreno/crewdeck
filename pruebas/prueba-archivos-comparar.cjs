// Comparar dos carpetas (ideas de Arke, ene-2027). En la caja:
//   NODE_PATH=$(npm root -g) node crewdeck/pruebas/prueba-archivos-comparar.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = '/salida/crewdeck-web';
const esperar = (ms) => new Promise((r) => setTimeout(r, ms));
(async () => {
  let fallos = 0;
  const ok = (c, t) => { if (!c) fallos++; console.log((c ? '  bien · ' : '  MAL  · ') + t); };
  require('fs').mkdirSync(SAL, { recursive: true });
  const b = await chromium.launch();
  for (const [nombre, disp, puerto] of [['escritorio', { viewport: { width: 1280, height: 900 } }, 18494], ['movil', devices['Pixel 7'], 18495]]) {
    const api = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--listo', '--puerto', String(puerto)], { stdio: 'ignore' });
    const U = `http://127.0.0.1:${puerto}`;
    try {
      for (let i = 0; i < 40; i++) { try { await fetch(U + '/api/estado'); break; } catch { await esperar(250); } }
      console.log(`— ${nombre}`);
      const ctx = await b.newContext(disp), p = await ctx.newPage(), errores = [];
      p.on('pageerror', (e) => errores.push(e.message));
      await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
      await p.goto(U + '/#/archivos');
      await p.waitForSelector('[data-ar-fuente="disco:datos"]', { timeout: 15000 });
      await p.click('[data-ar-fuente="disco:datos"]');
      await p.waitForSelector('.cuadro:has-text("Fotos")');
      await p.locator('.cuadro:has-text("Fotos") .ar-abrir').first().click();
      await p.waitForSelector('.cuadro:has-text("bosque.png")');
      await p.click('[data-ar=orden]');
      await p.click('.menu-ctx [data-ar=comparar]');
      await p.waitForSelector('.ar-comp-fuentes');
      ok(await p.locator('[data-ce=ok]').isDisabled(), 'la misma carpeta no se puede elegir');
      await p.click('.ar-mv-lista [data-ce-ir="/Fotos/Viaje"]');
      await p.waitForSelector('[data-ce=ok]:not([disabled])');
      await p.click('[data-ce=ok]');
      await p.waitForSelector('.ar-comp-l li');
      const tabs = await p.locator('.ar-comp-tabs button').allInnerTexts();
      ok(tabs.length === 5, `pestañas con cuentas (${tabs.map((t) => t.replace(/\n/g, ' ')).join(' | ')})`);
      ok(await p.locator('.ar-comp-l li.e-solo_a').count() >= 3 && await p.locator('.ar-comp-l li.e-solo_b:has-text("playa.png")').count() === 1, 'solo en A (las fotos) y solo en B (playa.png)');
      if (nombre === 'escritorio') await p.screenshot({ path: `${SAL}/73-archivos-comparar.png` });
      await p.click('[data-comp-filtro=solo_b]');
      await p.locator('.ar-comp-check').first().check();
      await p.waitForSelector('.ar-comp-barra:not([hidden])');
      ok(/Copiar 1 a A/.test(await p.locator('.ar-comp-barra').innerText()), 'marcar uno de B ofrece «Copiar 1 a A»');
      await p.click('[data-ar=comp-copiar][data-lado=a]');
      await p.waitForSelector('.ar-cp-hecho', { timeout: 15000 });
      await p.waitForFunction(() => document.querySelectorAll('.ar-comp-l li.e-carpeta, .ar-comp-l li.e-igual').length >= 1 || document.querySelector('.ar-comp-tabs [data-comp-filtro=igual] small')?.textContent === '1', null, { timeout: 8000 });
      await p.click('[data-comp-filtro=todo]');
      ok(await p.locator('.ar-comp-l li:has-text("playa.png")').first().evaluate((li) => !li.classList.contains('e-solo_b')), 'tras copiar, playa.png ya está en las dos');
      await p.click('[data-ar=comp-cambiar]');
      ok(/Viaje/.test(await p.locator('.ar-comp-a').innerText()), 'cambiar de lado');
      await p.click('[data-ar=comp-salir]');
      await p.waitForSelector('.cuadro:has-text("bosque.png")');
      ok(await p.locator('.cuadro:has-text("playa.png")').count() === 1, 'terminar de comparar vuelve a la carpeta (con la copia)');
      ok(!errores.length, `sin errores de JavaScript${errores.length ? ': ' + errores.join(' | ') : ''}`);
      await ctx.close();
    } catch (e) { fallos++; console.log('  MAL  · excepción: ' + e.message.split('\n').slice(0, 5).join(' / ')); }
    api.kill();
  }
  await b.close();
  console.log(fallos ? `${fallos} fallos` : 'TODO BIEN');
  process.exit(fallos ? 1 : 0);
})();
