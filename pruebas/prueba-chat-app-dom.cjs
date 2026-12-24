/* Prueba con jsdom del encargo 52: Crewdeck Chat (la app en /chat, sus menús, el PIN en Ajustes, el dominio del chat
   en Acceso desde fuera, y aprobar con PIN por el dominio del chat).  NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-chat-app-dom.cjs */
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
const TOKEN = Buffer.from(JSON.stringify({ a: 'a'.repeat(32), t: '11111111-2222-3333-4444-555555555555', s: 'secreto-de-mentira-para-las-pruebas' })).toString('base64');
const tarjetas = (w) => [...w.document.querySelectorAll('#ch-hilo .ap')];
const ultima = (w) => tarjetas(w).pop();
async function pedir(w, linea, txt) {
  await hasta(() => !/está trabajando/.test(texto(w, '#ch-hilo')), '(el eco está libre)', 8000);
  const antes = tarjetas(w).length;
  escribir(w, '#ch-texto', '!ssh ' + linea);
  clic(w, '#ch-enviar');
  await hasta(() => tarjetas(w).length === antes + 1 && ultima(w).dataset.estado === 'pendiente', txt, 6000);
  return ultima(w);
}
const dlgPin = (w) => { const c = $(w, DLG); return c && /PIN de aprobaciones/.test(c.textContent) ? $(w, `${DLG} form`) : null; };

