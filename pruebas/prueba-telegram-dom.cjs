/* Prueba con jsdom del encargo 34 (E4): Ajustes > Telegram.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-telegram-dom.cjs */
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
function arrancarFalsaYa(puerto, extra, entorno) {
  return new Promise((res, rej) => {
    const p = spawn(process.execPath, [path.join(RAIZ, 'pruebas/api-falsa.js'), '--puerto', String(puerto), ...extra], { env: { ...process.env, ...entorno } });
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
const CLAVE = 'prueba1234', TOKEN = '123456789:AAFh3kZx_abcdefghijklmnopqrstuvwxyz12';
const z = (w) => texto(w, '#tg-cuerpo'), chip = (w) => texto(w, '#tg-chip').trim();
const dlg = (w) => $(w, '.bk-capa form'), errDlg = (w) => texto(w, '.bk-capa .error');
const orden = (w) => texto(w, '.tg-codigo code');
const alBot = (B, t, nombre) => fetch(B + '/api/_prueba/telegram', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ texto: t, nombre }) }).then((r) => r.json());
const poner = (f, d) => Object.entries(d).forEach(([k, v]) => { f.elements[k].value = v; });
const abrirAj = async (w) => { await ir(w, 'ajustes/telegram'); await hasta(() => hay(w, '#tg-cuerpo') && !hay(w, '#tg-cuerpo .esqueleto'), 'se abre Ajustes > Telegram'); };
const boton = (q) => `#tg-cuerpo [data-tg=${q}]`;

