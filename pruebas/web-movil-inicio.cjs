// Inicio en el teléfono, Historial de solicitudes y menú de abajo sin Chat (1-ene-2027). También: Notas con el color del tema.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node crewdeck/pruebas/web-movil-inicio.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path'), fs = require('fs');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), '--listo', '--usuarios', ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
let fallos = 0;
const ok = (c, t) => { if (!c) fallos++; console.log((c ? '  bien · ' : '  MAL  · ') + t); };

(async () => {
  fs.mkdirSync(SAL, { recursive: true });
  const s = await falsa(8971, ['--solicitudes', '--monitoreo', '--respaldos', '--accesos']);
  const b = await chromium.launch(), errores = [];
  const abrir = async (ruta, tema, opc = devices['Pixel 7']) => {
    const c = await b.newContext(opc), p = await c.newPage(), u = 'http://localhost:8971';
    p.on('pageerror', (e) => errores.push(e.message));
    await p.request.post(u + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    await p.goto(u + ruta);
    if (tema) { await p.waitForSelector('#contenido'); await p.evaluate((t) => { document.documentElement.dataset.tema = t; }, tema); }
    return { c, p };
  };
  try {
    console.log('— Inicio en el teléfono');
    let { c, p } = await abrir('/#/inicio');
    await p.waitForSelector('.im-hero b');
    await p.waitForTimeout(1500);
    ok(await p.locator('.im').count() === 1, 'Inicio del teléfono (no el de escritorio)');
    ok(/avisos?|orden|solicitud/i.test(await p.locator('.im-hero b').first().innerText()), 'tarjeta de estado con título');
    ok(await p.locator('.im-cifras a').count() === 3, 'tres cifras: avisos, respaldo, solicitudes');
    ok(await p.locator('.im-pend').count() === 1 && /pide permiso/.test(await p.locator('.im-pend').innerText()), 'la solicitud pendiente, con «Revisar»');
    ok(await p.locator('#im-serv .im-barra').count() === 3, 'este servidor: CPU, RAM y temperatura');
    const abajo = await p.locator('nav.abajo a').evaluateAll((l) => l.map((a) => a.dataset.ruta));
    ok(JSON.stringify(abajo) === JSON.stringify(['inicio', 'archivos', 'solicitudes']), 'menú de abajo sin Chat: ' + abajo.join(','));
    ok(await p.locator('nav.abajo a[data-ruta="solicitudes"] .nav-pend').count() === 1, 'Solicitudes lleva el número de pendientes');
    await p.screenshot({ path: SAL + '/310-inicio-movil.png', fullPage: true });
    await c.close();

    console.log('— Historial de solicitudes');
    ({ c, p } = await abrir('/#/solicitudes'));
    await p.waitForSelector('.sol-lista .sol');
    ok((await p.locator('#titulo').innerText()) === 'Historial de solicitudes', 'título');
    ok(await p.locator('.sol-pend [data-ap="aprobar"]').count() === 1, 'la pendiente arriba, con Aprobar y Rechazar como en el chat');
    const txt = await p.locator('.sol-lista').innerText();
    ok(/Pidió/.test(txt) && /Cuándo/.test(txt) && /Decidió/.test(txt) && /Para qué/.test(txt), 'quién, cuándo, quién decidió y para qué');
    ok(/Primero haz inventario/.test(txt), 'el comentario de la rechazada');
    ok(/sin preguntar|Aprobada|aprobada/.test(txt), 'incluye lo que se ejecutó por reglas o ventana');
    await p.locator('[data-sol-f="fallida"]').click();
    ok((await p.locator('.sol-lista .sol').count()) >= 1 && (await p.locator('.sol-lista .sol-est.mal').count()) === (await p.locator('.sol-lista .sol').count()), 'filtro: solo las fallidas');
    await p.locator('[data-sol-f="todas"]').click();
    await p.fill('.sol-buscar input', 'jellyfin');
    ok((await p.locator('.sol-lista .sol').count()) === 1, 'buscar por texto');
    await p.fill('.sol-buscar input', '');
    const res = p.locator('details.sol-res').first();
    await res.locator('summary').click();
    ok(await res.evaluate((d) => d.open) && /código 0/.test(await res.innerText()), 'Resultado se despliega con el código de cada orden');
    await p.screenshot({ path: SAL + '/311-solicitudes-movil.png', fullPage: true });
    await c.close();

    console.log('— Temas');
    ({ c, p } = await abrir('/#/solicitudes', 'claro'));
    await p.waitForSelector('.sol-lista .sol');
    const fondo = await p.evaluate(() => getComputedStyle(document.querySelector('.sol')).backgroundColor);
    ok(fondo === 'rgb(255, 255, 255)', 'en el tema Claro las tarjetas son claras (' + fondo + ')');
    await p.screenshot({ path: SAL + '/312-solicitudes-claro.png', fullPage: false });
    await c.close();
    ({ c, p } = await abrir('/#/notas', 'bosque'));
    await p.waitForTimeout(1500);
    const rosa = await p.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--nt-rosa').trim());
    const acento = await p.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--acento').trim());
    ok(rosa && !/e879a6/i.test(rosa), 'Notas ya no usa el rosa fijo (--nt-rosa = ' + rosa + ', acento ' + acento + ')');
    await p.screenshot({ path: SAL + '/313-notas-bosque.png', fullPage: false });
    await c.close();

    console.log('— Escritorio');
    ({ c, p } = await abrir('/#/inicio', null, { viewport: { width: 1280, height: 900 } }));
    await p.waitForTimeout(1500);
    ok(await p.locator('.im').count() === 0 && await p.locator('#tarjetas-sistema').count() === 1, 'en el ordenador, el Inicio de siempre');
    ok(await p.locator('.lado a[data-ruta="solicitudes"]').count() === 1 && await p.locator('.lado a[data-ruta="historial"]').count() === 0, 'en el menú lateral: «Historial de solicitudes» en vez de «Historial»');
    await c.close();
    ok(!errores.length, 'sin errores de JavaScript' + (errores.length ? ': ' + errores.slice(0, 3).join(' | ') : ''));
  } catch (e) { fallos++; console.log('  MAL  · ' + e.message); } finally { await b.close(); s.kill(); }
  console.log(fallos ? `FALLOS: ${fallos}` : 'TODO BIEN');
  process.exit(fallos ? 1 : 0);
})();
