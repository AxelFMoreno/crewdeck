/* Prueba con jsdom de Notas y Bitácora (fase 5, X1): lista con búsqueda, carpetas y etiquetas, Markdown escapado,
   crear, editar, compartir y borrar; vista de un miembro; bitácora por día y tipo, enlaces y resumen por Telegram.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-notas-dom.cjs */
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
async function abrir(base, hash = '') {
  const html = fs.readFileSync(path.join(RAIZ, 'web/index.html'), 'utf8').replace(/<script src="app\.js[^"]*"><\/script>/, '');
  const dom = new JSDOM(html, { url: base + '/' + hash, runScripts: 'outside-only', pretendToBeVisual: true });
  const w = dom.window;
  let galleta = '';
  w.fetch = async (url, op = {}) => {
    const h = { ...(op.headers || {}) };
    if (galleta) h.Cookie = galleta;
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
const marcar = (w, sel) => { const e = w.document.querySelector(sel); e.checked = true; e.dispatchEvent(new w.Event('change', { bubbles: true })); };
const elegir = (w, sel, v) => { const e = w.document.querySelector(sel); e.value = v; e.dispatchEvent(new w.Event('change', { bubbles: true })); };
const items = (w) => [...w.document.querySelectorAll('#nt-lista .nt-item')].map((b) => b.querySelector('.nt-it-t').textContent);
const doc = (w) => texto(w, '#nt-doc');
async function apiComo(base, usuario) {
  const r = await fetch(base + '/api/sesion', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ usuario, contrasena: 'prueba1234' }) });
  const g = /crewdeck_sesion=([^;]*)/.exec(r.headers.get('set-cookie') || '');
  const cookie = 'crewdeck_sesion=' + (g ? g[1] : '');
  return async (metodo, url, cuerpo) => {
    const x = await fetch(base + url, { method: metodo, headers: { Cookie: cookie, 'Content-Type': 'application/json' }, body: cuerpo ? JSON.stringify(cuerpo) : undefined });
    return { estado: x.status, datos: await x.json().catch(() => null) };
  };
}
const hoyTxt = () => { const d = new Date(); return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`; };
const diaMenos = (n) => { const d = new Date(); d.setHours(12); d.setDate(d.getDate() - n); return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`; };