async function enCasa() {
  const B = 'http://localhost:8961', p = await arrancarFalsa(8961, ['--listo', '--usuarios']);
  try {
    console.log('La app: página, manifest e iconos');
    const h = await (await fetch(B + '/chat')).text();
    ok(/<title>Crewdeck Chat<\/title>/.test(h) && h.includes('href="/chat.webmanifest"') && h.includes('src="/app.js') && h.includes('href="/estilo.css'), '/chat: su título, su manifest y rutas absolutas');
    ok((await fetch(B + '/chat/')).status === 200, '/chat/ también');
    const man = await (await fetch(B + '/chat.webmanifest')).json();
    ok(man.name === 'Crewdeck Chat' && man.scope === '/chat' && man.start_url === '/chat' && man.display === 'standalone', 'manifest: nombre, scope y start_url en /chat, standalone');
    ok(man.icons.some((i) => i.purpose === 'maskable') && man.icons.some((i) => i.sizes === '512x512'), 'manifest: icono de 512 y maskable');
    for (const i of man.icons) ok((await fetch(B + i.src)).status === 200, `icono ${i.src}`);
    ok((await fetch(B + '/chat-sw.js')).status === 200, 'service worker');

    console.log('Entrar en /chat');
    const w = await abrir(B, 'chat');
    await hasta(() => /Crewdeck Chat/.test(texto(w, '#login .marca')), 'inicio de sesión con el nombre de la app');
    await entrar(w, 'admin');
    await hasta(() => hay(w, '#app.app-chat'), 'modo chat');
    ok(!hay(w, '.lado') && !hay(w, '#buscar') && !hay(w, '#nav-apps') && !hay(w, 'nav.abajo'), 'sin menú lateral, buscador, «Mis apps» ni barra de abajo');
    ok(/Crewdeck Chat/.test(texto(w, '.marca-chat')), 'cabecera con la marca');
    ok(w.location.hash === '#/chat', 'empieza en las salas');
    await hasta(() => $$(w, '[data-sala]').length > 0 || /sala/i.test(texto(w, '#contenido')), 'lista de salas');
    ok(!hay(w, '[data-ch="importar"]') && hay(w, '[data-ch="nueva"]'), 'sin «Importar» (eso es del panel); sí «Nueva sala»');
    await hasta(() => !$(w, '#abrir-panel').hidden && $(w, '#abrir-panel').getAttribute('href') === '/', '«Abrir el panel» lleva a / en casa');
    await ir(w, 'ajustes');
    await hasta(() => w.location.hash === '#/chat', 'otra página → vuelve al chat');
    await ir(w, 'equipos');
    await hasta(() => w.location.hash === '#/chat', 'equipos → vuelve al chat');
    await ir(w, 'chat/2');
    await hasta(() => hay(w, '#ch-texto'), 'una sala abre');

    console.log('Menús de la cabecera');
    clic(w, '#btn-yo');
    await hasta(() => hay(w, '.flota-yo'), 'menú de la cuenta');
    const fy = $(w, '.flota-yo');
    ok(fy.parentElement === $(w, '#btn-yo').parentElement, 'el menú cuelga de la cabecera');
    ok(/Abrir el panel/.test(fy.textContent) && !/Ajustes/.test(fy.textContent) && hay(w, '.flota-yo [data-salir]') && hay(w, '.flota-yo [data-tema-op]'), 'tema, «Abrir el panel» y salir; sin Ajustes');
    clic(w, '#btn-avisos');
    await hasta(() => hay(w, '.flota-avisos'), 'menú de avisos');
    ok(hay(w, '[data-av-activar]') && !hay(w, '.flota-avisos a[href="#/ajustes/avisos"]'), 'avisos: «Avisarme en este dispositivo» en vez de ir a Ajustes');
    clic(w, '[data-av-activar]');
    await hasta(() => /no permite avisos/.test(texto(w, '#aviso')), 'sin avisos del sistema: lo explica');

    console.log('Cuentas');
    const v = await abrir(B, 'chat');
    await entrar(v, 'lucia');
    await hasta(() => hay(v, '#app.app-chat') && v.location.hash === '#/chat', 'lucia (miembro) entra al chat');
    const x = await abrir(B, 'chat');
    await hasta(() => hay(x, '#l-usuario'), 'pepe: inicio de sesión');
    escribir(x, '#l-usuario', 'pepe'); escribir(x, '#l-contrasena', 'prueba1234'); clic(x, '#login button[type=submit]');
    await hasta(() => /no usa el chat/.test(texto(x, '#raiz')), 'pepe (invitado): «Tu cuenta no usa el chat»');
    ok(hay(x, '[data-salir]'), 'y puede cerrar sesión');

    console.log('Panel: PIN de aprobaciones');
    const q = await abrir(B);
    await entrar(q, 'admin');
    await ir(q, 'ajustes');
    await hasta(() => /Sin PIN/.test(texto(q, '#pin-chip')), 'Ajustes: «Sin PIN»');
    const f = $(q, '#f-pin');
    ok(f.elements.pin.type === 'password' && f.elements.pin.inputMode === 'numeric', 'PIN oculto y con teclado numérico');
    f.elements.pin.value = '12'; f.elements.mi_contrasena.value = 'prueba1234'; enviar(q, f);
    await hasta(() => /4 a 8 números/.test(texto(q, '#f-pin .error')), 'PIN corto: error');
    f.elements.pin.value = '2468'; f.elements.mi_contrasena.value = 'otra'; enviar(q, f);
    await hasta(() => /no es correcta/.test(texto(q, '#f-pin .error')) && f.elements.mi_contrasena.value === '', 'contraseña mal: error y se limpia');
    f.elements.pin.value = '2468'; f.elements.mi_contrasena.value = 'prueba1234'; enviar(q, f);
    await hasta(() => /Puesto/.test(texto(q, '#pin-chip')), 'PIN guardado: «Puesto»');
    ok(!$(q, '[data-pin-quitar]').hidden && f.elements.pin.value === '' && /Cambiar PIN/.test(texto(q, '#f-pin button[type=submit]')), 'se limpia el formulario; «Cambiar PIN» y «Quitar PIN»');
    f.elements.mi_contrasena.value = 'prueba1234'; clic(q, '[data-pin-quitar]');
    await hasta(() => /Sin PIN/.test(texto(q, '#pin-chip')) && $(q, '[data-pin-quitar]').hidden, 'Quitar PIN');

    console.log('Panel: dominio del chat en Acceso desde fuera');
    await ir(q, 'ajustes/fuera');
    await hasta(() => hay(q, '#f-fuera'), 'formulario del túnel');
    const t = $(q, '#f-fuera');
    ok(t.elements.dominio_chat && !t.elements.dominio.required, 'campo del chat; el del panel ya no es obligatorio');
    t.elements.token.value = TOKEN; t.elements.mi_contrasena.value = 'prueba1234';
    enviar(q, t);
    await hasta(() => /el del panel, o los dos/.test(texto(q, '#f-fuera .error')), 'sin ningún dominio: lo pide');
    t.elements.dominio_chat.value = 'chat.midominio.com'; t.elements.dominio_apps.value = 'apps.midominio.com'; t.elements.mi_contrasena.value = 'prueba1234';
    enviar(q, t);
    await hasta(() => /publica también el panel/.test(texto(q, '#f-fuera .error')), '«Mis apps» sin panel: lo explica');
    t.elements.dominio_apps.value = ''; t.elements.mi_contrasena.value = 'prueba1234';
    enviar(q, t);
    await hasta(() => /chat\.midominio\.com/.test(texto(q, '#af-cuerpo')) && /Panel sin publicar/.test(texto(q, '#af-cuerpo')), 'solo el chat publicado: «Panel sin publicar» y el dominio del chat');
    ok(/Crewdeck Chat: solo el chat/.test(texto(q, '#af-cuerpo')) && !/«Mis apps» sin dominio/.test(texto(q, '#af-cuerpo')), 'fila del chat; sin la de «Mis apps»');
    clic(q, '[data-af="comprobar"]');
    await hasta(() => /Cloudflare Access está delante/.test(texto(q, '#af-cuerpo')), 'Comprobar: el chat protegido');
  } catch (e) { console.error(e); fallos++; } finally { p.kill(); }
}

