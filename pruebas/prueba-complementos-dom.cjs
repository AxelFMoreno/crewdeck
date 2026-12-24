/* Prueba con jsdom del encargo 56: Ajustes → Complementos (catálogo, instalar la caja con su avance, probar
   con captura, el interruptor de los agentes, quitar), el fallo con «Reintentar» y la sugerencia del asistente.
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-complementos-dom.cjs */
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
    const p = spawn(process.execPath, [path.join(RAIZ, 'pruebas/api-falsa.js'), '--puerto', String(puerto), ...extra], { env: { ...process.env, CODIGO: 'ABC123' } });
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

async function complementos() {
  const B = 'http://localhost:8979', p = await arrancarFalsa(8979, ['--listo', '--usuarios', '--monitoreo']);
  try {
    const apiL = await apiComo(B, 'lucia'), apiA = await apiComo(B, 'admin');
    ok((await apiL('GET', '/api/complementos')).estado === 403, 'un miembro no ve los complementos (403)');
    ok((await apiA('POST', '/api/complementos/ia-local/instalar', { equipo: 0, mi_contrasena: 'prueba1234' })).estado === 409, 'uno que aún no se instala: 409');
    const w = await abrir(B, '#/ajustes/complementos');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#aj-comp .co-c'), 'Ajustes → Complementos');
    ok($$(w, '#aj-comp .co-c').length === 8 && $$(w, '#aj-comp .co-c .chip').filter((x) => /Aún no se puede instalar/.test(x.textContent)).length === 2, 'ocho complementos (con DLNA); dos dicen «Aún no se puede instalar»');
    ok(/Instalar Forgejo/.test(texto(w, '[data-co=git-local]')), 'Git local dice dónde se instala');
    ok(/Ajustes → IA local/.test(texto(w, '[data-co=ia-local]')) && $(w, '[data-co=ia-local] a.boton').getAttribute('href') === '#/ajustes/ia-local' && !/Aún no/.test(texto(w, '[data-co=ia-local]')), 'IA local (64) lleva a su sección, sin «Aún no»');
    ok($$(w, '#aj-comp [data-co-acc=abrir]').length === 4 && ['pruebas', 'modelado', 'buscador', 'multimedia'].every((x) => hay(w, `[data-co=${x}] [data-co-acc=abrir]`)), 'la caja, el modelado, el buscador y multimedia tienen «Instalar en…»');

    console.log('Instalar');
    clic(w, '[data-co-acc=abrir]');
    await hasta(() => hay(w, '[data-co-instalar] select'), 'elegir equipo');
    const opciones = $$(w, '[data-co-instalar] select option').map((x) => x.textContent);
    ok(/este servidor/.test(opciones[0]) && opciones.includes('nas-casa') && !opciones.includes('i5-apps'), `este servidor y los de SSH, no los del agente de equipo (${opciones.join(', ')})`);
    ok(w.document.activeElement === $(w, '[data-co-instalar] select'), 'el foco en el equipo');
    clic(w, '[data-co-acc=cancelar]');
    await hasta(() => w.document.activeElement === $(w, '[data-co-acc=abrir]'), 'cancelar devuelve el foco al botón');
    clic(w, '[data-co-acc=abrir]');
    await hasta(() => hay(w, '[data-co-instalar]'), 'otra vez');
    enviar(w, $(w, '[data-co-instalar]'));
    await hasta(() => /contraseña para confirmar/.test(texto(w, '[data-co-instalar] .error')), 'sin contraseña no instala');
    $(w, '[data-co-instalar] [name=mi_contrasena]').value = 'prueba1234';
    enviar(w, $(w, '[data-co-instalar]'));
    await hasta(() => hay(w, '[data-co-estado] [role=status]') && /Instalando «Caja de pruebas»/.test(aviso(w)), 'instalando, con su fase');
    await hasta(() => /Bajando la imagen|Instalando Playwright/.test(texto(w, '[data-co-estado]')), 'dice qué está haciendo', 8000);
    await hasta(() => /Lista/.test(texto(w, '[data-co-id] .chip')), 'lista sola, sin recargar', 15000);
    ok(hay(w, '[data-co-agentes]') && $(w, '[data-co-agentes]').checked, '«Los agentes pueden usarla», encendido');
    ok(/bitácora/.test(texto(w, '[data-co-id]')), 'dice que cada prueba queda en la bitácora');
    ok(hay(w, '[data-co=pruebas] [data-co-acc=abrir]'), 'aún se puede instalar en otro equipo');

    console.log('Probar');
    const f = () => $(w, '[data-co-probar]');
    f().elements.url.value = 'ftp://x';
    enviar(w, f());
    await hasta(() => /http:\/\/ o https:\/\//.test(texto(w, '[data-co-probar] .error')), 'solo http(s)');
    f().elements.url.value = 'http://192.168.0.10:8080/';
    enviar(w, f());
    await hasta(() => hay(w, '.co-captura'), 'la captura');
    ok(/Mi web/.test(texto(w, '.co-res')) && /HTTP 200/.test(texto(w, '.co-res')) && $(w, '.co-captura').getAttribute('src').startsWith('data:image/png;base64,'), 'título, HTTP y la imagen');
    f().elements.url.value = 'http://192.168.0.10:8080/error';
    enviar(w, f());
    await hasta(() => /Errores de consola/.test(texto(w, '.co-res')), 'con errores: los muestra');
    ok(/ReferenceError/.test(texto(w, '.co-res')) && /Errores de red/.test(texto(w, '.co-res')), 'de consola y de red');

    console.log('Agentes y quitar');
    const cb = $(w, '[data-co-agentes]');
    cb.checked = false; cb.dispatchEvent(new w.Event('change', { bubbles: true }));
    await hasta(() => /ya no usan/.test(aviso(w)), 'apagar el interruptor');
    const r = await apiA('GET', '/api/complementos');
    ok(r.datos.complementos[0].instalados[0].agentes === false, 'en la API: apagado');
    w.__confirmar = false;
    clic(w, '[data-co-acc=quitar]');
    await espera(200);
    ok(hay(w, '[data-co-id]'), 'si no confirma, no se quita');
    w.__confirmar = true;
    clic(w, '[data-co-acc=quitar]');
    await hasta(() => !hay(w, '[data-co-id]') && /«Caja de pruebas» quitado/.test(aviso(w)), 'quitar');
    ok(w.document.activeElement === $(w, '[data-co=pruebas] [data-co-acc=abrir]'), 'el foco vuelve a «Instalar en…»');
  } finally { p.kill(); }
}

async function falla() {
  const B = 'http://localhost:8980', p = await arrancarFalsa(8980, ['--listo', '--caja-falla']);
  try {
    const w = await abrir(B, '#/ajustes/complementos');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '[data-co-acc=abrir]'), 'Complementos');
    clic(w, '[data-co-acc=abrir]');
    await hasta(() => hay(w, '[data-co-instalar]'), 'instalar');
    $(w, '[data-co-instalar] [name=mi_contrasena]').value = 'prueba1234';
    enviar(w, $(w, '[data-co-instalar]'));
    await hasta(() => /grupo docker/.test(texto(w, '[data-co-estado] .error')), 'si falla, dice por qué', 15000);
    ok(/Falló/.test(texto(w, '[data-co-id] .chip')) && hay(w, '[data-co-acc=reintentar]'), '«Falló» y «Reintentar»');
    clic(w, '[data-co-acc=reintentar]');
    await hasta(() => hay(w, '[data-co-instalar] select') && w.document.activeElement === $(w, '[data-co-instalar] select'), 'reintentar abre el formulario con su equipo');
  } finally { p.kill(); }
}

