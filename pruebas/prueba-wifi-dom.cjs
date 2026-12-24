/* Prueba con jsdom del wifi en Red (S4j): buscar redes, conectar, clave mala, prioridad y olvidar.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-wifi-dom.cjs */
'use strict';
const { spawn } = require('child_process');
const path = require('path');
const fs = require('fs');
const { JSDOM } = require('jsdom');

const RAIZ = path.resolve(__dirname, '..');
let fallos = 0, pasos = 0;
const ok = (cond, txt) => { pasos++; if (cond) console.log('  bien ·', txt); else { fallos++; console.log('  MAL  ·', txt); } };
const espera = (ms) => new Promise((r) => setTimeout(r, ms));
async function hasta(fn, txt, ms = 4000) {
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
  w.eval(fs.readFileSync(path.join(RAIZ, 'web/app.js'), 'utf8'));
  return w;
}
const escribir = (w, sel, v) => { const e = w.document.querySelector(sel); e.value = v; e.dispatchEvent(new w.Event('input', { bubbles: true })); };
const clic = (w, sel) => w.document.querySelector(sel).click();
const texto = (w, sel) => (w.document.querySelector(sel) || {}).textContent || '';
const rutasMenu = (w) => [...w.document.querySelectorAll('nav.lado a[data-ruta]')].map((a) => a.dataset.ruta);
const rutasAbajo = (w) => [...w.document.querySelectorAll('nav.abajo a[data-ruta]')].map((a) => a.dataset.ruta);
async function entrar(w, usuario, clave = 'prueba1234') {
  await hasta(() => w.document.querySelector('#l-usuario'), `${usuario}: inicio de sesión`);
  escribir(w, '#l-usuario', usuario); escribir(w, '#l-contrasena', clave); clic(w, '#login button[type=submit]');
  await hasta(() => w.document.querySelector('#titulo'), `${usuario}: dentro`, 6000);
}
const ir = async (w, k) => { w.location.hash = '#/' + k; await espera(120); };
const marcar = (w, sel) => { const e = w.document.querySelector(sel); e.checked = true; e.dispatchEvent(new w.Event('change', { bubbles: true })); };

const avisoTxt = (w) => texto(w, '#aviso');
async function nuevaAdmin(base) {
  const w = await abrir(base);
  await entrar(w, 'admin');
  await ir(w, 'red');
  await hasta(() => w.document.querySelector('.rd-equipo'), 'admin: página Red cargada');
  return w;
}

const W = '[data-if=wlp2s0]';
async function buscar(w) {
  clic(w, `${W} [data-rd=wf-buscar]`);
  await hasta(() => /Buscando redes/.test(texto(w, W)), 'buscar: «Buscando redes…» mientras tanto');
  await hasta(() => w.document.querySelector(`${W} .rd-wf-red`), 'buscar: lista de redes', 6000);
}
const redes = (w) => [...w.document.querySelectorAll(`${W} .rd-wf-red`)];
const red = (w, ssid) => redes(w).find((b) => b.querySelector('.rd-wf-nom').textContent === ssid);

