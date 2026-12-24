/* Prueba con jsdom del encargo 44 (4b): Sedes, la pestaña de Red para enlazar dos Crewdeck.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-sedes-dom.cjs */
'use strict';
const { spawn } = require('child_process');
const path = require('path');
const fs = require('fs');
const { TextDecoder } = require('util');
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
function arrancarFalsaYa(puerto, extra) {
  return new Promise((res, rej) => {
    const p = spawn(process.execPath, [path.join(RAIZ, 'pruebas/api-falsa.js'), '--puerto', String(puerto), ...extra]);
    p.stdout.on('data', (d) => { if (String(d).includes('http://localhost')) res(p); });
    p.on('error', rej);
    setTimeout(() => rej(new Error('la API falsa no arrancó')), 5000);
  });
}
// EventSource mínimo sobre fetch (jsdom no lo trae): basta para los eventos de la sala. w.__sinSSE = true los descarta.
function ponerSSE(w) {
  class ES {
    constructor(url) { this.url = url; this.readyState = 0; this.ls = {}; this.ctl = new AbortController(); this.ir(); }
    addEventListener(t, f) { (this.ls[t] = this.ls[t] || []).push(f); }
    close() { this.readyState = 2; this.ctl.abort(); }
    disparar(t, data) { if (w.__sinSSE) return; const ev = { type: t, data }; (this.ls[t] || []).forEach((f) => f(ev)); }
    async ir() {
      try {
        const r = await w.fetch(this.url, { signal: this.ctl.signal });
        this.readyState = 1;
        if (this.onopen) this.onopen({});
        const dec = new TextDecoder();
        let buf = '';
        for await (const trozo of r.body) {
          buf += dec.decode(trozo, { stream: true });
          let i;
          while ((i = buf.indexOf('\n\n')) >= 0) {
            const bloque = buf.slice(0, i); buf = buf.slice(i + 2);
            let ev = 'message'; const datos = [];
            for (const l of bloque.split('\n')) { if (l.startsWith('event:')) ev = l.slice(6).trim(); else if (l.startsWith('data:')) datos.push(l.slice(5).replace(/^ /, '')); }
            if (datos.length) this.disparar(ev, datos.join('\n'));
          }
        }
      } catch (e) { /* cerrado */ }
      if (this.readyState !== 2) { this.readyState = 2; if (this.onerror) this.onerror({}); }
    }
  }
  ES.CLOSED = 2;
  w.EventSource = ES;
}
const ventanas = [];
async function abrir(base, hash = '', fija = '') {
  const html = fs.readFileSync(path.join(RAIZ, 'web/index.html'), 'utf8').replace(/<script src="app\.js[^"]*"><\/script>/, '');
  const dom = new JSDOM(html, { url: base + '/' + hash, runScripts: 'outside-only', pretendToBeVisual: true });
  const w = dom.window;
  let galleta = '';
  w.fetch = async (url, op = {}) => {
    const h = { ...(op.headers || {}) };
    if (galleta || fija) h.Cookie = [galleta, fija].filter(Boolean).join('; ');
    const r = await fetch(new URL(url, base), { ...op, headers: h });
    const sc = r.headers.get('set-cookie');
    if (sc) { const m = /crewdeck_sesion=([^;]*)/.exec(sc); galleta = m && m[1] ? 'crewdeck_sesion=' + m[1] : ''; }
    return r;
  };
  w.Element.prototype.scrollIntoView = function () {};
  w.confirm = () => (w.__confirmar === undefined ? true : w.__confirmar);
  w.HTMLFormElement.prototype.requestSubmit = w.HTMLFormElement.prototype.requestSubmit || function () { this.dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true })); };
  ponerSSE(w);
  w.eval(fs.readFileSync(path.join(RAIZ, 'web/app.js'), 'utf8'));
  ventanas.push(w);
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
const ir = async (w, k) => { w.location.hash = '#/' + k; await espera(150); };
const enviar = (w, f) => f.dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
async function apiComo(base, usuario) {
  const r = await fetch(base + '/api/sesion', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ usuario, contrasena: 'prueba1234' }) });
  const g = /crewdeck_sesion=([^;]*)/.exec(r.headers.get('set-cookie') || '');
  const cookie = 'crewdeck_sesion=' + (g ? g[1] : '');
  return async (metodo, url, cuerpo) => {
    const x = await fetch(base + url, { method: metodo, headers: { Cookie: cookie, 'Content-Type': 'application/json' }, body: cuerpo ? JSON.stringify(cuerpo) : undefined });
    return { estado: x.status, datos: await x.json().catch(() => null) };
  };
}

