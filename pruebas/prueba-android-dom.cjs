/* Prueba con jsdom del encargo 41 (fase 5, A2 y A3): «Teléfono o tablet Android» en Equipos → Agregar (buscar cada 5 s,
   USB sin aceptar → listo, emparejar con código, conectar, instalar con modos, 504, apagar la depuración), batería con
   enchufe en Monitoreo, interruptor «Monitor» en la ficha y la vista /?v=monitor (tarjetas, noche y 401).
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-android-dom.cjs */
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
const fila = (w, sel) => w.document.querySelector(`.eq-an-fila${sel}`);
const abrirAndroid = async (w) => {
  const d = w.document;
  await ir(w, 'equipos');
  await hasta(() => d.querySelector('[data-eq="nuevo"]'), 'botón «Vincular equipo»');
  clic(w, '[data-eq="nuevo"]');
  marcar(w, '[name="eq-modo"][value="android"]');
};

(async () => {
  const B = 'http://localhost:8858', B2 = 'http://localhost:8859';
  const p = await arrancarFalsa(8858, ['--listo', '--usuarios', '--monitoreo', '--android']);
  let p2;
  try {
    const apiA = await apiComo(B, 'admin');
    console.log('Equipos → Agregar → Android');
    const w = await abrir(B);
    const d = w.document;
    await entrar(w, 'admin');
    await abrirAndroid(w);
    ok(d.querySelector('[name="eq-modo"][value="android"]') && /Teléfono o tablet Android/.test(d.querySelector('.eq-modo').textContent), 'tercera opción «Teléfono o tablet Android»');
    const an = d.querySelector('.eq-android');
    ok(!an.hidden && d.querySelector('.eq-modo-ssh').hidden && d.querySelector('.eq-agente').hidden, 'muestra solo el panel Android');
    ok(/Emparejar con código/.test(an.textContent) && /Depuración USB/.test(an.textContent) && an.querySelector('details.eq-an-ayuda'), 'explica Wi-Fi, USB y cómo ver Opciones de desarrollador');
    await hasta(() => d.querySelectorAll('.eq-an-fila').length === 3, 'encuentra 3 teléfonos (USB, por emparejar y emparejado)');
    const usb = fila(w, '[data-an-serial="RZ8T60QWERT"]');
    ok(/Falta aceptar/.test(usb.textContent) && /Permitir depuración/.test(usb.querySelector('.eq-an-pista').textContent) && !usb.querySelector('[data-an="instalar"]'), 'USB sin aceptar: explica «¿Permitir depuración?» y no deja instalar');
    ok(/cada 5 s/.test(texto(w, '.eq-an-tit')), 'dice que se revisa cada 5 s');
    await hasta(() => { const f = fila(w, '[data-an-serial="RZ8T60QWERT"]'); return f && /Listo/.test(f.querySelector('.chip').textContent) && f.querySelector('[data-an="instalar"]'); }, 'al aceptarlo, el siguiente sondeo lo marca «Listo» con «Instalar la app»', 13000);

    console.log('Emparejar con código');
    clic(w, '.eq-an-fila[data-an-host="192.168.0.35"] [data-an="emparejar"]');
    let f = d.querySelector('[data-an-form="emparejar"]');
    ok(f && d.activeElement === f.querySelector('[name=codigo]'), 'abre el código con el foco en él');
    ok(f.closest('.eq-an-fila').querySelector('[data-an="emparejar"]').hidden, 'oculta el botón que lo abrió');
    f.querySelector('[name=codigo]').value = '12a45';
    enviar(w, f);
    await hasta(() => /6 números/.test(f.querySelector('.error').textContent), 'código mal escrito: «El código son 6 números»');
    f.querySelector('[name=codigo]').value = '000000';
    enviar(w, f);
    await hasta(() => /no aceptó el código/.test(f.querySelector('.error').textContent), 'código equivocado: 403 en el formulario', 4000);
    await espera(5600);
    ok(d.querySelector('[data-an-form="emparejar"]') === f, 'el sondeo no borra el formulario abierto');
    f.querySelector('[name=codigo]').value = '123 456';
    enviar(w, f);
    await hasta(() => fila(w, '[data-an-serial="192.168.0.35:40123"]'), 'emparejado: aparece el teléfono por Wi-Fi', 5000);
    ok(!fila(w, '[data-an-host="192.168.0.35"]') && /SM-S918B/.test(fila(w, '[data-an-serial="192.168.0.35:40123"]').textContent), 'ya no está en «por emparejar» y muestra el modelo');
    await hasta(() => d.activeElement && d.activeElement.closest('[data-an-serial="192.168.0.35:40123"]'), 'el foco pasa a «Instalar la app» de ese teléfono');

    console.log('Conectar');
    clic(w, '.eq-an-fila[data-an-host="192.168.0.88"] [data-an="conectar"]');
    await hasta(() => fila(w, '[data-an-serial="192.168.0.88:41235"]'), 'el emparejado se conecta y queda listo', 4000);

    console.log('Instalar (504 y luego bien)');
    clic(w, '.eq-an-fila[data-an-serial="192.168.0.35:40123"] [data-an="instalar"]');
    f = d.querySelector('[data-an-form="instalar"]');
    ok(f && f.querySelectorAll('[name=modo]').length === 2 && /Vigilante/.test(f.textContent) && /Monitor/.test(f.textContent), 'casillas Vigilante y Monitor');
    ok(f.querySelector('[name=nombre]').placeholder === 'SM-S918B', 'nombre opcional con el modelo de ejemplo');
    f.querySelector('[name=nombre]').value = 'tele lejos';
    enviar(w, f);
    await hasta(() => !f.querySelector('.eq-an-progreso').hidden && /Vincular este teléfono/.test(f.querySelector('.eq-an-progreso').textContent) && f.querySelector('.eq-an-barra'), 'indicador con barra y qué aceptar en el teléfono');
    ok(f.querySelector('[name=nombre]').disabled && f.querySelector('[data-an="cancelar"]').disabled, 'mientras instala no se puede cambiar ni cancelar');
    await hasta(() => /no llegó a vincularse/.test(f.querySelector('.error').textContent), '504: explica que no llegó a vincularse', 5000);
    ok(f.querySelector('.eq-an-progreso').hidden && !f.querySelector('[name=nombre]').disabled, 'quita el indicador y deja reintentar');
    f.querySelector('[name=nombre]').value = 'tele-cocina';
    marcar(w, '[data-an-form="instalar"] [name=modo][value="vigilante"]');
    marcar(w, '[data-an-form="instalar"] [name=modo][value="monitor"]');
    enviar(w, f);
    await hasta(() => d.querySelector('.eq-an-fin'), 'instalado: pantalla de fin', 5000);
    ok(/«tele-cocina» quedó vinculado/.test(texto(w, '.eq-an-fin .dc-nota')) && /vigilante y monitor/.test(texto(w, '.eq-an-fin .dc-nota')), 'dice el nombre y los modos');
    ok(d.activeElement === d.querySelector('.eq-an-fin .dc-nota'), 'el foco va al aviso de éxito');
    ok(/Último paso recomendado/.test(texto(w, '.eq-an-seguro')) && /control total/.test(texto(w, '.eq-an-seguro')), 'recomienda apagar la depuración y explica por qué');
    await espera(5600);
    ok(d.querySelector('.eq-an-fin'), 'el sondeo no borra la pantalla de fin');
    clic(w, '[data-an="terminar"]');
    await hasta(() => /depuración inalámbrica del teléfono quedó apagada/.test(texto(w, '.eq-an-res')), 'Wi-Fi: «quedó apagada»', 3000);
    ok(d.activeElement === d.querySelector('[data-an="listo"]') && /Ver el equipo/.test(texto(w, '[data-an="listo"]')), 'botón «Ver el equipo» con el foco');
    clic(w, '[data-an="listo"]');
    await hasta(() => [...d.querySelectorAll('[data-eq-id]')].some((x) => /tele-cocina/.test(x.textContent)), 'la lista de equipos ya trae el nuevo');
    const eqs = (await apiA('GET', '/api/equipos')).datos.equipos;
    const COC = eqs.find((x) => x.nombre === 'tele-cocina').id, TAB = eqs.find((x) => x.nombre === 'tablet-sala').id;
    await hasta(() => d.activeElement && d.activeElement.closest(`[data-eq-id="${COC}"]`), 'el foco va a su tarjeta');
    const tc = d.querySelector(`[data-eq-id="${COC}"]`);
    ok(/Android/.test(tc.querySelector('.dc-chips').textContent) && tc.querySelector('use[href="#i-telefono"]'), 'tarjeta con distintivo Android e icono de teléfono');
    ok(tc.querySelector('[data-eq-monitor]').checked && tc.querySelector('[data-eq-monitor]').getAttribute('role') === 'switch', 'interruptor «Monitor» encendido (lo pidió al instalar)');

    console.log('USB: apagar y desenchufar');
    await abrirAndroid(w);
    await hasta(() => fila(w, '[data-an-serial="RZ8T60QWERT"] [data-an="instalar"]'), 'el USB sigue listo');
    clic(w, '.eq-an-fila[data-an-serial="RZ8T60QWERT"] [data-an="instalar"]');
    enviar(w, d.querySelector('[data-an-form="instalar"]'));
    await hasta(() => d.querySelector('.eq-an-fin'), 'sin modos ni nombre también se instala', 5000);
    ok(/«Pixel 7a» quedó vinculado/.test(texto(w, '.eq-an-fin .dc-nota')) && /Manda su batería y sus medidas a Monitoreo\./.test(texto(w, '.eq-an-fin .dc-nota')), 'usa el modelo como nombre');
    clic(w, '[data-an="terminar"]');
    await hasta(() => /ya puedes desenchufarlo/.test(texto(w, '.eq-an-res')), 'USB: «ya puedes desenchufarlo»', 3000);
    clic(w, '[data-an="listo"]');
    await hasta(() => [...d.querySelectorAll('[data-eq-id]')].some((x) => /Pixel 7a/.test(x.textContent)), 'aparece en la lista');

    console.log('Interruptor «Monitor»');
    const sw = () => d.querySelector(`[data-eq-id="${TAB}"] [data-eq-monitor]`);
    ok(sw() && sw().checked, 'tablet-sala: Monitor encendido');
    marcar(w, `[data-eq-id="${TAB}"] [data-eq-monitor]`, false);
    ok(sw().disabled, 'se desactiva mientras guarda');
    await hasta(() => !sw().disabled, 'guardado');
    ok((await apiA('GET', '/api/equipos')).datos.equipos.find((x) => x.id === TAB).monitor === false, 'PUT monitor {activo:false} llegó al núcleo');
    marcar(w, `[data-eq-id="${TAB}"] [data-eq-monitor]`, true);
    await hasta(() => !sw().disabled, 'encendido otra vez');
    ok((await apiA('GET', '/api/equipos')).datos.equipos.find((x) => x.id === TAB).monitor === true, 'y el núcleo lo tiene encendido');

    console.log('Batería en Monitoreo');
    await ir(w, 'monitoreo');
    await hasta(() => d.querySelector(`.mo-eq[data-mo-id="${TAB}"]`) && /64 %/.test(d.querySelector(`.mo-eq[data-mo-id="${TAB}"]`).textContent), 'tablet-sala: batería 64 %');
    ok(!/enchufada/.test(d.querySelector(`.mo-eq[data-mo-id="${TAB}"]`).textContent), 'sin enchufar no dice «enchufada»');
    const PIX = (await apiA('GET', '/api/equipos')).datos.equipos.find((x) => x.nombre === 'Pixel 7a').id;
    await hasta(() => d.querySelector(`.mo-eq[data-mo-id="${PIX}"]`), 'el Pixel 7a ya sale en Monitoreo');
    const px = d.querySelector(`.mo-eq[data-mo-id="${PIX}"]`);
    ok(/81 %/.test(px.textContent) && /enchufada/.test(px.textContent) && px.querySelector('use[href="#i-enchufe"]'), 'Pixel 7a (USB): 81 % · enchufada con su icono');

    console.log('Vista /?v=monitor');
    const r = await fetch(B + '/api/monitor/entrar?c=prueba-monitor', { redirect: 'manual' });
    ok(r.status === 303 && r.headers.get('location') === '/?v=monitor', 'entrar → 303 a /?v=monitor');
    const gm = /crewdeck_monitor=([^;]*)/.exec(r.headers.get('set-cookie') || '');
    const wm = await abrir(B, '?v=monitor', 'crewdeck_monitor=' + gm[1]);
    const dm = wm.document;
    await hasta(() => dm.querySelectorAll('.vm-eq').length >= 4, 'tarjetas grandes por equipo');
    ok(!dm.querySelector('nav.lado') && dm.documentElement.classList.contains('con-monitor'), 'sin menú, a pantalla completa');
    ok(/tablet-sala/.test(texto(wm, '.vm-yo')) && dm.title === 'Monitor · Crewdeck', 'dice qué dispositivo es');
    const ttab = [...dm.querySelectorAll('.vm-eq')].find((x) => /tablet-sala/.test(x.querySelector('h3').textContent));
    ok(/Este dispositivo/.test(ttab.querySelector('header').textContent), 'su tarjeta dice «Este dispositivo»');
    ok(/64%/.test(ttab.textContent) && /Sin enchufar/.test(ttab.textContent), 'anillo de batería con «Sin enchufar»');
    ok(['CPU', 'RAM', 'Temp.', 'Disco'].every((n) => ttab.textContent.includes(n)) && ttab.querySelectorAll('.vm-anillo').length === 3, 'anillos de CPU y RAM, temperatura y disco');
    ok(dm.querySelectorAll('.vm-discos li').length >= 1 && dm.querySelector('[data-vm-ir="avisos"] .vm-insignia:not([hidden])'), 'almacenamiento abajo y el número de avisos en la barra lateral');
    const vcaido = dm.querySelector('.vm-eq.caido');
    ok(vcaido && /Sin respuesta/.test(vcaido.textContent), 'el equipo caído resalta «Sin respuesta»');
    ok(dm.querySelector('.vm-resumen.mal') && /no responde/.test(texto(wm, '#vm-resumen')), 'resumen arriba: equipos que no responden');
    ok(!dm.querySelector('#vm-avisos').hidden && dm.querySelectorAll('#vm-avisos li').length >= 1, 'lista de avisos abiertos');
    ok(/\d{1,2}:\d{2}/.test(texto(wm, '#vm-hora')), 'reloj grande');
    clic(wm, '#vm-noche');
    ok(dm.querySelector('.vm').classList.contains('noche') && dm.querySelector('#vm-noche').getAttribute('aria-pressed') === 'true' && !dm.querySelector('#vm-dormido').hidden && /\d{1,2}:\d{2}/.test(texto(wm, '.vm-gran-hora')), 'botón «Noche»: reloj tenue (aria-pressed)');
    clic(wm, '#vm-dormido');
    ok(!dm.querySelector('.vm').classList.contains('noche') && dm.querySelector('#vm-dormido').hidden, 'al tocarlo se despierta');
    clic(wm, '[data-vm-ir="equipos"]');
    ok(dm.querySelectorAll('.vm-fila[data-vm-eq]').length >= 4 && dm.querySelector('[data-vm-ir="equipos"]').getAttribute('aria-current') === 'page', 'Equipos: una fila por equipo');
    clic(wm, `.vm-fila[data-vm-eq="${TAB}"]`);
    await hasta(() => dm.querySelector('.vm-ficha') && /tablet-sala/.test(texto(wm, '#vm-titulo')) && !dm.querySelector('#vm-atras').hidden, 'ficha del equipo con su nombre y «volver»');
    ok(/Sin enchufar/.test(texto(wm, '.vm-datos')) && /Solo lectura/.test(texto(wm, '.vm-datos')), 'datos con la batería y «solo lectura»');
    clic(wm, '#vm-atras');
    ok(dm.querySelector('.vm-fila[data-vm-eq]'), '«volver» lleva a Equipos');
    clic(wm, '[data-vm-ir="avisos"]');
    ok(dm.querySelectorAll('#vm-avisos li').length >= 1, 'Avisos: la lista completa');
    await ir(w, 'equipos');
    await hasta(() => d.querySelector(`[data-eq-id="${TAB}"] [data-eq-monitor]`), 'de vuelta en Equipos');
    marcar(w, `[data-eq-id="${TAB}"] [data-eq-monitor]`, false);
    await hasta(() => !d.querySelector(`[data-eq-id="${TAB}"] [data-eq-monitor]`).disabled, 'apaga el Monitor de tablet-sala');
    await hasta(() => /Vuelve a abrir el monitor desde la app/.test(texto(wm, 'h1')), 'al refrescar (10 s) el monitor dice «Vuelve a abrir el monitor desde la app»', 12000);
    ok(dm.activeElement === dm.querySelector('h1'), 'con el foco en el mensaje');
    const wsin = await abrir(B, '?v=monitor');
    await hasta(() => /Vuelve a abrir el monitor desde la app/.test(texto(wsin, 'h1')), 'sin cookie de monitor: el mismo mensaje (401)');

    console.log('Sin adb');
    p2 = await arrancarFalsa(8859, ['--listo', '--android', '--sin-adb']);
    const w2 = await abrir(B2);
    await entrar(w2, 'admin');
    await abrirAndroid(w2);
    await hasta(() => /Falta adb en el servidor/.test(texto(w2, '.eq-an-lista .error')), 'dice que falta adb y cómo instalarlo');
    ok(!w2.document.querySelector('.eq-an-fila'), 'sin filas');
    clic(w2, '[data-eq="nuevo"]');
    ok(w2.document.querySelector('#eq-nuevo').hidden, 'cerrar «Vincular equipo» funciona');
  } catch (e) {
    fallos++; console.log('  MAL  · excepción:', e && e.stack || e);
  } finally {
    for (const v of ventanas) try { v.close(); } catch (e) { /* nada */ }
    p.kill(); if (p2) p2.kill();
    console.log(`\n${pasos - fallos}/${pasos} bien${fallos ? ` · ${fallos} mal` : ''}`);
    process.exit(fallos ? 1 : 0);
  }
})();
