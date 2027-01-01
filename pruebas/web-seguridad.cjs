// Modo blindado, TPM y avisos de seguridad en la web (DISENO §6.1–6.3), con la API falsa y un navegador de verdad:
// banner rojo y «Marcar como revisado», Ajustes → Seguridad, activar el blindado (pide contraseña), activar el TPM con
// el aviso (casilla), 24 palabras, hoja imprimible (@media print), confirmar 3 palabras, y el modo bloqueado con las 24
// palabras. Deja capturas en SALIDA.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-seg node pruebas/web-seguridad.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-seg';
require('fs').mkdirSync(SAL, { recursive: true });
const CLAVE = 'prueba1234';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
let fallos = 0;
const ok = (c, t) => { if (!c) fallos++; console.log((c ? '  bien · ' : '  MAL  · ') + t); };
(async () => {
  const s = await falsa(8893, ['--listo', '--usuarios', '--seguridad-alerta']), s2 = await falsa(8894, ['--listo', '--usuarios', '--seguridad-bloqueado']);
  const b = await chromium.launch(), errores = [];
  const nueva = async (U, opc) => { const c = await b.newContext(opc), p = await c.newPage(); p.on('pageerror', (e) => errores.push(e.message)); p.on('dialog', (d) => d.accept()); await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: CLAVE } }); return [c, p]; };
  const foto = async (p, n, t = 300, full = false) => { await p.waitForTimeout(t); const d = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (d > 0) errores.push(`${n}: se sale ${d}px`); await p.screenshot({ path: `${SAL}/${n}.png`, fullPage: full }); };
  const identidad = async (p) => { await p.waitForSelector('.id-capa form'); await p.fill('.id-capa form input[type=password]', CLAVE); await p.click('.id-capa form [type=submit]'); };
  const U = 'http://localhost:8893', pc = { viewport: { width: 1280, height: 900 } };

  console.log('-- banner rojo');
  let [c, p] = await nueva(U, pc);
  await p.goto(U + '/#/inicio'); await p.waitForSelector('#seg-banner:not([hidden])', { timeout: 10000 });
  const txt = await p.textContent('#seg-banner');
  ok(/Alerta de seguridad/.test(txt) && /Se impidió abrir/.test(txt) && /y 2 más/.test(txt), `banner rojo con el último aviso: ${txt.replace(/\s+/g, ' ').slice(0, 110)}`);
  await foto(p, '01-banner-rojo');
  await p.click('#seg-banner a'); await p.waitForSelector('#aj-seg-c .seg-lista');
  ok((await p.locator('#aj-seg-c .seg-ev').count()) === 3, 'el historial tiene los 3 avisos');
  ok(/3 veces/.test(await p.textContent('#aj-seg-c .seg-lista')), 'los repetidos salen agrupados («3 veces»)');
  await p.locator('#aj-seg').scrollIntoViewIfNeeded(); await foto(p, '02-ajustes-seguridad');
  await p.click('#seg-banner [data-seg-b=revisado]'); await p.waitForSelector('#seg-banner[hidden]', { state: 'attached', timeout: 5000 });
  ok(await p.locator('#seg-banner').isHidden(), '«Marcar como revisado» quita el banner');

  console.log('-- activar el blindado');
  await p.click('[data-seg=blindado-on]');
  ok(/No se puede desactivar hasta reiniciar/.test(await p.textContent('#aj-seg-c')), 'explica que ptrace_scope=3 no se deshace hasta reiniciar');
  ok(/sudo crewdeck blindado desactivar/.test(await p.textContent('#aj-seg-c')), 'y la salida de emergencia');
  await p.click('[data-seg=blindado-confirmar]'); await identidad(p);
  await p.waitForSelector('#seg-chip .chip.bien'); ok(true, 'activado tras confirmar la contraseña');

  console.log('-- cuotas por agente en la bóveda');
  await p.waitForSelector('#seg-cuotas');
  ok(/Sin cuotas/.test(await p.textContent('#aj-seg-c')) && /se creó antes de las cuotas/.test(await p.textContent('#aj-seg-c')), 'bóveda de antes: «Sin cuotas» y explica que para los agentes un momento');
  await p.fill('#seg-cuotas [name=mb]', '500'); await p.click('#seg-cuotas [type=submit]');
  ok(/de 0 a 100/.test(await p.textContent('#seg-cuotas .error')), 'no deja más de 100 MB');
  await p.fill('#seg-cuotas [name=mb]', '10'); await p.click('#seg-cuotas [type=submit]'); await identidad(p);
  await p.waitForSelector('.seg-cuotas li');
  ok((await p.locator('.seg-cuotas li').count()) === 2 && /10 MB por agente/.test(await p.textContent('#aj-seg-c')), 'activadas: 10 MB por agente y el uso de cada cuenta');
  ok((await p.locator('.seg-cuota-barra.llena').count()) === 1, 'la cuenta casi llena sale en rojo');
  await p.locator('#seg-cuotas').scrollIntoViewIfNeeded(); await foto(p, '02b-cuotas');
  const [cm, pm] = await nueva(U, { ...devices['iPhone 13'] });
  await pm.goto(U + '/#/ajustes/seguridad'); await pm.waitForSelector('.seg-cuotas li');
  await pm.locator('.seg-cuotas').scrollIntoViewIfNeeded(); await foto(pm, '02c-cuotas-movil');
  await cm.close();

  console.log('-- activar el TPM');
  await p.click('[data-seg=tpm-on]');
  ok((await p.locator('#aj-seg-c .seg-aviso p').count()) === 6, 'la caja de activación enseña el aviso entero (6 líneas)');
  ok(/respaldo cifrado/.test(await p.textContent('#aj-seg-c .dc-nota')), 'recomienda hacer un respaldo cifrado antes');
  ok(await p.locator('[data-seg=tpm-generar]').isDisabled(), 'sin marcar la casilla no deja seguir');
  await p.check('[data-seg-acepto]');
  await p.locator('#aj-seg-c .seg-paso').scrollIntoViewIfNeeded(); await foto(p, '03-tpm-activacion-aviso');
  await p.click('[data-seg=tpm-generar]'); await identidad(p);
  await p.waitForSelector('.seg-palabras-lista li');
  const pal = await p.$$eval('.seg-palabras-lista li span', (l) => l.map((x) => x.textContent));
  ok(pal.length === 24, '24 palabras en pantalla');
  ok((await p.locator('#hoja-clave').count()) === 0, 'la hoja imprimible no está en la página hasta imprimir');
  await p.locator('#aj-seg-c .seg-paso').scrollIntoViewIfNeeded(); await foto(p, '04-tpm-palabras');
  await p.evaluate(() => window.dispatchEvent(new Event('beforeprint')));
  ok((await p.locator('#hoja-clave').count()) === 1, 'al imprimir (también con Ctrl+P) se monta la hoja');
  await p.emulateMedia({ media: 'print' });
  ok(await p.locator('#hoja-clave').isVisible() && await p.locator('#raiz').isHidden(), 'al imprimir solo sale la hoja');
  const hoja = await p.textContent('#hoja-clave');
  ok(/crewdeck-casa/.test(hoja) && /Importante: si pierdes esta clave/.test(hoja) && (await p.locator('#hoja-clave svg').count()) === 1, 'la hoja lleva nombre del servidor, aviso y QR');
  await p.setViewportSize({ width: 794, height: 1123 }); await foto(p, '05-hoja-imprimible', 200, true);
  await p.pdf({ path: `${SAL}/05-hoja-imprimible.pdf`, format: 'A4' }).catch(() => {});
  await p.emulateMedia({ media: 'screen' }); await p.setViewportSize({ width: 1280, height: 900 });
  await p.evaluate(() => window.dispatchEvent(new Event('afterprint')));
  ok((await p.locator('#hoja-clave').count()) === 0, 'tras imprimir la hoja se quita');
  await p.click('[data-seg=guardada]'); await p.waitForSelector('#seg-conf');
  const pos = await p.$$eval('#seg-conf input', (l) => l.map((x) => +x.name.slice(1)));
  ok(pos.length === 3, `pide 3 palabras (${pos.join(', ')})`);
  for (const n of pos) await p.fill(`#seg-conf [name=p${n}]`, 'mal');
  await p.click('#seg-conf [type=submit]'); await p.waitForSelector('#seg-conf .error:not([hidden])');
  ok(/no coincide/.test(await p.textContent('#seg-conf .error')), 'con una palabra mal, no activa');
  for (const n of pos) await p.fill(`#seg-conf [name=p${n}]`, pal[n - 1].normalize('NFD').replace(/[̀-ͯ]/g, ''));
  await p.click('#seg-conf [type=submit]'); await p.waitForSelector('#aj-seg-c [data-seg=tpm-regenerar]');
  ok((await p.locator('#hoja-clave').count()) === 0, 'activado; la hoja se quita de la página');
  ok((await p.locator('#aj-seg-c .seg-aviso p').count()) === 6, 'mientras el TPM esté activo, Ajustes enseña el aviso');
  await p.locator('#aj-seg').scrollIntoViewIfNeeded(); await foto(p, '06-ajustes-tpm-activo');

  console.log('-- salir sin terminar no deja las palabras');
  await p.click('[data-seg=tpm-regenerar]'); await p.check('[data-seg-acepto]');
  await p.click('[data-seg=tpm-generar]'); await identidad(p);
  await p.waitForSelector('.seg-palabras-lista li');
  const pal2 = await p.$$eval('.seg-palabras-lista li span', (l) => l.map((x) => x.textContent));
  await p.click('[data-seg=imprimir]').catch(() => {});
  await p.evaluate(() => { location.hash = '#/inicio'; });
  await p.waitForTimeout(500);
  const html = await p.evaluate(() => document.body.innerHTML);
  ok((await p.locator('#hoja-clave').count()) === 0 && !pal2.slice(0, 6).every((w) => html.includes(w)), 'al irse a otra página, ni la hoja ni las palabras siguen en el DOM');
  await p.goBack(); await p.waitForSelector('#aj-seg-c [data-seg=tpm-regenerar]');
  ok((await p.locator('.seg-palabras-lista').count()) === 0, 'al volver, las palabras ya no están (hay que generar otra clave)');
  await c.close();

  console.log('-- modo bloqueado');
  const U2 = 'http://localhost:8894';
  [c, p] = await nueva(U2, pc);
  const buenas = (await (await p.request.get(U2 + '/api/_prueba/seguridad')).json()).palabras;
  await p.goto(U2 + '/#/inicio'); await p.waitForSelector('.seg-bloqueo');
  ok(/Escribe tu clave de recuperación/.test(await p.textContent('.seg-bloqueo h2')), 'pantalla «Escribe tu clave de recuperación»');
  ok((await p.locator('.seg-bloqueo .seg-aviso p').count()) === 6, 'con el aviso');
  await foto(p, '07-modo-bloqueado', 300, true);
  await p.fill('#seg-desb [name=palabras]', buenas.slice(0, 20).join(' ')); await p.click('#seg-desb [type=submit]');
  ok(/24 palabras/.test(await p.textContent('#seg-desb .error')), 'con menos de 24 palabras avisa');
  await p.fill('#seg-desb [name=palabras]', [...buenas.slice(0, 23), 'zorro'].join(' ')); await p.click('#seg-desb [type=submit]');
  await p.waitForFunction(() => /no es la clave/.test(document.querySelector('#seg-desb .error').textContent));
  ok(true, 'con una palabra cambiada no abre');
  await p.fill('#seg-desb [name=palabras]', buenas.map((w) => w.toUpperCase()).join('  ')); await p.click('#seg-desb [type=submit]');
  await p.waitForSelector('.seg-bloqueo', { state: 'detached', timeout: 15000 });
  ok(await p.locator('#seg-banner').isHidden() || !/bloqueados/.test(await p.textContent('#seg-banner')), 'con las 24 palabras se desbloquea y entra');
  await c.close();
  [c, p] = await nueva(U2, devices['Pixel 7']);
  await p.goto(U2 + '/#/ajustes/seguridad'); await p.waitForTimeout(600);
  await c.close();

  ok(errores.length === 0, `sin errores de página ${errores.join(' | ')}`);
  console.log(fallos ? `FALLOS ${fallos}` : 'TODO BIEN');
  await b.close(); s.kill(); s2.kill();
  process.exit(fallos ? 1 : 0);
})().catch((e) => { console.error(e); process.exit(1); });
