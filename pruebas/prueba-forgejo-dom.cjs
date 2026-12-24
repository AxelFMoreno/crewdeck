/* Prueba con jsdom del encargo 66: Forgejo con un botón en Repositorios (cuenta escrita por la persona, progreso, destino de los
   repositorios nuevos, «solo local», cuentas con rol, quitar, una instalación que falla).
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-forgejo-dom.cjs */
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
const campo = (w, f, n, v) => { $(w, `${f} [name=${n}]`).value = v; };

async function instalar() {
  const B = 'http://localhost:9031', p = await arrancarFalsa(9031, ['--listo', '--usuarios']);
  try {
    const w = await abrir(B, '#/repos');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#rp-forgejo [data-fj=abrir-instalar]'), 'Repositorios ofrece «Instalar Forgejo»');
    clic(w, '[data-fj=abrir-instalar]');
    await hasta(() => hay(w, '[data-fj-form=instalar]') && w.document.activeElement === $(w, '[data-fj-form=instalar] [name=contrasena]'), 'el formulario, con el foco en la contraseña');
    const F = '[data-fj-form=instalar]';
    ok($(w, `${F} [name=usuario]`).value === 'admin', 'el usuario viene relleno con el de Crewdeck');
    campo(w, F, 'contrasena', 'forgejo-1234'); campo(w, F, 'mi_contrasena', 'prueba1234');
    enviar(w, $(w, F));
    await hasta(() => /no puede ser «crewdeck» ni «admin»/.test(texto(w, `${F} .error`)), '«admin» no se puede usar en Forgejo: lo dice');
    campo(w, F, 'usuario', 'lucas'); campo(w, F, 'contrasena', 'corta');
    enviar(w, $(w, F));
    await hasta(() => /al menos 8 caracteres/.test(texto(w, `${F} .error`)), 'contraseña corta');
    campo(w, F, 'contrasena', 'forgejo-1234'); campo(w, F, 'mi_contrasena', '');
    enviar(w, $(w, F));
    await hasta(() => /contraseña de Crewdeck/.test(texto(w, `${F} .error`)), 'sin la contraseña de Crewdeck no');
    campo(w, F, 'mi_contrasena', 'prueba1234');
    enviar(w, $(w, F));
    await hasta(() => /Instalando Forgejo/.test(aviso(w)) && /Instalando/.test(texto(w, '#rp-forgejo .chip')), 'instalando, con su fase');
    ok(w.document.activeElement === $(w, '#fj-t'), 'el foco va al título de la tarjeta');
    await hasta(() => /Funcionando/.test(texto(w, '#rp-forgejo .chip')), 'listo', 25000);
    ok(/cuenta lucas/.test(texto(w, '#rp-forgejo')) && $(w, '[data-fj=destino]').checked && hay(w, '#rp-forgejo a[href="http://localhost:3000/"]'), 'con la cuenta, el enlace y el destino encendido');
    ok(texto(w, '#rp-form input[name=tipo][value=local] + span') === 'En Forgejo' && hay(w, '#rp-form [name=solo_local]'), 'el repositorio nuevo se ofrece «En Forgejo»');
    clic(w, '#rp-nuevo');
    campo(w, '#rp-form', 'nombre', 'web');
    enviar(w, $(w, '#rp-form'));
    await hasta(() => /Creando el repositorio en Forgejo/.test(texto(w, '.rp-clonando')), 'creándolo en Forgejo');
    await hasta(() => /127\.0\.0\.1:3000\/lucas\/web\.git/.test(texto(w, '#rp-lista')), 'creado en Forgejo y conectado', 10000);
    // Encargo 66b: si falla lo local después de crearlo en Forgejo, se deshace allí y se dice.
    if (!hay(w, '#rp-form') || $(w, '#rp-form').hidden) clic(w, '#rp-nuevo');
    campo(w, '#rp-form', 'nombre', 'rompe');
    enviar(w, $(w, '#rp-form'));
    await hasta(() => /se deshizo el repositorio en Forgejo/.test(texto(w, '#rp-form .error')), 'falla lo local: lo dice y no queda en Forgejo', 10000);
    ok(!/rompe/.test(texto(w, '#rp-lista')), 'y no sale en la lista');

    console.log('Cuentas');
    clic(w, '[data-fj=panel][data-panel=cuentas]');
    await hasta(() => hay(w, '.fj-cuentas li') && /lucas/.test(texto(w, '.fj-cuentas')) && /Administrador/.test(texto(w, '.fj-cuentas')), 'la lista de cuentas');
    const C = '[data-fj-form=cuenta]';
    campo(w, C, 'usuario', 'lucia'); campo(w, C, 'contrasena', 'lucia-1234'); campo(w, C, 'mi_contrasena', 'prueba1234');
    $(w, `${C} [name=rol]`).value = 'usuario';
    enviar(w, $(w, C));
    await hasta(() => /Cuenta «lucia» creada/.test(aviso(w)) && /lucia/.test(texto(w, '.fj-cuentas')), 'agregar una cuenta con su rol');
    ok($$(w, '.fj-cuentas li').find((l) => /lucia/.test(l.textContent)).textContent.includes('Usuario'), 'con el rol elegido');
    campo(w, C, 'usuario', 'Lucia'); campo(w, C, 'contrasena', 'lucia-1234'); campo(w, C, 'mi_contrasena', 'prueba1234');
    enviar(w, $(w, C));
    await hasta(() => /Ya hay una cuenta/.test(texto(w, `${C} .error`)), 'repetida: 409');

    console.log('Destino y quitar');
    const d = $(w, '[data-fj=destino]'); d.checked = false; d.dispatchEvent(new w.Event('change', { bubbles: true }));
    await hasta(() => /serán solo locales/.test(aviso(w)) && texto(w, '#rp-form input[name=tipo][value=local] + span') === 'Solo local', 'apagar el destino');
    clic(w, '[data-fj=panel][data-panel=quitar]');
    await hasta(() => hay(w, '[data-fj-form=quitar]'), 'quitar pide la contraseña');
    campo(w, '[data-fj-form=quitar]', 'mi_contrasena', 'prueba1234');
    enviar(w, $(w, '[data-fj-form=quitar]'));
    await hasta(() => /Sus datos se quedan/.test(aviso(w)) && hay(w, '[data-fj=abrir-instalar]'), 'quitado: vuelve «Instalar Forgejo»');
    ok(w.document.activeElement === $(w, '[data-fj=abrir-instalar]'), 'con el foco en el botón');
  } finally { p.kill(); }
}