async function desdeCero() {
  const B = 'http://localhost:8921', p = await arrancarFalsa(8921, ['--listo', '--usuarios']);
  try {
    const w = await abrir(B);
    let copiado = '';
    Object.defineProperty(w.navigator, 'clipboard', { value: { writeText: async (t) => { copiado = t; } }, configurable: true });
    Object.defineProperty(w, 'isSecureContext', { value: true, configurable: true });
    const visto = [], F = w.fetch;
    w.fetch = (u, o = {}) => { visto.push([o.method || 'GET', String(u), o.body || '']); return F(u, o); };
    const consultas = () => visto.filter((x) => /api\/telegram$/.test(x[1])).length;
    await entrar(w, 'admin');
    await abrirAj(w);
    console.log('Poner el bot');
    ok(chip(w) === 'Sin configurar' && $$(w, '#tg-cuerpo .tg-pasos li').length === 3, 'explica en tres pasos cómo sacar el token');
    ok($(w, '#tg-cuerpo .tg-pasos a').href === 'https://t.me/BotFather' && /noopener/.test($(w, '#tg-cuerpo .tg-pasos a').rel), 'enlaza a @BotFather');
    const f = () => $(w, '#f-telegram'), err = () => texto(w, '#f-telegram .error');
    ok(f().elements.token.type === 'password' && f().elements.token.getAttribute('autocomplete') === 'off', 'el token no se ve ni lo guarda el navegador');
    enviar(w, f()); await espera(60);
    ok(/Pega el token/.test(err()) && w.document.activeElement === f().elements.token, 'sin token lo pide');
    poner(f(), { token: TOKEN }); enviar(w, f()); await espera(60);
    ok(/tu contraseña/.test(err()) && !visto.some((x) => x[0] === 'PUT' && /telegram/.test(x[1])), 'sin contraseña no se manda nada');
    poner(f(), { mi_contrasena: 'equivocada' }); enviar(w, f());
    await hasta(() => /no es correcta/.test(err()), 'contraseña mala: lo dice');
    ok(f().elements.mi_contrasena.value === '' && f().elements.token.value === TOKEN, 'limpia la contraseña y conserva el token');
    poner(f(), { token: 'hola', mi_contrasena: CLAVE }); enviar(w, f());
    await hasta(() => /no parece un token/.test(err()), 'formato malo: lo dice');
    ok(w.document.activeElement === f().elements.token && !$(w, '#f-telegram button[type=submit]').disabled, 'y vuelve al token');
    poner(f(), { token: TOKEN.slice(0, -4) + 'malo', mi_contrasena: CLAVE }); enviar(w, f());
    await hasta(() => /Unauthorized/.test(err()), 'token rechazado por Telegram: lo dice');
    poner(f(), { token: `Use this token to access the HTTP API: ${TOKEN} Keep your token secure`, mi_contrasena: CLAVE }); enviar(w, f());
    await hasta(() => chip(w) === 'Falta vincularte', 'pegando el mensaje entero se conecta');
    ok(JSON.parse(visto.filter((x) => x[0] === 'PUT').pop()[2]).token === TOKEN, 'y solo se manda el token');
    ok(!w.document.body.innerHTML.includes(TOKEN), 'el token ya no está en la página');
    ok($(w, '.tg-bot a').href === 'https://t.me/crew_casa_bot' && /Crewdeck de casa/.test(texto(w, '.tg-bot')), 'se ve el bot con su enlace');

    console.log('Con mi ID');
    ok(/no le contesta/.test(z(w)), 'dice que no contesta a desconocidos');
    clic(w, boton('id'));
    poner(dlg(w), { mi_id: '@lucas', mi_contrasena: CLAVE }); enviar(w, dlg(w));
    await hasta(() => /es un número/.test(errDlg(w)), 'un @usuario no vale');
    poner(dlg(w), { mi_id: '123456789', mi_contrasena: CLAVE }); enviar(w, dlg(w));
    await hasta(() => !dlg(w) && /123456789 está autorizado/.test(z(w)), 'ID guardado: pide pulsar Iniciar');
    const desde = (de) => w.fetch('/api/_prueba/telegram', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ de }) }).then((r) => r.json());
    ok((await desde(999999)).respuesta === null, 'a otra persona no le contesta');
    await desde(123456789);
    await hasta(() => chip(w) === 'Vinculado' && /123456789/.test(z(w)), 'al escribirle yo, queda vinculado y se ve mi ID', 9000);
    clic(w, boton('desvincular')); enviar(w, dlg(w)); await hasta(() => !dlg(w), 'desvinculado');
    await ir(w, 'inicio'); await abrirAj(w); await hasta(() => hay(w, boton('codigo')), 'vuelve a poder usar un código');

    console.log('Vincular');
    clic(w, boton('codigo'));
    await hasta(() => /^\/vincular \d{6}$/.test(orden(w)), 'sale la orden con el código');
    ok(/^(10:00|9:5\d)$/.test(texto(w, '#tg-resta')) && /Esperando/.test(z(w)), 'con cuenta atrás');
    const primera = orden(w);
    clic(w, boton('copiar')); await espera(60);
    ok(copiado === primera, 'se copia la orden entera');
    clic(w, boton('cancelar')); await espera(60);
    ok(!hay(w, '.tg-codigo') && w.document.activeElement === $(w, boton('codigo')), 'cancelar vuelve al botón');
    clic(w, boton('codigo')); await hasta(() => orden(w), 'otro código');
    ok(primera === orden(w) || /no vale/.test((await alBot(B, primera)).respuesta), 'el anterior ya no sirve');
    await alBot(B, orden(w), 'Lucas <b>x</b> @lucas');
    await hasta(() => chip(w) === 'Vinculado' && !hay(w, '.tg-codigo'), 'al llegar el mensaje aparece vinculado', 8000);
    ok(/quedó vinculado/.test(toast(w)) && z(w).includes('Lucas <b>x</b> @lucas'), 'avisa, y el nombre sale como texto');
    const n = consultas(); await espera(3600);
    ok(consultas() === n, 'deja de preguntar al servidor');

    console.log('PIN');
    ok(/falta el PIN/.test(z(w)), 'recuerda que falta el PIN');
    clic(w, boton('pin'));
    const pin = async (d, re, t) => { poner(dlg(w), d); enviar(w, dlg(w)); await hasta(() => re.test(errDlg(w)), t); };
    await pin({ pin: '12a', pin2: '12a', mi_contrasena: CLAVE }, /4 a 8 números/, 'PIN con letras: no');
    await pin({ pin: '4821', pin2: '4812' }, /no coinciden/, 'PIN distintos: no');
    await pin({ pin2: '4821', mi_contrasena: 'no' }, /no es correcta/, 'contraseña mala: no');
    poner(dlg(w), { mi_contrasena: CLAVE }); enviar(w, dlg(w));
    await hasta(() => !dlg(w) && /PIN puesto/.test(z(w)), 'se guarda');
    await espera(60);
    ok(w.document.activeElement === $(w, boton('pin')) && /Cambiar PIN/.test(z(w)), 'el foco vuelve a su botón');

    console.log('Cambiar de chat, desvincular y quitar');
    clic(w, boton('codigo')); await hasta(() => orden(w), 'código para otro chat');
    await espera(3300); ok(hay(w, '.tg-codigo'), 'el vínculo de antes no cuenta como el nuevo');
    await alBot(B, orden(w), 'Tableta');
    await hasta(() => /Tableta/.test(z(w)) && /PIN puesto/.test(z(w)), 'cambia el chat y conserva el PIN', 8000);
    clic(w, boton('desvincular')); ok(/se borra tu PIN/.test(dlg(w).textContent), 'desvincular pregunta antes');
    enviar(w, dlg(w)); await hasta(() => chip(w) === 'Falta vincularte' && !dlg(w), 'desvinculado');
    clic(w, boton('codigo')); await hasta(() => orden(w), 'código a medias');
    await ir(w, 'inicio'); await espera(1200); const m = consultas(); await espera(3600);
    ok(consultas() === m, 'al salir de Ajustes deja de preguntar');
    await abrirAj(w);
    clic(w, boton('quitar')); poner(dlg(w), { mi_contrasena: CLAVE }); enviar(w, dlg(w));
    await hasta(() => chip(w) === 'Sin configurar', 'bot quitado: vuelven los pasos');
  } finally { p.kill(); }
}

