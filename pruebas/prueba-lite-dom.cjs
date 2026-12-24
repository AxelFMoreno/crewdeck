/* Prueba con jsdom de Crewdeck Lite (L2, L3 y L4): la web cuando el servidor es un teléfono.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-lite-dom.cjs */
'use strict';
const { spawn } = require('child_process');
const path = require('path');
const fs = require('fs');
const { JSDOM } = require('jsdom');

const RAIZ = path.resolve(__dirname, '..');
let fallos = 0, pasos = 0;
const ok = (cond, txt) => { pasos++; if (cond) console.log('  bien ·', txt); else { fallos++; console.log('  MAL  ·', txt); } };
const espera = (ms) => new Promise((r) => setTimeout(r, ms));
async function hasta(fn, txt, ms = 5000) {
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
function arrancarFalsaYa(puerto, extra, entorno) {
  return new Promise((res, rej) => {
    const p = spawn(process.execPath, [path.join(RAIZ, 'pruebas/api-falsa.js'), '--puerto', String(puerto), ...extra], { env: { ...process.env, ...entorno } });
    p.stdout.on('data', (d) => { if (String(d).includes('http://localhost')) res(p); });
    p.on('error', rej);
    setTimeout(() => rej(new Error('la API falsa no arrancó')), 5000);
  });
}
const ventanas = [];
async function abrir(base, ancla = '') {
  const html = fs.readFileSync(path.join(RAIZ, 'web/index.html'), 'utf8').replace(/<script src="app\.js[^"]*"><\/script>/, '');
  const dom = new JSDOM(html, { url: base + '/' + ancla, runScripts: 'outside-only', pretendToBeVisual: true });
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
  w.EventSource = class { addEventListener() {} close() {} };
  w.eval(fs.readFileSync(path.join(RAIZ, 'web/app.js'), 'utf8'));
  ventanas.push(w);
  return w;
}
const $ = (w, s) => w.document.querySelector(s);
const $$ = (w, s) => [...w.document.querySelectorAll(s)];
const escribir = (w, sel, v) => { const e = $(w, sel); e.value = v; e.dispatchEvent(new w.Event('input', { bubbles: true })); };
const clic = (w, sel) => $(w, sel).click();
const texto = (w, sel) => ($(w, sel) || {}).textContent || '';
async function entrar(w) {
  await hasta(() => $(w, '#l-usuario'), 'inicio de sesión');
  escribir(w, '#l-usuario', 'admin'); escribir(w, '#l-contrasena', 'prueba1234'); clic(w, '#login button[type=submit]');
  await hasta(() => $(w, '#titulo'), 'dentro', 6000);
}
const ir = async (w, k) => { w.location.hash = '#/' + k; await espera(200); };
const PC = ['agentes', 'chat', 'docker', 'discos', 'red', 'compartir', 'vms'];

async function telefono() {
  const p = await arrancarFalsa(9011, ['--listo', '--usuarios', '--telefono']);
  try {
    const w = await abrir('http://localhost:9011'), de = w.fetch, no = [];
    w.fetch = async (u, o) => { const r = await de(u, o); if (r.status === 501) no.push(String(u)); return r; };
    await entrar(w);
    // Decisión de Lucas (2026-12-23): lo que el teléfono no puede hacer no se muestra, ni con explicación.
    const l = $$(w, '.lado a.nav[data-ruta]').map((a) => a.dataset.ruta);
    ok(!$(w, '.lado ul[aria-label="Con una computadora"]') && PC.every((k) => !l.includes(k)), 'el menú no enseña lo que el teléfono no puede hacer');
    ok(!/computadora/i.test(texto(w, '.lado')), 'el menú no habla de computadoras');
    ok(new Set(l).size === l.length && l.includes('equipos') && l.includes('notas'), 'nada sale repetido y lo demás sigue en su sitio');
    await hasta(() => /Almacenamiento del teléfono/.test(texto(w, '#tarjetas-sistema')), 'Inicio enseña el almacenamiento del teléfono');
    ok(/CPU: sin datos/.test($(w, '.anillo').getAttribute('aria-label')) && /—/.test(texto(w, '.anillo')), 'la CPU sale sin dato, no en cero');
    ok(!/núcleos/.test(texto(w, '#tarjetas-sistema')) && !$(w, '#t-red') && !$(w, '#t-agentes') && !/Ver discos/.test(texto(w, '#contenido')), 'Inicio no enseña red, agentes ni discos');
    ok(!$(w, '#contenido a[href="#/tienda"]'), 'Inicio no ofrece la Tienda');
    for (const k of PC) {
      await ir(w, k);
      await hasta(() => w.location.hash === '#/inicio' && !$(w, '.con-pc'), `${k}: un enlace viejo lleva a Inicio`);
    }
    await ir(w, 'ajustes');
    await hasta(() => $(w, '#aj-telegram'), 'Ajustes abre');
    ok(!$(w, '#aj-fuera') && !$(w, '#aj-des'), 'Ajustes no enseña el túnel ni cómo desinstalar el servicio');
    // L4: pasar a una computadora.
    const f = $(w, '#f-traspaso');
    ok(f && $(w, '#aj-pasar'), 'Ajustes ofrece «Pasar a una computadora»');
    const llenar = (d, c, p1, p2) => { f.elements.direccion.value = d; f.elements.codigo.value = c; f.elements.contrasena.value = p1; f.elements.repetir.value = p2; f.requestSubmit(); };
    llenar('192.168.0.10', 'TRAS2345', 'clave-del-telefono', 'clave-del-telefono');
    ok(/dirección/.test(texto(w, '#f-traspaso .error')), 'sin http:// pide la dirección bien');
    llenar('http://192.168.0.10:8080', 'TRAS', 'clave-del-telefono', 'clave-del-telefono');
    ok(/8 letras/.test(texto(w, '#f-traspaso .error')), 'un código corto no sale');
    llenar('http://192.168.0.10:8080', 'TRAS2345', 'clave-del-telefono', 'otra-clave-distinta');
    ok(/no coinciden/.test(texto(w, '#f-traspaso .error')), 'las contraseñas tienen que coincidir');
    llenar('http://192.168.0.10:8080', 'MALO-2345', 'clave-del-telefono', 'clave-del-telefono');
    await hasta(() => /no coincide con el que enseña/.test(texto(w, '#f-traspaso .error')), 'un código equivocado lo dice la computadora');
    llenar('http://192.168.0.10:8080/', 'tras 2345', 'clave-del-telefono', 'clave-del-telefono');
    await hasta(() => /Enviado a la computadora/.test(texto(w, '#tr-listo')) && f.hidden, 'enviado: explica que termine en la computadora');
    const env = await (await fetch('http://localhost:9011/api/traspaso/_enviado')).json();
    ok(env.direccion === 'http://192.168.0.10:8080' && env.codigo === 'TRAS2345' && env.chats === true, 'manda la dirección sin barra y el código limpio: ' + JSON.stringify(env));
    for (const k of ['equipos', 'monitoreo', 'respaldos', 'despliegues', 'archivos', 'notas', 'chat', 'memoria', 'repos', 'historial', 'terminal']) { await ir(w, k); await espera(200); }
    await ir(w, 'monitoreo/equipo/0');
    await hasta(() => $(w, '#mo-resumen'), 'la ficha del teléfono abre');
    ok(!$(w, '#mo-smart') && !$(w, '#contenido a[href="#/docker"]'), 'sin SMART ni contenedores');
    clic(w, '#btn-mas');
    ok(!$$(w, '.flota-mas .grupo').some((g) => g.textContent === 'Con una computadora'), 'en el móvil, «Más» tampoco las enseña');
    await ir(w, 'ajustes/apps');
    await hasta(() => $(w, '[data-ma="nueva"]'), 'Mis apps sale');
    clic(w, '[data-ma="nueva"]');
    await hasta(() => $(w, '.ma-form'), 'se puede añadir una app');
    ok(!/App en un contenedor/.test(texto(w, '.ma-form')), 'pero no desde un contenedor');
    ok(!no.length, 'ninguna página pide algo que el teléfono no tiene' + (no.length ? ': ' + [...new Set(no)].join(', ') : ''));
  } finally { p.kill(); }
}
async function computadora() {
  const p = await arrancarFalsa(9012, ['--listo', '--usuarios']);
  try {
    const w = await abrir('http://localhost:9012');
    await entrar(w);
    ok(!$(w, '.lado ul[aria-label="Con una computadora"]') && !$(w, '.nav.apagada'), 'en una computadora el menú es el de siempre');
    await hasta(() => $(w, '#t-red') && $(w, '#t-agentes') && $(w, '#contenido a[href="#/tienda"]'), 'e Inicio también');
    await ir(w, 'docker');
    ok(!$(w, '.con-pc'), 'Docker abre normal');
    await ir(w, 'ajustes');
    await hasta(() => $(w, '#aj-telegram'), 'Ajustes abre en la computadora');
    ok(!$(w, '#f-traspaso'), 'una computadora no ofrece pasarse a otra (eso es Respaldo)');
  } finally { p.kill(); }
}
// Primer arranque en el teléfono: tres pasos, sin terminal ni instalador.
async function primerArranque() {
  const p = await arrancarFalsa(9013, ['--telefono'], { CODIGO: 'AB12CD' });
  try {
    const w = await abrir('http://localhost:9013');
    const enviar = () => clic(w, '#asis button[type=submit]');
    const cuenta = () => { escribir(w, '#a-usuario', 'ana'); escribir(w, '#a-contrasena', 'prueba1234'); escribir(w, '#a-repetir', 'prueba1234'); enviar(); };
    await hasta(() => $(w, '#a-codigo'), 'el asistente abre en el teléfono');
    ok(/Paso 1 de 3/.test(texto(w, '.paso-num')) && $$(w, '.pasos span').length === 3, 'son tres pasos');
    ok(/la app de Crewdeck en este teléfono/.test(texto(w, '#asis')) && !/sudo|instalador/.test(texto(w, '.portada')), 'el código lo da la app, no una terminal');
    enviar();
    ok(/enseña la app/.test(texto(w, '.error')), 'sin código avisa dónde está');
    escribir(w, '#a-codigo', 'MALO00'); enviar();
    ok(/Crear cuenta/.test(texto(w, '#asis button[type=submit]')) && $(w, '[data-restaurar]'), 'el paso 2 crea la cuenta o restaura un respaldo');
    cuenta();
    await hasta(() => $(w, '#a-codigo') && $(w, '.error'), 'con un código equivocado vuelve al paso 1');
    escribir(w, '#a-codigo', 'AB12CD'); enviar(); cuenta();
    await hasta(() => /Todo listo/.test(texto(w, '#asis')) && /Paso 3 de 3/.test(texto(w, '.paso-num')), 'termina sin pedir modo ni terminal');
    enviar();
    await hasta(() => $(w, '#titulo'), 'entra al panel');
    await ir(w, 'equipos');
    const ficha = () => $$(w, '.eq-equipo').find((x) => /Este teléfono/.test(x.textContent));
    await hasta(ficha, 'Equipos enseña «Este teléfono»');
    const t = ficha();
    ok(t && !t.querySelector('[data-eq="quitar"]') && /Este servidor/.test(t.textContent) && /vigilarse a sí mismo/.test(t.textContent), 'no se puede quitar y dice que no se vigila');
    ok(t && t.querySelector('a[href="#/monitoreo/equipo/0"]') && t.querySelector('a[href^="#/equipos/apps/"]'), 'lleva a sus medidas y a sus apps');
  } finally { p.kill(); }
}
// L3: la app abre el asistente con el código ya puesto (`#codigo=…`); en una computadora no vale.
async function codigoPuesto() {
  const p = await arrancarFalsa(9014, ['--telefono'], { CODIGO: 'EF34GH' });
  const q = await arrancarFalsa(9015, [], { CODIGO: 'EF34GH' });
  try {
    const w = await abrir('http://localhost:9014', '#codigo=EF34GH');
    await hasta(() => $(w, '#a-codigo'), 'el asistente abre con el código de la app');
    ok($(w, '#a-codigo').value === 'EF34GH' && /ya lo puso/.test(texto(w, '#asis')), 'el código va puesto y lo dice');
    ok(w.location.hash === '', 'el código no se queda en la dirección');
    clic(w, '#asis button[type=submit]');
    await hasta(() => $(w, '#a-usuario'), 'continúa sin escribirlo');
    const v = await abrir('http://localhost:9015', '#codigo=EF34GH');
    await hasta(() => $(v, '#a-codigo'), 'en una computadora, el asistente de siempre');
    ok($(v, '#a-codigo').value === '' && !/ya lo puso/.test(texto(v, '#asis')), 'en una computadora no lo toma de la dirección');
  } finally { p.kill(); q.kill(); }
}
// L4: la computadora nueva recibe el Crewdeck de un teléfono.
async function recibirTraspaso() {
  const p = await arrancarFalsa(9016, [], { CODIGO: 'AB12CD' });
  const q = await arrancarFalsa(9017, ['--telefono'], { CODIGO: 'AB12CD' });
  try {
    const w = await abrir('http://localhost:9016');
    await hasta(() => $(w, '#a-codigo'), 'el asistente de la computadora abre');
    escribir(w, '#a-codigo', 'AB12CD'); clic(w, '#asis button[type=submit]');
    await hasta(() => $(w, '[data-traspaso]'), 'el paso 2 ofrece pasarlo desde un teléfono');
    clic(w, '[data-traspaso]');
    await hasta(() => texto(w, '.tr-codigo') === 'TRAS2345', 'enseña el código de traspaso');
    ok($$(w, '.tr-dir').map((x) => x.textContent).join() === 'http://192.168.0.10:8080,http://10.0.0.5:8080' && /Pasar a una computadora/.test(texto(w, '.tr-pasos')), 'y sus direcciones, con dónde ir en el teléfono');
    await hasta(() => $(w, '#f-tr'), 'al llegar el paquete pide la contraseña', 9000);
    const f = $(w, '#f-tr');
    f.elements.contrasena.value = 'otra-clave'; f.requestSubmit();
    await hasta(() => /contraseña/.test(texto(w, '#f-tr .error')), 'con otra contraseña no restaura');
    f.elements.contrasena.value = 'clave-del-telefono'; f.requestSubmit();
    await hasta(() => /Respaldo restaurado/.test(texto(w, '#asis')), 'restaura con la contraseña del teléfono', 6000);
    const r = $$(w, '.tr-recuento li').map((x) => x.textContent.replace(/\s+/g, ' ').trim());
    ok(r.join(' | ') === '1 cuenta | 4 notas | 2 salas | 1 acceso en «Mis apps»', 'enseña el recuento: ' + r.join(' | '));
    ok(/ana/.test(texto(w, '#asis')) && $(w, '#asis-tr-atras').hidden, 'dice con qué cuenta entrar');
    clic(w, '[data-rs="entrar"]');
    await hasta(() => $(w, '#l-usuario') && $(w, '#l-usuario').value === 'ana', 'lleva a iniciar sesión con ella');
    const v = await abrir('http://localhost:9017');
    await hasta(() => $(v, '#a-codigo'), 'el asistente del teléfono abre');
    escribir(v, '#a-codigo', 'AB12CD'); clic(v, '#asis button[type=submit]');
    await hasta(() => $(v, '[data-restaurar]'), 'el teléfono llega al paso 2');
    ok(!$(v, '[data-traspaso]'), 'un teléfono no ofrece recibir de otro teléfono');
  } finally { p.kill(); q.kill(); }
}
(async () => {
  try { await Promise.all([telefono(), computadora(), primerArranque(), codigoPuesto(), recibirTraspaso()]); } catch (e) { ok(false, 'excepción: ' + (e && e.stack || e)); }
  ventanas.forEach((w) => w.close());
  console.log(fallos ? `${pasos - fallos}/${pasos} bien · ${fallos} mal` : `${pasos}/${pasos} bien`);
  process.exit(fallos ? 1 : 0);
})();
