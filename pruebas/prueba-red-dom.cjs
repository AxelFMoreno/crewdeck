/* Prueba con jsdom de Red (S4e + S4f): equipo, interfaces, puertos y cambios con cuenta atrás.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-red-dom.cjs */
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

const filas = (w) => w.document.querySelectorAll('.rd-puertos .rd-tabla tbody tr').length;
const avisoTxt = (w) => texto(w, '#aviso');
const red = async (base) => {
  const r = await fetch(base + '/api/sistema/red/confirmar', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{"token":"x"}' });
  return r.status;
};
async function nuevaAdmin(base) {
  const w = await abrir(base);
  await entrar(w, 'admin');
  await ir(w, 'red');
  await hasta(() => w.document.querySelector('.rd-equipo'), 'admin: página Red cargada');
  return w;
}
async function cambiarIp(w, nombre, datos) {
  clic(w, `[data-if="${nombre}"] [data-rd=editar]`);
  const f = `#rd-f-${nombre}`;
  await hasta(() => !w.document.querySelector(f).hidden, `${nombre}: formulario abierto`);
  marcar(w, `${f} input[name=modo][value=${datos.modo}]`);
  for (const k of ['direccion', 'puerta_enlace', 'dns', 'mi_contrasena']) if (k in datos) escribir(w, `${f} [name=${k}]`, datos[k]);
  clic(w, `${f} button[type=submit]`);
}

(async () => {
  const B = 'http://localhost:8797';
  const p = await arrancarFalsa(8797, ['--listo', '--usuarios', '--red-segundos', '6']);
  try {
    console.log('Solo administradores');
    const m = await abrir(B);
    await entrar(m, 'lucia');
    ok(!rutasMenu(m).includes('red'), 'el miembro no ve Red en el menú');
    await ir(m, 'red');
    await hasta(() => m.location.hash === '#/inicio', 'el miembro que abre #/red vuelve a Inicio');
    await espera(300); // que terminen las peticiones de Inicio antes de cerrar la ventana
    m.close();

    console.log('Lectura (S4e)');
    let a = await nuevaAdmin(B);
    ok(/crewdeck-prueba/.test(texto(a, '.rd-equipo')), 'nombre del equipo arriba');
    ok(/192\.168\.0\.50/.test(texto(a, '.rd-equipo')) && a.document.querySelector('[data-rd-copiar="192.168.0.50"]'), 'IP principal con botón Copiar');
    ok(/192\.168\.0\.1/.test(texto(a, '.rd-equipo')) && /1\.1\.1\.1/.test(texto(a, '.rd-equipo')), 'puerta de enlace y DNS');
    const fis = [...a.document.querySelectorAll('.rd > .rd-lista > .rd-if')].map((x) => x.dataset.if);
    ok(JSON.stringify(fis) === JSON.stringify(['enp3s0', 'enp4s0', 'wlp2s0']), 'interfaces físicas primero (' + fis.join(',') + ')');
    ok(/Conectada · 1 Gb\/s/.test(texto(a, '[data-if=enp3s0] .chip')) && /Automática \(DHCP\)/.test(texto(a, '[data-if=enp3s0] .rd-dl')), 'enp3s0: conectada, 1 Gb/s y DHCP');
    ok(/Sin conectar/.test(texto(a, '[data-if=enp4s0] .chip')), 'enp4s0: sin conectar');
    ok(a.document.querySelector('[data-if=enp3s0] [data-rd=editar]') && !a.document.querySelector('[data-if=wlp2s0] [data-rd=editar]'), 'solo las de cable tienen «Cambiar IP»');
    const virt = a.document.querySelector('details.rd-virt');
    ok(virt && !virt.open && /Docker, máquinas virtuales y VPN/.test(texto(a, '.rd-virt summary')) && virt.querySelectorAll('.rd-if').length === 4, 'virtuales plegadas en «Docker, máquinas virtuales y VPN» (4)');
    ok(/VPN · tailscale0/.test(texto(a, '.rd-virt')) && /Sin MAC/.test(texto(a, '[data-if=tailscale0]')), 'tailscale0 como VPN y sin MAC');
    ok(a.document.querySelector('[data-rd-filtro]').checked && filas(a) === 7, 'filtro «solo abiertos a la red» activo: 7 puertos (' + filas(a) + ')');
    ok(/Se ocultan 3 puertos/.test(texto(a, '#rd-pu-cuerpo')), 'dice cuántos se ocultan');
    const enl = a.document.querySelector('.rd-tabla a[href="#/docker/c/frigate"]');
    ok(enl && /App: frigate/.test(enl.textContent), 'la app enlaza a su contenedor en Docker');
    a.document.querySelector('[data-rd-filtro]').checked = false;
    a.document.querySelector('[data-rd-filtro]').dispatchEvent(new a.Event('change', { bubbles: true }));
    ok(filas(a) === 10 && /Solo este equipo/.test(texto(a, '.rd-tabla')), 'sin filtro: 10 puertos, los locales como «Solo este equipo»');
    ok(!a.document.querySelector('.rd-puertos .dc-nota'), 'con ayudante no hay aviso de puertos incompletos');

    console.log('Nombre del equipo');
    clic(a, '[data-rd=nombre]');
    escribir(a, '#rd-f-nombre [name=nombre]', '-malo');
    clic(a, '#rd-f-nombre button[type=submit]');
    await hasta(() => /minúsculas, números y guiones/.test(texto(a, '#rd-f-nombre .error')), 'nombre no válido: se explica');
    escribir(a, '#rd-f-nombre [name=nombre]', 'servidor-casa');
    escribir(a, '#rd-f-nombre [name=mi_contrasena]', 'mala');
    clic(a, '#rd-f-nombre button[type=submit]');
    await hasta(() => /contraseña actual no es correcta/.test(texto(a, '#rd-f-nombre .error')), 'contraseña mala: 403 tal cual');
    escribir(a, '#rd-f-nombre [name=mi_contrasena]', 'prueba1234');
    clic(a, '#rd-f-nombre button[type=submit]');
    await hasta(() => /servidor-casa/.test(texto(a, '.rd-equipo .rd-dato')) && /se llama «servidor-casa»/.test(avisoTxt(a)), 'nombre cambiado y aviso');

    console.log('IP fija con confirmación desde la dirección nueva (S4f)');
    clic(a, '[data-if=enp3s0] [data-rd=editar]');
    ok([...a.document.querySelectorAll('#rd-f-enp3s0 [data-rd-fija]')].every((x) => x.hidden), 'en DHCP no se ven IP ni puerta de enlace');
    clic(a, '[data-if=enp3s0] [data-rd=editar]');
    await cambiarIp(a, 'enp3s0', { modo: 'fija', direccion: '192.168.0.60', mi_contrasena: 'prueba1234' });
    await hasta(() => /con su máscara/.test(texto(a, '#rd-f-enp3s0 .error')), 'IP sin máscara: se pide la máscara');
    ok([...a.document.querySelectorAll('#rd-f-enp3s0 [data-rd-fija]')].every((x) => !x.hidden), 'en IP fija se ven IP y puerta de enlace');
    escribir(a, '#rd-f-enp3s0 [name=direccion]', '192.168.0.60/24');
    escribir(a, '#rd-f-enp3s0 [name=dns]', '1.1.1.1, x');
    clic(a, '#rd-f-enp3s0 button[type=submit]');
    await hasta(() => /«x» no es una dirección IPv4/.test(texto(a, '#rd-f-enp3s0 .error')), 'DNS mal escrito: se explica');
    escribir(a, '#rd-f-enp3s0 [name=dns]', '1.1.1.1');
    escribir(a, '#rd-f-enp3s0 [name=mi_contrasena]', 'mala');
    clic(a, '#rd-f-enp3s0 button[type=submit]');
    await hasta(() => /contraseña actual no es correcta/.test(texto(a, '#rd-f-enp3s0 .error')), 'contraseña mala: 403 tal cual');
    escribir(a, '#rd-f-enp3s0 [name=mi_contrasena]', 'prueba1234');
    clic(a, '#rd-f-enp3s0 button[type=submit]');
    await hasta(() => a.document.querySelector('.flotante.rd-cuenta'), 'aparece la cuenta atrás');
    ok(/192\.168\.0\.60/.test(texto(a, '.rd-cuenta')) && /Sigues conectado/.test(texto(a, '.rd-cuenta')), 'dice la IP nueva y «¿Sigues conectado?»');
    const irA = a.document.querySelector('.rd-cuenta [data-rd-cu=ir]');
    ok(irA && /\/#\/red\/confirmar\/[0-9a-f]{48}$/.test(irA.href), 'enlace a la nueva dirección con el token');
    ok(a.document.activeElement === irA, 'el foco va al botón de la cuenta atrás');
    const n0 = Number(texto(a, '.rd-cuenta .cuenta'));
    await espera(1300);
    ok(Number(texto(a, '.rd-cuenta .cuenta')) < n0, 'el contador baja');
    // La dirección nueva: otra ventana sin sesión.
    const nueva = new URL(irA.href);
    const c = await abrir(nueva.origin, nueva.hash);
    await hasta(() => /Cambio de red confirmado/.test(texto(c, 'h2')), 'la página nueva confirma sin sesión');
    ok(/127\.0\.0\.1/.test(texto(c, '.rd-conf-txt')), 'dice la dirección nueva');
    c.close(); a.close();

    a = await nuevaAdmin(B);
    ok(!a.document.querySelector('.rd-cuenta'), 'tras confirmar no queda nada pendiente');
    ok(/192\.168\.0\.60\/24/.test(texto(a, '[data-if=enp3s0]')) && /IP fija/.test(texto(a, '[data-if=enp3s0]')), 'enp3s0 queda con la IP fija');
    const c2 = await abrir(B, '#/red/confirmar/' + 'ab'.repeat(24));
    await hasta(() => /No se pudo confirmar/.test(texto(c2, 'h2')) && /volvió a su dirección anterior/.test(texto(c2, '.rd-conf-txt')), 'token caducado: «No se pudo confirmar»');
    c2.close();

    console.log('Deshacer y DHCP');
    await cambiarIp(a, 'enp3s0', { modo: 'dhcp', mi_contrasena: 'prueba1234' });
    await hasta(() => a.document.querySelector('.rd-cuenta [data-rd-cu=mantener]'), 'DHCP: cuenta atrás con «Mantener»');
    ok(/la da tu router/.test(texto(a, '.rd-cuenta')) && /http:\/\/[a-z0-9-]+:8797\)/.test(texto(a, '.rd-cuenta')), 'DHCP: dice que la dirección la da el router y el nombre del equipo');
    clic(a, '.rd-cuenta [data-rd-cu=deshacer]');
    await hasta(() => !a.document.querySelector('.rd-cuenta') && /Cambio deshecho/.test(avisoTxt(a)), 'Deshacer cierra la cuenta atrás');
    await hasta(() => /192\.168\.0\.60\/24/.test(texto(a, '[data-if=enp3s0]')), 'sigue la IP de antes');
    await cambiarIp(a, 'enp3s0', { modo: 'dhcp', mi_contrasena: 'prueba1234' });
    await hasta(() => a.document.querySelector('.rd-cuenta'), 'DHCP otra vez');
    await hasta(() => !a.document.querySelector('.rd-cuenta') && /confirmado/.test(avisoTxt(a)), 'con DHCP confirma el núcleo y la cuenta atrás se cierra', 6000);
    await hasta(() => /192\.168\.0\.77\/24/.test(texto(a, '[data-if=enp3s0]')) && /DHCP/.test(texto(a, '[data-if=enp3s0]')), 'enp3s0 con la IP del router');

    console.log('Cambio pendiente al volver y caducidad');
    await cambiarIp(a, 'enp3s0', { modo: 'fija', direccion: '192.168.0.61/24', puerta_enlace: '192.168.0.1', mi_contrasena: 'prueba1234' });
    await hasta(() => a.document.querySelector('.rd-cuenta'), 'cuenta atrás de un cambio sin confirmar');
    const b = await nuevaAdmin(B);
    await hasta(() => /esperando confirmación/.test(texto(b, '.rd-cuenta')), 'otra pestaña ve el cambio pendiente');
    ok(!b.document.querySelector('.rd-cuenta [data-rd-cu=mantener]') && b.document.querySelector('.rd-cuenta [data-rd-cu=deshacer]'), 'sin el token solo se puede deshacer');
    b.close();
    await hasta(() => /Se acabó el tiempo/.test(texto(a, '.rd-cuenta')), 'al llegar a 0: «Se acabó el tiempo»', 9000);
    await hasta(() => !a.document.querySelector('.rd-cuenta') && /192\.168\.0\.77\/24/.test(texto(a, '[data-if=enp3s0]')), 'vuelve sola la configuración anterior', 8000);
    ok(await red(B) === 400, 'confirmar con un token mal formado: 400');
    a.close();
  } catch (e) {
    fallos++; console.error(e);
  } finally { p.kill(); }

  const p2 = await arrancarFalsa(8798, ['--listo', '--red-nm', '--red-sin-ayudante']);
  try {
    console.log('NetworkManager y sin ayudante');
    const a = await nuevaAdmin('http://localhost:8798');
    ok(/puede que falten|pueden faltar/.test(texto(a, '.rd-puertos .dc-nota')), 'aviso de puertos incompletos sin ayudante');
    await cambiarIp(a, 'enp3s0', { modo: 'dhcp', mi_contrasena: 'prueba1234' });
    await hasta(() => /NetworkManager/.test(texto(a, '#rd-f-enp3s0 .error')), 'con NetworkManager: el 400 tal cual');
    ok(!a.document.querySelector('.rd-cuenta'), 'y no hay cuenta atrás');
    a.close();
  } catch (e) {
    fallos++; console.error(e);
  } finally { p2.kill(); }
  console.log(`\n${pasos - fallos} de ${pasos} comprobaciones bien`);
  process.exit(fallos ? 1 : 0);
})();
