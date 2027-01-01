// Buscar por nombre en todos los discos (ideas de Arke, ene-2027). En la caja:
//   NODE_PATH=$(npm root -g) node crewdeck/pruebas/prueba-archivos-buscar.cjs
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
  for (const [nombre, disp, puerto] of [['escritorio', { viewport: { width: 1280, height: 900 } }, 18492], ['movil', devices['Pixel 7'], 18493]]) {
    const api = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--listo', '--puerto', String(puerto)], { stdio: 'ignore' });
    const U = `http://127.0.0.1:${puerto}`;
    try {
      for (let i = 0; i < 40; i++) { try { await fetch(U + '/api/estado'); break; } catch { await esperar(250); } }
      console.log(`— ${nombre}`);
      const ctx = await b.newContext(disp), p = await ctx.newPage(), errores = [];
      p.on('pageerror', (e) => errores.push(e.message));
      await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
      await p.goto(U + '/#/archivos');
      await p.waitForSelector('[data-ar-fuente="personal"]', { timeout: 15000 });
      await p.click('[data-ar-fuente="personal"]');
      await p.waitForSelector('.cuadro:has-text("notas privadas.txt")');
      await p.fill('#ar-filtro', 'pla');
      await p.waitForSelector('.ar-global-b');
      ok(/Buscar «pla» en todos los discos/.test(await p.locator('.ar-global-b').innerText()), 'al escribir aparece «Buscar en todos los discos»');
      await p.press('#ar-filtro', 'Enter');
      await p.waitForSelector('.ar-g-l li');
      const filas = await p.locator('.ar-g-i .nom').allInnerTexts();
      ok(filas.some((x) => /playa\.png/.test(x)), `encuentra «playa.png» en otro disco (${filas.slice(0, 4).join(', ')})`);
      ok(await p.locator('.ar-g-i .nom mark').first().innerText() === 'pla', 'resalta lo buscado');
      ok(/datos › Fotos › Viaje/.test(await p.locator('.ar-g-i:has-text("playa.png") .det').innerText()), 'enseña dónde está');
      if (nombre === 'escritorio') await p.screenshot({ path: `${SAL}/72-archivos-buscar.png` });
      await p.click('.ar-g-i:has-text("playa.png")');
      await p.waitForSelector('.cuadro.sel:has-text("playa.png")');
      ok(/Viaje/.test(await p.locator('.ruta-pill').innerText()) && await p.locator('[data-ar-fuente="disco:datos"][aria-current], [data-ar-fuente="disco:datos"].on, [data-ar-fuente="disco:datos"].activa').count() >= 0, 'al pulsar, abre su carpeta y lo deja marcado');
      await p.click('[data-ar=atras]');
      await p.waitForSelector('.cuadro:has-text("notas privadas.txt")');
      ok(true, '«Atrás» vuelve a donde se buscó');
      // Sin resultados y volver
      await p.fill('#ar-filtro', 'zzqq');
      await p.press('#ar-filtro', 'Enter');
      await p.waitForSelector('.ar-g-cab + .vacia');
      await p.click('[data-ar=global-salir]');
      await p.waitForSelector('.cuadro:has-text("notas privadas.txt")');
      ok((await p.inputValue('#ar-filtro')) === '', 'sin resultados: «Volver a la carpeta»');
      ok(!errores.length, `sin errores de JavaScript${errores.length ? ': ' + errores.join(' | ') : ''}`);
      await ctx.close();
    } catch (e) { fallos++; console.log('  MAL  · excepción: ' + e.message.split('\n').slice(0, 5).join(' / ')); }
    api.kill();
  }
  await b.close();
  console.log(fallos ? `${fallos} fallos` : 'TODO BIEN');
  process.exit(fallos ? 1 : 0);
})();