async function soloLocal() {
  const B = 'http://localhost:9032', p = await arrancarFalsa(9032, ['--listo', '--forgejo']);
  try {
    const w = await abrir(B, '#/repos');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#rp-form [name=solo_local]'), 'con Forgejo listo');
    clic(w, '#rp-nuevo');
    campo(w, '#rp-form', 'nombre', 'apuntes');
    $(w, '#rp-form [name=solo_local]').checked = true;
    enviar(w, $(w, '#rp-form'));
    await hasta(() => /Repositorio apuntes agregado/.test(aviso(w)), 'creado', 10000);
    ok(!/127\.0\.0\.1:3000\/admin\/apuntes/.test(texto(w, '#rp-lista')), '«Solo en este servidor»: no va a Forgejo');
  } finally { p.kill(); }
}

async function falla() {
  const B = 'http://localhost:9033', p = await arrancarFalsa(9033, ['--listo', '--forgejo-falla']);
  try {
    const w = await abrir(B, '#/repos');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '[data-fj=abrir-instalar]'), 'el botón');
    clic(w, '[data-fj=abrir-instalar]');
    await hasta(() => hay(w, '[data-fj-form=instalar]'), 'el formulario');
    const F = '[data-fj-form=instalar]';
    campo(w, F, 'usuario', 'lucas'); campo(w, F, 'contrasena', 'forgejo-1234'); campo(w, F, 'mi_contrasena', 'prueba1234');
    enviar(w, $(w, F));
    await hasta(() => /port is already allocated/.test(texto(w, '#rp-forgejo .error')) && /Intentar otra vez/.test(texto(w, '[data-fj=abrir-instalar]')), 'si falla, lo dice y deja reintentar', 25000);
  } finally { p.kill(); }
}

(async () => {
  try { console.log('Instalar'); await instalar(); console.log('Solo local'); await soloLocal(); console.log('Falla'); await falla(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