async function asistente() {
  const B = 'http://localhost:8981', p = await arrancarFalsa(8981, []);
  try {
    const w = await abrir(B);
    await hasta(() => hay(w, '#a-codigo'), 'asistente: paso 1');
    $(w, '#a-codigo').value = 'ABC123'; clic(w, '#asis button[type=submit]');
    await hasta(() => hay(w, '#a-usuario'), 'paso 2');
    $(w, '#a-usuario').value = 'admin'; $(w, '#a-contrasena').value = 'prueba1234'; $(w, '#a-repetir').value = 'prueba1234';
    clic(w, '#asis button[type=submit]');
    await hasta(() => hay(w, 'input[name=modo]'), 'paso 3');
    $(w, 'input[name=modo][value=agentes]').checked = true;
    clic(w, '#asis button[type=submit]');
    await hasta(() => /Todo listo/.test(texto(w, 'h2')), 'último paso', 4000);
    ok(/caja de pruebas/.test(texto(w, '.asis-comp')) && hay(w, '[data-asis-comp]'), 'sugiere la caja de pruebas');
    clic(w, '[data-asis-comp]');
    await hasta(() => hay(w, '#aj-comp .co-c'), '«Ver los complementos» lleva a Ajustes → Complementos', 6000);
  } finally { p.kill(); }
}

(async () => {
  try { await complementos(); console.log('Si falla'); await falla(); console.log('Asistente'); await asistente(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
