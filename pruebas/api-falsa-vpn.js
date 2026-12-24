'use strict';
/*
  VPN falsa para la API de pruebas (PLAN-FASE5.md, «Contrato de X3»).
  - GET|PUT /api/vpn, POST /api/vpn/activar | apagar, POST /api/vpn/dispositivos, DELETE /api/vpn/dispositivos/{id}, GET /api/vpn/ip-publica.
  Sin opciones está apagada y sin dispositivos. --vpn: encendida con cuatro dispositivos (uno conectado, uno con todo el tráfico y uno viejo).
  --sin-wireguard: falta wireguard-tools. --vpn-caida: configurada, pero no arrancó. --vpn-sin-nat: falta iptables.
  --vpn-sin-internet: «Detectar» da 502. Las claves de las configuraciones son inventadas.
*/
const crypto = require('crypto');
module.exports = function crearVpn({ json, error, opcion, qr }) {
  const ahora = () => Math.floor(Date.now() / 1000);
  const espera = (ms) => new Promise((ok) => setTimeout(ok, ms));
  const MB = 1024 ** 2, DIA = 86400;
  const puesta = opcion('vpn') || opcion('vpn-caida');
  const c = { activa: puesta, puerto: 51820, subred: '10.73.0.0/24', endpoint: puesta ? 'casa.ejemplo.net' : '', dns: puesta ? ['192.168.0.1'] : [] };
  let sig = 1;
  const disp = [];
  const poner = (nombre, todo, dias, x) => disp.push({ id: sig, nombre, ip: `10.73.0.${sig++ + 1}`, todo_trafico: todo, creado: ahora() - dias * DIA, creado_por: 'admin', vivo: false, ultimo_saludo: null, desde: null, recibido: 0, enviado: 0, ...x });
  if (puesta) {
    poner('Celular de Lucas', false, 12, { vivo: true, desde: '189.203.0.14:41822', recibido: 18.4 * MB, enviado: 212 * MB });
    poner('Laptop', true, 9, { ultimo_saludo: ahora() - 5 * 3600, desde: '201.141.7.90:51820', recibido: 96 * MB, enviado: 1340 * MB });
    poner('Tableta vieja', false, 80, { ultimo_saludo: ahora() - 47 * DIA, desde: '189.203.0.14:60211', recibido: 2 * MB, enviado: 9 * MB });
    poner('Celular de Lucía', false, 0, {});
  }
  const ipv4 = (s) => typeof s === 'string' && /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/.test(s);
  const endpointValido = (s) => ipv4(s) || (s.length <= 253 && s.includes('.') && !/^[\d.]+$/.test(s) && s.split('.').every((e) => /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(e)));
  const dnsValido = (d) => Array.isArray(d) && d.length <= 3 && d.every(ipv4);
  const subredValida = (s) => { const [ip, p] = s.split('/'), o = ipv4(ip) ? ip.split('.').map(Number) : null; return !!o && p === '24' && o[3] === 0 && (o[0] === 10 || (o[0] === 172 && o[1] >= 16 && o[1] <= 31) || (o[0] === 192 && o[1] === 168)); };
  const MAL_DNS = 'DNS no válido: hasta tres direcciones IPv4';
  const clave = () => crypto.randomBytes(32).toString('base64');

  function vista(yo) {
    const t = ahora(), activa = c.activa && !opcion('vpn-caida') && !opcion('sin-wireguard');
    const dispositivos = disp.map(({ vivo, ...d }) => {
      if (!activa) return { ...d, conectado: false, ultimo_saludo: null, desde: null, recibido: 0, enviado: 0 };
      if (!vivo) return { ...d, conectado: false };
      return { ...d, conectado: true, ultimo_saludo: t - (t % 120), recibido: d.recibido + (t % 100000) * 900, enviado: d.enviado + (t % 100000) * 7000 };
    });
    const rec = [];
    if (!yo.totp_activo) rec.push({ clave: 'totp', texto: 'Activa la verificación en dos pasos en tu cuenta: con la VPN, cualquiera con un dispositivo tuyo llega a la pantalla de entrada.' });
    if (disp.some((d) => d.todo_trafico)) rec.push({ clave: 'todo', texto: 'Hay dispositivos que mandan todo su tráfico por la VPN: es más lento y gasta la conexión de casa. Si no lo necesitas, crea su configuración otra vez solo con la red de casa.' });
    if (disp.some((d) => d.creado < t - 30 * DIA && (!d.ultimo_saludo || d.ultimo_saludo < t - 30 * DIA))) rec.push({ clave: 'viejos', texto: 'Hay dispositivos que no se conectan desde hace más de un mes: si ya no los usas, quítalos.' });
    return { instalada: !opcion('sin-wireguard'), activa, configurada: c.activa, puerto: c.puerto, subred: c.subred, endpoint: c.endpoint, dns: c.dns, red_casa: ['192.168.0.0/24'],
      puerta_enlace: '192.168.0.1', reenvio: activa, cortafuegos: false, nat: !opcion('vpn-sin-nat'), dispositivos, recomendaciones: rec };
  }

  async function apiVpn(req, res, ruta, m, cuerpo, yo, contrasenaBien) {
    if (ruta !== '/api/vpn' && !ruta.startsWith('/api/vpn/')) return false;
    const mal = (cod, txt) => (error(res, cod, txt), true), bien = (d, cod = 200) => (json(res, cod, d), true);
    if (!yo) return mal(401, 'Inicia sesión.');
    if (yo.rol !== 'administrador') return mal(403, 'Solo un administrador puede hacer esto');
    const b = cuerpo || {};
    if (ruta === '/api/vpn' && m === 'GET') return bien(vista(yo));
    if (ruta === '/api/vpn' && m === 'PUT') {
      const n = { ...c };
      if (b.endpoint !== undefined) { n.endpoint = String(b.endpoint).trim().toLowerCase(); if (!endpointValido(n.endpoint)) return mal(400, 'Dirección no válida'); }
      if (b.dns !== undefined) { if (!dnsValido(b.dns)) return mal(400, MAL_DNS); n.dns = b.dns; }
      Object.assign(c, n);
      return bien({ endpoint: c.endpoint, dns: c.dns });
    }
    if (ruta === '/api/vpn/ip-publica' && m === 'GET') {
      await espera(300);
      return opcion('vpn-sin-internet') ? mal(502, 'No se pudo averiguar la IP pública (¿hay internet?)') : bien({ ip: '203.0.113.24' });
    }
    if (ruta === '/api/vpn/activar' && m === 'POST') {
      await espera(300);
      if (!contrasenaBien(b.mi_contrasena)) return mal(403, 'Tu contraseña no es correcta');
      const endpoint = String(b.endpoint || '').trim().toLowerCase();
      if (!endpointValido(endpoint)) return mal(400, 'Escribe la dirección pública de tu casa: su IP o un nombre (por ejemplo, de un DNS dinámico)');
      const puerto = b.puerto === undefined ? c.puerto : b.puerto, subred = b.subred === undefined ? c.subred : String(b.subred).trim(), dns = b.dns === undefined ? c.dns : b.dns;
      if (!Number.isInteger(puerto) || puerto < 1024 || puerto > 65535) return mal(400, 'Puerto no válido (de 1024 a 65535)');
      if (!subredValida(subred)) return mal(400, 'Subred no válida: una red privada /24, como 10.73.0.0/24');
      if (subred !== c.subred && disp.length) return mal(409, 'Para cambiar la subred quita antes los dispositivos y las sedes (sus configuraciones usan la subred actual)');
      if (!dnsValido(dns)) return mal(400, MAL_DNS);
      if (opcion('sin-wireguard')) return mal(501, 'Falta WireGuard en el equipo');
      Object.assign(c, { activa: true, endpoint, puerto, subred, dns });
      return bien({ activa: true, nat: !opcion('vpn-sin-nat'), cortafuegos: false });
    }
    if (ruta === '/api/vpn/apagar' && m === 'POST') {
      if (!contrasenaBien(b.mi_contrasena)) return mal(403, 'Tu contraseña no es correcta');
      c.activa = false;
      return bien({ activa: false });
    }
    if (ruta === '/api/vpn/dispositivos' && m === 'POST') {
      if (!c.activa) return mal(409, 'Enciende la VPN antes de añadir dispositivos');
      const nombre = String(b.nombre || '').trim();
      if (!nombre || [...nombre].length > 40) return mal(400, 'Ponle un nombre de hasta 40 letras (por ejemplo, «Celular de Lucas»)');
      if (disp.some((d) => d.nombre.toLowerCase() === nombre.toLowerCase())) return mal(409, 'Ya hay un dispositivo con ese nombre');
      poner(nombre, !!b.todo_trafico, 0, {});
      const d = disp[disp.length - 1];
      const configuracion = `[Interface]\nPrivateKey = ${clave()}\nAddress = ${d.ip}/32\n${c.dns.length ? `DNS = ${c.dns.join(', ')}\n` : ''}\n[Peer]\nPublicKey = ${clave()}\nEndpoint = ${c.endpoint}:${c.puerto}\nAllowedIPs = ${d.todo_trafico ? '0.0.0.0/0, ::/0' : `${c.subred}, 192.168.0.0/24`}\nPersistentKeepalive = 25\n`;
      const archivo = (nombre.normalize('NFD').replace(/[^A-Za-z0-9]+/g, '-').replace(/^-|-$/g, '').toLowerCase().slice(0, 30) || 'crewdeck') + '.conf';
      return bien({ id: d.id, nombre, ip: d.ip, configuracion, qr_svg: qr(configuracion), archivo }, 201);
    }
    const x = /^\/api\/vpn\/dispositivos\/(\d+)$/.exec(ruta);
    if (x && m === 'DELETE') {
      const i = disp.findIndex((d) => d.id === Number(x[1]));
      if (i < 0) return mal(404, 'Ese dispositivo no existe');
      disp.splice(i, 1);
      return bien({ quitado: Number(x[1]) });
    }
    return mal(404, 'No existe');
  }
  return { apiVpn, estado: () => c };
};
