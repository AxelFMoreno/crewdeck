/* Prueba con jsdom de «Pedir revisión» en Docker (S2c): botón en la tarjeta (caído o reiniciándose) y en la
   ficha, formulario con sala (solo las que tienen agentes), agente y nota, envío y salto a la sala, errores.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-revisar-dom.cjs */
'use strict';
const { spawn } = require('child_process');
const path = require('path');
const fs = require('fs');
const { JSDOM } = require('jsdom');

const RAIZ = path.resolve(__dirname, '..');
let fallos = 0, pasos = 0;
const ok = (cond, txt) => { pasos++; if (cond) console.log('  bien ·', txt); else { fallos++; console.log('  MAL  ·', txt); } };
const espera = (ms) => new Promise((r) => setTimeout(r, ms));
async function hasta(fn, txt, ms = 4000) {
  const fin = Date.now() + ms;
  while (Date.now() < fin) { try { if (fn()) return ok(true, txt); } catch (e) { /* aún no */ } await espera(40); }
  ok(false, txt + ' (tiempo agotado)');
}
// Antes de arrancar la API falsa, espera a que el puerto quede libre: la de la prueba anterior puede seguir cerrándose.
function puertoLibre(puerto) {
  return new Promise((ok, mal) => {
    let n = 0;
    const probar = () => {
      const s = require('net').createServer();
      s.once('error', () => { if (++n > 100) mal(new Error(`el puerto ${puerto} sigue ocupado`)); else setTimeout(probar, 100); });
      s.listen(puerto, () => s.close(() => ok()));
    };
    probar();
  });
}
async function arrancarFalsa(puerto, ...resto) {
  await puertoLibre(puerto);
  return arrancarFalsaYa(puerto, ...resto);
}
function arrancarFalsaYa(puerto, extra) {
  return new Promise((res, rej) => {
    const p = spawn(process.execPath, [path.join(RAIZ, 'pruebas/api-falsa.js'), '--puerto', String(puerto), ...extra]);
    p.stdout.on('data', (d) => { if (String(d).includes('http://localhost')) res(p); });
    p.on('error', rej);
    setTimeout(() => rej(new Error('la API falsa no arrancó')), 5000);
  });
}
async function abrir(base, hash = '') {
  const html = fs.readFileSync(path.join(RAIZ, 'web/index.html'), 'utf8').replace(/<script src="app\.js[^"]*"><\/script>/, '');
  const dom = new JSDOM(html, { url: base + '/' + hash, runScripts: 'outside-only', pretendToBeVisual: true });
  const w = dom.window;
  let galleta = '';
  w.fetch = async (url, op = {}) => {
    const h = { ...(op.headers || {}) };
    if (galleta) h.Cookie = galleta;
    const r = await fetch(new URL(url, base), { ...op, headers: h });
    const sc = r.headers.get('set-cookie');
    if (sc) { const m = /crewdeck_sesion=([^;]*)/.exec(sc); galleta = m && m[1] ? 'crewdeck_sesion=' + m[1] : ''; }
    return r;
  };
  w.Element.prototype.scrollIntoView = function () {};
  w.EventSource = class { constructor() { this.readyState = 0; } addEventListener() {} close() {} };
  w.eval(fs.readFileSync(path.join(RAIZ, 'web/app.js'), 'utf8'));
  return w;
}
const escribir = (w, sel, v) => { const e = w.document.querySelector(sel); e.value = v; e.dispatchEvent(new w.Event('input', { bubbles: true })); };
const clic = (w, sel) => w.document.querySelector(sel).click();
const texto = (w, sel) => (w.document.querySelector(sel) || {}).textContent || '';
async function entrar(w, usuario, clave = 'prueba1234') {
  await hasta(() => w.document.querySelector('#l-usuario'), `${usuario}: inicio de sesión`);
  escribir(w, '#l-usuario', usuario); escribir(w, '#l-contrasena', clave); clic(w, '#login button[type=submit]');
  await hasta(() => w.document.querySelector('#titulo'), `${usuario}: dentro`, 6000);
}
// Peticiones con la sesión de la ventana (la galleta la guarda su fetch).
const pedir = async (w, m, ruta, cuerpo) => {
  const r = await w.fetch(ruta, { method: m, headers: { 'Content-Type': 'application/json' }, body: cuerpo === undefined ? undefined : JSON.stringify(cuerpo) });
  let j = null; try { j = await r.json(); } catch (e) { /* sin cuerpo */ }
  return { estado: r.status, j };
};
const $$ = (w, sel) => [...w.document.querySelectorAll(sel)];
const fila = (w, nombre) => $$(w, '.dk-fila').find((f) => (f.querySelector('.dk-enlace') || {}).textContent === nombre);
const opciones = (w, sel) => $$(w, sel + ' option').map((o) => o.textContent);

