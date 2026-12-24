/* Prueba con jsdom del encargo 68a: Tailscale en Red (instalar con el botón común, conectar con el enlace de inicio de sesión
   y su QR, la ruta de la red de casa, desconectar, cerrar sesión, tailscaled caído).
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-tailscale-dom.cjs */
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
const TS = '#rd-tailscale';

async function instalarYConectar() {
  const B = 'http://localhost:9041', p = await arrancarFalsa(9041, ['--listo']);
  try {
    const w = await abrir(B, '#/red');
    await entrar(w, 'admin');
    await hasta(() => hay(w, `${TS} [data-inst=tailscale] button`), 'Red: la tarjeta de Tailscale con «Instalar Tailscale»', 10000);
    ok(/la VPN de Crewdeck o las dos/.test(texto(w, TS)) && /también en iPhone/.test(texto(w, TS)), 'explica que se puede elegir esta, la VPN de Crewdeck o las dos');
    clic(w, `${TS} [data-inst=tailscale] [data-inst-b=abrir]`);
    await hasta(() => hay(w, `${TS} [data-inst=tailscale] input[type=password]`), 'instalar pide la contraseña');
    $(w, `${TS} [data-inst=tailscale] input[type=password]`).value = 'prueba1234';
    enviar(w, $(w, `${TS} [data-inst=tailscale] form`));
    await hasta(() => hay(w, `${TS} [data-ts=abrir]`), 'instalado: «Conectar con Tailscale»', 20000);
    clic(w, `${TS} [data-ts=abrir]`);
    await hasta(() => hay(w, '[data-ts-form=conectar]') && w.document.activeElement === $(w, '[data-ts-form=conectar] [name=mi_contrasena]'), 'el formulario, con el foco en la contraseña');
    ok(!$(w, '[data-ts-form=conectar] [name=red_casa]').checked && /192\.168\.0\.0\/24/.test(texto(w, '[data-ts-form=conectar]')), 'ofrece dar acceso a la red de casa, sin marcar (se elige)');
    enviar(w, $(w, '[data-ts-form=conectar]'));
    await hasta(() => /contraseña de Crewdeck/.test(texto(w, '[data-ts-form=conectar] .error')), 'sin contraseña no');
    $(w, '[data-ts-form=conectar] [name=mi_contrasena]').value = 'mala';
    enviar(w, $(w, '[data-ts-form=conectar]'));
    await hasta(() => /no es correcta/.test(texto(w, '[data-ts-form=conectar] .error')), 'con una contraseña mala, lo dice');
    ok($(w, '[data-ts-form=conectar] [name=modo][value=sencillo]').checked && hay(w, '[data-ts-form=conectar] [name=modo][value=cerrado]') && /Más cerrado/.test(texto(w, '[data-ts-form=conectar] .ts-modo')), 'los dos modos, «Sencillo» marcado');
    $(w, '[data-ts-form=conectar] [name=modo][value=cerrado]').checked = true;   // se elige el modo «Más cerrado»
    $(w, '[data-ts-form=conectar] [name=red_casa]').checked = true;   // se elige dar acceso a la red de casa
    $(w, '[data-ts-form=conectar] [name=mi_contrasena]').value = 'prueba1234';
    enviar(w, $(w, '[data-ts-form=conectar]'));
    await hasta(() => /Conectando|Esperando/.test(texto(w, `${TS} .chip`)) && w.document.activeElement === $(w, '#ts-t'), 'conectando, con el foco en el título');
    await hasta(() => hay(w, `${TS} a[href="https://login.tailscale.com/a/1a2b3c4d5e"]`), 'aparece el enlace para iniciar sesión, sin terminal', 10000);
    ok(/Esperando tu inicio de sesión/.test(texto(w, `${TS} .chip`)) && hay(w, `${TS} .ts-qr .di-qr svg`) && $(w, `${TS} [data-ts=copiar]`).dataset.texto.startsWith('https://login.tailscale.com/'), 'con su QR y el botón de copiar');
    await fetch(B + '/api/_prueba/tailscale-aceptar', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' });
    await hasta(() => /Conectado/.test(texto(w, `${TS} .chip`)), 'al iniciar sesión, la tarjeta cambia sola', 10000);
    ok(/100\.101\.102\.103/.test(texto(w, TS)) && /crewdeck\.tail1234\.ts\.net/.test(texto(w, TS)) && /lucas@ejemplo\.com/.test(texto(w, TS)), 'la IP, el nombre y la red de Tailscale');
    ok(/Falta un paso para llegar a la red de casa/.test(texto(w, TS)) && hay(w, `${TS} a[href="https://login.tailscale.com/admin/machines"]`), 'falta aprobar la ruta: lo explica con el enlace a la consola');
    ok(/http:\/\/100\.101\.102\.103:9041\//.test(texto(w, TS)), 'dice qué dirección abrir en el teléfono o la computadora');
    ok(/ModoMás cerrado/.test(texto(w, `${TS} .ts-datos`).replace(/\s/g, ' ').replace(/Modo\s*/, 'Modo')), 'muestra el modo elegido');
    clic(w, `${TS} [data-ts=desconectar]`);
    await hasta(() => /Desconectado/.test(texto(w, `${TS} .chip`)) && /Tailscale desconectado/.test(aviso(w)) && hay(w, `${TS} [data-ts=abrir]`), 'desconectar');
    ok(/Volver a conectar/.test(texto(w, `${TS} [data-ts=abrir]`)) && w.document.activeElement === $(w, `${TS} [data-ts=abrir]`), '«Volver a conectar», con el foco ahí');
    clic(w, `${TS} [data-ts=abrir]`);
    await hasta(() => hay(w, '[data-ts-form=conectar]'), 'otra vez el formulario');
    ok($(w, '[data-ts-form=conectar] [name=modo][value=cerrado]').checked, 'recuerda el modo «Más cerrado»');
  } finally { p.kill(); }
}

async function cerrarSesion() {
  const B = 'http://localhost:9042', p = await arrancarFalsa(9042, ['--listo', '--tailscale-conectado']);
  try {
    const w = await abrir(B, '#/red');
    await entrar(w, 'admin');
    await hasta(() => /Conectado/.test(texto(w, `${TS} .chip`)), 'ya conectado', 10000);
    clic(w, `${TS} [data-ts=abrir-salir]`);
    await hasta(() => hay(w, '[data-ts-form=salir]'), 'cerrar sesión pide la contraseña');
    $(w, '[data-ts-form=salir] [name=mi_contrasena]').value = 'prueba1234';
    enviar(w, $(w, '[data-ts-form=salir]'));
    await hasta(() => /salió de tu red de Tailscale/.test(aviso(w)) && /Conectar con Tailscale/.test(texto(w, `${TS} [data-ts=abrir]`)), 'sesión cerrada: vuelve a «Conectar con Tailscale»');
  } finally { p.kill(); }
}

async function sinRedDeCasa() {
  const B = 'http://localhost:9043', p = await arrancarFalsa(9043, ['--listo', '--tailscale']);
  try {
    const w = await abrir(B, '#/red');
    await entrar(w, 'admin');
    await hasta(() => hay(w, `${TS} [data-ts=abrir]`), 'instalado, sin sesión', 10000);
    clic(w, `${TS} [data-ts=abrir]`);
    await hasta(() => hay(w, '[data-ts-form=conectar]'), 'el formulario');
    $(w, '[data-ts-form=conectar] [name=red_casa]').checked = false;
    $(w, '[data-ts-form=conectar] [name=mi_contrasena]').value = 'prueba1234';
    enviar(w, $(w, '[data-ts-form=conectar]'));
    await hasta(() => hay(w, `${TS} a[href^="https://login.tailscale.com/a/"]`), 'el enlace', 10000);
    await fetch(B + '/api/_prueba/tailscale-aceptar', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' });
    await hasta(() => /Conectado/.test(texto(w, `${TS} .chip`)), 'conectado', 10000);
    ok(/Solo se llega a Crewdeck/.test(texto(w, TS)) && !/Falta un paso/.test(texto(w, TS)), 'sin la red de casa: solo Crewdeck, sin pedir aprobar rutas');
  } finally { p.kill(); }
}

async function caido() {
  const B = 'http://localhost:9044', p = await arrancarFalsa(9044, ['--listo', '--tailscale-caido']);
  try {
    const w = await abrir(B, '#/red');
    await entrar(w, 'admin');
    await hasta(() => /tailscaled/.test(texto(w, `${TS} .error`)) && hay(w, `${TS} [data-ts=recargar]`), 'si tailscaled no responde, lo dice y deja reintentar', 10000);
  } finally { p.kill(); }
}

(async () => {
  try {
    console.log('Instalar y conectar'); await instalarYConectar();
    console.log('Cerrar sesión'); await cerrarSesion();
    console.log('Sin la red de casa'); await sinRedDeCasa();
    console.log('Caído'); await caido();
  } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
