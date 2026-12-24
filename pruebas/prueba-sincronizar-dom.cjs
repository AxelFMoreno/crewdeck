/* Prueba con jsdom del encargo 57b: Ajustes → Mis dispositivos → Computadoras (unidad de red por sistema, instalar
   Syncthing con el botón común, sincronizar una carpeta, el aviso de 7 días, quitar, lo que elige un miembro).
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-sincronizar-dom.cjs */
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
const ID_PC = 'mfzwi3d bonsgyc yltmrwg c43enr5 qxgzdmm fzwi3dp bonsgyy ltmrwad';

async function sinInstalar() {
  const B = 'http://localhost:8984', p = await arrancarFalsa(8984, ['--listo', '--usuarios']);
  try {
    const w = await abrir(B, '#/ajustes/dispositivos');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#aj-pc [data-pc=abrir]'), 'Computadoras');
    clic(w, '[data-pc=abrir]');
    await hasta(() => hay(w, '.pc-asis') && w.document.activeElement === $(w, '#pc-t'), 'el asistente, con el foco en su título');
    ok(hay(w, '.pc-asis [data-inst=syncthing] button'), 'sin Syncthing: el administrador ve «Instalar Syncthing»');
    $(w, 'input[name=pc-so][value=windows]').checked = true;
    $(w, 'input[name=pc-so][value=windows]').dispatchEvent(new w.Event('change', { bubbles: true }));
    await hasta(() => hay(w, '#pc-unc'), 'Windows');
    ok(texto(w, '#pc-unc') === '\\\\localhost\\' && $(w, '#pc-unc + [data-pc=copiar]').dataset.texto === '\\\\localhost\\', `la ruta de Windows con su botón de copiar (${texto(w, '#pc-unc')})`);
    ok(w.document.activeElement === $(w, 'input[name=pc-so][value=windows]'), 'el foco sigue en el sistema elegido');
    $(w, 'input[name=pc-so][value=mac]').checked = true;
    $(w, 'input[name=pc-so][value=mac]').dispatchEvent(new w.Event('change', { bubbles: true }));
    await hasta(() => hay(w, '.pc-asis a[href="smb://localhost/"]'), 'Mac: el enlace smb:// para el Finder');
    clic(w, '.pc-asis [data-inst=syncthing] [data-inst-b=abrir]');
    await hasta(() => hay(w, '.pc-asis [data-inst=syncthing] input[type=password]'), 'instalar pide la contraseña');
    $(w, '.pc-asis [data-inst=syncthing] input[type=password]').value = 'prueba1234';
    enviar(w, $(w, '.pc-asis [data-inst=syncthing] form'));
    await hasta(() => hay(w, '#pc-id'), 'instalado: aparece el formulario de sincronizar', 15000);
    ok(texto(w, '.pc-idsrv').startsWith('SRVSRVS-') && hay(w, '.pc-qr .di-qr svg'), 'el ID del servidor, con su QR');
    w.close();
    const w2 = await abrir(B, '#/ajustes/dispositivos');
    await entrar(w2, 'lucia');
    await hasta(() => hay(w2, '#aj-pc [data-pc=abrir]'), 'lucia: Computadoras');
    clic(w2, '[data-pc=abrir]');
    await hasta(() => hay(w2, '.pc-asis'), 'lucia: el asistente');
    ok(hay(w2, '#pc-id') && $$(w2, '#pc-form select option').map((x) => x.textContent).join('|') === 'Mi carpeta (lucia)', 'un miembro solo puede elegir su carpeta');
    w2.close();
  } finally { p.kill(); }
}

async function sincronizar() {
  const B = 'http://localhost:8985', p = await arrancarFalsa(8985, ['--listo', '--usuarios', '--pc-vieja']);
  try {
    const w = await abrir(B, '#/ajustes/dispositivos');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#aj-pc [data-pc-id]'), 'la lista');
    ok(/PC del estudio/.test(texto(w, '[data-pc-id="1"]')) && /Sin conexión desde/.test(texto(w, '[data-pc-id="1"] .chip.aviso')), 'la que no se ve hace 9 días, en aviso');
    clic(w, '[data-pc=abrir]');
    await hasta(() => hay(w, '#pc-form'), 'el formulario');
    ok($$(w, '#pc-form select option').length === 3, 'el administrador elige su carpeta o las de Crewdeck');
    const f = () => $(w, '#pc-form');
    f().elements.dispositivo.value = 'ABC';
    enviar(w, f());
    await hasta(() => /8 grupos de 7/.test(texto(w, '#pc-form .error')), 'un ID corto: lo explica');
    f().elements.dispositivo.value = ID_PC;
    f().elements.carpeta.value = 'carpeta:1';
    enviar(w, f());
    await hasta(() => /contraseña para confirmar/.test(texto(w, '#pc-form .error')), 'sin contraseña no');
    f().elements.mi_contrasena.value = 'prueba1234';
    enviar(w, f());
    await hasta(() => /acepta este servidor y la carpeta «Proyectos»/.test(aviso(w)) && !hay(w, '.pc-asis'), 'sincronizada: dice qué hacer en la computadora');
    ok(/Aún no se ha conectado/.test(texto(w, '#aj-pc')) && /Proyectos/.test(texto(w, '#aj-pc')), 'en la lista, esperando a que se conecte');
    ok(w.document.activeElement === $(w, '[data-pc=abrir]'), 'el foco vuelve a «Conectar una computadora»');
    clic(w, '[data-pc=abrir]');
    await hasta(() => hay(w, '#pc-form'), 'otra vez');
    f().elements.dispositivo.value = ID_PC; f().elements.carpeta.value = 'carpeta:1'; f().elements.mi_contrasena.value = 'prueba1234';
    enviar(w, f());
    await hasta(() => /ya sincroniza esa carpeta/.test(texto(w, '#pc-form .error')), 'la misma computadora y carpeta: 409');
    clic(w, '[data-pc=cerrar]');
    await hasta(() => !hay(w, '.pc-asis'), 'cerrar');
    w.__confirmar = true;
    clic(w, '[data-pc-id="1"] [data-pc=quitar]');
    await hasta(() => !hay(w, '[data-pc-id="1"]') && /Ya no se sincroniza con «PC del estudio»/.test(aviso(w)), 'dejar de sincronizar');
  } finally { p.kill(); }
}

async function caido() {
  const B = 'http://localhost:8986', p = await arrancarFalsa(8986, ['--listo', '--syncthing-caido']);
  try {
    const w = await abrir(B, '#/ajustes/dispositivos');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#aj-pc [data-pc=abrir]'), 'Computadoras');
    clic(w, '[data-pc=abrir]');
    await hasta(() => /no responde/.test(texto(w, '.pc-asis .error')), 'si Syncthing no responde, lo dice');
  } finally { p.kill(); }
}

(async () => {
  try { console.log('Sin instalar'); await sinInstalar(); console.log('Sincronizar'); await sincronizar(); console.log('Caído'); await caido(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
