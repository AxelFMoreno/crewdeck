// Memoria (pendientes plegables, 31-dic) y Notas (importar .md con imágenes, imagen en el editor).
// En la caja: NODE_PATH=$(npm root -g) node crewdeck/pruebas/prueba-memoria-notas.cjs   (arranca la API falsa)
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const zlib = require('zlib');
const PUERTO = 18482, URL = `http://127.0.0.1:${PUERTO}`, SAL = '/salida/crewdeck-web';
const esperar = (ms) => new Promise((r) => setTimeout(r, ms));

// PNG de 40×24 de un solo color, hecho a mano (sin depender de archivos).
function png(w, h, [r, g, b]) {
  const crc = (buf) => { let c = ~0; for (const x of buf) { c ^= x; for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xEDB88320 & -(c & 1)); } return ~c >>> 0; };
  const trozo = (t, d) => { const l = Buffer.alloc(4); l.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crc(td)); return Buffer.concat([l, td, c]); };
  const ih = Buffer.alloc(13); ih.writeUInt32BE(w, 0); ih.writeUInt32BE(h, 4); ih[8] = 8; ih[9] = 2;
  const filas = Buffer.concat(Array.from({ length: h }, () => Buffer.concat([Buffer.from([0]), Buffer.from(Array.from({ length: w }, () => [r, g, b]).flat())])));
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]), trozo('IHDR', ih), trozo('IDAT', zlib.deflateSync(filas)), trozo('IEND', Buffer.alloc(0))]);
}

