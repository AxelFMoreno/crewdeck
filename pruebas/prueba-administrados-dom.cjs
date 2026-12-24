/* Prueba con jsdom del encargo 39 (fase 5): «Encontrados en tu red», órdenes del agente en la ficha y Ajustes > Desinstalar.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-administrados-dom.cjs */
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
const marcar = (w, sel, v = true) => { const e = w.document.querySelector(sel); e.checked = v; e.dispatchEvent(new w.Event('change', { bubbles: true })); };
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
const EN = '.eq-en', F = '#eq-en-f';
const boton = (w, i = 0) => w.document.querySelectorAll('[data-eq-en=vincular]')[i];
const errF = (w) => { const e = w.document.querySelector(F + ' .error'); return e && !e.hidden ? e.textContent : ''; };
const mandar = (w, codigo) => { if (codigo != null) escribir(w, F + ' [name=codigo]', codigo); enviar(w, w.document.querySelector(F)); };
const tarjeta = (w, n) => [...w.document.querySelectorAll('[data-eq-id]')].find((x) => x.querySelector('h3').textContent === n);
const agregar = async (w) => { await ir(w, 'equipos'); await hasta(() => w.document.querySelector('[data-eq=nuevo]'), 'página Equipos'); clic(w, '[data-eq=nuevo]'); };

