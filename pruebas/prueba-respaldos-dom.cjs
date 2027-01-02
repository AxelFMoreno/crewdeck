/* Prueba con jsdom del encargo 37 (fase 5, X2): Respaldos. Tarjetas, trabajos en marcha, asistente (crear, editar, destino fijo,
   S3 y clave existente), clave, copias, restaurar, historial, quitar, sin restic y permisos.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-respaldos-dom.cjs */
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
const tarj = (w, n) => [...w.document.querySelectorAll('.bk-receta')].find((x) => x.querySelector('h2,h3').textContent === n);
const boton = (z, a) => z.querySelector(`[data-bk="${a}"]`);
const sig = (w) => enviar(w, w.document.querySelector('.bk-asis'));
const pasoVisible = (w) => [...w.document.querySelectorAll('[data-paso]')].findIndex((x) => !x.hidden);
const err = (w, z = '.bk-asis') => { const e = w.document.querySelector(z + ' .error'); return e && !e.hidden ? e.textContent : ''; };

(async () => {
  const B = 'http://localhost:8861', B2 = 'http://localhost:8862';
  const p = await arrancarFalsa(8861, ['--listo', '--usuarios', '--respaldos']);
  let p3; // la de las copias ajenas
  const p2 = await arrancarFalsa(8862, ['--listo', '--usuarios', '--sin-restic']);
  try {
    const apiA = await apiComo(B, 'admin');
    const lista = async () => (await apiA('GET', '/api/respaldos')).datos.recetas;
    const w = await abrir(B), d = w.document;
    await entrar(w, 'admin');
    console.log('Recetas');
    ok(d.querySelector('a[href="#/respaldos"]'), 'Respaldos está en el menú');
    await ir(w, 'respaldos');
    await hasta(() => d.querySelectorAll('.bk-receta').length === 2, 'dos tarjetas');
    const fo = tarj(w, 'Fotos y documentos'), nu = tarj(w, 'Nube de la casa');
    ok(/Al día/.test(fo.textContent) && /Todos los días a las 03:00/.test(fo.textContent), 'al día y cada cuánto');
    ok(/Carpeta fotos/.test(fo.textContent) && /Datos de Crewdeck/.test(fo.textContent) && /\/mnt\/crewdeck\/respaldos\/casa/.test(fo.textContent), 'qué y a dónde');
    ok(/3 copias/.test(fo.textContent), 'cuántas copias');
    ok(/Falló/.test(nu.textContent) && /clave de acceso no es válida/.test(nu.textContent) && /Cada semana a las 04:00/.test(nu.textContent), 'el fallo se explica');
    ok(/Guarda la clave/.test(fo.textContent), 'recuerda guardar la clave');
    boton(fo, 'ahora').click();
    await hasta(() => /Respaldando/.test(fo.textContent) && fo.querySelector('[role=progressbar]'), 'respaldar ahora: en marcha con barra');
    ok(!boton(fo, 'ahora') && boton(fo, 'cancelar'), 'en marcha solo se puede cancelar');
    await hasta(() => { const b = fo.querySelector('[role=progressbar]'); return b && b.hasAttribute('aria-valuenow') && /GB de/.test(fo.textContent); }, 'porcentaje y datos', 9000);
    await hasta(() => boton(fo, 'ahora') && /4 copias/.test(fo.textContent), 'termina solo y suma la copia', 14000);
    boton(nu, 'probar').click();
    await hasta(() => /Probando/.test(nu.textContent), 'probar restauración en marcha');
    w.__confirmar = false; boton(nu, 'cancelar').click(); await espera(400);
    ok((await lista()).find((r) => r.id === 2).trabajo.corriendo, 'cancelar pide confirmación');
    w.__confirmar = true; boton(nu, 'cancelar').click();
    await hasta(() => /Cancelado/.test(nu.textContent) && !boton(nu, 'cancelar'), 'cancelado');

    console.log('Historial');
    clic(w, '#bk-t-historial');
    await hasta(() => d.querySelectorAll('.bk-hist li').length === 7, 'siete entradas');
    const hh = texto(w, '.bk-hist');
    ok(/programado/.test(hh) && /por admin/.test(hh) && /Cancelado/.test(hh) && /Falló/.test(hh) && /Restauración/.test(hh), 'quién, acción y resultado');
    ok(w.location.hash === '#/respaldos/historial', 'dirección propia');

    console.log('Ficha, clave y copias');
    await ir(w, 'respaldos/receta/1');
    await hasta(() => d.querySelectorAll('#bk-copias li').length === 4, 'cuatro copias');
    ok(/La más nueva/.test(texto(w, '#bk-copias li')), 'la más nueva primero');
    ok(/nadie podrá recuperarlas/.test(texto(w, '.bk-clave')), 'explica qué pasa sin la clave');
    clic(w, '.bk-clave [data-bk=clave]');
    ok(d.activeElement.name === 'mi_contrasena', 'pide mi contraseña');
    enviar(w, d.querySelector('.bk-capa form'));
    ok(/Escribe tu contraseña/.test(err(w, '.bk-capa')), 'sin contraseña no sigue');
    escribir(w, '.bk-capa [name=mi_contrasena]', 'mala'); enviar(w, d.querySelector('.bk-capa form'));
    await hasta(() => /incorrecta/.test(err(w, '.bk-capa')) && d.querySelector('.bk-capa [name=mi_contrasena]').value === '', 'contraseña mala: avisa y limpia');
    escribir(w, '.bk-capa [name=mi_contrasena]', 'prueba1234'); enviar(w, d.querySelector('.bk-capa form'));
    await hasta(() => /^marea\d+-tinta/.test(texto(w, '.bk-capa code')), 'muestra la clave');
    clic(w, '[data-bk-guardada]');
    ok(!d.querySelector('.bk-capa') && !d.querySelector('.bk-clave') && d.querySelector('.bk-clave-ok'), '«Ya la guardé» recoge el aviso');
    ok(!/marea/.test(d.body.textContent) && !/marea/.test(JSON.stringify({ ...w.localStorage })), 'la clave no queda en la página ni guardada');
    const br = d.querySelectorAll('#bk-copias [data-bk=restaurar]')[1];
    br.click();
    ok(/No se sobrescribe nada/.test(texto(w, '.bk-capa')) && d.querySelector('[data-bk-ruta]').hidden, 'restaurar: avisa que va a una carpeta nueva');
    marcar(w, '.bk-capa [value=ruta]');
    ok(!d.querySelector('[data-bk-ruta]').hidden, 'se puede elegir una ruta');
    escribir(w, '.bk-capa [name=mi_contrasena]', 'prueba1234'); enviar(w, d.querySelector('.bk-capa form'));
    ok(/ruta completa/.test(err(w, '.bk-capa')), 'la ruta se revisa');
    clic(w, '[data-bk-r]');
    ok(d.querySelector('.bk-capa [name=ruta]').value === '/mnt/crewdeck/fotos', 'las rutas de la copia se tocan');
    enviar(w, d.querySelector('.bk-capa form'));
    await hasta(() => /\/mnt\/crewdeck\/respaldos\/restaurado-/.test(texto(w, '.bk-capa code')), 'muestra el destino');
    d.querySelector('.bk-capa').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    ok(!d.querySelector('.bk-capa'), 'Escape cierra');
    await hasta(() => /Restaurando/.test(texto(w, '.bk-receta')) && d.querySelector('#bk-copias [data-bk=restaurar]').disabled, 'restaurando: no deja lanzar otra');
    await hasta(() => /Restaurado en/.test(texto(w, '.bk-receta')), 'al terminar dice dónde quedó', 14000);

    console.log('Asistente: crear');
    await ir(w, 'respaldos/nueva');
    await hasta(() => d.querySelector('.bk-asis'), 'asistente');
    ok(pasoVisible(w) === 0 && d.querySelectorAll('[name=origen]').length === 9, 'todos los orígenes posibles');
    ok(d.querySelector('[name=origen][data-tipo=forgejo]') && /Forgejo de Crewdeck/.test(d.querySelector('[name=origen][data-tipo=forgejo]').closest('label').textContent), 'Forgejo de Crewdeck como origen');
    sig(w); ok(/al menos una/.test(err(w)), 'hay que elegir algo');
    marcar(w, '[name=origen][data-tipo=crewdeck]'); marcar(w, '[name=origen][data-tipo=volumen]');
    sig(w); ok(pasoVisible(w) === 1 && err(w) === '', 'paso 2');
    sig(w); ok(/carpeta de destino/.test(err(w)), 'falta el destino');
    clic(w, '[data-bk-d="/mnt/crewdeck/respaldos/copias-crewdeck"]');
    marcar(w, '[name=dtipo][value=s3]');
    ok(!d.querySelector('[data-dest=s3]').hidden && d.querySelector('[data-dest=disco]').hidden, 'campos de la nube');
    escribir(w, '[name=endpoint]', 'https://s3.ejemplo.com/algo'); sig(w); ok(/sin nada detrás/.test(err(w)), 'dirección con ruta: no');
    escribir(w, '[name=endpoint]', 'https://s3.ejemplo.com/'); escribir(w, '[name=bucket]', 'mi-bucket'); sig(w);
    ok(/clave de acceso/.test(err(w)), 'pide las claves de la nube');
    ok(d.querySelector('[name=secret]').type === 'password', 'la secreta va oculta');
    marcar(w, '[name=dtipo][value=disco]'); sig(w);
    ok(pasoVisible(w) === 2, 'paso 3');
    marcar(w, '[name=cada_horas]'); d.querySelector('[name=cada_horas]').value = '6'; d.querySelector('[name=cada_horas]').dispatchEvent(new w.Event('change', { bubbles: true }));
    ok(d.querySelector('[data-bk-hora]').hidden, 'la hora solo sale desde 24 h');
    escribir(w, '[name=diarios]', '-1'); sig(w); ok(/0 a 1000/.test(err(w)), 'retención revisada');
    escribir(w, '[name=diarios]', '5'); sig(w);
    ok(pasoVisible(w) === 3 && /Cada 6 horas/.test(texto(w, '#bk-resumen')) && /5 diarias, 4 semanales y 12 mensuales/.test(texto(w, '#bk-resumen')), 'resumen');
    ok(/Datos de Crewdeck y/.test(d.querySelector('[name=nombre]').value), 'propone un nombre');
    escribir(w, '[name=nombre]', 'Nube de la casa'); sig(w);
    await hasta(() => /Ya hay una receta/.test(err(w)), 'nombre repetido');
    escribir(w, '[name=nombre]', 'Sistema'); sig(w); sig(w);
    await hasta(() => /^#\/respaldos\/receta\/3$/.test(w.location.hash) && /Receta creada/.test(texto(w, '.bk-clave')), 'creada: lleva a su clave');
    ok(d.activeElement.classList.contains('bk-clave'), 'con el foco en la clave');
    let r3 = (await lista()).filter((r) => r.nombre === 'Sistema');
    ok(r3.length === 1 && r3[0].cada_horas === 6 && r3[0].retencion.diarios === 5 && r3[0].origenes.length === 2, 'guardó lo elegido, una sola vez');
    ok(/Sin copias aún/.test(texto(w, '.bk-receta')) && boton(d.querySelector('.bk-receta'), 'probar').disabled, 'sin copias no hay qué probar');

    console.log('Asistente: destino rechazado y clave existente');
    await ir(w, 'respaldos/nueva');
    await hasta(() => d.querySelector('.bk-asis'), 'otro');
    marcar(w, '[name=origen][data-tipo=carpeta]'); sig(w);
    escribir(w, '[name=ruta_disco]', '/etc/copias'); escribir(w, '[name=clave]', 'corta'); sig(w);
    ok(/8 caracteres/.test(err(w)), 'clave corta');
    escribir(w, '[name=clave]', 'una-clave-que-ya-existia'); sig(w); sig(w); sig(w);
    await hasta(() => pasoVisible(w) === 1 && /carpeta del sistema/.test(err(w)), 'error del servidor: vuelve al paso del destino');
    escribir(w, '[name=ruta_disco]', '/mnt/crewdeck/respaldos/viejo'); sig(w); sig(w); sig(w);
    await hasta(() => w.location.hash === '#/respaldos/receta/4' && d.querySelector('.bk-clave-ok'), 'conectada: esa clave ya la tienes');

    console.log('Editar');
    await ir(w, 'respaldos/editar/2');
    await hasta(() => d.querySelector('.bk-asis'), 'editar la de la nube');
    ok(d.querySelector('[name=bucket]').readOnly && d.querySelector('[name=dtipo]').disabled && /no se puede cambiar/.test(texto(w, '[data-paso="1"]')), 'con copias el destino es fijo');
    ok(/Déjalas vacías/.test(texto(w, '[data-dest=s3]')) && d.querySelector('[name=secret]').value === '' && !d.querySelector('[name=clave]'), 'las claves no se muestran');
    d.querySelectorAll('[data-bk-paso]')[3].click();
    ok(pasoVisible(w) === 3, 'al editar se salta a cualquier paso');
    marcar(w, '[name=activa]', false); sig(w);
    await hasta(() => w.location.hash === '#/respaldos/receta/2' && /solo cuando tú lo pidas/.test(texto(w, '.bk-receta')), 'en pausa');

    console.log('Quitar');
    clic(w, '[data-bk=quitar]');
    ok(/Las copias se conservan/.test(texto(w, '.bk-capa')) && /olvida la clave/.test(texto(w, '.bk-capa')), 'dice que las copias se conservan');
    escribir(w, '.bk-capa [name=mi_contrasena]', 'prueba1234'); enviar(w, d.querySelector('.bk-capa form'));
    await hasta(() => w.location.hash === '#/respaldos' && d.querySelectorAll('.bk-receta').length === 3, 'quitada');
    await ir(w, 'respaldos/receta/2');
    await hasta(() => /Esa receta no está/.test(d.body.textContent), 'receta que no existe');

    console.log('Sin restic, vacío y permisos');
    const w2 = await abrir(B2);
    await entrar(w2, 'admin'); await ir(w2, 'respaldos');
    await hasta(() => /Aún no respaldas nada/.test(texto(w2, '#rp')) && /Falta restic/.test(texto(w2, '#rp')), 'vacío y sin restic');
    console.log('Copias de otra receta u otro Crewdeck');
    ok(!/Crewdeck no las borra/.test(d.body.textContent), 'sin copias ajenas no se dice nada');
    p3 = await arrancarFalsa(8817, ['--listo', '--usuarios', '--respaldos', '--respaldos-ajenas']);
    const w4 = await abrir('http://localhost:8817'), d4 = w4.document;
    await entrar(w4, 'admin'); await ir(w4, 'respaldos');
    await hasta(() => d4.querySelectorAll('.bk-receta').length === 2, 'recetas');
    ok(!/GB/.test(texto(w4, '.bk-datos')), 'el tamaño de una copia ajena no se atribuye a la receta');
    await ir(w4, 'respaldos/receta/1');
    await hasta(() => d4.querySelectorAll('#bk-copias li').length === 5, 'salen todas las del destino');
    const li = [...d4.querySelectorAll('#bk-copias li')];
    ok(li.map((x) => (x.querySelector('.bk-ajena') ? 'a' : 'p')).join('') === 'apppa', 'marca solo las ajenas');
    ok(li[0].querySelector('.bk-ajena').textContent === 'De otra receta u otro Crewdeck · nas-<viejo>', 'dice de qué equipo, escapado');
    ok(!li[0].querySelector('.chip') && /La más nueva de esta receta/.test(li[1].textContent) && d4.querySelectorAll('#bk-copias li .chip').length === 1, '«La más nueva» va en la propia');
    ok(/5 copias guardadas · 3 de esta receta/.test(texto(w4, '#bk-ncopias')), 'cuántas son suyas');
    ok(/Crewdeck no las borra/.test(texto(w4, '.bk-ajenas')), 'explica que no se podan');
    li[0].querySelector('[data-bk=restaurar]').click();
    ok(/no la hizo esta receta/.test(texto(w4, '.bk-capa')) && d4.querySelector('[data-bk-r]').textContent === '/mnt/crewdeck/musica', 'restaurar avisa de quién es y ofrece sus rutas');
    escribir(w4, '.bk-capa [name=mi_contrasena]', 'prueba1234'); enviar(w4, d4.querySelector('.bk-capa form'));
    await hasta(() => /restaurado-/.test(texto(w4, '.bk-capa code')), 'se restaura igual');

    const us = (await (await apiComo(B, 'admin'))('GET', '/api/usuarios')).datos.usuarios.find((u) => u.rol !== 'administrador' && u.activo !== false);
    const w3 = await abrir(B, '#/respaldos');
    await entrar(w3, us.usuario);
    await espera(300);
    ok(!w3.document.querySelector('a[href="#/respaldos"]') && !w3.document.querySelector('.bk-receta'), 'quien no administra no la ve');
  } catch (e) {
    fallos++; console.log('  MAL  · excepción:', e && e.stack || e);
  } finally {
    for (const v of ventanas) try { v.close(); } catch (e) { /* nada */ }
    p.kill(); if (p2) p2.kill(); if (p3) p3.kill();
    console.log(`\n${pasos - fallos}/${pasos} bien${fallos ? ` · ${fallos} mal` : ''}`);
    process.exit(fallos ? 1 : 0);
  }
})();
