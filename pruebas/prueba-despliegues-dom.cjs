/* Prueba con jsdom del encargo 43 (X5): Despliegues (recetas, desplegar y volver, salida en vivo, historial y horario).
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-despliegues-dom.cjs */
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
const simular = (base, b) => fetch(base + '/api/_prueba/despliegues', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(b) });
const t = (w, id, z = '') => `[data-dp-receta="${id}"]${z ? ` [data-z=${z}]` : ''}`;
const DLG = '.bk-capa';
const marcar = (w, e, v) => { e.checked = v; e.dispatchEvent(new w.Event('change', { bubbles: true })); };
const poner = (w, e, v) => { e.value = v; e.dispatchEvent(new w.Event('input', { bubbles: true })); e.dispatchEvent(new w.Event('change', { bubbles: true })); };

async function recetas() {
  const B = 'http://localhost:8941', p = await arrancarFalsa(8941, ['--listo', '--usuarios', '--despliegues']);
  try {
    const w = await abrir(B); await entrar(w, 'admin');
    ok(hay(w, 'a[href="#/despliegues"]'), 'el menú tiene Despliegues');
    await ir(w, 'despliegues'); await hasta(() => $$(w, '[data-dp-receta]').length === 3, 'salen las tres recetas');
    ok(/Blog.*Notas.*Panel de casa/s.test(texto(w, '#dp-cuerpo')), 'por nombre');
    ok(/Producción/.test(texto(w, t(w, 1, 'cab'))) && /En marcha/.test(texto(w, t(w, 1, 'cab'))), 'la de producción lo dice, y está en marcha');
    ok(/v3/.test(texto(w, t(w, 1, 'datos'))) && /v2/.test(texto(w, t(w, 1, 'datos'))) && /nas-casa:\/opt\/panel/.test(texto(w, t(w, 1, 'datos'))), 'versión, anterior y destino');
    ok($$(w, t(w, 1, 'ultimos') + ' li').length === 3, 'sus tres últimos despliegues');
    ok(/Volver a v2/.test(texto(w, t(w, 1, 'botones'))), 'ofrece volver a v2');
    ok(/Falló/.test(texto(w, t(w, 2, 'cab'))) && !hay(w, t(w, 2) + ' [data-bk=volver]'), 'la fallida se ve, y sin anterior no hay volver');
    ok(/Sin desplegar/.test(texto(w, t(w, 3, 'cab'))) && /Todavía ninguna/.test(texto(w, t(w, 3, 'datos'))), 'y la que nunca se desplegó');

    console.log('Desplegar y salida en vivo');
    clic(w, t(w, 3) + ' [data-bk=desplegar]');
    ok(/primer despliegue/i.test(texto(w, DLG)) && /\.env, datos\//.test(texto(w, DLG)), 'avisa de lo que se borra la primera vez y de lo que se conserva');
    ok($(w, DLG + ' [data-dp-conf]').hidden && !/Es producción/.test(texto(w, DLG)), 'sin pedir el nombre');
    $(w, DLG + ' [name=motivo]').value = 'Prueba <b>x</b>'; enviar(w, $(w, DLG + ' form'));
    await hasta(() => /#\/despliegues\/ver\/\d+/.test(w.location.hash) && hay(w, '.dp-salida'), 'pasa a la salida');
    ok(/Receta «Notas»/.test(texto(w, '.dp-salida')) && !hay(w, DLG), 'con la primera línea');
    const nodo = $(w, '.dp-salida').firstChild;
    await hasta(() => /Hecho: v1 en marcha/.test(texto(w, '.dp-salida')), 'la salida llega hasta el final', 12000);
    ok($(w, '.dp-salida').firstChild === nodo, 'añadiendo solo lo nuevo');
    ok((texto(w, '.dp-salida').match(/Copiado\./g) || []).length === 1, 'sin repetir líneas');
    ok(/v1 en marcha/.test(texto(w, '[data-z=nota]')) && /Prueba <b>x<\/b>/.test(texto(w, '[data-z=datos]')), 'dice v1 en marcha, y el motivo tal cual');
    await ir(w, 'despliegues'); await hasta(() => /En marcha/.test(texto(w, t(w, 3, 'cab'))), 'la tarjeta queda en marcha');
    ok(/v1/.test(texto(w, t(w, 3, 'datos'))), 'con v1');

    console.log('Volver y otra vez en marcha');
    clic(w, t(w, 1) + ' [data-bk=volver]');
    ok(/Volver a v2/.test(texto(w, DLG)) && /Es producción/.test(texto(w, DLG)) && /Los datos no vuelven atrás/.test(texto(w, DLG)), 'explica a qué vuelve, que es producción y que los datos no vuelven');
    ok(/no tiene respaldo previo/.test(texto(w, DLG)), 'y que no hay respaldo previo');
    enviar(w, $(w, DLG + ' form')); await hasta(() => hay(w, '.dp-salida'), 'se pone en marcha');
    await ir(w, 'despliegues'); await hasta(() => /Desplegando/.test(texto(w, t(w, 1, 'cab'))), 'la tarjeta dice Desplegando');
    ok(/Ver cómo va/.test(texto(w, t(w, 1, 'botones'))) && !hay(w, t(w, 1) + ' button[data-bk=desplegar]'), 'y lleva a la salida en vez de desplegar');
    await simular(B, { terminar: true });
    await hasta(() => /v2/.test(texto(w, t(w, 1, 'datos') + ' b')), 'al acabar la versión es v2', 8000);
    ok(/«Panel de casa».*en marcha/.test(texto(w, 'body')), 'con aviso');
    ok(/Volver a v1/.test(texto(w, t(w, 1, 'botones'))), 'y ahora la anterior es v1');

    console.log('Fallo y 409');
    const A = await apiComo(B, 'admin'), r2 = (await A('GET', '/api/despliegues/recetas')).datos.recetas.find((x) => x.id === 2);
    await A('PUT', '/api/despliegues/recetas/2', { nombre: 'Blog', repo: r2.repo.id, rama: 'main', equipo: r2.equipo.id, carpeta: r2.carpeta, metodo: 'orden', orden: 'false', conservar: [], produccion: false });
    clic(w, t(w, 2) + ' [data-bk=desplegar]'); await A('POST', '/api/despliegues/recetas/2/desplegar', {});
    enviar(w, $(w, DLG + ' form')); await hasta(() => /Ya hay un despliegue de esta receta en marcha/.test(texto(w, DLG + ' .error')), 'si otra persona se adelantó, lo dice');
    ok(!$(w, DLG + ' button[type=submit]').disabled, 'y el diálogo sigue usable'); clic(w, DLG + ' [data-bk-dlg=cerrar]');
    await simular(B, { terminar: true });
    const u = (await A('GET', '/api/despliegues?receta=2')).datos.despliegues[0];
    await ir(w, 'despliegues/ver/' + u.id); await hasta(() => /No se completó/.test(texto(w, '[data-z=nota]')), 'el fallo se explica');
    ok(/La orden terminó con código 1\./.test(texto(w, '[data-z=nota]')) && /Intentar otra vez/.test(texto(w, '[data-z=botones]')), 'con el motivo e intentar otra vez');
    await ir(w, 'despliegues/ver/999'); await hasta(() => /Ese despliegue no existe/.test(texto(w, '#contenido, main, body')), 'uno que no existe');

    console.log('Historial');
    await ir(w, 'despliegues/historial'); await hasta(() => $$(w, '.dp-hist li').length >= 8, 'salen todos');
    ok(/Claude A \(aprobó admin\)/.test(texto(w, '.dp-hist')), 'con quién lo aprobó');
    poner(w, $(w, '#dp-fil'), '3'); await hasta(() => $$(w, '.dp-hist li').length === 1, 'se filtra por receta');
  } finally { p.kill(); }
}
async function fuera() {
  const B = 'http://localhost:8942', p = await arrancarFalsa(8942, ['--listo', '--usuarios', '--despliegues-fuera']);
  try {
    const w = await abrir(B); await entrar(w, 'admin'); await ir(w, 'despliegues');
    await hasta(() => /Ahora fuera del horario/.test(texto(w, '[data-z=horario]')), 'dice que está fuera del horario');
    clic(w, t(w, 1) + ' [data-bk=desplegar]');
    ok(!$(w, DLG + ' [data-dp-conf]').hidden, 'en producción pide el nombre de entrada');
    enviar(w, $(w, DLG + ' form')); ok(/tal cual/.test(texto(w, DLG + ' .error')) && hay(w, DLG), 'sin el nombre no sigue');
    $(w, DLG + ' [name=confirmar]').value = 'panel de CASA'; enviar(w, $(w, DLG + ' form'));
    await hasta(() => hay(w, '.dp-salida'), 'con el nombre (da igual mayúsculas) sí'); await simular(B, { terminar: true });
    await ir(w, 'despliegues'); await hasta(() => hay(w, t(w, 3) + ' [data-bk=desplegar]'), 'de vuelta');
    clic(w, t(w, 3) + ' [data-bk=desplegar]'); ok($(w, DLG + ' [data-dp-conf]').hidden, 'si no es producción no lo pide'); clic(w, DLG + ' [data-bk-dlg=cerrar]');

    console.log('428 sin esperarlo');
    await simular(B, { fuera: false }); await ir(w, 'despliegues/historial'); await ir(w, 'despliegues');
    await hasta(() => /Ahora dentro del horario/.test(texto(w, '[data-z=horario]')) && hay(w, t(w, 1) + ' button[data-bk=desplegar]'), 'ahora dentro');
    clic(w, t(w, 1) + ' [data-bk=desplegar]'); ok($(w, DLG + ' [data-dp-conf]').hidden, 'dentro no pide el nombre');
    await simular(B, { fuera: true }); enviar(w, $(w, DLG + ' form'));
    await hasta(() => !$(w, DLG + ' [data-dp-conf]').hidden, 'si el horario se cerró entretanto, lo pide');
    $(w, DLG + ' [name=confirmar]').value = 'Panel de casa'; enviar(w, $(w, DLG + ' form')); await hasta(() => hay(w, '.dp-salida'), 'y sigue'); await simular(B, { terminar: true });

    console.log('Horario');
    await ir(w, 'despliegues/horario'); await hasta(() => hay(w, '.dp-horario'), 'se abre el horario');
    const f = $(w, '.dp-horario'), dias = () => $$(w, '.dp-horario [name=dia]');
    ok(f.elements.activo.checked && dias().filter((x) => x.checked).map((x) => x.value).join() === '1,2,3,4,5' && f.elements.desde.value === '23:00', 'con lo guardado');
    ok(dias()[0].value === '1' && dias()[6].value === '0', 'la semana empieza en lunes');
    ok(/fuera/i.test(texto(w, '#dp-ahora')) && texto(w, '#dp-cruza').trim().length > 5, 'dice que ahora está fuera y que cruza la medianoche');
    dias().forEach((x) => marcar(w, x, false)); enviar(w, f); await hasta(() => !$(w, '.dp-horario .error').hidden, 'sin días no deja');
    marcar(w, dias()[6], true); poner(w, f.elements.desde, '01:30'); enviar(w, f);
    const A = await apiComo(B, 'admin'); let h; for (let i = 0; i < 20; i++) { h = (await A('GET', '/api/despliegues/horario')).datos.horario; if (h.desde === '01:30') break; await espera(50); }
    ok(h.dias.join() === '0' && h.desde === '01:30' && h.hasta === '05:00' && h.activo, 'se guarda (domingo = 0)');
  } finally { p.kill(); }
}
async function formulario() {
  const B = 'http://localhost:8943', p = await arrancarFalsa(8943, ['--listo', '--usuarios']);
  try {
    const w = await abrir(B); await entrar(w, 'admin'); await ir(w, 'despliegues');
    await hasta(() => /Aún no despliegas nada/.test(texto(w, '#dp-cuerpo')), 'sin recetas lo explica');
    await ir(w, 'despliegues/nueva'); await hasta(() => hay(w, '.dp-form'), 'se abre el formulario');
    const f = $(w, '.dp-form'), err = () => texto(w, '.dp-form .error'), e = f.elements, A = await apiComo(B, 'admin');
    ok(e.rama.value === 'main' && $(w, '[data-dp-orden]').hidden && $(w, '[data-dp-prod]').hidden, 'main y Compose de entrada, sin orden ni respaldo');
    ok($$(w, '.dp-form [name=conservar]').map((x) => x.value).join() === '.env,datos/', 'conserva .env y datos/');
    enviar(w, f); await hasta(() => err(), 'sin nombre no guarda');
    e.nombre.value = 'Mi <i>web</i>'; e.carpeta.value = '/etc'; enviar(w, f); await hasta(() => /carpeta/i.test(err()), 'una carpeta del sistema no vale');
    poner(w, e.carpeta, '/opt/web'); marcar(w, $(w, '.dp-form [name=metodo][value=orden]'), true); ok(!$(w, '[data-dp-orden]').hidden, 'con orden propia sale su campo');
    enviar(w, f); await hasta(() => /orden/i.test(err()), 'y hay que escribirla'); poner(w, e.orden, 'npm ci\nnpm start');
    clic(w, '[data-dp-mas]'); const c = $$(w, '.dp-form [name=conservar]'); ok(c.length === 3, 'se añade otra ruta que conservar'); poner(w, c[2], 'subidas/'); clic(w, '[data-dp-menos]');
    marcar(w, e.produccion, true); ok(!$(w, '[data-dp-prod]').hidden, 'en producción ofrece respaldo previo');
    enviar(w, f); await hasta(() => w.location.hash === '#/despliegues' && hay(w, '[data-dp-receta]'), 'se guarda y vuelve');
    ok(/Mi <i>web<\/i>/.test(texto(w, '#dp-cuerpo')), 'con su nombre tal cual');
    let r = (await A('GET', '/api/despliegues/recetas')).datos.recetas[0];
    ok(r.conservar.join() === 'datos/,subidas/' && r.orden === 'npm ci\nnpm start' && r.produccion && r.respaldo === null, 'el núcleo recibe lo escrito');
    await ir(w, 'despliegues/editar/' + r.id); await hasta(() => hay(w, '.dp-form') && $(w, '.dp-form').elements.nombre.value === 'Mi <i>web</i>', 'Editar trae sus datos');
    ok(!$(w, '[data-dp-orden]').hidden && $(w, '.dp-form').elements.produccion.checked, 'con la orden y producción');
    $(w, '.dp-form').elements.nombre.value = 'Web'; marcar(w, $(w, '.dp-form [name=metodo][value=compose]'), true); enviar(w, $(w, '.dp-form'));
    await hasta(() => /Web/.test(texto(w, '[data-dp-receta]')), 'se cambia'); r = (await A('GET', '/api/despliegues/recetas')).datos.recetas[0];
    ok(r.nombre === 'Web' && r.metodo === 'compose' && r.orden === null, 'y queda en Compose');
    await ir(w, 'despliegues/nueva'); await hasta(() => hay(w, '.dp-form') && $(w, '.dp-form').elements.nombre.value === '', 'otra nueva, en blanco');
    $(w, '.dp-form').elements.nombre.value = 'Web'; $(w, '.dp-form').elements.carpeta.value = '/opt/b'; enviar(w, $(w, '.dp-form')); await hasta(() => /Ya hay una receta con ese nombre/.test(err()), 'nombre repetido');
    await ir(w, 'despliegues/editar/' + r.id); await hasta(() => hay(w, 'button[data-bk=quitar]'), 'Editar deja quitarla');
    clic(w, 'button[data-bk=quitar]'); ok(/se queda como está/.test(texto(w, DLG)), 'aclara que lo desplegado sigue'); enviar(w, $(w, DLG + ' form'));
    await hasta(() => /Aún no despliegas nada/.test(texto(w, '#dp-cuerpo')), 'y se quita');
    await ir(w, 'despliegues/editar/99'); await hasta(() => /no existe/i.test(texto(w, '#dp')), 'una que no existe');

    const us = (await A('GET', '/api/usuarios')).datos, u = (us.usuarios || us).find((y) => y.rol !== 'administrador');
    const v = await abrir(B); await entrar(v, u.usuario); await ir(v, 'despliegues'); await espera(300);
    ok(!hay(v, '#dp') && !hay(v, 'a[href="#/despliegues"]'), 'un miembro no la ve');
  } finally { p.kill(); }
}
async function faltas() {
  const B = 'http://localhost:8944', p = await arrancarFalsa(8944, ['--listo', '--usuarios']);
  try {
    const A = await apiComo(B, 'admin'), q = (await A('GET', '/api/equipos')).datos, l = (q.equipos || q).filter((x) => !x.local);
    for (const x of l) await A('DELETE', '/api/equipos/' + x.id);
    const w = await abrir(B); await entrar(w, 'admin'); await ir(w, 'despliegues/nueva');
    await hasta(() => hay(w, '.dp-falta') && !hay(w, '.dp-form'), 'sin equipos por SSH dice qué falta antes del formulario');
  } finally { p.kill(); }
}
(async () => {
  try { await Promise.all([recetas(), fuera(), formulario(), faltas()]); } catch (e) { ok(false, 'excepción: ' + (e && e.stack || e)); }
  ventanas.forEach((w) => w.close());
  console.log(fallos ? `${pasos - fallos}/${pasos} bien · ${fallos} mal` : `${pasos}/${pasos} bien`);
  process.exit(fallos ? 1 : 0);
})();
