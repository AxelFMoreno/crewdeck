/* Prueba con jsdom del encargo 54: respaldo de computadoras (pestaña Computadoras de Respaldos, historial mezclado,
   uso de las carpetas compartidas: Time Machine con tamaño máximo y Windows y Linux, «Preparar una carpeta»).
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-computadoras-dom.cjs */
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
const SMD = '.sm-capa form.sm-dlg';
const smDlg = (w) => $(w, SMD);
const tarjetaSm = (w, nombre) => $$(w, '.sm-c').find((x) => x.querySelector('h4').textContent === nombre);
const comp = (w, nombre) => $$(w, '.bk-comp-c').find((x) => x.querySelector('h3').textContent === nombre);
const usoA = (w, f, v) => { const r = f.querySelector(`[name=uso][value=${v}]`); r.checked = true; r.dispatchEvent(new w.Event('change', { bubbles: true })); };
const visible = (x) => { for (let n = x; n; n = n.parentElement) if (n.hidden) return false; return true; };

async function conCarpetas() {
  const B = 'http://localhost:8973', p = await arrancarFalsa(8973, ['--listo', '--computadoras']);
  try {
    const w = await abrir(B);
    await entrar(w, 'admin');
    console.log('Respaldos → Computadoras');
    await ir(w, 'respaldos/computadoras');
    await hasta(() => $$(w, '.bk-comp-c').length === 2, 'dos carpetas de respaldo');
    ok($(w, '#bk-t-computadoras').getAttribute('aria-selected') === 'true', 'la pestaña «Computadoras», entre Recetas e Historial');
    ok($$(w, '#bk-pestanas [role=tab]').map((x) => x.dataset.bkVista).join() === 'recetas,computadoras,historial', 'orden de las pestañas');
    const tm = comp(w, 'TimeMachine'), pc = comp(w, 'PCs');
    ok(/Time Machine/.test(tm.querySelector('.chip').textContent) && /máximo 500 GB/.test(tm.textContent) && /278\.0 GB|278 GB/.test(tm.textContent), 'Time Machine: tipo, máximo y lo usado');
    const filas = $$(w, '.bk-comp-c:first-of-type li').length ? [...tm.querySelectorAll('.bk-lista li')] : [];
    const mac = filas.find((x) => /MacBook de Ana/.test(x.textContent)), imac = filas.find((x) => /iMac/.test(x.textContent));
    ok(mac && /Al día/.test(mac.querySelector('.chip').textContent) && /Mac · Time Machine/.test(mac.textContent) && /182\.0 GB|182 GB/.test(mac.textContent), 'MacBook: al día, tipo y tamaño');
    ok(imac && /Hace 12 días/.test(imac.querySelector('.chip').textContent) && imac.querySelector('.chip').classList.contains('aviso'), 'iMac: «Hace 12 días» en aviso');
    ok(/aviso si una pasa 7 días/.test(tm.textContent) && /aviso si una pasa 3 días/.test(pc.textContent), 'los días de aviso de cada carpeta');
    ok(/OFICINA \(ana\)/.test(pc.textContent) && /Windows · Historial de archivos/.test(pc.textContent), 'PCs: el equipo de Windows');
    const det = tm.querySelector('details.bk-conectar');
    ok(det && !det.open && /Cómo conectar/.test(det.querySelector('summary').textContent), '«Cómo conectar una computadora», plegado');
    ok(/Ajustes del Sistema → General → Time Machine/.test(det.textContent) && det.querySelector('code').textContent === 'smb://crewdeck-prueba.local/TimeMachine' && /ana/.test(det.textContent), 'pasos del Mac, la dirección y el usuario');
    ok(!/no anuncia/.test(det.textContent), 'con avahi no dice que falte');
    const codes = [...pc.querySelectorAll('details code')].map((x) => x.textContent);
    ok(codes[0] === '\\\\crewdeck-prueba\\PCs' && codes[1] === 'smb://crewdeck-prueba.local/PCs/mi-equipo', `Windows y Linux: sus direcciones (${codes.join(' · ')})`);
    ok(/Historial de archivos/.test(pc.querySelector('details').textContent) && /Déjà Dup/.test(pc.querySelector('details').textContent), 'pasos de Windows y de Linux');
    ok(!/terminal|sudo/.test($(w, '#bk-cuerpo').textContent), 'cero terminal');
    det.open = true;
    clic(w, '[data-bk=revisar-comp]');
    await hasta(() => /Revisado\./.test(texto(w, '#aviso')), '«Revisar ahora»');
    ok(w.document.activeElement === $(w, '[data-bk=revisar-comp]') && comp(w, 'TimeMachine').querySelector('details').open, 'el foco vuelve al botón y lo desplegado sigue abierto');
    ok(hay(w, '.bk-comp-c a[href="#/compartir"]'), 'enlace para cambiarla en Carpetas y SMB');

    console.log('Historial');
    clic(w, '#bk-t-historial');
    await hasta(() => /Respaldo de MacBook de Ana/.test(texto(w, '#bk-cuerpo')), 'el historial trae los respaldos de las computadoras');
    const li = $$(w, '.bk-hist li').find((x) => /Respaldo de OFICINA/.test(x.textContent));
    ok(li && /Windows · Historial de archivos · 41([.,]0)? GB en total/.test(li.textContent) && li.querySelector('a[href="#/respaldos/computadoras"]').textContent === 'PCs', 'línea de Windows con su carpeta enlazada');

    console.log('Carpetas y SMB');
    await ir(w, 'compartir');
    await hasta(() => tarjetaSm(w, 'TimeMachine'), 'las carpetas compartidas');
    ok(/Time Machine · máx\. 500 GB/.test(tarjetaSm(w, 'TimeMachine').textContent) && /Respaldos de Windows y Linux/.test(tarjetaSm(w, 'PCs').textContent), 'las tarjetas dicen el uso');
    ok(!/Con papelera/.test(tarjetaSm(w, 'TimeMachine').textContent), 'sin «Con papelera» en las de respaldo');
    tarjetaSm(w, 'TimeMachine').querySelector('[data-sm-editar]').click();
    await hasta(() => smDlg(w) && smDlg(w).elements.max_gb, 'editar: el diálogo');
    let f = smDlg(w);
    ok(f.querySelector('[name=uso]:checked').value === 'timemachine' && f.elements.max_gb.value === '500' && Number(f.elements.aviso_dias.value) === 7, 'uso, máximo y aviso puestos');
    ok(!visible(f.elements.solo_lectura) && !visible(f.elements.papelera) && visible(f.elements.max_gb), 'sin «Solo lectura» ni «Papelera»; con «Tamaño máximo»');
    usoA(w, f, 'normal');
    ok(visible(f.elements.papelera) && !visible(f.elements.max_gb) && !visible(f.elements.aviso_dias), 'carpeta normal: vuelven las opciones');
    usoA(w, f, 'computadoras');
    ok(!visible(f.elements.max_gb) && visible(f.elements.aviso_dias) && !visible(f.elements.papelera), 'Windows y Linux: aviso sí, máximo no');
    usoA(w, f, 'timemachine');
    f.elements.max_gb.value = '5';
    enviar(w, f);
    await hasta(() => /de 10 a 100 000 GB/.test(texto(w, `${SMD} .error`)), 'máximo muy chico: lo dice');
    ok(w.document.activeElement === f.elements.max_gb, 'el foco va al tamaño');
    f.elements.max_gb.value = '600'; f.elements.aviso_dias.value = '14';
    enviar(w, f);
    await hasta(() => !smDlg(w) && /máx\. 600 GB/.test(tarjetaSm(w, 'TimeMachine').textContent), 'guardado');
    await ir(w, 'respaldos/computadoras');
    await hasta(() => comp(w, 'TimeMachine') && /máximo 600 GB/.test(comp(w, 'TimeMachine').textContent) && /14 días/.test(comp(w, 'TimeMachine').textContent), 'Respaldos lo ve');
  } finally { p.kill(); }
}

