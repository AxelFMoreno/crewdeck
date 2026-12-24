/* Prueba con jsdom del encargo 38 (fase 5, X3): VPN dentro de Red. Apagada, detectar, encender, añadir (QR, copiar, descargar y
   cierre con aviso), lista y refresco, cambiar, quitar, apagar, sin WireGuard, caída, sin NAT y permisos.
     NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-vpn-dom.cjs */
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
const V = '#rd-vpn';
const err = (w, f) => { const e = w.document.querySelector(`[data-vp-form="${f}"] .error`); return e && !e.hidden ? e.textContent : ''; };
const mandar = (w, f) => enviar(w, w.document.querySelector(`[data-vp-form="${f}"]`));
const campo = (w, f, n, v) => escribir(w, `[data-vp-form="${f}"] [name=${n}]`, v);
const fila = (w, n) => [...w.document.querySelectorAll('.vp-lista li')].find((x) => x.querySelector('b').textContent === n);

(async () => {
  const U = (p) => 'http://localhost:' + p, ps = await Promise.all([
    arrancarFalsa(8871, ['--listo', '--usuarios']), arrancarFalsa(8872, ['--listo', '--usuarios', '--vpn', '--vpn-sin-nat']),
    arrancarFalsa(8873, ['--listo', '--sin-wireguard']), arrancarFalsa(8874, ['--listo', '--vpn-caida', '--vpn-sin-internet'])]);
  try {
    console.log('Apagada y encender');
    const w = await abrir(U(8871)), d = w.document, api1 = await apiComo(U(8871), 'admin');
    await entrar(w, 'admin'); await ir(w, 'red');
    await hasta(() => d.querySelector('[data-vp-form=activar]'), 'formulario de encender');
    ok(/Apagada/.test(texto(w, V + ' .tit')) && /no queda expuesto/.test(texto(w, '.vp-intro')), 'explica para qué sirve');
    ok(/51820 UDP/.test(texto(w, '.vp-router')) && /192\.168\./.test(texto(w, '.vp-router')), 'recuerda redirigir el puerto a la IP del servidor');
    ok(/servicio externo/.test(texto(w, '#vp-dir-a')), 'avisa que Detectar pregunta fuera');
    campo(w, 'activar', 'puerto', '51999');
    ok(/51999 UDP/.test(texto(w, '.vp-router')), 'el recordatorio sigue al puerto');
    mandar(w, 'activar'); ok(/dirección pública/.test(err(w, 'activar')), 'pide la dirección');
    campo(w, 'activar', 'endpoint', 'https://casa.ejemplo.net:443'); mandar(w, 'activar'); ok(/sin https/.test(err(w, 'activar')), 'ni https ni puerto');
    campo(w, 'activar', 'endpoint', '192.168.0.9'); ok(!d.querySelector('.vp-priv').hidden && /privada/.test(texto(w, '.vp-priv')), 'avisa de una IP privada');
    clic(w, '[data-vp=detectar]');
    await hasta(() => d.querySelector('#vp-dir').value === '203.0.113.24' && /Compárala/.test(texto(w, '.vp-priv')), 'Detectar rellena la IP');
    campo(w, 'activar', 'puerto', '80'); mandar(w, 'activar'); ok(/1024 a 65535/.test(err(w, 'activar')), 'puerto fuera de rango');
    campo(w, 'activar', 'puerto', '51999');
    campo(w, 'activar', 'dns', '192.168.0'); mandar(w, 'activar'); ok(/IPv4/.test(err(w, 'activar')) && d.querySelector('.vp-mas').open, 'DNS malo: abre las opciones');
    clic(w, '[data-vp=dns]'); ok(d.querySelector('#vp-dns').value === '192.168.0.1', 'sugiere el DNS del router');
    mandar(w, 'activar'); ok(/contraseña/.test(err(w, 'activar')), 'pide mi contraseña');
    clic(w, '[data-rd=nombre]');
    ok(d.querySelector('#vp-dir').value === '203.0.113.24', 'repintar Red no borra lo escrito');
    campo(w, 'activar', 'mi_contrasena', 'mala'); mandar(w, 'activar');
    await hasta(() => /no es correcta/.test(err(w, 'activar')) && d.querySelector(V + ' [name=mi_contrasena]').value === '', 'contraseña incorrecta');
    campo(w, 'activar', 'mi_contrasena', 'prueba1234'); campo(w, 'activar', 'subred', '8.8.8.0/24'); mandar(w, 'activar');
    await hasta(() => /Subred no válida/.test(err(w, 'activar')), 'error del servidor');
    campo(w, 'activar', 'subred', '10.80.0.0/24'); mandar(w, 'activar');
    await hasta(() => /Encendida/.test(texto(w, V + ' .tit')), 'encendida');
    ok(/203\.0\.113\.24:51999/.test(texto(w, '.vp-datos')) && /Todavía no hay dispositivos/.test(texto(w, V)), 'dirección y lista vacía');
    const e1 = (await api1('GET', '/api/vpn')).datos;
    ok(e1.puerto === 51999 && e1.subred === '10.80.0.0/24' && e1.dns[0] === '192.168.0.1', 'se guardó todo');

    console.log('Añadir un dispositivo');
    clic(w, '[data-vp=nuevo]');
    ok(d.querySelector('[name=todo]').checked === false && /más lento/.test(texto(w, '.vp-casilla')), '«todo el tráfico» desmarcada y explicada');
    mandar(w, 'nuevo'); ok(/nombre/.test(err(w, 'nuevo')), 'pide nombre');
    campo(w, 'nuevo', 'nombre', 'Celular <b>'); mandar(w, 'nuevo');
    await hasta(() => d.querySelector('.vp-qr img'), 'diálogo con QR');
    ok(/Celular <b>/.test(texto(w, '#bk-dlg-t')) && /^data:image\/svg/.test(d.querySelector('.vp-qr img').src) && /Solo la verás esta vez/.test(texto(w, '.bk-capa')), 'aviso y nombre escapado');
    ok(/Escanear/.test(texto(w, '.vp-pasos')) && /\[Peer\]/.test(texto(w, '.bk-capa code')), 'pasos y configuración');
    let preguntas = 0; w.confirm = () => { preguntas++; return false; };
    d.querySelector('.bk-capa').dispatchEvent(new w.MouseEvent('click', { bubbles: true, cancelable: true }));
    d.querySelector('.bk-capa .ar-dialogo').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
    clic(w, '.bk-capa .ib');
    ok(preguntas === 3 && d.querySelector('.bk-capa'), 'clic fuera, Escape y la X preguntan antes de perderla');
    let bajado = null;
    w.URL.createObjectURL = (b) => { bajado = { b }; return 'blob:x'; }; w.URL.revokeObjectURL = () => {};
    w.HTMLAnchorElement.prototype.click = function () { bajado.nombre = this.download; };
    clic(w, '[data-vp-dlg=descargar]');
    ok(bajado && /^[\w-]{1,15}\.conf$/.test(bajado.nombre) && bajado.b.size > 100, 'descarga el .conf');
    clic(w, '.bk-capa .ib');
    ok(preguntas === 3 && !d.querySelector('.bk-capa'), 'guardada: cierra sin preguntar');
    await hasta(() => fila(w, 'Celular <b>') && d.activeElement.dataset.vp === 'nuevo', 'aparece en la lista y devuelve el foco');
    ok(/Todavía no se ha conectado/.test(fila(w, 'Celular <b>').textContent) && !/PrivateKey/.test(d.body.innerHTML), 'en la lista y sin rastro de la clave');
    clic(w, '[data-vp=nuevo]'); campo(w, 'nuevo', 'nombre', 'celular <B>'); mandar(w, 'nuevo');
    await hasta(() => /Ya hay un dispositivo/.test(err(w, 'nuevo')), 'nombre repetido');
    w.document.execCommand = () => true;
    campo(w, 'nuevo', 'nombre', 'Laptop'); marcar(w, '[name=todo]'); mandar(w, 'nuevo');
    await hasta(() => d.querySelector('.vp-qr img'), 'segundo dispositivo');
    ok(/0\.0\.0\.0\/0/.test(texto(w, '.bk-capa code')), 'con todo el tráfico');
    clic(w, '[data-vp-dlg=copiar]'); await espera(50); clic(w, '.bk-capa .ib');
    ok(preguntas === 3 && !d.querySelector('.bk-capa'), 'copiada: tampoco pregunta');

    console.log('Lista, refresco, quitar y cambiar');
    const w2 = await abrir(U(8872)), d2 = w2.document, api2 = await apiComo(U(8872), 'admin');
    const plazos = []; const st = w2.setTimeout.bind(w2); w2.setTimeout = (f, ms, ...a) => { if (ms === 10000) { plazos.push(f); return 0; } return st(f, ms, ...a); };
    await entrar(w2, 'admin'); await ir(w2, 'red');
    await hasta(() => d2.querySelectorAll('.vp-lista li').length === 4, 'cuatro dispositivos');
    const cel = () => fila(w2, 'Celular de Lucas');
    ok(/Conectado/.test(cel().textContent) && cel().querySelector('.vivo') && /Desde 189\.203\.0\.14\b/.test(cel().textContent) && !/41822/.test(cel().textContent), 'conectado, punto y de dónde');
    ok(/Bajó .*MB.*Subió .*MB/.test(cel().textContent) && !fila(w2, 'Laptop').querySelector('.vivo') && /hace 5 horas/.test(fila(w2, 'Laptop').textContent), 'tráfico y último contacto');
    ok(/iptables/.test(texto(w2, V)), 'avisa si falta iptables');
    const rec = texto(w2, '.vp-rec');
    ok(/dos pasos/.test(rec) && /más de un mes/.test(rec) && /por dispositivo/.test(rec) && /una vez al mes/.test(rec) && d2.querySelectorAll('.vp-rec .pend').length === 3, 'recomendaciones del servidor y fijas');
    clic(w2, '[data-vp=cambiar]'); campo(w2, 'cambiar', 'endpoint', 'otra.ejemplo.net');
    await api2('POST', '/api/vpn/dispositivos', { nombre: 'Desde otra parte' });
    ok(plazos.length >= 1, 'se refresca cada 10 s'); plazos[plazos.length - 1]();
    await hasta(() => fila(w2, 'Desde otra parte'), 'el refresco trae lo nuevo');
    ok(d2.querySelector('#vp-dir').value === 'otra.ejemplo.net', 'sin borrar lo que escribo');
    ok(/desde ahora/.test(texto(w2, '#vp-f-cambiar')), 'solo vale para los nuevos');
    campo(w2, 'cambiar', 'dns', '1.1.1.1, 9.9.9.9'); mandar(w2, 'cambiar');
    await hasta(() => /otra\.ejemplo\.net:51820/.test(texto(w2, '.vp-datos')) && /9\.9\.9\.9/.test(texto(w2, '.vp-datos')), 'dirección y DNS cambiados');
    const id = cel().querySelector('[data-vp=quitar]').dataset.id;
    cel().querySelector('[data-vp=quitar]').click();
    ok(/al momento/.test(texto(w2, '.vp-conf')) && d2.activeElement.dataset.vp === 'q-no', 'confirma antes de quitar');
    clic(w2, '[data-vp=q-no]'); ok(!d2.querySelector('.vp-conf') && d2.activeElement.dataset.id === id, 'cancelar devuelve el foco');
    cel().querySelector('[data-vp=quitar]').click(); clic(w2, '[data-vp=q-si]');
    await hasta(() => !cel() && d2.querySelectorAll('.vp-lista li').length === 4, 'quitado');
    const buena = w2.fetch; w2.fetch = () => Promise.reject(new Error('sin red'));
    plazos[plazos.length - 1]();
    await hasta(() => /No se pudo actualizar/.test(texto(w2, V)) && d2.querySelectorAll('.vp-lista li').length === 4, 'sin conexión: conserva lo último');
    w2.fetch = buena; plazos[plazos.length - 1]();
    await hasta(() => !/No se pudo actualizar/.test(texto(w2, V)), 'vuelve sola');

    console.log('Apagar');
    clic(w2, '[data-vp=apagar]'); ok(/Los dispositivos se conservan/.test(texto(w2, '#vp-f-apagar')), 'dice qué pasa al apagar');
    campo(w2, 'apagar', 'mi_contrasena', 'mala'); mandar(w2, 'apagar');
    await hasta(() => /no es correcta/.test(err(w2, 'apagar')), 'contraseña incorrecta');
    campo(w2, 'apagar', 'mi_contrasena', 'prueba1234'); mandar(w2, 'apagar');
    await hasta(() => /Apagada/.test(texto(w2, V + ' .tit')) && d2.querySelectorAll('.vp-lista li').length === 4 && !d2.querySelector('[data-vp=nuevo]'), 'apagada, con sus dispositivos');
    ok(d2.querySelector('[name=subred]').readOnly && /configuración nueva/.test(texto(w2, '.vp-cambio')), 'con dispositivos la red no se cambia');
    const antes = plazos.length; await ir(w2, 'inicio'); await espera(100);
    ok(plazos.length === antes, 'fuera de Red no sigue preguntando');

    console.log('Sin WireGuard, caída y permisos');
    const w3 = await abrir(U(8873)); await entrar(w3, 'admin'); await ir(w3, 'red');
    await hasta(() => /Falta WireGuard/.test(texto(w3, V)) && /wireguard-tools/.test(texto(w3, V)), 'sin WireGuard');
    const w4 = await abrir(U(8874)); await entrar(w4, 'admin'); await ir(w4, 'red');
    await hasta(() => /No arrancó/.test(texto(w4, V)) && w4.document.querySelector('#vp-dir').value === 'casa.ejemplo.net', 'configurada pero caída');
    clic(w4, '[data-vp=detectar]'); await hasta(() => /hay internet/.test(err(w4, 'activar')), 'Detectar sin internet');
    clic(w4, '[data-vp=apagar]'); ok(w4.document.querySelector('#vp-f-apagar'), 'se puede dejar apagada');
    const us = (await api1('GET', '/api/usuarios')).datos.usuarios.find((u) => u.rol !== 'administrador' && u.activo !== false);
    const w5 = await abrir(U(8871)); await entrar(w5, us.usuario); await ir(w5, 'red');
    ok(!w5.document.querySelector(V), 'quien no administra no la ve');
  } catch (e) {
    fallos++; console.log('  MAL  · excepción:', e && e.stack || e);
  } finally {
    for (const v of ventanas) try { v.close(); } catch (e) { /* nada */ }
    ps.forEach((p) => p.kill());
    console.log(`\n${pasos - fallos}/${pasos} bien${fallos ? ` · ${fallos} mal` : ''}`);
    process.exit(fallos ? 1 : 0);
  }
})();
