// Renombrar en lote y deshacer/rehacer en Archivos (ideas de Arke, ene-2027). En la caja:
//   NODE_PATH=$(npm root -g) node crewdeck/pruebas/prueba-archivos-lote.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const PUERTO = 18488, URL = `http://127.0.0.1:${PUERTO}`, SAL = '/salida/crewdeck-web';
const esperar = (ms) => new Promise((r) => setTimeout(r, ms));
(async () => {
  let fallos = 0;
  const ok = (c, t) => { if (!c) fallos++; console.log((c ? '  bien · ' : '  MAL  · ') + t); };
  require('fs').mkdirSync(SAL, { recursive: true });
  const b = await chromium.launch();
  for (const [nombre, disp, puerto] of [['escritorio', { viewport: { width: 1280, height: 900 } }, PUERTO], ['movil', devices['Pixel 7'], PUERTO + 1]]) {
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
      const nombres = async () => (await p.locator('#ar-cuerpo .cuadro .nom').allInnerTexts()).sort();
      // Seleccionar las tres fotos
      for (const n of ['atardecer.png', 'bosque.png', 'mar.jpg']) await p.locator(`.cuadro:has-text("${n}") .ar-check`).check({ force: true });
      await p.click('.selbar [data-ar-acc=lote]');
      await p.waitForSelector('.ar-lote');
      ok(await p.locator('.ar-lote [type=submit]').isDisabled(), 'sin cambios, el botón está apagado');
      await p.click('.ar-lote [data-lote=numerar]');
      await p.fill('.ar-lote [name=base]', 'Vacaciones');
      const prev = await p.locator('.ar-lote-prev .a').allInnerTexts();
      ok(prev.join('|') === 'Vacaciones 001.png|Vacaciones 002.png|Vacaciones 003.jpg', `numerar: vista previa (${prev.join(', ')})`);
      await p.click('.ar-lote [data-lote=reemplazar]');
      await p.fill('.ar-lote [name=buscar]', 'o');
      await p.fill('.ar-lote [name=poner]', '');
      await p.click('.ar-lote [data-lote=anadir]');
      await p.fill('.ar-lote [name=antes]', '../');
      ok(await p.locator('.ar-lote-prev li.mal').count() === 3 && await p.locator('.ar-lote [type=submit]').isDisabled(), 'un nombre con «/» se marca y no deja seguir');
      await p.fill('.ar-lote [name=antes]', '2026 - ');
      ok(/Renombrar 3/.test(await p.locator('.ar-lote [type=submit]').innerText()), 'añadir delante: «Renombrar 3»');
      if (nombre === 'escritorio') await p.screenshot({ path: `${SAL}/69-archivos-lote.png` });
      await p.click('.ar-lote [type=submit]');
      await p.waitForSelector('.cuadro:has-text("2026 - bosque.png")');
      ok((await nombres()).filter((n) => n.startsWith('2026 - ')).length === 3, 'renombrados los tres');
      ok(await p.locator('[data-ar=deshacer]').isVisible() && !(await p.locator('[data-ar=deshacer]').isDisabled()), 'aparece «Deshacer»');
      await p.click('[data-ar=deshacer]');
      await p.waitForSelector('.cuadro:has-text("bosque.png"):not(:has-text("2026"))');
      ok(!(await nombres()).some((n) => n.startsWith('2026 - ')), 'deshacer devuelve los nombres');
      await p.click('[data-ar=rehacer]');
      await p.waitForSelector('.cuadro:has-text("2026 - bosque.png")');
      ok(true, 'rehacer los vuelve a cambiar');
      await p.locator('#ar-cuerpo').focus();
      await p.keyboard.press('Control+z');
      await p.waitForSelector('.cuadro:has-text("bosque.png"):not(:has-text("2026"))');
      ok(true, 'Ctrl+Z deshace');
      // Mover y deshacer
      await p.locator('.cuadro:has-text("mar.jpg") .ar-check').check({ force: true });
      await p.click('.selbar [data-ar-acc=mover]');
      await p.waitForSelector('.ar-mv-c:has-text("Viaje")');
      await p.click('.ar-mv-c:has-text("Viaje")');
      await p.click('[data-ar-mv=aqui]:not([disabled])');
      await p.waitForSelector('.cuadro:has-text("mar.jpg")', { state: 'detached' });
      await p.click('[data-ar=deshacer]');
      await p.waitForSelector('.cuadro:has-text("mar.jpg")');
      ok(true, 'deshacer un movimiento lo devuelve a su carpeta');
      ok(!errores.length, `sin errores de JavaScript${errores.length ? ': ' + errores.join(' | ') : ''}`);
      await ctx.close();
    } catch (e) { fallos++; console.log('  MAL  · excepción: ' + e.message.split('\n')[0]); }
    api.kill();
  }
  await b.close();
  console.log(fallos ? `${fallos} fallos` : 'TODO BIEN');
  process.exit(fallos ? 1 : 0);
})();
