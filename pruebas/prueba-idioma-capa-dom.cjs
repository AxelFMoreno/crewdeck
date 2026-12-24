/* Prueba con jsdom de la capa de traducción (decisión del proyecto, 2026-12-22: cada persona elige español o inglés).
   Con idioma «en»: el menú y los títulos salen en inglés, lo que aparece después también (texto, plantillas con datos,
   atributos), y no se tocan lo marcado translate="no", .md, .mono ni code. Otra persona con «es» lo ve en español.
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-idioma-capa-dom.cjs */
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
function arrancarFalsa(puerto, extra) {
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

const navTxt = (w) => $$(w, 'nav a, #nav a, .nav a').map((a) => a.textContent).join(' | ');

async function ingles() {
  const B = 'http://localhost:8994', p = await arrancarFalsa(8994, ['--listo', '--usuarios', '--ingles']);
  try {
    const w = await abrir(B, '#/inicio');
    await entrar(w, 'admin');
    await hasta(() => /Home/.test(navTxt(w)) && /Settings/.test(navTxt(w)), 'admin en inglés: el menú dice Home y Settings');
    ok(!/\bInicio\b|\bAjustes\b/.test(navTxt(w)), `sin Inicio ni Ajustes en el menú (${navTxt(w).slice(0, 160)})`);
    ok(w.document.documentElement.lang === 'en', 'html lang="en"');
    const caja = w.document.createElement('div');
    caja.innerHTML = '<p id="t1">Cambios guardados.</p><p id="t2">«notas.txt» borrado.</p><input id="t3" placeholder="Nombre de la carpeta">'
      + '<p id="t4" translate="no">Cambios guardados.</p><div class="md"><p id="t5">Cambios guardados.</p></div>'
      + '<span id="t6" class="mono">Cambios guardados.</span><p id="t7">Esto lo escribió alguien a mano</p>'
      + '<p id="t8">Hola <b>Ana</b>. Lo demás se configura después desde Ajustes, sin reinstalar.</p>'
      + '<p id="t9">Apagar: Dufs</p><p id="t10">/dev/vdb · 8 GB · vacío</p>'
      + '<p id="t11">Cada agente vive en su propio contenedor, con su carpeta de trabajo y algo más.</p>'
      + '<p id="t12">Usuario de este servidor raro</p><p id="t13">Forgejo: el historial de todo, sin depender de nada raro.</p>'
      + '<p id="t14">Ya existe «mis notas de viaje.txt» en esta carpeta.</p>';
    w.document.body.appendChild(caja);
    await hasta(() => texto(w, '#t1') === 'Changes saved.', 'texto nuevo traducido al aparecer');
    ok(texto(w, '#t2') === '«notas.txt» deleted.', `plantilla con dato pegado: ${texto(w, '#t2')}`);
    ok($(w, '#t3').placeholder === 'Folder name', 'atributo placeholder');
    ok(texto(w, '#t4') === 'Cambios guardados.', 'translate="no" no se toca');
    ok(texto(w, '#t5') === 'Cambios guardados.', 'lo que va en .md (notas, chat) no se toca');
    ok(texto(w, '#t6') === 'Cambios guardados.', '.mono no se toca');
    ok(texto(w, '#t7') === 'Esto lo escribió alguien a mano', 'lo desconocido se queda igual');
    ok(/The rest is set up later from Settings, without reinstalling\./.test(texto(w, '#t8')), `trozo tras una etiqueta en línea: ${texto(w, '#t8')}`);
    ok(texto(w, '#t9') === 'Turn off: Dufs', `«Etiqueta: dato»: ${texto(w, '#t9')}`);
    ok(texto(w, '#t10') === '/dev/vdb · 8 GB · empty', `partes con «·»: ${texto(w, '#t10')}`);
    ok(/^Cada agente vive/.test(texto(w, '#t11')), `una plantilla no traduce una palabra suelta de una frase desconocida: ${texto(w, '#t11')}`);
    ok(texto(w, '#t12') === 'Usuario de este servidor raro', `ni con la palabra pegada al dato: ${texto(w, '#t12')}`);
    ok(texto(w, '#t13') === 'Forgejo: el historial de todo, sin depender de nada raro.', `ni el «de» del medio: ${texto(w, '#t13')}`);
    ok(texto(w, '#t14') === '«mis notas de viaje.txt» already exists in this folder.', `un dato entre comillas puede tener espacios: ${texto(w, '#t14')}`);
    $(w, '#t1').textContent = 'Nota guardada.';
    await hasta(() => texto(w, '#t1') === 'Note saved.', 'si el texto cambia, se vuelve a traducir');
    $(w, '#t3').setAttribute('title', 'Cambios guardados.');
    await hasta(() => $(w, '#t3').title === 'Changes saved.', 'atributo cambiado después (title)');
    await ir(w, 'ajustes');
    await hasta(() => /Settings/.test(texto(w, '#titulo')), `título de página en inglés (${texto(w, '#titulo')})`);
    await hasta(() => $(w, '[data-perso=idioma]'), 'Ajustes tiene el selector de idioma');
    ok($(w, '[data-perso=idioma] option[value=en]').textContent === 'English', 'la opción ya no dice «beta»');
    await espera(1500);
    const temas = [...w.document.querySelectorAll('main .temas .tema')].map((x) => x.textContent.trim());
    ok(temas.includes('Light') && temas.includes('Automatic'), `los temas en inglés: ${temas.join(', ')}`);
    ok(texto(w, '#aj-cuenta') === 'Account', `título «Cuenta» de Ajustes: ${texto(w, '#aj-cuenta')}`);
    const sel = $(w, '[data-perso=idioma]');
    sel.value = 'es'; sel.dispatchEvent(new w.Event('change', { bubbles: true }));
    await hasta(() => /Inicio/.test(navTxt(w)) && /Ajustes/.test(texto(w, '#titulo')), 'admin cambia a español: menú y título en español sin recargar');
    await hasta(() => texto(w, '#t1') === 'Nota guardada.' && $(w, '#t3').placeholder === 'Nombre de la carpeta' && $(w, '#t3').title === 'Cambios guardados.', 'lo que ya estaba en pantalla vuelve a su texto original');
    ok(/Idioma cambiado/.test(aviso(w)), `el aviso sale en español (${aviso(w)})`);
    const p3 = w.document.createElement('p'); p3.id = 'e3'; p3.textContent = 'Cambios guardados.'; w.document.body.appendChild(p3);
    await espera(300);
    ok(texto(w, '#e3') === 'Cambios guardados.', 'y la capa queda apagada');
    await espera(1500);
    w.close();

    // Otra persona elige español: lo ve en español aunque el servidor y admin estén en inglés.
    const lucia = await apiComo(B, 'lucia');
    const r = await lucia('PATCH', '/api/yo', { idioma: 'es' });
    ok(r.estado === 200, 'lucia elige español');
    const w2 = await abrir(B, '#/inicio');
    await entrar(w2, 'lucia');
    await hasta(() => /Inicio/.test(navTxt(w2)), 'lucia ve el menú en español');
    ok(!/\bHome\b/.test(navTxt(w2)), 'sin Home');
    const p2 = w2.document.createElement('p'); p2.id = 'e1'; p2.textContent = 'Cambios guardados.'; w2.document.body.appendChild(p2);
    await espera(300);
    ok(texto(w2, '#e1') === 'Cambios guardados.', 'en español la capa no toca nada');
    w2.close();
  } finally { p.kill(); }
}

// ?faltan=en con la cuenta en inglés: traduce y además junta lo que no encuentra (encargo de Claude, 2026-12-22).
async function faltan() {
  const B = 'http://localhost:8996', p = await arrancarFalsa(8996, ['--listo', '--usuarios', '--ingles']);
  try {
    const w = await abrir(B, '?faltan=en#/inicio');
    await entrar(w, 'admin');
    await hasta(() => /Home/.test(navTxt(w)) && /Settings/.test(navTxt(w)), '?faltan=en con la cuenta en inglés: el menú sale en inglés');
    const q = w.document.createElement('p'); q.textContent = 'Un texto que el diccionario no tiene'; w.document.body.appendChild(q);
    await hasta(() => w.__crewdeckFaltan && w.__crewdeckFaltan.has('Un texto que el diccionario no tiene'), 'y junta lo que no encuentra');
    await espera(1500);
    w.close();
  } finally { p.kill(); }
}

(async () => {
  try { console.log('Inglés y español'); await ingles(); console.log('?faltan=en'); await faltan(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
