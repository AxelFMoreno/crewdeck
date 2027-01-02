/* Prueba de la interfaz web con jsdom contra la API falsa (sin navegador).
   Recorre: primer arranque (código malo y bueno), Inicio con /api/sistema, menú plegable,
   temas en Ajustes, buscador, cerrar sesión, inicio de sesión con TOTP, Agentes y sus límites, reglas y carpetas,
   Memoria (pendientes, árbol, Markdown, edición, historial), Repositorios (alta, subir, traer, token, agentes, borrar)
   Chat (salas, crear, editar, borrar, enviar, @, anteriores), Docker (con la terminal) y Respaldo (descargar, git, restaurar).
   jsdom no es dependencia del proyecto: instálalo fuera del repo y apunta NODE_PATH ahí.
     mkdir -p ~/pruebas-dom && (cd ~/pruebas-dom && npm i jsdom@24)
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-web-dom.cjs */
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

const falsas = [];
process.on('exit', () => falsas.forEach((p) => p.kill()));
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
    const p = spawn(process.execPath, [path.join(RAIZ, 'pruebas/api-falsa.js'), '--puerto', String(puerto), ...extra], { env: { ...process.env, CODIGO: 'ABC123' } });
    falsas.push(p);
    p.stdout.on('data', (d) => { if (String(d).includes('http://localhost')) res(p); });
    p.on('error', rej);
    setTimeout(() => rej(new Error('la API falsa no arrancó')), 5000);
  });
}

async function abrir(base) {
  const html = fs.readFileSync(path.join(RAIZ, 'web/index.html'), 'utf8').replace(/<script src="app\.js[^"]*"><\/script>/, '');
  const dom = new JSDOM(html, { url: base + '/', runScripts: 'outside-only', pretendToBeVisual: true });
  const w = dom.window;
  let galleta = '';
  // fetch de Node con una galleta compartida (jsdom no trae fetch).
  w.fetch = async (url, op = {}) => {
    const h = { ...(op.headers || {}) };
    if (galleta) h.Cookie = galleta;
    const r = await fetch(new URL(url, base), { ...op, headers: h });
    const sc = r.headers.get('set-cookie');
    if (sc) { const m = /crewdeck_sesion=([^;]*)/.exec(sc); galleta = m && m[1] ? 'crewdeck_sesion=' + m[1] : ''; }
    return r;
  };
  // El WebSocket de jsdom usa su propio tarro de galletas: esto le pasa la sesión.
  w.__ponGalleta = () => { if (galleta) dom.cookieJar.setCookieSync(galleta + '; Path=/', base); };
  w.eval(fs.readFileSync(path.join(RAIZ, 'web/app.js'), 'utf8'));
  return w;
}
const escribir = (w, sel, v) => { const e = w.document.querySelector(sel); e.value = v; e.dispatchEvent(new w.Event('input', { bubbles: true })); };
const clic = (w, sel) => w.document.querySelector(sel).click();
const texto = (w, sel) => (w.document.querySelector(sel) || {}).textContent || '';

// Secciones con su propia API falsa: no dependen de las demás y van a la vez que el resto.
let darPaquete;
const paqueteListo = new Promise((r) => { darPaquete = r; });   // lo descarga la sección «Respaldo»
async function aparte() {
  console.log('Equipos sin SSH en el servidor');
  const p6 = await arrancarFalsa(8778, ['--sin-ssh']);
  try {
    const w6 = await abrir('http://localhost:8778');
    const d6 = () => w6.document;
    await hasta(() => d6().querySelector('#a-codigo'), 'sin SSH: paso 1');
    escribir(w6, '#a-codigo', 'ABC123'); clic(w6, '#asis button[type=submit]');
    await hasta(() => d6().querySelector('#a-usuario'), 'sin SSH: paso 2');
    escribir(w6, '#a-usuario', 'Ana.Admin'); escribir(w6, '#a-contrasena', 'frase larga'); escribir(w6, '#a-repetir', 'frase larga');
    clic(w6, '#asis button[type=submit]');
    await hasta(() => d6().querySelector('input[name=modo]'), 'sin SSH: paso 3');
    clic(w6, '#asis button[type=submit]');
    await hasta(() => d6().querySelector('#asis-eq [data-inst=ssh] button') && !/sudo/.test(texto(w6, '#asis-eq')) && !d6().querySelector('#asis-eq form'), 'sin SSH: ofrece instalar el servidor SSH', 4000);
    clic(w6, '#asis-eq-otra');
    await hasta(() => d6().querySelector('#asis-eq [data-inst=ssh]'), 'sin SSH: «comprobar otra vez»', 4000);
    clic(w6, '#asis-saltar');
    await hasta(() => /Todo listo/.test(texto(w6, 'h2')), 'sin SSH: se puede saltar');
    w6.close();
    const p7 = await arrancarFalsa(8779, []);
    try {
      const w7 = await abrir('http://localhost:8779');
      const d7 = () => w7.document;
      await hasta(() => d7().querySelector('#a-codigo'), 'solo agentes: paso 1');
      escribir(w7, '#a-codigo', 'ABC123'); clic(w7, '#asis button[type=submit]');
      await hasta(() => d7().querySelector('#a-usuario'), 'solo agentes: paso 2');
      escribir(w7, '#a-usuario', 'Ana.Admin'); escribir(w7, '#a-contrasena', 'frase larga'); escribir(w7, '#a-repetir', 'frase larga');
      clic(w7, '#asis button[type=submit]');
      await hasta(() => d7().querySelector('input[name=modo]'), 'solo agentes: paso 3');
      d7().querySelector('input[name=modo][value=agentes]').checked = true;
      clic(w7, '#asis button[type=submit]');
      await hasta(() => /Todo listo/.test(texto(w7, 'h2')), 'solo agentes: se salta la terminal del servidor', 4000);
      w7.close();
    } finally { p7.kill(); }
  } finally { p6.kill(); }

  console.log('Discos sin el ayudante del sistema');
  const p5 = await arrancarFalsa(8777, ['--listo', '--sin-ayudante']);
  try {
    const w5 = await abrir('http://localhost:8777');
    await hasta(() => w5.document.querySelector('#l-usuario'), 'sin ayudante: inicio de sesión');
    escribir(w5, '#l-usuario', 'admin'); escribir(w5, '#l-contrasena', 'prueba1234'); clic(w5, '#login button[type=submit]');
    await hasta(() => !w5.document.querySelector('#l-usuario') && w5.document.querySelector('#titulo'), 'sin ayudante: dentro', 6000);
    w5.location.hash = '#/discos';
    await hasta(() => w5.document.querySelectorAll('.dc-disco').length === 7, 'sin ayudante: lista de discos', 6000);
    ok(/Falta el ayudante del sistema: reinstala Crewdeck/.test(texto(w5, '.dc-nota')) && !/llegan pronto/.test(texto(w5, '#dc')), 'sin ayudante: nota «reinstala Crewdeck»');
    ok(!w5.document.querySelector('#dc button'), 'sin ayudante: sin botones de acciones');
    w5.location.hash = '#/compartir';
    await hasta(() => /ayudante del sistema no está funcionando/.test(texto(w5, '#sm')), 'sin ayudante: SMB lo explica', 6000);
    ok(!w5.document.querySelector('#sm [data-sm=nueva]') && !w5.document.querySelector('#sm [data-sm=nuevo-u]') && !w5.document.querySelector('#sm [data-sm-quitar]'), 'sin ayudante: SMB sin botones para cambiar');
    w5.close();
  } finally { p5.kill(); }

  const paquete = await paqueteListo;
  console.log('Restaurar en el primer arranque');
  const p3 = await arrancarFalsa(8775, []);
  const p4 = await arrancarFalsa(8776, []);
  try {
    let w3 = await abrir('http://localhost:8775');
    const d3 = () => w3.document;
    if (typeof w3.File.prototype.text !== 'function') w3.Blob.prototype.text = function () { return new Promise((r) => { const fr = new w3.FileReader(); fr.onload = () => r(fr.result); fr.readAsText(this); }); };
    const ponArchivo3 = (datos) => Object.defineProperty(d3().querySelector('#f-rs-archivo [name=archivo]'), 'files', { value: [new w3.File([datos], 'respaldo.crewdeck')], configurable: true });
    await hasta(() => d3().querySelector('#a-codigo'), 'restaurar: paso 1');
    escribir(w3, '#a-codigo', 'MAL999'); clic(w3, '#asis button[type=submit]');
    await hasta(() => d3().querySelector('[data-restaurar]') && /otro Crewdeck/.test(texto(w3, '.rs-otro')), 'restaurar: «¿Vienes de otro Crewdeck?» antes de crear la cuenta');
    clic(w3, '[data-restaurar]');
    await hasta(() => d3().querySelector('#f-rs-archivo') && d3().querySelector('#rs-tab-git'), 'restaurar: dos caminos (archivo y git)');
    clic(w3, '#f-rs-archivo button[type=submit]');
    await hasta(() => /Elige el archivo/.test(texto(w3, '#f-rs-archivo .error')), 'restaurar: pide el archivo');
    ponArchivo3(paquete); escribir(w3, '#f-rs-archivo [name=contrasena]', 'frase del respaldo');
    clic(w3, '#f-rs-archivo button[type=submit]');
    await hasta(() => d3().querySelector('#a-codigo') && /no coincide/.test(texto(w3, '.error')), 'restaurar: código malo vuelve al paso 1', 6000);
    escribir(w3, '#a-codigo', 'abc123'); clic(w3, '#asis button[type=submit]');
    await hasta(() => d3().querySelector('[data-restaurar]'), 'restaurar: paso 2 otra vez');
    clic(w3, '[data-restaurar]');
    await hasta(() => d3().querySelector('#f-rs-archivo'), 'restaurar: formulario del archivo');
    ponArchivo3('esto no es un respaldo'); escribir(w3, '#f-rs-archivo [name=contrasena]', 'frase del respaldo');
    clic(w3, '#f-rs-archivo button[type=submit]');
    await hasta(() => texto(w3, '#f-rs-archivo .error').length > 5, 'restaurar: un archivo que no es respaldo da error', 6000);
    ponArchivo3(paquete); escribir(w3, '#f-rs-archivo [name=contrasena]', 'otra contraseña');
    clic(w3, '#f-rs-archivo button[type=submit]');
    await hasta(() => /no es la de este respaldo/.test(texto(w3, '#f-rs-archivo .error')), 'restaurar: contraseña equivocada', 6000);
    ok(d3().querySelector('#f-rs-archivo .rs-subida').hidden, 'restaurar: esconde la barra tras el error');
    escribir(w3, '#f-rs-archivo [name=contrasena]', 'frase del respaldo');
    clic(w3, '#f-rs-archivo button[type=submit]');
    await hasta(() => /Subiendo|Restaurando|Descifrando/.test(texto(w3, '#f-rs-archivo')), 'restaurar: barra de subida y «Restaurando…»');
    await hasta(() => /Respaldo restaurado/.test(texto(w3, '#asis-rs h3')), 'restaurar: listo', 6000);
    ok(/cuenta de siempre/.test(texto(w3, '#asis-rs')) && /admin/.test(texto(w3, '#asis-rs b')), 'restaurar: «Inicia sesión con tu cuenta de siempre» con las cuentas');
    ok(d3().querySelector('#asis-rs-atras').hidden, 'restaurar: ya no ofrece volver atrás');
    clic(w3, '[data-rs="entrar"]');
    await hasta(() => d3().querySelector('#l-usuario') && d3().querySelector('#l-usuario').value === 'admin', 'restaurar: inicio de sesión con el usuario puesto');
    escribir(w3, '#l-contrasena', 'una frase nueva'); clic(w3, '#login button[type=submit]'); // la cambió la prueba de «Contraseña»
    await espera(400);
    if (d3().querySelector('#l-totp')) { escribir(w3, '#l-totp', '123456'); clic(w3, '#login button[type=submit]'); }
    await hasta(() => d3().querySelector('#rs-prog'), 'restaurar: tras entrar, la tarjeta de progreso', 6000);
    await hasta(() => /Restauración terminada/.test(texto(w3, '#rs-prog')) && d3().querySelectorAll('#rs-prog .rs-avisos li').length === 2, 'restaurar: termina y enseña los avisos', 8000);
    clic(w3, '#rs-prog [data-rs="entendido"]');
    ok(!d3().querySelector('#rs-prog') && !w3.sessionStorage.getItem('crewdeck-restaurando'), 'restaurar: «Entendido» la quita');
    w3.close();

    w3 = await abrir('http://localhost:8776');
    await hasta(() => d3().querySelector('#a-codigo'), 'restaurar git: paso 1');
    escribir(w3, '#a-codigo', 'ABC123'); clic(w3, '#asis button[type=submit]');
    await hasta(() => d3().querySelector('[data-restaurar]'), 'restaurar git: paso 2');
    clic(w3, '[data-restaurar]');
    await hasta(() => d3().querySelector('#rs-tab-git'), 'restaurar git: pestañas');
    clic(w3, '#rs-tab-git');
    await hasta(() => d3().querySelector('#f-rs-desde-git'), 'restaurar git: formulario');
    const fg = (k, v) => escribir(w3, `#f-rs-desde-git [name=${k}]`, v);
    fg('url', 'https://forgejo.ejemplo/lucas/respaldo'); fg('usuario_git', 'lucas'); fg('token', 'malo'); fg('usuario', 'lucas');
    fg('contrasena', 'contraseña nueva'); fg('repetir', 'contraseña distinta');
    clic(w3, '#f-rs-desde-git button[type=submit]');
    await hasta(() => /no coinciden/.test(texto(w3, '#f-rs-desde-git .error')), 'restaurar git: contraseñas iguales');
    fg('repetir', 'contraseña nueva');
    clic(w3, '#f-rs-desde-git button[type=submit]');
    await hasta(() => /Authentication failed/.test(texto(w3, '#f-rs-desde-git .error')), 'restaurar git: token malo (502)', 6000);
    fg('token', 'bueno-1234'); fg('usuario', 'pepe');
    clic(w3, '#f-rs-desde-git button[type=submit]');
    await hasta(() => /lucas, invitado/.test(texto(w3, '#f-rs-desde-git .error')), 'restaurar git: administrador que no existe lista las cuentas', 6000);
    fg('usuario', 'lucas');
    clic(w3, '#f-rs-desde-git button[type=submit]');
    await hasta(() => /Respaldo restaurado/.test(texto(w3, '#asis-rs h3')) && /contraseña nueva/.test(texto(w3, '#asis-rs')), 'restaurar git: listo, entra con la contraseña nueva', 6000);
    w3.close();
  } finally { p3.kill(); p4.kill(); }
}

