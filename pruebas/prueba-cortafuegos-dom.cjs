/* Prueba con jsdom del cortafuegos en Red (S4i): estado, reglas, activar con cuenta atrás y errores.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-cortafuegos-dom.cjs */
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
const reglas = (w) => [...w.document.querySelectorAll('.rd-cf-reglas tbody tr')];
const acceso = (w, puerto, proto = 'tcp') => {
  const f = [...w.document.querySelectorAll('.rd-puertos .rd-tabla tbody tr')].find((tr) => tr.cells[0].textContent === String(puerto) && tr.cells[1].textContent === proto.toUpperCase());
  return f ? f.cells[3].textContent.trim() : '';
};
async function nuevaAdmin(base) {
  const w = await abrir(base);
  await entrar(w, 'admin');
  await ir(w, 'red');
  await hasta(() => w.document.querySelector('.rd-equipo') && w.document.querySelector('#rd-cf .tit'), 'admin: página Red con la sección del cortafuegos');
  return w;
}
async function regla(w, datos) {
  const f = '#rd-f-regla';
  if (w.document.querySelector(f).hidden) clic(w, '[data-rd=cf-nueva]');
  marcar(w, `${f} input[name=accion][value=${datos.accion || 'allow'}]`);
  for (const k of ['puerto', 'desde', 'nota']) escribir(w, `${f} [name=${k}]`, datos[k] || '');
  const s = w.document.querySelector(`${f} [name=proto]`); s.value = datos.proto || 'tcp';
  clic(w, `${f} button[type=submit]`);
}

