/* Prueba con jsdom del encargo 42 (X4): Ajustes > Acceso desde fuera.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-tunel-dom.cjs */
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
const toast = (w) => texto(w, '#aviso');
const CLAVE = 'prueba1234';
const TOKEN = Buffer.from(JSON.stringify({ a: 'a'.repeat(32), t: '11111111-2222-3333-4444-555555555555', s: 'secreto-de-mentira-para-las-pruebas' })).toString('base64');
const z = (w) => texto(w, '#af-cuerpo'), chip = (w) => texto(w, '#af-chip').trim();
const dlg = (w) => $(w, '.bk-capa form'), errDe = (f) => f.querySelector('.error').textContent;
const poner = (f, d) => Object.entries(d).forEach(([k, v]) => { f.elements[k].value = v; });
const boton = (q) => `#af-cuerpo [data-af=${q}]`;
const abrirAj = async (w) => { await ir(w, 'ajustes/fuera'); await hasta(() => hay(w, '#af-cuerpo') && !hay(w, '#af-cuerpo .esqueleto'), 'se abre Ajustes > Acceso desde fuera'); };
const simular = (B, d) => fetch(B + '/api/_prueba/tunel', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(d) });

async function desdeCero() {
  const B = 'http://localhost:8931', p = await arrancarFalsa(8931, ['--listo', '--usuarios', '--sin-cloudflared']);
  try {
    const w = await abrir(B);
    let copiado = '';
    Object.defineProperty(w.navigator, 'clipboard', { value: { writeText: async (t) => { copiado = t; } }, configurable: true });
    Object.defineProperty(w, 'isSecureContext', { value: true, configurable: true });
    const puts = [], F = w.fetch;
    w.fetch = (u, o = {}) => { if (o.method === 'PUT' && /tunel/.test(u)) puts.push(JSON.parse(o.body)); return F(u, o); };
    await entrar(w, 'admin'); await abrirAj(w);
    console.log('Instalar');
    ok(chip(w) === 'Apagado' && $$(w, '.af-paso').length === 3 && !hay(w, '#f-fuera') && !hay(w, '#f-fuera-auto'), 'tres pasos; sin instalar no pide ningún token');
    ok(!/sudo|terminal/i.test(z(w)), 'no pide abrir una terminal');
    const inst = () => $(w, '[data-inst=cloudflared]');
    clic(w, '[data-inst=cloudflared] [data-inst-b=abrir]');
    ok(w.document.activeElement === inst().querySelector('[name=mi_contrasena]'), 'instalar pide mi contraseña');
    poner(inst().querySelector('form'), { mi_contrasena: 'otra' }); enviar(w, inst().querySelector('form'));
    await hasta(() => /no es correcta/.test(inst().textContent), 'contraseña mala: no instala');
    poner(inst().querySelector('form'), { mi_contrasena: CLAVE }); enviar(w, inst().querySelector('form'));
    await hasta(() => /Instalando/.test(inst().textContent), 'enseña que está instalando');
    const f = () => $(w, '#f-fuera');
    await hasta(() => f(), 'instalado: aparece el token', 12000);
    ok(hay(w, '.af-paso.hecho') && /2026\.11\.1/.test(z(w)), 'el paso 1 queda hecho, con su versión');
    ok($$(w, '.af-rutas code').map((x) => x.textContent).join() === 'localhost:8931,localhost:8932', 'da las dos direcciones del servidor');
    ok($$(w, '#af-cuerpo a[target=_blank]').every((x) => /noopener/.test(x.rel)), 'enlaces a Cloudflare con noopener');

    console.log('Encender');
    ok(f().elements.token.type === 'password' && f().elements.token.getAttribute('autocomplete') === 'off', 'el token no se ve ni lo guarda el navegador');
    const falla = async (d, re, campo, t) => { poner(f(), d); enviar(w, f()); await hasta(() => re.test(errDe(f())), t); ok(w.document.activeElement === f().elements[campo], `y el foco va a ${campo}`); };
    await falla({}, /Pega el token/, 'token', 'sin token');
    await falla({ token: 'x' }, /Escribe el dominio/, 'dominio_chat', 'sin dominio (el foco al del chat, el recomendado)');
    await falla({ dominio: 'a.casa.com', dominio_apps: 'https://A.casa.com/' }, /tiene que ser otro/, 'dominio_apps', 'los dos dominios iguales');
    await falla({ dominio_apps: '' }, /tu contraseña/, 'mi_contrasena', 'sin contraseña');
    ok(!puts.length, 'nada de eso llegó al servidor');
    await falla({ mi_contrasena: 'otra' }, /no es correcta/, 'mi_contrasena', 'contraseña mala');
    ok(f().elements.mi_contrasena.value === '' && f().elements.token.value === 'x', 'limpia la contraseña y conserva lo demás');
    await falla({ mi_contrasena: CLAVE }, /no parece un token/, 'token', 'token mal copiado');
    await falla({ token: TOKEN, dominio: 'casa' }, /tal cual/, 'dominio', 'dominio mal escrito');
    await falla({ dominio: 'a.casa.com', dominio_apps: 'mal_' }, /debe ser otro/, 'dominio_apps', 'dominio de apps mal escrito');
    poner(f(), { token: `sudo cloudflared service install ${TOKEN}`, dominio: 'https://Crew.casa.com/', dominio_apps: 'apps-abierto.casa.com' }); enviar(w, f());
    await hasta(() => chip(w) === 'Conectado', 'pegando la orden entera se enciende');
    const u = puts.pop();
    ok(u.token === TOKEN && u.dominio === 'crew.casa.com' && u.dominio_apps === 'apps-abierto.casa.com', 'manda solo el token y los dominios limpios');
    ok(!w.document.body.innerHTML.includes(TOKEN), 'el token ya no está en la página');
    await espera(60);
    ok(/4 conexiones/.test(z(w)) && $$(w, '#af-cuerpo .tg-fila .chip').every((x) => x.textContent === 'Sin comprobar') && w.document.activeElement === $(w, boton('comprobar')), 'conexiones a la vista y el foco en Comprobar');
    ok(hay(w, '.af-como[open]') && /Emails/.test(z(w)), 'explica cómo poner Cloudflare Access');

    console.log('Comprobar, cambiar y apagar');
    clic(w, boton('comprobar'));
    await hasta(() => hay(w, '.af-abierto'), 'apps sin Access: aviso fijo');
    ok($$(w, '#af-cuerpo .tg-fila .chip').map((x) => x.textContent).join() === 'Protegido,Sin proteger', 'cada dominio con su estado');
    clic(w, boton('cambiar'));
    ok(dlg(w).elements.dominio.value === 'crew.casa.com' && dlg(w).elements.token.value === '' && !/entrando por este túnel/.test(dlg(w).textContent), 'cambiar trae los dominios, nunca el token');
    ok(!dlg(w).elements.token.required && /solo los dominios/.test(dlg(w).textContent), 'cambiando, el token es opcional');
    poner(dlg(w), { dominio: 'roto.casa.com', dominio_apps: '', mi_contrasena: CLAVE }); enviar(w, dlg(w));
    await hasta(() => !dlg(w) && /roto\.casa\.com/.test(z(w)), 'se cambia');
    ok(!('token' in puts[puts.length - 1]), 'sin token, no lo manda');
    ok(!('dominio_apps' in puts.pop()) && !hay(w, '.af-abierto') && /Sin comprobar/.test(z(w)), 'lo comprobado del dominio anterior ya no cuenta');
    ok(/«Mis apps» sin dominio/.test(z(w)), 'dice que falta el de «Mis apps»');
    clic(w, boton('comprobar')); await hasta(() => /no llega a Crewdeck \(502\)/.test(z(w)), 'explica cuando el dominio no llega');
    clic(w, boton('apagar')); ok(/borra el token/.test(dlg(w).textContent), 'apagar explica qué pasa');
    poner(dlg(w), { mi_contrasena: 'no' }); enviar(w, dlg(w)); await hasta(() => /no es correcta/.test(errDe(dlg(w))), 'con su contraseña');
    poner(dlg(w), { mi_contrasena: CLAVE }); enviar(w, dlg(w));
    await hasta(() => chip(w) === 'Apagado' && !dlg(w), 'apagado: vuelven los pasos');
    ok(f().elements.dominio.value === 'roto.casa.com', 'y recuerda el dominio');
    poner(f(), { dominio: 'sinred.casa.com', mi_contrasena: CLAVE }); enviar(w, f());
    ok(/Pega el token/.test(errDe(f())), 'tras apagar, el token vuelve a hacer falta');
    poner(f(), { token: TOKEN, dominio: 'sinred.casa.com', mi_contrasena: CLAVE }); enviar(w, f());
    await hasta(() => chip(w) === 'Sin conexión' && /aún no conecta/.test(toast(w)), 'encendido sin conexión: lo dice');
    await simular(B, { conectado: true }); clic(w, boton('otra'));
    await hasta(() => chip(w) === 'Conectado', 'Actualizar lee el estado nuevo');
    await simular(B, { conectado: false, activo: false }); await ir(w, 'inicio'); await abrirAj(w);
    ok(chip(w) === 'Detenido' && /no hace falta el token/.test(z(w)), 'servicio detenido');
    clic(w, boton('cambiar')); poner(dlg(w), { dominio: 'crew.casa.com', mi_contrasena: CLAVE }); enviar(w, dlg(w));
    await hasta(() => !dlg(w) && chip(w) === 'Conectado', 'guardar sin token lo vuelve a encender');
    await simular(B, { conectado: true, activo: true, dominio: '<img src=x onerror=1>', access: { panel: { dominio: '<img src=x onerror=1>', estado: 'abierto', texto: '<b id=malo>x</b>' } } });
    await ir(w, 'inicio'); await abrirAj(w);
    ok(!hay(w, '#af-cuerpo img') && !hay(w, '#malo') && hay(w, '.af-abierto'), 'lo que viene del servidor sale como texto');
  } finally { p.kill(); }
}
async function porElDominio() {
  // El panel abierto por el propio túnel: el dominio configurado es el de la página.
  const B = 'http://localhost:8933', p = await arrancarFalsa(8933, ['--listo', '--usuarios', '--tunel', '--accesos', '--sin-dominio-apps']);
  try {
    const w = await abrir(B); await entrar(w, 'admin'); await abrirAj(w);
    console.log('Protegido, y entrando por el túnel');
    ok(chip(w) === 'Conectado' && hay(w, '.dc-nota.bien') && !hay(w, '.af-abierto') && /Comprobado hace 2 h/.test(z(w)), 'todo protegido, con la fecha');
    await simular(B, { dominio: 'localhost' }); await ir(w, 'inicio'); await abrirAj(w);
    clic(w, boton('apagar')); ok(/Estás entrando por este túnel/.test(dlg(w).textContent), 'avisa de que se perderá la página');
    clic(w, '[data-bk-dlg=cerrar]'); ok(w.document.activeElement === $(w, boton('apagar')), 'cancelar devuelve el foco');
    await hasta(() => hay(w, '#nav-apps a[href^="#/app"]'), 'hay apps en el menú');
    w.location.hash = $(w, '#nav-apps a[href^="#/app"]').getAttribute('href');
    await hasta(() => hay(w, '.ma-ventana a[href="#/ajustes/fuera"]'), 'abrir una app sin su dominio (409) lleva a esta sección');
  } finally { p.kill(); }
}
async function otros() {
  const B = 'http://localhost:8937', p = await arrancarFalsa(8937, ['--listo', '--usuarios', '--tunel-caido']);
  try {
    const w = await abrir(B); await entrar(w, 'admin'); await abrirAj(w);
    console.log('Sin ayudante y miembro');
    ok(/no está en marcha/.test(z(w)) && hay(w, boton('otra')), 'dice el motivo y deja reintentar');
    await simular(B, { caido: false }); clic(w, boton('otra')); await hasta(() => hay(w, '#f-fuera'), 'al volver, salen los pasos');
    console.log('Automático (token de API)');
    const fa = () => $(w, '#f-fuera-auto');
    ok(fa() && fa().elements.api_token.type === 'password' && hay(w, '.af-como:not([open]) #f-fuera'), 'el automático va primero; el manual, plegado');
    const fallaA = async (d, re, campo, t) => { poner(fa(), d); enviar(w, fa()); await hasta(() => re.test(errDe(fa())), t); ok(w.document.activeElement === fa().elements[campo], `y el foco va a ${campo}`); };
    await fallaA({}, /token de API/, 'api_token', 'sin token de API');
    await fallaA({ api_token: 'cfsinpermiso' + 'x'.repeat(30) }, /Escribe el dominio/, 'dominio_chat', 'sin dominio');
    await fallaA({ dominio_chat: 'chat.casa.com', mi_contrasena: CLAVE }, /no tiene permiso/, 'api_token', 'token sin permisos: lo explica');
    await fallaA({ api_token: 'cfbueno' + 'x'.repeat(33), dominio_chat: 'ocupado.casa.com', mi_contrasena: CLAVE }, /ya tiene un registro/, 'dominio_chat', 'dominio con otro registro DNS');
    poner(fa(), { dominio_chat: 'chat.casa.com', mi_contrasena: CLAVE }); enviar(w, fa());
    await hasta(() => chip(w) === 'Conectado', 'crea el túnel y queda conectado');
    ok(!w.document.body.innerHTML.includes('cfbueno'), 'el token de API ya no está en la página');
    clic(w, boton('apagar')); poner(dlg(w), { mi_contrasena: CLAVE }); enviar(w, dlg(w));
    await hasta(() => hay(w, '#f-fuera-auto') && chip(w) === 'Apagado', 'apagado: vuelven los pasos');

    const us = (await (await apiComo(B, 'admin'))('GET', '/api/usuarios')).datos, u = (us.usuarios || us).find((y) => y.rol !== 'administrador');
    const v = await abrir(B); await entrar(v, u.usuario); await ir(v, 'ajustes/fuera'); await hasta(() => hay(v, '#aj-avisos'), 'un miembro abre sus Ajustes');
    ok(!hay(v, '#aj-fuera'), 'y no ve Acceso desde fuera');
  } finally { p.kill(); }
}
(async () => {
  try { await Promise.all([desdeCero(), porElDominio(), otros()]); } catch (e) { ok(false, 'excepción: ' + (e && e.stack || e)); }
  ventanas.forEach((w) => w.close());
  console.log(fallos ? `${pasos - fallos}/${pasos} bien · ${fallos} mal` : `${pasos}/${pasos} bien`);
  process.exit(fallos ? 1 : 0);
})();
