/* Prueba con jsdom del encargo 53: Nubes (conectar S3, OAuth y WebDAV, comprobar, ver en Archivos, cambiar, quitar),
   Copiar o migrar (avance, comprobación, diferencias, cancelar) y el destino nube en Respaldos.
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-nubes-dom.cjs */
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
const dlg = () => ventanas[ventanas.length - 1].document.querySelector(`${DLG} form`);
const tarjeta = (w, nombre) => $$(w, '[data-nu-nube]').find((x) => x.querySelector('h3').textContent === nombre);
const radio = (w, f, v) => { const r = f.querySelector(`[name=tipo][value=${v}]`); r.checked = true; r.dispatchEvent(new w.Event('change', { bubbles: true })); };
const poner = (f, k, v) => { f.elements[k].value = v; };

async function nubes() {
  const B = 'http://localhost:8971', p = await arrancarFalsa(8971, ['--listo', '--nubes']);
  try {
    const w = await abrir(B);
    await entrar(w, 'admin');
    ok(hay(w, 'nav.lado a[data-ruta="nubes"]'), 'Nubes en el menú');
    await ir(w, 'nubes');
    await hasta(() => $$(w, '[data-nu-nube]').length === 2, 'dos nubes');
    const drive = tarjeta(w, 'Mi Drive');
    ok(/Google Drive/.test(drive.textContent) && /En Archivos/.test(drive.textContent) && /Conectada/.test(drive.textContent) && /5\.0 GB usados de 15\.0 GB|usados de/.test(drive.textContent), 'Drive: tipo, en Archivos, conectada y espacio');
    ok(/Quitar de Archivos/.test(drive.querySelector('[data-nu=montaje]').textContent), 'Drive montada: «Quitar de Archivos»');
    ok(/mis-datos\/casa/.test(tarjeta(w, 'Backblaze').textContent), 'S3: bucket y carpeta');

    console.log('Conectar un S3');
    clic(w, '[data-nu=conectar]');
    await hasta(() => dlg(), 'diálogo «Conectar una nube»');
    let f = dlg();
    ok(f.elements.tipo && $(w, `${DLG} [name=tipo]:checked`).value === 'drive' && hay(w, `${DLG} [data-nu-oauth=drive]`), 'empieza con Drive y su conexión por enlace');
    radio(w, f, 's3');
    await hasta(() => f.elements.endpoint, 'S3: sus campos');
    ok(!hay(w, `${DLG} [data-nu-oauth]`) && f.elements.secret.type === 'password', 'sin enlace; la clave secreta oculta');
    poner(f, 'endpoint', 's3.eu.wasabisys.com'); poner(f, 'bucket', 'fotos-casa'); poner(f, 'mi_contrasena', 'prueba1234');
    enviar(w, f);
    await hasta(() => /Faltan la clave/.test(texto(w, `${DLG} .error`)), 'sin claves: lo pide');
    poner(f, 'access_key', 'AK'); poner(f, 'secret', 'mala'); poner(f, 'mi_contrasena', 'prueba1234');
    enviar(w, f);
    await hasta(() => /No se pudo conectar: AccessDenied/.test(texto(w, `${DLG} .error`)), 'claves que la nube rechaza: el error de la nube');
    poner(f, 'secret', 'buena'); poner(f, 'mi_contrasena', 'otra');
    enviar(w, f);
    await hasta(() => /no es correcta/.test(texto(w, `${DLG} .error`)), 'contraseña mala');
    poner(f, 'mi_contrasena', 'prueba1234');
    enviar(w, f);
    await hasta(() => !dlg() && tarjeta(w, 'S3'), 'conectada; sin nombre, se llama como el tipo');
    ok(w.document.activeElement === tarjeta(w, 'S3').querySelector('[data-nu=montaje]'), 'el foco va a «Ver en Archivos»');

    console.log('Conectar un Drive (OAuth)');
    clic(w, '[data-nu=conectar]');
    await hasta(() => dlg(), 'diálogo');
    f = dlg();
    poner(f, 'nombre', 'Drive de Ana'); poner(f, 'mi_contrasena', 'prueba1234');
    enviar(w, f);
    await hasta(() => /Primero conecta tu cuenta/.test(texto(w, `${DLG} .error`)), 'sin conectar la cuenta: lo pide');
    clic(w, `${DLG} [data-nu-o=empezar]`);
    await hasta(() => $(w, `${DLG} .nu-o-enlace a`), 'el enlace para entrar');
    const a = $(w, `${DLG} .nu-o-enlace a`);
    ok(a.href.startsWith('https://cuentas.ejemplo/drive/oauth') && a.target === '_blank' && /noopener/.test(a.rel), 'enlace a la cuenta, en otra pestaña');
    poner(f, 'direccion', 'https://otra.cosa/?code=x');
    clic(w, `${DLG} [data-nu-o=terminar]`);
    await hasta(() => /empieza por http:\/\/localhost:53682\/ o http:\/\/127\.0\.0\.1:53682/.test(texto(w, `${DLG} .error`)), 'dirección que no es: lo explica');
    poner(f, 'direccion', 'http://127.0.0.1:53682/?state=x&code=malo');
    clic(w, `${DLG} [data-nu-o=terminar]`);
    await hasta(() => /no dio permiso/.test(texto(w, `${DLG} .error`)), 'la cuenta no dio permiso');
    ok(hay(w, `${DLG} details.nu-cliente`) && !$(w, `${DLG} details.nu-cliente`).open && f.elements.cliente_secreto.type === 'password', 'Drive: «Usar mi propio ID de cliente», plegado y con el secreto oculto');
    poner(f, 'cliente_id', 'mi-id-sin-dominio');
    clic(w, `${DLG} [data-nu-o=empezar]`);
    await hasta(() => /termina en \.apps\.googleusercontent\.com/.test(texto(w, `${DLG} .error`)), 'ID de cliente mal escrito: lo explica');
    poner(f, 'cliente_id', '123456-abc.apps.googleusercontent.com');
    clic(w, `${DLG} [data-nu-o=empezar]`);
    await hasta(() => /Falta el secreto/.test(texto(w, `${DLG} .error`)), 'sin el secreto: lo pide');
    poner(f, 'cliente_secreto', 'GOCSPX-secreto-de-prueba');
    clic(w, `${DLG} [data-nu-o=empezar]`);
    await hasta(() => $(w, `${DLG} .nu-o-enlace a`), 'empezar otra vez');
    ok(/client_id=123456-abc\.apps\.googleusercontent\.com/.test($(w, `${DLG} .nu-o-enlace a`).href), 'el enlace usa el ID de cliente propio');
    poner(f, 'direccion', 'http://127.0.0.1:53682/?state=x&code=bueno');
    clic(w, `${DLG} [data-nu-o=terminar]`);
    await hasta(() => !$(w, `${DLG} .nu-o-listo`).hidden, '«Cuenta conectada»');
    ok(w.document.activeElement === f.elements.mi_contrasena, 'el foco pasa a la contraseña');
    poner(f, 'mi_contrasena', 'prueba1234');
    enviar(w, f);
    await hasta(() => !dlg() && tarjeta(w, 'Drive de Ana'), 'Drive conectada');
    clic(w, '[data-nu=conectar]');
    await hasta(() => dlg(), 'diálogo');
    radio(w, dlg(), 'webdav');
    await hasta(() => dlg().elements.url, 'WebDAV: sus campos');
    ok(dlg().elements.proveedor.options.length === 4 && dlg().elements.contrasena.type === 'password', 'WebDAV: proveedor y contraseña oculta');
    clic(w, `${DLG} [data-bk-dlg=cerrar]`);
    await hasta(() => !dlg(), 'cerrar el diálogo');

    console.log('Comprobar, ver en Archivos, cambiar y quitar');
    tarjeta(w, 'Backblaze').querySelector('[data-nu=comprobar]').click();
    await hasta(() => /responde bien/.test(texto(w, '#aviso')), 'comprobar');
    tarjeta(w, 'Backblaze').querySelector('[data-nu=montaje]').click();
    await hasta(() => /En Archivos/.test(tarjeta(w, 'Backblaze').textContent) && /ya está en Archivos/.test(texto(w, '#aviso')), 'ver en Archivos');
    ok(w.document.activeElement === tarjeta(w, 'Backblaze').querySelector('[data-nu=montaje]'), 'el foco se queda en el botón');
    tarjeta(w, 'Backblaze').querySelector('[data-nu=cambiar]').click();
    await hasta(() => dlg() && dlg().elements.bucket, 'cambiar: el diálogo con sus datos');
    f = dlg();
    ok(f.elements.bucket.value === 'mis-datos' && /Se conserva/.test(f.elements.secret.placeholder) && !f.elements.tipo, 'cambiar: datos puestos, claves que se conservan, sin elegir tipo');
    poner(f, 'nombre', 'B2 de casa'); poner(f, 'mi_contrasena', 'prueba1234');
    enviar(w, f);
    await hasta(() => !dlg() && tarjeta(w, 'B2 de casa'), 'nombre cambiado');
    tarjeta(w, 'S3').querySelector('[data-nu=quitar]').click();
    await hasta(() => dlg(), 'quitar: pide la contraseña');
    ok(/siguen en la nube/.test(texto(w, DLG)), 'quitar: dice que los archivos siguen allí');
    poner(dlg(), 'mi_contrasena', 'prueba1234');
    enviar(w, dlg());
    await hasta(() => !tarjeta(w, 'S3') && $$(w, '[data-nu-nube]').length === 3, 'quitada');

    console.log('Archivos: las nubes montadas');
    await ir(w, 'archivos');
    await hasta(() => $$(w, '.fuentes [data-ar-fuente^="nube:"]').length === 2, 'Archivos: dos nubes montadas');
    ok(/Nubes/.test(texto(w, '.fuentes')) && hay(w, '.fuentes a.fuente-mas[href="#/nubes"]'), 'grupo «Nubes» y «Conectar una nube»');
    ok(hay(w, '.fuentes [data-ar-fuente^="nube:"] use[href="#i-nube"]'), 'con el icono de nube');

    console.log('Copiar o migrar');
    await ir(w, 'nubes/copias');
    await hasta(() => hay(w, '#nu-copiar'), 'formulario de copia');
    ok($(w, '#nu-t-copias').getAttribute('aria-selected') === 'true', 'la pestaña «Copiar o migrar»');
    f = $(w, '#nu-copiar');
    const grupos = [...f.elements.origen_fuente.querySelectorAll('optgroup')].map((g) => g.label);
    ok(grupos.includes('Discos') && grupos.includes('Nubes') && [...f.elements.origen_fuente.options].some((o) => o.value.startsWith('nube:')), 'orígenes: discos, carpetas y todas las nubes');
    ok(/Aún no hay copias/.test(texto(w, '#nu-copias')), 'sin copias');
    f.elements.origen_fuente.value = 'disco:datos'; poner(f, 'origen_ruta', '/Fotos');
    f.elements.destino_fuente.value = 'disco:datos'; poner(f, 'destino_ruta', '/Fotos/Viaje');
    enviar(w, f);
    await hasta(() => /dentro del origen/.test(texto(w, '#nu-copiar .error')), 'destino dentro del origen: error');
    const nube = [...f.elements.destino_fuente.options].find((o) => o.value.startsWith('nube:')).value;
    f.elements.destino_fuente.value = nube; poner(f, 'destino_ruta', '/'); poner(f, 'subcarpeta', 'Fotos');
    enviar(w, f);
    await hasta(() => $$(w, '[data-nu-copia]').length === 1, 'copia en marcha');
    const cp = () => $(w, '[data-nu-copia]');
    ok(/datos\/Fotos/.test(cp().textContent) && /Fotos/.test(cp().textContent) && hay(w, '[data-nu-copia] [role=progressbar]'), 'origen → destino y barra de avance');
    await hasta(() => /Comprobado: todo llegó/.test(cp().textContent), 'termina y se comprueba', 8000);
    ok(/Bien/.test(cp().querySelector('.chip').textContent) && hay(w, '[data-nu-copia] [data-nu=quitar-copia]'), '«Bien» y «Quitar del historial»');
    w.__confirmar = false;
    poner(f, 'origen_ruta', '/Fotos/diferencias'); f.elements.modo.value = 'migrar';
    $(w, '#nu-copiar [name=modo][value=migrar]').checked = true;
    enviar(w, f);
    await espera(300);
    ok($$(w, '[data-nu-copia]').length === 1, 'migrar pide confirmar; sin confirmar no empieza');
    w.__confirmar = true;
    enviar(w, f);
    await hasta(() => $$(w, '[data-nu-copia]').length === 2, 'migración en marcha');
    await hasta(() => /Con diferencias/.test(cp().textContent), 'con diferencias', 8000);
    const dif = cp().querySelector('.nu-dif');
    ok(dif && /2 diferencias/.test(dif.querySelector('summary').textContent) && /Distinto: a\.jpg/.test(dif.textContent), 'las diferencias, en una lista plegable');
    $(w, '#nu-copiar [name=modo][value=copiar]').checked = true;
    poner(f, 'origen_ruta', '/Fotos/lenta');
    enviar(w, f);
    await hasta(() => $$(w, '[data-nu-copia]').length === 3 && hay(w, '[data-nu=cancelar-copia]'), 'una copia lenta, con «Cancelar»');
    w.__confirmar = true;
    clic(w, '[data-nu=cancelar-copia]');
    await hasta(() => /Cancelada/.test(cp().textContent), 'cancelada');
    clic(w, '[data-nu-copia] [data-nu=quitar-copia]');
    await hasta(() => $$(w, '[data-nu-copia]').length === 2, 'quitada del historial');

    console.log('Respaldos: destino nube');
    await ir(w, 'respaldos/nueva');
    await hasta(() => hay(w, '.bk-asis [name=dtipo][value=nube]'), 'el asistente ofrece «Una nube conectada»');
    ok($$(w, '.bk-asis [name=nube] option').length === 3 && /Drive de Ana/.test(texto(w, '.bk-asis [name=nube]')), 'con las nubes conectadas');
  } finally { p.kill(); }
}

