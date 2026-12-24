/* Prueba con jsdom del encargo 69: Televisores y bocinas (DLNA) en Ajustes.
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-dlna-dom.cjs */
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
const tarjeta = (w, n) => $$(w, '#ag-lista article.ag').find((t) => t.querySelector('h3').textContent === n);

async function dlna() {
  const B = 'http://localhost:9081', p = await arrancarFalsa(9081, ['--listo', '--usuarios']);
  try {
    const a = await apiComo(B, 'admin');
    for (const c of [].concat((await a('GET', '/api/carpetas')).datos || [])) await a('DELETE', `/api/carpetas/${c.id}`);
    const w = await abrir(B, '#/ajustes/dlna');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#aj-dlna') && hay(w, '#aj-dlna-c .nota a[href="#/agentes"]'), 'sin carpetas: dice dónde crearlas');
    ok(/Apagado/.test(texto(w, '#aj-dlna-c')) && !hay(w, '#aj-dlna-c form'), 'apagado y sin formulario');
    for (const [nombre, ruta] of [['peliculas', '/srv/datos/peliculas'], ['musica', '/home/lucas/Descargas']]) await a('POST', '/api/carpetas', { nombre, ruta });
    await ir(w, 'inicio'); await ir(w, 'ajustes/dlna');
    await hasta(() => hay(w, '#aj-dlna-c [data-dlna=form]'), 'con carpetas: el formulario');
    const f = '#aj-dlna-c [data-dlna=form]';
    ok($(w, `${f} [name=nombre]`).value === 'Crewdeck (servidor-casa)' && $$(w, `${f} [name=carpeta]`).length === 2 && $$(w, `${f} [name=carpeta]:checked`).length === 0, 'nombre por omisión y las dos carpetas sin marcar');
    ok($$(w, `${f} select`)[0].options.length === 4 && /Películas y videos/.test($$(w, `${f} select`)[0].textContent), 'cada carpeta dice qué tiene (cuatro opciones)');
    ok(/Encender/.test(texto(w, `${f} button[type=submit]`)) && !hay(w, `${f} [data-dlna=apagar]`), 'botón «Encender»');
    clic(w, `${f} button[type=submit]`);
    await hasta(() => /al menos una carpeta/.test(texto(w, `${f} .error`)), 'sin carpetas elegidas: lo dice');
    const fila = (n) => $$(w, `${f} .dl-fila`).find((li) => li.querySelector('b').textContent === n);
    const cm = fila('musica').querySelector('[name=carpeta]'), cp = fila('peliculas').querySelector('[name=carpeta]');
    cm.checked = true; cp.checked = true;
    fila('musica').querySelector('select').value = 'A'; fila('peliculas').querySelector('select').value = 'V';
    escribir(w, `${f} [name=nombre]`, 'Tele <sala>');
    clic(w, `${f} button[type=submit]`);
    await hasta(() => /de 1 a 40 caracteres/.test(texto(w, `${f} .error`)), 'un nombre con < >: lo dice');
    escribir(w, `${f} [name=nombre]`, 'Tele de la sala');
    clic(w, `${f} button[type=submit]`);
    await hasta(() => /Preparando el servidor/.test(texto(w, '#aj-dlna-c .dl-cab')), 'la primera vez: «Preparando el servidor»');
    ok($(w, '#aj-dlna-c button[type=submit]').disabled && $(w, '#aj-dlna-c [data-dlna=apagar]').disabled, 'mientras tanto, los botones quietos');
    await hasta(() => /Encendido/.test(texto(w, '#aj-dlna-c .dl-cab')), 'luego: encendido (mirando cada 2 s)', 9000);
    ok(/Comparte 12 videos, 340 canciones y 0 fotos/.test(texto(w, '#aj-dlna-c')) && /búscalo como Tele de la sala/.test(texto(w, '#aj-dlna-c')), 'cuántos archivos comparte y cómo buscarlo en la tele');
    const d = (await a('GET', '/api/dlna')).datos;
    ok(d.carpetas.map((c) => `${c.nombre}:${c.tipo}`).sort().join() === 'musica:A,peliculas:V', 'guardó cada carpeta con su tipo');
    ok(/Guardar cambios/.test(texto(w, '#aj-dlna-c button[type=submit]')) && hay(w, '#aj-dlna-c [data-dlna=releer]'), 'encendido: «Guardar cambios», «Volver a leer» y «Apagar»');
    clic(w, '#aj-dlna-c [data-dlna=releer]');
    await hasta(() => /Volviendo a leer/.test(aviso(w)), 'volver a leer las carpetas');
    await hasta(() => /Encendido/.test(texto(w, '#aj-dlna-c .dl-cab')), 'y vuelve a quedar encendido', 9000);
    ok((await a('GET', '/api/dlna')).datos.activo === true, 'sigue activo');
    clic(w, '#aj-dlna-c [data-dlna=apagar]');
    await hasta(() => /Apagado/.test(texto(w, '#aj-dlna-c .dl-cab')) && /ya no ven tus carpetas/.test(aviso(w)), 'apagar');
    ok($$(w, `${f} [name=carpeta]:checked`).length === 2 && /Encender/.test(texto(w, `${f} button[type=submit]`)), 'recuerda las carpetas para la próxima vez');
    await ir(w, 'inicio'); await ir(w, 'ajustes/complementos');
    await hasta(() => hay(w, '#aj-comp a[href="#/ajustes/dlna"]'), 'Complementos enlaza a «Televisores y bocinas»');
    await espera(800); w.close();
  } finally { p.kill(); }
}

async function puertoOcupado() {
  const B = 'http://localhost:9082', p = await arrancarFalsa(9082, ['--listo', '--usuarios', '--dlna-puerto-ocupado']);
  try {
    const a = await apiComo(B, 'admin');
    await a('POST', '/api/carpetas', { nombre: 'fotos', ruta: '/srv/datos/fotos' });
    const w = await abrir(B, '#/ajustes/dlna');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#aj-dlna-c [data-dlna=form]'), 'formulario');
    $(w, '#aj-dlna-c [name=carpeta]').checked = true;
    clic(w, '#aj-dlna-c button[type=submit]');
    await hasta(() => /puerto 8200 ya lo usa otro programa/.test(texto(w, '#aj-dlna-c .error')) && /No está funcionando/.test(texto(w, '#aj-dlna-c .dl-cab')), 'el puerto ocupado: lo explica', 9000);
    await espera(800); w.close();
    const r = await fetch(B + '/api/dlna');
    ok(r.status === 401, 'sin sesión: 401');
  } finally { p.kill(); }
}

(async () => {
  try { await dlna(); await puertoOcupado(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
