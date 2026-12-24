/* Prueba con jsdom del encargo 55b: horario de energía (este servidor con y sin reloj, otro equipo sin MAC),
   NFS (instalar con el botón común, compartir, red pública rechazada, quitar) y SSH de root (permitir y quitar).
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-detalles-b-dom.cjs */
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
const marcar = (w, sel, v) => { const x = w.document.querySelector(sel); x.checked = v; x.dispatchEvent(new w.Event('change', { bubbles: true })); };

async function horario() {
  const B = 'http://localhost:8977', p = await arrancarFalsa(8977, ['--listo', '--usuarios', '--monitoreo']);
  try {
    const apiA = await apiComo(B, 'admin'), apiL = await apiComo(B, 'lucia');
    ok((await apiL('GET', '/api/equipos/0/horario')).estado === 403 && (await apiL('GET', '/api/nfs')).estado === 403 && (await apiL('GET', '/api/sistema/ssh')).estado === 403, 'un miembro no ve horario, NFS ni SSH (403)');
    const eqs = (await apiA('GET', '/api/equipos')).datos.equipos, id = (n) => eqs.find((x) => x.nombre === n).id;
    const RASP = id('raspberry'), I5 = id('i5-apps');
    const w = await abrir(B);
    await entrar(w, 'admin');

    console.log('Horario de este servidor');
    await ir(w, 'monitoreo/equipo/0');
    await hasta(() => hay(w, '#mo-horario form[data-mo-form=horario]'), 'el horario en Energía');
    const f = () => $(w, '#mo-horario form');
    ok(!hay(w, '.mo-hor-prox') && !f().elements.encender_si.disabled, 'sin horario; con reloj, «Encender» se puede marcar');
    ok($$(w, '[name=dias_apagar]').map((x) => x.value).join('') === '1234560', 'los días van de lunes a domingo');
    marcar(w, '#mo-horario [name=apagar_si]', true);
    enviar(w, f());
    await hasta(() => /contraseña para confirmar/.test(texto(w, '#mo-horario .error')), 'sin contraseña no se guarda');
    f().elements.mi_contrasena.value = 'mala-clave';
    enviar(w, f());
    await hasta(() => /no es correcta/.test(texto(w, '#mo-horario .error')) && w.document.activeElement === f().elements.mi_contrasena, 'contraseña mala: error y el foco en ella');
    f().elements.mi_contrasena.value = 'prueba1234';
    enviar(w, f());
    await hasta(() => /Se apagará el/.test(texto(w, '.mo-hor-prox')) && /Horario guardado/.test(aviso(w)), 'apagar a la 1:00: guardado, dice cuándo');
    ok(f().elements.apagar.value === '01:00' && f().elements.apagar_si.checked && !f().elements.encender_si.checked && hay(w, '[data-mo=horario-quitar]'), 'se ve lo guardado y «Quitar el horario»');
    ok(w.document.activeElement === f().elements.apagar_si, 'el foco vuelve al principio del horario');
    marcar(w, '#mo-horario [name=encender_si]', true);
    $$(w, '#mo-horario [name=dias_encender]').forEach((x) => { x.checked = false; });
    f().elements.mi_contrasena.value = 'prueba1234';
    enviar(w, f());
    await hasta(() => /al menos un día para encender/.test(texto(w, '#mo-horario .error')), 'encender sin días: error');
    $$(w, '#mo-horario [name=dias_encender]').slice(0, 5).forEach((x) => { x.checked = true; });
    enviar(w, f());
    await hasta(() => /se encenderá el/.test(texto(w, '.mo-hor-prox')), 'encender a las 8:00 de lunes a viernes');
    let r = await apiA('GET', '/api/equipos/0/horario');
    ok(r.datos.horario.encender === '08:00' && r.datos.horario.dias_encender.join() === '1,2,3,4,5' && r.datos.horario.dias_apagar.length === 7, 'en la API: lo mismo');
    marcar(w, '#mo-horario [name=activo]', false);
    f().elements.mi_contrasena.value = 'prueba1234';
    enviar(w, f());
    await hasta(() => /en pausa/.test(texto(w, '.mo-hor-prox')), 'en pausa');
    r = await apiA('PUT', '/api/equipos/0/horario', { encender: '08:00', dias_encender: [1], mi_contrasena: 'prueba1234' });
    ok(r.estado === 400 && /también lo apaga/.test(r.datos.error), 'este servidor no se enciende solo sin apagarlo antes');
    w.__confirmar = true;
    clic(w, '[data-mo=horario-quitar]');
    await hasta(() => !hay(w, '.mo-hor-prox') && /Horario quitado/.test(aviso(w)), 'quitar el horario');

    console.log('Otro equipo sin MAC');
    await ir(w, `monitoreo/equipo/${RASP}`);
    await hasta(() => hay(w, '#mo-horario form'), 'el horario de raspberry');
    ok(f().elements.encender_si.disabled && /hace falta su MAC/.test(texto(w, '#mo-horario')), 'sin MAC no se puede marcar «Encender»');
    r = await apiA('PUT', `/api/equipos/${RASP}/horario`, { apagar: '23:00', dias_apagar: [0], encender: '07:00', dias_encender: [1], mi_contrasena: 'prueba1234' });
    ok(r.estado === 400 && /MAC/.test(r.datos.error), 'ni por la API');
    const fm = $(w, 'form[data-mo-form=mac]');
    fm.elements.mac.value = 'b8:27:eb:00:11:22';
    enviar(w, fm);
    await hasta(() => !f().elements.encender_si.disabled, 'al guardar la MAC, «Encender» ya se puede');
    await ir(w, `monitoreo/equipo/${I5}`);
    await hasta(() => hay(w, '#mo-horario form') && !f().elements.encender_si.disabled, 'i5 (con MAC): se puede encender');

    console.log('NFS');
    await ir(w, 'compartir');
    await hasta(() => hay(w, '#sm-nfs [data-inst=nfs]'), 'NFS sin instalar: el botón común');
    ok(/apagado por defecto/i.test(texto(w, '#sm-nfs')), 'dice que está apagado por defecto');
    clic(w, '#sm-nfs [data-inst-b=abrir]');
    await hasta(() => hay(w, '#sm-nfs [data-inst-f]'), 'pide la contraseña');
    $(w, '#sm-nfs [data-inst-f] [name=mi_contrasena]').value = 'prueba1234';
    enviar(w, $(w, '#sm-nfs [data-inst-f]'));
    await hasta(() => hay(w, '#sm-nfs [data-nfs=nueva]'), 'instalado: «Compartir por NFS»', 15000);
    ok(w.document.activeElement === $(w, '#sm-nfs [data-nfs=nueva]'), 'el foco en «Compartir por NFS»');
    clic(w, '#sm-nfs [data-nfs=nueva]');
    await hasta(() => hay(w, '.sm-capa form') && hay(w, '.sm-capa .ar-mv-lista button'), 'el diálogo con las carpetas del disco');
    const d = () => $(w, '.sm-capa form');
    clic(w, '.sm-capa .ar-mv-lista button');
    await hasta(() => hay(w, '.sm-capa .ar-mv-ruta [aria-current]'), 'entrar en una carpeta');
    const carpeta = texto(w, '.sm-capa .ar-mv-ruta [aria-current]');
    d().elements.red.value = '8.8.8.8';
    d().elements.mi_contrasena.value = 'prueba1234';
    enviar(w, d());
    await hasta(() => /Red no válida/.test(texto(w, '.sm-capa .error')), 'una IP pública: el servidor la rechaza');
    d().elements.red.value = '192.168.0.0/24';
    d().elements.mi_contrasena.value = 'prueba1234';
    enviar(w, d());
    await hasta(() => !hay(w, '.sm-capa') && /Compartida por NFS/.test(aviso(w)), 'compartida');
    await hasta(() => hay(w, '#sm-nfs [data-nfs-id]'), 'sale en la lista');
    ok(/192\.168\.0\.0\/24/.test(texto(w, '#sm-nfs [data-nfs-id]')) && /Solo lectura/.test(texto(w, '#sm-nfs [data-nfs-id]')), 'con su red y solo lectura');
    ok(texto(w, '#sm-nfs code') === `sudo mount -t nfs crewdeck-vm.local:/mnt/crewdeck/datos/${carpeta} /mnt/${carpeta.replace(/[^A-Za-z0-9_-]+/g, '-')}`, `la orden para montarla en el otro equipo (${texto(w, '#sm-nfs code')})`);
    ok(/Encendido/.test(texto(w, '#sm-nfs .chip.der')), 'NFS encendido');
    w.__confirmar = true;
    clic(w, '#sm-nfs [data-nfs=quitar]');
    await hasta(() => !hay(w, '#sm-nfs [data-nfs-id]') && /Ya no se comparte/.test(aviso(w)), 'quitar');
    ok(/Apagado/.test(texto(w, '#sm-nfs .chip.der')), 'sin carpetas, apagado');

    console.log('SSH');
    await ir(w, 'ajustes');
    await hasta(() => hay(w, '#aj-sshd-c form'), 'Ajustes → Seguridad del servidor');
    ok(/Protegido/.test(texto(w, '#sshd-chip')) && hay(w, '#aj-sshd-c [name=confirmar]'), 'root sin contraseña: protegido; permitirlo pide «permitir»');
    const fs = () => $(w, '#aj-sshd-c form');
    fs().elements.mi_contrasena.value = 'prueba1234';
    enviar(w, fs());
    await hasta(() => /Escribe «permitir»/.test(texto(w, '#aj-sshd-c .error')), 'sin «permitir» no se cambia');
    fs().elements.confirmar.value = 'Permitir';
    enviar(w, fs());
    await hasta(() => /Root con contraseña/.test(texto(w, '#sshd-chip')), 'permitido: el aviso en el chip');
    ok(/Acuérdate de quitarlo/.test(aviso(w)) && w.document.activeElement === $(w, '#aj-sshd-c button[type=submit]'), 'aviso y el foco en el botón');
    fs().elements.mi_contrasena.value = 'prueba1234';
    enviar(w, fs());
    await hasta(() => /Protegido/.test(texto(w, '#sshd-chip')), 'quitarlo de nuevo, sin escribir «permitir»');
  } finally { p.kill(); }
}

async function sinReloj() {
  const B = 'http://localhost:8978', p = await arrancarFalsa(8978, ['--listo', '--monitoreo', '--sin-rtc', '--sin-ssh']);
  try {
    const w = await abrir(B);
    await entrar(w, 'admin');
    await ir(w, 'monitoreo/equipo/0');
    await hasta(() => hay(w, '#mo-horario form'), 'el horario de este servidor');
    ok($(w, '#mo-horario [name=encender_si]').disabled && /no tiene un reloj/.test(texto(w, '#mo-horario')), 'sin reloj: solo apagar, y lo explica');
    await ir(w, 'ajustes');
    await hasta(() => hay(w, '#aj-sshd-c [data-inst=ssh]'), 'sin servidor SSH: el botón común para instalarlo');
    ok(/root no podrá entrar con contraseña/.test(texto(w, '#aj-sshd-c')), 'y avisa de que vendrá protegido');
  } finally { p.kill(); }
}

(async () => {
  try { await horario(); console.log('Sin reloj ni SSH'); await sinReloj(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
