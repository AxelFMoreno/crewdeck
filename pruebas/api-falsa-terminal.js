'use strict';
/*
  Terminal falsa para la API de pruebas («Contrato de S2b» de PLAN-FASE2.md).
  - GET/POST /api/terminal/pase: vuelve a confirmar (código TOTP si la cuenta lo tiene, si no la contraseña).
    Mal → 403 {pide}; 5 fallos seguidos → 429. El pase es de un solo uso y caduca en 60 s.
  - WebSocket /api/docker/contenedores/{id}/terminal?pase=…&cols=…&filas=…: un intérprete de juguete
    (echo, pwd, hostname, stty size, clear, exit). Antes de abrir: 403 / 409 / 429 como el núcleo.
    Con --terminal-cae la conexión se corta sin «fin» (el navegador ve 1006).
*/
const crypto = require('crypto');

module.exports = function crearTerminal({ json, error, opcion, hash, TOTP_FIJO, usuarioDe, contenedores, equipos = () => [] }) {
  const MAX = 4;
  const PASES = new Map();
  let abiertas = 0, fallos = 0;
  const pide = (u) => (u.totp_activo ? 'codigo' : 'contrasena');

  function apiTerminal(req, res, ruta, m, cuerpo, yo) {
    if (ruta !== '/api/terminal/pase') return false;
    if (yo.rol !== 'administrador') { error(res, 403, 'Solo un administrador puede abrir una terminal'); return true; }
    if (m === 'GET') { json(res, 200, { pide: pide(yo), abiertas, max: MAX }); return true; }
    if (m !== 'POST') { error(res, 405, 'Método no permitido.'); return true; }
    if (fallos >= 5) { error(res, 429, 'Demasiados intentos fallidos. Espera unos minutos.'); return true; }
    const ok = yo.totp_activo
      ? String(cuerpo.codigo || '').replace(/\s/g, '') === TOTP_FIJO
      : typeof cuerpo.contrasena === 'string' && hash(cuerpo.contrasena, yo.sal) === yo.hash;
    if (!ok) { fallos++; error(res, 403, yo.totp_activo ? 'El código no es válido' : 'La contraseña no es correcta', { pide: pide(yo) }); return true; }
    fallos = 0;
    const pase = crypto.randomBytes(18).toString('hex');
    PASES.set(pase, { usuario: yo.usuario, caduca: Date.now() + 60e3 });
    json(res, 200, { pase, caduca_seg: 60 });
    return true;
  }

  // ---------- WebSocket mínimo (RFC 6455, sin extensiones) ----------
  const trama = (op, datos) => {
    const n = datos.length;
    const cab = n < 126 ? Buffer.from([0x80 | op, n]) : n < 65536 ? Buffer.from([0x80 | op, 126, n >> 8, n & 255]) : (() => { const b = Buffer.alloc(10); b[0] = 0x80 | op; b[1] = 127; b.writeBigUInt64BE(BigInt(n), 2); return b; })();
    return Buffer.concat([cab, datos]);
  };
  const negar = (sock, cod, txt) => { sock.end(`HTTP/1.1 ${cod} ${txt}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n`); };

  function upgrade(req, sock) {
    const url = new URL(req.url, 'http://x');
    const mt = url.pathname.match(/^\/api\/docker\/contenedores\/([^/]+)\/terminal$/);
    const me = url.pathname.match(/^\/api\/equipos\/(\d+)\/terminal$/);
    if (!mt && !me) return negar(sock, 404, 'Not Found');
    const yo = usuarioDe(req);
    if (!yo) return negar(sock, 401, 'Unauthorized');
    const p = PASES.get(url.searchParams.get('pase') || '');
    PASES.delete(url.searchParams.get('pase') || '');
    if (!p || p.usuario !== yo.usuario || p.caduca < Date.now()) return negar(sock, 403, 'Forbidden');
    // Un equipo se trata como un contenedor en marcha; su prompt es el de su usuario.
    const eq = me && equipos().find((x) => x.id === Number(me[1]));
    const ct = me ? (eq && { nombre: eq.nombre, estado: 'running', usuario: eq.usuario }) : contenedores().find((c) => c.id === mt[1] || c.nombre === mt[1]);
    if (!ct) return negar(sock, 404, 'Not Found');
    if (ct.protegido) return negar(sock, 403, 'Forbidden');
    if (ct.estado !== 'running') return negar(sock, 409, 'Conflict');
    if (abiertas >= MAX) return negar(sock, 429, 'Too Many Requests');
    const clave = crypto.createHash('sha1').update(req.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64');
    sock.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${clave}\r\n\r\n`);
    abiertas++;
    console.log(`[terminal] abierta en «${ct.nombre}» (${abiertas}/${MAX})`);

    let cols = Number(url.searchParams.get('cols')) || 80, filas = Number(url.searchParams.get('filas')) || 24;
    let linea = '', vivo = true, resto = Buffer.alloc(0);
    const prompt = ct.usuario ? `\x1b[1;32m${ct.usuario}@${ct.nombre}\x1b[0m:\x1b[1;34m~\x1b[0m$ ` : `\x1b[1;32mroot@${ct.nombre}\x1b[0m:\x1b[1;34m/\x1b[0m# `;
    const sale = (t) => vivo && sock.write(trama(2, Buffer.from(t)));
    const cerrar = (fin, motivo) => {
      if (!vivo) return;
      if (fin !== undefined) sock.write(trama(1, Buffer.from(JSON.stringify(motivo ? { fin, motivo } : { fin }))));
      sock.write(trama(8, Buffer.from([0x03, 0xe8])));
      vivo = false; sock.end();
    };
    const ejecutar = (cmd) => {
      const [c, ...args] = cmd.trim().split(/\s+/);
      if (!c) return;
      if (c === 'echo') return sale(args.join(' ') + '\r\n');
      if (c === 'pwd') return sale((ct.usuario ? `/home/${ct.usuario}` : '/') + '\r\n');
      if (c === 'whoami') return sale((ct.usuario || 'root') + '\r\n');
      if (c === 'hostname') return sale(ct.nombre + '\r\n');
      if (c === 'stty' && args[0] === 'size') return sale(`${filas} ${cols}\r\n`);
      if (c === 'clear') return sale('\x1b[H\x1b[2J');
      if (c === 'ls') return sale('bin  etc  home  root  srv  tmp  usr  var\r\n');
      return sale(`sh: ${c}: not found\r\n`);
    };
    const teclas = (t) => {
      for (const ch of t) {
        if (ch === '\r' || ch === '\n') {
          sale('\r\n');
          const cmd = linea; linea = '';
          if (cmd.trim() === 'exit') return cerrar(0);
          ejecutar(cmd); sale(prompt);
        } else if (ch === '\x7f' || ch === '\b') { if (linea) { linea = linea.slice(0, -1); sale('\b \b'); } }
        else if (ch === '\x03') { linea = ''; sale('^C\r\n' + prompt); }
        else if (ch === '\x04') { if (!linea) return cerrar(0); }
        else if (ch >= ' ') { linea += ch; sale(ch); }
      }
    };
    const mensaje = (op, datos) => {
      if (op === 8) return cerrar();
      if (op === 9) return sock.write(trama(10, datos));
      if (op === 1) {
        const t = datos.toString();
        if (t.startsWith('{')) { try { const j = JSON.parse(t); if (Array.isArray(j.tam)) { [cols, filas] = j.tam; console.log(`[terminal] tamaño ${cols}×${filas}`); return; } } catch (e) { /* teclas */ } }
        return teclas(t);
      }
      if (op === 2) teclas(datos.toString());
    };
    sock.on('data', (d) => {
      resto = Buffer.concat([resto, d]);
      while (resto.length >= 2) {
        const op = resto[0] & 15, masc = resto[1] & 128;
        let n = resto[1] & 127, i = 2;
        if (n === 126) { if (resto.length < 4) return; n = resto.readUInt16BE(2); i = 4; } else if (n === 127) { if (resto.length < 10) return; n = Number(resto.readBigUInt64BE(2)); i = 10; }
        const k = masc ? resto.slice(i, i + 4) : null;
        if (masc) i += 4;
        if (resto.length < i + n) return;
        const datos = Buffer.from(resto.slice(i, i + n));
        if (k) for (let j = 0; j < n; j++) datos[j] ^= k[j & 3];
        resto = resto.slice(i + n);
        mensaje(op, datos);
      }
    });
    sock.on('close', () => { vivo = false; abiertas--; console.log(`[terminal] cerrada (${abiertas}/${MAX})`); });
    sock.on('error', () => {});
    sale(`Terminal de prueba en ${ct.nombre} (${cols}×${filas}). Prueba: echo hola, stty size, exit\r\n${prompt}`);
    if (opcion('terminal-cae')) setTimeout(() => { vivo = false; sock.destroy(); }, 1500);
  }

  return { apiTerminal, upgrade };
};
