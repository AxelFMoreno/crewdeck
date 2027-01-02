/* Prueba con jsdom del encargo 40 (fase 5): Mis apps (menú, ventana, Ajustes, Fijar) y avisos emergentes.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-mis-apps-dom.cjs */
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
    constructor(url) { (w.__canales = w.__canales || []).push(this); this.url = url; this.readyState = 0; this.ls = {}; this.ctl = new AbortController(); this.ir(); }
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
const marcar = (w, sel, v = true) => { const e = w.document.querySelector(sel); e.checked = v; e.dispatchEvent(new w.Event('change', { bubbles: true })); };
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
const menu = (w) => $$(w, '#nav-apps .nav .nt:not(.ma-fuera)').map((x) => x.textContent.replace(' (se abre en otra pestaña)', ''));
const enMenu = (w, n) => $$(w, '#nav-apps .nav').find((x) => x.dataset.titulo === n);
const toast = (w) => texto(w, '#aviso');
const lista = (w) => $$(w, '.ma-lista li .ma-dat b').map((x) => x.firstChild.textContent.trim());
const fila = (w, n) => $$(w, '.ma-lista li').find((x) => x.querySelector('.ma-dat b').firstChild.textContent.trim() === n);
const elegir = (w, sel, v) => { const e = $(w, sel); e.value = v; e.dispatchEvent(new w.Event('change', { bubbles: true })); };
const avs = (w) => $$(w, '#av-pila .av');

