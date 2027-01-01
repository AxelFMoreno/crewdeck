// Estante de Archivos (ideas de Arke, ene-2027): juntar de varias carpetas y copiar o mover de una vez, con el panel
// de progreso (pausar, seguir, quitar). En la caja:
//   NODE_PATH=$(npm root -g) node crewdeck/pruebas/prueba-archivos-estante.cjs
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
  for (const [nombre, disp, puerto] of [['escritorio', { viewport: { width: 1280, height: 900 } }, 18490], ['movil', devices['Pixel 7'], 18491]]) {
    const api = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--listo', '--puerto', String(puerto), '--estante'], { stdio: 'ignore' });
    const U = `http://127.0.0.1:${puerto}`;
    try {
      for (let i = 0; i < 40; i++) { try { await fetch(U + '/api/estado'); break; } catch { await esperar(250); } }
      console.log(`— ${nombre}`);
      const ctx = await b.newContext(disp), p = await ctx.newPage(), errores = [];
      p.on('pageerror', (e) => errores.push(e.message));
      await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
      await p.goto(U + '/#/archivos');
      await p.waitForSelector('[data-ar-fuente="disco:datos"]', { timeout: 15000 });
      const fuente = async (id) => { await p.click(`[data-ar-fuente="${id}"]`); await p.waitForTimeout(300); };
      const entrar = async (n) => { await p.locator(`.cuadro:has-text("${n}") .ar-abrir`).first().click(); await p.waitForTimeout(250); };
      const marcar = async (n) => p.locator(`.cuadro:has-text("${n}") .ar-check`).first().check({ force: true });
      await fuente('disco:datos');
      await p.waitForSelector('.cuadro:has-text("Documentos")');
      ok(await p.locator('[data-ar=estante]').isHidden(), 'sin nada, el estante no se ve');
      await entrar('Documentos');
      await p.waitForSelector('.cuadro:has-text("notas.txt")');
      await marcar('notas.txt'); await marcar('informe.pdf');
      await p.click('.selbar [data-ar-acc=estante]');
      await p.waitForSelector('[data-ar=estante]:not([hidden])');
      ok((await p.locator('.ar-estante-n').innerText()) === '2', 'dos al estante');
      await p.click('.ruta-pill [data-ar-ir="/"]');
      await entrar('Fotos');
      await p.waitForSelector('.cuadro:has-text("mar.jpg")');
      await marcar('mar.jpg');
      await p.click('.selbar [data-ar-acc=estante]');
      await p.waitForFunction(() => document.querySelector('.ar-estante-n').textContent === '3');
      ok(true, 'y uno más desde otra carpeta: 3');
      // Fuente de solo lectura: no deja copiar ahí
      await fuente('carpeta:1');
      await p.click('[data-ar=estante]');
      await p.waitForSelector('.ar-est');
      ok(await p.locator('[data-est=copiar]').isDisabled() && await p.locator('.ar-est .dc-nota').isVisible(), 'en solo lectura, «Copiar aquí» está apagado');
      await p.click('.ar-dialogo [data-ar-dlg=cerrar]');
      // Copiar a Mi carpeta
      await fuente('personal');
      await p.waitForSelector('.cuadro:has-text("notas privadas.txt")');
      await p.click('[data-ar=estante]');
      await p.waitForSelector('.ar-est');
      ok(await p.locator('.ar-est-g').count() === 2 && await p.locator('.ar-est-l li').count() === 3, 'el estante agrupa por carpeta de origen');
      if (nombre === 'escritorio') await p.screenshot({ path: `${SAL}/70-archivos-estante.png` });
      await p.click('[data-est=copiar]');
      await p.waitForSelector('.ar-copias:not([hidden]) .ar-cp');
      await p.waitForSelector('.ar-cp-hecho', { timeout: 15000 });
      await p.waitForSelector('.cuadro:has-text("mar.jpg")');
      ok(await p.locator('.cuadro:has-text("notas.txt")').count() === 1 && await p.locator('[data-ar=estante]').isHidden(), 'copiados a Mi carpeta; el estante se vacía');
      await p.click('.ar-cp [data-cp-acc=detalle]');
      ok(await p.locator('.ar-cp-l li.e-hecho').count() === 3, 'el detalle lista los tres como hechos');
      await p.click('.ar-cp [data-cp-acc=quitar]');
      await p.waitForSelector('.ar-copias', { state: 'hidden' });
      ok(true, 'quitar la copia terminada de la lista');
      // Mover con pausa: Descargas/lento.bin → Fotos/Viaje
      await fuente('disco:datos');
      await entrar('Descargas');
      await p.waitForSelector('.cuadro:has-text("lento.bin")');
      await marcar('lento.bin');
      await p.click('.selbar [data-ar-acc=estante]');
      await p.click('.ruta-pill [data-ar-ir="/"]');
      await entrar('Fotos'); await entrar('Viaje');
      await p.click('[data-ar=estante]');
      await p.click('[data-est=mover]');
      await p.waitForSelector('.ar-cp [data-cp-acc=pausar]');
      await p.click('.ar-cp [data-cp-acc=pausar]');
      await p.waitForSelector('.ar-cp-pausado');
      const pausa = await p.locator('.ar-cp .sub-cab b').innerText();
      await p.waitForTimeout(2600);
      ok(/pausa/i.test(pausa) && await p.locator('.ar-cp-pausado').count() === 1, 'pausar: se queda en pausa');
      if (nombre === 'escritorio') await p.screenshot({ path: `${SAL}/71-archivos-copia-pausa.png` });
      await p.click('.ar-cp [data-cp-acc=seguir]');
      await p.waitForSelector('.ar-cp-hecho', { timeout: 15000 });
      await p.waitForSelector('.cuadro:has-text("lento.bin")');
      ok(true, 'seguir: termina y aparece en el destino');
      await p.click('.ruta-pill [data-ar-ir="/"]');
      await entrar('Descargas');
      await p.waitForSelector('.cuadro:has-text("guia.txt")');
      ok(await p.locator('.cuadro:has-text("lento.bin")').count() === 0, 'al mover, ya no está en el origen');
      ok(!errores.length, `sin errores de JavaScript${errores.length ? ': ' + errores.join(' | ') : ''}`);
      await ctx.close();
    } catch (e) { try { await b.contexts().at(-1).pages()[0].screenshot({ path: `${SAL}/fallo-estante.png` }); } catch {} fallos++; console.log('  MAL  · excepción: ' + e.message.split('\n').slice(0, 6).join(' / ')); }
    api.kill();
  }
  await b.close();
  console.log(fallos ? `${fallos} fallos` : 'TODO BIEN');
  process.exit(fallos ? 1 : 0);
})();