(async () => {
  const U = (p) => 'http://localhost:' + p, ps = await Promise.all([
    arrancarFalsa(8881, ['--listo', '--usuarios', '--encontrados', '--monitoreo']), arrancarFalsa(8882, ['--listo']), arrancarFalsa(8883, ['--listo', '--encontrados-falla'])]);
  try {
    console.log('Encontrados en tu red');
    const w = await abrir(U(8881)), d = w.document, peticiones = [], f0 = w.fetch;
    let copiado = '';
    d.execCommand = () => { copiado = d.body.querySelector(':scope > textarea').value; return true; };
    w.fetch = (u, o) => { peticiones.push({ u: String(u), o: o || {} }); return f0(u, o); };
    const busquedas = () => peticiones.filter((x) => x.u.endsWith('/encontrados')).length;
    await entrar(w, 'admin'); await agregar(w);
    ok(/Agregar equipo/.test(texto(w, '[data-eq=nuevo]')) && d.activeElement.id === 'eq-nuevo-t', 'se abre «Agregar equipo» con el foco en su título');
    ok(/Buscando/.test(texto(w, EN)) && d.querySelector('[data-eq-en=buscar]').disabled, 'indica que está buscando');
    ok(d.querySelector(EN).compareDocumentPosition(d.querySelector('.eq-modo')) & 4, 'va arriba de SSH y el código manual');
    await hasta(() => boton(w, 1), 'salen los dos equipos');
    ok(/mini-sala/.test(texto(w, EN)) && /192\.168\.0\.61/.test(texto(w, EN)) && /Ubuntu 24\.04\.1 LTS · x86_64 · agente 0\.9\.0/.test(texto(w, EN)), 'nombre, IP, sistema y versión');
    ok(/2 equipos listos/.test(texto(w, EN)) && !d.querySelector('.eq-en-nada'), 'cuenta los equipos y no enseña cómo instalar');
    const n = busquedas(); d.querySelector('[data-eq-en=buscar]').focus(); clic(w, '[data-eq-en=buscar]');
    ok(/Buscando/.test(texto(w, EN)), '«Buscar otra vez» vuelve a buscar');
    await hasta(() => boton(w, 1) && busquedas() === n + 1, 'y pide la lista una sola vez');
    ok(d.activeElement === d.querySelector('[data-eq-en=buscar]'), 'el foco vuelve al botón');

    console.log('Vincular');
    boton(w).click();
    ok(d.activeElement.name === 'codigo' && /mini-sala/.test(texto(w, '#bk-dlg-t')), 'diálogo con el foco en el código');
    ok(/instalador/.test(texto(w, F)) && !d.querySelector(F + ' code') && /Con el agente de equipo/.test(texto(w, F)), 'explica dónde se ve el código, sin órdenes de terminal');
    const v = () => peticiones.filter((x) => x.u.endsWith('/vincular')).length;
    mandar(w, '12345'); ok(/6 números/.test(errF(w)) && v() === 0, 'código corto: avisa sin llamar al servidor');
    mandar(w, '999999'); ok(d.querySelector(F + ' [type=submit]').disabled, 'botón ocupado');
    mandar(w); ok(v() === 1, 'no se envía dos veces');
    await hasta(() => /Código equivocado/.test(errF(w)) && /5 intentos/.test(errF(w)), 'código equivocado (403)');
    ok(d.activeElement.name === 'codigo' && !d.querySelector(F + ' [type=submit]').disabled, 'se puede corregir');
    d.querySelector('.bk-capa').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    ok(!d.querySelector(F) && d.activeElement === boton(w), 'Escape cierra y devuelve el foco');
    boton(w, 1).click(); mandar(w, '123456'); await hasta(() => /no responde/.test(errF(w)), 'equipo que no responde (502)');
    clic(w, '.bk-capa [data-bk-dlg=cerrar]');
    boton(w).click(); escribir(w, F + ' [name=nombre]', 'Mini <b>sala</b>'); mandar(w, '123 456');
    await hasta(() => tarjeta(w, 'Mini <b>sala</b>'), 'vinculado: aparece su tarjeta con el nombre elegido (escapado)');
    const c = JSON.parse(peticiones.filter((x) => x.u.endsWith('/vincular')).pop().o.body);
    ok(c.host === '192.168.0.61' && c.puerto === 8091 && c.codigo === '123456' && c.nombre === 'Mini <b>sala</b>', 'manda host, puerto, código sin espacios y nombre');
    ok(!d.querySelector(F) && d.activeElement === tarjeta(w, 'Mini <b>sala</b>').querySelector('h3'), 'el foco va a la tarjeta nueva');
    clic(w, '[data-eq=nuevo]'); await hasta(() => d.querySelectorAll('[data-eq-en=vincular]').length === 1, 'ya no sale entre los encontrados');

    console.log('Ficha de un equipo con agente');
    const t = tarjeta(w, 'Mini <b>sala</b>'), ba = t.querySelector('[data-eq=agente]');
    ba.click();
    const pag = t.querySelector('.eq-pag'), fd = pag.querySelector('[data-eq-desag]');
    ok(!pag.hidden && ba.getAttribute('aria-expanded') === 'true' && !pag.querySelector('code') && fd && d.activeElement === fd.elements.usuario, 'sin órdenes: usuario y contraseña para desinstalar');
    fd.dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
    await hasta(() => /usuario/.test(fd.querySelector('.error').textContent), 'sin usuario: lo pide');
    fd.elements.usuario.value = 'ana'; fd.elements.contrasena.value = 'mala';
    fd.dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
    await hasta(() => /incorrectos/.test(fd.querySelector('.error').textContent) && fd.elements.contrasena.value === '', 'contraseña mala: lo dice y la borra');
    ba.click(); ok(pag.hidden && ba.getAttribute('aria-expanded') === 'false', 'se vuelve a cerrar');
    ok(!tarjeta(w, 'nas-casa').querySelector('[data-eq=agente]'), 'un equipo por SSH no las muestra');
    t.querySelector('[data-eq=quitar]').click();
    ok(/agente sigue instalado/.test(t.querySelector('.eq-panel').textContent) && !/authorized_keys/.test(t.querySelector('.eq-panel').textContent), 'Quitar explica lo que pasa con el agente');
    tarjeta(w, 'nas-casa').querySelector('[data-eq=quitar]').click();
    ok(/authorized_keys/.test(tarjeta(w, 'nas-casa').querySelector('.eq-panel').textContent), 'y por SSH sigue hablando de la llave');

    console.log('Cerrar mientras vincula y salir mientras busca');
    boton(w).click(); mandar(w, '123456'); clic(w, '.bk-capa [data-bk-dlg=cerrar]');
    await hasta(() => /No se vinculó «raspi-taller»/.test(d.body.textContent), 'si falla con el diálogo cerrado, avisa');
    clic(w, '[data-eq-en=buscar]'); await ir(w, 'ajustes'); await espera(1000);
    ok(d.querySelector('#aj-des'), 'cambiar de página mientras busca no estorba');

    console.log('Ajustes > Desinstalar');
    const s = d.querySelector('#aj-des').closest('section'), x = s.textContent;
    ok(/servicio/.test(x) && /\/usr\/local\/bin\/crewdeck/.test(x), 'dice qué se quita');
    ok(/discos de datos: nunca se tocan/.test(x) && /solo se borran si respondes que sí/.test(x), 'y qué se queda');
    ok(s.querySelector('a[href="#/respaldos"]') && /Hacer un respaldo antes/.test(x), 'lleva a Respaldos');
    s.querySelector('[data-aj-des=copiar]').click(); await espera(50); ok(copiado === 'sudo crewdeck desinstalar', 'copia la orden');
    ok([...s.querySelectorAll('button')].length === 1, 'ningún botón desinstala desde la web');

    console.log('Sin equipos, fallo y permisos');
    const w2 = await abrir(U(8882)); await entrar(w2, 'admin'); await agregar(w2);
    await hasta(() => /No se encontró ninguno/.test(texto(w2, EN)), 'sin equipos');
    ok(!w2.document.querySelector('.eq-en-nada code') && /Con el agente de equipo/.test(texto(w2, EN)), 'explica cómo instalar el agente, sin terminal');
    const w3 = await abrir(U(8883)); await entrar(w3, 'admin'); await agregar(w3);
    await hasta(() => /No se pudo buscar en la red/.test(texto(w3, EN)) && !w3.document.querySelector('[data-eq-en=buscar]').disabled, 'si falla la búsqueda, se puede repetir');
    ok(!w3.document.querySelector('.eq-en-nada') && w3.document.querySelector('#eq-nuevo [name=host]'), 'y lo demás sigue disponible');
    const w4 = await abrir(U(8881)); await entrar(w4, 'lucia'); await ir(w4, 'ajustes');
    ok(w4.document.querySelector('#aj-cuenta') && !w4.document.querySelector('#aj-des'), 'quien no administra no ve Desinstalar');
    await espera(300);
  } catch (e) {
    fallos++; console.log('  MAL  · excepción:', e && e.stack || e);
  } finally {
    for (const v of ventanas) try { v.close(); } catch (e) { /* nada */ }
    ps.forEach((p) => p.kill());
    console.log(`\n${pasos - fallos}/${pasos} bien${fallos ? ` · ${fallos} mal` : ''}`);
    process.exit(fallos ? 1 : 0);
  }
})();
