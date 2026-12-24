/* Prueba con jsdom del encargo 68b: conectar un teléfono «También como VPN» (Ajustes → Mis dispositivos).
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-vpn-telefono-dom.cjs */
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
function arrancarFalsa(puerto, extra) {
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
const DLG = '.bk-capa';
const aviso = (w) => texto(w, '#aviso');
async function comoApp(B, codigo, nombre, modelo) {
  const r = await fetch(B + '/api/dispositivos/conectar', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ codigo, nombre, modelo }) });
  return { estado: r.status, datos: await r.json() };
}

const CLAVE = 'A'.repeat(43) + '=';
async function vpnTelefono() {
  const B = 'http://localhost:9061', p = await arrancarFalsa(9061, ['--listo', '--usuarios', '--vpn-telefono']);
  try {
    const w = await abrir(B, '#/ajustes/dispositivos');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#aj-disp [data-di=conectar]'), 'Ajustes → Mis dispositivos');
    ok(hay(w, '#di-vpn') && !$(w, '#di-vpn').checked, 'con la VPN encendida, el administrador ve la casilla «También como VPN» sin marcar');
    ok(/personas de confianza/.test(texto(w, '.di-vpn')), 'avisa de que es solo para personas de confianza');

    console.log('Sin la casilla: como siempre');
    clic(w, '[data-di=conectar]');
    await hasta(() => hay(w, '.di-codigo'), 'el código');
    ok(!hay(w, '.di-vpn-nota'), 'sin la casilla, el código no habla de la VPN');
    let codigo = texto(w, '.di-cod').replace('-', '');
    let r = await comoApp(B, codigo, 'Moto', 'g84');
    ok(r.estado === 201 && r.datos.vpn === null, 'la app se conecta sin VPN');
    await hasta(() => hay(w, '[data-di-id="1"]') && !/VPN/.test(texto(w, '[data-di-id="1"]')), 'en la lista, sin la marca de VPN', 8000);

    console.log('Con la casilla');
    $(w, '#di-vpn').checked = true;
    clic(w, '[data-di=conectar]');
    await hasta(() => hay(w, '.di-vpn-nota'), 'el código dice que incluye la VPN');
    ok(/pedirá permiso para crear una VPN/.test(texto(w, '.di-vpn-nota')) && /sin abrir puertos/.test(texto(w, '.di-vpn-nota')), 'explica lo que pasará en el teléfono');
    codigo = texto(w, '.di-cod').replace('-', '');
    r = await comoApp(B, codigo, 'Galaxy', 'S23');
    ok(r.estado === 400 && /actualiza la app/.test(r.datos.error), 'una app vieja sin clave: 400, y el código no se gasta');
    r = await fetch(B + '/api/dispositivos/conectar', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ codigo, nombre: 'Galaxy', modelo: 'S23', clave_wg: CLAVE }) }).then(async (x) => ({ estado: x.status, datos: await x.json() }));
    ok(r.estado === 201 && r.datos.vpn && r.datos.vpn.ws === '/api/vpn/ws' && /^10\.73\.0\.\d+\/32$/.test(r.datos.vpn.direccion), 'con su clave: 201 con la dirección y el WebSocket');
    ok(r.datos.vpn && !JSON.stringify(r.datos.vpn).includes('PrivateKey'), 'no viaja ninguna clave privada');
    await hasta(() => /VPN · 10\.73\.0\.\d+/.test(texto(w, '#aj-disp')), 'en la lista, la marca «VPN» con su dirección', 8000);
    ok($(w, '#di-vpn') && $(w, '#di-vpn').checked, 'la casilla se recuerda mientras está la página');
    w.close();

    console.log('Un miembro');
    const pide = await apiComo(B, 'lucia');
    const v = await pide('GET', '/api/dispositivos');
    ok(v.estado === 200 && v.datos.vpn_disponible === false, 'a un miembro no se le ofrece la VPN');
    const c = await pide('POST', '/api/dispositivos/codigo', { direccion: B, vpn: true });
    ok(c.estado === 403, 'y si la pide igual: 403');
    const w2 = await abrir(B, '#/ajustes/dispositivos');
    await entrar(w2, 'lucia');
    await hasta(() => hay(w2, '#aj-disp [data-di=conectar]'), 'lucia ve «Conectar un teléfono»');
    ok(!hay(w2, '#di-vpn'), 'sin la casilla de la VPN');
    w2.close();
  } finally { p.kill(); }
}

async function sinVpn() {
  const B = 'http://localhost:9062', p = await arrancarFalsa(9062, ['--listo', '--usuarios']);
  try {
    const w = await abrir(B, '#/ajustes/dispositivos');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#aj-disp [data-di=conectar]'), 'con la VPN apagada');
    ok(!hay(w, '#di-vpn'), 'no hay casilla de VPN');
    const pide = await apiComo(B, 'admin');
    ok((await pide('POST', '/api/dispositivos/codigo', { direccion: B, vpn: true })).estado === 409, 'pedirla igual: 409 (enciéndela antes)');
    w.close();
  } finally { p.kill(); }
}

(async () => {
  try { await vpnTelefono(); await sinVpn(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
