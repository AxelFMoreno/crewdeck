/* Prueba con jsdom de la fase 6 (V1 y V2): Máquinas virtuales (requisitos, lista, órdenes, estado en vivo y arranque; crear, ISO, ajustes y borrar).
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-vms-dom.cjs */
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
const simular = async (base, b) => (await fetch(base + '/api/_prueba/vms', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(b) })).json();
const ID = (n) => `0c6f1f2a-7d1b-4c55-9a01-00000000000${n}`;
const t = (n, z = '') => `[data-mv="${ID(n)}"]${z ? ` [data-z=${z}]` : ''}`;
const b = (n, a) => `${t(n)} [data-bk=${a}]`;
const botones = (w, n) => $$(w, t(n, 'botones') + ' button').map((x) => x.dataset.bk).join();
const DLG = '.bk-capa';

async function lista() {
  const B = 'http://localhost:8966', p = await arrancarFalsa(8966, ['--listo', '--usuarios', '--vms']);
  try {
    const w = await abrir(B); await entrar(w, 'admin');
    ok(hay(w, 'a[href="#/vms"]'), 'el menú tiene Máquinas virtuales');
    await ir(w, 'vms'); await hasta(() => $$(w, '[data-mv]').length === 4, 'salen las cuatro máquinas');
    ok(/3 de 4 encendidas/.test(w.document.body.textContent), 'cuenta las encendidas');
    ok(!hay(w, '.mv-req') && /RAM libre/.test(texto(w, '.mv-equipo')) && /8 núcleos/.test(texto(w, '.mv-equipo')), 'lo que queda libre en el equipo, sin la tarjeta de requisitos');
    ok(/Encendida/.test(texto(w, t(1, 'cab'))) && /192\.168\.0\.61/.test(texto(w, t(1, 'datos'))) && /Tu red de casa/.test(texto(w, t(1, 'datos'))), 'estado, IP y red');
    ok(/3 instantáneas/.test(texto(w, t(2, 'datos'))) && /Claude A/.test(texto(w, t(2, 'datos'))), 'instantáneas y agentes que la usan');
    ok(/Windows/.test(texto(w, t(3, 'cab'))) && /Discos/.test(texto(w, t(3, 'datos'))) && /120/.test(texto(w, t(3, 'datos'))), 'suma los dos discos');
    ok(botones(w, 1) === 'pantalla,apagar,reiniciar,pausar,forzar' && botones(w, 2) === 'encender,instantaneas,ajustes' && botones(w, 3) === 'pantalla,seguir,forzar', 'cada estado con sus botones');
    ok(/Creada fuera/.test(texto(w, t(4, 'cab'))) && !botones(w, 4) && !hay(w, b(4, 'arranque')) && /solo se mira/.test(texto(w, t(4, 'nota'))), 'la creada fuera solo se mira');

    console.log('Órdenes');
    w.__avisos = []; new w.MutationObserver(() => w.__avisos.push(texto(w, '#aviso'))).observe($(w, '#aviso'), { childList: true, characterData: true, subtree: true });
    $(w, b(2, 'encender')).focus(); clic(w, b(2, 'encender'));
    ok(/Encendiendo/.test(texto(w, t(2, 'botones'))) && botones(w, 2) === 'espera', 'mientras tanto, «Encendiendo…» y ningún otro botón');
    await hasta(() => /Encendida/.test(texto(w, t(2, 'cab'))), 'se enciende sola en la pantalla');
    await hasta(() => w.__avisos.some((x) => /«Pruebas», encendida/.test(x)), 'y avisa (lista)'); if (!w.__avisos.some((x) => /«Pruebas», encendida/.test(x))) console.log('    avisos:', JSON.stringify(w.__avisos));
    await hasta(() => /192\.168\.100\.77/.test(texto(w, t(2, 'datos'))), 'la IP sale después, sin recargar', 9000);
    clic(w, b(2, 'pausar')); await hasta(() => /Pausada/.test(texto(w, t(2, 'cab'))) && botones(w, 2) === 'pantalla,seguir,forzar', 'pausar');
    clic(w, b(2, 'seguir')); await hasta(() => /Encendida/.test(texto(w, t(2, 'cab'))) && botones(w, 2).startsWith('pantalla,apagar'), 'seguir');
    clic(w, b(2, 'reiniciar')); await hasta(() => /Reiniciando «Pruebas»/.test(texto(w, '#aviso')), 'reiniciar');
    await hasta(() => botones(w, 2).startsWith('pantalla,apagar'), 'y recupera sus botones');
    clic(w, b(2, 'apagar')); await hasta(() => /Apagando/.test(texto(w, t(2, 'cab'))) && botones(w, 2) === 'forzar', 'al apagar, «Apagando» y la opción de forzar');
    await hasta(() => /Apagada/.test(texto(w, t(2, 'cab'))), 'hasta que se apaga');
    ok(/«Pruebas», apagada/.test(texto(w, '#aviso')) && !/100\.77/.test(texto(w, t(2, 'datos'))), 'avisa y quita la IP');

    console.log('Forzar');
    clic(w, b(3, 'seguir')); await hasta(() => botones(w, 3).startsWith('pantalla,apagar'), 'Windows en marcha');
    clic(w, b(3, 'apagar')); await hasta(() => /Apagando/.test(texto(w, t(3, 'cab'))), 'se le pide apagarse');
    await espera(1500);
    ok(/Apagando/.test(texto(w, t(3, 'cab'))) && /forzar/.test(texto(w, t(3, 'nota'))), 'si no hace caso, sigue «Apagando» y explica qué hacer');
    clic(w, b(3, 'forzar'));
    ok(/se pierde/.test(texto(w, DLG)) && w.document.activeElement.dataset.bkDlg === 'cerrar', 'forzar avisa de lo que se pierde, con el foco en Cancelar');
    clic(w, DLG + ' .acciones [data-bk-dlg]');
    ok(!hay(w, DLG) && /Apagando/.test(texto(w, t(3, 'cab'))), 'cancelar no hace nada');
    clic(w, b(3, 'forzar')); enviar(w, $(w, DLG + ' form'));
    await hasta(() => /Apagada/.test(texto(w, t(3, 'cab'))) && botones(w, 3) === 'encender,instantaneas,ajustes', 'forzada, queda apagada');

    console.log('En vivo y fallos');
    await simular(B, { estado: [ID(1), 'error'] });
    await hasta(() => /Con error/.test(texto(w, t(1, 'cab'))) && botones(w, 1) === 'encender,forzar', 'un cambio de fuera se ve al momento');
    await simular(B, { estado: [ID(1), 'encendida'] }); await hasta(() => /Encendida/.test(texto(w, t(1, 'cab'))), 'y el siguiente');
    await simular(B, { fallar: 'No hay RAM libre: hacen falta 4 GB' });
    clic(w, b(2, 'encender'));
    await hasta(() => /No hay RAM libre/.test(texto(w, '#aviso')) && $(w, '#aviso').className.includes('mal') && botones(w, 2) === 'encender,instantaneas,ajustes', 'si no cabe, dice por qué y vuelve el botón');

    console.log('Arranque automático');
    const marcar = (n, v) => { const e = $(w, b(n, 'arranque')); e.checked = v; e.dispatchEvent(new w.Event('change', { bubbles: true })); };
    const api = await apiComo(B, 'admin'), vale = async (n) => (await api('GET', '/api/vms')).datos.vms[n - 1].al_arrancar;
    ok($(w, b(1, 'arranque')).checked && !$(w, b(2, 'arranque')).checked, 'cada interruptor con lo suyo');
    marcar(2, true); await hasta(() => /se encenderá con el servidor/.test(texto(w, '#aviso')), 'se activa');
    ok(await vale(2) === true, 'y llegó al servidor');
    await simular(B, { fallar: 'No se pudo guardar' }); marcar(2, false);
    await hasta(() => /No se pudo guardar/.test(texto(w, '#aviso')) && $(w, b(2, 'arranque')).checked && !$(w, b(2, 'arranque')).disabled, 'si falla, el interruptor vuelve a lo que vale');

    console.log('Canal');
    await api('PUT', '/api/yo/avisos', { activo: false });
    const w2 = await abrir(B); await entrar(w2, 'admin'); await espera(300);
    const antes = (await simular(B, {})).oyen;
    await ir(w2, 'vms'); await hasta(() => $$(w2, '[data-mv]').length === 4, 'con los avisos apagados la página funciona');
    ok((await simular(B, {})).oyen === antes + 1, 'y abre el canal solo para esto');
    await simular(B, { estado: [ID(1), 'pausada'] }); await hasta(() => /Pausada/.test(texto(w2, t(1, 'cab'))), 'los cambios llegan igual');
    await ir(w2, 'inicio'); await espera(300);
    ok((await simular(B, {})).oyen === antes, 'al salir lo cierra');
    w.close(); await ir(w2, 'vms'); await espera(800);
    const v = (await simular(B, {})).vistas; await espera(5000);
    ok(v > 0 && (await simular(B, {})).vistas === v, 'quieta, no pide la lista cada pocos segundos');

    const l = await abrir(B); await entrar(l, 'lucia'); await ir(l, 'vms'); await espera(300);
    ok(!hay(l, 'a[href="#/vms"]') && !hay(l, '[data-mv]'), 'quien no administra no las ve');
    ok((await (await apiComo(B, 'lucia'))('POST', `/api/vms/${ID(1)}/apagar`)).estado === 403, 'ni puede mandarles nada');
  } finally { p.kill(); }
}
async function preparar() {
  const B = 'http://localhost:8967', p = await arrancarFalsa(8967, ['--listo', '--usuarios']);
  try {
    const w = await abrir(B); await entrar(w, 'admin'); await ir(w, 'vms');
    await hasta(() => hay(w, '.mv-req [data-inst=vms] button') && !/sudo|terminal/i.test(texto(w, '.mv-req')), 'sin motor, un botón para instalarlo');
    ok($$(w, '.mv-req li').length === 2 && $$(w, '.mv-req li.bien').length === 1 && !hay(w, '.mv-equipo'), 'la virtualización sí está; falta un paso');
    clic(w, '[data-bk=comprobar]'); await hasta(() => /Todavía falta/.test(texto(w, '#aviso')), 'comprobar sin instalarlo lo dice');
    await simular(B, { motor: true });
    clic(w, '[data-bk=comprobar]'); await hasta(() => /Aún no hay máquinas/.test(texto(w, '#mv')) && !hay(w, '.mv-req'), 'instalado, pasa a la lista vacía');
    await hasta(() => /Todo listo/.test(texto(w, '#aviso')) && hay(w, '.mv-equipo'), 'y avisa (preparar)'); if (!/Todo listo/.test(texto(w, '#aviso'))) console.log('    aviso:', texto(w, '#aviso'), hay(w, '.mv-equipo'));
  } finally { p.kill(); }
}
async function sinVirt() {
  const B = 'http://localhost:8968', p = await arrancarFalsa(8968, ['--listo', '--usuarios', '--vms-sin-virt']);
  try {
    const w = await abrir(B); await entrar(w, 'admin'); await ir(w, 'vms');
    await hasta(() => /BIOS/.test(texto(w, '.mv-req')) && /VT-x/.test(texto(w, '.mv-req')), 'sin virtualización explica cómo activarla');
    ok(!hay(w, '.mv-req li.bien'), 'ningún paso sale hecho');
  } finally { p.kill(); }
}
async function raros() {
  const B = 'http://localhost:8969', p = await arrancarFalsa(8969, ['--listo', '--usuarios', '--vms']);
  try {
    const w = await abrir(B), de = w.fetch; let modo = 'fallo';
    w.fetch = async (u, o) => {
      if (String(u) !== '/api/vms' || modo === '') return de(u, o);
      if (modo === 'fallo') return new Response(JSON.stringify({ error: 'El ayudante no responde' }), { status: 502, headers: { 'Content-Type': 'application/json' } });
      const d = await (await de(u, o)).json(); d.vms[0].nombre = '<img src=x onerror=alert(1)>'; d.vms[0].agentes = ['<b>x</b>']; d.vms[1].estado = 'rara';
      return new Response(JSON.stringify(d), { headers: { 'Content-Type': 'application/json' } });
    };
    await entrar(w, 'admin'); await ir(w, 'vms');
    await hasta(() => /ayudante no responde/.test(texto(w, '#mv')) && hay(w, '#mv [data-bk=reintentar]'), 'si la lista falla, lo dice y deja reintentar');
    modo = 'raros'; clic(w, '#mv [data-bk=reintentar]');
    await hasta(() => $$(w, '[data-mv]').length === 4, 'y al reintentar sale');
    ok(!hay(w, '#mv img') && /<img src=x/.test(texto(w, t(1, 'cab'))) && /<b>x<\/b>/.test(texto(w, t(1, 'datos'))), 'los nombres raros salen como texto');
    ok(/rara/.test(texto(w, t(2, 'cab'))) && !botones(w, 2), 'un estado desconocido se enseña sin botones');
  } finally { p.kill(); }
}
async function crear() {
  const B = 'http://localhost:8992', p = await arrancarFalsa(8992, ['--listo', '--usuarios', '--vms']);
  try {
    const w = await abrir(B); await entrar(w, 'admin'); await ir(w, 'vms');
    await hasta(() => $$(w, '[data-mv]').length === 4 && hay(w, '#mv [data-bk=nueva]') && hay(w, '#mv [data-bk=isos]'), 'V2: barra con «Nueva máquina» e «Imágenes ISO»');
    ok(!hay(w, b(1, 'ajustes')) && !hay(w, b(4, 'ajustes')), 'sin «Ajustes» en una encendida ni en la creada fuera');
    console.log('Nueva máquina');
    clic(w, '#mv [data-bk=nueva]');
    await hasta(() => hay(w, `${DLG} form [name=nombre]`), 'se abre el asistente');
    const f = () => $(w, `${DLG} form`);
    ok(w.document.activeElement === f().elements.nombre && f().elements.iso.value === 'ubuntu-24.04.3-live-server-amd64.iso', 'foco en el nombre y el ISO que hay, ya elegido');
    ok(f().elements.cpu.max === '8' && f().elements.cpu.value === '2' && f().elements.disco.value === '20', 'límites y valores de partida');
    ok(f().elements.red.value === 'nat' && /Desde tu casa no se llega/.test(texto(w, `${DLG} [data-z=red-nota]`)), 'red: «solo salida a internet» por defecto, con su explicación');
    f().elements.red.value = 'casa'; f().elements.red.dispatchEvent(new w.Event('change'));
    ok(/Solo si el servidor está conectado por cable/.test(texto(w, `${DLG} [data-z=red-nota]`)), 'red «casa»: avisa que necesita cable');
    f().elements.red.value = 'nat'; f().elements.red.dispatchEvent(new w.Event('change'));
    ok($(w, `${DLG} [data-z=win-nota]`).hidden, 'la nota de Windows no sale con Linux');
    f().elements.sistema.value = 'windows'; f().elements.sistema.dispatchEvent(new w.Event('change'));
    ok(!$(w, `${DLG} [data-z=win-nota]`).hidden && /TPM/.test(texto(w, `${DLG} [data-z=win-nota]`)), 'Windows: explica UEFI, TPM y los controladores');
    ok(f().elements.ram.value === '4' && f().elements.disco.value === '64' && f().elements.cpu.value === '2', 'Windows: sube a los mínimos (2 CPU, 4 GB, 64 GB)');
    f().elements.sistema.value = 'linux'; f().elements.sistema.dispatchEvent(new w.Event('change'));
    escribir(w, `${DLG} [name=ram]`, '2'); escribir(w, `${DLG} [name=disco]`, '20');
    enviar(w, f()); ok(/Ponle un nombre/.test(texto(w, `${DLG} .error`)), 'sin nombre, lo pide');
    escribir(w, `${DLG} [name=nombre]`, 'Nueva'); escribir(w, `${DLG} [name=cpu]`, '99'); enviar(w, f());
    await hasta(() => /^CPU/.test(texto(w, `${DLG} .error`)) && w.document.activeElement === f().elements.cpu, 'CPU de más: lo dice el servidor y enfoca el campo');
    escribir(w, `${DLG} [name=cpu]`, '2'); escribir(w, `${DLG} [name=ram]`, '1.5'); enviar(w, f());
    await hasta(() => !hay(w, DLG) && $$(w, '[data-mv]').length === 5, 'creada: se cierra y sale en la lista');
    const nueva = () => $$(w, '[data-mv]').find((x) => /Nueva/.test(x.textContent));
    ok(/Enciéndela para instalar/.test(texto(w, '#aviso')) && /1,5 GB|1\.5 GB/.test(nueva().textContent), 'avisa, con la RAM elegida');
    ok(w.document.activeElement && w.document.activeElement.dataset.bk === 'encender' && nueva().contains(w.document.activeElement), 'el foco queda en «Encender» de la nueva');
    clic(w, '#mv [data-bk=nueva]'); await hasta(() => hay(w, `${DLG} form [name=nombre]`), 'otra vez');
    escribir(w, `${DLG} [name=nombre]`, 'Nueva'); enviar(w, f());
    await hasta(() => /Ya hay una máquina/.test(texto(w, `${DLG} .error`)), 'nombre repetido: lo dice');
    clic(w, `${DLG} [data-bk-dlg=cerrar]`);

    console.log('Imágenes ISO');
    clic(w, '#mv [data-bk=isos]');
    await hasta(() => /ubuntu-24\.04\.3/.test(texto(w, `${DLG} [data-z=isos]`)) && /Alpine/.test(texto(w, `${DLG} [data-z=isos]`)), 'lista lo que hay y lo que se puede descargar');
    ok($(w, `${DLG} [data-mv-bajar=ubuntu-server]`).disabled, 'lo ya descargado no se vuelve a bajar');
    clic(w, `${DLG} [data-mv-bajar=alpine]`);
    await hasta(() => hay(w, `${DLG} progress[aria-label*=Alpine]`) && /%/.test(texto(w, `${DLG} [data-z=isos]`)), 'se ve el progreso de la descarga');
    await hasta(() => /alpine-virt-3\.25\.1-x86_64\.iso/.test(texto(w, `${DLG} [data-z=isos] ul`)) && $(w, `${DLG} [data-mv-bajar=alpine]`).disabled, 'al terminar, queda en el servidor', 8000);
    enviar(w, $(w, `${DLG} form`)); ok(/Elige un archivo/.test(texto(w, `${DLG} form .error`)), 'subir sin archivo: lo pide');
    const borrarIso = async (n) => { const s = `${DLG} [data-mv-iso-borrar="${n}"]`; clic(w, s); ok(/Toca otra vez/.test(texto(w, s)), `borrar ${n}: pide confirmar en el botón`); clic(w, s); };
    await borrarIso('ubuntu-24.04.3-live-server-amd64.iso');
    await hasta(() => /usa ese ISO/.test(texto(w, '#aviso')), 'en uso por «Nueva»: no se borra y lo dice');
    await borrarIso('alpine-virt-3.25.1-x86_64.iso');
    await hasta(() => !/alpine-virt/.test(texto(w, `${DLG} [data-z=isos] ul`)) && /borrado/.test(texto(w, '#aviso')), 'el libre se borra');
    clic(w, `${DLG} [data-bk-dlg=cerrar]`);

    console.log('Ajustes y borrar');
    clic(w, `[data-mv="${nueva().dataset.mv}"] [data-bk=ajustes]`);
    await hasta(() => hay(w, `${DLG} form [name=disco]`), 'se abren los ajustes');
    ok(f().elements.nombre.value === 'Nueva' && f().elements.cpu.value === '2' && f().elements.ram.value === '1.5' && f().elements.disco.value === '20' && f().elements.iso.value === '-', 'con los valores actuales');
    escribir(w, `${DLG} [name=disco]`, '10'); enviar(w, f()); ok(/solo se puede agrandar/.test(texto(w, `${DLG} .error`)), 'achicar el disco: no');
    ok(f().elements.red.value === 'nat', 'la red actual, en Ajustes');
    escribir(w, `${DLG} [name=disco]`, '30'); escribir(w, `${DLG} [name=cpu]`, '4'); f().elements.iso.value = ''; f().elements.red.value = 'casa'; enviar(w, f());
    await hasta(() => !hay(w, DLG) && /Cambios guardados/.test(texto(w, '#aviso')), 'guardado');
    await hasta(() => /4 CPU/.test(nueva().textContent) && /30 GB/.test(nueva().textContent) && /Tu red de casa/.test(nueva().textContent), 'la tarjeta lo refleja (también la red de casa)');
    clic(w, `[data-mv="${nueva().dataset.mv}"] [data-bk=ajustes]`); await hasta(() => hay(w, `${DLG} [data-mv-borrar]`), 'ajustes otra vez');
    enviar(w, f()); await hasta(() => /nada que cambiar/.test(texto(w, '#aviso')) && !hay(w, DLG), 'sin cambios, no pide nada al servidor');
    clic(w, `[data-mv="${nueva().dataset.mv}"] [data-bk=ajustes]`); await hasta(() => hay(w, `${DLG} [data-mv-borrar]`), 'y otra');
    clic(w, `${DLG} [data-mv-borrar]`); await hasta(() => hay(w, `${DLG} [name=mi_contrasena]`), 'borrar pide nombre y contraseña');
    escribir(w, `${DLG} [name=nombre]`, 'otra'); escribir(w, `${DLG} [name=mi_contrasena]`, 'prueba1234'); enviar(w, f());
    ok(/tal cual/.test(texto(w, `${DLG} .error`)), 'sin el nombre exacto, no');
    escribir(w, `${DLG} [name=nombre]`, 'Nueva'); escribir(w, `${DLG} [name=mi_contrasena]`, 'mala'); enviar(w, f());
    await hasta(() => /contraseña/.test(texto(w, `${DLG} .error`)) && f().elements.mi_contrasena.value === '', 'contraseña mala: la limpia');
    escribir(w, `${DLG} [name=mi_contrasena]`, 'prueba1234'); enviar(w, f());
    await hasta(() => !hay(w, DLG) && $$(w, '[data-mv]').length === 4 && /borrada/.test(texto(w, '#aviso')), 'borrada');
    ok(w.document.activeElement && w.document.activeElement.dataset.bk === 'nueva', 'el foco vuelve a «Nueva máquina»');
  } finally { p.kill(); }
}
async function instantaneas() {
  const B = 'http://localhost:8994', p = await arrancarFalsa(8994, ['--listo', '--usuarios', '--vms']);
  try {
    const w = await abrir(B); await entrar(w, 'admin'); await ir(w, 'vms');
    await hasta(() => hay(w, b(2, 'instantaneas')), 'V4: «Instantáneas» en la apagada');
    ok(!hay(w, b(1, 'instantaneas')) && !hay(w, b(4, 'instantaneas')), 'ni en la encendida ni en la de fuera');
    const f = () => $(w, `${DLG} form`);
    clic(w, b(2, 'instantaneas'));
    await hasta(() => /Todavía no tiene ninguna/.test(texto(w, `${DLG} [data-z=lista]`)), 'sin instantáneas todavía');
    ok(w.document.activeElement === f().elements.nombre, 'foco en el nombre de la nueva');
    enviar(w, f()); ok(/Ponle un nombre/.test(texto(w, `${DLG} .error`)), 'sin nombre, lo pide');
    escribir(w, `${DLG} [name=nombre]`, "a'b"); enviar(w, f());
    await hasta(() => /no válido/.test(texto(w, `${DLG} .error`)), 'nombre raro: lo dice el servidor');
    for (const n of ['Limpia', 'Con Docker']) {
      escribir(w, `${DLG} [name=nombre]`, n); enviar(w, f());
      await hasta(() => new RegExp(n).test(texto(w, `${DLG} [data-z=lista]`)) && f().elements.nombre.value === '', `guardar «${n}»`);
    }
    ok(/Con Docker.*Punto actual/.test(texto(w, `${DLG} [data-z=lista] li`)), 'la más nueva arriba, marcada como la actual');
    const id1 = $$(w, `${DLG} [data-mv-volver-a]`)[1].dataset.mvVolverA;
    clic(w, `${DLG} [data-mv-volver-a="${id1}"]`);
    await hasta(() => hay(w, `${DLG} [name=mi_contrasena]`) && /Lo que cambió después se pierde/.test(texto(w, DLG)), 'volver avisa de lo que se pierde y pide contraseña');
    ok(f().elements.antes.checked, 'y ofrece guardar antes el estado de ahora');
    escribir(w, `${DLG} [name=mi_contrasena]`, 'mala'); enviar(w, f());
    await hasta(() => /contraseña/.test(texto(w, `${DLG} .error`)) && f().elements.mi_contrasena.value === '', 'contraseña mala: la limpia');
    ok(!f().elements.antes.checked, 'la de antes ya se guardó: no se repite al reintentar');
    escribir(w, `${DLG} [name=mi_contrasena]`, 'prueba1234'); enviar(w, f());
    await hasta(() => !hay(w, DLG) && /volvió a «Limpia»/.test(texto(w, '#aviso')), 'vuelve');
    await hasta(() => /3 instantáneas|6 instantáneas/.test(texto(w, t(2, 'datos'))), 'la tarjeta cuenta las instantáneas');
    ok(w.document.activeElement && w.document.activeElement.dataset.bk === 'instantaneas', 'el foco vuelve a «Instantáneas»');
    clic(w, b(2, 'instantaneas'));
    await hasta(() => /Limpia.*Punto actual/.test(texto(w, `${DLG} [data-z=lista]`)) && /Antes de volver/.test(texto(w, `${DLG} [data-z=lista]`)), 'ahora la actual es «Limpia», y está la de antes de volver');
    const borrar = $$(w, `${DLG} [data-mv-inst-borrar]`)[0].dataset.mvInstBorrar, sel = `${DLG} [data-mv-inst-borrar="${borrar}"]`;
    clic(w, sel); ok(/Toca otra vez/.test(texto(w, sel)), 'borrar pide confirmar en el botón'); clic(w, sel);
    await hasta(() => !hay(w, sel) && /borrada/.test(texto(w, '#aviso')), 'y se borra');
    clic(w, `${DLG} [data-bk-dlg=cerrar]`);

    console.log('Agentes (V5)');
    ok(hay(w, b(2, 'agentes')) && !hay(w, b(4, 'agentes')), 'V5: «Cambiar» agentes en las propias, no en la de fuera');
    clic(w, b(2, 'agentes'));
    await hasta(() => hay(w, '[data-mv-ag="2"] select'), 'abre el diálogo con los agentes');
    ok($(w, '[data-mv-ag="1"] select').value === 'controlar' && $(w, '[data-mv-ag="2"] select').value === 'prohibido', 'cada agente con su nivel');
    $(w, '[data-mv-ag="2"] select').value = 'ver';
    $(w, '.rp-dlg [name=de_pruebas], [role=dialog] [name=de_pruebas]').checked = true;
    $(w, '[role=dialog] form').requestSubmit();
    await hasta(() => !hay(w, '[data-mv-ag]') && /Claude A, Eco/.test(texto(w, t(2, 'datos'))), 'guarda y la tarjeta dice quién la usa');
    await hasta(() => w.document.activeElement && w.document.activeElement.dataset.bk === 'agentes', 'el foco vuelve a «Cambiar»', 3000);
    console.log('Pantalla');
    ok(hay(w, b(1, 'pantalla')) && !hay(w, b(2, 'pantalla')) && !hay(w, b(4, 'pantalla')), 'V3: «Pantalla» en la encendida, no en la apagada ni en la de fuera');
    clic(w, b(1, 'pantalla'));
    await hasta(() => hay(w, '.mv-pant [data-mvp=cerrar]') && w.document.activeElement === $(w, '.mv-pant [data-mvp=cerrar]'), 'se abre a pantalla entera, con el foco en cerrar');
    await hasta(() => /visor|Conectando/.test(texto(w, '.mv-pant-estado')), 'dice en qué está (en jsdom no hay visor)');
    clic(w, '.mv-pant [data-mvp=pegar]'); ok(!$(w, '.mv-pant-pegar').hidden, '«Pegar texto» abre su cuadro');
    clic(w, '.mv-pant [data-mvp=cerrar]');
    ok(!hay(w, '.mv-pant') && w.document.activeElement && w.document.activeElement.dataset.bk === 'pantalla', 'al cerrar, el foco vuelve a «Pantalla»');
    console.log('Plantillas');
    clic(w, b(2, 'ajustes')); await hasta(() => hay(w, `${DLG} [data-mv-plantilla]`), 'en ajustes, «Guardar como plantilla»');
    clic(w, `${DLG} [data-mv-plantilla]`); await hasta(() => f() && f().elements.nombre.value === 'Pruebas limpio', 'propone un nombre');
    enviar(w, f()); await hasta(() => !hay(w, DLG) && /Plantilla «Pruebas limpio» lista/.test(texto(w, '#aviso')), 'plantilla creada');
    clic(w, '#mv [data-bk=nueva]'); await hasta(() => hay(w, `${DLG} optgroup[label=Plantillas]`), 'la nueva máquina ofrece las plantillas');
    const sel2 = f().elements.iso, op = [...sel2.options].find((o) => o.value.startsWith('p:'));
    sel2.value = op.value; sel2.dispatchEvent(new w.Event('change', { bubbles: true }));
    ok(!$(w, `${DLG} [data-z=pl-nota]`).hidden && /machine-id/.test(texto(w, `${DLG} [data-z=pl-nota]`)), 'avisa del machine-id y las llaves SSH');
    ok(f().elements.ram.value === '4' && f().elements.disco.min === '20', 'toma la RAM de la plantilla y el disco mínimo');
    escribir(w, `${DLG} [name=nombre]`, 'Copia'); enviar(w, f());
    await hasta(() => !hay(w, DLG) && /Ya tiene el sistema de la plantilla/.test(texto(w, '#aviso')) && $$(w, '[data-mv]').length === 5, 'crea la máquina desde la plantilla');
    clic(w, '#mv [data-bk=isos]'); await hasta(() => /Pruebas limpio/.test(texto(w, `${DLG} [data-z=isos]`)), 'la plantilla sale en Imágenes');
    const pb = `${DLG} [data-mv-pl-borrar]`; clic(w, pb); clic(w, pb);
    await hasta(() => !hay(w, pb) && /Plantilla borrada/.test(texto(w, '#aviso')), 'y se puede borrar');
  } finally { p.kill(); }
}
(async () => {
  try { await Promise.all([lista(), preparar(), sinVirt(), raros()]); await Promise.all([crear(), instantaneas()]); } catch (e) { ok(false, 'excepción: ' + (e && e.stack || e)); }
  ventanas.forEach((w) => w.close());
  console.log(fallos ? `${pasos - fallos}/${pasos} bien · ${fallos} mal` : `${pasos}/${pasos} bien`);
  process.exit(fallos ? 1 : 0);
})();