const $ = (w, s) => w.document.querySelector(s);
const $$ = (w, s) => [...w.document.querySelectorAll(s)];
const hay = (w, s) => !!$(w, s);
const abrirSd = (w, clave) => clic(w, `[data-sd=abrir][data-clave="${clave}"]`);
const error = (w) => { const e = $(w, '.sd-form .error'); return e && !e.hidden ? e.textContent : ''; };
const poner = (w, n, v, i = 0) => { const e = $$(w, `.sd-form [name=${n}]`)[i]; e.value = v; };
const mandar = (w) => enviar(w, $(w, '.sd-form'));
const CLAVE = 'prueba1234';

// Sin rol y con la VPN apagada; luego unirse con una invitación, editar y desenlazar.
async function unirse() {
  const B = 'http://localhost:9001', p = await arrancarFalsa(9001, ['--listo', '--usuarios']);
  try {
    const w = await abrir(B); await entrar(w, 'admin'); await ir(w, 'red');
    await hasta(() => hay(w, '#rd-vpn'), 'Red sigue abriendo en su pestaña de siempre');
    ok($(w, '#rd-t-red').getAttribute('aria-selected') === 'true' && $$(w, '#rd-pestanas [role=tab]').length === 2, 'dos pestañas: Red y Sedes');
    clic(w, '#rd-t-sedes');
    await hasta(() => $$(w, '.sd-opciones .tarjeta').length === 2, 'sin rol ofrece invitar y unirse');
    ok(w.location.hash === '#/red/sedes' && !hay(w, '#rd-vpn') && $(w, '#rd-cuerpo').getAttribute('aria-labelledby') === 'rd-t-sedes', 'la pestaña cambia la dirección y el contenido');
    ok(!hay(w, '[data-clave=invitar]') && hay(w, '.sd-opciones a[href="#/red/vpn"]'), 'con la VPN apagada no deja invitar y enlaza a la VPN');
    abrirSd(w, 'unir');
    ok(hay(w, '[data-sd-hueco] .sd-form') && w.document.activeElement.name === 'invitacion', 'abre el formulario con el foco en la invitación');
    poner(w, 'invitacion', 'hola'); mandar(w);
    ok(/empieza por «crewdeck-sede1:»/.test(error(w)), 'avisa si no parece una invitación');
    poner(w, 'invitacion', 'crewdeck-sede1:buena123'); mandar(w);
    ok(/contraseña/.test(error(w)), 'pide la contraseña');
    poner(w, 'mi_contrasena', 'mala'); mandar(w);
    await hasta(() => /no es correcta/.test(error(w)) && !$(w, '.sd-form [name=mi_contrasena]').value, 'contraseña mala: lo dice y la limpia');
    poner(w, 'mi_contrasena', CLAVE); poner(w, 'invitacion', 'crewdeck-sede1:caducada1'); mandar(w);
    await hasta(() => /caducó/.test(error(w)), 'invitación caducada');
    ok($(w, '.sd-form [name=mi_contrasena]').value === CLAVE, 'un error de la invitación no borra la contraseña');
    poner(w, 'invitacion', 'crewdeck-sede1:lejos123'); mandar(w);
    clic(w, '[data-sd=cerrar]');
    ok(hay(w, '.sd-form') && $(w, '.sd-form [type=submit]').disabled, 'mientras conecta no se cierra el formulario');
    await hasta(() => /puerto UDP/.test(error(w)), 'sin túnel: muestra el motivo');
    poner(w, 'invitacion', ' crewdeck-sede1:bue\n na123 \n'); mandar(w);
    await hasta(() => /Sede de «Casa»/.test(texto(w, '#sd-t')), 'se une aunque la invitación traiga saltos de línea');
    ok(!hay(w, '.sd-form') && /Conectada/.test(texto(w, '.sd-sede .tit')), 'queda conectada y sin formulario');
    ok(/Nada todavía/.test(texto(w, '.sd-bloque')), 'al principio la central no ve nada de aquí');
    abrirSd(w, 'ver-central');
    ok($$(w, '.sd-fila').length === 1, 'el editor vacío trae una fila');
    poner(w, 'ip', '10.0.0.5'); mandar(w);
    ok(/no está en la red/.test(error(w)), 'no acepta una IP de otra red');
    poner(w, 'ip', '192.168.0.31'); poner(w, 'puerto', '70000'); mandar(w);
    ok(/Puerto no válido/.test(error(w)), 'ni un puerto imposible');
    poner(w, 'puerto', '9100'); poner(w, 'nombre', 'Impresora'); mandar(w);
    await hasta(() => /Impresora.*192\.168\.0\.31:9100.*en la central: 10\.101\.0\.31:9100/.test(texto(w, '.sd-bloque').replace(/\s+/g, ' ')), 'guarda y muestra las dos direcciones');
    abrirSd(w, 'salir'); mandar(w);
    ok(/contraseña/.test(error(w)), 'desenlazar pide contraseña');
    poner(w, 'mi_contrasena', CLAVE); mandar(w);
    await hasta(() => hay(w, '.sd-opciones'), 'desenlazado: vuelve al principio');
    clic(w, '.sd-opciones a'); 
    await hasta(() => hay(w, '#rd-vpn') && $(w, '#rd-t-red').getAttribute('aria-selected') === 'true', 'el enlace a la VPN lleva a la pestaña Red');
  } finally { p.kill(); }
}
// Central con cuatro sedes: estados, direcciones, invitación de una sola vez, editor y quitar.
async function central() {
  const B = 'http://localhost:9002', p = await arrancarFalsa(9002, ['--listo', '--usuarios', '--vpn', '--sedes']);
  try {
    const w = await abrir(B), A = await apiComo(B, 'admin'); await entrar(w, 'admin'); await ir(w, 'red/sedes');
    await hasta(() => $$(w, '.sd-sede').length === 4, 'la dirección #/red/sedes abre directo y lista las cuatro');
    const s = (i) => ($(w, `[data-sede="${i}"]`) || { textContent: '' }).textContent.replace(/\s+/g, ' ');
    ok(/Conectada/.test(s(1)) && /Sin conexión/.test(s(2)) && /Esperando/.test(s(3)) && /Invitación caducada/.test(s(4)), 'cada una con su estado');
    ok(/NAS Todo el equipo192\.168\.0\.20en la sede: 10\.99\.0\.20/.test(s(1)), 'lo de casa, con la IP que se usa en la sede');
    ok(/10\.101\.0\.20allí es 192\.168\.0\.20/.test(s(1)) && /10\.101\.0\.31:9100allí es 192\.168\.0\.31:9100/.test(s(1)), 'lo de la sede, con la IP traducida y la real');
    ok(!/\.\./.test(s(3)), 'la fecha no deja un punto doble');
    ok(/Desde casa se ve como10\.101\.0\.0\/24/.test(s(1)) && !/se ve como/.test(s(2)), 'la red traducida solo cuando hay traducción');
    ok(!hay(w, '[data-clave=unir]'), 'una central no ofrece unirse');
    ok(hay(w, '[data-clave=ver-3]') && !hay(w, '[data-clave=ver-4]'), 'se puede preparar lo que verá la que espera, no la caducada');

    abrirSd(w, 'ver-1');
    ok($$(w, '.sd-fila').length === 2 && $$(w, '.sd-form [name=puerto]').map((x) => x.value).join() === ',3300', 'el editor trae lo actual');
    clic(w, '[data-sd=fila-mas]'); poner(w, 'ip', '192.168.0.20', 2); mandar(w);
    ok(/dos veces/.test(error(w)), 'avisa de repetidos');
    poner(w, 'ip', '192.168.0.50', 2); poner(w, 'nombre', 'Cámara', 2); $$(w, '.sd-form [name=nombre]')[2].focus();
    await A('POST', '/api/_prueba/sedes', { enlazar: 3 });
    w.document.dispatchEvent(new w.Event('visibilitychange'));
    await hasta(() => /Conectada/.test(s(3)), 'el refresco muestra la que se acaba de enlazar', 20000);
    ok($$(w, '.sd-form [name=nombre]')[2].value === 'Cámara' && w.document.activeElement === $$(w, '.sd-form [name=nombre]')[2], 'y conserva lo escrito y el foco');
    clic(w, '.sd-fila:nth-child(2) [data-sd=fila-no]'); mandar(w);
    await hasta(() => /Cámara/.test(s(1)) && !/3300/.test(s(1)) && !hay(w, '.sd-form'), 'guarda lo añadido y lo quitado');
    const d = (await A('GET', '/api/sedes')).datos.sedes[0];
    ok(d.visibles.length === 2 && d.visibles[1].ip === '192.168.0.50' && d.visibles[1].puerto === null, 'sin puerto llega como equipo entero');
    ok(w.document.activeElement.dataset.clave === 'ver-1', 'el foco vuelve al botón');

    await A('POST', '/api/_prueba/sedes', { visibles_sede: [{ ip: '192.168.0.9', puerto: 80, nombre: '<img src=x>' }] });
    abrirSd(w, 'quitar-4'); poner(w, 'mi_contrasena', 'mala'); mandar(w);
    await hasta(() => /no es correcta/.test(error(w)), 'quitar con mala contraseña falla');
    poner(w, 'mi_contrasena', CLAVE); mandar(w);
    await hasta(() => !hay(w, '[data-sede="4"]'), 'quita la caducada');
    ok(/<img src=x>/.test(s(1)) && !hay(w, '.sd-equipos img'), 'los nombres del otro lado van escapados');

    abrirSd(w, 'invitar'); mandar(w);
    ok(/Ponle un nombre/.test(error(w)), 'la invitación necesita nombre');
    poner(w, 'nombre', 'trabajo'); poner(w, 'mi_contrasena', CLAVE); mandar(w);
    await hasta(() => /Ya hay una sede/.test(error(w)), 'nombre repetido');
    poner(w, 'nombre', 'Oficina'); mandar(w);
    await hasta(() => hay(w, '.bk-capa .sd-inv'), 'enseña la invitación');
    const inv = texto(w, '.sd-inv code');
    ok(inv.startsWith('crewdeck-sede1:') && hay(w, '.bk-capa .vp-qr img') && /Solo la verás esta vez/.test(texto(w, '.bk-capa')), 'con el texto, el QR y el aviso');
    w.__confirmar = false; clic(w, '.bk-capa [data-bk-dlg=cerrar]');
    ok(hay(w, '.bk-capa'), 'no se cierra por accidente sin guardarla');
    await hasta(() => $$(w, '.sd-sede').length === 4, 'la nueva ya está en la lista');
    clic(w, '[data-sd-dlg=listo]');
    ok(!hay(w, '.bk-capa') && !w.document.body.innerHTML.includes(inv), 'al cerrar no queda en la página');
    await ir(w, 'red/sedes');
    await hasta(() => /Esperando/.test(texto(w, '.sd-sede:last-child')), 'la nueva espera');
    ok(!w.document.body.innerHTML.includes('crewdeck-sede1:'), 'y no hay forma de volver a ver la invitación');

    await A('POST', '/api/_prueba/sedes', { caer: true });
    await hasta(() => /No se pudo actualizar/.test(texto(w, '#rd-sedes')) && hay(w, '.sd-sede'), 'si falla el refresco conserva lo último y lo dice', 20000);
    await A('POST', '/api/_prueba/sedes', { caer: false });
    await ir(w, 'inicio'); ok(!hay(w, '#rd-sedes'), 'al salir se va la página');
  } finally { p.kill(); }
}
async function sinVpn() {
  const B = 'http://localhost:9003', p = await arrancarFalsa(9003, ['--listo', '--usuarios', '--sedes']);
  try {
    const w = await abrir(B); await entrar(w, 'admin'); await ir(w, 'red/sedes');
    await hasta(() => hay(w, '.sd-sede'), 'central con la VPN apagada');
    ok(!hay(w, '[data-clave=invitar]') && hay(w, 'a[href="#/red/vpn"]'), 'avisa y no deja invitar');
    const u = await abrir(B); await entrar(u, 'lucia'); await ir(u, 'red/sedes');
    ok(!hay(u, '#rd-pestanas') && !hay(u, '#rd-sedes'), 'quien no administra no ve las sedes');
  } finally { p.kill(); }
}
async function caida() {
  const B = 'http://localhost:9004', p = await arrancarFalsa(9004, ['--listo', '--usuarios', '--sede-caida']);
  try {
    const w = await abrir(B), A = await apiComo(B, 'admin'); await entrar(w, 'admin'); await ir(w, 'red/sedes');
    await hasta(() => /Sin conexión/.test(texto(w, '.sd-sede .tit')), 'sede sin conexión');
    ok(/no respondió por el túnel/.test(texto(w, '.dc-nota.aviso')) && /51820/.test(texto(w, '.dc-nota.aviso')), 'dice el error y qué revisar');
    ok(/10\.99\.0\.115:3300/.test(texto(w, '.sd-dos')) && hay(w, '[data-sd=copiar][data-dir="10.99.0.115:3300"]'), 'lista lo de la central con su dirección traducida');
    const s = () => texto(w, '.sd-dos').replace(/\s+/g, ' ');
    ok(/10\.99\.0\.20allí es 192\.168\.0\.20/.test(s()) && /10\.99\.0\.115:3300allí es 192\.168\.0\.115:3300/.test(s()), 'y la que tiene de verdad en la central');
    await A('POST', '/api/_prueba/sedes', { red_central: null }); await ir(w, 'inicio'); await ir(w, 'red/sedes');
    await hasta(() => /10\.99\.0\.20/.test(s()), 'sin saber la red de la central');
    ok(!/allí es/.test(s()), 'solo enseña la traducida');
    ok(!hay(w, '[data-clave=invitar]'), 'una sede no ofrece invitar');
    ok((await A('GET', '/api/vpn')).estado === 200 && !$$(w, '.error').some((e) => !e.hidden), 'sin errores sueltos');
    abrirSd(w, 'salir'); poner(w, 'mi_contrasena', CLAVE); mandar(w);
    await hasta(() => /quita también esta sede allí/.test(w.document.body.textContent), 'si la central no se enteró, lo avisa');
  } finally { p.kill(); }
}
// Encargo 47: lo enlazado también sale en Equipos y en Monitoreo.
async function otrasPaginas() {
  const B = 'http://localhost:9005', C = 'http://localhost:9006', D = 'http://localhost:9007';
  const ps = await Promise.all([arrancarFalsa(9005, ['--listo', '--usuarios', '--vpn', '--sedes', '--monitoreo']), arrancarFalsa(9006, ['--listo', '--usuarios', '--sede-caida', '--monitoreo']), arrancarFalsa(9007, ['--listo', '--usuarios'])]);
  const limpio = (w, s) => texto(w, s).replace(/\s+/g, ' ');
  try {
    const w = await abrir(B), A = await apiComo(B, 'admin'); await entrar(w, 'admin'); await ir(w, 'equipos');
    await hasta(() => $$(w, '.eq-sede').length === 2, 'Equipos: un grupo por sede enlazada, sin las invitaciones');
    const g = () => $$(w, '.eq-sede').map((x) => x.textContent.replace(/\s+/g, ' '));
    ok(/Sede «Trabajo».*Último contacto.*crewdeck-trabajo.*En línea/.test(g()[0]), 'la conectada: en línea, último contacto y equipo');
    ok(/Casa de la playa.*hace 26 min.*Sin contacto.*No deja ver ningún equipo/.test(g()[1]), 'la caída: sin contacto, desde cuándo y sin equipos');
    ok(/10\.101\.0\.20/.test(g()[0]) && /10\.101\.0\.31:9100/.test(g()[0]) && !/192\.168/.test(g()[0]), 'con la dirección que sirve desde aquí');
    ok($$(w, '.eq-sede [data-eq=de-sede]').length === 1, 'solo ofrece vincular lo que puede tener SSH');
    clic(w, '[data-eq=nuevo]'); clic(w, '[name=eq-modo][value=agente]');
    clic(w, '.eq-sede [data-eq=de-sede]');
    const f = $(w, '.eq-modo-ssh form').elements;
    ok(!$(w, '#eq-nuevo').hidden && !$(w, '.eq-modo-ssh').hidden && f.host.value === '10.101.0.20' && f.nombre.value === 'Punto de venta' && f.puerto.value === '22' && w.document.activeElement === f.usuario, 'Vincular abre el formulario por SSH ya relleno');
    const v = await A('POST', '/api/equipos', { nombre: 'Caja', host: '10.101.0.20', puerto: 22, usuario: 'admin', contrasena: CLAVE });
    ok(v.estado < 300, 'se vincula con esa dirección (' + v.estado + ')');
    await ir(w, 'inicio'); await ir(w, 'equipos');
    await hasta(() => /Vinculado como «Caja»/.test(g()[0]) && !hay(w, '.eq-sede [data-eq=de-sede]'), 'ya vinculado: lo dice y no lo ofrece otra vez');
    await ir(w, 'monitoreo');
    await hasta(() => $$(w, '#mo-sedes li').length === 2, 'Monitoreo: las dos sedes');
    ok(/Sedes.*Trabajo.*Última vez.*En línea.*Casa de la playa.*hace 26 min.*Sin contacto/.test(limpio(w, '#mo-sedes')), 'con su estado y la última vez');
    await A('POST', '/api/_prueba/sedes', { caer: true }); await ir(w, 'inicio'); await ir(w, 'equipos');
    await hasta(() => /No se pudieron leer las sedes/.test(texto(w, '#eq-sedes')) && $$(w, '[data-eq-id]').length > 0, 'si fallan las sedes, Equipos sigue y lo dice');
    await ir(w, 'monitoreo');
    await hasta(() => /No se pudieron leer las sedes/.test(texto(w, '#mo-sedes')) && hay(w, '.mo-eq'), 'y Monitoreo también');

    const x = await abrir(C); await entrar(x, 'admin'); await ir(x, 'equipos');
    await hasta(() => /Central «Casa».*Sin contacto.*10\.99\.0\.20/.test(limpio(x, '.eq-sede')), 'en la sede sale la central');
    await ir(x, 'monitoreo');
    await hasta(() => /Central.*Casa.*Sin contacto/.test(limpio(x, '#mo-sedes')) && /no respondió por el túnel/.test(texto(x, '#mo-sedes')), 'y en Monitoreo, con el error');

    const y = await abrir(D); await entrar(y, 'admin'); await ir(y, 'equipos');
    await hasta(() => hay(y, '.eq-llave-sec'), 'Equipos sin sedes'); await espera(300);
    ok($(y, '#eq-sedes').innerHTML === '', 'no aparece nada de más');
    await ir(y, 'monitoreo'); await hasta(() => hay(y, '.mo-al-dia'), 'Monitoreo sin sedes');
    ok(!hay(y, '#mo-sedes'), 'tampoco ahí');
  } finally { ps.forEach((p) => p.kill()); }
}
(async () => {
  try { await Promise.all([unirse(), central(), sinVpn(), caida(), otrasPaginas()]); } catch (e) { ok(false, 'excepción: ' + (e && e.stack || e)); }
  ventanas.forEach((w) => w.close());
  console.log(fallos ? `${pasos - fallos}/${pasos} bien · ${fallos} mal` : `${pasos}/${pasos} bien`);
  process.exit(fallos ? 1 : 0);
})();
