/* Prueba con jsdom de la Tienda de apps (S5a + S5b): tiendas, catálogo, ficha, instalar, actualizar y volver.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-tienda-dom.cjs */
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
const hay = (w, sel) => !!w.document.querySelector(sel);
const marcar = (w, sel, v = true) => { const e = w.document.querySelector(sel); e.checked = v; e.dispatchEvent(new w.Event('change', { bubbles: true })); };
async function entrar(w, usuario, clave = 'prueba1234') {
  await hasta(() => w.document.querySelector('#l-usuario'), `${usuario}: inicio de sesión`);
  escribir(w, '#l-usuario', usuario); escribir(w, '#l-contrasena', clave); clic(w, '#login button[type=submit]');
  await hasta(() => w.document.querySelector('#titulo'), `${usuario}: dentro`, 6000);
}
const ir = async (w, h) => { w.location.hash = '#/' + h; await espera(150); };
const errDlg = (w) => { const e = w.document.querySelector('.td-capa .error'); return e && !e.hidden ? e.textContent : ''; };
const enviar = (w) => clic(w, '.td-capa [type=submit]');
const tarjetas = (w) => [...w.document.querySelectorAll('.td-rejilla .td-app')];
const tarjeta = (w, app) => tarjetas(w).find((a) => a.dataset.tdApp === app);
async function ficha(w, app) {
  await ir(w, 'tienda/app/1/' + app);
  await hasta(() => hay(w, '.td-ficha') && w.document.querySelector('.td-ficha').closest('.td') && w.location.hash.endsWith('/' + app) && hay(w, '.td-ficha [aria-labelledby=td-img]') && texto(w, '.td-ficha').replace(/\s/g, '').toLowerCase().includes(app.toLowerCase().replace(/-/g, '')), `ficha de ${app}`);
}

