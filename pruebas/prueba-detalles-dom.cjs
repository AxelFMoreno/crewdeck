/* Prueba con jsdom del encargo 55a: fondo (de Crewdeck o propio), imagen del equipo, idioma (inglés y vuelta) y
   el inicio de sesión en el idioma del servidor.
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-detalles-dom.cjs */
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
const PNG = Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), Buffer.alloc(40, 1)]);
const GIF = Buffer.from('GIF89a' + 'x'.repeat(30));
const html = (w) => w.document.documentElement;
// jsdom no tiene DataTransfer: se pone la lista de archivos a mano (con el File de Node, que fetch sabe mandar).
function subir(w, sel, buf, tipo = 'image/png', nombre = 'foto.png') {
  const x = w.document.querySelector(sel);
  Object.defineProperty(x, 'files', { value: [new File([buf], nombre, { type: tipo })], configurable: true });
  x.dispatchEvent(new w.Event('change', { bubbles: true }));
}

async function apariencia() {
  const B = 'http://localhost:8975', p = await arrancarFalsa(8975, ['--listo', '--usuarios']);
  try {
    const w = await abrir(B);
    await hasta(() => hay(w, '#l-usuario'), 'inicio de sesión');
    ok(/Inicia sesión/.test(texto(w, '#login h2')) && html(w).lang === 'es', 'en español por defecto (lang="es")');
    await entrar(w, 'admin');
    await ir(w, 'ajustes');
    await hasta(() => hay(w, '#aj-perso [data-fondo-op]'), 'Ajustes → Apariencia: fondos');
    ok($$(w, '[data-fondo-op]').map((x) => x.dataset.fondoOp).join() === 'ninguno,aurora,dunas,malla', 'cuatro fondos (sin «Mi imagen» todavía)');
    ok($(w, '[data-fondo-op=ninguno]').getAttribute('aria-pressed') === 'true' && !html(w).dataset.fondo, '«Ninguno» elegido');

    console.log('Fondo');
    clic(w, '[data-fondo-op=aurora]');
    await hasta(() => html(w).dataset.fondo === 'aurora', 'Aurora: el fondo cambia');
    ok($(w, '[data-fondo-op=aurora]').getAttribute('aria-pressed') === 'true' && w.document.activeElement === $(w, '[data-fondo-op=aurora]'), 'marcado y con el foco');
    subir(w, '[data-perso=fondo]', GIF, 'image/png', 'trampa.png');
    await hasta(() => /Solo se admiten imágenes JPEG, PNG o WebP/.test(texto(w, '#aviso')), 'una imagen que no es PNG aunque lo diga: el servidor la rechaza');
    ok(html(w).dataset.fondo === 'aurora', 'el fondo sigue igual');
    subir(w, '[data-perso=fondo]', Buffer.alloc(10), 'image/gif', 'x.gif');
    await hasta(() => /Solo se admiten/.test(texto(w, '#aviso')), 'un GIF: ni se manda');
    subir(w, '[data-perso=fondo]', PNG);
    await hasta(() => html(w).dataset.fondo === 'propio', 'mi imagen: el fondo es la imagen');
    ok(/\/api\/yo\/fondo\?v=/.test(html(w).style.getPropertyValue('--fondo-img')) && /tu imagen ya es el fondo/.test(texto(w, '#aviso')), 'con su dirección y el aviso');
    ok($(w, '[data-fondo-op=propio]') && $(w, '[data-fondo-op=propio]').getAttribute('aria-pressed') === 'true' && hay(w, '[data-perso=quitar-fondo]'), '«Mi imagen» elegida y «Quitar mi imagen»');
    clic(w, '[data-fondo-op=dunas]');
    await hasta(() => html(w).dataset.fondo === 'dunas' && !html(w).style.getPropertyValue('--fondo-img'), 'cambiar a Dunas');
    clic(w, '[data-perso=quitar-fondo]');
    await hasta(() => !hay(w, '[data-fondo-op=propio]') && /Quitaste tu imagen/.test(texto(w, '#aviso')), 'quitar mi imagen');
    ok(html(w).dataset.fondo === 'dunas', 'si no era la elegida, el fondo se queda');

    console.log('Imagen del equipo');
    ok(hay(w, '[data-perso=equipo]') && hay(w, '.aj-equipo-vacia'), 'administrador: «Imagen del equipo», vacía');
    subir(w, '[data-perso=equipo]', PNG);
    await hasta(() => hay(w, '.aj-equipo img') && /Imagen del equipo guardada/.test(texto(w, '#aviso')), 'subida');
    ok(w.document.activeElement === $(w, '[data-perso=equipo]'), 'el foco vuelve al botón de subir');
    await ir(w, 'inicio');
    await hasta(() => !$(w, '#cab-equipo').hidden, 'en Inicio, junto al saludo');
    ok(/\/api\/personalizacion\/equipo\?v=/.test($(w, '#cab-equipo').getAttribute('src')), 'con su dirección');
    await ir(w, 'docker');
    await hasta(() => $(w, '#cab-equipo').hidden, 'en otras páginas no sale');

    console.log('Idioma');
    await ir(w, 'ajustes');
    await hasta(() => hay(w, '[data-perso=idioma]'), 'el selector de idioma');
    const s = $(w, '[data-perso=idioma]');
    s.value = 'en'; s.dispatchEvent(new w.Event('change', { bubbles: true }));
    await hasta(() => html(w).lang === 'en', 'inglés: lang="en"');
    await hasta(() => texto(w, '#titulo') === 'Settings', 'el título en inglés');
    ok(texto(w, 'nav.lado a[data-ruta=inicio] .nt') === 'Home' && texto(w, 'nav.lado a[data-ruta=ajustes] .nt') === 'Settings', 'el menú en inglés');
    ok(/Language changed/.test(texto(w, '#aviso')) && w.document.activeElement === $(w, '[data-perso=idioma]'), 'aviso en inglés y el foco en el selector');
    ok(texto(w, '#aj-apariencia') === 'Appearance' && $(w, '[data-fondo-op=aurora]').textContent.trim() === 'Aurora' && /Dunes/.test(texto(w, '[data-fondo-op=dunas]')), 'Apariencia en inglés');
    ok(!/Contraseña|Usuario/.test(texto(w, '.ajustes')) && /Password|User/.test(texto(w, '.ajustes')), 'Ajustes ya sale entero en inglés (diccionario completo, 22-dic)');
    await ir(w, 'inicio');
    await hasta(() => /^Good (morning|afternoon|evening), admin$/.test(texto(w, '#titulo')), 'el saludo en inglés');
    await ir(w, 'ajustes');
    await hasta(() => hay(w, '[data-perso=idioma]'), 'de vuelta en Ajustes');
    const s2 = $(w, '[data-perso=idioma]');
    s2.value = 'es'; s2.dispatchEvent(new w.Event('change', { bubbles: true }));
    await hasta(() => html(w).lang === 'es' && texto(w, 'nav.lado a[data-ruta=inicio] .nt') === 'Inicio', 'de vuelta al español');

    console.log('Miembro');
    const w2 = await abrir(B);
    await entrar(w2, 'lucia');
    await ir(w2, 'ajustes');
    await hasta(() => hay(w2, '[data-perso=idioma]'), 'un miembro también elige fondo e idioma');
    ok(!hay(w2, '[data-perso=equipo]'), 'pero no la imagen del equipo');
    ok(!html(w2).dataset.fondo, 'el fondo de cada quien es suyo (el de admin no le llega)');
    const api = await apiComo(B, 'lucia');
    ok((await api('DELETE', '/api/personalizacion/equipo')).estado === 403, 'por la API tampoco puede quitarla');
  } finally { p.kill(); }
}

async function ingles() {
  const B = 'http://localhost:8976', p = await arrancarFalsa(8976, ['--listo', '--ingles']);
  try {
    const w = await abrir(B);
    await hasta(() => hay(w, '#l-usuario'), 'inicio de sesión');
    ok(texto(w, '#login h2') === 'Sign in' && /On crewdeck-vm\./.test(texto(w, '#login .desc')) && html(w).lang === 'en', 'servidor en inglés: el inicio de sesión también');
    ok(/Username|User/.test(texto(w, '#login')) && /Password/.test(texto(w, '#login')), 'campos en inglés');
    await entrar(w, 'admin');
    await hasta(() => texto(w, 'nav.lado a[data-ruta=ajustes] .nt') === 'Settings', 'y dentro, en inglés');
  } finally { p.kill(); }
}

(async () => {
  try { await apariencia(); await ingles(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
