/* Prueba con jsdom del encargo 57a: Ajustes → Mis dispositivos (lista, aviso de 7 días, conectar con el QR y el
   código, la lista que se pone al día sola, quitar con contraseña, lo que ve un miembro).
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-dispositivos-dom.cjs */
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
const DLG = '.bk-capa';
const aviso = (w) => texto(w, '#aviso');
async function comoApp(B, codigo, nombre, modelo) {
  const r = await fetch(B + '/api/dispositivos/conectar', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ codigo, nombre, modelo }) });
  return { estado: r.status, datos: await r.json() };
}

async function dispositivos() {
  const B = 'http://localhost:8983', p = await arrancarFalsa(8983, ['--listo', '--usuarios', '--telefono-viejo']);
  try {
    const w = await abrir(B, '#/ajustes/dispositivos');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#aj-disp .di-d'), 'Ajustes → Mis dispositivos');
    const nombres = () => $$(w, '#aj-disp .di-d b').map((x) => x.textContent);
    ok(nombres().join('|') === 'Galaxy de Lucas|Pixel de Lucía', `el administrador ve los de todos (${nombres().join(', ')})`);
    ok(/de lucia/.test(texto(w, '[data-di-id="2"]')) && !/de admin/.test(texto(w, '[data-di-id="1"]')), 'los de otro usuario dicen de quién son');
    ok(/Sin respaldar desde hace 9 días/.test(texto(w, '[data-di-id="1"]')), 'el que lleva 9 días sin respaldar lo dice');
    ok(/1234 fotos y videos \(/.test(texto(w, '[data-di-id="1"]')) && /aún no ha respaldado nada/.test(texto(w, '[data-di-id="2"]')), 'cuánto lleva cada uno');

    console.log('Conectar');
    clic(w, '[data-di=conectar]');
    await hasta(() => hay(w, '.di-codigo .di-qr svg') && w.document.activeElement === $(w, '#di-cod-t'), 'el QR, con el foco en su título');
    const codigo = texto(w, '.di-cod').replace('-', '');
    ok(/^[A-Z2-9]{8}$/.test(codigo) && texto(w, '.di-codigo').includes(B), `el código (${codigo}) y la dirección para escribirlos a mano`);
    ok(/10 minutos/.test(texto(w, '.di-codigo')) && /una sola vez/.test(texto(w, '.di-codigo')), 'dice que sirve una vez y caduca');
    let r = await comoApp(B, 'XXXX-0000', 'Mi tel', 'x');
    ok(r.estado === 403, 'un código equivocado: 403');
    r = await comoApp(B, codigo.slice(0, 4) + '-' + codigo.slice(4).toLowerCase(), 'Moto de prueba', 'motorola g84');
    ok(r.estado === 201 && r.datos.token, 'la app se conecta (con guion y minúsculas también vale)');
    await hasta(() => nombres().includes('Moto de prueba') && !hay(w, '.di-codigo'), 'la lista se pone al día sola y se cierra el código', 8000);
    ok(/quedó conectado/.test(aviso(w)), 'avisa');
    ok((await comoApp(B, codigo, 'Otra', 'y')).estado === 403, 'el código no sirve dos veces');

    console.log('Quitar');
    clic(w, '[data-di-id="1"] [data-di=quitar]');
    await hasta(() => hay(w, '[data-di-quitar] [name=mi_contrasena]') && w.document.activeElement === $(w, '[data-di-quitar] [name=mi_contrasena]'), 'pide la contraseña');
    ok(/se queda en la carpeta/.test(texto(w, '[data-di-quitar]')), 'dice que lo respaldado se queda');
    enviar(w, $(w, '[data-di-quitar]'));
    await hasta(() => /contraseña para confirmar/.test(texto(w, '[data-di-quitar] .error')), 'sin contraseña no');
    $(w, '[data-di-quitar] [name=mi_contrasena]').value = 'mala';
    enviar(w, $(w, '[data-di-quitar]'));
    await hasta(() => /no es correcta/.test(texto(w, '[data-di-quitar] .error')), 'con la contraseña mala, el error');
    $(w, '[data-di-quitar] [name=mi_contrasena]').value = 'prueba1234';
    enviar(w, $(w, '[data-di-quitar]'));
    await hasta(() => !nombres().includes('Galaxy de Lucas') && /Teléfono quitado/.test(aviso(w)), 'quitado');
    ok(w.document.activeElement === $(w, '[data-di=conectar]'), 'el foco vuelve a «Conectar un teléfono»');

    console.log('Cerrar el código');
    clic(w, '[data-di=conectar]');
    await hasta(() => hay(w, '.di-codigo'), 'otro código');
    clic(w, '[data-di=cerrar]');
    await hasta(() => !hay(w, '.di-codigo') && w.document.activeElement === $(w, '[data-di=conectar]'), 'cerrar devuelve el foco');
    w.close();

    console.log('Miembro');
    const w2 = await abrir(B, '#/ajustes/dispositivos');
    await entrar(w2, 'lucia');
    await hasta(() => hay(w2, '#aj-disp .di-d'), 'lucia ve la sección');
    ok($$(w2, '#aj-disp .di-d b').map((x) => x.textContent).join('|') === 'Pixel de Lucía', 'solo los suyos');
    w2.close();
  } finally { p.kill(); }
}

(async () => {
  try { await dispositivos(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
