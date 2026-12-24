/* Prueba con jsdom del encargo 70: buscar por significado (notas y archivos) con la IA local.
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-busqueda-ia-dom.cjs */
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

async function busqueda() {
  const B = 'http://localhost:9091', p = await arrancarFalsa(9091, ['--listo', '--usuarios', '--ia']);
  try {
    const w = await abrir(B, '#/buscar?q=pan');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#bq-conf [data-bq=activar]'), 'sin activar: el administrador ve «Activar» con la IA local');
    ok($(w, '#bq-q').value === 'pan' && $$(w, '#bq-conf [name=servidor] option').length === 1 && /granite-embedding:278m/.test(texto(w, '#bq-conf')), 'la pregunta del enlace, el servidor y el modelo que hace falta');
    clic(w, '.bq [data-bq=buscar] button[type=submit]');
    await hasta(() => /aún no está activada/.test(texto(w, '.bq [data-bq=buscar] .error')), 'buscar sin activar: lo dice');
    clic(w, '#bq-conf [data-bq=activar] button[type=submit]');
    await hasta(() => /Bajando el modelo de búsqueda \(49 %\)/.test(texto(w, '#bq-conf')), 'baja el modelo (con su avance)');
    await hasta(() => /Leyendo 3 de 37/.test(texto(w, '#bq-conf')), 'luego lee', 8000);
    await hasta(() => /37 documentos leídos/.test(texto(w, '#bq-conf')), 'y termina', 8000);
    ok(/Tus notas y las compartidas: siempre/.test(texto(w, '#bq-conf')) && /Ninguna todavía/.test(texto(w, '#bq-conf')), 'notas siempre; carpetas, ninguna aún');
    ok($$(w, '#bq-conf [name=fuente] option').length >= 2, 'un administrador elige entre todas sus fuentes');
    $(w, '#bq-conf [name=fuente]').value = 'personal';
    escribir(w, '#bq-conf [name=ruta]', '/no-existe');
    clic(w, '#bq-conf [data-bq=carpeta] button[type=submit]');
    await hasta(() => /no existe/.test(texto(w, '#bq-conf [data-bq=carpeta] .error')), 'una carpeta que no existe: lo dice');
    escribir(w, '#bq-conf [name=ruta]', '/recetas');
    clic(w, '#bq-conf [data-bq=carpeta] button[type=submit]');
    await hasta(() => $$(w, '#bq-conf .bq-c').length === 1 && /Mi carpeta\s*\/recetas/.test(texto(w, '#bq-conf .bq-c')), 'añadida: «Mi carpeta /recetas»');
    escribir(w, '#bq-q', 'cómo hago pan de elote');
    clic(w, '.bq [data-bq=buscar] button[type=submit]');
    await hasta(() => $$(w, '#bq-res .bq-r').length === 2, 'dos resultados');
    const [r1, r2] = $$(w, '#bq-res .bq-r a');
    ok(r1.getAttribute('href') === '#/notas/1' && /Receta del pan de elote/.test(r1.textContent) && /se parece 83 %/.test(r1.textContent), 'la nota primero, con cuánto se parece');
    ok(r2.getAttribute('href') === '#/archivos?f=personal&r=%2Frecetas' && /recetas\.md/.test(r2.textContent) && /Mi carpeta/.test(r2.textContent), 'el archivo, con enlace a su carpeta');
    ok(w.location.hash === '#/buscar?q=c%C3%B3mo%20hago%20pan%20de%20elote', 'la búsqueda queda en la dirección (se puede volver)');
    escribir(w, '#bq-q', 'zzz qqq');
    clic(w, '.bq [data-bq=buscar] button[type=submit]');
    await hasta(() => /Nada parecido/.test(texto(w, '#bq-res')), 'sin parecidos: lo dice');
    // El buscador de arriba ofrece buscar por significado.
    $(w, '#buscar').focus(); escribir(w, '#buscar', 'pan de elote');
    await hasta(() => $$(w, '#resultados li[data-ruta]').some((l) => l.dataset.ruta === 'buscar?q=pan%20de%20elote' && /Buscar «pan de elote» por significado/.test(l.textContent)), 'el buscador de arriba: «Buscar … por significado»');
    escribir(w, '#buscar', '<b>x</b>');
    await hasta(() => $$(w, '#resultados li').some((l) => /Buscar «<b>x<\/b>» por significado/.test(l.textContent)) && !hay(w, '#resultados b'), 'sin meter HTML de lo que se escribe');
    escribir(w, '#buscar', '');
    // Abrir un archivo encontrado lleva al explorador, en su carpeta.
    escribir(w, '#bq-q', 'pan'); clic(w, '.bq [data-bq=buscar] button[type=submit]');
    await hasta(() => $$(w, '#bq-res .bq-r').length === 2, 'otra vez');
    $$(w, '#bq-res .bq-r a')[1].click();
    await hasta(() => /^#\/archivos\?f=personal&r=%2Frecetas$/.test(w.location.hash) && hay(w, '#ar'), 'abre el explorador en esa carpeta');
    await ir(w, 'buscar');
    await hasta(() => hay(w, '#bq-conf [data-bq-quitar]'), 'de vuelta');
    clic(w, '#bq-conf [data-bq-quitar]');
    await hasta(() => /Ninguna todavía/.test(texto(w, '#bq-conf')) && /quitada/.test(aviso(w)), 'quitar la carpeta');
    clic(w, '#bq-conf [data-bq=desactivar]');
    await hasta(() => /Pulsa otra vez/.test(texto(w, '#bq-conf [data-bq=desactivar]')), 'desactivar pide un segundo clic');
    ok(hay(w, '#bq-conf [data-bq=repasar]'), 'y aún no hizo nada');
    clic(w, '#bq-conf [data-bq=desactivar]');
    await hasta(() => hay(w, '#bq-conf [data-bq=activar]') && /desactivada/.test(aviso(w)), 'desactivada');
    await espera(500); w.close();
    // Un miembro: sin activar no puede hacer nada; solo su carpeta personal.
    const m = await abrir(B, '#/buscar');
    await entrar(m, 'lucia');
    await hasta(() => /se lo puedes pedir a un administrador/.test(texto(m, '#bq-conf')), 'un miembro, sin activar: que lo pida');
    await espera(500); m.close();
    const a = await apiComo(B, 'admin');
    await a('POST', '/api/busqueda-ia/activar', { servidor: 1 });
    const m2 = await abrir(B, '#/buscar');
    await entrar(m2, 'lucia');
    await hasta(() => hay(m2, '#bq-conf [name=fuente]'), 'un miembro, activada: puede elegir carpetas');
    ok($$(m2, '#bq-conf [name=fuente] option').map((o) => o.value).join() === 'personal' && !hay(m2, '#bq-conf [data-bq=desactivar]'), 'solo su carpeta personal y sin «Desactivar»');
    await espera(500); m2.close();
    const inv = await apiComo(B, 'pepe');
    ok((await inv('GET', '/api/busqueda-ia')).estado === 403, 'un invitado: 403');
  } finally { p.kill(); }
}

(async () => {
  try { await busqueda(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
