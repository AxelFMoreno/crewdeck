/* Prueba con jsdom del encargo 60: «Mi router» en Inicio (añadir para mí o para la casa, «No, gracias», un miembro no lo ve,
   un router sin página web no se ofrece).
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-router-dom.cjs */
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

async function anadir() {
  const B = 'http://localhost:8987', p = await arrancarFalsa(8987, ['--listo', '--usuarios', '--router']);
  try {
    let w = await abrir(B, '#/inicio');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#ini-router .ini-router'), 'Inicio ofrece «Mi router»');
    ok(/192\.168\.0\.1/.test(texto(w, '#ini-router')) && /no guarda su contraseña/.test(texto(w, '#ini-router')), 'con la dirección y sin pedir su clave');
    ok($$(w, '#ini-router [data-rt]').length === 3, 'añadir para mí, para la casa, o no');
    clic(w, '#ini-router [data-rt=mio]');
    await hasta(() => !hay(w, '#ini-router .ini-router') && /ya está en tus apps del menú/.test(aviso(w)), 'añadido: la tarjeta se va y lo dice');
    await hasta(() => $$(w, '#nav-apps a').some((a) => /Mi router/.test(a.textContent)), 'aparece en el menú (Mis apps se enciende)');
    w.close();
    w = await abrir(B, '#/inicio');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#tarjetas-sistema .anillo'), 'Inicio otra vez');
    await new Promise((r) => setTimeout(r, 600));
    ok(!hay(w, '#ini-router .ini-router'), 'ya está: no lo vuelve a ofrecer');
    w.close();
    w = await abrir(B, '#/inicio');
    await entrar(w, 'lucia');
    await hasta(() => hay(w, '#tarjetas-sistema .anillo'), 'lucia: Inicio');
    await new Promise((r) => setTimeout(r, 600));
    ok(!hay(w, '#ini-router'), 'un miembro no lo ve');
    w.close();
  } finally { p.kill(); }
}

async function casaYNo() {
  const B = 'http://localhost:8988', p = await arrancarFalsa(8988, ['--listo', '--usuarios', '--router']);
  try {
    let w = await abrir(B, '#/inicio');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#ini-router .ini-router'), 'la tarjeta');
    clic(w, '#ini-router [data-rt=no]');
    await hasta(() => !hay(w, '#ini-router .ini-router') && /no te lo volvemos a ofrecer/.test(aviso(w)), '«No, gracias»');
    w.close();
    w = await abrir(B, '#/inicio');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#tarjetas-sistema .anillo'), 'Inicio otra vez');
    await new Promise((r) => setTimeout(r, 600));
    ok(!hay(w, '#ini-router .ini-router'), 'descartado: no vuelve a salir');
    const r = await (await apiComo(B, 'admin'))('POST', '/api/accesos/router', { compartido: true });
    ok(r.estado === 201 && r.datos.nombre === 'Mi router' && r.datos.compartido, `se puede añadir para la casa (${JSON.stringify(r).slice(0, 120)})`);
    w.close();
    const l = await (await apiComo(B, 'lucia'))('GET', '/api/accesos');
    ok(l.datos.accesos.some((x) => x.nombre === 'Mi router' && x.compartido && !x.editable), 'compartido: lucia lo tiene en sus apps, sin poder cambiarlo');
  } finally { p.kill(); }
}

async function mudo() {
  const B = 'http://localhost:8989', p = await arrancarFalsa(8989, ['--listo', '--router-mudo']);
  try {
    const w = await abrir(B, '#/inicio');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#tarjetas-sistema .anillo'), 'Inicio');
    await new Promise((r) => setTimeout(r, 600));
    ok(!hay(w, '#ini-router .ini-router'), 'si el router no tiene página web, no se ofrece');
  } finally { p.kill(); }
}

(async () => {
  try { console.log('Añadir'); await anadir(); console.log('Casa y No'); await casaYNo(); console.log('Mudo'); await mudo(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
