/* Prueba con jsdom del encargo 51: Tareas programadas (lista, ejecutar ahora, encender y apagar, formulario con
   atajos y cron, contraseña, historial y quitar).  NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-tareas-dom.cjs */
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
const tj = (id, z = '') => `[data-ta-tarea="${id}"]${z ? ` [data-z=${z}]` : ''}`;
const marcar = (w, e, v) => { e.checked = v; e.dispatchEvent(new w.Event('change', { bubbles: true })); };
const poner = (w, e, v) => { e.value = v; e.dispatchEvent(new w.Event('input', { bubbles: true })); e.dispatchEvent(new w.Event('change', { bubbles: true })); };
const vistaPrevia = (w) => texto(w, '.ta-vista');

async function lista() {
  const B = 'http://localhost:8951', p = await arrancarFalsa(8951, ['--listo', '--usuarios', '--tareas']);
  try {
    const A = await apiComo(B, 'admin');
    const w = await abrir(B); await entrar(w, 'admin');
    ok(hay(w, 'a[href="#/tareas"]'), 'el menú tiene Tareas programadas');
    await ir(w, 'tareas'); await hasta(() => $$(w, '[data-ta-tarea]').length === 2, 'salen las dos tareas');
    ok(/Limpiar la caché.*Revisar respaldos/s.test(texto(w, '#ta-cuerpo')), 'por nombre');
    ok(/Cada día a las 03:00/.test(texto(w, tj(1, 'datos'))) && /web en este servidor/.test(texto(w, tj(1, 'datos'))) && /\/tmp\/cache/.test(texto(w, tj(1, 'datos'))), 'cuándo, dónde y la orden');
    ok(/Bien/.test(texto(w, tj(1, 'cab'))) && /Falló/.test(texto(w, tj(2, 'cab'))), 'el estado de la última vez');
    ok(/Los lunes a las 09:00/.test(texto(w, tj(2, 'datos'))) && /Mensaje/.test(texto(w, tj(2, 'datos'))), 'la de agentes enseña su mensaje');
    ok(!/Apagada/.test(texto(w, tj(1, 'datos'))) && /\d/.test(texto(w, tj(1, 'datos'))), 'con su próxima vez');

    console.log('Ejecutar ahora');
    clic(w, tj(1) + ' [data-bk=ahora]');
    await hasta(() => /#\/tareas\/ver\/\d+/.test(w.location.hash) && hay(w, '.dp-salida'), 'pasa a la salida');
    await hasta(() => /Bien/.test(texto(w, '[data-z=cab]')) && /hecho: /.test(texto(w, '.dp-salida')), 'termina bien, con su salida', 4000);
    ok(/admin/.test(texto(w, '[data-z=datos]')), 'dice quién la lanzó');

    console.log('Encender y apagar');
    await ir(w, 'tareas'); await hasta(() => hay(w, '[data-ta-activa="1"]'), 'vuelve a la lista');
    marcar(w, $(w, '[data-ta-activa="1"]'), false);
    await hasta(() => /Apagada/.test(texto(w, tj(1, 'cab'))), 'apagarla se ve en la tarjeta');
    ok((await A('GET', '/api/tareas')).datos.tareas.find((x) => x.id === 1).activa === false, 'y en el núcleo');
    marcar(w, $(w, '[data-ta-activa="1"]'), true);
    await hasta(() => !/Apagada/.test(texto(w, tj(1, 'cab'))), 'y encenderla otra vez');

    console.log('Historial');
    await ir(w, 'tareas/historial'); await hasta(() => $$(w, '#ta-hist li').length === 3, 'las tres veces');
    poner(w, $(w, '#ta-fil'), '2'); await hasta(() => $$(w, '#ta-hist li').length === 1 && /Falló/.test(texto(w, '#ta-hist')), 'filtra por tarea');

    const v = await abrir(B); await entrar(v, 'lucia'); await ir(v, 'tareas'); await espera(300);
    ok(!hay(v, 'a[href="#/tareas"]') && !$$(v, '[data-ta-tarea]').length, 'un miembro no la ve');
  } finally { p.kill(); }
}

async function formulario() {
  const B = 'http://localhost:8952', p = await arrancarFalsa(8952, ['--listo', '--usuarios', '--tareas']);
  try {
    const A = await apiComo(B, 'admin');
    const w = await abrir(B); await entrar(w, 'admin');
    await ir(w, 'tareas/nueva'); await hasta(() => hay(w, '.ta-form'), 'abre el formulario');
    const f = $(w, '.ta-form'), E = f.elements;
    ok(E.tipo.value === 'contenedor' && !$(w, '[data-ta-clave]').hidden, 'empieza con un contenedor, y pide la contraseña');
    await hasta(() => /Cada día a las 03:00/.test(vistaPrevia(w)), 'vista previa del horario');
    poner(w, E.modo, 'semana');
    await hasta(() => /De lunes a viernes a las 03:00/.test(vistaPrevia(w)), 'atajo de días de la semana');
    marcar(w, $$(w, '[name=dias]').find((x) => x.value === '5'), false);
    await hasta(() => /Los lunes, martes, miércoles y jueves a las 03:00/.test(vistaPrevia(w)), 'quitar el viernes');
    poner(w, E.modo, 'avanzado'); poner(w, E.cron, '* * * * *');
    await hasta(() => /12 veces por hora/.test(vistaPrevia(w)) && $(w, '.ta-vista').classList.contains('mal'), 'demasiado seguido se dice antes de guardar');
    poner(w, E.cron, '0 0 31 2 *'); await hasta(() => /no toca nunca/.test(vistaPrevia(w)), 'y un horario que no toca nunca');
    poner(w, E.cron, '30 2 * * 0'); await hasta(() => /Los domingos a las 02:30/.test(vistaPrevia(w)), 'cron a mano en palabras');

    poner(w, E.nombre, 'Rotar registros'); poner(w, E.contenedor, 'web'); poner(w, E.orden, 'false');
    enviar(w, f); await hasta(() => /contraseña/.test(texto(w, '.ta-form .error')), 'sin contraseña no lo envía');
    poner(w, E.contrasena, 'mala-clave'); enviar(w, f);
    await hasta(() => /no es correcta/.test(texto(w, '.ta-form .error')) && E.contrasena.value === '', 'una contraseña mala se rechaza y se borra');
    poner(w, E.contrasena, 'prueba1234'); enviar(w, f);
    await hasta(() => w.location.hash === '#/tareas' && $$(w, '[data-ta-tarea]').length === 3, 'con la buena se crea');
    const n = (await A('GET', '/api/tareas')).datos.tareas.find((x) => x.nombre === 'Rotar registros');
    ok(n && n.cron === '30 2 * * 0' && n.contenedor === 'web' && n.equipo === null && n.limite_min === 10 && n.avisar, 'guarda lo que se escribió');

    console.log('Una que falla');
    clic(w, tj(n.id) + ' [data-bk=ahora]');
    await hasta(() => /Falló/.test(texto(w, '[data-z=cab]')) && /Código de salida/.test(texto(w, '[data-z=datos]')), 'falla y enseña su código', 4000);

    console.log('Editar');
    await ir(w, 'tareas/editar/' + n.id); await hasta(() => hay(w, '.ta-form') && $(w, '.ta-form').elements.modo.value === 'semana', 'abre con el atajo que le toca (los domingos)');
    const g = $(w, '.ta-form'), G = g.elements;
    ok($(w, '[data-ta-clave]').hidden, 'sin cambiar la orden no pide contraseña');
    poner(w, G.modo, 'dia'); poner(w, G.hora, '04:15');
    await hasta(() => /Cada día a las 04:15/.test(vistaPrevia(w)), 'cambia el horario');
    poner(w, G.limite_min, '30'); enviar(w, g);
    await hasta(() => w.location.hash === '#/tareas', 'se guarda sin contraseña');
    const n2 = (await A('GET', '/api/tareas')).datos.tareas.find((x) => x.id === n.id);
    ok(n2.cron === '15 4 * * *' && n2.limite_min === 30, 'con el horario y el límite nuevos');
    await ir(w, 'tareas/editar/' + n.id); await hasta(() => hay(w, '.ta-form'), 'otra vez');
    poner(w, $(w, '.ta-form').elements.orden, 'logrotate /etc/logrotate.conf');
    ok(!$(w, '[data-ta-clave]').hidden, 'cambiar la orden sí la pide');
    ok((await A('PUT', '/api/tareas/' + n.id, { ...n2, equipo: null, orden: 'otra' })).estado === 428, 'el núcleo también');

    console.log('Mensaje a agentes');
    await ir(w, 'tareas/nueva'); await hasta(() => hay(w, '.ta-form'), 'formulario nuevo');
    const h = $(w, '.ta-form'), H = h.elements;
    marcar(w, $$(w, '[name=tipo]').find((x) => x.value === 'agente'), true);
    ok($(w, '[data-ta-clave]').hidden && !$(w, '[data-ta-para="agente"]').hidden && $(w, '[data-ta-para="contenedor equipo"]').hidden, 'cambia los campos y no pide contraseña');
    ok($$(w, '[name=agentes]').length >= 1, 'enseña los agentes de la sala');
    poner(w, H.nombre, 'Resumen del lunes'); poner(w, H.mensaje, 'Haz un resumen de lo de la semana.');
    marcar(w, $$(w, '[name=agentes]')[0], true);
    enviar(w, h); await hasta(() => w.location.hash === '#/tareas' && $$(w, '[data-ta-tarea]').length === 4, 'se crea');
    const ag = (await A('GET', '/api/tareas')).datos.tareas.find((x) => x.nombre === 'Resumen del lunes');
    ok(ag && ag.tipo === 'agente' && ag.agentes.length === 1 && ag.orden === null && ag.equipo === null, 'solo con lo de su tipo');

    console.log('Quitar');
    await ir(w, 'tareas/editar/' + ag.id); await hasta(() => hay(w, 'button[data-bk=quitar]'), 'Editar deja quitarla');
    clic(w, 'button[data-bk=quitar]'); ok(/historial/.test(texto(w, DLG)), 'avisa que se borra el historial'); enviar(w, $(w, DLG + ' form'));
    await hasta(() => w.location.hash === '#/tareas' && $$(w, '[data-ta-tarea]').length === 3, 'y se quita');
    await ir(w, 'tareas/editar/99'); await hasta(() => /no existe/i.test(texto(w, '#ta')), 'una que no existe');
  } finally { p.kill(); }
}

async function vacia() {
  const B = 'http://localhost:8953', p = await arrancarFalsa(8953, ['--listo']);
  try {
    const w = await abrir(B); await entrar(w, 'admin'); await ir(w, 'tareas');
    await hasta(() => /Aún no tienes tareas programadas/.test(texto(w, '#ta-cuerpo')) && hay(w, '#ta-cuerpo a[href="#/tareas/nueva"]'), 'sin tareas explica qué son y ofrece crear la primera');
  } finally { p.kill(); }
}

(async () => {
  try { await Promise.all([lista(), formulario(), vacia()]); } catch (e) { ok(false, 'excepción: ' + (e && e.stack || e)); }
  ventanas.forEach((w) => w.close());
  console.log(fallos ? `${pasos - fallos}/${pasos} bien · ${fallos} mal` : `${pasos}/${pasos} bien`);
  process.exit(fallos ? 1 : 0);
})();