async function porChat() {
  const B = 'http://localhost:8962', p = await arrancarFalsa(8962, ['--listo', '--por-chat', '--pin']);
  try {
    console.log('Por el dominio del chat: API');
    const A = await apiComo(B, 'admin');
    let r = await A('GET', '/api/sistema');
    ok(r.estado === 403 && /panel/.test(r.datos.error), 'lo que no es del chat → 403 «esto se hace en el panel»');
    r = await A('GET', '/api/chat/app');
    ok(r.estado === 200 && r.datos.por_chat === true && /^http:\/\/192\.168\./.test(r.datos.panel) && r.datos.pin === true, '/api/chat/app: por el chat, panel en casa y con PIN');
    ok((await A('POST', '/api/salas/importar', {})).estado === 403, 'importar salas → 403');
    ok((await A('PUT', '/api/yo/pin', { pin: '1111', mi_contrasena: 'prueba1234' })).estado === 403, 'el PIN no se cambia desde el chat');

    console.log('Aprobar con PIN');
    const w = await abrir(B, 'chat');
    await entrar(w, 'admin');
    await hasta(() => !$(w, '#abrir-panel').hidden && /192\.168\./.test($(w, '#abrir-panel').href), '«Abrir el panel» lleva a la IP de casa');
    clic(w, '#btn-yo');
    await hasta(() => /en casa o con la VPN/.test(texto(w, '.flota-yo')), 'el menú avisa que el panel solo abre en casa o por la VPN');
    clic(w, '#btn-yo');
    await ir(w, 'chat/2');
    await hasta(() => hay(w, '#ch-texto'), 'sala abierta');
    await espera(300);
    let t = await pedir(w, 'nas-casa | Ver cuánto lleva encendido | uptime', 'tarjeta pendiente');
    t.querySelector('[data-ap=aprobar]').click();
    await hasta(() => dlgPin(w), 'pide el PIN');
    ok(w.document.activeElement === dlgPin(w).elements.pin, 'el foco en el PIN');
    clic(w, `${DLG} [data-bk-dlg=cerrar]`);
    await hasta(() => !dlgPin(w), 'Cancelar cierra');
    await espera(200);
    ok(ultima(w).dataset.estado === 'pendiente' && !$(w, '#ch-hilo .ap:last-of-type .ap-error:not([hidden])'), 'cancelado: sigue pendiente y sin error');
    ok(!$$(w, '#ch-hilo .ap:last-of-type button').some((b) => b.disabled), 'los botones vuelven a estar activos');
    ultima(w).querySelector('[data-ap=aprobar]').click();
    await hasta(() => dlgPin(w), 'pide el PIN otra vez');
    let f = dlgPin(w);
    f.elements.pin.value = '12'; enviar(w, f);
    await hasta(() => /4 a 8 números/.test(texto(w, `${DLG} .error`)), 'PIN corto: error en el diálogo');
    f.elements.pin.value = '1111'; enviar(w, f);
    await hasta(() => dlgPin(w) && /no es correcto/.test(texto(w, `${DLG} .error`)), 'PIN equivocado: lo vuelve a pedir con el error');
    f = dlgPin(w); f.elements.pin.value = '2468'; enviar(w, f);
    await hasta(() => ultima(w).dataset.estado === 'aprobada', 'PIN correcto: aprobada', 6000);
    ok(!dlgPin(w), 'el diálogo se cerró');

    console.log('Peligrosa y rechazar');
    t = await pedir(w, 'nas-casa | Reiniciar | sudo reboot', 'tarjeta peligrosa');
    t.querySelector('[data-ap=aprobar]').click();
    await hasta(() => !ultima(w).querySelector('form[data-ap-form=aprobar]').hidden, 'pide el nombre del equipo');
    f = ultima(w).querySelector('form[data-ap-form=aprobar]');
    f.elements.confirmar.value = 'nas-casa'; f.querySelector('button[type=submit]').click();
    await hasta(() => dlgPin(w), 'y el PIN');
    dlgPin(w).elements.pin.value = '2468'; enviar(w, dlgPin(w));
    await hasta(() => /se aprueba en el panel o por Telegram/.test(f.querySelector('.error').textContent), 'peligrosa: «se aprueba en el panel o por Telegram»');
    ok(ultima(w).dataset.estado === 'pendiente', 'sigue pendiente');
    ultima(w).querySelector('form[data-ap-form=aprobar] [data-ap=cancelar]').click();
    ultima(w).querySelector('[data-ap=rechazar]').click();
    await hasta(() => !ultima(w).querySelector('form[data-ap-form=rechazar]').hidden, 'formulario de rechazo');
    ultima(w).querySelector('form[data-ap-form=rechazar] button[type=submit]').click();
    await hasta(() => ultima(w).dataset.estado === 'rechazada', 'rechazar no pide PIN');
    ok(!dlgPin(w), 'sin diálogo de PIN');
  } catch (e) { console.error(e); fallos++; } finally { p.kill(); }
}

(async () => {
  try { await enCasa(); await porChat(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
