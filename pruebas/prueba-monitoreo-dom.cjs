/* Prueba con jsdom de Monitoreo (fase 4, M1–M7): tarjetas por equipo, contador de avisos en el menú, ficha con gráficas,
   energía (confirmar con el nombre, sudoers con «Copiar», MAC), contenedores, SMART, reglas con «usar la de todos»,
   avisos (abiertos arriba), UPS con apagado ordenado, agente de equipo y vigilante.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-monitoreo-dom.cjs */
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

(async () => {
  const B = 'http://localhost:8856', B2 = 'http://localhost:8857';
  const p = await arrancarFalsa(8856, ['--listo', '--usuarios', '--monitoreo']);
  let p2;
  try {
    const apiA = await apiComo(B, 'admin'), apiL = await apiComo(B, 'lucia');
    console.log('API');
    ok((await apiL('GET', '/api/monitoreo')).estado === 403, 'lucia: /api/monitoreo → 403');
    const eqs = (await apiA('GET', '/api/equipos')).datos.equipos;
    const id = (n) => eqs.find((x) => x.nombre === n).id;
    const I5 = id('i5-apps'), RASP = id('raspberry'), NAS = id('nas-casa');

    console.log('Equipos (tarjetas)');
    const w = await abrir(B);
    const d = w.document;
    await entrar(w, 'admin');
    ok(d.querySelector('nav.lado a[data-ruta="monitoreo"]'), 'Monitoreo está en el menú');
    await hasta(() => texto(w, 'nav.lado a[data-ruta="monitoreo"] .nav-pend') === '4', 'el menú cuenta 4 avisos abiertos');
    ok(/4 avisos abiertos/.test(d.querySelector('nav.lado a[data-ruta="monitoreo"]').getAttribute('aria-description')), 'con descripción accesible');
    await ir(w, 'monitoreo');
    await hasta(() => d.querySelectorAll('.mo-eq').length >= 4, 'una tarjeta por equipo');
    const tarjetas = [...d.querySelectorAll('.mo-eq')];
    ok(tarjetas[0].dataset.moId === '0' && /Este servidor/.test(tarjetas[0].textContent), 'este servidor va primero');
    const rasp = d.querySelector(`.mo-eq[data-mo-id="${RASP}"]`);
    ok(rasp.classList.contains('caido') && /Sin respuesta/.test(rasp.querySelector('.dc-chips').textContent), 'raspberry: «Sin respuesta»');
    ok(/tiempo agotado/.test(rasp.querySelector('.mo-caido').textContent) && /Último dato hace/.test(rasp.querySelector('.mo-caido').textContent), 'con el motivo y el último dato');
    const i5 = d.querySelector(`.mo-eq[data-mo-id="${I5}"]`);
    ok(/CPU/.test(i5.textContent) && i5.querySelector('[role=progressbar][aria-label="CPU"]').getAttribute('aria-valuenow') === '95', 'i5: barra de CPU al 95 %');
    ok(i5.querySelector('[aria-label="CPU"] i').classList.contains('ma'), 'CPU alta en rojo');
    ok(/88 °C/.test(i5.textContent) && i5.querySelector('.mo-mal'), 'temperatura alta resaltada');
    ok(/Batería/.test(i5.textContent) && /87 %/.test(i5.textContent), 'batería del portátil');
    ok(/Memoria/.test(i5.textContent) && /de/.test(i5.textContent) && /Disco más lleno/.test(i5.textContent), 'memoria y disco más lleno');
    ok(d.querySelector('.mo-ups-lista .mo-ups'), 'tarjeta del UPS arriba');
    ok(/Se actualiza cada minuto/.test(texto(w, '.mo-al-dia')), 'dice que se actualiza cada minuto');
    ok(d.querySelector('#mo-t-equipos').getAttribute('aria-selected') === 'true' && texto(w, '#mo-t-avisos .mo-n') === '4', 'pestañas: Equipos activa y Avisos con 4');

    console.log('Avisos');
    clic(w, '#mo-t-avisos');
    await hasta(() => d.querySelector('#mo-avisos-todos .mo-avisos'), 'lista de avisos');
    ok(w.location.hash === '#/monitoreo/avisos', 'la ruta cambia a #/monitoreo/avisos');
    const lis = [...d.querySelectorAll('#mo-avisos-todos .mo-aviso')];
    const primeroCerrado = lis.findIndex((x) => !x.classList.contains('abierto'));
    ok(primeroCerrado === 4 && lis.slice(4).every((x) => !x.classList.contains('abierto')), 'los 4 abiertos van arriba y luego los cerrados');
    ok(/duró/.test(lis[lis.length - 1].textContent), 'los cerrados dicen cuánto duró');

    console.log('Reglas para todos');
    clic(w, '#mo-t-reglas');
    await hasta(() => d.querySelectorAll('#mo-reglas .mo-regla').length === 5, '5 reglas');
    let f = d.querySelector('#mo-reglas [data-tipo="cpu"]');
    f.querySelector('[name=umbral]').value = '150';
    enviar(w, f);
    await hasta(() => /1 a 100/.test(f.querySelector('.error').textContent), 'valida el límite');
    f.querySelector('[name=umbral]').value = '80';
    enviar(w, f);
    await hasta(() => d.querySelector('#mo-reglas [data-tipo="cpu"] [name=umbral]').value === '80', 'guarda la regla de CPU a 80 %');
    ok(!d.querySelector('#mo-reglas [data-mo="heredar"]'), 'en las de todos no hay «Usar la de todos»');

    console.log('UPS');
    clic(w, '#mo-t-ups');
    await hasta(() => d.querySelector('#mo-orden'), 'ajustes del UPS');
    ok(/ups@localhost/.test(texto(w, '#mo-fuentes')), 'el UPS configurado aparece');
    escribir(w, '[name=fuente]', 'mal formato');
    clic(w, '[data-mo="ups-anadir"]');
    ok(!/mal formato/.test(texto(w, '#mo-fuentes')), 'no añade un UPS mal escrito');
    escribir(w, '[name=fuente]', 'ups@192.168.0.50');
    clic(w, '[data-mo="ups-anadir"]');
    ok(/ups@192\.168\.0\.50/.test(texto(w, '#mo-fuentes')), 'añade uno a mano');
    clic(w, '[data-mo="ups-buscar"]');
    await hasta(() => d.querySelector('.mo-hallados .mo-fuentes, .mo-hallados .nota'), 'buscar UPS en este servidor');
    const sel = d.querySelector('[name=anadir_eq]');
    sel.value = String(NAS); clic(w, '[data-mo="orden-anadir"]');
    sel.value = String(I5); clic(w, '[data-mo="orden-anadir"]');
    let orden = () => [...d.querySelectorAll('#mo-orden [data-id] b')].map((b) => b.textContent);
    ok(orden().join() === 'nas-casa,i5-apps', 'dos equipos en orden');
    ok(/Este servidor/.test(texto(w, '#mo-orden .mo-ultimo')), 'este servidor siempre al final');
    clic(w, `#mo-orden [data-id="${I5}"] [data-mo="orden-subir"]`);
    ok(orden().join() === 'i5-apps,nas-casa', 'la flecha sube un equipo');
    ok(d.activeElement && d.activeElement.closest(`[data-id="${I5}"]`), 'el foco sigue en el equipo movido');
    marcar(w, '[name=activo]');
    const fu = d.querySelector('[data-mo-form="ups"]');
    enviar(w, fu);
    await hasta(() => /contraseña/.test(fu.querySelector('.error').textContent), 'pide tu contraseña');
    fu.querySelector('[name=mi_contrasena]').value = 'otra';
    enviar(w, fu);
    await hasta(() => !fu.querySelector('.error').hidden && /ontraseña/.test(fu.querySelector('.error').textContent) && fu.querySelector('[name=mi_contrasena]').value === '', 'contraseña equivocada: lo dice y vacía el campo');
    fu.querySelector('[name=mi_contrasena]').value = 'prueba1234';
    enviar(w, fu);
    await hasta(async () => true, 'guardando…');
    await espera(400);
    const u = (await apiA('GET', '/api/monitoreo/ups')).datos;
    ok(u.apagar.activo && u.apagar.equipos.join() === [I5, NAS].join() && u.fuentes.includes('ups@192.168.0.50'), 'el apagado ordenado se guardó con ese orden');

    console.log('Ficha de un equipo con agente');
    await ir(w, `monitoreo/equipo/${I5}`);
    await hasta(() => d.querySelectorAll('.mo-graf').length === 6, 'seis gráficas, una por medida');
    ok(texto(w, '#titulo') === 'i5-apps', 'el título es el equipo');
    await hasta(() => /1 aviso/.test(texto(w, '#mo-resumen .dc-chips')), 'la ficha cuenta sus avisos abiertos');
    ok(d.querySelector('.mo-graf svg[role=img]') && /CPU en 24 horas/.test(d.querySelector('.mo-graf svg').getAttribute('aria-label')), 'gráfica accesible con resumen');
    const red = [...d.querySelectorAll('.mo-graf')].find((x) => /Red/.test(x.querySelector('b').textContent));
    ok(red.querySelectorAll('path.mo-l0, path.mo-l1').length === 2 && /Bajada/.test(red.querySelector('.mo-ley').textContent), 'red: bajada y subida con leyenda');
    ok([...d.querySelectorAll('.mo-graf path.mo-l0')].some((x) => (x.getAttribute('d').match(/M/g) || []).length > 1), 'los huecos cortan la línea');
    marcar(w, '[name="mo-rango"][value="1"]');
    await hasta(() => /CPU en 1 hora/.test((d.querySelector('.mo-graf svg') || { getAttribute: () => '' }).getAttribute('aria-label')), 'cambiar a 1 hora');
    await hasta(() => /0\.9\.0/.test(texto(w, '#mo-agente')) && /Conectado|Sin contacto/.test(texto(w, '#mo-agente')), 'agente: versión y último contacto');
    ok(/copia cifrada del bot de Telegram/.test(texto(w, '#mo-agente')), 'explica la copia cifrada del bot');
    let fv = d.querySelector('[data-mo-form="vigilante"]');
    fv.querySelector('[name=minutos]').value = '1';
    fv.querySelector('[name=mi_contrasena]').value = 'prueba1234';
    enviar(w, fv);
    await hasta(() => /2 a 60/.test(fv.querySelector('.error').textContent), 'vigilante: valida los minutos');
    fv.querySelector('[name=minutos]').value = '5';
    enviar(w, fv);
    await hasta(() => /Listo|Preparando/.test(texto(w, '.mo-vig-estado')), 'vigilante: queda vigilando');
    await hasta(() => d.querySelector('#mo-docker .mo-cont'), 'contenedores del equipo');
    ok(/jellyfin/.test(texto(w, '#mo-docker')) && /Con problemas/.test(texto(w, '#mo-docker')), 'con su salud');
    clic(w, '#mo-docker [data-mo-c="respaldo-nocturno"] [data-acc="arrancar"]');
    await hasta(() => /respaldo-nocturno: arrancado/.test(texto(w, '.toast, #toast, [role=status]')) || d.querySelector('#mo-docker [data-mo-c="respaldo-nocturno"] [data-acc="detener"]'), 'arrancar un contenedor');
    // reglas propias
    f = d.querySelector('#mo-reglas [data-tipo="temp"]');
    ok(/Propia/.test(f.textContent) && f.querySelector('[data-mo="heredar"]'), 'temperatura: regla propia con «Usar la de todos»');
    clic(w, '#mo-reglas [data-tipo="temp"] [data-mo="heredar"]');
    await hasta(() => /La de todos/.test(texto(w, '#mo-reglas [data-tipo="temp"]')), '«Usar la de todos» vuelve a la regla general');
    // energía
    clic(w, '[data-mo="energia"][data-acc="apagar"]');
    await hasta(() => d.querySelector('[data-mo-form="energia"]'), 'apagar pide confirmar');
    const fe = d.querySelector('[data-mo-form="energia"]');
    fe.querySelector('[name=confirmar]').value = 'i5';
    enviar(w, fe);
    await hasta(() => /i5-apps/.test(fe.querySelector('.error').textContent), 'hay que escribir el nombre exacto');
    fe.querySelector('[name=confirmar]').value = 'i5-apps';
    enviar(w, fe);
    await hasta(() => d.querySelector('.mo-en-res .dc-nota') && !d.querySelector('.mo-en-res .aviso'), 'apagado mandado');
    await hasta(() => /Apagar/.test(texto(w, '#mo-en-hist')), 'queda en el historial de energía');
    ok(/Todos los equipos/.test(texto(w, '.mo-volver')), 'enlace para volver');

    console.log('Ficha de nas-casa (sin sudoers ni docker)');
    await ir(w, `monitoreo/equipo/${NAS}`);
    await hasta(() => d.querySelector('#mo-docker .mo-orden-err'), 'docker sin permiso: explica');
    ok(!d.querySelector('#mo-docker .eq-copiable') && d.querySelector('#mo-docker [data-arr=docker] [data-arr-b=abrir]'), 'sin órdenes para copiar: botón «Arreglar»');
    ok(!d.querySelector('#mo-agente'), 'sin la sección del agente');
    clic(w, '[data-mo="energia"][data-acc="reiniciar"]');
    const fr = d.querySelector('[data-mo-form="energia"]');
    fr.querySelector('[name=confirmar]').value = 'nas-casa';
    enviar(w, fr);
    await hasta(() => d.querySelector('.mo-en-res [data-arr=energia] [data-arr-b=abrir]') && !d.querySelector('.mo-en-res .eq-copiable'), 'sin sudoers: «Arreglar», sin órdenes');
    clic(w, '.mo-en-res [data-arr-b=abrir]');
    const fa = d.querySelector('.mo-en-res [data-arr-f]');
    ok(fa && d.activeElement === fa.elements.contrasena, 'pide la contraseña de esa cuenta');
    fa.elements.contrasena.value = 'mala'; enviar(w, fa);
    await hasta(() => /no es la contraseña/.test(fa.querySelector('.error').textContent) && fa.elements.contrasena.value === '', 'contraseña mala: lo dice y la borra'); if (!/no es la contraseña/.test(fa.querySelector('.error').textContent)) console.log('    error visto:', JSON.stringify(fa.querySelector('.error').textContent), fa.isConnected);
    fa.elements.contrasena.value = 'buena'; enviar(w, fa);
    await hasta(() => /Listo/.test(texto(w, '.mo-en-res')), 'arreglado: «Listo. Vuelve a intentarlo»');
    clic(w, '[data-mo="energia"][data-acc="reiniciar"]');
    const fr2 = d.querySelector('[data-mo-form="energia"]');
    fr2.querySelector('[name=confirmar]').value = 'nas-casa';
    enviar(w, fr2);
    await hasta(() => /reiniciando/.test(texto(w, '.mo-en-res')), 'y ahora sí reinicia');
    clic(w, '#mo-docker [data-arr-b=abrir]');
    const fd = d.querySelector('#mo-docker [data-arr-f]');
    fd.elements.contrasena.value = 'buena'; enviar(w, fd);
    await hasta(() => d.querySelector('#mo-docker .mo-cont') || /contenedores/.test(texto(w, '#mo-docker')), 'Docker arreglado: se recargan los contenedores');
    const fm = d.querySelector('[data-mo-form="mac"]');
    fm.querySelector('[name=mac]').value = 'zz:11';
    enviar(w, fm);
    await hasta(() => /aa:bb/.test(fm.querySelector('.error').textContent), 'valida la MAC');
    fm.querySelector('[name=mac]').value = 'AA-BB-CC-DD-EE-01';
    enviar(w, fm);
    await hasta(() => fm.querySelector('[name=mac]').value === 'aa:bb:cc:dd:ee:01', 'MAC guardada y normalizada');

    console.log('Ficha de este servidor');
    await ir(w, 'monitoreo/equipo/0');
    await hasta(() => d.querySelector('#mo-smart .mo-smart'), 'SMART de los discos');
    ok(d.querySelector('#mo-smart li.mal') && /Puede fallar/.test(texto(w, '#mo-smart')), 'disco con problemas en rojo');
    ok(/hoy/.test(texto(w, '#mo-smart')), 'ciclos del cabezal al día');
    ok(d.querySelector('a[href="#/docker"]') && !d.querySelector('[data-acc="encender"]'), 'contenedores en Docker; sin Encender');

    console.log('Equipos: agente');
    await ir(w, 'equipos');
    await hasta(() => d.querySelector(`[data-eq-id="${I5}"]`), 'tarjetas de equipos');
    const t5 = d.querySelector(`[data-eq-id="${I5}"]`);
    ok(/Agente/.test(t5.querySelector('.dc-chips').textContent) && !t5.querySelector('a[href^="#/terminal"]') && !t5.querySelector('[data-eq="permisos"]'), 'equipo con agente: distintivo y sin terminal ni permisos');
    await hasta(() => /Conectado|Sin contacto/.test(texto(w, `[data-eq-ag="${I5}"]`)), 'último contacto del agente');
    ok(d.querySelector(`[data-eq-id="${RASP}"] a[href^="#/terminal"]`), 'los de SSH conservan la terminal');
    clic(w, '[data-eq="nuevo"]');
    marcar(w, '[name="eq-modo"][value="agente"]');
    ok(!d.querySelector('.eq-agente').hidden && d.querySelector('.eq-modo-ssh').hidden, 'segunda opción: con el agente');
    const fag = d.querySelector('[data-eq-ag-form]');
    ok(fag.querySelector('[name=host_ag]') && fag.querySelector('[name=usuario_ag]') && fag.querySelector('[name=contrasena_ag][type=password]'), 'por defecto: dirección, usuario y contraseña (sin terminal)');
    enviar(w, fag);
    await hasta(() => /dirección/.test(fag.querySelector('.error').textContent), 'sin dirección: lo pide');
    fag.querySelector('[name=host_ag]').value = '192.168.0.77';
    fag.querySelector('[name=usuario_ag]').value = 'ana';
    fag.querySelector('[name=contrasena_ag]').value = 'mala';
    enviar(w, fag);
    await hasta(() => /incorrectos/.test(fag.querySelector('.error').textContent) && fag.querySelector('[name=contrasena_ag]').value === '', 'contraseña mala: lo dice y la borra');
    fag.querySelector('[name=contrasena_ag]').value = 'buena';
    fag.querySelector('[name=nombre_ag]').value = 'sobremesa';
    enviar(w, fag);
    await hasta(() => [...d.querySelectorAll('.eq-equipo h3')].some((h) => h.textContent === 'sobremesa'), 'Crewdeck lo instala y queda vinculado', 8000);
    clic(w, '[data-eq="nuevo"]');
    marcar(w, '[name="eq-modo"][value="agente"]');
    d.querySelector('[name=nombre_ag]').value = 'portatil';
    clic(w, '[data-eq-ag-manual]');
    await hasta(() => d.querySelector('.eq-ag-orden [data-eq-ag-copiar]') && /curl|crewdeck/.test(texto(w, '.eq-ag-orden .eq-copiable code')), 'muestra la orden con «Copiar»');
    await hasta(() => [...d.querySelectorAll('.eq-equipo h3')].some((h) => h.textContent === 'portatil'), 'espera y el equipo nuevo aparece', 12000);

    console.log('Sin nut-client ni Telegram');
    p2 = await arrancarFalsa(8857, ['--listo', '--usuarios', '--monitoreo', '--sin-upsc', '--sin-telegram', '--equipo-sin-docker']);
    const w2 = await abrir(B2);
    const d2 = w2.document;
    await entrar(w2, 'admin');
    await ir(w2, 'monitoreo/ups');
    await hasta(() => /nut-client/.test(texto(w2, '#mo-cuerpo')), 'explica que falta nut-client');
    const api2 = await apiComo(B2, 'admin');
    const I5b = (await api2('GET', '/api/equipos')).datos.equipos.find((x) => x.nombre === 'i5-apps').id;
    await ir(w2, `monitoreo/equipo/${I5b}`);
    await hasta(() => d2.querySelector('[data-mo-form="vigilante"]'), 'formulario del vigilante');
    const fv2 = d2.querySelector('[data-mo-form="vigilante"]');
    fv2.querySelector('[name=minutos]').value = '5';
    fv2.querySelector('[name=mi_contrasena]').value = 'prueba1234';
    enviar(w2, fv2);
    await hasta(() => /Telegram/.test(fv2.querySelector('.error').textContent), 'sin Telegram: dice que lo configures primero');

    console.log('Instalar Docker en un equipo que no lo tiene (§5.35)');
    const PC = (await api2('GET', '/api/equipos')).datos.equipos.find((x) => x.nombre === 'pc-taller').id;
    await ir(w2, `monitoreo/equipo/${PC}`);
    await hasta(() => d2.querySelector('#mo-docker [data-idk="abrir"]'), 'sin Docker: botón «Instalar Docker»');
    clic(w2, '#mo-docker [data-idk="abrir"]');
    await hasta(() => d2.querySelector('#mo-docker [data-idk-f]'), 'mira el equipo y abre el formulario');
    const fk = d2.querySelector('#mo-docker [data-idk-f]');
    ok(fk.querySelector('[name=variante][value=distro]').checked && fk.querySelector('[name=variante][value=oficial]'), 'distribución por defecto, y la oficial como opción');
    ok(/control total/.test(fk.textContent) && /grupo docker/.test(fk.textContent), 'avisa que usar Docker equivale a administrador');
    ok(fk.elements.contrasena && d2.activeElement === fk.elements.contrasena, 'pide la contraseña de sudo de esa cuenta');
    fk.elements.contrasena.value = 'mala'; enviar(w2, fk);
    await hasta(() => /no es la contraseña/.test(fk.querySelector('.error').textContent) && fk.elements.contrasena.value === '', 'contraseña mala: lo dice y la borra');
    fk.elements.contrasena.value = 'sinsudo'; enviar(w2, fk);
    await hasta(() => d2.querySelector('#mo-docker [data-idk-ag]'), 'sin sudo: ofrece instalar el agente de equipo');
    const fg = d2.querySelector('#mo-docker [data-idk-ag]');
    ok(/agente de equipo/.test(fg.textContent) && /lista cerrada/.test(fg.textContent) && /SSH como hasta ahora/.test(fg.textContent), 'avisa antes qué es el agente y qué puede hacer');
    enviar(w2, fg);
    await hasta(() => /administrador/.test(fg.querySelector('.error').textContent), 'pide la cuenta de administrador');
    clic(w2, '#mo-docker [data-idk="orden"]');
    await hasta(() => /curl .*instalar\.sh/.test(texto(w2, '#mo-docker .eq-copiable code')), '«Prefiero hacerlo allí»: muestra la orden para copiar');
    await new Promise((ok) => setTimeout(ok, 4500));   // el agente falso se vincula a los 4 s
    clic(w2, '#mo-docker [data-idk="abrir"]');
    await hasta(() => d2.querySelector('#mo-docker [data-idk-f]'), 'después vuelve al formulario');
    const fk2 = d2.querySelector('#mo-docker [data-idk-f]');
    ok(!fk2.elements.contrasena, 'con el agente ya no pide contraseña de sudo');
    marcar(w2, '#mo-docker [name=variante][value=oficial]');
    enviar(w2, fk2);
    await hasta(() => d2.querySelector('#mo-docker .mo-cont') || /contenedores/.test(texto(w2, '#mo-docker')), 'Docker instalado: se recargan los contenedores', 8000);
  } catch (e) {
    fallos++; console.log('  MAL  · excepción:', e && e.stack || e);
  } finally {
    for (const v of ventanas) try { v.close(); } catch (e) { /* nada */ }
    p.kill(); if (p2) p2.kill();
    console.log(`\n${pasos - fallos}/${pasos} bien${fallos ? ` · ${fallos} mal` : ''}`);
    process.exit(fallos ? 1 : 0);
  }
})();