(async () => {
  const p = await arrancarFalsa(8793, ['--listo']);
  const B = 'http://localhost:8793';
  try {
    const w = await abrir(B);
    await entrar(w, 'admin');
    const cs = (await pedir(w, 'GET', '/api/docker/contenedores')).j;
    const id = (n) => cs.find((c) => c.nombre === n).id;
    const salas = (await pedir(w, 'GET', '/api/salas')).j;
    const casa = salas.find((s) => s.nombre === 'Casa'), eco = salas.find((s) => s.nombre === 'Pruebas del eco');
    ok(casa && casa.agentes.length === 2 && eco, 'API: salas «Casa» (2 agentes) y «Pruebas del eco»');
    ok((await pedir(w, 'POST', '/api/salas', { nombre: 'Sin nadie', agentes: [] })).estado < 300, 'API: creo una sala sin agentes');

    console.log('API de S2c');
    const ruta = (n) => `/api/docker/contenedores/${encodeURIComponent(id(n))}/revisar`;
    ok((await pedir(w, 'POST', '/api/docker/contenedores/noexiste/revisar', { sala: casa.id })).estado === 404, 'contenedor que no existe: 404');
    ok((await pedir(w, 'POST', ruta('frigate'), { sala: 999 })).estado === 404, 'sala que no existe: 404');
    const sinNadie = (await pedir(w, 'GET', '/api/salas')).j.find((s) => s.nombre === 'Sin nadie');
    ok((await pedir(w, 'POST', ruta('frigate'), { sala: sinNadie.id })).estado === 400, 'sala sin agentes: 400');
    ok((await pedir(w, 'POST', ruta('frigate'), { sala: eco.id, agente: casa.agentes[1].id })).estado === 400, 'agente que no está en la sala: 400');

    console.log('Tarjetas');
    w.location.hash = '#/docker';
    await hasta(() => fila(w, 'frigate'), 'lista de Docker cargada');
    ok(fila(w, 'frigate').querySelector('[data-dk-revisar]'), 'frigate (reiniciándose): botón Pedir revisión en la tarjeta');
    ok(!fila(w, 'mooi-web').querySelector('[data-dk-revisar]'), 'mooi-web (encendido): sin botón en la tarjeta');
    ok(!fila(w, 'crewdeck-agente-1').querySelector('[data-dk-revisar]'), 'contenedor de agente (protegido): sin botón');
    const caidos = cs.filter((c) => c.estado === 'dead' || (c.estado === 'exited' && c.codigo_salida)).map((c) => c.nombre);
    ok(caidos.every((n) => fila(w, n).querySelector('[data-dk-revisar]')), `caídos con botón: ${caidos.join(', ') || 'ninguno'}`);
    const apagados = cs.filter((c) => c.estado === 'exited' && !c.codigo_salida && !c.protegido).map((c) => c.nombre);
    ok(apagados.every((n) => !fila(w, n).querySelector('[data-dk-revisar]')), `detenidos sin error, sin botón: ${apagados.join(', ') || 'ninguno'}`);

    const caja = () => fila(w, 'frigate').querySelector('[data-conf-de]');
    fila(w, 'frigate').querySelector('[data-dk-revisar]').click();
    await hasta(() => caja().querySelector('[data-dk-rev-sala]'), 'se abre el formulario');
    ok(opciones(w, '[data-dk-rev-sala]').join('|') === 'Casa|Pruebas del eco', 'solo salas con agentes (no «Sin nadie»)');
    ok(/el primero de la sala/.test(opciones(w, '[data-dk-rev-agente]')[0]) && opciones(w, '[data-dk-rev-agente]').length === 2, 'agentes de Casa, el primero marcado');
    ok(/Se mandan sus últimos registros; lo que parece una clave se tapa, pero revisa si el registro tiene datos privados/.test(texto(w, '.dk-rev-aviso')), 'aviso de privacidad de una línea');
    ok(w.document.activeElement === w.document.querySelector('[data-dk-rev-sala]'), 'el foco va a la sala');
    escribir(w, '[data-dk-rev-sala]', String(eco.id));
    ok(opciones(w, '[data-dk-rev-agente]').length === 1, 'al cambiar de sala cambian los agentes');
    clic(w, '.dk-rev [data-dk-cancelar]');
    ok(caja().hidden, 'Cancelar cierra el formulario');
    ok(w.document.activeElement === fila(w, 'frigate').querySelector('[data-dk-revisar]'), 'y el foco vuelve al botón');

    console.log('Error al enviar');
    fila(w, 'frigate').querySelector('[data-dk-revisar]').click();
    await hasta(() => caja().querySelector('[data-dk-rev-sala]'), 'formulario abierto otra vez');
    escribir(w, '[data-dk-rev-sala]', String(eco.id));
    await pedir(w, 'PATCH', `/api/salas/${eco.id}`, { agentes: [] });
    clic(w, '[data-dk-rev-enviar]');
    await hasta(() => !caja().querySelector('.error').hidden && /no tiene agentes/.test(texto(w, '.dk-rev .error')), 'el 400 se ve en el formulario');
    ok(!w.document.querySelector('[data-dk-rev-enviar]').disabled && /Pedir revisión/.test(texto(w, '[data-dk-rev-enviar]')), 'el botón vuelve a estar listo');
    ok(w.location.hash === '#/docker', 'no se va a ninguna sala');
    await pedir(w, 'PATCH', `/api/salas/${eco.id}`, { agentes: eco.agentes.map((a) => a.id) });

    console.log('Envío');
    escribir(w, '[data-dk-rev-sala]', String(casa.id));
    escribir(w, '[data-dk-rev-agente]', String(casa.agentes[1].id));
    escribir(w, '[data-dk-rev-nota]', 'Se cae al arrancar desde ayer.');
    clic(w, '[data-dk-rev-enviar]');
    await hasta(() => w.location.hash === `#/chat/${casa.id}`, 'al enviar va a la sala «Casa»');
    ok(new RegExp(`revise «frigate»`).test(texto(w, '#aviso')) && texto(w, '#aviso').includes(casa.agentes[1].nombre), 'aviso con el agente y el contenedor');
    const ms = (await pedir(w, 'GET', `/api/salas/${casa.id}/mensajes?limite=5`)).j.mensajes;
    const m = ms.filter((x) => x.de.tipo === 'usuario').pop();
    ok(m && m.de.nombre === 'admin' && m.para.includes(casa.agentes[1].id), 'mensaje a nombre de quien lo pide, para el agente elegido');
    ok(m && /frigate/.test(m.texto) && /Se cae al arrancar desde ayer\./.test(m.texto), 'el mensaje nombra el contenedor y lleva la nota');
    ok(m && m.adjuntos.length === 1 && m.adjuntos[0].nombre === 'revision-frigate.txt', 'adjunto revision-frigate.txt');
    if (m && m.adjuntos[0]) {
      const r = await w.fetch(`/api/adjuntos/${m.adjuntos[0].id}`);
      const t = await r.text();
      ok(/Estado: restarting/.test(t) && /Variables \(solo nombres\)/.test(t) && /Últimas \d+ líneas del registro/.test(t), 'el adjunto trae estado, variables y registro');
    }
    await hasta(() => $$(w, '.ch-msj, .msj, [data-msj]').length || /frigate/.test(w.document.body.textContent), 'la sala se pinta con el mensaje', 6000);

    console.log('Ficha');
    w.location.hash = `#/docker/c/${encodeURIComponent(id('mooi-web'))}`;
    await hasta(() => w.document.querySelector('#dk-cab [data-dk-revisar]'), 'ficha de mooi-web (encendido): botón Pedir revisión');
    clic(w, '#dk-cab [data-dk-revisar]');
    await hasta(() => w.document.querySelector('#dk-cab [data-dk-rev-sala]'), 'el formulario se abre en la ficha');
    await espera(2600);
    ok(w.document.querySelector('#dk-cab [data-dk-rev-sala]'), 'el refresco de la ficha no lo borra');
    clic(w, '#dk-cab [data-dk-cancelar]');
    w.location.hash = `#/docker/c/${encodeURIComponent(id('crewdeck-agente-1'))}`;
    await hasta(() => /crewdeck-agente-1/.test(texto(w, '#dk-cab h2')), 'ficha del contenedor de agente');
    ok(!w.document.querySelector('#dk-cab [data-dk-revisar]'), 'protegido: sin Pedir revisión');

    console.log('Sin salas con agentes');
    for (const s of [casa, eco]) await pedir(w, 'PATCH', `/api/salas/${s.id}`, { agentes: [] });
    w.location.hash = `#/docker/c/${encodeURIComponent(id('frigate'))}`;
    await hasta(() => w.document.querySelector('#dk-cab [data-dk-revisar]'), 'ficha de frigate');
    clic(w, '#dk-cab [data-dk-revisar]');
    await hasta(() => /No hay salas con agentes/.test(texto(w, '#dk-cab .dk-rev')), '«No hay salas con agentes» con enlace a Salas');
    ok(w.document.querySelector('#dk-cab .dk-rev a[href="#/chat"]') && !w.document.querySelector('[data-dk-rev-enviar]'), 'sin botón de enviar');
    w.close();
  } catch (e) {
    fallos++; console.error(e);
  } finally { p.kill(); }
  console.log(`\n${pasos - fallos} de ${pasos} comprobaciones bien`);
  process.exit(fallos ? 1 : 0);
})();