(async () => {
  const B = 'http://localhost:8811';
  const p = await arrancarFalsa(8811, ['--listo']);
  try {
    console.log('Lectura');
    const a = await nuevaAdmin(B);
    const d = a.document;
    ok(/Apagado/.test(texto(a, '#rd-cf .tit')) && d.querySelector('[data-rd=cf-act]'), 'apagado, con botón Activar');
    ok(/Cualquier equipo de tu red/.test(texto(a, '.rd-cf-estado')), 'explica qué pasa con el cortafuegos apagado');
    ok(/Docker los abre por su cuenta/.test(texto(a, '#rd-cf .dc-nota')), 'muestra el aviso de Docker');
    ok(reglas(a).length === 2, 'dos reglas');
    ok(/Permitir/.test(reglas(a)[0].textContent) && /192\.168\.0\.0\/24/.test(reglas(a)[0].textContent) && /frigate solo en casa/.test(reglas(a)[0].textContent), 'regla 1: permitir desde una red, con su nota sin «Crewdeck:»');
    ok(/Bloquear/.test(reglas(a)[1].textContent) && /TCP|UDP/.test(reglas(a)[1].cells[2].textContent) && /Cualquier sitio/.test(reglas(a)[1].textContent), 'regla 2: bloquear 5353/udp desde cualquier sitio');
    ok(/Desde fuera/.test(texto(a, '.rd-puertos thead')), 'la tabla de puertos dice «Desde fuera»');
    ok(acceso(a, 22) === 'En la red' && /Docker/.test(acceso(a, 5000)), 'apagado: SSH en la red, frigate por Docker');

    console.log('Añadir reglas');
    await regla(a, { puerto: '70000' });
    await hasta(() => /Puerto no válido/.test(texto(a, '#rd-f-regla .error')), 'puerto 70000: error');
    await regla(a, { puerto: '6000:6010', proto: 'ambos' });
    await hasta(() => /rango de puertos necesita/.test(texto(a, '#rd-f-regla .error')), 'rango con TCP y UDP: error');
    await regla(a, { puerto: '9000', desde: '300.1.1.1' });
    await hasta(() => /«Desde» no válido/.test(texto(a, '#rd-f-regla .error')), '«desde» malo: error');
    await regla(a, { puerto: '9000', nota: 'hola!' });
    await hasta(() => /La nota admite/.test(texto(a, '#rd-f-regla .error')), 'nota con «!»: error');
    await regla(a, { accion: 'deny', puerto: '8080' });
    await hasta(() => /puerto de Crewdeck/.test(texto(a, '#rd-f-regla .error')), 'bloquear el puerto de Crewdeck: error');
    ok(reglas(a).length === 2, 'nada de eso llegó a añadirse');
    await regla(a, { puerto: '5353', proto: 'udp', desde: '192.168.0.0/24', nota: 'mdns de casa' });
    await hasta(() => reglas(a).length === 3, 'regla válida: ya son tres');
    ok(/Regla añadida: permitir 5353 desde 192\.168\.0\.0\/24/.test(avisoTxt(a)), 'aviso de regla añadida');
    ok(d.querySelector('#rd-f-regla').hidden && d.activeElement === d.querySelector('[data-rd=cf-nueva]'), 'el formulario se cierra y el foco vuelve a «Añadir regla»');
    await regla(a, { puerto: '7000:7010', proto: 'tcp' });
    await hasta(() => reglas(a).length === 4, 'un rango TCP también vale');

    console.log('Quitar');
    clic(a, '[data-rd-cf-quitar="4"]');
    await hasta(() => /7000:7010/.test(texto(a, '.rd-cf-conf')), 'pide confirmar con el texto de la regla');
    ok(d.activeElement === d.querySelector('[data-rd=cf-q-si]'), 'el foco va a «Quitar»');
    clic(a, '[data-rd=cf-q-no]');
    await hasta(() => !d.querySelector('.rd-cf-conf') && d.activeElement === d.querySelector('[data-rd-cf-quitar="4"]'), 'Cancelar cierra y devuelve el foco');
    clic(a, '[data-rd-cf-quitar="4"]');
    await hasta(() => d.querySelector('[data-rd=cf-q-si]'), 'otra vez');
    clic(a, '[data-rd=cf-q-si]');
    await hasta(() => reglas(a).length === 3 && /Regla quitada/.test(avisoTxt(a)), 'quitada: vuelven a ser tres');

    console.log('Activar');
    clic(a, '[data-rd=cf-act]');
    await hasta(() => !d.querySelector('#rd-f-cf').hidden && d.activeElement === d.querySelector('#rd-f-cf [name=mi_contrasena]'), 'abre el formulario con el foco en la contraseña');
    ok(/se abren Crewdeck \(puerto 8080\), SSH y las carpetas compartidas/.test(texto(a, '#rd-f-cf')), 'avisa qué se abre antes');
    clic(a, '#rd-f-cf button[type=submit]');
    await hasta(() => /Escribe tu contraseña/.test(texto(a, '#rd-f-cf .error')), 'sin contraseña: error');
    escribir(a, '#rd-f-cf [name=mi_contrasena]', 'mala');
    clic(a, '#rd-f-cf button[type=submit]');
    await hasta(() => /no es correcta/.test(texto(a, '#rd-f-cf .error')) && d.querySelector('#rd-f-cf [name=mi_contrasena]').value === '', 'contraseña mala: error y campo vacío');
    escribir(a, '#rd-f-cf [name=mi_contrasena]', 'prueba1234');
    clic(a, '#rd-f-cf button[type=submit]');
    await hasta(() => d.querySelector('.rd-cf-cuenta'), 'aparece la cuenta atrás');
    ok(/Activando el cortafuegos/.test(texto(a, '.rd-cf-cuenta')) && Number(texto(a, '.rd-cf-cuenta .cuenta')) >= 58, 'con 60 s');
    ok(a.sessionStorage.getItem('crewdeck-cf-token'), 'guarda el token por si se recarga la página');
    await hasta(() => !d.querySelector('.rd-cf-cuenta'), 'se confirma sola a los ~3 s', 6000);
    ok(/Cortafuegos activo\. Se abrieron: 8080\/tcp \(Crewdeck\), 22\/tcp \(SSH\), SMB/.test(avisoTxt(a)), 'aviso con las reglas puestas');
    ok(!a.sessionStorage.getItem('crewdeck-cf-token'), 'y borra el token');
    await hasta(() => /Activo/.test(texto(a, '#rd-cf .tit')) && d.querySelector('[data-rd=cf-des]'), 'ahora: Activo, con Desactivar');
    ok(/Al activarlo se abrieron/.test(texto(a, '.rd-cf-puestas')), 'muestra lo que se abrió al activarlo');
    ok(reglas(a).length === 7, 'tres reglas de antes y cuatro puestas');
    const prot = reglas(a).find((tr) => /Deja entrar a Crewdeck/.test(tr.textContent));
    ok(prot && /8080/.test(prot.textContent) && !prot.querySelector('[data-rd-cf-quitar]'), 'la regla de Crewdeck está protegida: sin Quitar');
    ok(acceso(a, 22) === 'En la red' && acceso(a, 445) === 'En la red', 'SSH y SMB siguen abiertos');
    ok(/Solo algunas IP/.test(acceso(a, 5353, 'udp')), 'mDNS: solo algunas IP');
    ok(/Docker/.test(acceso(a, 8090)), 'mooi-web: Docker (no pasa por ufw)');
    const n22 = reglas(a).findIndex((tr) => /Crewdeck: SSH|SSH/.test(tr.cells[4].textContent)) + 1;
    clic(a, `[data-rd-cf-quitar="${n22}"]`);
    await hasta(() => d.querySelector('[data-rd=cf-q-si]') && /Deja de aplicarse al momento/.test(texto(a, '.rd-cf-conf')), 'quitar SSH con el cortafuegos activo avisa que es al momento');
    clic(a, '[data-rd=cf-q-si]');
    await hasta(() => /Cerrado por el cortafuegos/.test(acceso(a, 22)), 'sin su regla, SSH queda cerrado desde fuera');
    const r409 = await a.fetch('/api/sistema/cortafuegos/activar', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ mi_contrasena: 'prueba1234' }) });
    ok(r409.status === 409, 'activar otra vez: 409');

    console.log('Desactivar');
    clic(a, '[data-rd=cf-des]');
    await hasta(() => !d.querySelector('#rd-f-cf').hidden && /vuelven a estar abiertos/.test(texto(a, '#rd-f-cf')), 'el formulario explica qué pasa al desactivar');
    escribir(a, '#rd-f-cf [name=mi_contrasena]', 'prueba1234');
    clic(a, '#rd-f-cf button[type=submit]');
    await hasta(() => /Cortafuegos apagado/.test(avisoTxt(a)) && /Apagado/.test(texto(a, '#rd-cf .tit')), 'apagado');
    ok(d.activeElement === d.querySelector('[data-rd=cf-act]'), 'el foco vuelve a Activar');
    ok(acceso(a, 22) === 'En la red' && !d.querySelector('.rd-cf-puestas'), 'SSH vuelve a estar en la red y ya no sale lo puesto al activar');

    console.log('Recargar durante la cuenta atrás');
    const ra = await a.fetch('/api/sistema/cortafuegos/activar', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ mi_contrasena: 'prueba1234' }) });
    const tok = (await ra.json()).token;
    a.close();
    const b = await abrir(B);
    await entrar(b, 'admin');
    b.sessionStorage.setItem('crewdeck-cf-token', tok);
    await ir(b, 'red');
    await hasta(() => /Cortafuegos activo/.test(avisoTxt(b)), 'con el token guardado, la página nueva confirma sola');
    await hasta(() => /Activo/.test(texto(b, '#rd-cf .tit')) && !/esperando confirmación/.test(texto(b, '#rd-cf')), 'y queda activo, sin aviso de pendiente', 6000);
    clic(b, '[data-rd=cf-des]');
    escribir(b, '#rd-f-cf [name=mi_contrasena]', 'prueba1234');
    clic(b, '#rd-f-cf button[type=submit]');
    await hasta(() => /Apagado/.test(texto(b, '#rd-cf .tit')), 'apagado otra vez');
    const rb = await b.fetch('/api/sistema/cortafuegos/activar', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ mi_contrasena: 'prueba1234' }) });
    ok(rb.status === 200, 'otra activación sin confirmar (desde «otra página»)');
    b.sessionStorage.removeItem('crewdeck-cf-token');
    await ir(b, 'inicio'); await ir(b, 'red');
    await hasta(() => /esperando confirmación/.test(texto(b, '#rd-cf')), 'sin el token: avisa que hay una activación esperando');
    ok(!b.document.querySelector('.rd-cf-cuenta'), 'y no intenta confirmarla');
    b.close();
  } catch (e) {
    fallos++; console.error(e);
  } finally { p.kill(); }

  for (const [puerto, op, titulo, re, otra] of [[8812, '--cf-sin-ufw', 'Falta el cortafuegos', /sudo apt install ufw/, false], [8813, '--cf-sin-ayudante', 'El ayudante del sistema no está en marcha', /ayudante/, true]]) {
    const q = await arrancarFalsa(puerto, ['--listo', op]);
    try {
      console.log(op);
      const a = await nuevaAdmin('http://localhost:' + puerto);
      ok(texto(a, '#rd-cf .vacia b') === titulo && re.test(texto(a, '#rd-cf .vacia')), `${op}: «${titulo}»`);
      ok(!!a.document.querySelector('[data-rd=cf-otra]') === otra, `${op}: ${otra ? 'con' : 'sin'} «Intentar otra vez»`);
      ok(/Acceso/.test(texto(a, '.rd-puertos thead')) && a.document.querySelectorAll('.rd-if').length > 0, `${op}: el resto de Red funciona igual`);
      a.close();
    } catch (e) {
      fallos++; console.error(e);
    } finally { q.kill(); }
  }
  console.log(`\n${pasos - fallos} de ${pasos} comprobaciones bien`);
  process.exit(fallos ? 1 : 0);
})();