(async () => {
  const api = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--listo', '--puerto', String(PUERTO)], { stdio: 'ignore' });
  let fallos = 0;
  const ok = (c, t) => { if (!c) fallos++; console.log((c ? '  bien · ' : '  MAL  · ') + t); };
  try {
    for (let i = 0; i < 40; i++) { try { await fetch(URL + '/api/estado'); break; } catch { await esperar(250); } }
    require('fs').mkdirSync(SAL, { recursive: true });
    const b = await chromium.launch(), errores = [];
    for (const [nombre, disp] of [['escritorio', { viewport: { width: 1280, height: 860 } }], ['movil', devices['Pixel 7']]]) {
      console.log(nombre);
      const ctx = await b.newContext(disp), p = await ctx.newPage();
      p.on('pageerror', (e) => errores.push(e.message));
      ok((await p.request.post(URL + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } })).ok(), 'sesión');
      await p.goto(URL + '/#/memoria');
      await p.waitForSelector('#me-pend-t', { timeout: 15000 });
      await p.waitForTimeout(600);
      ok(await p.locator('#me-pend-l').isHidden(), 'pendientes plegados al entrar');
      await p.screenshot({ path: `${SAL}/40-memoria-plegada-${nombre}.png` });
      await p.click('#me-pend-t');
      await p.waitForTimeout(300);
      ok(await p.locator('details.me-pg-hoy[open] .me-p').count() >= 1, 'desplegados: el grupo «Hoy» abierto');
      await p.click('details.me-pg-vencido > summary');
      await p.waitForTimeout(200);
      const f = p.locator('details.me-pg-vencido .me-p-fila').first();
      await f.click();
      ok(await f.getAttribute('aria-expanded') === 'true', 'tocar un pendiente lo muestra entero');
      await p.screenshot({ path: `${SAL}/41-memoria-pendientes-${nombre}.png` });

      // Memoria con el diseño de Notas: lista con buscador y carpetas, documento con barra.
      await p.click('#me-pend-t'); await p.waitForTimeout(200);
      ok(await p.locator('#me-nuevo').isVisible() && await p.locator('#me-chips .nt-chip').count() >= 2, 'Memoria: «Nuevo archivo» a la vista y carpetas en fichas');
      await p.screenshot({ path: `${SAL}/57-memoria-lista-${nombre}.png` });
      await p.fill('#me-q', 'ideas');
      await p.waitForTimeout(200);
      ok(await p.locator('.me-plano .me-arch').count() === 1 && await p.locator('.me-plano mark').count() >= 1, 'Memoria: buscar archivos (resaltado)');
      await p.fill('#me-q', '');
      await p.locator('#me-chips [data-carpeta="proyectos"]').click();
      ok(await p.locator('.me-arch').count() >= 1 && await p.locator('.me-arch[data-ruta="equipos.md"]').count() === 0, 'Memoria: la ficha de carpeta filtra la lista');
      await p.locator('#me-chips [data-carpeta=""]').click();
      await p.click('.me-arch[data-ruta="decisiones.md"]');
      await p.waitForSelector('#me-panel .nt-md table');
      ok(await p.locator('.me-barra h2').innerText() === 'decisiones.md', 'Memoria: barra con el nombre del archivo');
      if (nombre === 'movil') ok(await p.locator('.me-lat').isHidden() && await p.locator('[data-me="volver"]').isVisible(), 'Memoria en el celular: el archivo ocupa la pantalla, con flecha para volver');
      await p.screenshot({ path: `${SAL}/58-memoria-doc-${nombre}.png` });
      await p.click('#me-t-editar');
      await p.waitForSelector('#me-ed textarea');
      ok(await p.locator('button[form=me-ed]').isVisible(), 'Memoria: Guardar en la barra al editar');
      await p.screenshot({ path: `${SAL}/59-memoria-editar-${nombre}.png` });
      await p.click('#me-t-ver');
      if (nombre === 'movil') { await p.click('[data-me="volver"]'); ok(await p.locator('.me-lat').isVisible(), 'Memoria: volver a la lista'); }

      // Notas: importar dos .md (uno con cabecera de la app vieja y su imagen) y ver la imagen.
      await p.goto(URL + '/#/notas');
      await p.waitForSelector('.nt-item', { timeout: 15000 });
      await p.waitForTimeout(400);
      await p.screenshot({ path: `${SAL}/44-notas-lista-${nombre}.png` });
      ok(await p.locator('.nt-nueva').isVisible(), 'botón «Nueva nota» a la vista');
      ok(await p.locator('.nt-fl-der').isVisible() && await p.locator('.nt-fl-izq').isHidden(), 'carpetas: flecha a la derecha (hay más), ninguna a la izquierda');
      await p.click('.nt-fl-der');
      await p.waitForTimeout(600);
      ok(await p.locator('#nt-chips').evaluate((x) => x.scrollLeft) > 0 && await p.locator('.nt-fl-izq').isVisible(), 'la flecha mueve las carpetas y aparece la de la izquierda');
      await p.screenshot({ path: `${SAL}/47-notas-flechas-${nombre}.png`, clip: { x: 0, y: 0, width: Math.min(700, p.viewportSize().width), height: 260 } });
      await p.click('.nt-fl-izq');
      await p.waitForTimeout(600);
      await p.click('[data-nt="menu"]');
      await p.click('#nt-menu [data-nt="importar"]');
      await p.waitForSelector('.nt-imp input[type=file]');
      const mdA = `---\ncreada: 2026-12-29 10:45\nactualizada: 2026-12-29 10:45\ntags: [red, vpn]\n---\n# Tailscale ${nombre}\n\nTexto con imagen:\n\n![pantalla](imagenes/pantalla-${nombre}-1a2b.png)\n`;
      await p.setInputFiles('.nt-imp input[type=file]', [
        { name: `Tailscale ${nombre}.md`, mimeType: 'text/markdown', buffer: Buffer.from(mdA) },
        { name: `Otra ${nombre}.md`, mimeType: 'text/markdown', buffer: Buffer.from('Solo texto.\n') },
        { name: `pantalla-${nombre}-1a2b.png`, mimeType: 'image/png', buffer: png(40, 24, [120, 90, 220]) },
      ]);
      await p.click('.nt-imp button[type=submit]');
      await p.waitForSelector('.nt-imp-res:not([hidden])', { timeout: 10000 });
      const res = await p.locator('.nt-imp-res').innerText();
      ok(/Entraron 2 notas y 1 imágenes/.test(res), 'importar: 2 notas y 1 imagen (' + res.replace(/\s+/g, ' ') + ')');
      await p.screenshot({ path: `${SAL}/42-notas-importar-${nombre}.png` });
      await p.click('.nt-imp [data-bk-dlg="cerrar"]');
      await p.waitForTimeout(300);
      await p.locator('.nt-lista').getByText(`Tailscale ${nombre}`).first().click();
      await p.waitForSelector('#nt-doc img.md-img', { timeout: 10000 });
      await p.locator('#nt-doc img.md-img').scrollIntoViewIfNeeded();
      await p.waitForFunction(() => { const i = document.querySelector('#nt-doc img.md-img'); return i && i.complete && i.naturalWidth > 0; }, null, { timeout: 8000 }).catch(() => {});
      const ancho = await p.locator('#nt-doc img.md-img').evaluate((i) => i.complete ? i.naturalWidth : -1);
      ok(ancho === 40, 'la imagen de la nota importada se ve (' + ancho + ' px)');
      ok(/vpn/.test(await p.locator('#nt-doc').innerText()), 'las etiquetas (tags) pasaron');
      if (nombre === 'movil') ok(await p.locator('.nt-lat').isHidden() && await p.locator('[data-nt="volver"]').isVisible(), 'celular: la nota ocupa la pantalla, con flecha para volver');
      await p.screenshot({ path: `${SAL}/43-notas-imagen-${nombre}.png` });
      // Visor de fotos: abrir, acercar, cerrar con Esc (o la X).
      await p.click('#nt-doc img.md-img');
      await p.waitForSelector('.visor:not([hidden])', { timeout: 5000 });
      await p.click('.visor [data-v="real"]');
      await p.waitForTimeout(300);
      ok(/100 %/.test(await p.locator('.visor-pct').innerText()), 'visor: tamaño real (100 %)');
      await p.click('.visor [data-v="girar"]');
      await p.waitForTimeout(250);
      ok(/rotate\(90deg\)/.test(await p.locator('.visor-lienzo img').getAttribute('style')), 'visor: girar');
      await p.screenshot({ path: `${SAL}/45-notas-visor-${nombre}.png` });
      await p.keyboard.press('Escape');
      await p.waitForTimeout(300);
      ok(await p.locator('.visor').isHidden() && /#\/notas\/\d+/.test(p.url()), 'Esc cierra el visor y sigue en la nota');
      // Añadir imagen desde el editor.
      await p.click('[data-nt="editar"]');
      ok(/Editando/.test(await p.locator('.nt-barra small').innerText()) && await p.locator('.nt-barra .nt-guardar').isVisible(), 'editar: barra con «Editando», Cancelar y Guardar');
      await p.waitForSelector('[data-nt-img]', { state: 'attached' });
      await p.setInputFiles('[data-nt-img]', { name: 'Captura Nueva.png', mimeType: 'image/png', buffer: png(30, 20, [40, 180, 120]) });
      await p.waitForFunction(() => /!\[captura nueva\]\(imagenes\/captura-nueva\.png\)/.test(document.querySelector('#nt-cuerpo').value), null, { timeout: 8000 });
      ok(true, 'añadir imagen pone su Markdown en el texto');
      await p.screenshot({ path: `${SAL}/46-notas-editar-${nombre}.png` });
      await p.click('.nt-barra .nt-guardar');
      await p.waitForSelector('#nt-doc .nt-info', { timeout: 8000 });
      ok(await p.locator('#nt-doc img.md-img').count() === 2, 'guardada con las dos imágenes');
      await ctx.close();
    }
    ok(!errores.length, 'sin errores de JavaScript' + (errores.length ? ': ' + errores.join(' | ') : ''));
    await b.close();
  } catch (e) { fallos++; console.log('  MAL  · ' + e.message); }
  api.kill();
  console.log(fallos ? `${fallos} fallos` : 'TODO BIEN');
  process.exit(fallos ? 1 : 0);
})();
