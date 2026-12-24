/* Prueba con jsdom del RAID en Discos (S3b): crear, estado con progreso, degradado, añadir, formatear y quitar.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-raid-dom.cjs */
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
const $ = (w, s, r) => (r || w.document).querySelector(s);
const tarjeta = (w, md) => $(w, `[data-raid="/dev/${md}"]`);
const chip = (w, md) => texto(w, `[data-raid="/dev/${md}"] [data-raid-chip]`).trim();
const progreso = (w, md) => { const b = $(w, `[data-raid="/dev/${md}"] [data-raid-estado] [role=progressbar]`); return b ? Number(b.getAttribute('aria-valuenow')) : null; };
const panel = (w, md) => $(w, `[data-dc-panel="${md}"]`);
async function discos(base) {
  const w = await abrir(base);
  await entrar(w, 'admin');
  await ir(w, 'discos');
  await hasta(() => w.document.querySelector('.dc-raids'), 'sección RAID en Discos', 6000);
  return w;
}

(async () => {
  const B = 'http://localhost:8780';
  const p = await arrancarFalsa(8780, ['--listo', '--raid']);
  const p2 = await arrancarFalsa(8781, ['--listo', '--raid', '--sin-mdadm']);
  const p3 = await arrancarFalsa(8782, ['--listo']);
  try {
    console.log('Lectura');
    const w = await discos(B);
    ok(/Crear RAID/.test(texto(w, '[data-dc-raid-crear]')) && !$(w, '[data-dc-raid-crear]').disabled, 'botón «Crear RAID» activo');
    ok(tarjeta(w, 'md0') && tarjeta(w, 'md1'), 'una tarjeta por RAID (md0, md1)');
    ok(/fotos/.test(texto(w, '[data-raid="/dev/md0"] h3')) && /RAID 1 · Espejo/.test(texto(w, '[data-raid="/dev/md0"] .dc-tit small')), 'md0: nombre «fotos» y «RAID 1 · Espejo»');
    ok(chip(w, 'md0') === 'Sincronizando' && progreso(w, 'md0') > 0, 'md0: sincronizando con barra (' + progreso(w, 'md0') + ' %)');
    ok(tarjeta(w, 'md0').querySelectorAll('.dc-r-miem li').length === 2 && /sde/.test(texto(w, '[data-raid="/dev/md0"] .dc-r-miem')), 'md0: sus dos discos');
    ok($(w, '[data-raid="/dev/md0"] [data-dc-raid-quitar]').disabled && $(w, '[data-raid="/dev/md0"] [data-dc-formatear]').disabled, 'md0 montado: Quitar y Formatear desactivados');
    ok(chip(w, 'md1') === 'Degradado' && /falta un disco/.test(texto(w, '[data-raid="/dev/md1"] .dc-degradado')) && /aguanta|pierde todo/.test(texto(w, '[data-raid="/dev/md1"] .dc-degradado')), 'md1: degradado visible y explicado');
    ok($(w, '[data-raid="/dev/md1"] .dc-degradado [data-dc-raid-anadir]') && $(w, '[data-raid="/dev/md1"] .dc-r-falta'), 'md1: botón «Añadir disco» y hueco «Falta un disco»');
    const sde = $(w, '[data-disco="sde"]');
    ok(sde && /En RAID/.test(texto(w, '[data-disco="sde"] .dc-chips')) && $(w, '.dc-en-raid', sde), 'sde: chip «En RAID» y explicación');
    ok(!$(w, '[data-dc-formatear]', sde) && !$(w, '[data-dc-montar]', sde), 'sde: ni Formatear ni Montar sueltos');
    ok($(w, '[data-disco="vdc"] [data-dc-formatear]'), 'vdc (libre): sí ofrece Formatear');

    console.log('Progreso que se refresca');
    const antes = progreso(w, 'md0');
    await hasta(() => progreso(w, 'md0') > antes || chip(w, 'md0') === 'Bien', 'md0: la barra avanza sola', 5000);
    await hasta(() => chip(w, 'md0') === 'Bien' && progreso(w, 'md0') === null, 'md0: termina y queda «Bien»', 12000);

    console.log('Crear');
    clic(w, '[data-dc-raid-crear]');
    const f = '[data-dc-form="raid-crear"]';
    await hasta(() => $(w, f), 'formulario de crear abierto');
    const discosF = [...w.document.querySelectorAll(`${f} input[name=disco]`)].map((x) => x.value);
    ok(discosF.includes('/dev/vdc') && discosF.includes('/dev/vdd') && !discosF.includes('/dev/sde') && !discosF.includes('/dev/nvme0n1') && !discosF.includes('/dev/sda'), 'solo discos libres (' + discosF.join(',') + ')');
    ok(w.document.querySelectorAll(`${f} input[name=nivel]`).length === 5 && $(w, `${f} input[name=nivel][value="1"]`).checked, 'cinco tipos, RAID 1 por defecto');
    ok(/se pierde todo/.test(texto(w, `${f} .dc-sin-prot`)), 'RAID 0 avisa que no protege');
    ok(/Se borra todo/.test(texto(w, `${f} .dc-peligro`)), 'aviso rojo de borrado');
    marcar(w, `${f} input[name=disco][value="/dev/vdc"]`);
    ok(/necesita al menos 2 discos: llevas 1/.test(texto(w, `${f} [data-dc-raid-resumen]`)), 'con un disco explica que faltan');
    marcar(w, `${f} input[name=disco][value="/dev/vdd"]`);
    marcar(w, `${f} input[name=nivel][value="5"]`);
    ok(/RAID 5 necesita al menos 3/.test(texto(w, `${f} [data-dc-raid-resumen]`)), 'RAID 5 con dos discos: no alcanza');
    marcar(w, `${f} input[name=nivel][value="1"]`);
    ok(/aguanta 1 disco roto/.test(texto(w, `${f} [data-dc-raid-resumen]`)), 'RAID 1 con dos discos: resumen de espacio y protección');
    escribir(w, `${f} [name=nombre]`, 'pruebas');
    ok(texto(w, `${f} [data-dc-raid-nom]`) === 'pruebas' && $(w, `${f} [data-dc-final]`).disabled, 'sin confirmar el nombre no deja crear');
    escribir(w, `${f} [name=confirmar]`, 'prueba');
    ok($(w, `${f} [data-dc-final]`).disabled, 'confirmación distinta: sigue desactivado');
    escribir(w, `${f} [name=confirmar]`, 'pruebas');
    escribir(w, `${f} [name=contrasena]`, 'mala');
    ok(!$(w, `${f} [data-dc-final]`).disabled, 'nombre confirmado: ya deja crear');
    clic(w, `${f} [data-dc-final]`);
    await hasta(() => /contraseña no es correcta/.test(texto(w, `${f} .error`)), 'contraseña mala: 403 tal cual');
    escribir(w, `${f} [name=contrasena]`, 'prueba1234');
    clic(w, `${f} [data-dc-final]`);
    await hasta(() => tarjeta(w, 'md2') && /RAID «pruebas» creado \(\/dev\/md2\)/.test(avisoTxt(w)), 'RAID creado: tarjeta md2 y aviso', 6000);
    ok(/En RAID/.test(texto(w, '[data-disco="vdc"] .dc-chips')) && !$(w, '[data-disco="vdc"] [data-dc-formatear]'), 'vdc ya está en el RAID: sin Formatear suelto');

    console.log('Añadir disco a un RAID degradado');
    clic(w, '[data-raid="/dev/md1"] .dc-degradado [data-dc-raid-anadir]');
    const fa = '[data-dc-form="raid-anadir"]';
    await hasta(() => $(w, fa), 'formulario de añadir abierto');
    ok($(w, `${fa} input[value="/dev/sdi"]`).checked && !$(w, `${fa} input[value="/dev/sdi"]`).disabled, 'propone sdi (4 TB)');
    const chico = $(w, `${fa} input[value="/dev/sdc"]`);
    ok(!chico || chico.disabled, 'un disco más pequeño no se puede elegir');
    escribir(w, `${fa} [name=contrasena]`, 'prueba1234');
    clic(w, `${fa} button[type=submit]`);
    await hasta(() => /se está reparando/.test(avisoTxt(w)) && chip(w, 'md1') === 'Reparando', 'md1: añadido y reparando', 6000);
    ok(!$(w, '[data-raid="/dev/md1"] .dc-degradado') && /Reparando/.test(texto(w, '[data-raid="/dev/md1"] .dc-r-miem')), 'md1: sin aviso rojo mientras repara; sdi «Reparando»');
    await hasta(() => chip(w, 'md1') === 'Bien', 'md1: reparado, «Bien»', 15000);

    console.log('Formatear y quitar');
    clic(w, '[data-raid="/dev/md1"] [data-dc-formatear]');
    await hasta(() => $(w, '[data-dc-form="formatear"]'), 'formatear md1: formulario');
    escribir(w, '[data-dc-form="formatear"] [name=confirmar]', 'md1');
    escribir(w, '[data-dc-form="formatear"] [name=contrasena]', 'prueba1234');
    clic(w, '[data-dc-form="formatear"] button[type=submit]');
    await hasta(() => !$(w, '[data-dc-form="formatear"]') && /md1|formatead/i.test(avisoTxt(w)), 'md1 formateado', 8000);
    const bq = $(w, '[data-raid="/dev/md1"] [data-dc-raid-quitar]');
    ok(bq && !bq.disabled, 'md1 sin montar: Quitar activo');
    clic(w, '[data-raid="/dev/md1"] [data-dc-raid-quitar]');
    const fq = '[data-dc-form="raid-quitar"]';
    await hasta(() => $(w, fq), 'quitar: formulario');
    ok(/sdg, sdh, sdi/.test(texto(w, `${fq} .dc-peligro`)), 'dice qué discos quedan libres');
    escribir(w, `${fq} [name=confirmar]`, 'md');
    ok($(w, `${fq} [data-dc-final]`).disabled, 'sin el nombre exacto no deja quitar');
    escribir(w, `${fq} [name=confirmar]`, 'md1');
    escribir(w, `${fq} [name=contrasena]`, 'prueba1234');
    clic(w, `${fq} [data-dc-final]`);
    await hasta(() => !tarjeta(w, 'md1') && /RAID md1 quitado/.test(avisoTxt(w)), 'md1 quitado', 6000);
    ok(!/En RAID/.test(texto(w, '[data-disco="sdg"] .dc-chips')) && $(w, '[data-disco="sdg"] [data-dc-formatear]'), 'sdg queda libre');
    w.close();

    console.log('Sin mdadm');
    const w2 = await discos('http://localhost:8781');
    ok(!$(w2, '[data-dc-raid-crear]') && /falta <code>mdadm<\/code>|falta mdadm/i.test($(w2, '.dc-raids').innerHTML), 'sin mdadm: sin botón y con la explicación');
    ok(tarjeta(w2, 'md1') && !$(w2, '[data-raid="/dev/md1"] [data-dc-raid-anadir]'), 'sin mdadm: se ve el RAID pero no se puede añadir disco');
    w2.close();

    console.log('Sin RAID');
    const w3 = await discos('http://localhost:8782');
    ok($(w3, '[data-dc-raid-crear]') && !w3.document.querySelector('.dc-raid'), 'sin RAID: botón Crear y ninguna tarjeta');
    w3.close();
  } catch (e) { fallos++; console.log('ERROR', e); }
  finally { p.kill(); p2.kill(); p3.kill(); }
  console.log(`\n${pasos - fallos}/${pasos} bien`);
  process.exit(fallos ? 1 : 0);
})();