(async () => {
  const p = await arrancarFalsa(8791, ['--listo', '--usuarios']);
  const B = 'http://localhost:8791';
  try {
    // ---- Sin permisos ----
    console.log('Miembro');
    const m = await abrir(B);
    await entrar(m, 'lucia');
    await ir(m, 'tienda');
    ok(!m.document.querySelector('nav.lado a[data-ruta=tienda]'), 'un miembro no tiene la tienda en el menú');
    await espera(400);
    ok(!hay(m, '.td') && !hay(m, '[data-td=agregar]'), 'y entrando por la dirección no ve la tienda');
    m.close();

    // ---- Vacía y agregar ----
    console.log('Sin tiendas');
    const w = await abrir(B);
    await entrar(w, 'admin');
    await ir(w, 'tienda');
    await hasta(() => hay(w, '.td .vacia [data-td=agregar]'), 'estado vacío con «Agregar tienda»');
    ok(/Aún no hay tiendas/.test(texto(w, '.td .vacia')), 'dice que aún no hay tiendas');
    clic(w, '[data-td=agregar]');
    await hasta(() => hay(w, '.td-capa [name=url]'), 'diálogo de agregar abierto');
    ok(/CasaOS-AppStore/.test(texto(w, '.td-capa')), 'la de CasaOS aparece como ejemplo en la ayuda');
    ok(w.document.querySelector('.td-capa [name=url]').value === '', 'pero no viene escrita');
    ok(texto(w, '.td-capa').length > 200 && hay(w, '.td-capa [name=entiendo]'), 'muestra el aviso y la casilla «Entiendo»');
    enviar(w);
    await hasta(() => /Escribe la dirección/.test(errDlg(w)), 'sin dirección: error');
    escribir(w, '.td-capa [name=url]', 'http://github.com/IceWhaleTech/CasaOS-AppStore');
    enviar(w);
    await hasta(() => /https:\/\//.test(errDlg(w)), 'con http://: pide https');
    escribir(w, '.td-capa [name=url]', 'https://usuario:clave@github.com/x/y');
    enviar(w);
    await hasta(() => /sin usuario/.test(errDlg(w)), 'con usuario y contraseña en la dirección: error');
    escribir(w, '.td-capa [name=url]', 'https://github.com/IceWhaleTech/CasaOS-AppStore');
    enviar(w);
    await hasta(() => /Entiendo/.test(errDlg(w)), 'sin marcar «Entiendo»: no se envía');
    escribir(w, '.td-capa [name=url]', 'https://github.com/x/falla');
    marcar(w, '.td-capa [name=entiendo]');
    enviar(w);
    await hasta(() => /No se pudo bajar/.test(errDlg(w)), 'si la descarga falla (502): el error en el diálogo', 6000);
    ok(!w.document.querySelector('.td-capa [type=submit]').disabled, 'y el botón vuelve a estar disponible');
    escribir(w, '.td-capa [name=url]', 'https://github.com/IceWhaleTech/CasaOS-AppStore');
    enviar(w);
    await hasta(() => !hay(w, '.td-capa') && tarjetas(w).length > 0, 'agregada: se cierra y aparece el catálogo', 8000);
    await hasta(() => /Tienda agregada: 14 apps/.test(texto(w, '#aviso')), 'aviso «Tienda agregada: 13 apps»');

    // ---- Catálogo ----
    console.log('Catálogo');
    ok(tarjetas(w).length === 14, 'las 14 apps en la cuadrícula');
    ok(hay(w, '.td-hero') && hay(w, '.td-dest'), 'destacadas arriba (principal y otras)');
    const cats = [...w.document.querySelectorAll('.td-cat')];
    ok(cats.length > 3 && /Todas\s*14/.test(cats[0].textContent), 'píldoras de categorías con su número («Todas 14»)');
    ok(cats[0].getAttribute('aria-selected') === 'true', '«Todas» seleccionada al empezar');
    ok(tarjeta(w, 'Dashy').querySelector('img') === null && tarjeta(w, 'Dashy').querySelector('svg'), 'sin icono: uno genérico SVG');
    ok(tarjeta(w, 'Jellyfin').querySelector('img'), 'con icono: la imagen de /icono');
    ok(/No compatible/.test(tarjeta(w, 'PiKVM').textContent), 'PiKVM: «No compatible»');
    const des = cats.find((c) => /Desarrollo/.test(c.textContent));
    des.click();
    await hasta(() => tarjetas(w).length === 4 && tarjetas(w).every((a) => /Desarrollo/.test(a.closest('li').textContent) || ['Portainer', 'Code-Server', 'Rota', 'Whoami'].includes(a.dataset.tdApp)), 'filtrar por «Desarrollo»: 4 apps');
    ok(texto(w, '.td-cat[aria-selected="true"]').includes('Desarrollo'), 'la píldora queda marcada');
    ok(/Todas\s*14/.test(texto(w, '.td-cat')), 'los números no cambian al filtrar');
    clic(w, '.td-cat');
    await hasta(() => tarjetas(w).length === 14, 'volver a «Todas»');
    escribir(w, '#td-q', 'pizarra');
    await hasta(() => tarjetas(w).length === 1 && tarjeta(w, 'Excalidraw'), 'buscar «pizarra»: solo Excalidraw');
    escribir(w, '#td-q', 'nadaqueexista');
    await hasta(() => tarjetas(w).length === 0 && hay(w, '[data-td=limpiar]'), 'sin resultados: botón para limpiar');
    clic(w, '[data-td=limpiar]');
    await hasta(() => tarjetas(w).length === 14 && w.document.querySelector('#td-q').value === '', 'limpiar: todas otra vez');

    escribir(w, '#td-q', 'pizarra');
    w.location.hash = '#/tienda/app/1/Excalidraw';
    await espera(900);
    ok(hay(w, '.td-ficha') && !hay(w, '#td-cat-lista'), 'buscar y abrir una app enseguida: la búsqueda pendiente no tapa la ficha');
    await ir(w, 'tienda');
    await hasta(() => tarjetas(w).length > 0, 'de vuelta al catálogo');
    escribir(w, '#td-q', '');
    await hasta(() => tarjetas(w).length === 14, 'búsqueda vacía: todas otra vez');

    // ---- Fichas ----
    console.log('Fichas');
    await ficha(w, 'HomeAssistant');
    ok(hay(w, '.td-ficha .td-riesgos'), 'Home Assistant: permisos delicados en un recuadro de aviso');
    ok(/homeassistant|home-assistant/i.test(texto(w, '[aria-labelledby=td-img]')), 'muestra la imagen Docker');
    ok(hay(w, '#td-desc') && hay(w, '#td-pue') && hay(w, '#td-car'), 'descripción, puertos y carpetas');
    await ficha(w, 'Dashy');
    ok(/Ocupado/.test(texto(w, '.td-ficha')), 'Dashy: el puerto 8080 marcado «Ocupado»');
    await ficha(w, 'PiKVM');
    ok(!hay(w, '[data-td=instalar]') && /No compatible/.test(texto(w, '.td-ficha')), 'PiKVM: sin botón de instalar y «No compatible»');

    // ---- Instalar con puerto ocupado ----
    console.log('Instalar');
    await ficha(w, 'Dashy');
    clic(w, '[data-td=instalar]');
    await hasta(() => hay(w, '.td-capa input[data-interno]'), 'diálogo de instalar abierto');
    const radios = [...w.document.querySelectorAll('.td-capa [name=base]')];
    ok(radios.length >= 2 && radios[0].checked, 'carpetas sugeridas, la primera elegida');
    ok(w.document.querySelector('.td-capa input[data-interno]').getAttribute('aria-invalid') === 'true' && /ya está en uso/.test(texto(w, '.td-capa .td-puerto')), 'el puerto ocupado viene marcado');
    marcar(w, '.td-capa [name=base][value=""]');
    ok(!w.document.querySelector('.td-capa .td-otra').hidden, '«Otra carpeta» muestra el campo');
    escribir(w, '.td-capa .td-otra', 'relativa/mal');
    enviar(w);
    await hasta(() => /ruta completa/.test(errDlg(w)), 'carpeta sin / inicial: error');
    marcar(w, '.td-capa [name=base]');
    enviar(w);
    await hasta(() => /8080/.test(errDlg(w)) && w.document.querySelector('.td-capa input[data-interno]').getAttribute('aria-invalid') === 'true', 'instalar con el 8080: el 409 marca ese puerto', 6000);
    escribir(w, '.td-capa input[data-interno]', '0');
    enviar(w);
    await hasta(() => /entre 1 y 65535/.test(errDlg(w)), 'puerto 0: error');
    escribir(w, '.td-capa input[data-interno]', '8095');
    ok(w.document.querySelector('.td-capa input[data-interno]').getAttribute('aria-invalid') !== 'true', 'al cambiarlo se quita la marca');
    enviar(w);
    await hasta(() => !w.document.querySelector('.td-capa .td-espera').hidden, 'mientras instala: «puede tardar» (baja la imagen)');
    ok(w.document.querySelector('.td-capa').dataset.ocupada, 'y el diálogo no se cierra a medias');
    await hasta(() => hay(w, '.td-capa .td-hecho'), 'Dashy instalada', 8000);
    const abrirA = w.document.querySelector('.td-capa a.boton.primario');
    ok(abrirA && /^http:\/\/[^/]+:8095/.test(abrirA.getAttribute('href')), 'botón Abrir con el puerto elegido (8095)');
    ok([...w.document.querySelectorAll('.td-capa a, .td-capa button')].some((x) => /Ir al proyecto en Docker/.test(x.textContent)), 'botón «Ir al proyecto en Docker»');
    clic(w, '.td-capa [data-td-dlg=cerrar]');
    await hasta(() => !hay(w, '.td-capa') && /Instalada/.test(texto(w, '.td-ficha')), 'al cerrar, la ficha dice «Instalada»');

    // ---- Instalar con permisos delicados ----
    await ficha(w, 'HomeAssistant');
    clic(w, '[data-td=instalar]');
    await hasta(() => hay(w, '.td-capa [name=acepto]'), 'Home Assistant: riesgos y «Acepto estos permisos» en el diálogo');
    enviar(w);
    await hasta(() => /Acepto/.test(errDlg(w)), 'sin aceptar: no se envía');
    marcar(w, '.td-capa [name=acepto]');
    enviar(w);
    await hasta(() => hay(w, '.td-capa .td-hecho'), 'aceptando: instalada', 8000);
    clic(w, '.td-capa [data-td-dlg=cerrar]');

    // ---- La que no arranca ----
    await ficha(w, 'Rota');
    clic(w, '[data-td=instalar]');
    await hasta(() => hay(w, '.td-capa [type=submit]'), 'Rota: diálogo de instalar');
    enviar(w);
    await hasta(() => /no arrancó/.test(errDlg(w)), 'si no arranca (502): el error en el diálogo', 8000);
    clic(w, '.td-capa [data-td-dlg=cerrar]');

    // ---- Instalar desde el catálogo (destacada) y Uptime Kuma para la 428 de actualizar ----
    await ficha(w, 'UptimeKuma');
    clic(w, '[data-td=instalar]');
    await hasta(() => hay(w, '.td-capa [type=submit]'), 'Uptime Kuma: diálogo de instalar');
    enviar(w);
    await hasta(() => hay(w, '.td-capa .td-hecho'), 'Uptime Kuma instalada', 8000);
    clic(w, '.td-capa [data-td-dlg=cerrar]');

    // ---- Tiendas ----
    console.log('Tiendas');
    await ir(w, 'tienda/tiendas');
    await hasta(() => hay(w, '.td-tiendas [data-td=act-tienda]'), 'lista de tiendas');
    ok(/14 apps/.test(texto(w, '.td-tiendas')) && /CasaOS-AppStore/.test(texto(w, '.td-tiendas')), 'con su dirección y número de apps');
    clic(w, '[data-td=act-tienda]');
    await hasta(() => /actualizada/i.test(texto(w, '#aviso')), 'actualizar la tienda: aviso', 6000);
    ok(/Sin firma/.test(texto(w, '.td-tiendas')), 'una tienda sin firma lo dice');

    // ---- Tienda firmada: aceptar su clave ----
    console.log('Tienda firmada');
    clic(w, '[data-td=agregar]');
    await hasta(() => hay(w, '.td-capa input[name=url]'), 'diálogo de agregar');
    w.document.querySelector('.td-capa input[name=url]').value = 'https://github.com/casa/tienda-firmada';
    marcar(w, '.td-capa [name=entiendo]');
    enviar(w);
    await hasta(() => hay(w, '[data-td=clave-tienda]'), 'firmada: pide revisar su clave', 8000);
    ok(/4AD15F7B399BBB9D/.test(texto(w, '.td-clave-aviso')) && /Clave por aceptar/.test(texto(w, '.td-tiendas')), 'aviso con el id de la clave y «Clave por aceptar»');
    clic(w, '[data-td=clave-tienda]');
    await hasta(() => hay(w, '.td-capa [name=mi_contrasena]'), 'diálogo de la clave');
    ok(/4AD15F7B399BBB9D/.test(texto(w, '.td-capa')) && /RWSdu5s5/.test(texto(w, '.td-capa details')), 'enseña el id y la clave completa');
    enviar(w);
    await hasta(() => /contraseña/i.test(errDlg(w)), 'sin contraseña no se envía');
    w.document.querySelector('.td-capa [name=mi_contrasena]').value = 'contraseña nueva 123';
    enviar(w);
    await hasta(() => !hay(w, '.td-capa') && /Firmada/.test(texto(w, '.td-tiendas')) && !hay(w, '[data-td=clave-tienda]'), 'aceptada: «Firmada» y sin aviso', 8000);
    // Fuera otra vez (lo de después cuenta con una sola tienda).
    { const ts = await (await w.fetch('/api/tienda/tiendas')).json(); const f = ts.tiendas.find((t) => /firmada/.test(t.url)); await w.fetch(`/api/tienda/tiendas/${f.id}`, { method: 'DELETE' }); }

    // ---- Actualizar con 428 ----
    console.log('Actualizar y volver');
    await ir(w, 'tienda');
    await hasta(() => tarjeta(w, 'UptimeKuma') && /Actualización disponible/.test(tarjeta(w, 'UptimeKuma').textContent), 'tarjeta: «Actualización disponible»', 6000);
    await ficha(w, 'UptimeKuma');
    ok(/Actualización disponible/.test(texto(w, '.td-ficha')) && hay(w, '[data-td=actualizar]'), 'ficha: etiqueta y botón Actualizar');
    clic(w, '[data-td=actualizar]');
    await hasta(() => hay(w, '.td-capa [type=submit]'), 'diálogo de actualizar');
    ok(!hay(w, '.td-capa [name=acepto]'), 'sin casilla al principio');
    enviar(w);
    await hasta(() => hay(w, '.td-capa .td-riesgos') && hay(w, '.td-capa [name=acepto]'), 'la 428: muestra los riesgos y la casilla', 6000);
    enviar(w);
    await hasta(() => /Acepto/.test(errDlg(w)), 'sin marcarla: no se envía');
    marcar(w, '.td-capa [name=acepto]');
    enviar(w);
    await hasta(() => hay(w, '.td-capa .td-hecho') && hay(w, '.td-capa [data-td-res=volver]'), 'actualizada: ofrece «Volver a la versión anterior»', 8000);
    clic(w, '.td-capa [data-td-res=volver]');
    await hasta(() => /Volver/.test(texto(w, '#td-dlg-t')) && hay(w, '.td-capa [type=submit]'), 'diálogo de volver');
    enviar(w);
    await hasta(() => !hay(w, '.td-capa') && /versión anterior|volvi|vuelto/i.test(texto(w, '#aviso')), 'vuelve a la versión anterior', 6000);
    await hasta(() => !hay(w, '.td-ficha [data-td=volver]'), 'y ya no se ofrece volver otra vez');

    // ---- Quitar tienda ----
    console.log('Quitar');
    await ir(w, 'tienda/tiendas');
    await hasta(() => hay(w, '[data-td=quitar-tienda]'), 'botón Quitar');
    clic(w, '[data-td=quitar-tienda]');
    await hasta(() => hay(w, '.td-capa .boton.peligro[type=submit]'), 'pide confirmar');
    ok(/siguen|seguirán|funcionando/i.test(texto(w, '.td-capa')), 'avisa que las apps instaladas siguen funcionando');
    enviar(w);
    await hasta(() => !hay(w, '.td-capa') && (hay(w, '.td .vacia') || !hay(w, '[data-td=quitar-tienda]')), 'quitada: ya no hay tiendas', 6000);
    const r = await w.fetch('/api/docker/proyectos');
    const dk = await r.json();
    ok(JSON.stringify(dk).includes('dashy'), 'los proyectos instalados siguen en Docker');
    w.close();
  } catch (e) {
    fallos++; console.error(e);
  } finally { p.kill(); }

  // ---- Con Jellyfin ya instalado y con actualización ----
  const p2 = await arrancarFalsa(8790, ['--listo', '--tienda', '--equipos-tienda']);
  try {
    console.log('Con tienda precargada');
    const w = await abrir('http://localhost:8790');
    await entrar(w, 'admin');
    await ir(w, 'tienda');
    await hasta(() => tarjeta(w, 'Jellyfin'), 'catálogo directo, sin estado vacío');
    ok(/Instalada/.test(tarjeta(w, 'Jellyfin').textContent) && /Actualización disponible/.test(tarjeta(w, 'Jellyfin').textContent), 'Jellyfin: «Instalada» y «Actualización disponible»');
    ok(/Actualización disponible/.test(texto(w, '.td-hero')), 'también en la destacada');
    await ficha(w, 'Jellyfin');
    ok(hay(w, '[data-td=actualizar]') && [...w.document.querySelectorAll('.td-ficha a')].some((a) => /Abrir/.test(a.textContent)), 'ficha: Abrir y Actualizar');
    clic(w, '[data-td=actualizar]');
    await hasta(() => hay(w, '.td-capa [type=submit]'), 'diálogo de actualizar');
    enviar(w);
    await hasta(() => /Imágenes que cambian/.test(texto(w, '.td-capa .td-imagenes')) && /sha256:bbbbbbbbbbbb/.test(texto(w, '.td-capa .td-imagenes')), 'antes de aplicar enseña las imágenes que cambian (antes → ahora)', 6000);
    ok(!hay(w, '.td-capa .td-hecho'), 'y no actualiza hasta confirmar');
    enviar(w);
    await hasta(() => hay(w, '.id-capa form input[type=password]'), 'el portero pide la contraseña: se abre la ventana', 6000);
    ok(hay(w, '.id-capa [name=codigo_portero]') && !w.document.querySelector('.id-capa [data-id=portero]').hidden, 'y el código del portero de Docker');
    ok(/Déjalo vacío/.test(texto(w, '.id-capa [data-id=portero]')), 'sin QR todavía: explica que se puede dejar vacío para darlo de alta');
    // Prueba real del 25-dic: nadie tenía el código todavía. Vacío se manda y el portero devuelve el QR de alta.
    escribir(w, '.id-capa form input[type=password]', 'prueba1234'); clic(w, '.id-capa form [type=submit]');
    await hasta(() => hay(w, '.id-capa [data-id=alta] img') && /ABCDEFGHIJKLMNOP/.test(texto(w, '.id-capa [data-id=alta]')), 'la primera vez (sin código) enseña el QR y la clave del portero', 6000);
    ok(w.document.querySelector('.id-capa [data-id=sin-portero]').hidden, 'con el QR ya no dice que se deje vacío');
    escribir(w, '.id-capa form input[type=password]', 'prueba1234'); clic(w, '.id-capa form [type=submit]');
    await hasta(() => /Escribe el código del portero/.test(texto(w, '.id-capa .error')), 'con el QR a la vista, sin código no se manda');
    escribir(w, '.id-capa form input[type=password]', 'prueba1234'); escribir(w, '.id-capa [name=codigo_portero]', '246810'); clic(w, '.id-capa form [type=submit]');
    await hasta(() => hay(w, '.td-capa .td-hecho'), 'con la contraseña y el código del portero se actualiza (sin bucle) con las imágenes confirmadas', 8000);
    clic(w, '.td-capa [data-td-dlg=cerrar]');
    await hasta(() => !hay(w, '.td-capa') && hay(w, '.td-ficha [data-td=volver]') && !/Actualización disponible/.test(texto(w, '.td-ficha')), 'la ficha ofrece volver y ya no hay actualización');

    console.log('Desde compose.yml (25-dic)');
    await ir(w, 'tienda');
    await hasta(() => hay(w, '[data-td-compose]'), 'la tienda ofrece «Desde compose.yml»');
    clic(w, '[data-td-compose]'); w.location.hash = '#/docker/proyectos';
    await hasta(() => hay(w, '#dk-f-nuevo') && !w.document.querySelector('#dk-f-nuevo').hidden && hay(w, '#dk-f-nuevo input[type=file][name=yml]') && w.document.querySelector('#dk-f-nuevo [name=arrancar]').checked, 'abre el proyecto nuevo de Docker con «Abrir un archivo .yml» y «Ponerlo en marcha»');

    console.log('Apps instaladas en Inicio (prueba real del 25-dic)');
    await ir(w, 'inicio');
    await hasta(() => hay(w, '#ini-apps .ini-app') && /Jellyfin/.test(texto(w, '#ini-apps')) && /[1-9]\d* instaladas?/.test(texto(w, '#ini-apps-n')), 'Inicio enseña las apps instaladas de la tienda, con su número');

    console.log('Instalar en otro equipo (§5.35)');
    try { w.localStorage.removeItem('crewdeck.td.donde'); } catch (er) { /* */ }
    await ir(w, 'tienda');
    await hasta(() => tarjeta(w, 'Dashy'), 'catálogo');
    await ficha(w, 'Dashy');
    clic(w, '[data-td=instalar]');
    await hasta(() => hay(w, '.td-capa .td-donde:not([hidden]) [name=donde]'), '«Dónde»: aparece con equipos vinculados por SSH');
    const ops = [...w.document.querySelectorAll('.td-capa [name=donde]')];
    ok(ops.length === 3 && ops[0].checked && ops[0].value === '0', 'este servidor (elegido) y los dos equipos');
    const elegir = (v) => { const x = w.document.querySelector(`.td-capa [name=donde][value="${v}"]`); x.checked = true; x.dispatchEvent(new w.Event('change', { bubbles: true })); };
    elegir('2');
    await hasta(() => /no tiene Docker/.test(texto(w, '.td-capa .td-donde-nota')) && w.document.querySelector('.td-capa [type=submit]').disabled, 'equipo sin Docker: lo dice y no deja instalar');
    elegir('1');
    await hasta(() => /no hay portero/.test(texto(w, '.td-capa .td-donde-nota')) && w.document.querySelector('.td-capa [name=base]').value === '/home/lucas/crewdeck-datos', 'nas-casa: su carpeta personal y el aviso del portero');
    ok(!w.document.querySelector('.td-capa [type=submit]').disabled, 'y deja instalar');
    ok(!hay(w, '.td-capa .td-ocupado') || !/8080/.test(texto(w, '.td-capa .td-ocupado')), 'el aviso de puerto ocupado de este servidor desaparece en ese equipo');
    escribir(w, '.td-capa input[data-interno]', '8096');
    enviar(w);
    await hasta(() => /8096/.test(errDlg(w)) && /nas-casa/.test(errDlg(w)), 'puerto ocupado en ese equipo: 409', 6000);
    escribir(w, '.td-capa input[data-interno]', '8097');
    enviar(w);
    await hasta(() => hay(w, '.id-capa form input[type=password]'), 'pide la contraseña siempre (ventana)', 6000);
    ok(/nas-casa/.test(texto(w, '.id-capa')), 'la ventana dice en qué equipo se instala');
    escribir(w, '.id-capa form input[type=password]', 'prueba1234'); clic(w, '.id-capa form [type=submit]');
    await hasta(() => hay(w, '.td-capa .td-hecho'), 'instalada en nas-casa', 8000);
    const abrirB = w.document.querySelector('.td-capa a.boton.primario');
    ok(abrirB && /^http:\/\/192\.168\.0\.20:8097/.test(abrirB.getAttribute('href')), 'Abrir apunta a ese equipo y al puerto elegido');
    ok(/crewdeck-apps\/dashy/.test(texto(w, '.td-capa')) && [...w.document.querySelectorAll('.td-capa a')].some((x) => x.getAttribute('href') === '#/equipos'), 'dice dónde quedó y enlaza a Equipos');
    clic(w, '.td-capa [data-td-dlg=cerrar]');
    await hasta(() => !hay(w, '.td-capa'), 'cerrar');
    clic(w, '[data-td=instalar]');
    await hasta(() => { const x = w.document.querySelector('.td-capa [name=donde][value="1"]'); return x && x.checked; }, 'recuerda la última elección (nas-casa)');
    clic(w, '.td-capa [data-td-dlg=cerrar]');
    try { w.localStorage.removeItem('crewdeck.td.donde'); } catch (er) { /* */ }

    console.log('Desde GitHub o Forgejo (§5.34)');
    await ir(w, 'tienda');
    await hasta(() => hay(w, 'a[href="#/tienda/codigo"]'), 'botón «Desde GitHub o Forgejo» en el catálogo');
    await ir(w, 'tienda/codigo');
    await hasta(() => hay(w, '[data-td-cod] [name=url]'), 'página con el enlace');
    const fc = w.document.querySelector('[data-td-cod]'), mandar = (f) => f.querySelector('[type=submit]').click();
    mandar(fc);
    await hasta(() => /Pega el enlace/.test(texto(w, '[data-td-cod] .error')), 'sin enlace: lo pide');
    fc.elements.url.value = 'no es un enlace'; mandar(fc);
    await hasta(() => /dirección del repositorio/.test(texto(w, '[data-td-cod] .error')), 'enlace malo: lo dice el núcleo');
    fc.elements.url.value = 'https://github.com/dueno/app-sin-licencia'; mandar(fc);
    await hasta(() => hay(w, '[data-td-cod-i]'), 'analizado: informe y formulario', 6000);
    ok(/Sin licencia/.test(texto(w, '.td-cod-cab')) && /Riesgo alto/.test(texto(w, '.td-cod-av')) && /README\.md:5/.test(texto(w, '.td-cod-av')), 'licencia, avisos con su nivel y archivo:línea');
    ok(/1ce75d01b697/.test(texto(w, '.td-cod-inf .mono')), 'el commit fijado a la vista');
    const fi = w.document.querySelector('[data-td-cod-i]');
    ok(/\.\/codigo/.test(fi.elements.compose.value) && fi.elements.base_datos.value === '/srv/crewdeck', 'compose editable y carpeta de datos');
    ok(/ejecuta el código/.test(fi.textContent), 'avisa que construir ejecuta su código');
    mandar(fi);
    await hasta(() => /licencia/.test(texto(w, '[data-td-cod-i] .error')), 'sin marcar la licencia no sigue');
    fi.elements.acepto_licencia.checked = true; mandar(fi);
    await hasta(() => /riesgo alto/.test(texto(w, '[data-td-cod-i] .error')), 'sin marcar los avisos altos no sigue');
    fi.elements.acepto_alto.checked = true;
    fi.elements.compose.value = fi.elements.compose.value.replace('restart:', 'privileged: true\n    restart:');
    mandar(fi);
    await hasta(() => hay(w, '[data-td-cod-i] [name=acepto_riesgos]') && /privilegiado/.test(texto(w, '.td-cod-riesgos')), 'permisos delicados: los enseña y pide aceptarlos', 6000);
    fi.elements.acepto_riesgos.checked = true; mandar(fi);
    await hasta(() => /Construida e instalada/.test(texto(w, '.td-cod-inf')) && hay(w, '.td-cod-inf a[href*="docker/proyectos"]'), 'instalada: enlace al proyecto en Docker', 6000);
    // Construir en otro equipo (§5.35, fase 3).
    try { w.localStorage.removeItem('crewdeck.td.donde'); } catch (er) { /* */ }
    await ir(w, 'tienda'); await ir(w, 'tienda/codigo');
    await hasta(() => hay(w, '[data-td-cod] [name=url]'), 'otra vez la página');
    const fc2 = w.document.querySelector('[data-td-cod]');
    fc2.elements.url.value = 'https://github.com/dueno/app-buena'; mandar(fc2);
    await hasta(() => w.document.querySelectorAll('[data-td-cod-i] [name=donde]').length === 3, '«Dónde se construye»: este servidor y los dos equipos', 6000);
    const fi2 = w.document.querySelector('[data-td-cod-i]');
    const donde2 = (v) => { const x = fi2.querySelector(`[name=donde][value="${v}"]`); x.checked = true; x.dispatchEvent(new w.Event('change', { bubbles: true })); };
    donde2('2');
    await hasta(() => /no tiene Docker/.test(texto(w, '[data-td-cod-i] .td-donde-nota')) && fi2.querySelector('[type=submit]').disabled, 'equipo sin Docker: no deja construir');
    donde2('1');
    await hasta(() => fi2.elements.base_datos.value === '/home/lucas/crewdeck-datos' && /el código viaja allí/.test(texto(w, '[data-td-cod-i] .td-donde-nota')), 'nas-casa: su carpeta y el aviso de que el código se ejecuta allí');
    mandar(fi2);
    await hasta(() => hay(w, '.id-capa form input[type=password]') && /nas-casa/.test(texto(w, '.id-capa')), 'pide la contraseña y dice dónde se construye', 6000);
    escribir(w, '.id-capa form input[type=password]', 'prueba1234'); clic(w, '.id-capa form [type=submit]');
    await hasta(() => /Construida e instalada en nas-casa/.test(texto(w, '.td-cod-inf')) && hay(w, '.td-cod-inf a[href="#/equipos"]') && /crewdeck-apps/.test(texto(w, '.td-cod-inf')), 'construida en nas-casa: dónde quedó y enlace a Equipos', 6000);
    try { w.localStorage.removeItem('crewdeck.td.donde'); } catch (er) { /* */ }

    console.log('Versiones de las apps desde su código (§5.34, fase 2)');
    await ir(w, 'tienda'); await ir(w, 'tienda/codigo');
    await hasta(() => hay(w, '[data-td-ca-p="whoami"]'), 'lista «Tus apps desde su código»');
    ok(/Versión nueva: v1\.11\.0/.test(texto(w, '[data-td-ca-p="whoami"]')) && /v1\.10\.3/.test(texto(w, '[data-td-ca-p="whoami"]')), 'la instalada y el aviso de versión nueva');
    ok(!hay(w, '[data-td-ca-p="whoami"] [data-td-ca=volver]'), 'sin actualización previa: no hay «Volver»');
    clic(w, '[data-td-ca-p="whoami"] [data-td-ca=revisar]');
    await hasta(() => hay(w, '[data-td-ca-act]'), 'qué cambió: informe y botón de actualizar', 6000);
    const ca = w.document.querySelector('.td-ca-cambios');
    ok(/De v1\.10\.3 a v1\.11\.0/.test(ca.querySelector('h3').textContent) && /14 commits/.test(ca.textContent) && /3 archivos cambiados/.test(ca.textContent), 'de qué versión a cuál, commits y archivos');
    ok(/La licencia cambió/.test(ca.textContent) && ca.querySelectorAll('.td-ca-diff').length === 3, 'aviso de licencia, diffs de Dockerfile y LICENSE y la lista completa');
    ok(!ca.querySelector('script') && /<script>/.test(ca.querySelector('pre').textContent), 'el diff se enseña como texto (sin interpretar HTML)');
    const fa = w.document.querySelector('[data-td-ca-act]');
    fa.querySelector('[type=submit]').click();
    await hasta(() => /licencia/.test(texto(w, '[data-td-ca-act] .error')), 'sin marcar la licencia no actualiza');
    fa.elements.acepto_licencia.checked = true; fa.querySelector('[type=submit]').click();
    await hasta(() => hay(w, '.id-capa form input[type=password]') && /Construye y ejecuta/.test(texto(w, '.id-capa')), 'pide la contraseña y dice qué se ejecuta', 6000);
    escribir(w, '.id-capa form input[type=password]', 'prueba1234'); clic(w, '.id-capa form [type=submit]');
    await hasta(() => /v1\.11\.0/.test(texto(w, '[data-td-ca-p="whoami"] .td-ca-cab small')) && hay(w, '[data-td-ca-p="whoami"] [data-td-ca=volver]'), 'actualizada: en v1.11.0 y con «Volver a v1.10.3»', 6000);
    ok(/Volver a v1\.10\.3/.test(texto(w, '[data-td-ca-p="whoami"] [data-td-ca=volver]')) && !/Versión nueva/.test(texto(w, '[data-td-ca-p="whoami"]')), 'ya sin aviso de versión nueva');
    w.confirm = () => true;
    clic(w, '[data-td-ca-p="whoami"] [data-td-ca=volver]');
    await hasta(() => /v1\.10\.3/.test(texto(w, '[data-td-ca-p="whoami"] .td-ca-cab small')) && !hay(w, '[data-td-ca-p="whoami"] [data-td-ca=volver]'), 'volvió a v1.10.3 y ya no se puede volver otra vez', 6000);
    clic(w, '[data-td-ca-p="whoami"] [data-td-ca=revisar]');
    await hasta(() => /Está al día/.test(texto(w, '[data-td-ca-p="whoami"] .td-ca-res')), 'buscar versión nueva: «Está al día»', 6000);

    console.log('Apps en otros equipos (§5.35, fase 5)');
    await ir(w, 'tienda');
    await hasta(() => hay(w, '[data-td-eq-enlace]') && !w.document.querySelector('[data-td-eq-enlace]').hidden, 'el catálogo enlaza «Apps en otros equipos» (hay apps)', 6000);
    await ir(w, 'tienda/equipos');
    await hasta(() => w.document.querySelectorAll('[data-td-eqa]').length === 2, 'las dos apps de nas-casa', 6000);
    const eqLi = (i) => w.document.querySelector(`[data-td-eqa="${i}"]`);
    ok(/nas-casa/.test(eqLi(0).textContent) && /Versión nueva en la tienda/.test(eqLi(0).textContent) && eqLi(0).querySelector('[data-td-eqb=actualizar]'), 'la de la tienda: equipo, aviso y «Actualizar»');
    ok(/v1\.10\.3/.test(eqLi(1).textContent) && /Versión nueva: v1\.11\.0/.test(eqLi(1).textContent) && eqLi(1).querySelector('[data-td-eqb=revisar]'), 'la de código: versión, aviso y «Ver qué cambió»');
    ok(!hay(w, '[data-td-eqb=volver]'), 'sin actualizaciones previas: no hay «Volver»');
    eqLi(0).querySelector('[data-td-eqb=actualizar]').click();
    await hasta(() => hay(w, '.td-capa [type=submit]'), 'diálogo de actualizar');
    enviar(w);
    await hasta(() => /Imágenes que cambian/.test(texto(w, '.td-capa .td-imagenes')), 'enseña las imágenes que cambian antes', 6000);
    enviar(w);
    await hasta(() => hay(w, '.id-capa form input[type=password]') && /nas-casa/.test(texto(w, '.id-capa')), 'pide la contraseña y dice en qué equipo', 6000);
    ok(!hay(w, '.id-capa [name=codigo_portero]') || w.document.querySelector('.id-capa [data-id=portero]').hidden, 'sin código del portero (allí no hay)');
    escribir(w, '.id-capa form input[type=password]', 'prueba1234'); clic(w, '.id-capa form [type=submit]');
    await hasta(() => hay(w, '.td-capa .td-hecho'), 'actualizada', 6000);
    clic(w, '.td-capa [data-td-dlg=cerrar]');
    await hasta(() => !hay(w, '.td-capa') && hay(w, '[data-td-eqa="0"] [data-td-eqb=volver]') && !/Versión nueva en la tienda/.test(texto(w, '[data-td-eqa="0"]')), 'ya sin aviso y con «Volver a la anterior»', 6000);
    clic(w, '[data-td-eqa="0"] [data-td-eqb=volver]');
    await hasta(() => hay(w, '.td-capa [type=submit]') && /Web en equipo \(nas-casa\)/.test(texto(w, '.td-capa')), 'diálogo de volver con el equipo');
    enviar(w);
    await hasta(() => !hay(w, '.td-capa') && !hay(w, '[data-td-eqa="0"] [data-td-eqb=volver]') && /Versión nueva en la tienda/.test(texto(w, '[data-td-eqa="0"]')), 'volvió: otra vez con la versión nueva disponible', 6000);
    clic(w, '[data-td-eqa="1"] [data-td-eqb=revisar]');
    await hasta(() => hay(w, '[data-td-eqa="1"] [data-td-ca-act]'), 'qué cambió en la de código', 6000);
    ok(/De v1\.10\.3 a v1\.11\.0/.test(texto(w, '[data-td-eqa="1"] .td-ca-cambios h3')) && /6 commits/.test(texto(w, '[data-td-eqa="1"]')), 'de qué versión a cuál y cuántos commits');
    ok(/\/api\/tienda\/equipos\/1\/apps\/whoami\/actualizar/.test(w.document.querySelector('[data-td-eqa="1"] [data-td-ca-act]').dataset.url), 'el formulario actualiza en el equipo (no aquí)');
    w.document.querySelector('[data-td-eqa="1"] [data-td-ca-act] [type=submit]').click();
    await hasta(() => hay(w, '.id-capa form input[type=password]') && /nas-casa/.test(texto(w, '.id-capa')), 'pide la contraseña: se construye en nas-casa', 6000);
    escribir(w, '.id-capa form input[type=password]', 'prueba1234'); clic(w, '.id-capa form [type=submit]');
    await hasta(() => /v1\.11\.0/.test(texto(w, '[data-td-eqa="1"] .td-ca-cab small')) && hay(w, '[data-td-eqa="1"] [data-td-eqb=volver]'), 'actualizada en el equipo: v1.11.0 y «Volver»', 6000);

    console.log('Apps de la tienda desde su código y revisión por un agente (§5.34, fases 3 y 4)');
    await ir(w, 'tienda');
    await hasta(() => tarjeta(w, 'Whoami'), 'Whoami en el catálogo');
    await ficha(w, 'Whoami');
    ok(hay(w, '.td-ficha [data-td=codigo]') && !hay(w, '.td-ficha [data-td=instalar]'), 'ficha: «Construir desde el código» en vez de «Instalar»');
    ok(/github\.com\/traefik\/whoami/.test(texto(w, '.td-fuente')) && /v1\.11\.0 · 7e1f0b4ad9c2/.test(texto(w, '.td-fuente')), 'de dónde sale el código: repo, versión y commit');
    ok(!/Construye su imagen desde código/.test(texto(w, '.td-riesgos')), 'el «construye desde código» no sale como permiso delicado (ya lo explica)');
    clic(w, '.td-ficha [data-td=codigo]');
    await hasta(() => hay(w, '.td-fuente .td-cod-inf [data-td-cod-i]'), 'análisis con el formulario de construir', 6000);
    ok(/compose de la tienda/.test(texto(w, '.td-cod-inf')) && /no está firmada/.test(texto(w, '.td-cod-inf')), 'dice que el compose es de la tienda y que esta no está firmada');
    clic(w, '.td-cod-inf [data-td-cod-rev]');
    await hasta(() => hay(w, '[data-td-cod-rev-enviar]') || /No hay salas con agentes/.test(texto(w, '.td-cod-rev')), 'pedir revisión: elegir sala y agente', 6000);
    if (hay(w, '[data-td-cod-rev-enviar]')) {
      ok(/no puede aprobar ni instalar/.test(texto(w, '.td-cod-rev')), 'avisa de que el agente solo opina');
      clic(w, '[data-td-cod-rev-enviar]');
      await hasta(() => /Pedido en la sala/.test(texto(w, '.td-cod-rev')), 'pedido en la sala, con enlace', 6000);
    }
    w.close();
  } catch (e) {
    fallos++; console.error(e);
  } finally { p2.kill(); }

  // ---- S5c: tienda oficial y aviso en Inicio ----
  const p3 = await arrancarFalsa(8792, ['--listo', '--usuarios', '--tienda', '--oficial']);
  try {
    console.log('Tienda oficial y aviso en Inicio');
    const w = await abrir('http://localhost:8792');
    await entrar(w, 'admin');
    await ir(w, 'inicio');
    await hasta(() => /1 app tiene versión nueva/.test(texto(w, '#ini-tienda-act')), 'Inicio: «1 app tiene versión nueva»');
    const enl = w.document.querySelector('#ini-tienda-act a');
    ok(enl && /Jellyfin/.test(enl.textContent) && enl.getAttribute('href') === '#/tienda/app/2/Jellyfin', 'Inicio: enlace a la ficha de Jellyfin');
    enl.click();
    await hasta(() => hay(w, '.td-ficha [data-td=actualizar]') && /Jellyfin/.test(texto(w, '.td-ficha')), 'el aviso lleva a la ficha con «Actualizar»');
    ok(!hay(w, '.td-ficha .td-oficial'), 'Jellyfin viene de CasaOS: sin distintivo de oficial');
    await ir(w, 'tienda/app/1/Excalidraw');
    await hasta(() => hay(w, '.td-ficha .td-oficial'), 'una app de la oficial lleva el distintivo «Oficial»');

    await ir(w, 'tienda/tiendas');
    await hasta(() => w.document.querySelectorAll('.td-tienda').length === 2, 'Tiendas: dos tiendas');
    const lis = [...w.document.querySelectorAll('.td-tienda')];
    ok(lis[0].querySelector('.td-oficial') && /crewdeck-apps/.test(lis[0].textContent) && !lis[1].querySelector('.td-oficial'), 'la oficial va primero y con su distintivo');
    ok(/se ponen al día solas cada 12 h/.test(texto(w, '.td-pie')), 'dice que se ponen al día solas cada 12 h');
    ok(!hay(w, '[data-td=oficial]'), 'sin botón de volver a poner la oficial (está puesta)');
    lis[0].querySelector('[data-td=quitar-tienda]').click();
    await hasta(() => /no vuelve sola/.test(texto(w, '.td-capa')), 'quitar la oficial avisa de que no vuelve sola');
    enviar(w);
    await hasta(() => !hay(w, '.td-capa') && w.document.querySelectorAll('.td-tienda').length === 1 && hay(w, '[data-td=oficial]'), 'quitada: aparece «Volver a poner la tienda oficial»', 6000);
    clic(w, '[data-td=oficial]');
    await hasta(() => w.document.querySelectorAll('.td-tienda').length === 2 && !hay(w, '[data-td=oficial]') && /Tienda oficial puesta/.test(texto(w, '#aviso')), 'vuelve a estar, primero', 6000);
    ok(w.document.querySelector('.td-tienda .td-oficial'), 'con su distintivo');

    // Sin ninguna tienda y con la oficial quitada: el estado vacío ofrece volver a ponerla.
    for (let i = 0; i < 2; i++) {
      clic(w, '[data-td=quitar-tienda]');
      await hasta(() => hay(w, '.td-capa [type=submit]'), 'diálogo de quitar');
      enviar(w);
      await hasta(() => !hay(w, '.td-capa'), 'quitada', 6000);
      await ir(w, 'tienda/tiendas');
      await hasta(() => w.document.querySelectorAll('.td-tienda').length === 1 - i, 'quedan ' + (1 - i));
    }
    await ir(w, 'tienda');
    await hasta(() => hay(w, '.td .vacia [data-td=oficial].primario') && hay(w, '.td .vacia [data-td=agregar]'), 'estado vacío: «Volver a poner la tienda oficial» y «Agregar tienda»');
    clic(w, '.td .vacia [data-td=oficial]');
    await hasta(() => tarjetas(w).length === 14, 'con la oficial puesta otra vez se ve su catálogo', 6000);
    w.close();

    const wm = await abrir('http://localhost:8792');
    await entrar(wm, 'lucia');
    await espera(600);
    ok(!hay(wm, '.ini-act'), 'miembro: sin aviso de versiones nuevas en Inicio');
    wm.close();
  } catch (e) {
    fallos++; console.error(e);
  } finally { p3.kill(); }
  console.log(`\n${pasos - fallos} de ${pasos} comprobaciones bien`);
  process.exit(fallos ? 1 : 0);
})();
