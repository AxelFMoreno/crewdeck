// Vista previa en Archivos (ideas de Arke, ene-2027): fotos en la galería con zoom, JSON/Markdown/CSV en el visor de
// documentos, el modelo 3D y los comprimidos por dentro. En la caja:
//   NODE_PATH=$(npm root -g) node crewdeck/pruebas/prueba-archivos-visores.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const PUERTO = 18487, URL = `http://127.0.0.1:${PUERTO}`, SAL = '/salida/crewdeck-web';
const esperar = (ms) => new Promise((r) => setTimeout(r, ms));
(async () => {
  const api = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--listo', '--puerto', String(PUERTO), '--visores'], { stdio: 'ignore' });
  let fallos = 0;
  const ok = (c, t) => { if (!c) fallos++; console.log((c ? '  bien · ' : '  MAL  · ') + t); };
  try {
    for (let i = 0; i < 40; i++) { try { await fetch(URL + '/api/estado'); break; } catch { await esperar(250); } }
    require('fs').mkdirSync(SAL, { recursive: true });
    const b = await chromium.launch();
    for (const [nombre, disp] of [['escritorio', { viewport: { width: 1280, height: 900 } }], ['movil', devices['Pixel 7']]]) {
      console.log(`— ${nombre}`);
      const ctx = await b.newContext(disp), p = await ctx.newPage(), errores = [], csp = [];
      p.on('pageerror', (e) => errores.push(e.message));
      p.on('console', (m) => { if (/Content Security Policy|Refused to/i.test(m.text())) csp.push(m.text()); });
      await p.request.post(URL + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
      await p.goto(URL + '/#/archivos');
      await p.waitForSelector('[data-ar-fuente="disco:datos"]', { timeout: 15000 });
      await p.click('[data-ar-fuente="disco:datos"]');
      const abrir = async (n) => { await p.locator(`.cuadro:has-text("${n}") .ar-abrir`).first().click(); };
      await p.waitForSelector('.cuadro:has-text("Fotos")');
      await abrir('Fotos');
      await p.waitForSelector('.cuadro:has-text("bosque.png")');
      await abrir('bosque.png');
      await p.waitForSelector('.visor:not([hidden]) .visor-lienzo img[src*="bosque"]');
      ok(/2 \/ 3/.test(await p.locator('.visor .visor-cont').innerText()), 'foto: galería con zoom y las 3 de la carpeta');
      await p.keyboard.press('ArrowRight');
      await p.waitForSelector('.visor .visor-lienzo img[src*="mar"]');
      ok(true, 'foto: flecha a la siguiente');
      await p.keyboard.press('Escape');
      await p.waitForSelector('.visor', { state: 'hidden' });
      // Vista «Fotos por meses»
      await p.click('[data-ar-vista=fotos]');
      await p.waitForSelector('.ar-fotos .ar-f img');
      const meses = await p.locator('.ar-f-mes h4').allInnerTexts();
      ok(meses.length >= 1 && (await p.locator('.ar-f-anio').count()) >= 1 && await p.locator('.ar-f img').count() === 3, `fotos: agrupadas por mes y año (${meses.join(' | ').replace(/\n/g, ' ')})`);
      ok(await p.locator('.ar-f img').first().evaluate((i) => getComputedStyle(i).objectFit === 'contain'), 'fotos: enteras, sin recortar');
      await p.waitForTimeout(500);
      if (nombre === 'escritorio') await p.screenshot({ path: `${SAL}/67-archivos-fotos.png` }); else await p.screenshot({ path: `${SAL}/68-archivos-fotos-movil.png` });
      await p.locator('.ar-f .ar-abrir').first().click();
      await p.waitForSelector('.visor:not([hidden]) .visor-lienzo img');
      ok(/1 \/ 3/.test(await p.locator('.visor .visor-cont').innerText()), 'fotos: clic abre la galería en esa foto');
      await p.keyboard.press('Escape');
      await p.waitForSelector('.visor', { state: 'hidden' });
      await p.click('[data-ar-vista=cuadros]');
      await p.click('.ruta-pill [data-ar-ir="/"]');
      await p.waitForSelector('.cuadro:has-text("Visores")');
      await abrir('Visores');
      await p.waitForSelector('.cuadro:has-text("datos.json")');
      await abrir('datos.json');
      await p.waitForSelector('.dv:not([hidden]) .dv-cuerpo pre, .dv:not([hidden]) .dv-cuerpo .dv-cod', { timeout: 8000 });
      const js = await p.locator('.dv .dv-cuerpo').innerText();
      ok(/"discos": \[/.test(js) && /Ordenado/.test(await p.locator('.dv .dv-modos').innerText()), 'JSON: ordenado, con la pestaña «Original»');
      if (nombre === 'escritorio') await p.screenshot({ path: `${SAL}/64-archivos-json.png` });
      await p.keyboard.press('Escape');
      await p.waitForSelector('.dv', { state: 'hidden' });
      await abrir('lista.md');
      await p.waitForSelector('.dv:not([hidden]) .dv-cuerpo strong', { timeout: 8000 });
      ok(/Probar/.test(await p.locator('.dv .dv-cuerpo strong').first().innerText()), 'Markdown: se ve con formato');
      await p.keyboard.press('Escape');
      await p.waitForSelector('.dv', { state: 'hidden' });
      await abrir('tabla.csv');
      await p.waitForSelector('.dv:not([hidden]) .dv-cuerpo table', { timeout: 8000 });
      ok(await p.locator('.dv .dv-cuerpo table tr').count() === 3, 'CSV: en tabla');
      await p.keyboard.press('Escape');
      await p.waitForSelector('.dv', { state: 'hidden' });
      await abrir('modelo.glb');
      await p.waitForSelector('.ar-visor model-viewer', { timeout: 20000 });
      ok(true, 'modelo 3D: se abre en el visor 3D');
      await p.waitForTimeout(1500);
      if (nombre === 'escritorio') await p.screenshot({ path: `${SAL}/65-archivos-3d.png` });
      await p.click('.ar-visor [data-ar-dlg=cerrar]');
      await abrir('fotos-2026.zip');
      await p.waitForSelector('.ar-zip-l li', { timeout: 8000 });
      ok(/40 archivos/.test(await p.locator('.ar-zip-res').innerText()) && await p.locator('.ar-zip-l li').count() === 41, 'zip: lo que hay dentro, con el total');
      await p.fill('.ar-zip-q', 'IMG_0012');
      ok(await p.locator('.ar-zip-l li').count() === 1, 'zip: buscar dentro');
      if (nombre === 'escritorio') await p.screenshot({ path: `${SAL}/66-archivos-zip.png` });
      await p.click('.ar-visor [data-ar-dlg=cerrar]');
      ok(!csp.length, `sin bloqueos de CSP${csp.length ? ': ' + csp[0] : ''}`);
      ok(!errores.length, `sin errores de JavaScript${errores.length ? ': ' + errores.join(' | ') : ''}`);
      await ctx.close();
    }
    await b.close();
  } catch (e) { fallos++; console.log('  MAL  · excepción: ' + e.message); }
  api.kill();
  console.log(fallos ? `${fallos} fallos` : 'TODO BIEN');
  process.exit(fallos ? 1 : 0);
})();