async function conOtros() {
  const B = 'http://localhost:8922', p = await arrancarFalsa(8922, ['--listo', '--usuarios', '--telegram-vinculado']);
  try {
    const w = await abrir(B);
    await entrar(w, 'admin'); await abrirAj(w);
    console.log('Ya vinculado');
    ok(chip(w) === 'Vinculado' && /PIN puesto/.test(z(w)), 'se ve mi chat y mi PIN');
    const api = await apiComo(B, 'admin');
    const l = (await api('GET', '/api/telegram')).datos.vinculados.length;
    ok(l === 2 && $$(w, '.tg-otros li').length === 1, 'y el otro administrador vinculado, sin repetirme');
    clic(w, boton('desvincular-otro')); enviar(w, dlg(w)); await hasta(() => !dlg(w) && !hay(w, '.tg-otros'), 'se puede desvincular a otro administrador');
    clic(w, boton('cambiar')); ok(/volver a vincular/.test(dlg(w).textContent), 'cambiar de bot avisa de que se pierden los vínculos');
    poner(dlg(w), { token: TOKEN, mi_contrasena: CLAVE }); enviar(w, dlg(w));
    await hasta(() => chip(w) === 'Falta vincularte' && !hay(w, '.tg-otros'), 'bot cambiado, sin vínculos');
    const us = (await api('GET', '/api/usuarios')).datos, u = (us.usuarios || us).find((x) => x.rol !== 'administrador');
    ok(!!u, 'hay una cuenta que no administra');
    const v = await abrir(B); await entrar(v, u.usuario); await ir(v, 'ajustes'); await hasta(() => hay(v, '#aj-avisos'), 'abre sus Ajustes');
    ok(!hay(v, '#aj-telegram'), 'y no ve Telegram');
  } finally { p.kill(); }
}

async function caducaYCae() {
  // Códigos de 2 s solo para estas dos (las demás partes corren a la vez y no deben heredarlo).
  const corto = { CODIGO_DURA: '2' };
  const ps = [await arrancarFalsa(8923, ['--listo', '--telegram'], corto), await arrancarFalsa(8924, ['--listo', '--telegram', '--telegram-caido'], corto)];
  try {
    const w = await abrir('http://localhost:8923'); await entrar(w, 'admin'); await abrirAj(w);
    console.log('Caducidad y Telegram caído');
    clic(w, boton('codigo')); await hasta(() => orden(w), 'código corto');
    await hasta(() => /caducó/.test(z(w)) && !orden(w), 'al caducar lo dice y quita la orden', 6000);
    clic(w, boton('codigo')); await hasta(() => orden(w), 'y se genera otro');
    const k = await abrir('http://localhost:8924'); await entrar(k, 'admin'); await abrirAj(k);
    ok(chip(k) === 'Sin respuesta' && /Telegram no responde/.test(z(k)) && hay(k, boton('otra')), 'Telegram caído: lo dice y deja reintentar');
    k.fetch = async () => { throw new TypeError('sin red'); };
    clic(k, boton('otra')); await hasta(() => /No se pudo leer/.test(z(k)), 'sin servidor: ofrece reintentar');
  } finally { ps.forEach((x) => x.kill()); }
}

// desdeCero y conOtros arrancan su API antes de que caducaYCae acorte los códigos.
Promise.allSettled([desdeCero(), conOtros(), caducaYCae()]).then((rs) => {
  for (const r of rs) if (r.status === 'rejected') { fallos++; console.log('  MAL  · excepción:', r.reason && r.reason.stack); }
  console.log(fallos ? `\n${fallos} de ${pasos} fallaron` : `\nTodo bien (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
});
