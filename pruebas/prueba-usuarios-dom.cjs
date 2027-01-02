/* Prueba con jsdom de Usuarios (S4d): menú según el rol y la sección «Usuarios» de Ajustes.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-usuarios-dom.cjs */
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
async function abrir(base) {
  const html = fs.readFileSync(path.join(RAIZ, 'web/index.html'), 'utf8').replace(/<script src="app\.js[^"]*"><\/script>/, '');
  const dom = new JSDOM(html, { url: base + '/', runScripts: 'outside-only', pretendToBeVisual: true });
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

(async () => {
  const p = await arrancarFalsa(8796, ['--listo', '--usuarios']);
  try {
    console.log('Miembro');
    let m = await abrir('http://localhost:8796');
    await entrar(m, 'lucia');
    ok(JSON.stringify(rutasMenu(m)) === JSON.stringify(['chat', 'notas', 'inicio', 'archivos', 'ajustes']), 'menú del miembro: Chat, Notas, Inicio, Archivos y Ajustes (' + rutasMenu(m).join(',') + ')');
    ok(JSON.stringify(rutasAbajo(m)) === JSON.stringify(['inicio', 'archivos']), 'barra de abajo del miembro (el chat va en su app y en «Más»)');
    ok(/Miembro/.test(texto(m, '#btn-yo')), 'el rol se lee «Miembro»');
    ok(!m.document.querySelector('a[href="#/tienda"]'), 'Inicio del miembro sin el bloque de apps');
    await ir(m, 'docker');
    await hasta(() => m.location.hash === '#/inicio', 'una sección de administrador lleva a Inicio');
    await ir(m, 'ajustes');
    await hasta(() => m.document.querySelector('#f-contrasena'), 'Ajustes del miembro: su contraseña');
    ok(!m.document.querySelector('#aj-usuarios') && !m.document.querySelector('#aj-respaldo'), 'sin Usuarios ni Respaldo');
    clic(m, '#btn-mas');
    const mas = [...m.document.querySelectorAll('.flota-mas a')].map((a) => a.getAttribute('href'));
    ok(JSON.stringify(mas) === JSON.stringify(['#/chat', '#/notas', '#/ajustes']), 'el menú «Más» solo trae lo suyo (' + mas.join(',') + ')');
    clic(m, '#btn-mas');

    console.log('Salas del miembro (S4g)');
    await ir(m, 'chat');
    await hasta(() => m.document.querySelectorAll('.ch-tarj').length === 1, 'el miembro ve una sola sala');
    ok(/Pruebas del eco/.test(texto(m, '.ch-tarj b')), 'es la que tiene asignada');
    ok(!m.document.querySelector('.ch-botones') && !m.document.querySelector('#ch-form') && !m.document.querySelector('#ch-imp'), 'sin Nueva sala, Importar ni Exportar todos');
    ok(!m.document.querySelector('.ch-tarj-acc') && !m.document.querySelector('[data-ch="panel"]'), 'sin Editar ni Borrar en la tarjeta');
    ok(/compartió contigo/.test(texto(m, '.ag-barra .nota')), 'texto de arriba para miembros');
    await ir(m, 'chat/2');
    await hasta(() => /Pruebas del eco/.test(texto(m, '#ch-nombre')) && m.document.querySelector('.ch-msg, #ch-msgs article, #ch-msgs > *:not(.esqueleto)'), 'el miembro abre su sala');
    ok(m.document.querySelector('#ch-exportar') && !m.document.querySelector('.ch-cab [data-ch="panel"]'), 'cabecera: Exportar .md sí, Editar y Borrar no');
    escribir(m, '#ch-texto', 'Hola desde lucia');
    clic(m, '#ch-enviar');
    await hasta(() => /Hola desde lucia/.test(texto(m, '#ch-msgs')), 'el miembro escribe en su sala');
    await ir(m, 'chat/1');
    await hasta(() => /No tienes acceso a esta sala/.test(texto(m, '#ch-msgs .error')), 'sala no asignada: el 403 del servidor tal cual');

    console.log('Mi carpeta del miembro (S4h)');
    await ir(m, 'archivos');
    await hasta(() => /Recetas/.test(texto(m, '#ar-cuerpo')) && /pendientes\.md/.test(texto(m, '#ar-cuerpo')), 'el miembro ve su carpeta');
    ok(m.document.querySelector('#ar').classList.contains('sin-fuentes') && m.document.querySelectorAll('[data-ar-fuente]').length === 1, 'una sola fuente: sin panel de fuentes');
    ok(/solo tú la ves/.test(texto(m, '#ar-cuerpo .dc-nota')) && /solo tú/.test(texto(m, '#subtitulo')), 'nota y subtítulo: solo tú la ves');
    ok(/Mi carpeta/.test(texto(m, '.ruta-pill')) && m.document.querySelector('.ruta-pill use[href="#i-usuario"]'), 'la ruta empieza en «Mi carpeta» con su icono');
    await espera(400); m.close();

    console.log('Invitado');
    let g = await abrir('http://localhost:8796');
    await entrar(g, 'pepe');
    ok(JSON.stringify(rutasMenu(g)) === JSON.stringify(['notas', 'inicio', 'ajustes']), 'menú del invitado: Notas, Inicio y Ajustes (' + rutasMenu(g).join(',') + ')');
    ok(JSON.stringify(rutasAbajo(g)) === JSON.stringify(['inicio']), 'barra de abajo del invitado: Inicio');
    await ir(g, 'chat');
    await hasta(() => g.location.hash === '#/inicio', 'el invitado no entra al chat');
    await espera(400); g.close();

    console.log('Administrador');
    const w = await abrir('http://localhost:8796');
    const d = w.document;
    await entrar(w, 'admin');
    ok(rutasMenu(w).includes('docker') && rutasMenu(w).includes('chat'), 'el administrador ve todo el menú');
    // Mi carpeta del administrador (S4h)
    await ir(w, 'archivos');
    await hasta(() => d.querySelectorAll('[data-ar-fuente]').length > 1, 'el administrador ve todas las fuentes');
    const fu = [...d.querySelectorAll('[data-ar-fuente]')];
    ok(fu[0].dataset.arFuente === 'personal' && /Mi carpeta/.test(fu[0].textContent) && fu[0].querySelector('use[href="#i-usuario"]'), '«Mi carpeta» arriba, con su icono');
    ok(!d.querySelector('#ar').classList.contains('sin-fuentes') && !fu[0].classList.contains('on'), 'con panel y sin elegirla de entrada (se abre el primer disco)');
    fu[0].click();
    await hasta(() => /notas privadas/.test(texto(w, '#ar-cuerpo')) && /también entre administradores/.test(texto(w, '#ar-cuerpo .dc-nota')), 'abre su carpeta: solo él la ve');
    // Miembros de las salas (S4g)
    await ir(w, 'chat');
    const tarj = (n) => [...d.querySelectorAll('.ch-tarj')].find((x) => x.querySelector('b').textContent === n);
    await hasta(() => tarj('Casa') && tarj('Pruebas del eco'), 'el administrador ve todas las salas');
    ok(/lucia/.test(tarj('Pruebas del eco').querySelector('.ch-tarj-ags').textContent), 'chip con el miembro de la sala');
    tarj('Casa').querySelector('.ch-mas').click();
    await hasta(() => d.querySelector('.ch-menu [data-panel="editar"]'), 'menú de la sala');
    d.querySelector('.ch-menu [data-panel="editar"]').click();
    await hasta(() => d.querySelector('[data-ch-miembros]'), 'Editar sala: lista de miembros');
    const casillas = [...d.querySelectorAll('[data-ch-miembros] input[type=checkbox]')];
    ok(casillas.length === 1 && /lucia/.test(casillas[0].closest('label').textContent) && !casillas[0].checked, 'solo usuarios con rol miembro (lucia), sin marcar');
    casillas[0].checked = true;
    clic(w, '.bk-capa [data-ch-form="editar"] button[type=submit]');
    await hasta(() => /Sala guardada/.test(texto(w, '#aviso')) && /lucia/.test(tarj('Casa').querySelector('.ch-tarj-ags').textContent), 'lucia añadida a Casa');
    await ir(w, 'ajustes');
    await hasta(() => d.querySelectorAll('.us-fila').length === 4, 'lista con los 4 usuarios');
    const fila = (n) => [...d.querySelectorAll('.us-fila')].find((x) => x.querySelector('b').textContent === n);
    ok(/Tú/.test(fila('admin').textContent) && fila('admin').querySelector('[data-us-seguridad]'), 'tu fila: «Tú» y enlace a tu seguridad');
    ok(/Dos pasos: sí/.test(fila('marta').textContent) && /Administrador/.test(fila('marta').textContent), 'marta: administradora con dos pasos');
    ok(/2 sesiones abiertas/.test(fila('lucia').textContent) && /Miembro/.test(fila('lucia').textContent), 'lucia: miembro con 2 sesiones (la sembrada y la de esta prueba)');
    ok(/Invitado/.test(fila('pepe').textContent), 'pepe: invitado');

    // Tu propia fila
    fila('admin').querySelector('[data-us-admin]').click();
    await hasta(() => d.querySelector('.us-capa'), 'diálogo de tu cuenta');
    const opsYo = [...d.querySelectorAll('.us-capa input[name=op]')].map((x) => x.value);
    ok(!opsYo.includes('quitar') && !opsYo.includes('contrasena'), 'tu cuenta: sin quitar ni restablecer (' + opsYo.join(',') + ')');
    ok(d.querySelector('[data-us-ir-seguridad]'), 'tu cuenta: enlace a Seguridad');
    clic(w, '[data-us-dlg=cerrar]');
    await hasta(() => !d.querySelector('.us-capa'), 'se cierra el diálogo');

    // Nuevo usuario
    clic(w, '#us-nuevo');
    await hasta(() => d.querySelector('.us-capa [name=usuario]'), 'diálogo de usuario nuevo');
    ok(d.querySelectorAll('.us-capa input[name=rol]').length === 3 && /salas que le asignes/.test(texto(w, '.us-roles')), 'los tres roles con su explicación');
    ok(d.querySelector('.us-capa input[name=rol][value=miembro]').checked, 'miembro viene marcado');
    const fn = (k, v) => escribir(w, `.us-capa [name=${k}]`, v);
    const enviar = () => clic(w, '.us-capa button[type=submit]');
    fn('usuario', 'ana maría'); enviar();
    await hasta(() => /De 3 a 32|3 a 32/.test(texto(w, '.us-capa .error')), 'nombre con espacio: no');
    fn('usuario', 'ana'); fn('contrasena', 'corta'); enviar();
    await hasta(() => /al menos 10/.test(texto(w, '.us-capa .error')), 'contraseña corta: no');
    fn('contrasena', 'una frase larga'); fn('repetir', 'otra frase larga'); enviar();
    await hasta(() => /no coinciden/.test(texto(w, '.us-capa .error')), 'contraseñas distintas: no');
    fn('repetir', 'una frase larga'); enviar();
    await hasta(() => /Escribe tu contraseña/.test(texto(w, '.us-capa .error')), 'pide tu contraseña');
    fn('mi_contrasena', 'mala-mala'); enviar();
    await hasta(() => /contraseña actual no es correcta/.test(texto(w, '.us-capa .error')), '403 tal cual');
    fn('usuario', 'Lucia'); fn('mi_contrasena', 'prueba1234'); enviar();
    await hasta(() => /Ya existe/.test(texto(w, '.us-capa .error')), '409 nombre repetido tal cual');
    fn('usuario', 'ana'); fn('mi_contrasena', 'prueba1234'); enviar();
    await hasta(() => !d.querySelector('.us-capa') && d.querySelectorAll('.us-fila').length === 5, 'ana creada');
    ok(/«ana» creada como miembro/.test(texto(w, '#aviso')), 'aviso de cuenta creada');

    // Administrar a lucia: cambiar rol, restablecer contraseña, cerrar sesiones
    const abrirDe = async (n) => { fila(n).querySelector('[data-us-admin]').click(); await hasta(() => d.querySelector('.us-capa'), 'administrar a ' + n); };
    await abrirDe('lucia');
    const opsL = [...d.querySelectorAll('.us-capa input[name=op]')].map((x) => x.value);
    ok(JSON.stringify(opsL) === JSON.stringify(['rol', 'contrasena', 'sesiones', 'quitar']), 'acciones de lucia (' + opsL.join(',') + ')');
    enviar();
    await hasta(() => /Ya es miembro/.test(texto(w, '.us-capa .error')), 'mismo rol: avisa');
    marcar(w, '.us-capa input[name=rol][value=invitado]'); enviar();
    await hasta(() => /Escribe tu contraseña/.test(texto(w, '.us-capa .error')), 'cambiar rol pide tu contraseña');
    fn('mi_contrasena', 'prueba1234'); enviar();
    await hasta(() => !d.querySelector('.us-capa') && /Invitado/.test(fila('lucia').textContent), 'lucia ahora es invitada');
    ok(/Se cerraron 2 sesiones/.test(texto(w, '#aviso')), 'aviso: se cerraron sus sesiones');
    await abrirDe('lucia');
    marcar(w, '.us-capa input[name=op][value=contrasena]');
    ok(!d.querySelector('[data-us-op=contrasena]').hidden && d.querySelector('[data-us-op=rol]').hidden, 'restablecer muestra los campos de contraseña');
    ok(/Restablecer/.test(texto(w, '.us-capa button[type=submit]')), 'el botón dice lo que hará');
    fn('contrasena', 'nueva frase larga'); fn('repetir', 'nueva frase larga'); fn('mi_contrasena', 'prueba1234'); enviar();
    await hasta(() => !d.querySelector('.us-capa') && /restablecida/.test(texto(w, '#aviso')), 'contraseña restablecida');

    // marta: quitar dos pasos
    await abrirDe('marta');
    marcar(w, '.us-capa input[name=op][value=totp]'); fn('mi_contrasena', 'prueba1234'); enviar();
    await hasta(() => !d.querySelector('.us-capa') && /Dos pasos: no/.test(fila('marta').textContent), 'marta sin dos pasos');

    // Quitar a marta y luego intentar dejar de ser administrador (409)
    await abrirDe('marta');
    marcar(w, '.us-capa input[name=op][value=quitar]');
    ok(d.querySelector('.us-capa button[type=submit]').classList.contains('peligro'), 'quitar: botón de peligro');
    fn('mi_contrasena', 'prueba1234'); enviar();
    await hasta(() => !d.querySelector('.us-capa') && !fila('marta'), 'marta quitada');
    ok(/Cuenta de «marta» quitada/.test(texto(w, '#aviso')) && /carpeta personal quedó apartada en personal\/\.borrados\/\d+-marta-/.test(texto(w, '#aviso')), 'aviso de cuenta quitada con la carpeta apartada');
    await abrirDe('admin');
    marcar(w, '.us-capa input[name=rol][value=miembro]'); fn('mi_contrasena', 'prueba1234'); enviar();
    await hasta(() => /único administrador/.test(texto(w, '.us-capa .error')), '409 único administrador tal cual');
    clic(w, '[data-us-ir-seguridad]');
    await hasta(() => !d.querySelector('.us-capa') && d.activeElement === d.querySelector('#f-contrasena [name=actual]'), 'el enlace lleva a tu contraseña');
    await espera(400); w.close();

    console.log('Miembro sin salas');
    const a = await abrir('http://localhost:8796');
    await entrar(a, 'ana', 'una frase larga');
    await ir(a, 'chat');
    await hasta(() => /Todavía no tienes salas/.test(texto(a, '#ch-lista')) && /administrador/.test(texto(a, '#ch-lista')), 'vacío: «Todavía no tienes salas: pídele a un administrador…»');
    await espera(400); a.close();
  } catch (e) {
    fallos++; console.error(e);
  } finally { p.kill(); }
  console.log(`\n${pasos - fallos} de ${pasos} comprobaciones bien`);
  process.exit(fallos ? 1 : 0);
})();