(async () => {
  const B = 'http://localhost:8841';
  const p = await arrancarFalsa(8841, ['--listo', '--red-segundos', '8', '--wifi-espera', '400']);
  try {
    console.log('Tarjeta wifi sin red guardada');
    const a = await nuevaAdmin(B);
    ok(/Sin conectar/.test(texto(a, `${W} .rd-dl`)) && /Guardada\s*Ninguna/.test(texto(a, `${W} .rd-dl`)), 'sin red conectada ni guardada');
    ok(!a.document.querySelector(`${W} [data-rd=wf-olvidar]`) && !a.document.querySelector(`${W} [data-rd=wf-prio]`), 'sin red guardada no hay «Olvidar» ni «Prioridad»');
    await buscar(a);
    const nombres = redes(a).map((b) => b.querySelector('.rd-wf-nom').textContent);
    ok(JSON.stringify(nombres) === JSON.stringify(['CasaPrueba', 'CasaPrueba-5G', 'Cafe libre', 'Vecino']), 'redes ordenadas por señal (' + nombres.join(', ') + ')');
    ok(/Segura · 2,4 GHz/.test(red(a, 'CasaPrueba').textContent) && red(a, 'CasaPrueba').querySelector('use[href="#i-candado"]'), 'segura con candado y banda');
    ok(/Abierta · 2,4 GHz/.test(red(a, 'Cafe libre').textContent) && !red(a, 'Cafe libre').querySelector('use[href="#i-candado"]'), 'abierta sin candado');
    ok(/5 GHz/.test(red(a, 'CasaPrueba-5G').textContent), 'la de 5 GHz dice su banda');
    ok(red(a, 'CasaPrueba').querySelector('.rd-wf-barras').dataset.n === '4' && red(a, 'Vecino').querySelector('.rd-wf-barras').dataset.n === '1', 'barras de señal (4 la fuerte, 1 la débil)');
    ok(/Se encontraron 4 redes/.test(texto(a, `${W} .rd-wf-lista`)), 'dice cuántas redes hay');
    ok(a.document.activeElement === red(a, 'CasaPrueba'), 'el foco pasa a la primera red');

    console.log('Formulario de conexión');
    red(a, 'Cafe libre').click();
    const F = '#rd-f-wf-wlp2s0';
    await hasta(() => a.document.querySelector(F), 'red abierta: formulario');
    ok(!a.document.querySelector(`${F} [name=clave]`), 'red abierta: no pide contraseña del wifi');
    ok(a.document.activeElement === a.document.querySelector(`${F} [name=mi_contrasena]`), 'red abierta: foco en tu contraseña');
    clic(a, `${F} [data-rd=cerrar]`);
    await hasta(() => !a.document.querySelector(F) && a.document.activeElement === red(a, 'Cafe libre'), 'Cancelar vuelve el foco a la red');
    red(a, 'CasaPrueba').click();
    await hasta(() => a.document.querySelector(`${F} [name=clave]`), 'red segura: pide la contraseña del wifi');
    const cl = a.document.querySelector(`${F} [name=clave]`);
    ok(cl.type === 'password' && cl.value === '' && cl.autocomplete === 'new-password', 'la contraseña del wifi va oculta, vacía y sin autocompletar');
    ok(a.document.activeElement === cl, 'foco en la contraseña del wifi');
    ok(a.document.querySelector(`${F} [name=prioridad][value=cable]`).checked, 'prioridad por defecto: cable primero');
    ok(!a.document.querySelector(`${F} .rd-wf-mas`).open, 'IP y DNS plegados por defecto');
    escribir(a, `${F} [name=mi_contrasena]`, 'prueba1234');
    clic(a, `${F} button[type=submit]`);
    await hasta(() => /Escribe la contraseña del wifi/.test(texto(a, `${F} .error`)), 'sin contraseña del wifi: se pide');
    escribir(a, `${F} [name=clave]`, 'corta');
    clic(a, `${F} button[type=submit]`);
    await hasta(() => /de 8 a 63 caracteres/.test(texto(a, `${F} .error`)), 'contraseña corta: se explica');
    escribir(a, `${F} [name=clave]`, 'clave-wifi-prueba');
    escribir(a, `${F} [name=dns]`, 'x');
    clic(a, `${F} button[type=submit]`);
    await hasta(() => /«x» no es una dirección IPv4/.test(texto(a, `${F} .error`)) && a.document.querySelector(`${F} .rd-wf-mas`).open, 'DNS mal: se abre «IP y DNS» y se explica');
    escribir(a, `${F} [name=dns]`, '');
    escribir(a, `${F} [name=mi_contrasena]`, 'mala');
    clic(a, `${F} button[type=submit]`);
    await hasta(() => /contraseña actual no es correcta/.test(texto(a, `${F} .error`)), 'tu contraseña mal: 403 tal cual');

    console.log('Conectar con la clave buena (se confirma solo)');
    escribir(a, `${F} [name=mi_contrasena]`, 'prueba1234');
    clic(a, `${F} button[type=submit]`);
    await hasta(() => /Conectando wlp2s0 a «CasaPrueba»/.test(texto(a, '.rd-cuenta')) && /Conectando al wifi/.test(texto(a, '.rd-cuenta')), 'cuenta atrás «Conectando al wifi…»');
    ok(!a.document.querySelector('.rd-cuenta [data-rd-cu=mantener]') && a.document.querySelector('.rd-cuenta [data-rd-cu=deshacer]'), 'sin «Mantener» (se confirma solo), con «Deshacer»');
    ok(!/clave-wifi-prueba/.test(a.document.body.innerHTML), 'la contraseña del wifi no queda en la página');
    await hasta(() => !a.document.querySelector('.rd-cuenta') && /Conectado a «CasaPrueba»/.test(avisoTxt(a)), 'conectado: «Conectado a «CasaPrueba»»', 7000);
    await hasta(() => /CasaPrueba/.test(texto(a, `${W} .rd-wf-ssid`)) && /Conectada/.test(texto(a, `${W} .rd-if-cab .chip`)), 'la tarjeta muestra la red conectada');
    ok(/Excelente/.test(texto(a, `${W} .rd-dl`)) && /-48 dBm/.test(texto(a, `${W} .rd-dl`)), 'y la señal');
    ok(/CasaPrueba\s*El cable va primero/.test(texto(a, `${W} .rd-dl`)), 'guardada con «El cable va primero»');
    ok(a.document.querySelector(`${W} [data-rd=wf-olvidar]`) && a.document.querySelector(`${W} [data-rd=wf-prio]`), 'ahora hay «Olvidar red» y «Cambiar prioridad»');
    let bus = await (await fetch(B + '/api/sistema/red', { headers: {} })).status;
    ok(bus === 401, 'la API de red pide sesión');

    console.log('Cambiar prioridad');
    clic(a, `${W} [data-rd=wf-prio]`);
    await hasta(() => /Prioridad de «CasaPrueba»/.test(texto(a, F)), 'formulario de prioridad');
    ok(a.document.querySelector(`${F} [name=clave]`).value === '' && /Vuelve a escribirla/.test(texto(a, F)), 'pide otra vez la contraseña del wifi, vacía');
    marcar(a, `${F} [name=prioridad][value=wifi]`);
    escribir(a, `${F} [name=mi_contrasena]`, 'prueba1234');
    clic(a, `${F} button[type=submit]`);
    await hasta(() => /Vuelve a escribir la contraseña del wifi/.test(texto(a, `${F} .error`)), 'sin la contraseña del wifi: se pide');
    escribir(a, `${F} [name=clave]`, 'clave-wifi-prueba');
    clic(a, `${F} button[type=submit]`);
    await hasta(() => a.document.querySelector('.rd-cuenta'), 'prioridad: cuenta atrás');
    await hasta(() => !a.document.querySelector('.rd-cuenta') && /Prioridad guardada: el wifi va primero/.test(avisoTxt(a)), 'prioridad guardada', 7000);
    await hasta(() => /El wifi va primero/.test(texto(a, `${W} .rd-dl`)), 'la tarjeta dice «El wifi va primero»');

    console.log('Clave mala: vuelve lo anterior');
    await buscar(a);
    ok(/Conectada/.test(texto(a, `${W} .rd-wf-red[aria-current]`)) && red(a, 'CasaPrueba').hasAttribute('aria-current'), 'la red conectada sale marcada');
    red(a, 'CasaPrueba-5G').click();
    await hasta(() => a.document.querySelector(`${F} [name=clave]`), 'formulario de CasaPrueba-5G');
    escribir(a, `${F} [name=clave]`, 'otra-clave-mala');
    escribir(a, `${F} [name=mi_contrasena]`, 'prueba1234');
    clic(a, `${F} button[type=submit]`);
    await hasta(() => /Conectando wlp2s0 a «CasaPrueba-5G»/.test(texto(a, '.rd-cuenta')), 'cuenta atrás de CasaPrueba-5G');
    const c = await nuevaAdmin(B);
    await hasta(() => /Conectando wlp2s0 a «CasaPrueba-5G»/.test(texto(c, '.rd-cuenta')) || /esperando confirmación/.test(texto(c, '.rd-cuenta')), 'otra pestaña ve el cambio pendiente');
    ok(!c.document.querySelector('.rd-cuenta [data-rd-cu=mantener]'), 'y no puede confirmarlo');
    c.close();
    await hasta(() => /No se pudo conectar: revisa la contraseña/.test(texto(a, '.rd-cuenta')) || /No se pudo conectar: revisa la contraseña/.test(avisoTxt(a)), 'al vencer: «No se pudo conectar: revisa la contraseña»', 12000);
    await hasta(() => !a.document.querySelector('.rd-cuenta') && /CasaPrueba\s*El wifi va primero/.test(texto(a, `${W} .rd-dl`)), 'vuelve la red de antes (CasaPrueba)', 10000);

    console.log('Red oculta');
    await buscar(a);
    clic(a, `${W} [data-rd-wf-red=otra]`);
    await hasta(() => a.document.activeElement === a.document.querySelector(`${F} [name=ssid]`), 'red oculta: foco en el nombre');
    escribir(a, `${F} [name=mi_contrasena]`, 'prueba1234');
    clic(a, `${F} button[type=submit]`);
    await hasta(() => /nombre de la red/.test(texto(a, `${F} .error`)), 'sin nombre: se pide');
    clic(a, `${F} [data-rd=cerrar]`);
    await hasta(() => !a.document.querySelector(F) && a.document.activeElement === a.document.querySelector(`${W} [data-rd-wf-red=otra]`), 'Cancelar vuelve a «Otra red»');

    console.log('Olvidar la red');
    clic(a, `${W} [data-rd=wf-olvidar]`);
    const Q = '#rd-f-wfq-wlp2s0';
    await hasta(() => /Se olvida «CasaPrueba»/.test(texto(a, Q)) && a.document.activeElement === a.document.querySelector(`${Q} [name=mi_contrasena]`), 'olvidar: pide tu contraseña');
    escribir(a, `${Q} [name=mi_contrasena]`, 'prueba1234');
    clic(a, `${Q} button[type=submit]`);
    await hasta(() => /Olvidaste la red «CasaPrueba»/.test(texto(a, '.rd-cuenta')), 'olvidar: cuenta atrás');
    await hasta(() => !a.document.querySelector('.rd-cuenta') && /confirmado/.test(avisoTxt(a)), 'la página confirma sola', 7000);
    await hasta(() => /Guardada\s*Ninguna/.test(texto(a, `${W} .rd-dl`)) && !a.document.querySelector(`${W} [data-rd=wf-olvidar]`), 'ya no hay red guardada');
    a.close();
  } catch (e) {
    fallos++; console.error(e);
  } finally { p.kill(); }

  const p2 = await arrancarFalsa(8842, ['--listo', '--wifi-sin-iw', '--wifi-espera', '100']);
  try {
    console.log('Sin iw');
    const a = await nuevaAdmin('http://localhost:8842');
    clic(a, `${W} [data-rd=wf-buscar]`);
    await hasta(() => /Falta iw/.test(texto(a, `${W} [role=alert]`)), 'sin iw: el 400 tal cual');
    ok(/Buscar otra vez/.test(texto(a, `${W} [data-rd=wf-buscar]`)), 'se puede volver a intentar');
    a.close();
  } catch (e) {
    fallos++; console.error(e);
  } finally { p2.kill(); }
  console.log(`\n${pasos - fallos} de ${pasos} comprobaciones bien`);
  process.exit(fallos ? 1 : 0);
})();
