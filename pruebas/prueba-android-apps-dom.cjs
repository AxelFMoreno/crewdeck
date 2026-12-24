/* Prueba con jsdom de la fase 5 (B4): apps de servidor en un teléfono Android (lista, órdenes, instalar, ajustes, quitar y límites).
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-android-apps-dom.cjs */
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
const simular = async (base, b) => (await fetch(base + '/api/_prueba/android-apps', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(b) })).json();
const t = (n, z = '') => `[data-ta="${n}"]${z ? ` [data-z=${z}]` : ''}`;
const b = (n, a) => `${t(n)} [data-bk=${a}]`;
const botones = (w, n) => $$(w, t(n, 'botones') + ' [data-bk]').map((x) => x.dataset.bk).join();
const DLG = '.bk-capa', AVISO = '#aviso', ARGS = ['--listo', '--usuarios', '--android', '--monitoreo'];
const form = (w) => $(w, DLG + ' form');
async function tele(puerto, extra) {
  const B = 'http://localhost:' + puerto, p = await arrancarFalsa(puerto, [...ARGS, ...extra]);
  const pide = await apiComo(B, 'admin'), id = (await pide('GET', '/api/equipos')).datos.equipos.find((e) => /^android-/.test(e.version || '')).id;
  const w = await abrir(B); await entrar(w, 'admin');
  return { B, p, w, id, pide };
}

