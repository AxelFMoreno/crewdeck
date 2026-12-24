// probar.js (Crewdeck): abre una página en Chromium y devuelve en JSON lo que pasó y una captura.
//
// Red (auditoría del 21-dic): Chromium sale solo por un proxy propio en 127.0.0.1 que decide cada conexión con la IP
// a la que de verdad se va a conectar (la resuelve, la comprueba y se conecta a esa misma, así un DNS que cambia de
// respuesta no sirve de nada). Nada de la red de casa: rangos privados, el propio equipo, 172.17.0.1 de Docker…
// La única excepción es la dirección pedida cuando es de casa (probar una web de casa es justo el uso): ese host, con
// el puerto pedido (y su pareja 80/443), y solo hacia las IPs que tenía al empezar.
// Va por proxy y no con page.route porque page.route no ve los WebSocket ni lo que piden los service workers, y no
// sabe a qué IP se conectará Chromium.
'use strict';
const net = require('net');
const http = require('http');
const dns = require('dns');
const N = 20, corta = (s, n) => String(s).slice(0, n);

const PRIVADAS = new net.BlockList();
for (const [r, p] of [['0.0.0.0', 8], ['10.0.0.0', 8], ['100.64.0.0', 10], ['127.0.0.0', 8], ['169.254.0.0', 16], ['172.16.0.0', 12],
  ['192.0.0.0', 24], ['192.168.0.0', 16], ['198.18.0.0', 15], ['224.0.0.0', 4], ['240.0.0.0', 4]]) PRIVADAS.addSubnet(r, p, 'ipv4');
for (const [r, p] of [['::', 128], ['::1', 128], ['fc00::', 7], ['fe80::', 10], ['ff00::', 8]]) PRIVADAS.addSubnet(r, p, 'ipv6');

/** La IPv4 que lleva dentro una IPv6 (::ffff:a.b.c.d, ::a.b.c.d o 64:ff9b::a.b.c.d), o null. */
function v4Dentro(ip6) {
  let h;
  try { h = new URL('http://[' + ip6 + ']/').hostname.slice(1, -1); } catch (e) { return null; }
  const m = /^(?:::ffff:|64:ff9b::|::)([0-9a-f]{1,4}):([0-9a-f]{1,4})$/.exec(h);
  if (!m) return null;
  const a = parseInt(m[1], 16), b = parseInt(m[2], 16);
  return [a >> 8, a & 255, b >> 8, b & 255].join('.');
}

/** ¿Es de casa (o no se puede salir a ella)? Lo que no es una IP tampoco pasa. */
function privada(ip) {
  const t = net.isIP(ip);
  if (t === 4) return PRIVADAS.check(ip, 'ipv4');
  if (t === 6) {
    const v4 = v4Dentro(ip);
    return v4 ? PRIVADAS.check(v4, 'ipv4') : PRIVADAS.check(ip, 'ipv6');
  }
  return true;
}

function limpiarHost(h) {
  h = String(h || '').toLowerCase();
  if (h.startsWith('[') && h.endsWith(']')) h = h.slice(1, -1);
  return h.replace(/\.$/, '');
}

/**
 * La excepción para la dirección pedida, decidida una vez al empezar con las IPs de ese momento (`direcciones`).
 * Solo si todas son de casa; si no, null (una web de fuera no tiene excepción ninguna).
 */
function casaDe(url, direcciones) {
  let u;
  try { u = new URL(url); } catch (e) { return null; }
  if (u.protocol !== 'http:' && u.protocol !== 'https:') return null;
  const ips = (direcciones || []).filter((d) => net.isIP(d));
  if (!ips.length || !ips.every(privada)) return null;
  const puerto = Number(u.port) || (u.protocol === 'https:' ? 443 : 80);
  const puertos = puerto === 80 || puerto === 443 ? [80, 443] : [puerto];
  return { host: limpiarHost(u.hostname), puertos, ips };
}

/**
 * Para una conexión a host:puerto, con lo que acaba de responder el DNS: { ips } a las que se puede conectar, o
 * { motivo } por el que no. La excepción va por nombre y puerto, pero con las IPs de `casa` (las del principio).
 */
function decidir(host, puerto, direcciones, casa) {
  host = limpiarHost(host);
  if (!Number.isInteger(puerto) || puerto < 1 || puerto > 65535) return { motivo: 'puerto no válido' };
  if (casa && host === casa.host && casa.puertos.includes(puerto)) return { ips: casa.ips };
  const publicas = (direcciones || []).filter((d) => net.isIP(d) && !privada(d));
  if (publicas.length) return { ips: publicas };
  return { motivo: direcciones && direcciones.length ? 'red de casa' : 'no se encontró el nombre' };
}

async function resolver(host) {
  host = limpiarHost(host);
  if (net.isIP(host)) return [host];
  try { return (await dns.promises.lookup(host, { all: true, verbatim: true })).map((x) => x.address); } catch (e) { return []; }
}

/** Un `lookup` que solo devuelve las IPs ya comprobadas: la conexión va a una de ellas y a ninguna otra. */
function fijo(ips) {
  return (_h, o, cb) => {
    if (typeof o === 'function') { cb = o; o = {}; }
    if (o && o.all) cb(null, ips.map((address) => ({ address, family: net.isIP(address) })));
    else cb(null, ips[0], net.isIP(ips[0]));
  };
}