async function misApps() {
  const B = 'http://localhost:8901', p = await arrancarFalsa(8901, ['--listo', '--usuarios', '--accesos']);
  try {
    const w = await abrir(B);
    await entrar(w, 'admin');
    console.log('Menú');
    await hasta(() => menu(w).length === 5, 'salen las cinco apps');
    ok(enMenu(w, 'Jellyfin').getAttribute('href') === '#/app/1' && !enMenu(w, 'Jellyfin').target, 'Jellyfin abre dentro del panel');
    for (const n of ['Frigate', 'Documentación']) { const a = enMenu(w, n); ok(a.target === '_blank' && /noopener/.test(a.rel) && /otra pestaña/.test(a.textContent), `${n} abre en otra pestaña y lo dice`); }
    const im = enMenu(w, 'Mooi').querySelector('img');
    im.dispatchEvent(new w.Event('error'));
    ok(enMenu(w, 'Mooi').querySelector('.ma-ico').textContent === 'M', 'un icono que no carga deja la inicial');
    escribir(w, '#buscar', 'jelly');
    ok($$(w, '[role=option]').some((x) => x.dataset.ruta === 'app/1'), 'el buscador la encuentra');
    escribir(w, '#buscar', '');

    console.log('Ventana');
    await ir(w, 'docker'); await ir(w, 'app/1');
    await hasta(() => hay(w, '.ma-lienzo iframe'), 'la app se abre en la ventana');
    const f = $(w, '.ma-lienzo iframe'), u1 = f.src;
    ok(/allow-scripts/.test(f.getAttribute('sandbox')) && !/top-navigation/.test(f.getAttribute('sandbox')), 'aislada: no puede llevarse el panel a otra página');
    ok(texto(w, '#titulo') === 'Jellyfin' && enMenu(w, 'Jellyfin').getAttribute('aria-current') === 'page', 'título y menú la marcan');
    ok($(w, '.ma-nueva').target === '_blank' && /:8096/.test($(w, '.ma-nueva').href), 'Abrir en pestaña nueva va a su dirección');
    // Al pulsarlo pide una entrada nueva al intermediario (la dirección directa puede escuchar solo en el equipo).
    const abierta = { location: { replace(u) { this.u = u; } } };
    const abrirAntes = w.open; w.open = () => abierta;
    clic(w, '.ma-nueva');
    await hasta(() => abierta.location.u, 'pestaña nueva: recibe una dirección');
    ok(/_crewdeck\/entrar\?c=/.test(abierta.location.u) && abierta.opener === null, 'pestaña nueva: va por el intermediario con entrada propia y sin opener');
    w.open = abrirAntes;
    clic(w, '[data-ma-recargar]');
    await hasta(() => hay(w, '.ma-lienzo iframe') && $(w, '.ma-lienzo iframe').src !== u1 && $$(w, '.ma-lienzo iframe').length === 1, 'Recargar pide un pase nuevo');
    ok(/Aislada/.test(texto(w, '.ma-origen')), 'en su propio puerto: «Aislada»');
    await ir(w, 'app/2'); await hasta(() => texto(w, '#titulo') === 'Mooi' && hay(w, 'iframe'), 'de una app a otra');
    ok(/Puerto reutilizado/.test(texto(w, '.ma-origen')) && /Borra los datos del sitio http:\/\/[^ ]+:\d+/.test($(w, '.ma-origen').title), 'un puerto que ya tuvo otra app: aviso y qué sitio borrar');
    clic(w, '[data-ma-volver]'); await espera(150);
    ok(w.location.hash === '#/docker', 'Volver regresa a la página de antes (no a la otra app)');
    ok(!$(w, '#contenido').classList.contains('cuerpo-app'), 'y la página recupera su forma');
    await ir(w, 'app/999');
    await hasta(() => /ya no está en tu menú/.test(texto(w, '#contenido')), 'una app que no existe lo explica');

    console.log('Ajustes');
    await ir(w, 'ajustes/apps');
    await hasta(() => lista(w).length === 5, 'lista de apps');
    ok(/no se deja abrir/.test(fila(w, 'Frigate').textContent) && /Compartida/.test(fila(w, 'Jellyfin').textContent), 'dice dónde se abre y si es compartida');
    fila(w, 'Mooi').querySelector('[data-ma=subir]').click();
    await espera(150);
    ok(lista(w)[0] === 'Mooi' && menu(w)[0] === 'Mooi', 'subir cambia el orden también en el menú');
    ok(!!w.document.activeElement.closest('.ma-lista li[data-id="2"]'), 'el foco sigue en la app movida');
    const ev = (t, el) => { const e = new w.Event(t, { bubbles: true, cancelable: true }); e.clientY = 5; el.dispatchEvent(e); };
    ev('dragstart', fila(w, 'Router')); ev('dragover', fila(w, 'Mooi')); ev('drop', fila(w, 'Jellyfin')); await espera(150);
    ok(lista(w).indexOf('Router') < 3, 'arrastrar también ordena');
    const orden = lista(w).join();
    const api = await apiComo(B, 'admin');
    ok((await api('GET', '/api/accesos')).datos.accesos.map((a) => a.nombre).join() === orden, 'el orden queda guardado en el servidor');

    clic(w, '[data-ma=nueva]');
    await hasta(() => hay(w, '.ma-form'), 'diálogo de añadir');
    ok($(w, '[name=contenedor]').tagName === 'SELECT' && !$$(w, '[name=contenedor] option').some((o) => /agente/.test(o.textContent)), 'elige contenedor de una lista, sin los protegidos');
    elegir(w, '[name=contenedor]', 'forgejo');
    // Los «solo local» (127.0.0.1) también: se abren por el intermediario de Crewdeck (2027-01-01).
    ok($$(w, '[name=puerto] option').map((o) => o.value).join() === '3300,2222' && /solo por Crewdeck/.test($$(w, '[name=puerto] option')[1].textContent) && !/solo por/.test($$(w, '[name=puerto] option')[0].textContent), 'puertos de la red y los solo locales, marcados');
    enviar(w, $(w, '.ma-form')); ok(/nombre/.test(texto(w, '.ma-form .error')), 'sin nombre avisa');
    marcar(w, '[name=tipo][value=local]');
    ok($(w, '[data-ma-de=contenedor]').hidden && !$(w, '[data-ma-de=url]').hidden, 'cada tipo muestra lo suyo');
    escribir(w, '.ma-form [name=nombre]', 'Impresora'); escribir(w, '.ma-form [name=url]', 'javascript://x'); enviar(w, $(w, '.ma-form'));
    ok(/http/.test(texto(w, '.ma-form .error')), 'una dirección que no es web no pasa');
    escribir(w, '.ma-form [name=url]', '192.168.0.40'); enviar(w, $(w, '.ma-form'));
    await hasta(() => menu(w).includes('Impresora'), 'se añade (el http:// lo pone solo)');
    await hasta(() => lista(w).includes('Impresora') && /dentro del panel/.test(fila(w, 'Impresora').textContent), 'y dice dónde se abre');
    fila(w, 'Impresora').querySelector('[data-ma=editar]').click();
    await hasta(() => hay(w, '.ma-form'), 'diálogo de editar');
    ok($(w, '.ma-form [name=url]').value === 'http://192.168.0.40' && !hay(w, '.ma-form [name=compartido]'), 'con sus datos y sin «compartir» (solo al crear)');
    escribir(w, '.ma-form [name=nombre]', 'Epson'); enviar(w, $(w, '.ma-form'));
    await hasta(() => menu(w).includes('Epson') && !menu(w).includes('Impresora'), 'cambia de nombre');
    // La lista se repinta mientras «editar» espera los contenedores (pasaba tras añadir): el diálogo se abre igual.
    const fetchAntes = w.fetch;
    w.fetch = async (url, op) => { if (String(url).includes('/api/docker/contenedores')) await espera(400); return fetchAntes(url, op); };
    fila(w, 'Epson').querySelector('[data-ma=editar]').click();
    await espera(50);
    fila(w, lista(w).find((n) => n !== 'Epson' && lista(w).indexOf(n) > 0)).querySelector('[data-ma=subir]').click();
    await hasta(() => hay(w, '.ma-form') && $(w, '.ma-form [name=nombre]').value === 'Epson', 'aunque la lista se repinte mientras carga, el diálogo de editar se abre');
    w.fetch = fetchAntes;
    clic(w, '.bk-capa [data-bk-dlg=cerrar]');
    await hasta(() => !hay(w, '.ma-form'), 'y se cierra');
    fila(w, 'Jellyfin').querySelector('[data-ma=quitar]').click();
    await espera(50);
    ok(/menú de todos/.test(texto(w, '.bk-capa')), 'quitar una compartida avisa que es para todos');
    enviar(w, $(w, '.bk-capa form'));
    await hasta(() => !menu(w).includes('Jellyfin') && !lista(w).includes('Jellyfin'), 'se quita');
    marcar(w, '[data-ma=activo]', false); await espera(150);
    ok(menu(w).length === 0, 'desactivar las saca del menú');

    console.log('Fijar desde Docker');
    await ir(w, 'docker');
    await hasta(() => hay(w, '[data-dk-fijar]'), 'botones en la lista');
    const bot = (n) => $$(w, '[data-dk-fijar]').find((b) => { const x = b.closest('li, tr, .dk-fila, article'); return x && x.textContent.includes(n); });
    ok(!bot('mooi-db') && !bot('ollama') && !bot('crewdeck-agente-1'), 'sin puertos o protegido: sin botón');
    bot('jellyfin').click();
    await espera(50);
    ok(/activará «Mis apps»/.test(texto(w, '.bk-capa')), 'avisa que activa Mis apps');
    enviar(w, $(w, '.bk-capa form'));
    await hasta(() => menu(w).includes('Jellyfin'), 'queda en el menú y Mis apps encendida');
    await hasta(() => bot('jellyfin').disabled && /En el menú/.test(bot('jellyfin').textContent), 'el botón pasa a «En el menú»');

    console.log('Miembro');
    const l = await abrir(B); await entrar(l, 'lucia');
    await hasta(() => menu(l).includes('Mooi') && !menu(l).includes('Epson'), 've las compartidas, no las mías');
    await ir(l, 'ajustes/apps'); await hasta(() => lista(l).length > 0, 'sus ajustes');
    ok(!hay(l, '[data-ma=editar]') && !hay(l, '[data-ma=quitar]'), 'no edita las compartidas');
    clic(l, '[data-ma=nueva]'); await hasta(() => hay(l, '.ma-form'), 'puede añadir las suyas');
    ok(!hay(l, '[name=tipo][value=contenedor]') && !hay(l, '[name=compartido]'), 'sin contenedores ni compartir');
    marcar(l, '[name=tipo][value=local]'); escribir(l, '.ma-form [name=nombre]', 'Cámara'); escribir(l, '.ma-form [name=url]', 'http://192.168.0.60'); enviar(l, $(l, '.ma-form'));
    await hasta(() => enMenu(l, 'Cámara') && enMenu(l, 'Cámara').target === '_blank', 'la suya abre en pestaña nueva');
    clic(l, '#btn-yo'); await espera(50);
  } finally { p.kill(); }
}