async function lista() {
  const { B, p, w, id, pide } = await tele(9021, ['--android-apps']);
  try {
    await ir(w, 'equipos'); await hasta(() => hay(w, `a[href="#/equipos/apps/${id}"]`), 'la tarjeta del Android tiene «Apps»');
    ok($$(w, 'a[href^="#/equipos/apps/"]').length === 1, 'y solo la del Android');
    await ir(w, 'equipos/apps/' + id); await hasta(() => hay(w, t('dufs', 'cab')), 'salen sus apps');
    await hasta(() => /tablet-sala/.test(texto(w, '#subtitulo')), 'con el nombre del teléfono');
    ok(/1 de 2/.test(texto(w, '.mv-equipo')) && /63 GB/.test(texto(w, '.mv-equipo')) && /Alpine 3\.22/.test(texto(w, '.mv-equipo')), 'encendidas, espacio y motor');
    ok(botones(w, 'dufs') === 'abrir,apagar,reiniciar,cambiar,actualizar,registro,fijar,quitar', 'botones de una encendida');
    ok($(w, b('dufs', 'abrir')).href === 'http://192.168.0.104:5000/' && $(w, b('dufs', 'abrir')).rel.includes('noopener'), '«Abrir» lleva a su dirección en otra pestaña');
    ok(/45 °C/.test(texto(w, t('syncthing', 'avance'))) && !/abrir|reiniciar|encender/.test(botones(w, 'syncthing')), 'la que está en pausa dice por qué');
    ok(hay(w, t('navidrome') + '[data-z=nueva]') && /73 MB/.test(texto(w, t('navidrome'))), 'la que falta se ofrece con su tamaño');

    console.log('Órdenes');
    $(w, b('dufs', 'apagar')).focus(); clic(w, b('dufs', 'apagar'));
    ok(/Apagando/.test(texto(w, t('dufs', 'botones'))) && botones(w, 'dufs') === 'espera', 'mientras tanto, un solo botón');
    await hasta(() => /Apagada/.test(texto(w, t('dufs', 'cab'))) && /«Dufs», apagada/.test(texto(w, AVISO)), 'la medida nueva la da por apagada y avisa');
    ok(t('dufs', 'botones') && $(w, t('dufs', 'botones')).contains(w.document.activeElement), 'el foco sigue en la tarjeta');
    clic(w, b('dufs', 'encender')); await hasta(() => /Encendida/.test(texto(w, t('dufs', 'cab'))), 'encender');
    clic(w, b('dufs', 'reiniciar')); await hasta(() => /«Dufs», reiniciada/.test(texto(w, AVISO)), 'reiniciar termina con la medida siguiente');
    await simular(B, { sinRespuesta: true });
    clic(w, b('dufs', 'apagar')); await hasta(() => /no responde/.test(texto(w, AVISO)) && /apagar/.test(botones(w, 'dufs')), 'si el teléfono no responde lo dice y todo sigue igual');
    clic(w, b('dufs', 'registro')); await hasta(() => /no responde/.test(texto(w, DLG)), 'el registro también');
    await simular(B, { sinRespuesta: false });
    clic(w, '[data-ta-reg]'); await hasta(() => /<b>fotos<\/b>/.test(texto(w, DLG + ' pre')) && !hay(w, DLG + ' pre b'), 'al actualizar sale, como texto');
    clic(w, DLG + ' .acciones [data-bk-dlg]');

    console.log('Ajustes');
    clic(w, b('dufs', 'cambiar')); ok(form(w).elements.puerto.value === '5000' && form(w).elements['op-contrasena'].type === 'password' && !form(w).elements['op-contrasena'].value, 'el puerto que tiene y la contraseña vacía');
    form(w).elements.puerto.value = '80'; enviar(w, form(w)); ok(/1024 a 65535/.test(texto(w, DLG + ' .error')), 'no deja puertos bajos');
    form(w).elements.puerto.value = '8384'; enviar(w, form(w)); await hasta(() => /ya lo usa otra/.test(texto(w, DLG + ' .error')), 'ni uno ocupado');
    form(w).elements.puerto.value = '5050'; enviar(w, form(w));
    await hasta(() => !hay(w, DLG) && /:5050/.test(texto(w, t('dufs', 'datos'))), 'cambia el puerto');
    const u = (await simular(B, {})).ultima; ok(JSON.stringify(u.cuerpo) === '{"puerto":5050}', 'solo manda lo que cambió');
    await hasta(() => hay(w, b('dufs', 'cambiar')), 'y la app vuelve a tener sus botones');
    clic(w, b('dufs', 'cambiar')); enviar(w, form(w)); ok(!hay(w, DLG), 'sin cambios, solo se cierra');

    console.log('Menú');
    clic(w, b('dufs', 'fijar')); await hasta(() => /ya está en tu menú/.test(texto(w, AVISO)) && !hay(w, b('dufs', 'fijar')), 'ponerla en el menú quita el botón');
    ok((await pide('GET', '/api/accesos')).datos.accesos.some((x) => x.url.startsWith('http://192.168.0.104:5050')), 'y queda en «Mis apps»');

    console.log('Límites');
    const L = () => $(w, '.ta-lim');
    L().elements.temperatura_max.value = '60'; enviar(w, L()); ok(/35 a 50/.test(texto(w, '.ta-lim .error')), 'la temperatura tiene tope');
    L().elements.temperatura_max.value = '42'; L().elements.solo_enchufado.checked = true; enviar(w, L());
    await hasta(() => /Límites guardados/.test(texto(w, AVISO)), 'se guardan');
    ok(L().elements.temperatura_max.value === '42' && L().elements.solo_enchufado.checked, 'y no vuelven a los de antes mientras llega la medida');

    console.log('Quitar');
    clic(w, b('syncthing', 'quitar')); form(w).elements.mi_contrasena.value = 'mala'; enviar(w, form(w));
    await hasta(() => /no es tu contraseña/.test(texto(w, DLG + ' .error')) && !form(w).elements.mi_contrasena.value, 'pide mi contraseña');
    form(w).elements.mi_contrasena.value = 'prueba1234'; enviar(w, form(w));
    await hasta(() => hay(w, t('syncthing') + '[data-z=nueva]'), 'se quita y vuelve a ofrecerse');
    ok((await simular(B, {})).ultima.cuerpo.borrar_datos === false, 'sin borrar sus datos');
    clic(w, '#ta [data-bk=todo]'); ok(/Dufs/.test(texto(w, DLG)) && /y sus datos/.test(texto(w, DLG + ' .desc b')), 'quitar todo dice que se pierden los datos');
    form(w).elements.mi_contrasena.value = 'prueba1234'; enviar(w, form(w));
    await hasta(() => /Elige la primera/.test(texto(w, '#ta')) && /Sin instalar/.test(texto(w, '.mv-equipo')) && !hay(w, '#ta [data-bk=todo]'), 'queda sin motor ni apps');
    ok(/sin motor ni apps/.test(texto(w, AVISO)), 'y avisa');
  } finally { p.kill(); }
}
async function instalar() {
  const { B, p, w, id } = await tele(9022, ['--android-apps-vacia']);
  try {
    await ir(w, 'equipos/apps/' + id); await hasta(() => $$(w, '[data-bk=instalar]').length === 3, 'sin apps ofrece las tres');
    clic(w, b('dufs', 'instalar'));
    ok(/se pierde/.test(texto(w, DLG)) && /también el motor/.test(texto(w, DLG)), 'avisa de lo que pasa al desinstalar Crewdeck y del motor');
    enviar(w, form(w)); ok(/Falta «Usuario»/.test(texto(w, DLG + ' .error')), 'pide lo obligatorio');
    form(w).elements['op-usuario'].value = 'lucas'; form(w).elements['op-contrasena'].value = 'secreta-1'; enviar(w, form(w));
    await hasta(() => !hay(w, DLG) && /Esperando al teléfono/.test(texto(w, t('dufs', 'avance'))), 'sale como instalando antes de la primera medida');
    ok(!w.document.body.innerHTML.includes('secreta-1'), 'la contraseña no queda en la página');
    const u = (await simular(B, {})).ultima.cuerpo; ok(u.app === 'dufs' && u.puerto === 5000 && u.al_arrancar === true && !('carpeta' in u.opciones), 'manda la app, el puerto y sus opciones');
    await hasta(() => /Preparándose/.test(texto(w, '.mv-equipo')), 'primero el motor', 6000);
    await hasta(() => hay(w, t('dufs') + ' [role=progressbar]'), 'luego el avance de la descarga', 12000);
    await hasta(() => /Encendida/.test(texto(w, t('dufs', 'cab'))) && /ya está instalada/.test(texto(w, AVISO)), 'y termina encendida', 15000);
    clic(w, b('navidrome', 'instalar')); form(w).elements['op-contrasena'].value = 'falla'; enviar(w, form(w));
    await hasta(() => /Con error/.test(texto(w, t('navidrome', 'cab'))) && /No arrancó/.test(texto(w, t('navidrome', 'avance'))), 'una que falla dice por qué', 15000);
    ok(/encender/.test(botones(w, 'navidrome')) && /registro/.test(botones(w, 'navidrome')), 'y deja reintentar o ver el registro');
    clic(w, b('navidrome', 'cambiar')); ok(!form(w).elements['op-contrasena'] && form(w).elements.puerto && /se cambia dentro de Navidrome/.test(texto(w, DLG)), 'su contraseña inicial no se ofrece al cambiar ajustes');
  } finally { p.kill(); }
}
async function raros() {
  const [x, y, z] = await Promise.all([tele(9023, ['--android-apps-no']), tele(9024, []), tele(9025, ['--android-apps'])]);
  try {
    await ir(x.w, 'equipos/apps/' + x.id); await hasta(() => /64 bits/.test(texto(x.w, '#ta')), 'no apto: dice el motivo');
    ok(!hay(x.w, '[data-bk=instalar]') && !hay(x.w, '.ta-lim'), 'y no ofrece nada más');
    await ir(y.w, 'equipos/apps/' + y.id); await hasta(() => /última versión de la app/.test(texto(y.w, '#ta')), 'app antigua: pide actualizarla');
    const w = z.w;
    await simular(z.B, { callado: true, libre: 0.8 * 1024 ** 3, poner: ['dufs', { nombre: '<img src=x onerror=alert(1)>', estado: 'rara' }] });
    await ir(w, 'equipos/apps/' + z.id); await hasta(() => /no da señales desde/.test(texto(w, '#ta [data-z=notas]')), 'teléfono callado: dice desde cuándo');
    ok(/Haz sitio/.test(texto(w, '#ta [data-z=notas]')), 'y que queda poco espacio');
    ok($(w, b('navidrome', 'instalar')).disabled && /No cabe/.test(texto(w, t('navidrome'))), 'sin espacio no deja instalar y lo explica');
    ok(!hay(w, '#ta img') && /<img src=x/.test(texto(w, t('dufs', 'cab'))) && /rara/.test(texto(w, t('dufs', 'cab'))), 'nombres y estados raros salen como texto');
    const de = w.fetch; let n = 0; w.fetch = (u, o) => { if (/\/apps$/.test(String(u))) n++; return de(u, o); };
    await ir(w, 'inicio'); await espera(300); n = 0; await espera(3500); ok(n === 0, 'fuera de la página deja de preguntar');
    const nadie = await fetch(z.B + `/api/equipos/${z.id}/apps`); ok(nadie.status === 401, 'sin sesión, 401');
  } finally { x.p.kill(); y.p.kill(); z.p.kill(); }
}
(async () => {
  try { await Promise.all([lista(), instalar(), raros()]); } catch (e) { ok(false, 'excepción: ' + (e && e.stack || e)); }
  ventanas.forEach((w) => w.close());
  console.log(fallos ? `${pasos - fallos}/${pasos} bien · ${fallos} mal` : `${pasos}/${pasos} bien`);
  process.exit(fallos ? 1 : 0);
})();