/** El proxy (HTTP y CONNECT) en 127.0.0.1, en un puerto libre. Apunta lo que bloquea en `bloqueadas`. */
function proxy(casa, bloqueadas) {
  const destino = async (host, puerto) => {
    const d = decidir(host, puerto, await resolver(host), casa);
    if (!d.ips && bloqueadas.length < N) bloqueadas.push(corta('bloqueada (' + d.motivo + '): ' + limpiarHost(host) + ':' + puerto, 400));
    return d.ips || null;
  };
  const srv = http.createServer(async (req, res) => {
    // HTTP sin cifrar: Chromium manda la dirección completa.
    let u;
    try { u = new URL(req.url); } catch (e) { res.writeHead(400).end(); return; }
    if (u.protocol !== 'http:') { res.writeHead(400).end(); return; }
    const puerto = Number(u.port) || 80;
    const ips = await destino(u.hostname, puerto);
    if (!ips) {
      res.writeHead(403, { 'content-type': 'text/plain; charset=utf-8' }).end('Crewdeck: la caja de pruebas no entra en la red de casa');
      return;
    }
    const cab = Object.assign({}, req.headers);
    delete cab['proxy-connection'];
    delete cab['proxy-authorization'];
    const sal = http.request({ host: limpiarHost(u.hostname), lookup: fijo(ips), port: puerto, method: req.method, path: u.pathname + u.search, headers: cab, setHost: false, timeout: 30000 }, (r) => {
      res.writeHead(r.statusCode, r.rawHeaders);
      r.pipe(res);
    });
    sal.on('timeout', () => sal.destroy());
    sal.on('error', () => { if (!res.headersSent) res.writeHead(502); res.end(); });
    req.pipe(sal);
  });
  srv.on('connect', async (req, cli, cabeza) => {
    cli.on('error', () => {});
    const m = /^(\[[0-9a-fA-F:.]+\]|[^:[\]]+):(\d{1,5})$/.exec(req.url || '');
    const ips = m && await destino(m[1], Number(m[2]));
    if (!ips) { cli.end('HTTP/1.1 403 Forbidden\r\n\r\n'); return; }
    const s = net.connect({ host: limpiarHost(m[1]), port: Number(m[2]), lookup: fijo(ips) }, () => {
      cli.write('HTTP/1.1 200 Connection Established\r\n\r\n');
      if (cabeza && cabeza.length) s.write(cabeza);
      s.pipe(cli);
      cli.pipe(s);
    });
    s.setTimeout(30000, () => s.destroy());
    s.on('error', () => cli.destroy());
    s.once('connect', () => s.setTimeout(0));
  });
  return new Promise((ok, mal) => { srv.once('error', mal); srv.listen(0, '127.0.0.1', () => ok(srv)); });
}

async function principal() {
  const { chromium } = require('/home/pwuser/caja/node_modules/playwright');
  const a = JSON.parse(Buffer.from(process.argv[2] || '', 'base64').toString());
  let casa = null;
  try { casa = casaDe(a.url, await resolver(new URL(a.url).hostname)); } catch (e) {}
  const bloqueadas = [];
  const srv = await proxy(casa, bloqueadas);
  // Playwright añade «<-loopback>» a las excepciones del proxy: así también 127.0.0.1 y localhost pasan por él.
  delete process.env.PLAYWRIGHT_DISABLE_FORCED_CHROMIUM_PROXIED_LOOPBACK;
  const b = await chromium.launch({
    proxy: { server: 'http://127.0.0.1:' + srv.address().port },
    // WebRTC manda UDP sin pasar por el proxy; QUIC tampoco iría por él.
    args: ['--force-webrtc-ip-handling-policy=disable_non_proxied_udp', '--disable-quic'],
  });
  const ctx = await b.newContext(a.movil
    ? { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true }
    : { viewport: { width: 1366, height: 800 } });
  const p = await ctx.newPage();
  const consola = [], red = [];
  p.on('console', (m) => { if (m.type() === 'error' && consola.length < N) consola.push(corta(m.text(), 500)); });
  p.on('pageerror', (e) => { if (consola.length < N) consola.push(corta(e, 500)); });
  p.on('requestfailed', (r) => { if (red.length < N) red.push(corta(((r.failure() || {}).errorText || 'falló') + ' ' + r.url(), 400)); });
  p.on('response', (r) => { if (r.status() >= 400 && red.length < N) red.push(corta(r.status() + ' ' + r.url(), 400)); });
  let estado = null, error = null, captura = null;
  try { const r = await p.goto(a.url, { waitUntil: 'load', timeout: 30000 }); estado = r ? r.status() : null; await p.waitForTimeout(800); }
  catch (e) { error = corta(String(e.message || e).split('\n')[0], 400); }
  try { captura = (await p.screenshot({ fullPage: !!a.completa, timeout: 15000 })).toString('base64'); } catch (e) {}
  const titulo = corta(await p.title().catch(() => ''), 300);
  const salida = JSON.stringify({ estado, url: p.url(), titulo, consola, red: red.concat(bloqueadas), bloqueadas, error, captura }) + '\n';
  await b.close();
  srv.close();
  // El proxy puede tener conexiones abiertas: se sale en cuanto la salida está escrita.
  process.stdout.write(salida, () => process.exit(0));
}

if (require.main === module) {
  principal().catch((e) => { process.stdout.write(JSON.stringify({ error: corta(e.message || e, 400) }) + '\n', () => process.exit(1)); });
} else {
  module.exports = { privada, v4Dentro, casaDe, decidir, limpiarHost, resolver, proxy };
}
