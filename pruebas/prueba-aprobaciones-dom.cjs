/* Prueba con jsdom de las aprobaciones SSH (E1/E2/E3): tarjeta del chat, aviso en el menú y en Inicio,
   permisos por agente en Equipos e Historial SSH.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-aprobaciones-dom.cjs */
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
const tarjetas = (w) => [...w.document.querySelectorAll('#ch-hilo .ap')];
const ultima = (w) => tarjetas(w).pop();
const badge = (w) => texto(w, 'nav.lado a[data-ruta="chat"] .nav-pend');
async function pedir(w, linea, txt) {
  await hasta(() => !/está trabajando/.test(texto(w, '#ch-hilo')), '(el eco está libre)', 8000);
  const antes = tarjetas(w).length;
  escribir(w, '#ch-texto', '!ssh ' + linea);
  clic(w, '#ch-enviar');
  await hasta(() => tarjetas(w).length === antes + 1 && ultima(w).dataset.estado === 'pendiente', txt, 6000);
  if (process.env.DEPURA) console.log('HILO:', texto(w, '#ch-hilo').replace(/\s+/g, ' ').slice(-600));
  return ultima(w);
}
async function apiComo(base, usuario) {
  const r = await fetch(base + '/api/sesion', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ usuario, contrasena: 'prueba1234' }) });
  const g = /crewdeck_sesion=([^;]*)/.exec(r.headers.get('set-cookie') || '');
  const cookie = 'crewdeck_sesion=' + (g ? g[1] : '');
  return async (metodo, url, cuerpo) => {
    const x = await fetch(base + url, { method: metodo, headers: { Cookie: cookie, 'Content-Type': 'application/json' }, body: cuerpo ? JSON.stringify(cuerpo) : undefined });
    return { estado: x.status, datos: await x.json().catch(() => null) };
  };
}