async function sinRclone() {
  const B = 'http://localhost:8972';
  const pulsar = async (w, clave) => {
    clic(w, '[data-inst=rclone] [data-inst-b=abrir]');
    $(w, '[data-inst=rclone] [name=mi_contrasena]').value = clave;
    $(w, '[data-inst=rclone] form').dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
  };
  const p = await arrancarFalsa(8972, ['--listo', '--sin-rclone']);
  try {
    const w = await abrir(B);
    await entrar(w, 'admin');
    await ir(w, 'nubes');
    await hasta(() => /Falta rclone/.test(texto(w, '#nu-cuerpo')) && hay(w, '[data-inst=rclone]'), 'sin rclone: lo dice, con el botón común');
    ok(!/terminal|sudo /.test(texto(w, '#nu-cuerpo')), 'cero terminal: sin órdenes');
    await ir(w, 'nubes/copias');
    await hasta(() => /Falta rclone/.test(texto(w, '#nu-cuerpo')) && hay(w, '[data-inst=rclone]'), 'copiar sin rclone: lo mismo');
    await pulsar(w, 'prueba1234');
    await hasta(() => /Instalando/.test(texto(w, '#nu-cuerpo')), 'pide la contraseña e instala');
    await hasta(() => hay(w, '#nu-copiar'), 'al terminar aparece el formulario de copia', 12000);
    await ir(w, 'nubes');
    await hasta(() => hay(w, '[data-nu=conectar]'), 'y en Nubes, «Conectar una nube»');
    clic(w, '[data-nu=conectar]');
    ok(!/rclone authorize/.test(w.document.body.textContent) && !hay(w, '[name=token]'), 'sin la opción de pegar un token');
  } finally { p.kill(); }
}

(async () => {
  try { await nubes(); await sinRclone(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