async function sinDominio() {
  const B = 'http://localhost:8904', p = await arrancarFalsa(8904, ['--listo', '--accesos', '--sin-dominio-apps']);
  const q = await arrancarFalsa(8907, ['--listo', '--tienda']);
  try {
    const w = await abrir(B); await entrar(w, 'admin');
    await hasta(() => menu(w).length === 5, 'menú');
    await ir(w, 'app/1');
    await hasta(() => /dominio/.test(texto(w, '.ma-lienzo')) && hay(w, '.ma-lienzo a[href="#/ajustes/fuera"]'), 'sin dominio de apps: lo explica y lleva a Ajustes');
    const x = await arrancarFalsa(8908, ['--listo', '--accesos', '--apps-con-access']);
    try {
      const v = await abrir('http://localhost:8908'); await entrar(v, 'admin');
      await hasta(() => menu(v).length === 5, 'menú (con Access)');
      await ir(v, 'app/1');
      await hasta(() => hay(v, '[data-ma-access]'), 'Access corta la entrada: lo explica', 9000);
      ok(/^http:\/\/127\.0\.0\.1:8909\/_crewdeck\/volver\?a=1$/.test($(v, '[data-ma-access]').getAttribute('href')) && !$(v, '[data-ma-access]').target, 'y lleva a entrar a pantalla completa en el dominio de las apps, de vuelta a la app');
      ok(!hay(v, '.ma-lienzo iframe'), 'sin la hoja rota');
    } finally { x.kill(); }
    const t = await abrir('http://localhost:8907'); await entrar(t, 'admin');
    await espera(300);
    ok(!hay(t, '#nav-apps .nav') && !hay(t, '#nav-apps .grupo'), 'apagado (por defecto): el menú queda igual que antes');
    await ir(t, 'tienda/app/2/Jellyfin');
    if (!hay(t, '[data-td=fijar]')) await ir(t, 'tienda/app/1/Jellyfin');
    await hasta(() => hay(t, '[data-td=fijar]'), 'tienda: «Fijar en el menú» en una app instalada');
    clic(t, '[data-td=fijar]');
    await hasta(() => hay(t, '.bk-capa .ma-form') || /ningún puerto/.test(toast(t)), 'abre el diálogo');
    ok(hay(t, '.ma-form') && $(t, '.ma-form [name=nombre]').value === 'Jellyfin', 'con el nombre de la app');
    if (hay(t, '.ma-form')) { enviar(t, $(t, '.ma-form')); await hasta(() => menu(t).includes('Jellyfin'), 'y queda en el menú'); }
  } finally { p.kill(); q.kill(); }
}

