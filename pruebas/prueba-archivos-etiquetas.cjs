// Etiquetas en Archivos (ideas de Arke, ene-2027). En la caja:
//   NODE_PATH=$(npm root -g) node crewdeck/pruebas/prueba-archivos-etiquetas.cjs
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
  for (const [nombre, disp, puerto] of [['escritorio', { viewport: { width: 1280, height: 900 } }, 18496], ['movil', devices['Pixel 7'], 18497]]) {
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
      await p.waitForSelector('.cuadro:has-text("Documentos")');
      await p.locator('.cuadro:has-text("Documentos") .ar-abrir').first().click();
      await p.waitForSelector('.cuadro:has-text("notas.txt")');
      for (const n of ['notas.txt', 'informe.pdf']) await p.locator(`.cuadro:has-text("${n}") .ar-check`).first().check({ force: true });
      await p.click('.selbar [data-ar-acc=etiquetas]');
      await p.waitForSelector('.ar-etq-form');
      await p.fill('.ar-etq-form [name=nueva]', 'Facturas');
      await p.click('.ar-etq-form [data-col=verde]');
      await p.click('.ar-etq-form [data-etq=crear]');
      ok(await p.locator('.ar-etq-chip.on:has-text("Facturas")').count() === 1, 'crear una etiqueta la deja puesta');
      if (nombre === 'escritorio') await p.screenshot({ path: `${SAL}/74-archivos-etiquetar.png` });
      await p.click('.ar-etq-form [type=submit]');
      await p.waitForSelector('.cuadro:has-text("notas.txt") .ar-etq .c-verde');
      ok(await p.locator('.cuadro .ar-etq').count() === 2, 'puntos de color en los dos');
      await p.waitForSelector('[data-ar-etq="Facturas"]');
      ok(/Facturas\s*2/.test(await p.locator('[data-ar-etq="Facturas"]').textContent()), 'la etiqueta aparece en la barra lateral con su cuenta');
      // Uno solo: quitarla de informe.pdf («medio» cuando hay de los dos)
      await p.locator('.cuadro:has-text("informe.pdf") .ar-check').first().check({ force: true });
      await p.locator('.cuadro:has-text("presupuesto.csv") .ar-check').first().check({ force: true });
      await p.click('.selbar [data-ar-acc=etiquetas]');
      await p.waitForSelector('.ar-etq-chip.medio');
      ok(true, 'con uno que la tiene y otro que no, la etiqueta sale a medias');
      await p.click('.ar-dialogo [data-ar-dlg=cerrar]');
      await p.click('.selbar [data-ar-acc=ninguno]');
      // Vista de la etiqueta desde otra carpeta
      await p.click('.ruta-pill [data-ar-ir="/"]');
      await p.waitForSelector('.cuadro:has-text("Fotos")');
      await p.click('[data-ar-etq="Facturas"]');
      await p.waitForSelector('.ar-g-l li');
      ok(await p.locator('.ar-g-l li').count() === 2 && /2 con la etiqueta «Facturas»/.test(await p.locator('.ar-g-tit b').innerText()), 'la etiqueta enseña sus dos archivos');
      await p.click('[data-ar=etq-color][data-color=azul]');
      await p.waitForSelector('[data-ar-etq="Facturas"] .c-azul');
      ok(true, 'cambiar el color');
      if (nombre === 'escritorio') await p.screenshot({ path: `${SAL}/75-archivos-etiqueta.png` });
      await p.click('.ar-g-i:has-text("notas.txt")');
      await p.waitForSelector('.cuadro.sel:has-text("notas.txt")');
      ok(/Documentos/.test(await p.locator('.ruta-pill').innerText()), 'pulsar un resultado abre su carpeta');
      await p.click('[data-ar-etq="Facturas"]');
      await p.waitForSelector('[data-ar=etq-borrar]');
      await p.click('[data-ar=etq-borrar]');
      await p.click('[data-ar=etq-borrar]');
      await p.waitForSelector('[data-ar-etq="Facturas"]', { state: 'detached' });
      ok(await p.locator('.cuadro .ar-etq').count() === 0, 'borrar la etiqueta (con doble pulsación) la quita de todo');
      ok(!errores.length, `sin errores de JavaScript${errores.length ? ': ' + errores.join(' | ') : ''}`);
      await ctx.close();
    } catch (e) { fallos++; console.log('  MAL  · excepción: ' + e.message.split('\n').slice(0, 5).join(' / ')); }
    api.kill();
  }
  await b.close();
  console.log(fallos ? `${fallos} fallos` : 'TODO BIEN');
  process.exit(fallos ? 1 : 0);
})();