(async () => {
  const B = 'http://localhost:8852';
  const p = await arrancarFalsa(8852, ['--listo', '--usuarios']);
  let p2;
  try {
    const api = await apiComo(B, 'admin'), apiLucia = await apiComo(B, 'lucia');
    console.log('API (solo administradores)');
    ok((await apiLucia('GET', '/api/aprobaciones')).estado === 403, 'lucia: /api/aprobaciones → 403');
    ok((await apiLucia('GET', '/api/equipos/historial')).estado === 403, 'lucia: historial → 403');

    console.log('Inicio sin pendientes');
    const w = await abrir(B);
    const d = w.document;
    await entrar(w, 'admin');
    await espera(300);
    ok(!d.querySelector('.nav-pend') && !d.querySelector('#ini-aprob .ini-aprob'), 'sin pendientes: ni número en el menú ni tarjeta en Inicio');
    ok(d.querySelector('#ini-aprob'), 'Inicio tiene el hueco de aprobaciones (admin)');

    console.log('Tarjeta en el chat: aprobar');
    await ir(w, 'chat/2');
    await hasta(() => d.querySelector('#ch-texto') && /eco/i.test(texto(w, '#ch-nombre')), 'sala «Pruebas del eco» abierta');
    await espera(300);
    let t = await pedir(w, 'nas-casa | Ver cuánto lleva encendido | uptime', 'la tarjeta aparece por el canal en vivo');
    ok(/Pide comandos SSH en nas-casa/.test(t.textContent) && /Ver cuánto lleva encendido/.test(t.textContent), 'tarjeta: equipo y motivo');
    ok(texto(w, '#ch-hilo .ap:last-of-type .ap-cmds').includes('uptime') || t.querySelector('.ap-l').textContent === 'uptime', 'tarjeta: comandos en monoespaciado');
    ok(/Espera tu respuesta hasta las/.test(t.textContent), 'tarjeta: hasta qué hora espera');
    ok(t.querySelector('[data-ap=aprobar]') && t.querySelector('[data-ap=aprobar_15]') && t.querySelector('[data-ap=rechazar]'), 'tarjeta: Aprobar, Aprobar 15 min y Rechazar');
    ok(/Aprobar 15 min \(consultar\)/.test(t.querySelector('[data-ap=aprobar_15]').textContent) && /lo de tipo consultar/.test(t.querySelector('[data-ap=aprobar_15]').title), 'tarjeta: «Aprobar 15 min» dice a qué tipos aplica');
    ok(/Tipo: consultar/.test(t.textContent), 'tarjeta: tipo de las órdenes');
    ok(!t.classList.contains('ap-peligro') && !t.querySelector('.ap-pel'), 'no peligrosa: sin aviso rojo');
    await hasta(() => badge(w) === '1', 'menú: número de aprobaciones pendientes (1)');
    ok(/1 aprobación pendiente/.test(d.querySelector('nav.lado a[data-ruta="chat"]').getAttribute('aria-description') || ''), 'menú: descripción accesible del número');
    t.querySelector('[data-ap=aprobar]').click();
    await hasta(() => /Aprobado/.test(texto(w, '#aviso')), 'aviso «Aprobado…»');
    await hasta(() => ultima(w).dataset.estado === 'aprobada' && /terminó bien/.test(ultima(w).textContent), 'tarjeta: aprobada y «terminó bien» al acabar', 6000);
    ok(/Aprobada por admin/.test(ultima(w).textContent), 'tarjeta: quién la aprobó');
    await hasta(() => !d.querySelector('.nav-pend'), 'menú: el número desaparece');
    await hasta(() => /Respuesta de Crewdeck/.test(texto(w, '#ch-hilo')), 'el eco publica la respuesta de Crewdeck');

    console.log('Peligrosa: nombre del equipo');
    t = await pedir(w, 'nas-casa | Reiniciar, no responde | sudo reboot', 'tarjeta peligrosa');
    ok(t.classList.contains('ap-peligro') && /reinicia el equipo/.test(texto(w, '#ch-hilo .ap-peligro .ap-pel')), 'peligrosa: aviso rojo con el motivo');
    ok(!t.querySelector('[data-ap=aprobar_15]'), 'peligrosa: sin «Aprobar 15 min»');
    ok(t.querySelector('[data-ap=aprobar]').classList.contains('peligro'), 'peligrosa: Aprobar en rojo');
    t.querySelector('[data-ap=aprobar]').click();
    await hasta(() => !ultima(w).querySelector('form[data-ap-form=aprobar]').hidden, 'pide escribir el nombre del equipo');
    let f = ultima(w).querySelector('form[data-ap-form=aprobar]');
    f.elements.confirmar.value = 'otro';
    f.querySelector('button[type=submit]').click();
    await hasta(() => /Escribe «nas-casa»/.test(f.querySelector('.error').textContent), 'nombre equivocado: error en el formulario');
    ok(ultima(w).dataset.estado === 'pendiente', 'nombre equivocado: sigue pendiente');
    f.elements.confirmar.value = 'NAS-casa';
    f.querySelector('button[type=submit]').click();
    await hasta(() => ultima(w).dataset.estado === 'aprobada', 'nombre correcto (sin importar mayúsculas): aprobada', 6000);

    console.log('Rechazar con comentario');
    t = await pedir(w, 'nas-casa | Ver los discos | lsblk', 'tarjeta para rechazar');
    t.querySelector('[data-ap=rechazar]').click();
    await hasta(() => !ultima(w).querySelector('form[data-ap-form=rechazar]').hidden, 'formulario de comentario abierto');
    f = ultima(w).querySelector('form[data-ap-form=rechazar]');
    f.elements.comentario.value = 'Ahora no, mejor mañana';
    f.querySelector('button[type=submit]').click();
    await hasta(() => ultima(w).dataset.estado === 'rechazada', 'tarjeta: rechazada');
    ok(/Rechazada por admin/.test(ultima(w).textContent) && /Ahora no, mejor mañana/.test(texto(w, '#ch-hilo .est-rechazada:last-of-type .ap-com') || ultima(w).querySelector('.ap-com').textContent), 'tarjeta: quién y el comentario');
    ok(!ultima(w).querySelector('button'), 'resuelta: ya no hay botones');
    await hasta(() => /rechaz/i.test(texto(w, '#ch-hilo .cm:last-child')), 'el eco cuenta que se rechazó');

    console.log('Otro administrador decidió antes (409) y en vivo');
    t = await pedir(w, 'nas-casa | Ver memoria | free -h', 'tarjeta para el 409');
    let id = Number(t.dataset.aprob);
    w.__sinSSE = true;
    ok((await api('POST', `/api/aprobaciones/${id}`, { decision: 'aprobar' })).estado === 200, 'API: otro admin la aprueba');
    await espera(200);
    ok(ultima(w).dataset.estado === 'pendiente', '(sin canal en vivo la tarjeta sigue pendiente)');
    ultima(w).querySelector('[data-ap=rechazar]').click();
    f = ultima(w).querySelector('form[data-ap-form=rechazar]');
    f.querySelector('button[type=submit]').click();
    await hasta(() => /ya/i.test(texto(w, '#aviso')) && w.document.querySelector('#aviso').classList.length >= 0, '409: aviso de que ya estaba respondida');
    await hasta(() => ultima(w).dataset.estado === 'aprobada', '409: la tarjeta se pone al día');
    w.__sinSSE = false;
    // El «terminó» pudo perderse mientras el canal estaba cortado: reabrir la sala la pone al día
    await ir(w, 'inicio'); await ir(w, 'chat/2'); await hasta(() => ultima(w), '(sala reabierta)');
    t = await pedir(w, 'nas-casa | Ver la hora | date', 'tarjeta para decisión en vivo');
    id = Number(t.dataset.aprob);
    await api('POST', `/api/aprobaciones/${id}`, { decision: 'rechazar', comentario: 'desde otro lado' });
    await hasta(() => ultima(w).dataset.estado === 'rechazada' && /desde otro lado/.test(ultima(w).textContent), 'en vivo: otra decisión actualiza la tarjeta');

    console.log('Miembro (lucia) e Inicio');
    t = await pedir(w, 'nas-casa | Ver procesos | ps aux', 'tarjeta pendiente para lucia');
    const wl = await abrir(B);
    await entrar(wl, 'lucia');
    await ir(wl, 'chat/2');
    await hasta(() => [...wl.document.querySelectorAll('#ch-hilo .ap')].some((x) => x.dataset.estado === 'pendiente'), 'lucia ve la tarjeta pendiente');
    const tl = [...wl.document.querySelectorAll('#ch-hilo .ap')].pop();
    ok(!tl.querySelector('[data-ap]') && /Espera la respuesta de un administrador/.test(tl.textContent), 'lucia: sin botones, «Espera la respuesta de un administrador»');
    ok(!wl.document.querySelector('.nav-pend'), 'lucia: sin número en el menú');
    await ir(w, 'inicio');
    await hasta(() => /Un agente espera tu aprobación/.test(texto(w, '#ini-aprob')) && /Eco 1 en nas-casa/.test(texto(w, '#ini-aprob')), 'Inicio: tarjeta «Un agente espera tu aprobación»');
    ok(d.querySelector('#ini-aprob a[href="#/chat/2"]'), 'Inicio: enlace a la sala');
    ok(d.querySelector('nav.abajo a[data-ruta="chat"] .nav-pend') || !d.querySelector('nav.abajo a[data-ruta="chat"]'), 'menú de abajo: también lleva el número');
    clic(w, '#ini-aprob a[href="#/chat/2"]'); w.location.hash = '#/chat/2';
    await hasta(() => ultima(w) && ultima(w).dataset.estado === 'pendiente', 'del Inicio a la sala con la tarjeta');
    ultima(w).querySelector('[data-ap=aprobar_15]').click();
    await hasta(() => ultima(w).dataset.estado === 'aprobada_15' && /15 min/.test(texto(w, '#aviso')), 'Aprobar 15 min');
    await hasta(() => [...wl.document.querySelectorAll('#ch-hilo .ap')].pop().dataset.estado === 'aprobada_15', 'lucia la ve aprobada en vivo');

    console.log('Equipos: permisos por agente');
    await ir(w, 'equipos');
    await hasta(() => d.querySelector('[data-eq-id="1"] [data-eq=permisos]'), 'botón Permisos en cada equipo');
    ok(d.querySelector('.eq-barra a[href="#/equipos/historial"]'), 'enlace «Historial SSH»');
    clic(w, '[data-eq-id="1"] [data-eq=permisos]');
    await hasta(() => d.querySelector('[data-eq-id="1"] .ep-fila[data-ep-ag="1"]'), 'panel de permisos abierto');
    ok(d.querySelector('[data-eq-id="1"] [data-eq=permisos]').getAttribute('aria-expanded') === 'true', 'Permisos: aria-expanded');
    ok(d.querySelector('.ep-fila[data-ep-ag="1"] input[value=pedir]').checked, 'Eco 1: «Pedir»');
    ok(d.querySelector('.ep-fila[data-ep-ag="2"] input[value=prohibido]').checked, 'Claude A: «Prohibido»');
    ok(/15 min: \S+/.test(texto(w, '.ep-fila[data-ep-ag="1"]')), `Eco 1: marca de ventana de 15 min con sus tipos (${texto(w, '.ep-fila[data-ep-ag="1"] .ep-ventana')})`);
    ok(/siempre pide permiso/.test(texto(w, '.eq-permisos')), 'nota: lo peligroso siempre pide permiso');
    marcar(w, '.ep-fila[data-ep-ag="2"] input[value=permitido]');
    await hasta(() => /Claude A puede entrar sin preguntar a nas-casa/.test(texto(w, '#aviso')), 'cambiar a Permitido: aviso');
    let pr = await api('GET', '/api/equipos/1/permisos');
    ok(pr.datos.agentes.find((a) => a.id === 2).ssh === 'permitido', 'API: Claude A quedó en permitido');
    marcar(w, '.ep-fila[data-ep-ag="1"] input[value=prohibido]');
    await hasta(() => /Eco 1 ya no puede entrar/.test(texto(w, '#aviso')) && !d.querySelector('.ep-fila[data-ep-ag="1"] .ep-ventana'), 'Eco 1 a Prohibido: se quita la marca de 15 min');
    pr = await api('GET', '/api/equipos/1/permisos');
    ok(pr.datos.agentes.find((a) => a.id === 1).ssh === 'prohibido' && !pr.datos.agentes.find((a) => a.id === 1).ventana, 'API: Eco 1 prohibido y ventana cerrada');
    clic(w, '[data-eq-id="1"] [data-eq=permisos]');
    ok(d.querySelector('[data-eq-id="1"] .eq-perm').hidden, 'Permisos se cierra con el mismo botón');

    console.log('Historial SSH');
    await ir(w, 'equipos/historial');
    await hasta(() => d.querySelectorAll('.hs-item').length >= 9, 'historial: entradas de la API');
    ok(/Historial SSH/.test(texto(w, '#titulo')), 'título «Historial SSH»');
    ok(d.querySelector('nav.lado a[data-ruta="equipos"][aria-current="page"]') || d.querySelector('nav.lado a[data-ruta="equipos"].activo'), 'menú: Equipos marcado');
    const items = [...d.querySelectorAll('.hs-item')];
    ok(/Ver procesos/.test(items[0].textContent) && /Aprobada/.test(items[0].textContent), 'lo más nuevo primero');
    ok(/Revisar el espacio libre/.test(items.find((x) => /espacio libre/.test(x.textContent)).textContent), 'entrada vieja del --listo');
    const fallo = items.find((x) => /espacio libre/.test(x.textContent));
    ok(/falló con código 1/.test(fallo.querySelector('summary').textContent), 'resumen: falló con código 1');
    ok(/No such file/.test(fallo.querySelector('.hs-det').textContent) && /\$ df -h \//.test(fallo.querySelector('.hs-det').textContent), 'detalle: comandos y salida');
    ok(items.some((x) => x.classList.contains('est-rechazada') && /Rechazada/.test(x.textContent)), 'rechazadas marcadas');
    ok(d.querySelector('[data-eq="hist-mas"]').hidden, 'menos de 50: sin «Cargar más»');
    elegir(w, '.hs-filtros [name=agente]', '2');
    await hasta(() => /No hay órdenes SSH con esos filtros/.test(texto(w, '.hs-lista')), 'filtro por agente (Claude A): vacío');
    elegir(w, '.hs-filtros [name=agente]', '1');
    elegir(w, '.hs-filtros [name=equipo]', '1');
    await hasta(() => d.querySelectorAll('.hs-item').length >= 9, 'filtros Eco 1 + nas-casa');
    ok(d.querySelector('.hs-barra a[href="#/equipos"]'), 'enlace de vuelta a Equipos');
    await ir(w, 'equipos');
    await hasta(() => d.querySelector('.eq-lista'), 'volver a Equipos pinta la lista');

    console.log('Caducada y «Cargar más» (otra API)');
    p2 = await arrancarFalsa(8853, ['--listo', '--espera-aprobacion', '2', '--historial-largo']);
    const B2 = 'http://localhost:8853';
    const w2 = await abrir(B2);
    await entrar(w2, 'admin');
    await ir(w2, 'chat/2');
    await hasta(() => w2.document.querySelector('#ch-texto'), 'sala abierta (2)');
    await espera(300);
    await pedir(w2, 'nas-casa | Esperar | uptime', 'tarjeta que va a caducar');
    await hasta(() => ultima(w2).dataset.estado === 'caducada' && /sin respuesta a tiempo/.test(ultima(w2).textContent), 'caducada: «sin respuesta a tiempo»', 6000);
    ok(!ultima(w2).querySelector('button'), 'caducada: sin botones');
    await ir(w2, 'equipos/historial');
    await hasta(() => w2.document.querySelectorAll('.hs-item').length === 50, 'historial largo: 50 primeras');
    ok(/Sin respuesta/.test(w2.document.querySelector('.hs-item').textContent), 'la caducada sale como «Sin respuesta»');
    ok(!w2.document.querySelector('[data-eq="hist-mas"]').hidden, '«Cargar más» visible');
    clic(w2, '[data-eq="hist-mas"]');
    await hasta(() => w2.document.querySelectorAll('.hs-item').length === 64, 'Cargar más: el resto (64 en total)');
    ok(w2.document.querySelector('[data-eq="hist-mas"]').hidden, 'sin más: se oculta el botón');
    const ids = [...w2.document.querySelectorAll('.hs-item')].map((x) => Number(x.dataset.hsId));
    ok(ids.every((v, i) => i === 0 || v < ids[i - 1]) && new Set(ids).size === ids.length, 'sin repetidos y en orden');
    ok(w2.document.activeElement && w2.document.activeElement.closest && w2.document.activeElement.closest(`[data-hs-id="${ids[50]}"]`), 'el foco va a la primera nueva');
  } catch (e) {
    fallos++; console.log('  MAL  · excepción:', e && e.stack || e);
  } finally {
    for (const v of ventanas) try { v.close(); } catch (e) { /* nada */ }
    p.kill(); if (p2) p2.kill();
    console.log(`\n${pasos - fallos}/${pasos} bien${fallos ? ` · ${fallos} mal` : ''}`);
    process.exit(fallos ? 1 : 0);
  }
})();