(async () => {
  const p1 = await arrancarFalsa(8773, []);
  const p2 = await arrancarFalsa(8774, ['--listo', '--totp']);
  try {
    const otras = aparte(); otras.catch(() => {});
    console.log('Primer arranque');
    let w = await abrir('http://localhost:8773');
    const d = () => w.document;
    await hasta(() => /Código de primer arranque/.test(texto(w, 'h2')), 'muestra el paso 1 (código)');
    clic(w, '#asis button[type=submit]');
    await hasta(() => /Escribe el código/.test(texto(w, '.error')), 'pide el código si está vacío');
    escribir(w, '#a-codigo', 'MALO'); clic(w, '#asis button[type=submit]');
    await hasta(() => d().querySelector('#a-usuario'), 'pasa al paso 2 (idioma y cuenta)');
    escribir(w, '#a-usuario', 'lucas'); escribir(w, '#a-contrasena', 'frase larga'); escribir(w, '#a-repetir', 'otra cosa');
    clic(w, '#asis button[type=submit]');
    await hasta(() => /no coinciden/.test(texto(w, '.error')), 'avisa si las contraseñas no coinciden');
    escribir(w, '#a-contrasena', 'frase larga'); escribir(w, '#a-repetir', 'frase larga');
    clic(w, '#asis button[type=submit]');
    await hasta(() => /Qué quieres usar/.test(texto(w, 'h2')), 'pasa al paso 3 (¿Qué quieres usar?)');
    ok(d().querySelector('input[name=modo][value=ambos]').checked, '«Las dos cosas» viene marcada');
    clic(w, '[data-atras]');
    await hasta(() => d().querySelector('#a-usuario') && d().querySelector('#a-usuario').value === 'lucas', 'Atrás conserva lo escrito');
    clic(w, '#asis button[type=submit]');
    await hasta(() => /Qué quieres usar/.test(texto(w, 'h2')), 'vuelve al paso 3');
    d().querySelector('input[name=modo][value=servidor]').checked = true;
    clic(w, '#asis button[type=submit]');
    await hasta(() => d().querySelector('#a-codigo') && /no coincide/.test(texto(w, '.error')), 'código malo: vuelve al paso 1 con el error de la API');
    escribir(w, '#a-codigo', 'abc123'); clic(w, '#asis button[type=submit]');
    await hasta(() => d().querySelector('#a-usuario'), 'paso 2 otra vez');
    clic(w, '#asis button[type=submit]');
    await hasta(() => d().querySelector('input[name=modo][value=servidor]') && d().querySelector('input[name=modo][value=servidor]').checked, 'el modo elegido se conserva');
    clic(w, '#asis button[type=submit]');
    await hasta(() => /Terminal del servidor/.test(texto(w, 'h2')) && /Paso 4 de 5/.test(texto(w, '.paso-num')), 'paso 4: «Terminal del servidor» (opcional)');
    ok(/no guarda la contraseña/.test(texto(w, '#asis .desc')) && /Ajustes → Equipos/.test(texto(w, '#asis')), 'paso 4: explica la llave y que se puede hacer después');
    await hasta(() => d().querySelector('#asis-eq form [name=usuario]') && d().querySelector('#asis-eq [name=usuario]').value === 'lucas', 'paso 4: formulario con el usuario de Linux sugerido');
    ok(!d().querySelector('#asis-eq [name=nombre]') && !d().querySelector('#asis-eq [name=host]'), 'paso 4: para este servidor solo pide usuario y contraseña');
    escribir(w, '#asis-eq [name=contrasena]', 'mala'); clic(w, '#asis-eq [type=submit]');
    await hasta(() => /Usuario o contraseña incorrectos/.test(texto(w, '#asis-eq .error')), 'paso 4: contraseña mala → error del núcleo', 4000);
    ok(d().querySelector('#asis-eq [name=contrasena]').value === '', 'paso 4: la contraseña no se queda en el campo');
    clic(w, '#asis-eq [type=submit]');
    await hasta(() => /Escribe la contraseña/.test(texto(w, '#asis-eq .error')) && /authorized_keys/.test(texto(w, '#asis-eq .eq-llave')), 'paso 4: sin contraseña ofrece la llave para añadirla a mano');
    clic(w, '#asis-eq [data-eq-f=sin]');
    await hasta(() => /rechazó la llave/.test(texto(w, '#asis-eq .error')), 'paso 4: sin la llave añadida, el núcleo lo rechaza', 4000);
    clic(w, '#asis-saltar');
    await hasta(() => /Todo listo, lucas/.test(texto(w, 'h2')) && /Paso 5 de 5/.test(texto(w, '.paso-num')), 'paso 5: «Todo listo» tras saltar la terminal');
    clic(w, '#asis button[type=submit]');

    console.log('Marco e Inicio');
    await hasta(() => /, lucas$/.test(texto(w, '#titulo')), 'entra al Inicio con saludo');
    await hasta(() => /nvme0n1/.test(texto(w, '#tarjetas-sistema')) && /enp1s0/.test(texto(w, '#tarjetas-sistema')), 'tarjetas con discos y red de /api/sistema');
    await hasta(() => /Aún no hay apps/.test(texto(w, '#contenido')) && /0 instaladas/.test(texto(w, '#ini-apps-n')), 'tarjeta vacía «Aún no hay apps» (de la lista real de la tienda)');
    ok(d().querySelector('.barra i.ma') && d().querySelector('.barra i.av'), 'disco casi lleno en rojo y otro en ámbar');
    ok(/sin montar/.test(texto(w, '#tarjetas-sistema')), 'disco sin montar sin barra');
    ok(d().querySelector('a.nav[href="#/inicio"]').getAttribute('aria-current') === 'page', 'Inicio marcado en el menú');
    ok(d().querySelectorAll('.lado ul').length === 3 && d().querySelectorAll('.abajo a').length === 3 && d().querySelector('#btn-mas'), 'menú con 3 grupos y barra inferior (Inicio, Chat, Archivos, Más)');

    clic(w, '#plegar');
    ok(d().querySelector('#app').classList.contains('plegado') && d().querySelector('#plegar').getAttribute('aria-expanded') === 'false', 'el menú se pliega');
    await espera(200);
    let yo = await (await w.fetch('/api/yo')).json();
    ok(yo.menu_plegado === true, 'plegado guardado con PATCH /api/yo');

    w.location.hash = '#/vms';
    await hasta(() => w.document.querySelector('#contenido [data-inst=vms]'), 'Máquinas virtuales dice cómo instalar el motor');
    w.location.hash = '#/no-existe';
    await hasta(() => w.location.hash === '#/inicio', 'ruta desconocida vuelve a Inicio');

    w.location.hash = '#/ajustes';
    await hasta(() => d().querySelector('[data-tema-op=bosque]'), 'Ajustes con selector de temas');
    {
      // Pestañas de Ajustes: Cuenta primero; las demás secciones quedan ocultas hasta elegir su pestaña.
      const sec = (id) => d().querySelector(`section[aria-labelledby="${id}"]`);
      const tabs = [...d().querySelectorAll('.aj-pest [data-aj-pest]')].map((b) => b.dataset.ajPest);
      ok(tabs.join() === 'cuenta,seguridad,conexiones,herramientas,sistema', 'Ajustes: pestañas Cuenta, Seguridad, Conexiones, Herramientas y Sistema');
      clic(w, '[data-aj-pest=seguridad]');
      const sc = d().querySelector('section[aria-labelledby="aj-cert"]');
      ok(sc && !sc.hidden && sc.querySelector('a[href="/api/certificado"][download]') && /Windows/.test(sc.textContent) && /iPhone/.test(sc.textContent), 'Ajustes → Seguridad: descargar el certificado HTTPS con los pasos por sistema');
      clic(w, '[data-aj-pest=cuenta]');
      ok(d().querySelector('#aj-t-cuenta').getAttribute('aria-selected') === 'true' && !sec('aj-apariencia').hidden && sec('aj-telegram').hidden && sec('aj-usuarios').hidden, 'Ajustes: Cuenta abierta y lo demás oculto');
      clic(w, '[data-aj-pest=conexiones]');
      ok(!sec('aj-telegram').hidden && sec('aj-apariencia').hidden && d().querySelector('#aj-panel').getAttribute('aria-labelledby') === 'aj-t-conexiones', 'Ajustes: Conexiones enseña Telegram');
      d().querySelector('.aj-pest').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
      ok(!sec('aj-complementos').hidden && d().activeElement === d().querySelector('#aj-t-herramientas'), 'Ajustes: flecha derecha pasa a Herramientas');
      d().querySelector('.aj-pest').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'End', bubbles: true }));
      ok(!sec('aj-usuarios').hidden && !sec('aj-act').hidden, 'Ajustes: Fin va a Sistema (usuarios y actualizaciones)');
      clic(w, '[data-aj-pest=cuenta]');
    }
    clic(w, '[data-tema-op=bosque]');
    ok(d().documentElement.dataset.tema === 'bosque', 'aplica el tema bosque');
    await espera(200);
    yo = await (await w.fetch('/api/yo')).json();
    ok(yo.tema === 'bosque', 'tema guardado con PATCH /api/yo');
    clic(w, '[data-tema-op=automatico]');
    ok(['claro', 'terracota'].includes(d().documentElement.dataset.tema), 'automático se resuelve a claro u oscuro');

    escribir(w, '#buscar', 'disc');
    ok(/Discos/.test(texto(w, '#resultados')) && !d().querySelector('#resultados').hidden, 'el buscador encuentra «Discos»');
    d().querySelector('#buscar').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    await hasta(() => w.location.hash === '#/discos', 'Enter lleva a #/discos');

    clic(w, '#btn-yo');
    ok(d().querySelector('.flota-yo [data-salir]'), 'menú de usuario con «Cerrar sesión»');
    d().dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    ok(!d().querySelector('.flota') && d().activeElement === d().querySelector('#btn-yo'), 'Escape cierra el menú y devuelve el foco');
    clic(w, '#btn-yo'); clic(w, '.flota-yo [data-salir]');
    await hasta(() => /Inicia sesión/.test(texto(w, 'h2')), 'cerrar sesión lleva al inicio de sesión');
    const r = await w.fetch('/api/yo');
    ok(r.status === 401, 'la sesión quedó cerrada en el servidor');

    console.log('Inicio de sesión con segundo factor');
    w.close();
    w = await abrir('http://localhost:8774');
    await hasta(() => /Inicia sesión/.test(texto(w, 'h2')), 'cuenta lista: muestra el inicio de sesión');
    escribir(w, '#l-usuario', 'admin'); escribir(w, '#l-contrasena', 'mala'); clic(w, '#login button[type=submit]');
    await hasta(() => /incorrectos/.test(texto(w, '.error')), 'contraseña mala: error de la API');
    escribir(w, '#l-contrasena', 'prueba1234'); clic(w, '#login button[type=submit]');
    await hasta(() => d().querySelector('#l-totp'), 'pide el código TOTP');
    ok(d().querySelector('#l-contrasena').value === 'prueba1234', 'conserva la contraseña al pedir el TOTP');
    escribir(w, '#l-totp', '000000'); clic(w, '#login button[type=submit]');
    await hasta(() => /no es válido/.test(texto(w, '.error')) && d().querySelector('#l-totp'), 'TOTP malo: error y sigue el campo');
    escribir(w, '#l-totp', '123 456'); clic(w, '#login button[type=submit]');
    await hasta(() => /, admin$/.test(texto(w, '#titulo')), 'TOTP bueno: entra al Inicio');

    console.log('Ajustes › Cuenta y seguridad');
    w.location.hash = '#/ajustes';
    await hasta(() => d().querySelectorAll('#lista-sesiones .sesion').length === 3, 'lista las 3 sesiones abiertas');
    ok(/Esta sesión/.test(texto(w, '#lista-sesiones .sesion.actual')) && !d().querySelector('.sesion.actual [data-cerrar-sesion]'), '«Esta sesión» sin botón de cerrar');
    ok(/Samsung Internet en Android/.test(texto(w, '#lista-sesiones')) && /Firefox en Windows/.test(texto(w, '#lista-sesiones')), 'navegador y sistema legibles');
    ok(/hace 2 horas/.test(texto(w, '#lista-sesiones')) && /hace 4 días/.test(texto(w, '#lista-sesiones')), '«último uso hace…»');
    ok(/Activa/.test(texto(w, '#totp-chip')), 'dos pasos: aparece activa');
    clic(w, '[data-cerrar-sesion]');
    await hasta(() => d().querySelectorAll('#lista-sesiones .sesion').length === 2, 'cerrar una sesión la quita de la lista');

    clic(w, '[data-totp=quitar]');
    escribir(w, '#totp-cuerpo [name=contrasena]', 'prueba1234'); escribir(w, '#totp-quitar', '111111');
    clic(w, '#totp-cuerpo button[type=submit]');
    await hasta(() => /no es válido/.test(texto(w, '#totp-cuerpo .error')), 'desactivar con código malo: error');
    escribir(w, '#totp-quitar', '123 456'); clic(w, '#totp-cuerpo button[type=submit]');
    await hasta(() => /Desactivada/.test(texto(w, '#totp-chip')), 'desactivar con contraseña y código');

    clic(w, '[data-totp=activar]');
    escribir(w, '#totp-cuerpo [name=contrasena]', 'mala'); clic(w, '#totp-cuerpo button[type=submit]');
    await hasta(() => /no es correcta/.test(texto(w, '#totp-cuerpo .error')), 'activar con contraseña mala: error');
    escribir(w, '#totp-cuerpo [name=contrasena]', 'prueba1234'); clic(w, '#totp-cuerpo button[type=submit]');
    await hasta(() => d().querySelector('.totp-qr img'), 'muestra el QR');
    const sec = texto(w, '.secreto code');
    ok(/^([A-Z2-7]{4} )+[A-Z2-7]{1,4}$/.test(sec), 'clave en grupos de 4 (' + sec.slice(0, 14) + '…)');
    ok(d().querySelector('.totp-qr img').getAttribute('src').startsWith('data:image/svg+xml'), 'el QR va como imagen (no se inserta el SVG en la página)');
    escribir(w, '#totp-activar', '000000'); clic(w, '#totp-cuerpo button[type=submit]');
    await hasta(() => /no coincide/.test(texto(w, '#totp-cuerpo .error')) && d().querySelector('.totp-qr'), 'primer código malo: error y sigue el QR');
    escribir(w, '#totp-activar', '123456'); clic(w, '#totp-cuerpo button[type=submit]');
    await hasta(() => /Activa/.test(texto(w, '#totp-chip')), 'activar con el primer código');

    const fc = d().querySelector('#f-contrasena');
    escribir(w, '#f-contrasena [name=actual]', 'prueba1234'); escribir(w, '#f-contrasena [name=nueva]', 'corta'); escribir(w, '#f-contrasena [name=repetir]', 'corta');
    clic(w, '#f-contrasena button[type=submit]');
    ok(/10 caracteres/.test(texto(w, '#f-contrasena .error')), 'contraseña nueva corta: error sin llamar a la API');
    escribir(w, '#f-contrasena [name=actual]', 'equivocada'); escribir(w, '#f-contrasena [name=nueva]', 'una frase nueva'); escribir(w, '#f-contrasena [name=repetir]', 'una frase nueva');
    clic(w, '#f-contrasena button[type=submit]');
    await hasta(() => /no es correcta/.test(texto(w, '#f-contrasena .error')), 'contraseña actual mala: error de la API');
    escribir(w, '#f-contrasena [name=actual]', 'prueba1234'); clic(w, '#f-contrasena button[type=submit]');
    await hasta(() => /Se cerró 1 sesión/.test(texto(w, '#aviso')), 'al cambiarla avisa cuántas sesiones se cerraron');
    ok(fc.querySelector('[name=nueva]').value === '', 'el formulario se vacía');
    await hasta(() => d().querySelectorAll('#lista-sesiones .sesion').length === 1 && d().querySelector('#cerrar-otras').hidden, 'solo queda esta sesión y se oculta «Cerrar las demás»');


    console.log('Agentes');
    const tarjeta = (n) => [...d().querySelectorAll('#ag-lista article.ag')].find((t) => t.querySelector('h3').textContent === n);
    const enT = (n, sel) => { const t = tarjeta(n); return t && t.querySelector(sel); };
    w.location.hash = '#/agentes';
    await hasta(() => tarjeta('Eco 1') && tarjeta('Claude A'), 'lista las dos instancias de ejemplo');
    ok(/2 agentes · 2 funcionando/.test(texto(w, '#subtitulo')), 'subtítulo con el total y los que funcionan');
    ok(/Sin vincular/.test(tarjeta('Claude A').textContent) && enT('Claude A', '[data-acc=vincular]'), 'Claude A: «Sin vincular» y botón para vincular');
    ok(/hace 3 horas/.test(tarjeta('Eco 1').textContent) && !enT('Eco 1', '[data-acc=vincular]'), 'Eco 1: última respuesta «hace…» y sin botón de vincular');
    clic(w, '#ag-nuevo');
    await hasta(() => d().querySelectorAll('#ag-tipo option').length === 9, 'el formulario carga los nueve tipos');
    escribir(w, '#ag-form [name=nombre]', 'Mal/nombre'); clic(w, '#ag-form button[type=submit]');
    ok(/1 a 32 caracteres/.test(texto(w, '#ag-form .error')), 'nombre con «/»: error sin llamar a la API');
    escribir(w, '#ag-form [name=nombre]', 'Eco 1'); d().querySelector('#ag-tipo').value = 'eco'; clic(w, '#ag-form button[type=submit]');
    await hasta(() => /Ya hay un agente/.test(texto(w, '#ag-form .error')), 'nombre repetido: error de la API');
    escribir(w, '#ag-form [name=nombre]', 'Pixel eco'); clic(w, '#ag-form button[type=submit]');
    await hasta(() => tarjeta('Pixel eco') && /Preparando/.test(tarjeta('Pixel eco').textContent) && d().querySelector('#ag-form').hidden, 'crear: aparece «Preparando» y se cierra el formulario');
    await hasta(() => enT('Pixel eco', '.ag-consola') && /Step/.test(enT('Pixel eco', '.ag-consola').textContent), 'la consola muestra las líneas de la preparación', 6000);
    await hasta(() => /Funcionando/.test(tarjeta('Pixel eco').textContent) && !enT('Pixel eco', '.ag-consola'), 'tras unos 10 s queda funcionando', 16000);
    clic(w, 'article.ag:last-child [data-acc=probar]');
    escribir(w, 'article.ag:last-child textarea', 'hola desde jsdom'); clic(w, 'article.ag:last-child [data-enviar]');
    await hasta(() => /Eco: hola desde jsdom/.test(texto(w, 'article.ag:last-child .ag-resultado')) && /USD 0/.test(texto(w, 'article.ag:last-child .ag-meta')), 'probar: respuesta del eco con duración y coste');
    await hasta(() => /Preguntas1/.test(tarjeta('Pixel eco').querySelector('.ag-datos').textContent.replace(/\s/g, '')), 'el contador de preguntas sube a 1');
    clic(w, 'article.ag:nth-child(2) [data-acc=vincular]');
    const acc = 'article.ag:nth-child(2) [data-form=acceso]', codigo = () => d().querySelector(`${acc} [name=codigo]`);
    ok(enT('Claude A', 'input[name=token]').type === 'password' && !/terminal|setup-token|npm/.test(enT('Claude A', '.ag-panel').textContent), 'vincular: no pide abrir una terminal');
    clic(w, `${acc} button[type=submit]`);
    await hasta(() => codigo() && /^https:\/\/claude\.ai\/oauth/.test(d().querySelector(`${acc} a`).href) && /noopener/.test(d().querySelector(`${acc} a`).rel), 'vincular: enlace de Claude y campo del código');
    escribir(w, `${acc} [name=codigo]`, 'malo-malo'); clic(w, `${acc} button[type=submit]`);
    await hasta(() => !codigo() && /no aceptó ese código/.test(texto(w, `${acc} .error`)), 'código malo: lo dice y vuelve a empezar');
    clic(w, `${acc} button[type=submit]`); await hasta(() => codigo(), 'pide otro enlace');
    escribir(w, `${acc} [name=codigo]`, 'codigo-bueno#x'); clic(w, `${acc} button[type=submit]`);
    await hasta(() => /Cuenta vinculada/.test(tarjeta('Claude A').textContent) && !d().querySelector(acc), 'código bueno: cuenta vinculada');
    clic(w, 'article.ag:nth-child(2) [data-acc=desvincular]');
    await hasta(() => enT('Claude A', '[data-acc=vincular]'), 'desvinculada para probar el token');
    clic(w, 'article.ag:nth-child(2) [data-acc=vincular]');
    escribir(w, 'article.ag:nth-child(2) input[name=token]', 'esto no es un token'); clic(w, 'article.ag:nth-child(2) [data-form=vincular] button[type=submit]');
    await hasta(() => /no parece válido/.test(texto(w, 'article.ag:nth-child(2) [data-form=vincular] .error')), 'token malo: error de la API');
    escribir(w, 'article.ag:nth-child(2) input[name=token]', 'sk-ant-oat01-' + 'x'.repeat(40)); clic(w, 'article.ag:nth-child(2) [data-form=vincular] button[type=submit]');
    await hasta(() => /Cuenta vinculada/.test(tarjeta('Claude A').textContent) && !enT('Claude A', 'input[name=token]'), 'token bueno: «Cuenta vinculada» y el campo desaparece');
    ok(!JSON.stringify({ ...w.localStorage }).includes('sk-ant') && !d().body.innerHTML.includes('sk-ant-oat01'), 'el token no queda en localStorage ni en la página');
    clic(w, 'article.ag:nth-child(2) [data-acc=probar]');
    escribir(w, 'article.ag:nth-child(2) textarea', 'provoca un error'); clic(w, 'article.ag:nth-child(2) [data-enviar]');
    ok(enT('Claude A', '[data-enviar]').disabled, 'el botón Preguntar se deshabilita mientras responde');
    await hasta(() => enT('Claude A', '.ag-aviso') && /Invalid API key/.test(enT('Claude A', '.ag-aviso').textContent), 'respuesta con error:true se muestra como aviso', 7000);
    clic(w, 'article.ag:last-child [data-acc=apagar]');
    await hasta(() => /Apagado/.test(tarjeta('Pixel eco').textContent) && enT('Pixel eco', '[data-acc=encender]') && !enT('Pixel eco', '.ag-panel form'), 'apagar: estado «Apagado», botón Encender y se cierra el panel de pruebas');
    clic(w, 'article.ag:last-child [data-acc=encender]');
    await hasta(() => /Funcionando/.test(tarjeta('Pixel eco').textContent), 'encender de nuevo');
    clic(w, 'article.ag:last-child [data-acc=borrar]');
    ok(/volumen/.test(texto(w, 'article.ag:last-child .ag-confirmar')), 'la confirmación de borrar menciona el volumen');
    clic(w, 'article.ag:last-child [data-acc=confirmar-borrar]');
    await hasta(() => !tarjeta('Pixel eco') && d().querySelectorAll('#ag-lista article.ag').length === 2, 'borrar: desaparece la tarjeta');

    console.log('Límites, reglas y carpetas');
    const fichaDe = (n) => enT(n, '.ag-ficha');
    const enF = (n, sel) => { const f = fichaDe(n); return f && f.querySelector(sel); };
    const sel1 = 'article.ag:nth-child(1)';
    clic(w, `${sel1} [data-acc=ficha]`);
    ok(fichaDe('Eco 1') && [...fichaDe('Eco 1').querySelectorAll('[role=tab]')].map((b) => b.textContent).join(',') === 'Consumo,Reglas,Icono,Carpetas y repos,Máquinas virtuales,Docker,Internet', 'ficha con pestañas Consumo, Reglas, Icono, Carpetas y repos, Máquinas virtuales, Docker e Internet');
    {
      // Icono propio (25-dic): 20 dibujos y 8 colores; se guarda y se ve en la tarjeta.
      clic(w, `${sel1} [data-fp=icono]`);
      const fi = enF('Eco 1', 'form[data-form=icono]');
      ok(fi && fi.querySelectorAll('input[name=icono]').length === 21 && fi.querySelectorAll('input[name=color]').length === 8, 'icono: 20 propios más el del motor, y 8 colores');
      fi.querySelector('input[name=icono][value=buho]').checked = true;
      fi.querySelector('input[name=color][value=morado]').checked = true;
      fi.querySelector('input[name=color][value=morado]').dispatchEvent(new w.Event('change', { bubbles: true }));
      ok(fi.querySelector('.av-op .av-bg-morado'), 'icono: el color se ve en la rejilla al elegirlo');
      fi.querySelector('button[type=submit]').click();
      await hasta(() => tarjeta('Eco 1').querySelector('use[href="#av-buho"]'), 'icono: guardado, la tarjeta del agente usa el búho');
      clic(w, `${sel1} [data-acc=ficha]`);
      if (!fichaDe('Eco 1')) clic(w, `${sel1} [data-acc=ficha]`);
      clic(w, `${sel1} [data-fp=consumo]`);
    }
    await hasta(() => /Turnos en 5 horas\s*2\s*· sin tope/.test(enF('Eco 1', '.ag-usos').textContent), 'consumo: turnos en 5 h sin tope');
    escribir(w, `${sel1} [name=tope_5h]`, '0'); clic(w, `${sel1} form[data-form=topes] button[type=submit]`);
    ok(/enteros positivos/.test(texto(w, `${sel1} form[data-form=topes] .error`)), 'tope 0: error sin llamar a la API');
    escribir(w, `${sel1} [name=tope_5h]`, '2'); clic(w, `${sel1} form[data-form=topes] button[type=submit]`);
    await hasta(() => /En pausa/.test(tarjeta('Eco 1').textContent) && /vuelve (mañana |el .* )?a las \d\d:\d\d/.test(texto(w, `${sel1} .ag-tope`)), 'con el tope alcanzado: «En pausa», motivo y hora de vuelta');
    ok(enF('Eco 1', '.ag-usos .marca') && /de 2/.test(enF('Eco 1', '.ag-usos').textContent) && enF('Eco 1', '.ag-usos i.ma'), 'la barra muestra la marca del tope y se pone roja');
    clic(w, `${sel1} [data-acc=probar]`);
    ok(!fichaDe('Eco 1') && enT('Eco 1', 'form[data-form=probar]'), 'Probar cierra la ficha y abre su panel');
    escribir(w, `${sel1} textarea`, 'hola'); clic(w, `${sel1} [data-enviar]`);
    await hasta(() => /está en pausa/.test(texto(w, `${sel1} .ag-resultado`)) && /Vuelve/.test(texto(w, `${sel1} .ag-resultado`)), 'probar en pausa (429): motivo y hora');
    clic(w, `${sel1} [data-acc=ficha]`);
    d().querySelector(`${sel1} [name=al_tope][value=avisar]`).checked = true; clic(w, `${sel1} form[data-form=topes] button[type=submit]`);
    await hasta(() => /Pasó su tope/.test(tarjeta('Eco 1').textContent) && !/En pausa/.test(tarjeta('Eco 1').querySelector('.ag-res').textContent), 'solo avisar: «Pasó su tope» en vez de pausa');
    clic(w, `${sel1} [data-acc=probar]`);
    escribir(w, `${sel1} textarea`, 'hola'); clic(w, `${sel1} [data-enviar]`);
    await hasta(() => /Eco: hola/.test(texto(w, `${sel1} .ag-resultado`)) && /solo avisar/.test(texto(w, `${sel1} .ag-resultado .ag-aviso`)), 'probar con «avisar»: responde y muestra el aviso');
    clic(w, `${sel1} [data-acc=ficha]`);
    escribir(w, `${sel1} [name=tope_5h]`, ''); escribir(w, `${sel1} [name=tope_semana]`, '6');
    d().querySelector(`${sel1} [name=al_tope][value=pausar]`).checked = true; clic(w, `${sel1} form[data-form=topes] button[type=submit]`);
    await hasta(() => /Cerca del tope/.test(tarjeta('Eco 1').textContent) && /83 % de su tope de turnos en 7 días/.test(texto(w, `${sel1} .ag-tope`)), 'pasado el 80 %: «Cerca del tope» con el porcentaje');
    escribir(w, `${sel1} [name=tope_usd_mes]`, '0'); clic(w, `${sel1} form[data-form=topes] button[type=submit]`);
    ok(/0.01 y 100 000/.test(texto(w, `${sel1} form[data-form=topes] .error`)), 'gasto 0: error');
    clic(w, `${sel1} [data-fp=reglas]`);
    ok(!enF('Eco 1', '[data-fp-panel=reglas]').hidden && enF('Eco 1', '[data-fp-panel=consumo]').hidden, 'pestaña Reglas visible y Consumo oculta');
    escribir(w, `${sel1} form[data-form=reglas] textarea`, 'Responde siempre en verso.');
    ok(/26 de 20/.test(texto(w, `${sel1} form[data-form=reglas] [data-contador]`)), 'contador de caracteres');
    clic(w, `${sel1} form[data-form=reglas] button[type=submit]`);
    await hasta(() => /Reglas de «Eco 1» guardadas/.test(texto(w, '#avisos') || d().body.textContent), 'guardar reglas del agente');
    clic(w, `${sel1} [data-fp=carpetas]`);
    await hasta(() => enF('Eco 1', '.cp-perm select'), 'carpetas del agente: lista con permiso');
    const s = enF('Eco 1', '.cp-perm select'); s.value = 'rw'; s.dispatchEvent(new w.Event('change', { bubbles: true }));
    ok(!enF('Eco 1', '[data-noesc]').hidden && /grupo de la carpeta/.test(enF('Eco 1', '[data-noesc]').textContent), 'rw en carpeta no escribible: avisa');
    ok(/se reinicia unos segundos/.test(enF('Eco 1', 'form[data-form=carpetas]').textContent), 'avisa que el agente se reinicia');
    clic(w, `${sel1} form[data-form=carpetas] button[type=submit]`);
    await hasta(() => enF('Eco 1', '.cp-perm') && enF('Eco 1', '.cp-perm').dataset.antes === 'rw', 'guardar carpetas del agente', 6000);
    clic(w, '#ag-t-carpetas');
    ok(d().querySelector('#ag-v-agentes').hidden && !d().querySelector('#ag-v-carpetas').hidden, 'pestaña Carpetas de la página');
    await hasta(() => /Eco 1 · Lectura y escritura/.test(texto(w, '#cp-lista')) && /grupo de la carpeta/.test(texto(w, '#cp-lista')) && /\/carpetas\/documentos/.test(texto(w, '#cp-lista')), 'lista: ruta, destino, agentes con permiso y aviso de escritura');
    clic(w, '#cp-nueva'); clic(w, '[data-cp=explorar]');
    await hasta(() => texto(w, '.cp-exp-ruta') === '/' && d().querySelector('[data-cp=elegir]').disabled, 'explorador en «/» con «Elegir» deshabilitado');
    const ir = async (n) => { const b = [...d().querySelectorAll('.cp-exp-lista button')].find((x) => x.textContent === n); b.click(); await hasta(() => texto(w, '.cp-exp-ruta').endsWith('/' + n), 'explorar ' + n); };
    await ir('srv'); await ir('pixel-prueba'); await ir('escritura');
    ok(!d().querySelector('[data-cp=elegir]').disabled, 'en una carpeta válida se puede elegir');
    clic(w, '[data-cp=elegir]');
    ok(d().querySelector('#cp-form [name=ruta]').value === '/srv/pixel-prueba/escritura' && d().querySelector('#cp-form [name=nombre]').value === 'escritura' && d().querySelector('#cp-exp').hidden, 'elegir rellena ruta y nombre');
    escribir(w, '#cp-form [name=nombre]', 'Mal nombre'); clic(w, '#cp-form button[type=submit]');
    ok(/1 a 40 caracteres/.test(texto(w, '#cp-form .error')), 'nombre con espacio: error');
    escribir(w, '#cp-form [name=nombre]', 'documentos'); clic(w, '#cp-form button[type=submit]');
    await hasta(() => /Ya hay una carpeta/.test(texto(w, '#cp-form .error')), 'nombre repetido: error 409');
    escribir(w, '#cp-form [name=nombre]', 'pixel-escritura'); clic(w, '#cp-form button[type=submit]');
    await hasta(() => /pixel-escritura/.test(texto(w, '#cp-lista')) && d().querySelector('#cp-form').hidden, 'agregar carpeta');
    const fila = () => [...d().querySelectorAll('.cp-fila')].find((x) => /pixel-escritura/.test(x.textContent));
    fila().querySelector('[data-cp=quitar]').click();
    ok(/archivos no se borran/.test(fila().querySelector('.cp-confirmar').textContent), 'quitar: confirma que los archivos no se borran');
    fila().querySelector('[data-cp=si-quitar]').click();
    await hasta(() => !fila(), 'quitar carpeta');
    clic(w, '#ag-t-reglas');
    await hasta(() => !d().querySelector('#rg-form textarea').disabled && /Nunca/.test(d().querySelector('#rg-form textarea').value) && !d().querySelector('.rg-plantilla').hidden, 'reglas generales: plantilla con su aviso');
    escribir(w, '#rg-form textarea', 'Sé amable.'); clic(w, '#rg-form button[type=submit]');
    await hasta(() => d().querySelector('.rg-plantilla').hidden && d().querySelector('#rg-form textarea').value === 'Sé amable.', 'guardar reglas generales quita el aviso de plantilla');
    clic(w, '#ag-t-agentes');
    ok(!d().querySelector('#ag-v-agentes').hidden && tarjeta('Eco 1'), 'volver a Agentes');

    console.log('Memoria');
    w.location.hash = '#/memoria';
    await hasta(() => d().querySelectorAll('.me-p').length === 4, 'franja de pendientes: 4 próximos (sin el de 20 días ni el hecho)');
    const venc = d().querySelector('details.me-pg-vencido');
    ok(venc && /Vencidos/.test(venc.querySelector('summary').textContent) && venc.querySelector('summary use[href="#i-aviso"]') && /Renovar el certificado/.test(venc.textContent) && !venc.open, 'vencidos: grupo aparte con icono, plegado');
    ok(/Revisar los respaldos/.test(texto(w, 'details.me-pg-hoy')) && d().querySelector('details.me-pg-hoy').open, 'el de hoy en su grupo «Hoy», abierto');
    const bp = d().querySelector('#me-pend-t');
    ok(bp && bp.getAttribute('aria-expanded') === 'false' && d().querySelector('#me-pend-l').hidden && /1 vencido(?!s)/.test(texto(w, '#me-pend-cuenta')), 'la franja empieza plegada y muestra cuántos hay');
    bp.click();
    ok(!d().querySelector('#me-pend-l').hidden && bp.getAttribute('aria-expanded') === 'true' && w.localStorage.getItem('cd.me.pend') === 'abierto', 'se despliega y lo recuerda');
    bp.click();
    ok(d().querySelector('#me-pend-l').hidden, 'y se vuelve a plegar');
    await hasta(() => d().querySelectorAll('.me-arch').length === 6 && d().querySelector('details[data-dir="proyectos/notas"]'), 'árbol con 6 archivos y carpetas anidadas');
    await hasta(() => /Plantilla: LEEME.md|Eco 1: proyectos\/notas\/ideas.md/.test(texto(w, '#me-rec-l')), 'sin archivo abierto: cambios recientes');
    const dir = d().querySelector('details[data-dir="proyectos"]');
    ok(dir.open, 'carpetas abiertas al empezar');
    dir.open = false; dir.dispatchEvent(new w.Event('toggle'));
    ok(!dir.open, 'plegar carpeta');
    dir.open = true; dir.dispatchEvent(new w.Event('toggle'));
    clic(w, '.me-arch[data-ruta="decisiones.md"]');
    await hasta(() => d().querySelector('#me-panel .md table'), 'vista previa: tabla');
    ok(d().querySelector('#me-panel .md blockquote') && d().querySelector('.me-arch[data-ruta="decisiones.md"]').getAttribute('aria-current') === 'true', 'cita y archivo marcado como actual');
    clic(w, '.me-arch[data-ruta="proyectos/crewdeck.md"]');
    await hasta(() => d().querySelector('#me-panel .md-pre') && d().querySelectorAll('#me-panel .md-tarea input').length === 2, 'vista previa: bloque de código y tareas');
    clic(w, '.me-arch[data-ruta="equipos.md"]');
    await hasta(() => d().querySelector('#me-panel .md a'), 'vista previa: enlace');
    const a = d().querySelector('#me-panel .md a');
    ok(a.getAttribute('href') === 'https://example.com/crewdeck' && a.rel.includes('noopener') && d().querySelector('#me-panel .md ol li'), 'enlace http(s) seguro y lista numerada');
    clic(w, '#me-t-historial');
    ok(d().querySelectorAll('#me-panel .me-hist li').length >= 1 && /Plantilla: equipos.md/.test(texto(w, '#me-panel')), 'historial del archivo');
    // Nuevo archivo
    clic(w, '#me-nuevo');
    ok(!d().querySelector('#me-nuevo-f').hidden, 'formulario de archivo nuevo');
    escribir(w, '#me-nuevo-f [name=ruta]', '../fuera'); clic(w, '#me-nuevo-f button[type=submit]');
    ok(/no vale/.test(texto(w, '#me-nuevo-f .error')), 'ruta con «..»: error');
    escribir(w, '#me-nuevo-f [name=ruta]', 'equipos'); clic(w, '#me-nuevo-f button[type=submit]');
    ok(/Ya existe equipos.md/.test(texto(w, '#me-nuevo-f .error')), 'sin extensión agrega .md y avisa si ya existe');
    escribir(w, '#me-nuevo-f [name=ruta]', 'proyectos/pixel-prueba'); clic(w, '#me-nuevo-f button[type=submit]');
    await hasta(() => d().querySelector('#me-ed textarea') && /^# Pixel prueba/.test(d().querySelector('#me-ed textarea').value), 'crear proyectos/pixel-prueba.md y abrirlo en edición');
    ok(d().querySelector('.me-arch[data-ruta="proyectos/pixel-prueba.md"]'), 'aparece en el árbol');
    escribir(w, '#me-ed textarea', '# Prueba\n\n<script>alert(1)</script> **negrita** [x](javascript:alert(1))\n');
    ok(/Cambios sin guardar/.test(texto(w, '.me-ed-estado')) && !d().querySelector('[data-sucio="proyectos/pixel-prueba.md"]').hidden, 'cambios sin guardar marcados en editor y árbol');
    clic(w, '.me-arch[data-ruta="LEEME.md"]');
    await hasta(() => /Memoria compartida/.test(texto(w, '#me-panel')), 'cambiar de archivo con borrador');
    clic(w, '.me-arch[data-ruta="proyectos/pixel-prueba.md"]');
    await hasta(() => d().querySelector('#me-ed textarea') && /negrita/.test(d().querySelector('#me-ed textarea').value), 'el borrador se recupera al volver');
    clic(w, 'button[type=submit][form=me-ed]');
    await hasta(() => d().querySelector('#me-panel .md strong'), 'guardar: vuelve a la vista previa');
    ok(!d().querySelector('#me-panel script') && /&lt;script|<script>/.test(d().querySelector('#me-panel .md').textContent) && !d().querySelector('#me-panel a[href^="javascript"]'), 'HTML escapado y sin enlaces javascript:');
    ok(/Web \(admin\): proyectos\/pixel-prueba.md/.test(d().querySelector('#me-t-historial').textContent + texto(w, '#me-panel')) || /Historial \(2\)/.test(texto(w, '#me-t-historial')), 'el historial suma el guardado');
    clic(w, '#me-t-editar'); escribir(w, '#me-ed textarea', ''); clic(w, 'button[type=submit][form=me-ed]');
    await hasta(() => /Archivo vacío/.test(texto(w, '#me-panel')), 'vaciar el archivo');

    console.log('Repositorios');
    w.location.hash = '#/repos';
    await hasta(() => d().querySelectorAll('article.rp').length === 2, 'dos tarjetas de repositorios');
    const rp = (n) => [...d().querySelectorAll('article.rp')].find((x) => x.querySelector('h3').textContent === n);
    const cw = () => rp('crewdeck');
    ok(/Con token/.test(cw().textContent) && /192.168.0.33:3000\/equipo\/crewdeck.git/.test(cw().textContent) && /Eco 1/.test(cw().querySelector('.rp-ags').textContent), 'crewdeck: dirección, token y agentes');
    ok(/Solo local/.test(rp('notas').textContent) && !rp('notas').querySelector('[data-rp=traer]') && !rp('notas').querySelector('[data-panel=token]'), 'notas: «Solo local» sin Traer ni Token');
    ok(cw().querySelectorAll('.rp-commits li').length === 5 && /hace|ahora/.test(cw().querySelector('.rp-commits small').textContent), 'últimos 5 commits con autor y «hace…»');
    cw().querySelector('[data-rp=subir][data-rama="ana/memoria-ui"]').click();
    ok(/Subir la rama ana\/memoria-ui a http:\/\/192.168.0.33:3000\/equipo\/crewdeck.git/.test(cw().querySelector('.rp-confirmar').textContent), 'subir pide confirmación con rama y dirección');
    cw().querySelector('[data-rp=si-subir]').click();
    await hasta(() => cw().querySelector('.rp-msg') && !/ana\/memoria-ui/.test(cw().querySelector('.rp-ramas').textContent), 'subir: mensaje y la rama deja de estar sin subir', 5000);
    cw().querySelector('[data-rp=traer]').click();
    ok(/Trayendo/.test(cw().querySelector('[data-rp=traer]').textContent), 'traer: «Trayendo…»');
    await hasta(() => /Traer/.test(cw().querySelector('[data-rp=traer]').textContent) && cw().querySelector('.rp-msg:not(.mal)'), 'traer: mensaje', 5000);
    cw().querySelector('[data-panel=token]').click();
    ok(cw().querySelector('form[data-rp-form=token] [name=token]').type === 'password' && /Nunca se vuelve a mostrar/.test(cw().querySelector('form[data-rp-form=token]').textContent), 'token: campo contraseña y aviso');
    cw().querySelector('[data-rp=quitar-token]').click();
    await hasta(() => /Sin token/.test(cw().textContent) && cw().querySelector('[data-rp=subir]').disabled, 'quitar token: «Sin token» y Subir deshabilitado');
    cw().querySelector('[data-panel=token]').click();
    escribir(w, 'article.rp form[data-rp-form=token] [name=usuario]', 'pixel');
    escribir(w, 'article.rp form[data-rp-form=token] [name=token]', 'falso123');
    cw().querySelector('form[data-rp-form=token] button[type=submit]').click();
    await hasta(() => /Con token/.test(cw().textContent) && !cw().querySelector('form[data-rp-form=token]'), 'guardar token');
    ok(!w.localStorage.getItem('falso123') && !JSON.stringify(Object.assign({}, w.localStorage)).includes('falso123'), 'el token no queda en el navegador');
    // Alta
    clic(w, '#rp-nuevo');
    escribir(w, '#rp-form [name=nombre]', 'Mal');
    clic(w, '#rp-form button[type=submit]');
    ok(/minúsculas/.test(texto(w, '#rp-form .error')), 'nombre con mayúscula: error');
    d().querySelector('#rp-form [name=tipo][value=remoto]').click();
    ok(!d().querySelector('[data-rp-remoto]').hidden && /Fine-grained/.test(texto(w, '.rp-ayuda')) && /Aplicaciones/.test(texto(w, '.rp-ayuda')), 'con servidor: campos y ayuda Forgejo/GitHub');
    escribir(w, '#rp-form [name=nombre]', 'pixel-remoto');
    escribir(w, '#rp-form [name=url]', 'https://yo:tok@example.com/x.git'); clic(w, '#rp-form button[type=submit]');
    ok(/Quita el usuario/.test(texto(w, '#rp-form .error')), 'dirección con credenciales: error');
    escribir(w, '#rp-form [name=url]', 'https://forgejo.example/privado.git'); clic(w, '#rp-form button[type=submit]');
    ok(/Clonando/.test(texto(w, '#rp-form button[type=submit]')) && /Clonando/.test(texto(w, '.rp-clonando')), 'mientras clona: «Clonando…»');
    await hasta(() => /No se pudo clonar/.test(texto(w, '#rp-form .error')), 'privado sin token: error de git', 6000);
    d().querySelector('#rp-form [name=tipo][value=local]').click();
    escribir(w, '#rp-form [name=nombre]', 'pixel-local'); clic(w, '#rp-form button[type=submit]');
    await hasta(() => rp('pixel-local') && d().querySelector('#rp-form').hidden, 'crear repositorio solo local', 6000);
    ok(rp('pixel-local').querySelector('form[data-rp-form=agentes]'), 'tras crearlo se abre «Agentes»');
    const chk = rp('pixel-local').querySelector('form[data-rp-form=agentes] input[name=ag]');
    ok(/se reinicia unos segundos/.test(rp('pixel-local').querySelector('form[data-rp-form=agentes]').textContent), 'agentes: avisa del reinicio');
    chk.checked = true;
    rp('pixel-local').querySelector('form[data-rp-form=agentes] button[type=submit]').click();
    await hasta(() => rp('pixel-local').querySelector('.rp-ags .chip'), 'dar acceso a un agente');
    rp('pixel-local').querySelector('[data-panel=borrar]').click();
    const fb = () => rp('pixel-local').querySelector('form[data-rp-form=borrar]');
    ok(/se pierde todo su historial/.test(fb().textContent) && /¿Seguro/.test(fb().textContent) && !fb().querySelector('[name=confirmar]') && !fb().querySelector('button[type=submit]').disabled, 'borrar: explica qué se pierde y solo pregunta si estás seguro (sin escribir el nombre)');
    fb().querySelector('button[type=submit]').click();
    await hasta(() => !rp('pixel-local'), 'borrar repositorio');
    ok(/servidor no se toca/.test((cw().querySelector('[data-panel=borrar]').click(), cw().querySelector('form[data-rp-form=borrar]').textContent)), 'borrar remoto: el del servidor no se toca');
    w.location.hash = '#/agentes';
    await hasta(() => tarjeta('Eco 1'), 'volver a Agentes');
    clic(w, `${sel1} [data-acc=ficha]`);
    clic(w, `${sel1} [data-fp=carpetas]`);
    ok(/Carpetas y repos/.test(texto(w, `${sel1} [data-fp=carpetas]`)), 'ficha: pestaña «Carpetas y repos»');
    ok(/crewdeck/.test(texto(w, `${sel1} .ag-repos`)) && /\/repos\/crewdeck/.test(texto(w, `${sel1} .ag-repos`)), 'ficha: repos del agente junto a sus carpetas');

    console.log('Chat');
    w.location.hash = '#/chat';
    const tarjSala = (n) => [...d().querySelectorAll('.ch-tarj')].find((x) => x.querySelector('.ch-tarj-cab b').textContent === n);
    await hasta(() => tarjSala('Casa') && tarjSala('Pruebas del eco'), 'lista de salas');
    ok(/Eco 1/.test(tarjSala('Casa').querySelector('.ch-tarj-ags').textContent) && tarjSala('Casa').querySelector('.ch-ult').textContent.trim(), 'tarjeta: agentes y último mensaje');
    clic(w, '[data-ch="nueva"]');
    clic(w, 'form[data-ch-form=nueva] button[type=submit]');
    ok(/1 a 60/.test(texto(w, 'form[data-ch-form=nueva] .error')), 'nueva sala sin nombre: error');
    escribir(w, 'form[data-ch-form=nueva] [name=nombre]', 'Casa');
    clic(w, 'form[data-ch-form=nueva] button[type=submit]');
    ok(/al menos un agente/.test(texto(w, 'form[data-ch-form=nueva] .error')), 'nueva sala sin agentes: error');
    [...d().querySelectorAll('form[data-ch-form=nueva] [data-ch="ag-poner"]')].find((b) => /Eco 1/.test(b.textContent)).click();
    ok(d().querySelectorAll('form[data-ch-form=nueva] .ch-orden li').length === 1, 'agregar agente al orden');
    clic(w, 'form[data-ch-form=nueva] button[type=submit]');
    await hasta(() => /existe|Ya hay/i.test(texto(w, 'form[data-ch-form=nueva] .error')), 'nombre repetido: error de la API');
    escribir(w, 'form[data-ch-form=nueva] [name=nombre]', 'Pixel chat');
    clic(w, 'form[data-ch-form=nueva] button[type=submit]');
    await hasta(() => /^#\/chat\/\d+$/.test(w.location.hash) && d().querySelector('#ch-texto'), 'crear sala abre la sala');
    await hasta(() => texto(w, '#ch-nombre') === 'Pixel chat' && d().querySelector('.ch-vacio'), 'sala nueva: título y vacío');
    ok(/Exportar/.test(texto(w, '#ch-exportar')) && /\/api\/salas\/\d+\/exportar$/.test(d().querySelector('#ch-exportar').getAttribute('href')), 'enlace Exportar .md');
    ok(d().querySelector('#ch-enviar').disabled, 'Enviar deshabilitado sin texto');
    const ta = d().querySelector('#ch-texto');
    ta.value = 'Hola @E'; ta.selectionStart = ta.selectionEnd = ta.value.length; ta.dispatchEvent(new w.Event('input', { bubbles: true }));
    await hasta(() => !d().querySelector('#ch-sug').hidden && /Eco 1/.test(texto(w, '#ch-sug')), 'autocompletado con @');
    d().querySelector('#ch-sug .ch-sug-op').dispatchEvent(new w.MouseEvent('mousedown', { bubbles: true }));
    d().querySelector('#ch-sug .ch-sug-op').click();
    ok(/@Eco 1 $/.test(ta.value) && d().querySelector('#ch-sug').hidden, 'elegir sugerencia escribe @Nombre');
    ta.value = 'Hola **mundo** <b>x</b>'; ta.dispatchEvent(new w.Event('input', { bubbles: true }));
    clic(w, '.ch-chip-para');
    ok(d().querySelector('.ch-chip-para').getAttribute('aria-pressed') === 'true', 'chip de destinatario marcado');
    clic(w, '#ch-enviar');
    await hasta(() => d().querySelector('#ch-msgs .cm-yo'), 'mensaje enviado aparece');
    const miMsg = d().querySelector('#ch-msgs .cm-yo');
    ok(miMsg.querySelector('strong') && !miMsg.querySelector('.cm-burbuja b') && /<b>x<\/b>/.test(miMsg.textContent), 'Markdown seguro (negrita sí, HTML no)');
    ok(/Para Eco 1/.test(miMsg.querySelector('.cm-pie').textContent), 'pie con destinatario');
    ok(ta.value === '' && d().querySelector('.ch-chip-para').getAttribute('aria-pressed') === 'false', 'tras enviar se limpia');
    clic(w, '[data-ch="panel"][data-panel="editar"]');
    await hasta(() => d().querySelector('#ch-panel form[data-ch-form=editar]'), 'editar sala abre el panel');
    escribir(w, '#ch-panel [name=max_seguidos]', '0');
    clic(w, '#ch-panel button[type=submit]');
    ok(/1 a 100/.test(texto(w, '#ch-panel .error')), 'tope fuera de rango: error');
    escribir(w, '#ch-panel [name=max_seguidos]', '4');
    clic(w, '#ch-panel button[type=submit]');
    await hasta(() => d().querySelector('#ch-panel').hidden && /4 turnos/.test(texto(w, '#ch-sub')), 'guardar tope de turnos');
    w.location.hash = '#/chat/1';
    await hasta(() => texto(w, '#ch-nombre') === 'Casa' && d().querySelectorAll('#ch-msgs .cm').length >= 50, 'abrir Casa');
    const n0 = d().querySelectorAll('#ch-msgs .cm').length;
    ok(!d().querySelector('#ch-antes').hidden, 'hay «Cargar anteriores»');
    ok(d().querySelector('.cm-img img') && d().querySelector('.cm-ficha') && d().querySelector('.cm-3d .visor3d[data-modelo]'), 'adjuntos: miniatura, descarga y .glb con visor 3D');
    ok(d().querySelector('details.cm-proc') && /pasos?/.test(texto(w, 'details.cm-proc summary')), 'tarjeta de proceso plegable');
    ok(d().querySelectorAll('.ch-ag').length === 2, 'barra de agentes');
    // Panel de consumo: Claude con sus ventanas de la cuenta; Eco sin datos de cuenta.
    clic(w, '[data-ch="consumo"]');
    await hasta(() => !d().querySelector('#ch-consumo').hidden && d().querySelectorAll('#ch-consumo .cm-tarj').length === 2, 'consumo: abre el panel con una tarjeta por agente');
    {
      const cl = [...d().querySelectorAll('#ch-consumo .cm-tarj')].find((x) => /Claude A/.test(x.textContent));
      ok(cl && /Ventana de 5 h · 54 %/.test(cl.textContent) && /Semanal · 93 %/.test(cl.textContent) && /se reinicia en 2 h (9|10) min/.test(cl.textContent), 'consumo: ventanas de 5 h y semanal con su reinicio');
      ok(cl && cl.querySelector('.cm-barra.mal') && /Conversación · 52 %/.test(cl.textContent) && /78 k de 150 k · se resume sola/.test(cl.textContent), 'consumo: conversación y barra en rojo pasado el 90 %');
      ok(cl && /claude-opus-5-5 · Claude Code 2\.1\.358/.test(cl.textContent) && /equivalente API/.test(cl.textContent) && /4 pasos/.test(cl.textContent) && cl.querySelectorAll('.cm-chips .chip').length === 3, 'consumo: modelo, último turno, duración y subagentes');
      ok(cl && /caduca en 21 d 3 h/.test(cl.textContent) && /Cerca del límite/.test(cl.textContent), 'consumo: caducidad del inicio de sesión y aviso de límite');
      const ec = [...d().querySelectorAll('#ch-consumo .cm-tarj')].find((x) => /Eco 1/.test(x.textContent));
      // El eco no informa de su cuenta: enseña sus turnos frente al tope que le puso el administrador.
      ok(ec && /Turnos en 7 días · 83 %/.test(ec.textContent) && /5 de 6/.test(ec.textContent) && !/Ventana de 5 h/.test(ec.textContent), 'consumo: sin datos de cuenta, los topes del administrador');
      ok(d().activeElement === d().querySelector('[data-cm-cerrar]'), 'consumo: el foco va a Cerrar');
      d().querySelector('#ch-consumo').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      ok(d().querySelector('#ch-consumo').hidden && d().querySelector('[data-ch="consumo"]').getAttribute('aria-expanded') === 'false', 'consumo: Escape lo cierra');
      // Modelo y esfuerzo desde el panel: solo en Claude (el eco no deja elegir).
      clic(w, '[data-ch="consumo"]');
      await hasta(() => d().querySelectorAll('#ch-consumo .cm-tarj').length === 2, 'consumo: vuelve a abrir');
      const tarj = (n) => [...d().querySelectorAll('#ch-consumo .cm-tarj')].find((x) => x.textContent.includes(n));
      ok(tarj('Claude A').querySelector('details.cm-el') && !tarj('Eco 1').querySelector('details.cm-el'), 'elección: solo en los agentes que dejan elegir');
      ok(/de la cuenta/.test(tarj('Claude A').querySelector('.cm-el summary').textContent), 'elección: al principio, lo de la cuenta');
      let fe = tarj('Claude A').querySelector('form[data-form=eleccion]');
      ok(fe.querySelector('input[name=modelo]') && fe.querySelectorAll('select[name=esfuerzo] option').length === 6, 'elección: antes de cargar la lista, campo de texto y niveles de esfuerzo');
      fe.querySelector('[name=modelo]').value = 'opus; reboot';
      fe.dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
      ok(/no es válido/.test(fe.querySelector('.error').textContent), 'elección: modelo con caracteres raros, error');
      // Al abrir «Modelo y esfuerzo» llegan los modelos reales: una lista para elegir.
      const det = tarj('Claude A').querySelector('details.cm-el');
      det.open = true; det.dispatchEvent(new w.Event('toggle'));
      await hasta(() => { fe = tarj('Claude A').querySelector('form[data-form=eleccion]'); return fe && fe.querySelector('select[name=modelo]'); }, 'elección: con la lista real, el modelo se elige de una lista');
      ok([...fe.querySelectorAll('select[name=modelo] option')].map((o) => o.value).join() === ',fable,opus,sonnet,haiku' && /Fable \(el más capaz\)/.test(fe.textContent), 'elección: los alias de Claude con su nombre');
      fe.querySelector('[name=modelo]').value = 'opus';
      fe.querySelector('[name=esfuerzo]').value = 'high';
      fe.dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
      await hasta(() => /opus · alto/.test((tarj('Claude A').querySelector('.cm-el summary') || {}).textContent || ''), 'elección: guardar opus con esfuerzo alto');
      const ag = (await (await w.fetch('/api/agentes')).json()).find((x) => x.nombre === 'Claude A');
      ok(ag.eleccion.modelo === 'opus' && ag.eleccion.esfuerzo === 'high', 'elección: queda guardada en el agente');
      // Tamaño de contexto (26-dic): lo normal es 150 000, como en la Sala de chat; 100 000 y 200 000 para elegir.
      ok(/contexto 150 k/.test(tarj('Claude A').querySelector('.cm-el summary').textContent), 'contexto: sin elegir, 150 k como la Sala');
      fe = tarj('Claude A').querySelector('form[data-form=eleccion]');
      ok(fe && [...fe.querySelectorAll('select[name=contexto] option')].map((o) => o.value).join() === ',100k,200k' && /Normal \(150 000 tokens\)/.test(fe.textContent), 'contexto: normal de 150 000 y las otras dos medidas');
      fe.querySelector('[name=contexto]').value = '200k';
      fe.dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
      await hasta(() => /opus · alto · contexto 200 k/.test((tarj('Claude A').querySelector('.cm-el summary') || {}).textContent || ''), 'contexto: guardar 200 000 en la ficha');
      const ag2 = (await (await w.fetch('/api/agentes')).json()).find((x) => x.nombre === 'Claude A');
      ok(ag2.eleccion.contexto === '200k' && ag2.eleccion.modelo === 'opus', 'contexto: queda guardado sin tocar el modelo');
      d().querySelector('[data-cm-cerrar]').click();
      // En la sala: uno para todos o uno por agente (el eco no tiene contexto que elegir).
      clic(w, '[data-ch="panel"][data-panel="editar"]');
      await hasta(() => d().querySelector('#ch-panel form[data-ch-form=editar] .ch-ctx'), 'contexto de la sala: aparece en Editar');
      const fs = d().querySelector('#ch-panel .ch-ctx'), idCl = String(ag2.id);
      ok(fs.querySelector('select[name=ctx_todos]') && fs.querySelector(`select[name=ctx_${idCl}]`) && fs.querySelectorAll('.ch-ctx-por select').length === 1, 'contexto de la sala: para todos y uno solo por agente (el eco no)');
      ok([...fs.querySelectorAll('select[name=ctx_todos] option')].map((o) => o.value).join() === ',100k,150k,200k', 'contexto de la sala: las medidas de sus agentes');
      fs.querySelector(`select[name=ctx_${idCl}]`).value = '100k';
      clic(w, '#ch-panel button[type=submit]');
      await hasta(() => d().querySelector('#ch-panel').hidden, 'contexto de la sala: guardar');
      const casa = (await (await w.fetch('/api/salas')).json()).find((x) => x.nombre === 'Casa');
      const enSala = casa.agentes.find((x) => x.nombre === 'Claude A');
      ok(casa.contexto_sala.agentes[idCl] === '100k' && enSala.contexto === '100k', 'contexto de la sala: el del agente en la sala manda sobre su ficha');
      clic(w, '[data-ch="consumo"]');
      await hasta(() => /contexto 100 k \(de la sala\)/.test(((tarj('Claude A') || {}).querySelector && (tarj('Claude A').querySelector('.cm-el summary') || {}).textContent) || ''), 'contexto de la sala: el panel de consumo lo dice');
      d().querySelector('[data-cm-cerrar]').click();
    }
    {
      // Comparativa con Sala (25-dic): sin dinero en el chat, «Para» con icono, copiar y editar.
      ok(!/USD/.test(d().querySelector('#ch-msgs').textContent) && !/USD/.test((d().querySelector('#ch-agentes') || {}).textContent || ''), 'chat: el dinero ya no se ve en el chat (solo en Consumo)');
      ok([...d().querySelectorAll('#ch-para .ch-chip-para')].every((b) => b.querySelector('.ag-ic')), 'chat: «Para» lleva el icono de cada agente');
      const ed = d().querySelector('#ch-msgs .cm-yo [data-ch="msg-editar"]');
      ok(!!ed && !!d().querySelector('#ch-msgs .cm-ag [data-ch="msg-copiar"]'), 'chat: copiar y editar en los mensajes');
      if (ed) {
        const m = ed.closest('.cm');
        ed.click();
        const txt = d().querySelector('#ch-texto').value;
        ok(txt.length > 0 && m.querySelector('.cm-burbuja').textContent.trim().startsWith(txt.trim().slice(0, 10)) && d().activeElement.id === 'ch-texto', 'chat: editar copia el mensaje al recuadro (el original no cambia)');
        d().querySelector('#ch-texto').value = '';
      }
    }
    clic(w, '[data-ch="antes"]');
    await hasta(() => d().querySelectorAll('#ch-msgs .cm').length > n0, 'cargar anteriores');
    w.location.hash = '#/chat';
    await hasta(() => tarjSala('Pixel chat'), 'volver a la lista');
    tarjSala('Pixel chat').querySelector('.ch-mas').click();
    await hasta(() => d().querySelector('.ch-menu [data-panel="borrar"]'), 'menú de la sala');
    d().querySelector('.ch-menu [data-panel="borrar"]').click();
    await hasta(() => d().querySelector('.bk-capa form[data-ch-form=borrar]'), 'borrar pide confirmar');
    d().querySelector('.bk-capa form[data-ch-form=borrar] button[type=submit]').click();
    await hasta(() => !tarjSala('Pixel chat'), 'borrar sala');

    // Último mensaje solo con adjuntos: la lista dice «Adjunto» (ultimo no trae adjuntos).
    const pide = (m, u, b, tipo) => w.fetch(u, { method: m, headers: { 'Content-Type': tipo || 'application/json' }, body: b }).then((r) => r.json());
    const imp = await pide('POST', '/api/salas/importar', JSON.stringify({ nombre: 'Pixel adjunto', canales: {}, mensajes: [
      { id: 1, ts: 1765900000, canal: 'sala', de: 'lucas', para: [], texto: 'Hola', tipo: 'mensaje', archivos: [] },
      { id: 2, ts: 1765900060, canal: 'sala', de: 'lucas', para: [], texto: '', tipo: 'mensaje', archivos: [{ id: 'a1', nombre: 'foto.png', tipo: 'image/png', tam: 3 }] }] }));
    ok(imp.mensajes === 2, 'importar: entran los dos mensajes');
    w.location.hash = '#/inicio'; await hasta(() => d().querySelector('#tarjetas-sistema'), 'ir a Inicio');
    w.location.hash = '#/chat';
    await hasta(() => tarjSala('Pixel adjunto') && /Adjunto/.test(tarjSala('Pixel adjunto').querySelector('.ch-ult').textContent), 'lista: último solo con adjunto dice «Adjunto»');
    {
      // Modo terminal arriba de las salas (como el panel de casa) y salas fijadas.
      const tc = [...d().querySelectorAll('#ch-terminales .ch-term')];
      ok(tc.length >= 1 && tc.some((b) => /Claude A/.test(b.textContent) && /modo terminal/.test(b.textContent) && b.querySelector('.ag-ic')) && !tc.some((b) => /Eco/.test(b.textContent)), 'chats: modo terminal con icono, nombre y descripción (no para Eco)');
      const ultima = [...d().querySelectorAll('#ch-lista .ch-tarj')].pop();
      const nom = ultima.querySelector('.ch-tarj-cab b').textContent;
      ultima.querySelector('.ch-mas').click();
      await hasta(() => d().querySelector('.ch-menu [data-ch="fijar"]'), 'chats: menú de la sala');
      d().querySelector('.ch-menu [data-ch="fijar"]').click();
      await hasta(() => { const p = d().querySelector('#ch-lista .ch-tarj'); return p && p.querySelector('.ch-tarj-cab b').textContent === nom && p.classList.contains('ch-fijada'); }, 'chats: fijar una sala la sube arriba');
      d().querySelector('#ch-lista .ch-tarj .ch-mas').click();
      await hasta(() => d().querySelector('.ch-menu [data-ch="fijar"][aria-pressed="true"]'), 'chats: el menú ofrece soltar');
      d().querySelector('.ch-menu [data-ch="fijar"]').click();
      await hasta(() => !d().querySelector('#ch-lista .ch-fijada'), 'chats: soltarla');
    }

    // Inicio: tarjeta Agentes con cifras y avisos de tope.
    const lAg = await pide('GET', '/api/agentes');
    const eco = lAg.find((a) => a.nombre === 'Eco 1');
    await pide('PUT', `/api/agentes/${eco.id}/topes`, JSON.stringify({ tope_5h: 1, tope_dia: null, tope_semana: null, tope_usd_mes: null, al_tope: 'pausar' }));
    w.location.hash = '#/inicio';
    await hasta(() => /funcionando/.test(texto(w, '#tarjetas-sistema')) && /respondiendo/.test(texto(w, '#tarjetas-sistema')), 'Inicio: cifras de agentes');
    ok(!/Aún no hay agentes conectados/.test(texto(w, '#tarjetas-sistema')), 'Inicio: ya no dice que no hay agentes');
    ok(d().querySelector('.ini-ag-n b').textContent === String(lAg.length), 'Inicio: total de agentes');
    await hasta(() => /Eco 1/.test(texto(w, '.ini-ag-lista')) && /En pausa/.test(texto(w, '.ini-ag-lista')), 'Inicio: agente en pausa por tope');
    await pide('PUT', `/api/agentes/${eco.id}/topes`, JSON.stringify({ tope_5h: null, tope_dia: null, tope_semana: null, tope_usd_mes: null, al_tope: 'pausar' }));
    await hasta(() => /Virtual/.test(texto(w, '#tarjetas-sistema')), 'disco virtual se muestra como «Virtual»');
    ok(!/DESCONOCIDO/i.test(texto(w, '#tarjetas-sistema')), 'tipo «desconocido» no se muestra');

    console.log('Docker');
    w.location.hash = '#/docker';
    await hasta(() => d().querySelectorAll('.dk-fila').length >= 8, 'Docker: lista de contenedores');
    ok(/mooi/.test(texto(w, '#dk')) && /Sin proyecto/.test(texto(w, '#dk')), 'Docker: agrupados por proyecto y «Sin proyecto»');
    {
      const av = (n) => d().querySelector(`[data-fila] .dk-av[data-n="${n}"]`);
      ok(av('web') && av('web').querySelector('img') && /mooi\/icono/.test(av('web').querySelector('img').getAttribute('src')), 'Docker: icono de la tienda en la fila');
      ok(av('frigate') && av('frigate').textContent.trim() === 'F' && /gradient/.test(av('frigate').getAttribute('style')) && av('frigate').querySelector('.punto'), 'Docker: sin icono, inicial con color y estado en la esquina');
      const img = av('server') && av('server').querySelector('img');
      ok(img, 'Docker: icono por etiqueta');
      img.dispatchEvent(new w.Event('error'));
      ok(av('server').textContent.trim() === 'S' && !av('server').querySelector('img'), 'Docker: si el icono falla, queda la inicial');
    }
    ok(d().querySelector('.dk-protegido') && /Agentes/.test(texto(w, '.dk-protegido')), 'Docker: protegido con motivo y enlace a Agentes');
    ok(!d().querySelector('[data-dk-acc][data-nombre="crewdeck-agente-1"]'), 'Docker: protegido sin acciones');
    clic(w, '[data-dk-acc="pausar"][data-nombre="mooi-web"]');
    await hasta(() => d().querySelector('[data-dk-acc="reanudar"][data-nombre="mooi-web"]'), 'Docker: pausar cambia a «Reanudar»');
    clic(w, '[data-dk-acc="borrar"][data-nombre="pixel-viejo"]');
    await hasta(() => d().querySelector('[data-dk-si="contenedor"]'), 'Docker: borrar pide confirmación');
    clic(w, '[data-dk-si="contenedor"]');
    await hasta(() => !d().querySelector('[data-dk-acc][data-nombre="pixel-viejo"]'), 'Docker: contenedor borrado');
    await hasta(() => d().querySelector('[data-uso] span, .dk-uso span'), 'Docker: CPU y RAM de /estadisticas', 9000);
    const enlFrigate = [...d().querySelectorAll('.dk-enlace')].find((a) => /frigate/.test(a.textContent));
    enlFrigate.click();
    await hasta(() => d().querySelectorAll('.dk-l').length > 100, 'Docker: detalle con registros');
    ok(d().querySelector('.dk-term') && d().querySelector('.dk-term').disabled, 'Terminal: botón desactivado si el contenedor no está funcionando');
    ok(/Montajes/i.test(texto(w, '#dk')) && /Variables/i.test(texto(w, '#dk')), 'Docker: detalle con montajes y variables');
    ok(!/=/.test([...d().querySelectorAll('.dk-ficha')].filter((f) => /Variables/i.test(f.textContent)).map((f) => f.textContent).join('')), 'Docker: variables sin valores');
    escribir(w, '#dk-buscar', 'error');
    await hasta(() => d().querySelectorAll('.dk-log mark').length > 0 && / de /.test(texto(w, '#dk-cuenta')), 'Docker: buscar en registros');

    console.log('Terminal (S2b)');
    const verDetalle = async (nombre) => {
      w.location.hash = '#/docker';
      await hasta(() => [...d().querySelectorAll('.dk-fila .dk-enlace')].some((a) => a.textContent === nombre), `Terminal: «${nombre}» en la lista`);
      [...d().querySelectorAll('.dk-fila .dk-enlace')].find((a) => a.textContent === nombre).click();
      await hasta(() => d().querySelector('.dk-cab-acc') && texto(w, '#dk').includes(nombre), `Terminal: detalle de «${nombre}»`);
    };
    await verDetalle('crewdeck-agente-1');
    ok(!d().querySelector('.dk-term'), 'Terminal: sin botón en el contenedor de un agente');
    await verDetalle('forgejo');
    ok(d().querySelector('.dk-term') && !d().querySelector('.dk-term').disabled, 'Terminal: botón activo en un contenedor funcionando');
    // jsdom no dibuja xterm: un sustituto que guarda lo que llega y deja teclear.
    w.Terminal = class {
      constructor(o) { this.options = { ...o }; this.cols = 100; this.rows = 30; this.texto = ''; this.alDato = []; w.__term = this; }
      loadAddon() {} open(el) { el.innerHTML = '<div class="xterm"></div>'; } focus() {} dispose() { this.fuera = true; }
      write(x) { this.texto += typeof x === 'string' ? x : String.fromCharCode(...x); }
      onData(f) { this.alDato.push(f); } onBinary() {} hasSelection() { return false; } getSelection() { return ''; }
      paste(t) { this.teclear(t); } teclear(t) { this.alDato.forEach((f) => f(t)); }
    };
    w.FitAddon = { FitAddon: class { fit() {} proposeDimensions() { return { cols: 100, rows: 30 }; } } };
    const pedirPase = async (codigo) => {
      await hasta(() => d().querySelector('.tm [data-tm-form=pase] [name=codigo]'), 'Terminal: pide el código del segundo factor');
      escribir(w, '.tm [name=codigo]', codigo);
      clic(w, '.tm [data-tm-form=pase] [type=submit]');
    };
    clic(w, '.dk-term');
    await hasta(() => d().querySelector('.tm-fondo .tm[role=dialog][aria-modal=true]') && /Terminal de forgejo/.test(texto(w, '.tm-fondo .tm-barra h2')), 'Terminal: se abre el panel con el nombre del contenedor');
    ok(d().body.classList.contains('tm-abierta'), 'Terminal: la página de atrás no se desplaza');
    await pedirPase('000000');
    await hasta(() => /El código no es correcto/.test(texto(w, '.tm .error')), 'Terminal: código malo → «El código no es correcto»');
    // Sin la galleta en el WebSocket el servidor lo rechaza antes de abrir (el navegador solo ve 1006).
    await pedirPase('123456');
    await hasta(() => /No se pudo abrir la terminal/.test(texto(w, '.tm-fin')), 'Terminal: rechazada antes de abrir → «No se pudo abrir la terminal»', 6000);
    clic(w, '[data-tm=otra]');
    w.__ponGalleta();
    await pedirPase('123456');
    await hasta(() => w.__term && /Prueba: echo hola/.test(w.__term.texto), 'Terminal: abre el WebSocket y llega la salida', 6000);
    await hasta(() => /Conectada/.test(texto(w, '.tm-fondo .tm-estado')), 'Terminal: estado «Conectada»');
    ok(!d().querySelector('[data-tm=mas]').disabled && !d().querySelector('[data-tm=copiar]').disabled, 'Terminal: A+, A− y copiar activos');
    w.__term.teclear('echo hola\r');
    await hasta(() => /\r\nhola\r\n/.test(w.__term.texto), 'Terminal: «echo hola» responde «hola»');
    w.__term.teclear('stty size\r');
    await hasta(() => /30 100/.test(w.__term.texto), 'Terminal: manda {"tam":[cols,filas]} al abrir');
    const letra = w.__term.options.fontSize;
    clic(w, '[data-tm=mas]');
    ok(w.__term.options.fontSize === letra + 1 || w.__term.options.fontSize > letra, 'Terminal: A+ agranda la letra');
    w.__term.teclear('exit\r');
    await hasta(() => /La sesión terminó/.test(texto(w, '.tm-fin')) && d().querySelector('.tm-fin [data-tm=otra]'), 'Terminal: {"fin"} → «La sesión terminó» y «Abrir otra»');
    clic(w, '[data-tm=otra]');
    await hasta(() => d().querySelector('.tm [data-tm-form=pase]'), 'Terminal: «Abrir otra» vuelve a pedir el código');
    clic(w, '.tm-barra [data-tm=cerrar]');
    await hasta(() => !d().querySelector('.tm-fondo') && !d().body.classList.contains('tm-abierta'), 'Terminal: Cerrar quita el panel');
    const pz = await (await w.fetch('/api/terminal/pase')).json();
    ok(pz.abiertas === 0 && pz.max === 4, 'Terminal: no queda ninguna sesión abierta en el servidor');
    w.location.hash = '#/docker/imagenes';
    await hasta(() => d().querySelector('.dk-fila-img'), 'Docker: pestaña Imágenes');
    clic(w, '[data-dk-limpiar]');
    await hasta(() => d().querySelector('[data-dk-si="limpiar"]'), 'Docker: Limpiar pide confirmación');
    clic(w, '[data-dk-si="limpiar"]');
    await hasta(() => /liberaron/.test(texto(w, '.dk-liberado')), 'Docker: Limpiar muestra el espacio liberado');
    w.location.hash = '#/docker/volumenes';
    await hasta(() => d().querySelector('[data-dk-borrar="viejo_cache"]'), 'Docker: pestaña Volúmenes');
    clic(w, '[data-dk-borrar="viejo_cache"]');
    await hasta(() => d().querySelector('[data-dk-si="volumen"]'), 'Docker: borrar volumen pide su nombre');
    ok(d().querySelector('[data-dk-si="volumen"]').disabled, 'Docker: botón desactivado sin el nombre');
    escribir(w, '[data-dk-escribir]', 'viejo_cache');
    ok(!d().querySelector('[data-dk-si="volumen"]').disabled, 'Docker: botón activo con el nombre');
    clic(w, '[data-dk-si="volumen"]');
    await hasta(() => !d().querySelector('[data-dk-borrar="viejo_cache"]'), 'Docker: volumen borrado');
    w.location.hash = '#/docker/redes';
    await hasta(() => d().querySelector('.dk-tabla, .vacia') && /bridge/.test(texto(w, '#dk')), 'Docker: pestaña Redes');
    w.location.hash = '#/docker/proyectos';
    await hasta(() => d().querySelector('.dk-fila-proy'), 'Docker: pestaña Proyectos');
    ok(/Fuera de Crewdeck/.test(texto(w, '#dk')), 'Docker: proyectos no gestionados aparte');
    w.location.hash = '#/docker/proyectos/mooi';
    await hasta(() => d().querySelector('#dk-p-editor') && d().querySelector('#dk-p-editor').value.length > 10, 'Docker: editor del compose');
    const nVer = d().querySelectorAll('#dk-p-versiones [data-dk-v="volver"]').length;
    escribir(w, '#dk-p-editor', d().querySelector('#dk-p-editor').value + '\n# prueba\n');
    await hasta(() => !d().querySelector('#dk-p-sucio').classList.contains('oculto'), 'Docker: aviso de cambios sin guardar');
    clic(w, '[data-dk-p="aplicar"]');
    await hasta(() => /guard/i.test(texto(w, '#dk')), 'Docker: Aplicar pide guardar antes');
    clic(w, '#dk-p-guardar');
    await hasta(() => d().querySelectorAll('#dk-p-versiones [data-dk-v="volver"]').length > nVer, 'Docker: Guardar crea versión');
    clic(w, '[data-dk-p="aplicar"]');
    await hasta(() => d().querySelector('#dk-p-salida') && texto(w, '#dk-p-salida').length > 5, 'Docker: salida de compose al aplicar', 6000);
    await hasta(() => d().querySelector('[data-dk-p="actualizar"]:not([disabled])'), 'Docker: botones libres tras aplicar', 6000);
    clic(w, '[data-dk-p="actualizar"]');
    await hasta(() => d().querySelector('[data-dk-p="volver"]'), 'Docker: «Volver a la anterior» tras actualizar', 6000);
    w.location.hash = '#/inicio';

    console.log('Respaldo');
    if (typeof w.File.prototype.text !== 'function') w.Blob.prototype.text = function () { return new Promise((r) => { const fr = new w.FileReader(); fr.onload = () => r(fr.result); fr.readAsText(this); }); };
    const ponArchivo = (win, sel, datos, nombre) => Object.defineProperty(win.document.querySelector(sel), 'files', { value: [new win.File([datos], nombre)], configurable: true });
    w.location.hash = '#/ajustes';
    await hasta(() => d().querySelector('#f-respaldo'), 'Respaldo: sección en Ajustes para el administrador');
    ok(d().querySelector('#f-respaldo [name=chats]').checked && !d().querySelector('#f-respaldo [name=adjuntos]').checked, 'Respaldo: chats sí y adjuntos no, de entrada');
    ok(/nadie puede recuperarla/.test(texto(w, '#f-respaldo .rs-alerta')), 'Respaldo: avisa que la contraseña no se recupera');
    escribir(w, '#f-respaldo [name=contrasena]', 'corta'); escribir(w, '#f-respaldo [name=repetir]', 'corta');
    clic(w, '#f-respaldo button[type=submit]');
    await hasta(() => /al menos 10/.test(texto(w, '#f-respaldo .error')), 'Respaldo: pide al menos 10 caracteres');
    escribir(w, '#f-respaldo [name=contrasena]', 'frase del respaldo'); escribir(w, '#f-respaldo [name=repetir]', 'frase del otro');
    clic(w, '#f-respaldo button[type=submit]');
    await hasta(() => /no coinciden/.test(texto(w, '#f-respaldo .error')), 'Respaldo: las dos contraseñas deben coincidir');
    escribir(w, '#f-respaldo [name=repetir]', 'frase del respaldo');
    clic(w, '#f-respaldo button[type=submit]');
    await hasta(() => /Preparando/.test(texto(w, '#f-respaldo button[type=submit]')), 'Respaldo: «Preparando…» mientras tanto');
    await hasta(() => d().querySelector('#rs-bajar'), 'Respaldo: enlace para descargar', 6000);
    const enlace = d().querySelector('#rs-bajar').getAttribute('href');
    ok(/^\/api\/respaldo\/descargas\/[0-9a-f]+$/.test(enlace) && d().querySelector('#rs-bajar').hasAttribute('download'), 'Respaldo: enlace normal a /api/respaldo/descargas/{id}');
    ok(d().querySelectorAll('#rs-listo .rs-avisos li').length === 3 && /mooi/.test(texto(w, '#rs-listo')), 'Respaldo: enseña el resumen y los avisos');
    ok(d().querySelector('#f-respaldo [name=contrasena]').value === '', 'Respaldo: borra la contraseña del formulario');
    const bajada = await w.fetch(enlace);
    const paquete = Buffer.from(await bajada.arrayBuffer());
    darPaquete(paquete);
    ok(bajada.status === 200 && /\.crewdeck/.test(bajada.headers.get('content-disposition') || '') && paquete.length > 20, 'Respaldo: la descarga trae el archivo .crewdeck');
    ok(d().querySelector('#rs-chats').getAttribute('href') === '/api/salas/exportar', 'Respaldo: «Exportar todos los chats»');

    await hasta(() => d().querySelector('#f-rs-git'), 'git: formulario sin configurar');
    ok(/nunca incluye contraseñas, tokens ni cuentas/.test(texto(w, '#rs-git')), 'git: nota fija de lo que no lleva');
    escribir(w, '#f-rs-git [name=url]', 'https://forgejo.ejemplo/lucas/respaldo'); escribir(w, '#f-rs-git [name=usuario]', 'lucas');
    escribir(w, '#f-rs-git [name=cada_horas]', '200');
    clic(w, '#f-rs-git button[type=submit]');
    await hasta(() => /168/.test(texto(w, '#f-rs-git .error')), 'git: frecuencia de 1 a 168 horas');
    escribir(w, '#f-rs-git [name=cada_horas]', '6'); escribir(w, '#f-rs-git [name=token]', 'malo');
    clic(w, '#f-rs-git button[type=submit]');
    await hasta(() => texto(w, '#f-rs-git .error').length > 5 && !d().querySelector('#f-rs-git button[type=submit]').disabled, 'git: token malo, error de la API', 6000);
    escribir(w, '#f-rs-git [name=token]', 'bueno-1234');
    // Segunda copia (2027-01-01): el Forgejo de este Crewdeck con un botón; sin token no se guarda.
    escribir(w, '#f-rs-git [name=url2]', 'https://github.com/lucas/respaldo');
    clic(w, '#f-rs-git button[type=submit]');
    await hasta(() => /token de la segunda/.test(texto(w, '#f-rs-git .error')), 'git: la segunda copia pide su token');
    clic(w, '#f-rs-git [data-rs="forgejo"][data-cual="2"]');
    await hasta(() => /crewdeck-respaldo/.test(d().querySelector('#f-rs-git [name=url2]').value), 'git: «Usar el Forgejo de este Crewdeck» rellena la segunda copia');
    clic(w, '#f-rs-git button[type=submit]');
    await hasta(() => d().querySelector('#rs-git [data-rs="ahora"]'), 'git: destino guardado', 6000);
    ok(/crewdeck-respaldo/.test(texto(w, '#rs-git dl')), 'git: el resumen muestra la segunda copia');
    ok(/Cada 6 horas/.test(texto(w, '#rs-git-chip')) && /forgejo\.ejemplo/.test(texto(w, '#rs-git dl')), 'git: muestra destino y frecuencia');
    ok(!/bueno-1234/.test(d().body.innerHTML), 'git: el token no aparece en la página');
    clic(w, '#rs-git [data-rs="ahora"]');
    await hasta(() => /Subido \(commit/.test(texto(w, '#rs-git-ult')), 'git: «Respaldar ahora» sube un commit', 6000);
    ok(/Segunda copia al día/.test(texto(w, '#rs-git-ult')), 'git: también sube a la segunda copia');
    ok(d().querySelectorAll('#rs-git-ult .rs-avisos li').length >= 1, 'git: avisos del último resultado');
    clic(w, '#rs-git [data-rs="ahora"]');
    await hasta(() => /Sin cambios/.test(texto(w, '#rs-git-ult')), 'git: la segunda vez, sin cambios', 6000);
    clic(w, '#rs-git [data-rs="cambiar"]');
    await hasta(() => d().querySelector('#f-rs-git [name=token]') && /conserva/.test(d().querySelector('#f-rs-git [name=token]').placeholder), 'git: Cambiar conserva el token si no se escribe');
    ok(d().querySelector('#f-rs-git [name=url]').value === 'https://forgejo.ejemplo/lucas/respaldo', 'git: Cambiar trae la dirección');
    clic(w, '#rs-git [data-rs="cancelar"]');
    await hasta(() => d().querySelector('#rs-git [data-rs="quitar"]'), 'git: Cancelar vuelve al resumen');
    w.confirm = () => true;
    clic(w, '#rs-git [data-rs="quitar"]');
    await hasta(() => d().querySelector('#f-rs-git') && /Sin configurar/.test(texto(w, '#rs-git-chip')), 'git: Quitar');

    clic(w, '#rs-abrir');
    await hasta(() => d().querySelector('#f-rs-archivo'), 'Restaurar en Ajustes: archivo cifrado');
    clic(w, '#rs-tab-git');
    await hasta(() => d().querySelector('#f-rs-desde-git') && d().querySelector('#rs-tab-git').getAttribute('aria-selected') === 'true', 'Restaurar en Ajustes: pestaña git');
    escribir(w, '#f-rs-desde-git [name=url]', 'https://forgejo.ejemplo/lucas/respaldo'); escribir(w, '#f-rs-desde-git [name=usuario_git]', 'lucas');
    escribir(w, '#f-rs-desde-git [name=token]', 'bueno-1234'); escribir(w, '#f-rs-desde-git [name=usuario]', 'lucas');
    escribir(w, '#f-rs-desde-git [name=contrasena]', 'contraseña nueva'); escribir(w, '#f-rs-desde-git [name=repetir]', 'contraseña nueva');
    clic(w, '#f-rs-desde-git button[type=submit]');
    await hasta(() => /vacío/.test(texto(w, '#f-rs-desde-git .error')), 'Restaurar en Ajustes: con cosas, el 409 lo explica', 6000);

    console.log('Chat: exportar e importar todo');
    const todo = await pide('GET', '/api/salas/exportar');
    ok(todo.formato === 'crewdeck-chats-1' && todo.mensajes.length > 0 && Object.keys(todo.canales).length > 0, 'Exportar todos los chats: formato crewdeck-chats-1');
    w.location.hash = '#/chat';
    await hasta(() => d().querySelector('#ch-exportar-todo'), 'Chat: botón «Exportar todos»');
    ok(d().querySelector('#ch-exportar-todo').getAttribute('href') === '/api/salas/exportar', 'Chat: «Exportar todos» apunta a /api/salas/exportar');
    clic(w, '[data-ch="importar"]');
    await hasta(() => d().querySelector('.bk-capa form[data-ch-form=importar]'), 'Chat: abre Importar');
    ponArchivo(w, 'form[data-ch-form=importar] input[name=archivo]', JSON.stringify(todo), 'crewdeck-chats.json');
    escribir(w, 'form[data-ch-form=importar] input[name=nombre]', 'Copia');
    clic(w, 'form[data-ch-form=importar] button[type=submit]');
    await hasta(() => /Entraron/.test(texto(w, 'form[data-ch-form=importar] .ch-imp-res')), 'Chat: importa el archivo de «Exportar todos»', 6000);
    const ls = await pide('GET', '/api/salas');
    const nombresS = (ls.salas || ls).map((s) => s.nombre);
    ok(nombresS.filter((n) => n.startsWith('Copia · ')).length === Object.keys(todo.canales).length, 'Chat: una sala nueva por cada sala exportada');

    console.log('Discos (S3a lista y S3b acciones)');
    w.location.hash = '#/inicio';
    await hasta(() => d().querySelector('#t-discos') && d().querySelector('a.enlace[href="#/discos"]'), 'Inicio: «Ver discos» en Almacenamiento');
    w.location.hash = '#/discos';
    await hasta(() => d().querySelectorAll('.dc-disco').length === 7, 'Discos: una tarjeta por disco', 6000);
    ok(texto(w, '#titulo') === 'Discos' && !d().querySelector('.dc-nota'), 'Discos: con ayudante y smart no hay nota de «llegan pronto»');
    const nv = d().querySelector('[data-disco="nvme0n1"]');
    ok(nv.querySelector('use').getAttribute('href') === '#d-nvme' && /Sistema/.test(nv.querySelector('.dc-chips').textContent), 'Discos: icono NVMe y chip «Sistema»');
    ok(!/NVMe · NVMe/.test(nv.querySelector('.dc-tit small').textContent), 'Discos: no repite la clase y la conexión');
    ok(nv.querySelectorAll(':scope > .dc-parts > .dc-part').length === 3 && /Aquí está el sistema/.test(nv.textContent) && /intercambio/.test(nv.textContent), 'Discos: particiones del sistema protegidas con su razón');
    ok(/38/.test(nv.querySelector('.barra').getAttribute('aria-valuenow')), 'Discos: barra de uso usado / montado');
    ok(!nv.querySelector('[data-dc-formatear]') && !nv.querySelector('[data-dc-montar]') && !nv.querySelector('[data-dc-desmontar]') && nv.querySelector('[data-dc-salud]'), 'Discos: el protegido no ofrece Formatear ni Montar, solo Salud');
    const hd = d().querySelector('[data-disco="sda"]');
    ok(/Datos de Crewdeck/.test(hd.querySelector('.dc-chips').textContent) && /Aquí están los datos de Crewdeck/.test(hd.textContent) && hd.querySelectorAll('.dc-prot').length === 1, 'Discos: HDD con datos de Crewdeck y una partición libre');
    ok(!hd.querySelector('[data-dc-formatear]') && !hd.querySelector('[data-dc-desmontar]'), 'Discos: no desmonta lo que no montó Crewdeck (/mnt/peliculas)');
    const lv = d().querySelector('[data-disco="sdb"]');
    ok(lv.querySelectorAll('.dc-parts .dc-parts .dc-parts .dc-part').length === 1 && /LVM/.test(lv.textContent) && /Cifrado/.test(lv.textContent) && /\/srv\/vms/.test(lv.textContent), 'Discos: cifrado → LVM anidados');
    ok(lv.querySelector('[data-dc-formatear]').disabled && /desmonta antes/.test(lv.querySelector('.dc-acc').textContent) && !lv.querySelector('[data-dc-montar]'), 'Discos: con algo montado, Formatear desactivado y explicado; LUKS y LVM no se montan');
    const us = d().querySelector('[data-disco="sdc"]');
    ok(/Extraíble/.test(us.textContent) && /Sin montar/.test(us.textContent) && /Nada montado/.test(us.textContent), 'Discos: USB extraíble sin montar');
    ok(us.innerHTML.includes('&lt;USB&gt;'), 'Discos: el modelo va escapado');
    const sd = d().querySelector('[data-disco="mmcblk0"]');
    ok(/Solo lectura/.test(sd.textContent) && !sd.querySelector('[data-dc-formatear]'), 'Discos: tarjeta SD de solo lectura sin Formatear');
    sd.querySelector('[data-dc-montar]').click();
    await hasta(() => sd.querySelector('form[data-dc-form="montar"]'), 'Montar: el disco sin particiones (vfat) se puede montar');
    ok(sd.querySelector('[name=escribir]').disabled && /solo lectura/.test(sd.querySelector('.dc-form .dc-pista').textContent), 'Montar: en un disco de solo lectura no deja escribir');
    sd.querySelector('[data-dc-cancelar]').click();
    ok(sd.querySelector('.dc-panel').hidden, 'Montar: Cancelar cierra el diálogo');

    // Desmontar algo en uso → 409
    const ud = d().querySelector('[data-disco="sdd"]');
    ok(/\/mnt\/crewdeck\/respaldos-usb/.test(ud.querySelector('.dc-montado .chip').textContent), 'Desmontar: lo montado por Crewdeck va como chip con su punto');
    ok(ud.querySelectorAll('[data-dc-desmontar]').length === 1, 'Desmontar: un punto repetido por lsblk sale una sola vez');
    ud.querySelector('[data-dc-desmontar]').click();
    await hasta(() => /Está en uso/.test(texto(w, '#aviso')), 'Desmontar: 409 «Está en uso» se avisa');
    ok(!d().querySelector('[data-disco="sdd"] [data-dc-desmontar]').disabled, 'Desmontar: tras el error se puede volver a intentar');

    // Formatear vdb con doble confirmación
    let vd = d().querySelector('[data-disco="vdb"]');
    ok(/Vacío/.test(vd.textContent) && !vd.querySelector('[data-dc-formatear]').disabled, 'Formatear: el disco vacío lo ofrece');
    vd.querySelector('[data-dc-formatear]').click();
    await hasta(() => vd.querySelector('form[data-dc-form="formatear"]'), 'Formatear: abre el diálogo');
    const ff = () => d().querySelector('form[data-dc-form="formatear"]');
    ok(/Se borra todo lo que hay en el disco/.test(ff().querySelector('.dc-peligro').textContent), 'Formatear: aviso grande en rojo');
    ok(ff().querySelectorAll('[name=fs]').length === 4 && ff().querySelector('[name=fs]:checked').value === 'ext4' && /Windows o Mac/.test(ff().textContent) && /Linux/.test(ff().textContent), 'Formatear: solo los formatos que hay, ext4 elegido y explicados');
    const fin = () => ff().querySelector('[data-dc-final]');
    ok(fin().disabled, 'Formatear: el botón final empieza desactivado');
    escribir(w, 'form[data-dc-form="formatear"] [name=confirmar]', 'vd');
    ok(fin().disabled, 'Formatear: con el nombre incompleto sigue desactivado');
    escribir(w, 'form[data-dc-form="formatear"] [name=confirmar]', 'vdb');
    ok(!fin().disabled, 'Formatear: con el nombre exacto se activa');
    escribir(w, 'form[data-dc-form="formatear"] [name=etiqueta]', 'pruebas');
    fin().click();
    await hasta(() => /contraseña/.test(texto(w, 'form[data-dc-form="formatear"] .error')), 'Formatear: sin contraseña la pide');
    escribir(w, 'form[data-dc-form="formatear"] [name=contrasena]', 'equivocada');
    fin().click();
    await hasta(() => /no es correcta/.test(texto(w, 'form[data-dc-form="formatear"] .error')) && !ff().hidden, 'Formatear: contraseña mala (403) se muestra', 6000);
    ok(ff().querySelector('[name=contrasena]').value === '', 'Formatear: borra la contraseña tras el error');
    escribir(w, 'form[data-dc-form="formatear"] [name=contrasena]', 'una frase nueva');
    fin().click();
    await hasta(() => /Formateando vdb en ext4/.test(texto(w, '[data-disco="vdb"] .dc-curso')), 'Formatear: estado en curso mientras formatea');
    ok([...d().querySelectorAll('.dc-acc button')].every((b) => b.disabled), 'Formatear: mientras tanto no deja lanzar otras acciones');
    await hasta(() => /vdb1/.test(texto(w, '[data-disco="vdb"]')) && /pruebas/.test(texto(w, '[data-disco="vdb"]')), 'Formatear: termina y aparece vdb1 con su etiqueta', 8000);
    ok(/Listo: vdb formateado en ext4/.test(texto(w, '#aviso')), 'Formatear: aviso de listo');

    // Montar vdb1 con escritura
    vd = d().querySelector('[data-disco="vdb"]');
    vd.querySelector('[data-dc-montar]').click();
    await hasta(() => vd.querySelector('form[data-dc-form="montar"]'), 'Montar: abre el diálogo');
    const fm = () => d().querySelector('form[data-dc-form="montar"]');
    ok(fm().querySelector('[name=nombre]').value === 'pruebas' && /\/mnt\/crewdeck\/pruebas/.test(texto(w, '[data-dc-punto]')), 'Montar: nombre sugerido de la etiqueta y punto de montaje');
    ok(!fm().querySelector('[name=escribir]').checked && fm().querySelector('[name=al_arrancar]').checked, 'Montar: «Permitir escribir» apagado y «al arrancar» encendido por defecto');
    escribir(w, 'form[data-dc-form="montar"] [name=nombre]', 'mal nombre');
    ok(/mal nombre/.test(texto(w, '[data-dc-punto]')), 'Montar: el punto se actualiza al escribir');
    fm().querySelector('button[type=submit]').click();
    await hasta(() => /letras, números/.test(texto(w, 'form[data-dc-form="montar"] .error')), 'Montar: nombre no válido se avisa sin llamar al servidor');
    escribir(w, 'form[data-dc-form="montar"] [name=nombre]', 'respaldos-usb');
    fm().querySelector('button[type=submit]').click();
    await hasta(() => /ocupada/.test(texto(w, 'form[data-dc-form="montar"] .error')), 'Montar: carpeta ocupada (409) se muestra');
    escribir(w, 'form[data-dc-form="montar"] [name=nombre]', 'pruebas');
    fm().querySelector('[name=escribir]').click();
    fm().querySelector('button[type=submit]').click();
    await hasta(() => /\/mnt\/crewdeck\/pruebas/.test(texto(w, '[data-disco="vdb"] .dc-montado')), 'Montar: montado, con chip y Desmontar');
    ok(!/solo lectura/.test(texto(w, '#aviso')) && d().querySelector('[data-disco="vdb"] [data-dc-formatear]').disabled, 'Montar: con escritura; y ya no deja formatear');
    clic(w, '[data-disco="vdb"] [data-dc-desmontar]');
    await hasta(() => !d().querySelector('[data-disco="vdb"] [data-dc-desmontar]') && /Sin montar/.test(texto(w, '[data-disco="vdb"]')), 'Desmontar: vuelve a «Sin montar»');

    // Salud
    clic(w, '[data-disco="sda"] [data-dc-salud]');
    await hasta(() => /Sectores reasignados/.test(texto(w, '[data-disco="sda"] .dc-salud')), 'Salud: abre la salud del disco');
    const sa = texto(w, '[data-disco="sda"] .dc-salud');
    ok(/Bien/.test(sa) && /38 °C/.test(sa) && /años/.test(sa) && /reserva/.test(sa) && /no pudo leer/.test(sa) && /cabezal/.test(sa), 'Salud: lenguaje sencillo (veredicto, temperatura, horas, sectores explicados)');
    ok(d().querySelector('[data-disco="sda"] .dc-s-fila.aviso'), 'Salud: los reasignados se marcan como aviso');
    clic(w, '[data-disco="sdb"] [data-dc-salud]');
    await hasta(() => /Tiene problemas/.test(texto(w, '[data-disco="sdb"] .dc-salud')), 'Salud: disco que falla');
    ok(d().querySelector('[data-disco="sda"] .dc-panel').hidden, 'Salud: abrir otro cierra el anterior');
    clic(w, '[data-disco="nvme0n1"] [data-dc-salud]');
    await hasta(() => /Desgaste/.test(texto(w, '[data-disco="nvme0n1"] .dc-salud')), 'Salud: NVMe con desgaste');
    clic(w, '[data-disco="vdb"] [data-dc-salud]');
    await hasta(() => /no informa su salud/.test(texto(w, '[data-disco="vdb"] .dc-salud')), 'Salud: disco virtual sin SMART');

    console.log('Equipos (S4a)');
    w.location.hash = '#/ajustes';
    await hasta(() => d().querySelector('#aj-equipos') && d().querySelector('.ajustes a[href="#/equipos"]'), 'Ajustes: sección «Equipos y terminal» con enlace');
    w.location.hash = '#/equipos';
    await hasta(() => texto(w, '#titulo') === 'Equipos' && d().querySelectorAll('.eq-equipo').length === 1 && /nas-casa/.test(texto(w, '.eq-equipo h3')), 'Equipos: lista con el equipo ya vinculado');
    ok(d().querySelector('.eq-este [name=usuario]') && /no guarda la contraseña/.test(texto(w, '.eq-este')), 'Equipos: tarjeta para vincular este servidor');
    ok(d().querySelector('#eq-nuevo').hidden, 'Equipos: «Vincular equipo» empieza cerrado');
    clic(w, '[data-eq=nuevo]');
    ok(!d().querySelector('#eq-nuevo').hidden && d().querySelector('[data-eq=nuevo]').getAttribute('aria-expanded') === 'true', 'Equipos: se abre el formulario');
    const fq = (k, v) => escribir(w, `#eq-nuevo [name=${k}]`, v);
    const enviarEq = () => clic(w, '#eq-nuevo [type=submit]');
    enviarEq();
    await hasta(() => /Ponle un nombre/.test(texto(w, '#eq-nuevo .error')), 'Vincular: pide el nombre');
    fq('nombre', 'NAS'); fq('host', 'nas local'); enviarEq();
    await hasta(() => /dirección del equipo/.test(texto(w, '#eq-nuevo .error')), 'Vincular: dirección no válida');
    fq('host', 'nas.local'); fq('usuario', 'Lucas'); enviarEq();
    await hasta(() => /como en Linux/.test(texto(w, '#eq-nuevo .error')), 'Vincular: usuario de Linux en minúsculas');
    fq('usuario', 'lucas'); fq('contrasena', 'mala'); enviarEq();
    await hasta(() => d().querySelector('#eq-nuevo [type=submit]').disabled, 'Vincular: botón ocupado mientras conecta');
    await hasta(() => /Usuario o contraseña incorrectos/.test(texto(w, '#eq-nuevo .error')), 'Vincular: contraseña mala', 4000);
    fq('host', 'lejos.local'); fq('contrasena', 'x'); enviarEq();
    await hasta(() => /No se pudo llegar/.test(texto(w, '#eq-nuevo .error')), 'Vincular: equipo que no responde', 4000);
    ok(d().querySelector('#eq-nuevo .eq-llave').hidden, 'Vincular: la llave solo sale cuando hace falta');
    fq('host', 'solollave.local'); fq('contrasena', 'x'); enviarEq();
    await hasta(() => /no acepta contraseñas/.test(texto(w, '#eq-nuevo .error')) && /authorized_keys/.test(texto(w, '#eq-nuevo .eq-llave')), 'Vincular: «no acepta contraseñas» muestra la llave y la orden', 4000);
    ok(d().querySelectorAll('#eq-nuevo [data-eq-copiar]').length === 2 && /Copiar llave/.test(texto(w, '#eq-nuevo .eq-llave')) && /ssh-ed25519 /.test(texto(w, '#eq-nuevo .eq-llave')), 'Vincular: «Copiar orden» y «Copiar llave»');
    const eqDe = (n) => [...d().querySelectorAll('.eq-equipo')].find((a) => a.querySelector('h3').textContent === n);
    clic(w, '#eq-nuevo [data-eq-f=sin]');
    await hasta(() => d().querySelectorAll('.eq-equipo').length === 2, 'Vincular: sin contraseña, queda vinculado', 4000);
    const nas = eqDe('NAS');
    ok(/NAS/.test(nas.querySelector('h3').textContent) && /lucas@solollave\.local/.test(nas.textContent) && /SHA256:/.test(nas.querySelector('.eq-datos').textContent), 'Equipos: nombre, usuario@dirección y huella');
    ok(nas.querySelector(`a[href="#/terminal/${nas.dataset.eqId}"]`), 'Equipos: botón Terminal lleva a su pestaña');
    ok(d().querySelector('#eq-nuevo').hidden && d().activeElement === nas.querySelector('h3'), 'Equipos: tras vincular, el foco va a la tarjeta nueva');
    clic(w, '[data-eq=nuevo]');
    fq('nombre', 'NAS'); fq('host', 'otro.local'); fq('usuario', 'lucas'); fq('contrasena', 'x'); enviarEq();
    await hasta(() => /Ya hay un equipo llamado/.test(texto(w, '#eq-nuevo .error')), 'Vincular: nombre repetido', 4000);
    fq('nombre', 'Viejo'); fq('host', 'cae.local'); fq('puerto', '2222'); fq('contrasena', 'x'); enviarEq();
    await hasta(() => d().querySelectorAll('.eq-equipo').length === 3, 'Vincular: segundo equipo', 4000);
    ok(/lucas@cae\.local:2222/.test(eqDe('Viejo').textContent), 'Equipos: el puerto sale si no es 22');
    eqDe('NAS').querySelector('[data-eq=probar]').click();
    await hasta(() => /Conecta bien \(\d+ ms\)/.test(eqDe('NAS').querySelector('.eq-res').textContent) && /Linux/.test(eqDe('NAS').querySelector('.eq-salida').textContent), 'Probar: conecta, con el tiempo y la salida', 4000);
    eqDe('Viejo').querySelector('[data-eq=probar]').click();
    await hasta(() => /No se pudo llegar/.test(eqDe('Viejo').querySelector('.eq-res').textContent), 'Probar: si falla, lo dice', 4000);
    eqDe('Viejo').querySelector('[data-eq=quitar]').click();
    ok(!eqDe('Viejo').querySelector('.eq-panel').hidden && /authorized_keys/.test(eqDe('Viejo').querySelector('.eq-panel').textContent) && d().activeElement === eqDe('Viejo').querySelector('[data-eq=no-quitar]'), 'Quitar: pide confirmar y explica qué hace');
    eqDe('Viejo').querySelector('[data-eq=no-quitar]').click();
    ok(eqDe('Viejo').querySelector('.eq-panel').hidden && d().activeElement === eqDe('Viejo').querySelector('[data-eq=quitar]'), 'Quitar: Cancelar lo cierra');
    eqDe('Viejo').querySelector('[data-eq=quitar]').click();
    eqDe('Viejo').querySelector('[data-eq=si-quitar]').click();
    await hasta(() => !eqDe('Viejo') && /Bórrala a mano/.test(texto(w, '#eq-nota')), 'Quitar: si no llega, deja la nota para borrar la llave a mano', 4000);
    escribir(w, '.eq-este [name=contrasena]', 'buena'); clic(w, '.eq-este [type=submit]');
    await hasta(() => !d().querySelector('.eq-este') && eqDe('crewdeck-vm') && /Este servidor/.test(eqDe('crewdeck-vm').textContent), 'Este servidor: vinculado y con su chip', 4000);
    ok(d().querySelector('.eq-equipo').querySelector('h3').textContent === 'crewdeck-vm', 'Equipos: este servidor va primero');
    clic(w, '[data-eq=llave]');
    await hasta(() => /ssh-ed25519 /.test(texto(w, '.eq-llave-sec .eq-llave')) && !d().querySelector('.eq-llave-sec [data-eq-f=sin]'), 'Llave de Crewdeck: se puede ver y copiar');

    console.log('Terminal del servidor (S4a)');
    const idNas = eqDe('NAS').dataset.eqId, idLocal = eqDe('crewdeck-vm').dataset.eqId;
    w.location.hash = '#/terminal';
    await hasta(() => d().querySelectorAll('.tp-pestanas [role=tab]').length === 3, 'Terminal: una pestaña por equipo');
    const tabsT0 = [...d().querySelectorAll('.tp-pestanas [role=tab]')];
    const tabsT = [tabsT0[0], d().querySelector(`#tp-t-${idNas}`)];
    ok(/crewdeck-vm/.test(tabsT[0].textContent) && tabsT[0].getAttribute('aria-selected') === 'true' && tabsT0.slice(1).every((b) => b.getAttribute("aria-selected") === "false"), 'Terminal: este servidor primero y elegido');
    ok(w.location.hash === `#/terminal/${idLocal}`, 'Terminal: la dirección lleva el equipo');
    await hasta(() => d().querySelector(`#tp-p-${idLocal} .tm-incrustada .tm[role=region]`) && /admin@crewdeck-vm/.test(texto(w, `#tp-p-${idLocal} .tm-barra h2`)), 'Terminal: incrustada en la página, sin panel encima');
    ok(!d().querySelector('.tm-fondo') && !d().body.classList.contains('tm-abierta') && !d().querySelector(`#tp-p-${idLocal} [data-tm=cerrar]`), 'Terminal: sin «Cerrar» ni fondo modal');
    w.__ponGalleta();
    w.__term = null;
    await hasta(() => d().querySelector(`#tp-p-${idLocal} [data-tm-form=pase]`), 'Terminal: pide confirmar antes de abrir');
    const codT = d().querySelector(`#tp-p-${idLocal} [data-tm-form=pase] [name=codigo]`);
    if (codT) escribir(w, `#tp-p-${idLocal} [name=codigo]`, '123456'); else escribir(w, `#tp-p-${idLocal} [name=contrasena]`, 'frase larga');
    clic(w, `#tp-p-${idLocal} [data-tm-form=pase] [type=submit]`);
    await hasta(() => w.__term && /admin@crewdeck-vm\x1b\[0m:/.test(w.__term.texto), 'Terminal: entra por SSH como el usuario vinculado', 6000);
    const termLocal = w.__term;
    await hasta(() => tabsT[0].classList.contains('viva'), 'Terminal: la pestaña marca la sesión abierta');
    termLocal.teclear('whoami\r');
    await hasta(() => /\r\nadmin\r\n/.test(termLocal.texto), 'Terminal: «whoami» responde el usuario');
    tabsT[1].click();
    ok(tabsT[1].getAttribute('aria-selected') === 'true' && d().querySelector(`#tp-p-${idLocal}`).hidden && !d().querySelector(`#tp-p-${idNas}`).hidden, 'Terminal: cambia de pestaña');
    ok(w.location.hash === `#/terminal/${idNas}` && !termLocal.fuera, 'Terminal: cambiar de pestaña no corta la otra sesión');
    await hasta(() => /lucas@NAS/.test(texto(w, `#tp-p-${idNas} .tm-barra h2`)), 'Terminal: la del NAS se crea al elegirla');
    tabsT[1].dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Home', bubbles: true }));
    ok(tabsT[0].getAttribute('aria-selected') === 'true', 'Terminal: flechas para cambiar de pestaña');
    clic(w, `#tp-p-${idLocal} [data-tm=desconectar]`);
    await hasta(() => termLocal.fuera && d().querySelector(`#tp-p-${idLocal} [data-tm-form=pase]`) && !tabsT[0].classList.contains('viva'), 'Terminal: «Desconectar» cierra la sesión y deja abrir otra');
    w.location.hash = '#/inicio';
    await hasta(() => !d().querySelector('.tm-incrustada'), 'Terminal: al salir de la página no queda ninguna');
    w.location.hash = `#/terminal/${idNas}`;
    await hasta(() => d().querySelector(`#tp-t-${idNas}`) && d().querySelector(`#tp-t-${idNas}`).getAttribute('aria-selected') === 'true', 'Terminal: #/terminal/<id> abre esa pestaña');
    w.location.hash = '#/equipos';
    await hasta(() => eqDe('crewdeck-vm'), 'Equipos: otra vez la lista');
    eqDe('crewdeck-vm').querySelector('[data-eq=quitar]').click();
    eqDe('crewdeck-vm').querySelector('[data-eq=si-quitar]').click();
    await hasta(() => !eqDe('crewdeck-vm') && d().querySelector('.eq-este'), 'Quitar este servidor: vuelve la tarjeta para vincularlo', 4000);
    w.location.hash = '#/terminal';
    await hasta(() => d().querySelector('#tp-t-este') && d().querySelector('#tp-p-este [name=usuario]'), 'Terminal: sin vincular, la pestaña de este servidor ofrece vincularlo');
    escribir(w, '#tp-p-este [name=usuario]', 'crewdeck');
    clic(w, '#tp-p-este [type=submit]');
    await hasta(() => /Escribe la contraseña/.test(texto(w, '#tp-p-este .error')) && d().querySelector('#tp-p-este [data-eq-f=sin]'), 'Terminal: pide la contraseña o la llave');
    clic(w, '#tp-p-este [data-eq-f=sin]');
    await hasta(() => !d().querySelector('#tp-t-este') && d().querySelector('.tp-pestanas [role=tab][aria-selected=true]') && /crewdeck@crewdeck-vm/.test(texto(w, '.tp-panel:not([hidden]) .tm-barra h2')), 'Terminal: vinculado sin contraseña, abre su terminal', 6000);

    console.log('Archivos (S4b)');
    const AK = () => d().querySelector('#ar');
    const arItem = (n) => [...d().querySelectorAll('#ar .cuadro')].find((x) => x.querySelector('.nom').textContent === n);
    const arNombres = () => [...d().querySelectorAll('#ar .cuadro .nom')].map((x) => x.textContent);
    const arMenu = () => d().querySelector('#ar .menu-ctx');
    let respConfirm = true, preguntas = [];
    w.confirm = (t) => { preguntas.push(t); return respConfirm; };
    w.localStorage.removeItem('crewdeck.ar.vista');
    w.location.hash = '#/archivos';
    await hasta(() => arItem('Fotos'), 'Archivos: abre la primera fuente que existe (datos)', 6000);
    ok(/Discos/.test(texto(w, '#ar .fuentes')) && /Carpetas/.test(texto(w, '#ar .fuentes')) && /612 GB libres/.test(texto(w, '[data-ar-fuente="disco:datos"]')), 'Archivos: fuentes agrupadas con el espacio libre');
    ok(d().querySelector('[data-ar-fuente="disco:datos"]').getAttribute('aria-current') === 'true' && d().querySelector('#ar .fuente-barra .barra i'), 'Archivos: fuente actual marcada y barra de uso del disco');
    ok(/solo lectura/.test(texto(w, '[data-ar-fuente="carpeta:1"]')) && /no existe/.test(texto(w, '[data-ar-fuente="carpeta:2"]')), 'Archivos: carpetas de solo lectura y que no existen');
    ok(d().querySelector('#ar .cuadros') && arNombres().slice(0, 5).join() === 'Documentos,Fotos,Musica,Vacía,Videos', 'Archivos: cuadrícula con las carpetas primero, por nombre');
    ok(!arItem('.env') && !arItem('.oculto'), 'Archivos: los ocultos no salen por defecto');
    ok(arItem('app.db').querySelector('.m-bloq') && /Sensible/.test(arItem('app.db').textContent), 'Archivos: el sensible lleva candado');
    ok(arItem('a-etc').classList.contains('apagado') && /fuera de la fuente/.test(arItem('a-etc').textContent) && arItem('roto').classList.contains('apagado'), 'Archivos: enlaces fuera y rotos apagados');
    ok(/ZIP/.test(texto(w, '#ar .cuadro:nth-child(' + (arNombres().indexOf('respaldo-2026-12.zip') + 1) + ') .tipo')) || /ZIP/i.test(arItem('respaldo-2026-12.zip').querySelector('.tipo').textContent), 'Archivos: etiqueta del tipo de archivo');
    arItem('app.db').querySelector('.ar-abrir').click();
    await hasta(() => /sensible/.test(texto(w, '#aviso')) && !d().querySelector('#ar .ar-capa'), 'Archivos: el sensible no se abre ni tiene vista previa');
    arItem('a-etc').querySelector('.ar-abrir').click();
    await hasta(() => /fuera de la fuente/.test(texto(w, '#aviso')), 'Archivos: el enlace fuera de la fuente no se abre');
    // Orden y ocultos
    clic(w, '#ar [data-ar=orden]');
    ok(arMenu() && d().querySelector('#ar [data-ar=orden]').getAttribute('aria-expanded') === 'true' && arMenu().querySelectorAll('[role=menuitemradio]').length === 3, 'Archivos: menú de ordenar');
    clic(w, '#ar [data-ar-orden=tam]');
    ok(!arMenu() && arNombres().indexOf('respaldo-2026-12.zip') === 5, 'Archivos: ordenar por tamaño (mayor primero, carpetas arriba)');
    // Ocultos: el núcleo no los lista sin permiso; «Mostrar ocultos…» pide modo y contraseña (10 min); .env nunca.
    clic(w, '#ar [data-ar=orden]'); clic(w, '#ar [data-ar-orden=ocultos]');
    const ocF = () => d().querySelector('.ar-oc-form');
    await hasta(() => ocF(), 'Archivos ocultos: abre la ventana con los dos modos');
    ok(ocF().elements.modo.value === 'lectura' && ocF().querySelector('[data-oc=conf]').hidden, 'Archivos ocultos: «Solo verlos» por defecto, sin pedir el nombre');
    ocF().querySelector('input[value=escritura]').click();
    ok(!ocF().querySelector('[data-oc=conf]').hidden && /Fotos|datos/.test(texto(w, '.ar-oc-form [data-oc=conf]')), 'Archivos ocultos: «ver y cambiar» pide escribir el nombre de la carpeta');
    ocF().elements.confirmacion.value = 'otra'; ocF().dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
    await hasta(() => /tal cual/.test(texto(w, '.ar-oc-form .error')), 'Archivos ocultos: nombre mal escrito, no sigue');
    ocF().querySelector('input[value=lectura]').click(); ocF().dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
    await hasta(() => d().querySelector('.id-capa [name=mi_contrasena]'), 'Archivos ocultos: después pide la contraseña');
    d().querySelector('.id-capa [name=mi_contrasena]').value = 'prueba1234'; d().querySelector('.id-capa form').dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
    await hasta(() => arItem('.oculto') && !ocF(), 'Archivos ocultos: con la contraseña se ven');
    ok(!arItem('.env'), 'Archivos ocultos: .env no sale nunca');
    ok(/solo lectura/.test(texto(w, '.ar-oc-nota')) && /Se vuelven a esconder/.test(texto(w, '.ar-oc-nota')), 'Archivos ocultos: aviso con la hora a la que se esconden');
    clic(w, '#ar [data-ar=orden]'); clic(w, '#ar [data-ar-orden=nombre]');
    clic(w, '.ar-oc-nota [data-ar=ocultos-fuera]');
    await hasta(() => !arItem('.oculto') && !d().querySelector('.ar-oc-nota'), 'Archivos ocultos: «Esconder ya»');
    ok(!arItem('.env') && arNombres()[5] === 'a-etc', 'Archivos: vuelve a nombre y oculta los ocultos');
    // Buscar y vista lista
    escribir(w, '#ar-filtro', 'presu');
    ok(/Nada coincide/.test(texto(w, '#ar-cuerpo')), 'Archivos: la búsqueda es solo de esta carpeta');
    escribir(w, '#ar-filtro', 'LEEME');
    ok(arNombres().join() === 'leeme.md', 'Archivos: buscar sin distinguir mayúsculas');
    escribir(w, '#ar-filtro', '');
    clic(w, '#ar [data-ar-vista=lista]');
    ok(d().querySelector('#ar .ar-filas .ar-cab') && arItem('leeme.md').querySelector('.tam') && w.localStorage.getItem('crewdeck.ar.vista') === 'lista', 'Archivos: vista de lista con tamaño y fecha (se recuerda)');
    ok(d().querySelector('#ar [data-ar-vista=lista]').getAttribute('aria-pressed') === 'true', 'Archivos: el botón de vista marca la elegida');
    clic(w, '#ar [data-ar-vista=cuadros]');
    // Navegar, ruta y atrás/adelante
    arItem('Fotos').querySelector('.ar-abrir').click();
    await hasta(() => arItem('bosque.png') && arItem('Viaje'), 'Archivos: abrir una carpeta');
    ok(/datos›Fotos/.test(texto(w, '#ar .ruta-pill').replace(/\s/g, '')) && d().querySelector('#ar .ruta-pill [aria-current=location]').textContent.trim() === 'Fotos', 'Archivos: la ruta en pastillas');
    // Miniaturas (2027-01-01): las fotos llevan su imagen pequeña del núcleo, con el icono debajo por si falla.
    { const im = arItem('bosque.png').querySelector('.mini.con-foto img');
      ok(im && /\/api\/archivos\/miniatura\?/.test(im.getAttribute('src')) && /ruta=%2FFotos%2Fbosque\.png/.test(im.getAttribute('src')) && arItem('bosque.png').querySelector('.mini svg'), 'Archivos: miniatura de la foto (icono debajo)');
      ok(!arItem('Viaje').querySelector('.mini img'), 'Archivos: las carpetas no piden miniatura'); }
    arItem('Viaje').querySelector('.ar-abrir').click();
    await hasta(() => arItem('playa.png'), 'Archivos: subcarpeta');
    clic(w, '#ar .ruta-pill [data-ar-ir="/Fotos"]');
    await hasta(() => arItem('bosque.png'), 'Archivos: la pastilla lleva a esa carpeta');
    clic(w, '#ar [data-ar=atras]');
    await hasta(() => arItem('playa.png'), 'Archivos: «Atrás»');
    clic(w, '#ar [data-ar=adelante]');
    await hasta(() => arItem('bosque.png') && d().querySelector('#ar [data-ar=adelante]').disabled, 'Archivos: «Adelante»');
    d().querySelector('#ar-cuerpo').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Backspace', bubbles: true }));
    await hasta(() => arItem('Documentos'), 'Archivos: Retroceso sube a la carpeta de arriba');
    arItem('Fotos').querySelector('.ar-abrir').click();
    await hasta(() => arItem('bosque.png'), 'Archivos: otra vez en Fotos');
    // Visor de imágenes (el clic del ratón enfoca el botón; jsdom no lo hace solo)
    arItem('bosque.png').querySelector('.ar-abrir').focus();
    arItem('bosque.png').querySelector('.ar-abrir').click();
    // Ideas de Arke (ene-2027): las fotos se abren en la galería con zoom, con todas las de la carpeta.
    await hasta(() => { const v = d().querySelector('.visor'); return v && !v.hidden && v.querySelector('.visor-lienzo img').getAttribute('src'); }, 'Archivos: la foto se abre en la galería con zoom');
    const vimg = () => d().querySelector('.visor .visor-lienzo img');
    ok(/ver=1/.test(vimg().getAttribute('src')) && /bosque\.png/.test(decodeURIComponent(vimg().getAttribute('src'))) && texto(w, '.visor .visor-cont') === '2 / 3', 'Archivos: la foto se pide con ver=1 y cuenta 2 / 3');
    clic(w, '.visor [data-v=sig]');
    ok(/mar\.jpg/.test(decodeURIComponent(vimg().getAttribute('src'))) && texto(w, '.visor .visor-cont') === '3 / 3', 'Archivos: siguiente foto en la galería');
    clic(w, '.visor [data-v=cerrar]');
    ok(d().querySelector('.visor').hidden && d().activeElement === arItem('bosque.png').querySelector('.ar-abrir'), 'Archivos: cerrar la galería devuelve el foco');
    clic(w, '#ar .ruta-pill [data-ar-ir="/"]');
    await hasta(() => arItem('Documentos'), 'Archivos: al principio');
    arItem('Documentos').querySelector('.ar-abrir').click();
    await hasta(() => arItem('notas.txt'), 'Archivos: Documentos');
    arItem('notas.txt').querySelector('.ar-abrir').click();
    // (jsdom no descarga con rutas relativas: el contenido se comprueba en prueba-archivos-visores.cjs, con Chromium)
    await hasta(() => d().querySelector('.dv') && !d().querySelector('.dv').hidden, 'Archivos: el texto se abre en el visor de documentos');
    ok(/ver=1/.test(d().querySelector('.dv .dv-bajar').getAttribute('href')) && /notas\.txt/.test(texto(w, '.dv .dv-tit b')), 'Archivos: visor de documentos con su nombre y «Descargar»');
    clic(w, '.dv .dv-x');
    await hasta(() => d().querySelector('.dv').hidden, 'Archivos: cerrar el visor de documentos');
    arItem('informe.pdf').querySelector('.ar-abrir').click();
    await hasta(() => !d().querySelector('.dv').hidden && /informe\.pdf/.test(texto(w, '.dv .dv-tit b')), 'Archivos: el PDF se abre en el visor de documentos (pdf.js)');
    clic(w, '.dv .dv-x');
    await hasta(() => d().querySelector('.dv').hidden, 'Archivos: cerrar el PDF');
    // Selección, barra y menú contextual
    arItem('notas.txt').querySelector('.ar-check').click();
    ok(AK().classList.contains('con-sel') && /1 seleccionado/.test(texto(w, '#ar .selbar')) && d().querySelector('#ar .selbar [data-ar-acc=renombrar]'), 'Archivos: marcar uno enseña la barra con Renombrar');
    arItem('presupuesto.csv').querySelector('.ar-abrir').click();
    ok(/2 seleccionados/.test(texto(w, '#ar .selbar')) && !d().querySelector('#ar .selbar [data-ar-acc=renombrar]') && !d().querySelector('#ar .ar-capa'), 'Archivos: con selección, clic marca en vez de abrir');
    d().querySelector('#ar-cuerpo').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    ok(!AK().classList.contains('con-sel') && d().querySelector('#ar .selbar').hidden, 'Archivos: Esc quita la selección');
    d().querySelector('#ar-cuerpo').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'a', ctrlKey: true, bubbles: true }));
    ok(/3 seleccionados/.test(texto(w, '#ar .selbar')), 'Archivos: Ctrl+A marca todo');
    clic(w, '#ar .selbar [data-ar-acc=ninguno]');
    arItem('informe.pdf').querySelector('.ar-abrir').dispatchEvent(new w.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 50, clientY: 60 }));
    ok(arMenu() && arMenu().getAttribute('role') === 'menu' && /1 seleccionado/.test(texto(w, '#ar .selbar')), 'Archivos: clic derecho abre el menú y marca el elemento');
    ok(['abrir', 'descargar', 'renombrar', 'mover', 'papelera'].every((a) => arMenu().querySelector(`[data-ar-acc=${a}]`)) && d().activeElement === arMenu().querySelector('[data-ar-acc=abrir]'), 'Archivos: menú con todas las acciones y el foco en la primera');
    d().activeElement.dispatchEvent(new w.KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
    ok(d().activeElement === arMenu().querySelector('[data-ar-acc=descargar]'), 'Archivos: flechas en el menú');
    d().activeElement.dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    ok(!arMenu() && d().activeElement === arItem('informe.pdf').querySelector('.ar-abrir'), 'Archivos: Esc cierra el menú y devuelve el foco');
    clic(w, '#ar .selbar [data-ar-acc=ninguno]');
    arItem('Documentos') || 0;
    // Renombrar (con 409) y nueva carpeta
    arItem('notas.txt').querySelector('[data-ar-menu]').click();
    clic(w, '#ar .menu-ctx [data-ar-acc=renombrar]');
    await hasta(() => d().querySelector('#ar .ar-form [name=nombre]'), 'Renombrar: diálogo con el nombre');
    ok(d().querySelector('#ar .ar-form [name=nombre]').value === 'notas.txt' && d().activeElement === d().querySelector('#ar .ar-form [name=nombre]'), 'Renombrar: trae el nombre actual y enfocado');
    escribir(w, '#ar .ar-form [name=nombre]', 'presupuesto.csv');
    d().querySelector('#ar .ar-form').dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
    await hasta(() => !d().querySelector('#ar .ar-form .error').hidden && texto(w, '#ar .ar-form .error').length > 3, 'Renombrar: si ya existe (409) lo dice en el diálogo');
    escribir(w, '#ar .ar-form [name=nombre]', 'a/b');
    d().querySelector('#ar .ar-form').dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
    ok(/«\/»/.test(texto(w, '#ar .ar-form .error')), 'Renombrar: no deja poner «/»');
    escribir(w, '#ar .ar-form [name=nombre]', 'pendientes.txt');
    d().querySelector('#ar .ar-form').dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
    await hasta(() => arItem('pendientes.txt') && !arItem('notas.txt') && !d().querySelector('#ar .ar-capa'), 'Renombrar: cambia el nombre y refresca');
    await hasta(() => d().activeElement === arItem('pendientes.txt').querySelector('.ar-abrir'), 'Renombrar: el foco queda en el renombrado');
    clic(w, '#ar [data-ar=nueva]');
    await hasta(() => /Nueva carpeta/.test(texto(w, '#ar .ar-dialogo h3')), 'Nueva carpeta: diálogo');
    escribir(w, '#ar .ar-form [name=nombre]', 'Facturas');
    d().querySelector('#ar .ar-form').dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
    await hasta(() => arItem('Facturas') && /Facturas.*creada/.test(texto(w, '#aviso')), 'Nueva carpeta: creada y avisada');
    // Mover
    arItem('pendientes.txt').querySelector('.ar-check').click();
    arItem('presupuesto.csv').querySelector('.ar-check').click();
    clic(w, '#ar .selbar [data-ar-acc=mover]');
    await hasta(() => d().querySelector('#ar .ar-mv-lista [data-ar-mv-ir="/Documentos/Facturas"]'), 'Mover: lista las carpetas de aquí');
    ok(d().querySelector('#ar [data-ar-mv=aqui]').disabled && /Ya están/.test(texto(w, '#ar .ar-dialogo .error')), 'Mover: no deja moverlos a la misma carpeta');
    clic(w, '#ar .ar-mv-lista [data-ar-mv-ir="/Documentos/Facturas"]');
    await hasta(() => !d().querySelector('#ar [data-ar-mv=aqui]').disabled && /Facturas/.test(texto(w, '#ar .ar-mv-ruta')) && /No hay carpetas/.test(texto(w, '#ar .ar-mv-lista')), 'Mover: entra al destino');
    clic(w, '#ar [data-ar-mv=aqui]');
    await hasta(() => !arItem('pendientes.txt') && !arItem('presupuesto.csv') && /2 movidos/.test(texto(w, '#aviso')), 'Mover: los mueve y avisa');
    arItem('Facturas').querySelector('.ar-check').click();
    clic(w, '#ar .selbar [data-ar-acc=mover]');
    await hasta(() => d().querySelector('#ar .ar-mv-lista [data-ar-mv-ir="/Documentos/Facturas"]'), 'Mover carpeta: lista');
    clic(w, '#ar .ar-mv-lista [data-ar-mv-ir="/Documentos/Facturas"]');
    await hasta(() => d().querySelector('#ar [data-ar-mv=aqui]').disabled && /dentro de sí misma/.test(texto(w, '#ar .ar-dialogo .error')), 'Mover: no deja meter una carpeta en sí misma');
    clic(w, '#ar [data-ar-dlg=cerrar]');
    // Papelera
    respConfirm = false; preguntas = [];
    d().querySelector('#ar-cuerpo').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Delete', bubbles: true }));
    ok(preguntas.length === 1 && /papelera/.test(preguntas[0]) && arItem('Facturas'), 'Papelera: Supr pide confirmar y «Cancelar» no hace nada');
    respConfirm = true;
    clic(w, '#ar .selbar [data-ar-acc=papelera]');
    await hasta(() => !arItem('Facturas') && /Enviado a la papelera/.test(texto(w, '#aviso')), 'Papelera: confirmada, se va a la papelera');
    // Subir (XHR con progreso; 409 → reemplazar o saltar)
    w.__ponGalleta();
    const subirArch = (l) => { const inp = d().querySelector('#ar-archivo'); Object.defineProperty(inp, 'files', { value: l, configurable: true }); inp.dispatchEvent(new w.Event('change', { bubbles: true })); };
    subirArch([new w.File(['hola mundo'], 'nuevo.txt', { type: 'text/plain' })]);
    await hasta(() => /Subida terminada/.test(texto(w, '#ar .subida')) && /1 subido/.test(texto(w, '#ar .subida')) && d().querySelector('#ar .subida [role=progressbar][aria-valuenow="100"]'), 'Subir: termina al 100 % con la barra de progreso', 6000);
    await hasta(() => arItem('nuevo.txt'), 'Subir: aparece en la carpeta');
    preguntas = []; respConfirm = false;
    subirArch([new w.File(['otra'], 'nuevo.txt'), new w.File(['x'], 'otro.txt')]);
    await hasta(() => /1 sin reemplazar/.test(texto(w, '#ar .subida')) && /1 subido/.test(texto(w, '#ar .subida')), 'Subir: una segunda subida arranca aunque siga el panel; «no reemplazar» lo salta', 6000);
    ok(preguntas.length === 1 && /Ya existe «nuevo\.txt»/.test(preguntas[0]), 'Subir: pregunta si reemplazar');
    respConfirm = true;
    subirArch([new w.File(['reemplazado!'], 'nuevo.txt')]);
    await hasta(() => /Subida terminada/.test(texto(w, '#ar .subida')) && /^1 subido$/.test(texto(w, '#ar .subida p.cap').trim()), 'Subir: reemplazar', 6000);
    await hasta(() => arItem('nuevo.txt') && /12 B/.test(arItem('nuevo.txt').textContent), 'Subir: el reemplazado tiene el tamaño nuevo');
    clic(w, '#ar [data-ar=cerrar-subida]');
    ok(d().querySelector('#ar .subida').hidden, 'Subir: cerrar el panel');
    // Solo lectura y fuente que no existe
    clic(w, '[data-ar-fuente="carpeta:1"]');
    await hasta(() => /Solo lectura/.test(texto(w, '#ar-cuerpo')) && AK().classList.contains('solo-lectura'), 'Archivos: carpeta de solo lectura avisada');
    ok(d().querySelector('#ar [data-ar=nueva]').hidden && d().querySelector('#ar .ar-subir-b').hidden && d().querySelector('#ar .ar-fab').hidden, 'Solo lectura: sin Nueva carpeta ni Subir');
    d().querySelector('#ar .cuadro .ar-check').click();
    ok(!d().querySelector('#ar .selbar [data-ar-acc=mover]') && !d().querySelector('#ar .selbar [data-ar-acc=papelera]') && d().querySelector('#ar .selbar [data-ar-acc=descargar]'), 'Solo lectura: la selección solo deja descargar');
    clic(w, '#ar .selbar [data-ar-acc=ninguno]');
    clic(w, '[data-ar-fuente="carpeta:2"]');
    await hasta(() => /ya no existe/.test(texto(w, '#ar-cuerpo')), 'Archivos: fuente que ya no existe');
    clic(w, '#ar [data-ar=atras]');
    await hasta(() => /Solo lectura/.test(texto(w, '#ar-cuerpo')) && d().querySelector('[data-ar-fuente="carpeta:1"]').classList.contains('on'), 'Archivos: «Atrás» vuelve a la otra fuente');
    w.location.hash = '#/inicio';
    await hasta(() => !d().querySelector('#ar'), 'Archivos: al salir no queda nada del explorador');

    console.log('Carpetas y SMB (S4c)');
    const SMc = (n) => [...d().querySelectorAll('#sm .sm-c')].find((x) => x.querySelector('h4').textContent === n);
    const smDlg = () => d().querySelector('#sm .sm-capa');
    // «Compartir en la red…» desde Archivos (2027-01-01): abre Carpetas y SMB con la carpeta ya elegida
    w.location.hash = '#/archivos';
    await hasta(() => d().querySelector('[data-ar-fuente="disco:datos"]'), 'Archivos: vuelve para compartir', 6000);
    clic(w, '[data-ar-fuente="disco:datos"]');
    await hasta(() => d().querySelector('[data-ar-fuente="disco:datos"][aria-current=true]') && arItem('Documentos'), 'Archivos: disco datos', 6000);
    { const nom = 'Documentos', cu = arItem(nom);
      cu.querySelector('.ar-abrir').dispatchEvent(new w.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 50, clientY: 60 }));
      ok(d().querySelector('#ar .menu-ctx [data-ar-acc=compartir-red]'), 'Archivos: «Compartir en la red…» en el menú de una carpeta');
      clic(w, '#ar .menu-ctx [data-ar-acc=compartir-red]');
      await hasta(() => smDlg() && smDlg().querySelector('[name=nombre]') && smDlg().querySelector('[name=nombre]').value, 'Archivos → SMB: abre el diálogo', 6000);
      ok(smDlg().querySelector('[name=nombre]').value === nom.replace(/[^A-Za-z0-9_-]+/g, '-') && smDlg().querySelector('.ar-mv-ruta [aria-current]').textContent.trim() === nom, 'Archivos → SMB: la carpeta ya elegida y el nombre sugerido');
      smDlg().querySelector('[data-ar-dlg=cerrar]').click(); }
    preguntas = []; respConfirm = true;
    w.location.hash = '#/compartir';
    await hasta(() => SMc('Respaldos'), 'SMB: abre «Carpetas y SMB» con la carpeta compartida', 6000);
    ok(/Carpetas y SMB/.test(texto(w, '#titulo')), 'SMB: título');
    ok(/Apagado/.test(texto(w, '#sm .sm-estado .chip')) && /se enciende solo/.test(texto(w, '#sm .sm-estado')), 'SMB: apagado hasta la primera carpeta');
    ok(/\\\\crewdeck-prueba/.test(texto(w, '#sm .sm-estado')) && /smb:\/\/crewdeck-prueba\.local/.test(texto(w, '#sm .sm-estado')) && d().querySelectorAll('#sm [data-sm-copiar]').length === 2, 'SMB: direcciones de Windows y Mac con botón copiar');
    {
      const c = SMc('Respaldos');
      ok(/Solo lectura/.test(c.textContent) && /Oculta en la red/.test(c.textContent) && /Con papelera/.test(c.textContent), 'SMB: tarjeta con sus opciones');
      ok(/El disco no está montado/.test(c.textContent) && c.querySelector('[data-sm-editar]').disabled && c.classList.contains('apagado'), 'SMB: aviso si el disco no está montado y no deja editar');
      ok(/tele/.test(texto(w, '#sm .sm-c .sm-c-us')) && /respaldo/.test(texto(w, '#sm .sm-c .cap')), 'SMB: usuarios con acceso y disco');
    }
    ok(/no pueden entrar al servidor/.test(texto(w, '#sm .sm-usuarios .desc')) && /no guarda su contraseña/.test(texto(w, '#sm .sm-usuarios .desc')), 'SMB: explica que no son cuentas del servidor');
    ok(/Entra a Respaldos/.test(texto(w, '[data-sm-u="tele"]')), 'SMB: cada usuario dice a qué carpetas entra');
    // Copiar
    clic(w, '#sm [data-sm-copiar=win]');
    await hasta(() => /copiad|copiar/i.test(texto(w, '#aviso')), 'SMB: copiar la dirección avisa');
    // Usuario nuevo
    clic(w, '#sm [data-sm=nuevo-u]');
    ok(!d().querySelector('#sm-nuevo-u').hidden && d().activeElement === d().querySelector('#sm-nuevo-u [name=nombre]'), 'SMB: «Nuevo usuario» abre el formulario con el foco en el nombre');
    escribir(w, '#sm-nuevo-u [name=nombre]', 'Ana'); escribir(w, '#sm-nuevo-u [name=contrasena]', 'una clave larga'); escribir(w, '#sm-nuevo-u [name=repetir]', 'una clave larga');
    clic(w, '#sm-nuevo-u [type=submit]');
    ok(/minúsculas/.test(texto(w, '#sm-nuevo-u .error')), 'SMB: valida el nombre (minúsculas)');
    escribir(w, '#sm-nuevo-u [name=nombre]', 'ana'); escribir(w, '#sm-nuevo-u [name=repetir]', 'otra clave larga');
    clic(w, '#sm-nuevo-u [type=submit]');
    ok(/no coinciden/.test(texto(w, '#sm-nuevo-u .error')), 'SMB: las dos contraseñas deben coincidir');
    escribir(w, '#sm-nuevo-u [name=contrasena]', 'corta'); escribir(w, '#sm-nuevo-u [name=repetir]', 'corta');
    clic(w, '#sm-nuevo-u [type=submit]');
    ok(/8 a 128/.test(texto(w, '#sm-nuevo-u .error')), 'SMB: contraseña de 8 caracteres o más');
    escribir(w, '#sm-nuevo-u [name=nombre]', 'lucas'); escribir(w, '#sm-nuevo-u [name=contrasena]', 'una clave larga'); escribir(w, '#sm-nuevo-u [name=repetir]', 'una clave larga');
    clic(w, '#sm-nuevo-u [type=submit]');
    await hasta(() => texto(w, '#sm-nuevo-u .error').length > 3, 'SMB: una cuenta del sistema da error del servidor');
    escribir(w, '#sm-nuevo-u [name=nombre]', 'ana');
    clic(w, '#sm-nuevo-u [type=submit]');
    await hasta(() => d().querySelector('[data-sm-u="ana"]') && /creado/.test(texto(w, '#aviso')), 'SMB: crea el usuario ana');
    ok(!d().querySelector('#sm-nuevo-u') || d().querySelector('#sm-nuevo-u').hidden, 'SMB: cierra el formulario al crear');
    ok(d().activeElement === d().querySelector('#sm [data-sm=nuevo-u]'), 'SMB: el foco vuelve a «Nuevo usuario»');
    ok(/Sin carpetas/.test(texto(w, '[data-sm-u="ana"]')), 'SMB: ana aún sin carpetas');
    // Cambiar contraseña
    clic(w, '[data-sm-clave="ana"]');
    ok(d().querySelector('[data-sm-form=clave]') && d().activeElement === d().querySelector('[data-sm-form=clave] [name=contrasena]'), 'SMB: «Contraseña» abre el formulario');
    escribir(w, '[data-sm-form=clave] [name=contrasena]', 'clave nueva larga'); escribir(w, '[data-sm-form=clave] [name=repetir]', 'clave nueva larga');
    clic(w, '[data-sm-form=clave] [type=submit]');
    await hasta(() => /Contraseña de «ana» cambiada/.test(texto(w, '#aviso')) && !d().querySelector('[data-sm-form=clave]'), 'SMB: cambia la contraseña');
    ok(d().activeElement === d().querySelector('[data-sm-clave="ana"]'), 'SMB: el foco vuelve a «Contraseña»');
    // Compartir una carpeta
    const smNueva = d().querySelector('#sm [data-sm=nueva]');
    smNueva.focus(); smNueva.click();
    await hasta(() => smDlg() && smDlg().querySelector('.ar-mv-c'), 'SMB: el diálogo de compartir navega por el disco', 6000);
    ok(smDlg().getAttribute('role') === null && smDlg().querySelector('[role=dialog][aria-modal=true]'), 'SMB: diálogo modal');
    ok([...smDlg().querySelectorAll('select[name=fuente] option')].map((o) => o.value).join() === 'disco:datos', 'SMB: solo ofrece discos montados');
    ok(smDlg().querySelector('[name=nombre]').value === 'datos', 'SMB: nombre sugerido con la carpeta');
    [...smDlg().querySelectorAll('.ar-mv-c')].find((b) => b.textContent.includes('Fotos')).click();
    await hasta(() => /Fotos/.test(texto(w, '#sm .sm-capa .ar-mv-ruta')) && smDlg().querySelector('[name=nombre]').value === 'Fotos', 'SMB: entra a Fotos y sugiere «Fotos»');
    ok(smDlg().querySelectorAll('[name=us]').length === 2, 'SMB: casillas con los usuarios');
    smDlg().querySelector('[name=us][value=ana]').checked = true;
    smDlg().querySelector('[name=solo_lectura]').checked = true;
    escribir(w, '#sm .sm-capa [name=nombre]', 'Respaldos');
    clic(w, '#sm .sm-capa [type=submit]');
    await hasta(() => /Ya hay|existe|repet/i.test(texto(w, '#sm .sm-capa .error')), 'SMB: nombre repetido (409)');
    escribir(w, '#sm .sm-capa [name=nombre]', 'Fotos con acento ñ');
    clic(w, '#sm .sm-capa [type=submit]');
    ok(/letras sin acentos/.test(texto(w, '#sm .sm-capa .error')), 'SMB: valida el nombre en la red');
    escribir(w, '#sm .sm-capa [name=nombre]', 'Fotos');
    clic(w, '#sm .sm-capa [type=submit]');
    await hasta(() => !smDlg() && SMc('Fotos'), 'SMB: comparte Fotos');
    ok(/Encendido/.test(texto(w, '#sm .sm-estado .chip')), 'SMB: se enciende al compartir la primera carpeta');
    ok(/Solo lectura/.test(SMc('Fotos').textContent) && /ana/.test(SMc('Fotos').querySelector('.sm-c-us').textContent) && /datos\/Fotos/.test(SMc('Fotos').textContent), 'SMB: la tarjeta nueva con opciones, usuarios y ruta');
    ok(/Entra a Fotos/.test(texto(w, '[data-sm-u="ana"]')), 'SMB: ana ya entra a Fotos');
    // Editar
    SMc('Fotos').querySelector('[data-sm-editar]').click();
    await hasta(() => smDlg() && smDlg().querySelector('[name=nombre]').value === 'Fotos' && /Fotos/.test(texto(w, '#sm .sm-capa .ar-mv-ruta')), 'SMB: editar abre con sus datos', 6000);
    ok(smDlg().querySelector('[name=solo_lectura]').checked && smDlg().querySelector('[name=us][value=ana]').checked && !smDlg().querySelector('[name=us][value=tele]').checked, 'SMB: editar marca opciones y usuarios');
    smDlg().querySelector('[name=solo_lectura]').checked = false;
    smDlg().querySelector('[name=us][value=tele]').checked = true;
    clic(w, '#sm .sm-capa [type=submit]');
    await hasta(() => !smDlg() && /Lectura y escritura/.test(SMc('Fotos').textContent) && /ana, tele|tele, ana/.test(SMc('Fotos').querySelector('.sm-c-us').textContent), 'SMB: guarda los cambios');
    // Esc cierra y devuelve el foco
    const smB = d().querySelector('#sm [data-sm=nueva]'); smB.focus(); smB.click();
    await hasta(() => smDlg() && smDlg().querySelector('.ar-mv-c'), 'SMB: abre otra vez el diálogo', 6000);
    smDlg().dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    ok(!smDlg() && d().activeElement === d().querySelector('#sm [data-sm=nueva]'), 'SMB: Esc cierra y devuelve el foco');
    // Quitar usuario: dice de qué carpetas sale
    preguntas = [];
    clic(w, '[data-sm-borrar-u="ana"]');
    await hasta(() => !d().querySelector('[data-sm-u="ana"]') && /quitado/.test(texto(w, '#aviso')), 'SMB: quita a ana');
    ok(/Deja de poder entrar a: Fotos/.test(preguntas[0] || ''), 'SMB: la confirmación dice de qué carpetas sale');
    ok(/1 carpeta/.test(texto(w, '#aviso')) && !/ana/.test(SMc('Fotos').querySelector('.sm-c-us').textContent), 'SMB: aviso con las carpetas cambiadas y sale de la tarjeta');
    // Dejar de compartir (cancelar y aceptar)
    respConfirm = false; preguntas = [];
    SMc('Fotos').querySelector('[data-sm-quitar]').click();
    ok(SMc('Fotos') && /archivos no se tocan/.test(preguntas[0] || ''), 'SMB: «Dejar de compartir» pregunta y explica que no borra');
    respConfirm = true;
    SMc('Fotos').querySelector('[data-sm-quitar]').click();
    await hasta(() => !SMc('Fotos') && /ya no se comparte/.test(texto(w, '#aviso')), 'SMB: deja de compartir Fotos');
    w.location.hash = '#/inicio';
    await hasta(() => !d().querySelector('#sm'), 'SMB: al salir no queda nada');

    await otras;
    w.close();
  } catch (e) {
    fallos++; console.error(e);
  } finally {
    p1.kill(); p2.kill();
  }
  console.log(`\n${pasos - fallos} de ${pasos} comprobaciones bien`);
  process.exit(fallos ? 1 : 0);
})();