(async () => {
  const B = 'http://localhost:8854', B2 = 'http://localhost:8855';
  const p = await arrancarFalsa(8854, ['--listo', '--usuarios', '--telegram-vinculado']);
  let p2;
  try {
    const apiLucia = await apiComo(B, 'lucia');
    console.log('API');
    ok((await apiLucia('GET', '/api/bitacora')).estado === 403, 'lucia: /api/bitacora → 403');
    ok((await apiLucia('GET', '/api/notas')).datos.notas.length === 4, 'lucia ve sus 2 notas y las 2 compartidas del administrador y de Uno');

    console.log('Notas (administrador)');
    const w = await abrir(B);
    const d = w.document;
    await entrar(w, 'admin');
    ok(d.querySelector('nav.lado a[data-ruta="notas"]'), 'Notas está en el menú');
    await ir(w, 'notas');
    await hasta(() => items(w).length === 4, 'lista: 4 notas visibles (3 suyas o compartidas + la compartida de lucia)');
    ok(!items(w).includes('Lista del súper de Lucía'), 'no ve la nota privada de lucia');
    ok(!d.querySelector('.nt-modos'), 'sin pestañas Notas/Bitácora (la bitácora está en Seguridad → Historial)');
    ok(/Tus notas/.test(doc(w)) && d.querySelector('.nt-bienv .nt-logo'), 'sin nota abierta: bienvenida como en la app');
    ok(d.querySelector('.nt-nueva') && /Nueva nota/.test(texto(w, '.nt-nueva')), 'botón flotante «Nueva nota»');
    const agente = [...d.querySelectorAll('.nt-item')].find((b) => /reinicié Mooi/.test(b.textContent));
    ok(agente.querySelector('.nt-it-a use').getAttribute('href').includes('i-agentes') && /Uno/.test(agente.querySelector('.nt-it-a').textContent), 'la nota de Uno lleva el icono de agentes y su nombre');
    ok(agente.querySelector('.nt-it-c') && agente.querySelector('.nt-it-x'), 'cada nota: carpeta en color, fecha y resumen');
    const carpetas = [...d.querySelectorAll('.nt-chip[data-nt-carpeta]')].map((b) => b.dataset.ntCarpeta);
    ok(['', 'Casa', 'Casa/Red', 'Proyectos', 'Proyectos/Mooi'].every((x) => carpetas.includes(x)), 'carpetas como fichas, con las intermedias (Proyectos)');
    ok(/Todas\s*4/.test(texto(w, '[data-nt-carpeta=""]')) && /Casa\s*3/.test(texto(w, '[data-nt-carpeta="Casa"]')), 'cada ficha con su cuenta (Casa incluye Casa/Red)');
    ok(!d.querySelector('#nt-chips [data-nt-etiqueta]'), 'las etiquetas ya no llenan la lista: se tocan en la nota');

    console.log('Filtros');
    clic(w, '[data-nt-carpeta="Casa"]');
    await hasta(() => items(w).length === 3 && d.querySelector('[data-nt-carpeta="Casa"]').getAttribute('aria-pressed') === 'true', 'carpeta Casa: 3 (incluye Casa/Red)');
    clic(w, '[data-nt-abrir="2"]');
    await hasta(() => d.querySelector('.nt-info [data-nt-etiqueta="red"]'), 'la nota muestra sus etiquetas (#red)');
    clic(w, '.nt-info [data-nt-etiqueta="red"]');
    await hasta(() => items(w).length === 1 && items(w)[0] === 'Puertos abiertos del router' && d.querySelector('.nt-chip-etq'), 'tocar #red: Casa + etiqueta red = 1, con la ficha «#red»');
    clic(w, '.nt-chip-etq');
    await hasta(() => items(w).length === 3 && !d.querySelector('.nt-chip-etq'), 'tocar la ficha quita la etiqueta');
    clic(w, '[data-nt-carpeta=""]');
    await hasta(() => items(w).length === 4, 'Todas: 4');
    escribir(w, '#nt-q', 'docker compose');
    await hasta(() => items(w).length === 1 && /Mooi/.test(items(w)[0]), 'buscar «docker compose» (en el texto): 1');
    ok(/docker/i.test(texto(w, '.nt-it-x mark')), 'lo buscado sale resaltado en el fragmento');
    escribir(w, '#nt-q', 'COMO REINICIE');
    await hasta(() => items(w).length === 1 && /Mooi/.test(items(w)[0]) && d.querySelector('.nt-it-t mark'), 'sin acentos ni mayúsculas: «COMO REINICIE» encuentra «Cómo reinicié» y lo resalta');
    escribir(w, '#nt-q', 'zzz-nada');
    await hasta(() => /No hay notas que coincidan/.test(texto(w, '#nt-lista')), 'sin resultados: aviso y «Quitar filtros»');
    clic(w, '[data-nt="limpiar"]');
    await hasta(() => items(w).length === 4 && d.querySelector('#nt-q').value === '', 'Quitar filtros: vuelve todo');

    console.log('Markdown escapado y nota de agente');
    clic(w, `[data-nt-abrir="3"]`);
    await hasta(() => /Cómo reinicié Mooi/.test(texto(w, '#nt-doc h2')), 'abre la nota de Uno');
    ok(w.location.hash === '#/notas/3', 'el enlace queda en #/notas/3');
    ok(/Uno/.test(texto(w, '.nt-agente')) && d.querySelector('.nt-agente use[href="#i-agentes"]'), 'marca la nota de Uno con icono');
    ok(/Proyectos\/Mooi/.test(texto(w, '.nt-barra small')) && /Actualizada/.test(texto(w, '.nt-info')), 'barra con carpeta y título; «Actualizada …»');
    await espera(200);
    ok(w.__xss === undefined, 'el onerror del texto no se ejecutó');
    ok(!d.querySelector('#nt-doc .md script, #nt-doc .md img'), 'sin <script> ni <img> en el DOM');
    ok(/<script>alert/.test(texto(w, '#nt-doc .md')), 'el HTML crudo se ve como texto');
    ok(d.querySelector('#nt-doc .md code') && d.querySelector('#nt-doc .md ol'), 'Markdown: lista numerada y código');
    ok(d.querySelector('[data-nt-abrir="3"]').getAttribute('aria-current') === 'true', 'la nota abierta se marca en la lista');
    ok(d.querySelector('[data-nt="editar"]') && !d.querySelector('[data-nt="compartir"]'), 'admin: puede editarla (compartida) pero no cambiar si se comparte (no es suya)');

    clic(w, '[data-nt-abrir="2"]');
    await hasta(() => /Puertos abiertos/.test(texto(w, '#nt-doc h2')), 'abre «Puertos abiertos del router»');
    ok(d.querySelector('#nt-doc .md table') && d.querySelector('#nt-doc .md blockquote'), 'tabla y cita en Markdown');
    ok(/Compartida/.test(texto(w, '.nt-priv')), 'marca «Compartida»');

    console.log('Compartir');
    clic(w, '[data-nt-abrir="1"]');
    await hasta(() => /Contraseñas no/.test(texto(w, '#nt-doc h2')), 'abre la privada');
    const lbl = () => d.querySelector('[data-nt="compartir"]').getAttribute('aria-label');
    ok(/Privada/.test(texto(w, '.nt-priv')) && /Compartir con la casa/.test(lbl()), 'privada con botón «Compartir con la casa»');
    clic(w, '[data-nt="compartir"]');
    await hasta(() => /Compartida/.test(texto(w, '.nt-priv')) && /Dejar de compartir/.test(lbl()), 'compartida al momento');
    ok((await apiLucia('GET', '/api/notas/1')).estado === 200, 'lucia ya la ve');
    w.__confirmar = false;
    clic(w, '[data-nt="compartir"]');
    await espera(250);
    ok(/Compartida/.test(texto(w, '.nt-priv')), 'dejar de compartir: si cancela, no cambia');
    w.__confirmar = undefined;
    clic(w, '[data-nt="compartir"]');
    await hasta(() => /Privada/.test(texto(w, '.nt-priv')), 'dejar de compartir: vuelve a privada');
    ok((await apiLucia('GET', '/api/notas/1')).estado === 404, 'lucia ya no la ve');

    console.log('Crear');
    clic(w, '[data-nt="nueva"]');
    await hasta(() => d.querySelector('#nt-ed'), 'formulario de nota nueva');
    ok(w.location.hash === '#/notas/nueva', 'hash #/notas/nueva');
    d.querySelector('#nt-ed').dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
    await hasta(() => /Ponle un título/.test(texto(w, '#nt-ed .error')), 'sin título: error');
    escribir(w, '#nt-ed [name=titulo]', 'Clave del wifi de invitados');
    console.log('Elegir carpeta (encargo 59)');
    ok(!d.querySelector('#nt-ed input[name=carpeta]:not([type=hidden])') && /Sin carpeta/.test(texto(w, '#nt-carp-v')), 'la carpeta ya no se escribe: botón «Sin carpeta»');
    clic(w, '[data-nt="carpeta"]');
    await hasta(() => d.querySelector('.nt-dlg'), 'se abre el selector');
    ok(d.activeElement === d.querySelector('.nt-migas [aria-current]'), 'el foco en «Notas» (donde está)');
    const subcarpetas = () => [...d.querySelectorAll('.nt-dlg-i span')].map((x) => x.textContent);
    ok(subcarpetas().includes('Casa'), `las carpetas que ya hay (${subcarpetas().join(', ')})`);
    ok(d.querySelector('[data-ntc=elegir]').disabled, 'en la raíz no hay nada que elegir');
    d.querySelector('.nt-dlg').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await hasta(() => !d.querySelector('.nt-dlg') && d.activeElement === d.querySelector('[data-nt="carpeta"]'), 'Escape cierra y devuelve el foco');
    clic(w, '[data-nt="carpeta"]');
    await hasta(() => d.querySelector('.nt-dlg'), 'otra vez');
    clic(w, '.nt-dlg [data-ntc-ir="Casa"]');
    await hasta(() => /Casa/.test(texto(w, '.nt-migas [aria-current]')), 'entra en Casa (migas)');
    d.querySelector('#nt-dlg-nombre').value = 'Wifi/Otra';
    clic(w, '[data-ntc=crear]');
    await hasta(() => /no puede llevar «\/»/.test(texto(w, '.nt-dlg .error')), 'un nombre con / no');
    d.querySelector('#nt-dlg-nombre').value = '..';
    clic(w, '[data-ntc=crear]');
    await hasta(() => /no se puede usar/.test(texto(w, '.nt-dlg .error')), '«..» no');
    d.querySelector('#nt-dlg-nombre').value = '  Wifi  ';
    d.querySelector('#nt-dlg-nombre').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    await hasta(() => /Casa\s*\/\s*Wifi/.test(texto(w, '.nt-migas')) && d.activeElement === d.querySelector('[data-ntc=elegir]'), 'crear con Enter: entra en la nueva y el foco en «Elegir»');
    ok(/Elegir «Wifi»/.test(texto(w, '[data-ntc=elegir]')), 'el botón dice cuál');
    clic(w, '.nt-migas [data-ntc-ir=""]');
    await hasta(() => !/Wifi/.test(texto(w, '.nt-migas')), 'volver a la raíz por las migas');
    clic(w, '.nt-dlg [data-ntc-ir="Casa"]');
    await hasta(() => subcarpetas().includes('Wifi'), 'la nueva sigue ahí mientras el selector está abierto');
    clic(w, '.nt-dlg [data-ntc-ir="Casa/Wifi"]');
    await hasta(() => !d.querySelector('[data-ntc=elegir]').disabled, 'dentro de Wifi');
    clic(w, '[data-ntc=elegir]');
    await hasta(() => !d.querySelector('.nt-dlg'), 'elegir cierra');
    ok(d.querySelector('#nt-ed [name=carpeta]').value === 'Casa/Wifi' && /Casa \/ Wifi/.test(texto(w, '#nt-carp-v')), 'queda «Casa / Wifi»');
    ok(d.activeElement === d.querySelector('[data-nt="carpeta"]'), 'el foco vuelve al botón');
    escribir(w, '#nt-ed [name=etiquetas]', 'wifi, invitados,  ');
    escribir(w, '#nt-cuerpo', '**Se cambia cada mes.** <i>no</i>');
    clic(w, '[data-nt="vista"]');
    ok(!d.querySelector('#nt-prev').hidden && d.querySelector('#nt-txt').hidden, 'Vista previa: se ve el panel');
    ok(d.querySelector('#nt-prev strong') && !d.querySelector('#nt-prev i') && /<i>no<\/i>/.test(texto(w, '#nt-prev')), 'vista previa con Markdown escapado');
    ok(d.querySelector('#nt-tab-ver').getAttribute('aria-selected') === 'true', 'pestaña Vista previa seleccionada');
    clic(w, '[data-nt="escribir"]');
    marcar(w, '#nt-ed [name=compartida]');
    d.querySelector('#nt-cuerpo').dispatchEvent(new w.KeyboardEvent('keydown', { key: 's', ctrlKey: true, bubbles: true }));
    await hasta(() => /Clave del wifi/.test(texto(w, '#nt-doc h2')) && !d.querySelector('#nt-ed'), 'Ctrl+S: creada y abierta');
    ok(/^#\/notas\/\d+$/.test(w.location.hash), 'hash con su id (' + w.location.hash + ')');
    await hasta(() => d.querySelector('[data-nt-carpeta="Casa/Wifi"]'), 'la lista ya se recargó');
    ok(d.querySelector('.nt-barra [data-nt="exportar"]'), 'botón para compartir o descargar la nota (.md)');
    ok(!d.querySelector('#nt-exp').hidden && d.querySelector('#nt-exp').getAttribute('href') === '/api/notas/exportar' && /Exportar todas/.test(texto(w, '#nt-exp')), 'exportar todas (.zip)');
    clic(w, '[data-nt-carpeta="Casa/Wifi"]');
    await hasta(() => /carpeta=Casa%2FWifi/.test(d.querySelector('#nt-exp').getAttribute('href')), 'con una carpeta elegida, exporta solo esa');
    ok(/Exportar esta nota/.test(texto(w, '#nt-exp')), 'y dice cuántas');
    clic(w, '[data-nt-carpeta=""]');
    await hasta(() => d.querySelector('#nt-exp').getAttribute('href') === '/api/notas/exportar', 'otra vez todas');
    ok(/Casa\/Wifi/.test(doc(w)) && /wifi/.test(doc(w)) && /invitados/.test(doc(w)), 'carpeta y etiquetas normalizadas');
    ok(/Compartida/.test(texto(w, '.nt-priv')), 'creada ya compartida');
    await hasta(() => items(w).includes('Clave del wifi de invitados'), 'aparece en la lista');
    ok(d.querySelector('[data-nt-carpeta="Casa/Wifi"]'), 'la carpeta nueva sale entre las fichas');
    const idNueva = Number(w.location.hash.split('/').pop());

    console.log('Editar');
    clic(w, '[data-nt="editar"]');
    await hasta(() => d.querySelector('#nt-ed [name=titulo]') && d.querySelector('#nt-ed [name=titulo]').value === 'Clave del wifi de invitados', 'editar: campos llenos');
    ok(d.querySelector('#nt-ed [name=etiquetas]').value === 'wifi, invitados', 'etiquetas separadas por comas');
    escribir(w, '#nt-ed [name=titulo]', 'Wifi de invitados');
    w.__confirmar = false;
    clic(w, '[data-nt="cancelar"]');
    ok(d.querySelector('#nt-ed'), 'cancelar con cambios: pregunta y se queda si dice que no');
    w.__confirmar = undefined;
    clic(w, '[data-nt-abrir="2"]');
    await hasta(() => /Puertos abiertos/.test(texto(w, '#nt-doc h2')), 'abrir otra nota con cambios (confirmados) sale del editor');
    clic(w, `[data-nt-abrir="${idNueva}"]`);
    await hasta(() => /Clave del wifi/.test(texto(w, '#nt-doc h2')), 'el cambio sin guardar no se guardó');
    clic(w, '[data-nt="editar"]');
    await hasta(() => d.querySelector('#nt-ed'), 'editar otra vez');
    escribir(w, '#nt-ed [name=titulo]', 'Wifi de invitados');
    d.querySelector('#nt-ed').dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
    await hasta(() => texto(w, '#nt-doc h2') === 'Wifi de invitados' && !d.querySelector('#nt-ed'), 'guardado');
    await hasta(() => items(w).includes('Wifi de invitados'), 'la lista se actualiza');

    console.log('Borrar');
    w.__confirmar = false;
    clic(w, '[data-nt="borrar"]');
    await espera(250);
    ok(items(w).includes('Wifi de invitados'), 'borrar: si cancela, sigue');
    w.__confirmar = undefined;
    clic(w, '[data-nt="borrar"]');
    await hasta(() => !items(w).includes('Wifi de invitados') && /Tus notas/.test(doc(w)), 'borrada: fuera de la lista');
    ok(w.location.hash === '#/notas', 'hash vuelve a #/notas');

    console.log('Enlace directo');
    await ir(w, 'notas/3');
    await hasta(() => /Cómo reinicié Mooi/.test(texto(w, '#nt-doc h2')), '#/notas/3 abre la nota');
    await ir(w, 'notas/999');
    await hasta(() => /Tus notas/.test(doc(w)) && w.location.hash === '#/notas', 'nota que no existe: aviso y vuelve a la lista');

    console.log('Lucía (miembro)');
    const wl = await abrir(B);
    const dl = wl.document;
    await entrar(wl, 'lucia');
    ok(dl.querySelector('nav.lado a[data-ruta="notas"]'), 'Notas en su menú');
    await ir(wl, 'notas');
    await hasta(() => items(wl).length === 4, 've 4 notas');
    ok(!dl.querySelector('.nt-modos'), 'sin pestaña de Bitácora');
    clic(wl, '[data-nt-abrir="2"]');
    await hasta(() => /Puertos abiertos/.test(texto(wl, '#nt-doc h2')), 'abre la compartida del administrador');
    ok(!dl.querySelector('[data-nt="editar"]') && !dl.querySelector('[data-nt="borrar"]') && !dl.querySelector('[data-nt="compartir"]'), 'sin Editar, Borrar ni Compartir');
    ok(/solo lectura/.test(doc(wl)), 'dice «solo lectura»');
    const sup = [...dl.querySelectorAll('[data-nt-abrir]')].find((b) => /súper/.test(b.textContent)).dataset.ntAbrir;
    clic(wl, `[data-nt-abrir="${sup}"]`);
    await hasta(() => /súper/.test(texto(wl, '#nt-doc h2')), 'abre la suya');
    ok(dl.querySelector('[data-nt="editar"]') && dl.querySelector('[data-nt="compartir"]'), 'la suya: Editar y Compartir');
    await ir(wl, 'notas/bitacora');
    await hasta(() => dl.querySelector('#nts') && !dl.querySelector('#bt'), '#/notas/bitacora: un miembro ve sus notas, no la bitácora');

    console.log('Bitácora');
    const apiAdmin = await apiComo(B, 'admin');
    const hoyApi = (await apiAdmin('GET', '/api/bitacora')).datos.lineas;
    const nHoy = hoyApi.length, nNota = hoyApi.filter((l) => l.tipo === 'nota').length;
    ok(nNota === 6, 'compartir, dejar de compartir, crear compartida, editar y borrar quedaron en la bitácora');
    await ir(w, 'notas/bitacora');
    await hasta(() => d.querySelectorAll('.bt-l').length === nHoy, `hoy: ${nHoy} líneas`);
    ok(texto(w, '#titulo') === 'Bitácora', 'título Bitácora');
    ok(!d.querySelector('.bt-l b') && /<b>sin escapar<\/b>/.test(texto(w, '.bt-lineas')), 'texto escapado');
    const ln = [...d.querySelectorAll('.bt-l')];
    ok(ln.every((l) => /^\d{2}:\d{2}/.test(l.querySelector('time').textContent)), 'cada línea con su hora');
    const icono = (t) => (d.querySelector(`.bt-l.bt-t-${t} .bt-ico use`) || { getAttribute: () => '' }).getAttribute('href');
    ok(icono('agente').includes('i-agentes') && icono('aprobacion').includes('i-escudo') && icono('nota').includes('i-notas') && icono('aviso').includes('i-campana') && icono('sistema').includes('i-ajustes'), 'icono propio por tipo');
    const href = (t) => (d.querySelector(`.bt-l.bt-t-${t} .bt-ir`) || {}).getAttribute && d.querySelector(`.bt-l.bt-t-${t} .bt-ir`).getAttribute('href');
    ok(d.querySelector('.bt-l.bt-t-nota .bt-ir[href="#/notas/3"]'), 'enlace nota → #/notas/3');
    ok(!d.querySelector('.bt-l.bt-t-nota').querySelector('.bt-ir'), 'la nota borrada no lleva enlace');
    ok(href('agente') === '#/chat/1', 'enlace sala → #/chat/1');
    ok(href('aprobacion') === '#/equipos/historial', 'aprobación sin sala → historial SSH');
    ok(href('sistema') === '#/red', 'enlace ruta → #/red');
    ok(d.querySelector(`.bt-c[data-bt-dia="${hoyTxt()}"]`).getAttribute('aria-pressed') === 'true', 'calendario: hoy marcado');
    ok(d.querySelector(`.bt-c[data-bt-dia="${diaMenos(1)}"]`) ? d.querySelector(`.bt-c[data-bt-dia="${diaMenos(1)}"]`).classList.contains('con') : true, 'ayer tiene punto (si es de este mes)');
    ok(d.querySelector('.bt-dia-cab .bt-sig').disabled, 'no se puede ir a mañana');
    clic(w, '[data-bt-tipo="nota"]');
    await hasta(() => d.querySelectorAll('.bt-l').length === nNota && d.querySelector('[data-bt-tipo="nota"]').getAttribute('aria-pressed') === 'true', `filtro Notas: ${nNota} líneas`);
    clic(w, '[data-bt-tipo="energia"]');
    await hasta(() => /Nada anotado de ese tipo/.test(texto(w, '.bt-dia')), 'filtro Energía hoy: nada de ese tipo');
    clic(w, `.bt-dia-cab [data-bt-dia="${diaMenos(1)}"]`);
    await hasta(() => d.querySelectorAll('.bt-l').length === 2 && /luz/.test(texto(w, '.bt-lineas')), 'día anterior con Energía: 2 líneas');
    ok(d.querySelector('[data-bt-dia="' + hoyTxt() + '"].boton'), 'botón «Hoy» al no estar en hoy');
    clic(w, '[data-bt-tipo=""]');
    await hasta(() => d.querySelectorAll('.bt-l').length === 3, 'Todo ayer: 3 líneas');
    elegir(w, '#bt-fecha', diaMenos(5));
    await hasta(() => d.querySelectorAll('.bt-l').length === 2 && /arrancó/.test(texto(w, '.bt-lineas')), 'ir a hace 5 días con la fecha');
    elegir(w, '#bt-fecha', diaMenos(3));
    await hasta(() => /Ese día no se anotó nada/.test(texto(w, '.bt-dia')), 'día vacío');
    clic(w, '[data-bt="mes-ant"]');
    ok(!d.querySelector(`.bt-c[data-bt-dia="${hoyTxt()}"]`), 'mes anterior en el calendario');
    ok(!d.querySelector('[data-bt="mes-sig"]').disabled, 'se puede volver al mes siguiente');
    clic(w, '[data-bt="mes-sig"]');
    ok(d.querySelector('[data-bt="mes-sig"]').disabled, 'en el mes actual no hay siguiente');
    clic(w, `.bt-c[data-bt-dia="${hoyTxt()}"]`);
    await hasta(() => d.querySelectorAll('.bt-l').length === nHoy, 'clic en hoy del calendario');

    console.log('Resumen por Telegram');
    ok(!d.querySelector('#bt-res .dc-nota') && !d.querySelector('#bt-res fieldset').disabled, 'con Telegram: sin aviso, controles activos');
    ok(d.querySelector('#bt-res [value="no"]').checked && d.querySelector('#bt-res [name=hora]').value === '21', 'por defecto: no, 21:00');
    marcar(w, '#bt-res [value="semanal"]');
    elegir(w, '#bt-res [name=hora]', '8');
    d.querySelector('#bt-res').dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
    await hasta(() => /domingos a las 08:00/.test(texto(w, '#avisos') || d.body.textContent), 'guardado: «los domingos a las 08:00»');
    const rb = (await apiAdmin('GET', '/api/bitacora')).datos.resumen;
    ok(rb.frecuencia === 'semanal' && rb.hora === 8, 'el servidor lo tiene: semanal, 8');
    clic(w, '[data-bt="probar"]');
    await hasta(() => /Mandado a Telegram/.test(texto(w, '#bt-enviado')) && /Resumen de hoy/.test(texto(w, '#bt-enviado')), 'Mandar uno ahora: muestra lo enviado');
    clic(w, '[data-bt-dia="' + diaMenos(1) + '"].bt-c') ;
    await hasta(() => d.querySelector('#bt-res [value="semanal"]') && d.querySelector('#bt-res [value="semanal"]').checked, 'al cambiar de día se conserva el resumen guardado');
    clic(w, `.bt-c[data-bt-dia="${hoyTxt()}"]`);
    await hasta(() => d.querySelector('.bt-l.bt-t-nota .bt-ir'), 'de vuelta en hoy');
    clic(w, '.bt-l.bt-t-nota .bt-ir[href="#/notas/3"]');
    await hasta(() => /Cómo reinicié Mooi/.test(texto(w, '#nt-doc h2')), 'el enlace de la bitácora abre la nota');

    console.log('Sin Telegram');
    p2 = await arrancarFalsa(8855, ['--listo', '--usuarios']);
    const w2 = await abrir(B2);
    const d2 = w2.document;
    await entrar(w2, 'admin');
    await ir(w2, 'notas/bitacora');
    await hasta(() => d2.querySelector('#bt-res'), 'bitácora sin Telegram');
    ok(/Primero hay que vincular Telegram/.test(texto(w2, '#bt-res .dc-nota')), 'explica que hay que vincular Telegram');
    ok(d2.querySelector('#bt-res .dc-nota a[href="#/ajustes/telegram"]'), 'con enlace a Ajustes');
    ok(d2.querySelector('#bt-res fieldset').disabled && d2.querySelector('#bt-res [name=hora]').disabled && d2.querySelector('[data-bt="probar"]').disabled && d2.querySelector('#bt-res [type=submit]').disabled, 'controles desactivados');
  } catch (e) {
    fallos++; console.log('  MAL  · excepción:', e && e.stack || e);
  } finally {
    for (const v of ventanas) try { v.close(); } catch (e) { /* nada */ }
    p.kill(); if (p2) p2.kill();
    console.log(`\n${pasos - fallos}/${pasos} bien${fallos ? ` · ${fallos} mal` : ''}`);
    process.exit(fallos ? 1 : 0);
  }
})();