async function sinCarpetas() {
  const B = 'http://localhost:8974', p = await arrancarFalsa(8974, ['--listo', '--sin-avahi']);
  try {
    const w = await abrir(B);
    await entrar(w, 'admin');
    await ir(w, 'respaldos/computadoras');
    await hasta(() => /Respalda tus computadoras aquí/.test(texto(w, '#bk-cuerpo')), 'sin carpetas: lo explica');
    ok($$(w, '[data-bk=preparar]').map((x) => x.dataset.uso).join() === 'timemachine,computadoras', '«Carpeta para Mac» y «… para Windows o Linux»');
    clic(w, '[data-bk=preparar][data-uso=timemachine]');
    await hasta(() => smDlg(w), 'abre el diálogo de Compartir');
    ok(/#\/compartir$/.test(w.location.hash) && texto(w, '#sm-dlg-t') === 'Carpeta para Time Machine', 'en Carpetas y SMB, con el título de Time Machine');
    let f = smDlg(w);
    ok(f.querySelector('[name=uso]:checked').value === 'timemachine' && !visible(f.elements.papelera), 'el uso ya puesto');
    f.elements.nombre.value = 'Macs';
    enviar(w, f);
    await hasta(() => /al menos un usuario SMB/.test(texto(w, `${SMD} .error`)), 'sin usuario: lo pide');
    f.querySelector('[name=us][value=tele]').checked = true;
    enviar(w, f);
    await hasta(() => !smDlg(w) && tarjetaSm(w, 'Macs'), 'creada');
    ok(/Time Machine/.test(tarjetaSm(w, 'Macs').textContent) && !/máx\./.test(tarjetaSm(w, 'Macs').textContent), 'Time Machine sin límite');
    await ir(w, 'respaldos/computadoras');
    await hasta(() => comp(w, 'Macs'), 'sale en Respaldos');
    ok(/Aún no se ha respaldado ninguna computadora/.test(comp(w, 'Macs').textContent), 'todavía vacía');
    ok(/no anuncia sus carpetas/.test(comp(w, 'Macs').querySelector('details').textContent), 'sin avahi: pasa primero por Finder');
  } finally { p.kill(); }
}

(async () => {
  try { await conCarpetas(); await sinCarpetas(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