async function avisos() {
  const B = 'http://localhost:8911', p = await arrancarFalsa(8911, ['--listo', '--usuarios']);
  try {
    const w = await abrir(B), api = await apiComo(B, 'admin');
    await entrar(w, 'admin');
    const manda = (d) => api('POST', '/api/_prueba/aviso', { sala: 1, sala_nombre: 'General', agente: 'Claude', texto: 'Hola', ...d });
    console.log('Ajustes > Avisos');
    ok((await manda({ tipo: 'respuesta' })).datos.suscritos === 0, 'apagado: ni siquiera se conecta');
    await ir(w, 'ajustes/avisos');
    await hasta(() => hay(w, '[data-av-aj=activo]'), 'sección de avisos');
    ok($(w, '[data-av-aj=sistema]').disabled && /HTTPS/.test(texto(w, '#av-ajustes')), 'notificación del sistema: apagada, con su explicación de HTTPS');
    marcar(w, '[data-av-aj=activo]');
    await hasta(() => $(w, '[data-av-aj=activo]').checked && !$(w, '.av-tipos').disabled, 'se activa');
    marcar(w, '[data-av-aj=tipo][value=limite]', false);
    await hasta(() => !$(w, '[data-av-aj=tipo][value=limite]').checked && !$(w, '[data-av-aj=tipo]').disabled, 'se eligen los tipos');
    ok(!(await api('GET', '/api/yo/avisos')).datos.tipos.includes('limite'), 'y queda guardado');

    console.log('Avisos');
    await ir(w, 'docker');
    await manda({ tipo: 'limite' });
    await manda({ tipo: 'respuesta', texto: 'Listo <img src=x onerror=alert(1)>' });
    await hasta(() => avs(w).length === 1, 'llega el aviso (el tipo apagado no)');
    ok(/Claude respondió/.test(avs(w)[0].textContent) && /General/.test(avs(w)[0].textContent) && !avs(w)[0].querySelector('img'), 'con agente, sala y texto, sin HTML ajeno');
    ok(hay(w, '#btn-avisos .marca-punto'), 'la campana lo marca');
    clic(w, '#btn-avisos');
    ok($$(w, '.av-rec').length === 1 && !hay(w, '#btn-avisos .marca-punto'), 'y guarda los recientes');
    clic(w, '#btn-avisos');
    avs(w)[0].querySelector('[data-av=ir]').click(); await espera(200);
    ok(w.location.hash === '#/chat/1' && avs(w).length === 0, '«Ir» abre la sala y cierra el aviso');
    await hasta(() => hay(w, '#ch-texto'), 'chat abierto'); await espera(300);
    await manda({ tipo: 'respuesta' }); await manda({ tipo: 'respuesta', sala: 2, sala_nombre: 'Otra' });
    await hasta(() => avs(w).length === 1, 'no avisa de la sala abierta, sí de otra');
    ok(/Otra/.test(avs(w)[0].textContent), 'es el de la otra');
    await ir(w, 'docker');
    for (let i = 0; i < 6; i++) await manda({ tipo: 'error', texto: 'n' + i });
    await hasta(() => avs(w).length === 4 && /n5/.test(avs(w)[3].textContent), 'como mucho cuatro a la vez');
    await hasta(() => avs(w).length === 0, 'se van solos', 11000);

    console.log('Aprobaciones');
    const pide = (x) => api('POST', '/api/salas/2/mensajes', { texto: '!ssh ' + x });
    let r = await pide('nas-casa | Ver cuánto lleva encendido | uptime');
    ok(r.estado < 300, 'un agente pide permiso');
    const ap = () => avs(w).filter((x) => x.classList.contains('av-aprobacion'));
    await hasta(() => ap().length === 1, 'llega el aviso de aprobación', 8000);
    const a = ap()[0];
    ok(a && /nas-casa/.test(a.textContent) && /uptime/.test(a.querySelector('.ap-cmds').textContent) && /encendido/.test(a.textContent), 'con equipo, motivo y comandos');
    a.querySelector('[data-av=aprobar]').click(); await espera(150);
    ok(a.isConnected, 'un clic al instante de aparecer no aprueba');
    await espera(500); a.querySelector('[data-av=aprobar]').click();
    await hasta(() => !a.isConnected && /Aprobado/.test(toast(w)), 'se aprueba desde el aviso');
    const pend = async () => { const l = (await api('GET', '/api/aprobaciones')).datos; return (l.aprobaciones || l).filter((x) => x.estado === 'pendiente').length; };
    ok(await pend() === 0, 'y el servidor ya no la tiene pendiente');
    await espera(2500);
    await pide('nas-casa | Reiniciar | sudo reboot');
    await hasta(() => ap().length === 1, 'llega la peligrosa', 8000);
    ok(ap()[0].classList.contains('av-peligro') && !ap()[0].querySelector('[data-av=aprobar]') && /Ir al chat/.test(ap()[0].textContent), 'lo peligroso no se aprueba desde el aviso');
    await espera(3200);
    const id = ap()[0].dataset.avAprob;
    await api('POST', '/api/aprobaciones/' + id, { decision: 'rechazar' });
    await ir(w, 'inicio');
    await hasta(() => ap().length === 0, 'respondida en otro sitio, el aviso se va', 6000);

    console.log('Un solo canal por pestaña');
    const abiertos = () => w.__canales.filter((x) => x.readyState !== 2).map((x) => x.url).join(' ');
    const total = () => w.__canales.length;
    ok(w.__canales.every((x) => /^\/api\/eventos(\?sala=\d+)?$/.test(x.url)), 'solo se usa /api/eventos');
    ok(abiertos() === '/api/eventos', 'fuera del chat, sin sala');
    let n = total();
    await ir(w, 'docker'); await ir(w, 'chat');
    ok(total() === n && abiertos() === '/api/eventos', 'cambiar de página no lo reabre');
    await ir(w, 'chat/1'); await hasta(() => abiertos() === '/api/eventos?sala=1', 'al entrar en una sala, uno solo con ella');
    await ir(w, 'chat/2'); await hasta(() => abiertos() === '/api/eventos?sala=2', 'al pasar a otra, uno solo con la nueva');
    const msgs = () => $$(w, '#ch-msgs > [data-id]').length, antes = msgs();
    await api('POST', '/api/salas/2/mensajes', { texto: 'por el canal' });
    await hasta(() => msgs() > antes && /por el canal/.test(texto(w, '#ch-msgs')), 'los mensajes de la sala llegan por él');
    await espera(1500); $$(w, '.av [data-av=cerrar]').forEach((b) => b.click());
    const corta = () => { const c = w.__canales[w.__canales.length - 1]; c.ctl.abort(); };
    n = total(); corta();
    await hasta(() => total() === n + 1 && abiertos() === '/api/eventos?sala=2', 'tras un corte vuelve a conectar, uno solo', 4000);
    await espera(300);
    await manda({ tipo: 'respuesta', sala: 2 }); await manda({ tipo: 'respuesta', texto: 'tras el corte' });
    await espera(400);
    ok(avs(w).length === 1 && /tras el corte/.test(avs(w)[0].textContent), 'el aviso llega una vez, y ninguno de la sala abierta');
    const ids = $$(w, '#ch-msgs > [data-id]').map((x) => x.dataset.id);
    ok(new Set(ids).size === ids.length, 'sin mensajes repetidos');
    const s3 = (await api('POST', '/api/salas', { nombre: 'De paso', agentes: [] })).datos.id;
    if (s3) {
      await ir(w, 'chat/' + s3); await hasta(() => abiertos() === '/api/eventos?sala=' + s3, 'sala de paso');
      await api('DELETE', '/api/salas/' + s3);
      await hasta(() => /ya no está disponible/.test(toast(w)) && abiertos() === '/api/eventos', 'si borran la sala abierta lo dice y los avisos siguen', 6000);
    } else ok(false, 'no se pudo crear la sala de paso');

    console.log('Corte y salida');
    await ir(w, 'ajustes/avisos'); await hasta(() => hay(w, '[data-av-aj=activo]'), 'ajustes');
    marcar(w, '[data-av-aj=activo]', false); await espera(400);
    ok((await manda({ tipo: 'respuesta' })).datos.suscritos === 0, 'apagarlos cierra la conexión');
    await ir(w, 'chat/1'); await hasta(() => abiertos() === '/api/eventos?sala=1', 'sin avisos, la sala sigue en vivo');
    await ir(w, 'docker');
    ok(abiertos() === '', 'y al salir no queda ningún canal');
  } finally { p.kill(); }
}

Promise.allSettled([misApps(), sinDominio(), avisos()]).then((rs) => {
  for (const r of rs) if (r.status === 'rejected') { fallos++; console.log('  MAL  · excepción:', r.reason && r.reason.stack); }
  console.log(fallos ? `\n${fallos} de ${pasos} fallaron` : `\nTodo bien (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
});
