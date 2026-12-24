/* Prueba con jsdom del encargo 63a: Gemini CLI y Codex en Agentes (crear y vincular con la cuenta o con una clave).
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-agentes-63-dom.cjs */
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
const enT = (w, n, sel) => { const t = tarjeta(w, n); return t && t.querySelector(sel); };
async function crear(w, nombre, tipo) {
  clic(w, '#ag-nuevo');
  await hasta(() => $$(w, '#ag-tipo option').length === 6, `${nombre}: los seis tipos en el formulario`);
  escribir(w, '#ag-form [name=nombre]', nombre);
  $(w, '#ag-tipo').value = tipo; $(w, '#ag-tipo').dispatchEvent(new w.Event('change', { bubbles: true }));
  clic(w, '#ag-form button[type=submit]');
  await hasta(() => tarjeta(w, nombre) && /Funcionando/.test(tarjeta(w, nombre).textContent), `${nombre}: creado y funcionando`, 20000);
}

async function agentes63() {
  const B = 'http://localhost:9071', p = await arrancarFalsa(9071, ['--listo', '--usuarios']);
  try {
    const w = await abrir(B, '#/agentes');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#ag-nuevo'), 'Agentes');

    console.log('Gemini CLI');
    clic(w, '#ag-nuevo');
    await hasta(() => $$(w, '#ag-tipo option').length === 6, 'el formulario trae Claude, eco, Gemini, Codex, OpenCode y Antigravity');
    $(w, '#ag-tipo').value = 'gemini'; $(w, '#ag-tipo').dispatchEvent(new w.Event('change', { bubbles: true }));
    ok(/cuenta de Google o una clave de Google AI Studio/.test(texto(w, '#ag-tipo-nota')), 'la nota dice las dos maneras');
    await crear(w, 'Gemi', 'gemini');
    enT(w, 'Gemi', '[data-acc=vincular]').click();
    await hasta(() => enT(w, 'Gemi', '[data-form=acceso]') && enT(w, 'Gemi', '[data-form=vincular]'), 'vincular: con la cuenta y con una clave, a la vista');
    ok(/Iniciar sesión con Google/.test(enT(w, 'Gemi', '[data-form=acceso]').textContent), 'botón «Iniciar sesión con Google»');
    ok(enT(w, 'Gemi', '.ag-clave a').href === 'https://aistudio.google.com/apikey' && /uso gratis/.test(enT(w, 'Gemi', '.ag-clave').textContent), 'dónde sacar la clave (AI Studio, uso gratis)');
    ok(!/terminal/.test(enT(w, 'Gemi', '.ag-panel').textContent), 'no pide abrir una terminal');
    enT(w, 'Gemi', '[data-form=acceso] button[type=submit]').click();
    await hasta(() => enT(w, 'Gemi', '[data-form=acceso] [name=codigo]') && /^https:\/\/accounts\.google\.com\//.test(enT(w, 'Gemi', '[data-form=acceso] a').href), 'el enlace de Google y el campo del código');
    ok(/Código de Google/.test(enT(w, 'Gemi', '[data-form=acceso]').textContent), 'pide el «Código de Google»');
    escribir(w, '.ag-panel [data-form=acceso] [name=codigo]', 'codigo-equivocado'); enT(w, 'Gemi', '[data-form=acceso] button[type=submit]').click();
    await hasta(() => /Google no aceptó/.test(texto(w, '.ag-panel [data-form=acceso] .error')) && !enT(w, 'Gemi', '[data-form=acceso] [name=codigo]'), 'un código malo: lo dice y vuelve a empezar');
    enT(w, 'Gemi', '[data-form=acceso] button[type=submit]').click();
    await hasta(() => enT(w, 'Gemi', '[data-form=acceso] [name=codigo]'), 'otro enlace');
    escribir(w, '.ag-panel [data-form=acceso] [name=codigo]', '4/0Ab-codigo-google'); enT(w, 'Gemi', '[data-form=acceso] button[type=submit]').click();
    await hasta(() => /Cuenta vinculada/.test(tarjeta(w, 'Gemi').textContent), 'con el código bueno: cuenta vinculada');
    enT(w, 'Gemi', '[data-acc=desvincular]').click();
    await hasta(() => enT(w, 'Gemi', '[data-acc=vincular]'), 'desvincular');
    enT(w, 'Gemi', '[data-acc=vincular]').click();
    await hasta(() => enT(w, 'Gemi', '[data-form=vincular]'), 'otra vez, ahora con clave');
    escribir(w, '.ag-panel [data-form=vincular] [name=token]', 'sk-proj-esto-es-de-openai-0123'); enT(w, 'Gemi', '[data-form=vincular] button[type=submit]').click();
    await hasta(() => /empieza por «AIza»/.test(texto(w, '.ag-panel [data-form=vincular] .error')), 'una clave de otro servicio: lo dice');
    escribir(w, '.ag-panel [data-form=vincular] [name=token]', 'AIzaMALA' + 'x'.repeat(31)); enT(w, 'Gemi', '[data-form=vincular] button[type=submit]').click();
    await hasta(() => /La clave no funcionó/.test(texto(w, '.ag-panel [data-form=vincular] .error')), 'una clave que Google rechaza: no se guarda y lo explica');
    escribir(w, '.ag-panel [data-form=vincular] [name=token]', 'AIza' + 'b'.repeat(35)); enT(w, 'Gemi', '[data-form=vincular] button[type=submit]').click();
    await hasta(() => /Cuenta vinculada/.test(tarjeta(w, 'Gemi').textContent), 'con una clave buena: cuenta vinculada');
    ok(!w.document.body.innerHTML.includes('AIza' + 'b'.repeat(35)), 'la clave no queda en la página');

    console.log('Codex');
    await crear(w, 'Codi', 'codex');
    enT(w, 'Codi', '[data-acc=vincular]').click();
    await hasta(() => enT(w, 'Codi', '[data-form=acceso]'), 'vincular Codex');
    ok(/código de dispositivo/.test(enT(w, 'Codi', '[data-form=acceso]').textContent) && /Iniciar sesión con ChatGPT/.test(enT(w, 'Codi', '[data-form=acceso]').textContent), 'explica que hay que activar el código de dispositivo');
    ok(enT(w, 'Codi', '.ag-clave a').href === 'https://platform.openai.com/api-keys' && /se cobra/.test(enT(w, 'Codi', '.ag-clave').textContent), 'la clave de API de OpenAI, avisando de que se cobra');
    enT(w, 'Codi', '[data-form=acceso] button[type=submit]').click();
    await hasta(() => /ABCD-12345/.test(texto(w, '.ag-panel .ag-cod-disp')) && /^https:\/\/auth\.openai\.com\//.test(enT(w, 'Codi', '[data-form=acceso] a').href), 'el enlace de OpenAI y el código para escribir allí');
    ok(!enT(w, 'Codi', '[data-form=acceso] [name=codigo]') && /Esperando a que termines/.test(enT(w, 'Codi', '[data-form=acceso]').textContent), 'no pide pegar nada: espera');
    const api = await apiComo(B, 'admin');
    await api('POST', '/api/agentes/prueba-dispositivo-hecho');
    await hasta(() => /Cuenta vinculada/.test(tarjeta(w, 'Codi').textContent) && /Cuenta vinculada a «Codi»/.test(texto(w, '#aviso')), 'al terminar en OpenAI, queda vinculada sola', 10000);

    console.log('OpenCode');
    await crear(w, 'Opi', 'opencode');
    enT(w, 'Opi', '[data-acc=vincular]').click();
    const of = '.ag-panel [data-form=vincular]';
    await hasta(() => enT(w, 'Opi', '[data-form=vincular] [name=proveedor]'), 'vincular: proveedor, modelo y clave');
    ok(!enT(w, 'Opi', '[data-form=acceso]') && !/terminal/.test(enT(w, 'Opi', '.ag-panel').textContent), 'sin «iniciar sesión» ni terminal');
    ok($$(w, `${of} [name=proveedor] option`).map((o) => o.value).join() === 'anthropic,openai,google,openrouter', 'los cuatro proveedores');
    ok($(w, `${of} [name=modelo]`).value === 'claude-sonnet-5-5' && $(w, `${of} .ag-oc-donde a`).href === 'https://console.anthropic.com/settings/keys' && $(w, `${of} [name=token]`).placeholder === 'sk-ant-…', 'Anthropic: modelo de ejemplo, dónde sacar la clave y cómo empieza');
    $(w, `${of} [name=proveedor]`).value = 'openrouter'; $(w, `${of} [name=proveedor]`).dispatchEvent(new w.Event('change', { bubbles: true }));
    ok($(w, `${of} [name=modelo]`).value === 'anthropic/claude-sonnet-5-5' && /openrouter\.ai\/keys/.test(texto(w, `${of} .ag-oc-donde`)) && $(w, `${of} [name=token]`).placeholder === 'sk-or-…', 'al cambiar a OpenRouter cambian el ejemplo y el enlace');
    escribir(w, `${of} [name=token]`, 'sk-ant-api03-' + 'x'.repeat(30)); clic(w, `${of} button[type=submit]`);
    await hasta(() => /no parece de OpenRouter/.test(texto(w, `${of} .error`)), 'una clave de Anthropic con OpenRouter: lo dice');
    escribir(w, `${of} [name=modelo]`, 'no-existe'); escribir(w, `${of} [name=token]`, 'sk-or-v1-' + 'y'.repeat(30)); clic(w, `${of} button[type=submit]`);
    await hasta(() => /Model not found/.test(texto(w, `${of} .error`)), 'un modelo que no existe: «La clave no funcionó» con el motivo');
    escribir(w, `${of} [name=modelo]`, 'anthropic/claude-sonnet-5-5'); clic(w, `${of} button[type=submit]`);
    await hasta(() => /Cuenta vinculada/.test(tarjeta(w, 'Opi').textContent), 'con todo bien: vinculado');
    enT(w, 'Opi', '[data-acc=probar]').click();
    escribir(w, '.ag-panel textarea', 'hola opencode'); enT(w, 'Opi', '[data-enviar]').click();
    await hasta(() => /Tokens\s*1[.,]?250/.test(tarjeta(w, 'Opi').querySelector('.ag-datos').textContent), 'el consumo en tokens aparece en la tarjeta', 10000);
    ok(!/Tokens/.test(tarjeta(w, 'Gemi').querySelector('.ag-datos').textContent), 'y no en un agente que no ha contado tokens');

    console.log('Antigravity');
    await crear(w, 'Agi', 'antigravity');
    enT(w, 'Agi', '[data-acc=vincular]').click();
    await hasta(() => enT(w, 'Agi', '[data-form=acceso]') && enT(w, 'Agi', '[data-form=vincular]'), 'vincular: con la suscripción y con una clave');
    ok(/suscripción de Antigravity/.test(enT(w, 'Agi', '[data-form=acceso]').textContent) && /no ha aclarado/.test(enT(w, 'Agi', '[data-form=acceso] .dc-nota').textContent) && /Iniciar sesión con Google/.test(enT(w, 'Agi', '[data-form=acceso]').textContent), 'la suscripción, con el aviso de que Google no lo ha aclarado');
    ok(enT(w, 'Agi', '.ag-clave a').href === 'https://aistudio.google.com/app/api-keys' && /uso gratis/.test(enT(w, 'Agi', '.ag-clave').textContent) && enT(w, 'Agi', '.ag-clave [name=token]').placeholder === 'AIza…', 'la clave de AI Studio (uso gratis)');
    enT(w, 'Agi', '[data-form=acceso] button[type=submit]').click();
    await hasta(() => enT(w, 'Agi', '[data-form=acceso] [name=codigo]') && /^https:\/\/accounts\.google\.com\//.test(enT(w, 'Agi', '[data-form=acceso] a').href), 'el enlace de Google y el campo del código');
    escribir(w, '.ag-panel [data-form=acceso] [name=codigo]', '4/0Ab-codigo-google'); enT(w, 'Agi', '[data-form=acceso] button[type=submit]').click();
    await hasta(() => /Cuenta vinculada/.test(tarjeta(w, 'Agi').textContent), 'con el código: vinculada');
    enT(w, 'Agi', '[data-acc=desvincular]').click();
    await hasta(() => enT(w, 'Agi', '[data-acc=vincular]'), 'desvincular');
    enT(w, 'Agi', '[data-acc=vincular]').click();
    await hasta(() => enT(w, 'Agi', '[data-form=vincular]'), 'otra vez, con clave');
    escribir(w, '.ag-panel [data-form=vincular] [name=token]', 'sk-' + 'x'.repeat(30)); enT(w, 'Agi', '[data-form=vincular] button[type=submit]').click();
    await hasta(() => /empieza por «AIza»/.test(texto(w, '.ag-panel [data-form=vincular] .error')), 'una clave que no es de Google: lo dice');
    escribir(w, '.ag-panel [data-form=vincular] [name=token]', 'AIza' + 'd'.repeat(35)); enT(w, 'Agi', '[data-form=vincular] button[type=submit]').click();
    await hasta(() => /Cuenta vinculada/.test(tarjeta(w, 'Agi').textContent), 'con la clave: vinculada');
    w.close();
  } finally { p.kill(); }
}

// 63: OpenCode con la IA local de Crewdeck (con un Ollama listo en este servidor: --ia).
async function opencodeLocal() {
  const B = 'http://localhost:9072', p = await arrancarFalsa(9072, ['--listo', '--usuarios', '--ia']);
  try {
    const w = await abrir(B, '#/agentes');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#ag-nuevo'), 'Agentes');
    console.log('OpenCode con la IA local');
    await crear(w, 'Loco', 'opencode');
    enT(w, 'Loco', '[data-acc=vincular]').click();
    const of = '.ag-panel [data-form=vincular]';
    await hasta(() => $(w, `${of} [name=proveedor]`) && $(w, `${of} [name=proveedor]`).value === 'ia_local', 'la IA local sale primero y elegida');
    ok($(w, `${of} .ag-oc-local`).hidden === false && $$(w, `${of} .ag-oc-clave`).every((x) => x.hidden) && /sin clave y sin coste/.test(texto(w, `${of} .ag-oc-donde`)), 'sin campos de clave; dice que no cuesta');
    ok($$(w, `${of} [name=ia_modelo] option`).map((o) => o.textContent).join() === 'llama3.2:3b · Ollama en ' + $$(w, `${of} [name=ia_modelo] option`)[0].textContent.split(' · Ollama en ')[1] && /^\d+\|llama3\.2:3b$/.test($(w, `${of} [name=ia_modelo]`).value), 'el modelo bajado, con su servidor');
    ok($(w, `${of} button[type=submit]`).textContent === 'Vincular con la IA local', 'el botón lo dice');
    clic(w, `${of} button[type=submit]`);
    await hasta(() => /IA local\s*llama3\.2:3b/.test((tarjeta(w, 'Loco').querySelector('.ag-datos') || {}).textContent || ''), 'vinculado: la tarjeta dice con qué modelo');
    ok(/trabaja con la IA local/.test(w.document.body.textContent), 'y el aviso');
    enT(w, 'Loco', '[data-acc=desvincular]').click();
    await hasta(() => enT(w, 'Loco', '[data-acc=vincular]') && !/IA local/.test(tarjeta(w, 'Loco').querySelector('.ag-datos').textContent), 'desvincular la quita');
    enT(w, 'Loco', '[data-acc=vincular]').click();
    await hasta(() => $(w, `${of} [name=proveedor]`) && $(w, `${of} [name=proveedor]`).value === 'ia_local', 'otra vez');
    $(w, `${of} [name=proveedor]`).value = 'anthropic'; $(w, `${of} [name=proveedor]`).dispatchEvent(new w.Event('change', { bubbles: true }));
    ok($(w, `${of} .ag-oc-local`).hidden && $$(w, `${of} .ag-oc-clave`).every((x) => !x.hidden) && $(w, `${of} button[type=submit]`).textContent === 'Vincular con la clave', 'con otro proveedor vuelven la clave y el modelo');
    w.close();
  } finally { p.kill(); }
}

(async () => {
  try { await agentes63(); await opencodeLocal(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
