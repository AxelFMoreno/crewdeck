'use strict';
/*
  Sedes falsas para la API de pruebas (PLAN-FASE5.md, «Contrato 4b»; mismas reglas y textos que nucleo/src/sedes.rs).
  - GET|POST /api/sedes, PUT|DELETE /api/sedes/{id}, POST /api/sedes/unirse, PUT|DELETE /api/sedes/central.
  Sin opciones no tiene rol. --sedes (con --vpn): central con cuatro sedes (traducida y conectada, sin conexión, esperando y caducada).
  --sede: enlazada a «Casa» con las dos redes traducidas. --sede-caida: lo mismo sin conexión y con error.
  Unirse: una invitación que contenga «caducada» da 410 y una con «lejos» da 502; las demás que empiecen por crewdeck-sede1: entran.
  POST /api/_prueba/sedes {enlazar: id} enlaza una que espera; {visibles_sede|visibles_central: […]} cambia lo que deja ver el otro lado;
  {caer: true|false} hace que GET /api/sedes falle.
*/
const crypto = require('crypto');
module.exports = function crearSedes({ json, error, opcion, qr, vpn }) {
  const ahora = () => Math.floor(Date.now() / 1000), H = 3600, DIA = 86400;
  const espera = (ms) => new Promise((ok) => setTimeout(ok, ms));
  const CASA = '192.168.0.0/24';
  const num = (ip) => { const o = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(String(ip)); return !o || o.slice(1).some((x) => x > 255) ? null : o.slice(1).reduce((a, x) => a * 256 + Number(x), 0); };
  const txt = (n) => [24, 16, 8, 0].map((d) => Math.floor(n / 2 ** d) % 256).join('.');
  const red = (r) => { const [ip, p] = r.split('/'), t = 2 ** (32 - p); return [num(ip), t]; };
  const enRed = (n, r) => { const [b, t] = red(r); return n >= b && n < b + t; };
  const traducir = (ip, de, a) => txt(red(a)[0] + (num(ip) - red(de)[0]));
  const V = (ip, puerto, nombre) => ({ ip, puerto, nombre });
  let sig = 1, central = null, caida = false;
  const sedes = [];
  const poner = (nombre, x) => { const s = { id: sig, nombre, ip: `10.73.0.${255 - sig++}`, estado: 'pendiente', caduca: ahora() + DIA, red_sede: null, red_vista: null, vista_central: null, equipo: null, version: null, vivo: false, ultimo_latido: null, visibles: [], de_sede: [], creado: ahora(), creado_por: 'admin', ...x }; sedes.push(s); return s; };
  if (opcion('sedes')) {
    poner('Trabajo', { estado: 'enlazada', red_sede: CASA, red_vista: '10.101.0.0/24', vista_central: '10.99.0.0/24', equipo: 'crewdeck-trabajo', version: '0.5.0', vivo: true, creado: ahora() - 20 * DIA,
      visibles: [V('192.168.0.20', null, 'NAS'), V('192.168.0.33', 3300, 'Repositorios')], de_sede: [V('192.168.0.20', null, 'Punto de venta'), V('192.168.0.31', 9100, 'Impresora')] });
    poner('Casa de la playa', { estado: 'enlazada', red_sede: '192.168.50.0/24', red_vista: '192.168.50.0/24', equipo: 'crewdeck-playa', version: '0.5.0', ultimo_latido: ahora() - 26 * 60, creado: ahora() - 8 * DIA });
    poner('Taller', { caduca: ahora() + 20 * H, creado: ahora() - 4 * H });
    poner('Bodega', { caduca: ahora() - 5 * H, creado: ahora() - 29 * H });
  }
  const unida = (x) => ({ nombre: 'Casa', endpoint: 'casa.ejemplo.net', puerto: 51820, ip: '10.73.0.254', red_lan: CASA, red_vista: '10.101.0.0/24', vista_central: '10.99.0.0/24', red_central: CASA, visibles: [], visibles_central: [], ultimo_latido: ahora(), vivo: true, activa: true, error: null, ...x });
  if (opcion('sede') || opcion('sede-caida')) {
    central = unida({ visibles: [V('192.168.0.31', 9100, 'Impresora')], visibles_central: [V('10.99.0.20', null, 'NAS'), V('10.99.0.115', 3300, 'Repositorios')] });
    if (opcion('sede-caida')) Object.assign(central, { vivo: false, ultimo_latido: ahora() - 42 * 60, error: 'La central no respondió por el túnel' });
  }
  const rol = () => (central ? 'sede' : sedes.length ? 'central' : null);
  function ver() {
    const t = ahora();
    return { rol: rol(), red_casa: CASA,
      sedes: sedes.map(({ vivo, de_sede, ...s }) => { const l = vivo ? t - (t % 60) : s.ultimo_latido, tr = !!s.red_sede && s.red_sede !== s.red_vista;
        return { ...s, estado: s.estado === 'pendiente' && s.caduca < t ? 'caducada' : s.estado, traducida: tr, ultimo_latido: l, conectada: l != null && t - l < 180,
          visibles_sede: de_sede.map((v) => (tr ? { ...v, ip: traducir(v.ip, s.red_sede, s.red_vista) } : v)) }; }),
      central: central && (({ vivo, ...c }) => { const l = vivo ? t - (t % 60) : c.ultimo_latido; return { ...c, ultimo_latido: l, conectada: t - l < 180, saludo: l }; })(central) };
  }
  // Devuelve la lista limpia o el texto del error.
  function leer(a, de) {
    if (!Array.isArray(a)) return 'Falta la lista de visibles';
    if (a.length > 50) return 'Demasiados equipos visibles';
    const r = [];
    for (const v of a) {
      const n = num(v.ip), p = v.puerto == null ? null : v.puerto;
      if (n == null) return 'IP no válida en la lista de visibles';
      if (!enRed(n, de)) return `${v.ip} no está en la red de este lado`;
      if (p !== null && (!Number.isInteger(p) || p < 1 || p > 65535)) return 'Puerto no válido';
      if (!r.some((x) => x.ip === v.ip && x.puerto === p)) r.push(V(v.ip, p, [...String(v.nombre || '').trim()].slice(0, 40).join('')));
    }
    return r;
  }
  async function apiSedes(req, res, ruta, m, cuerpo, yo, contrasenaBien) {
    const mal = (cod, t) => (error(res, cod, t), true), bien = (d, cod = 200) => (json(res, cod, d), true);
    const b = cuerpo || {};
    if (ruta === '/api/_prueba/sedes') {
      const s = sedes.find((x) => x.id === b.enlazar);
      if (s) Object.assign(s, { estado: 'enlazada', red_sede: '192.168.7.0/24', red_vista: '192.168.7.0/24', equipo: 'crewdeck-nuevo', version: '0.5.0', vivo: true });
      if (b.visibles_sede) sedes[0].de_sede = b.visibles_sede;
      if ('red_central' in b) central.red_central = b.red_central;
      if (b.visibles_central) central.visibles_central = b.visibles_central;
      if (b.caer !== undefined) caida = b.caer;
      return bien({ ok: true });
    }
    if (ruta !== '/api/sedes' && !ruta.startsWith('/api/sedes/')) return false;
    if (!yo) return mal(401, 'Inicia sesión.');
    if (yo.rol !== 'administrador') return mal(403, 'Solo un administrador puede hacer esto');
    const clave = () => contrasenaBien(b.mi_contrasena), MALA = 'Tu contraseña no es correcta';
    if (ruta === '/api/sedes' && m === 'GET') return caida ? mal(500, 'No se pudieron leer las sedes') : bien(ver());
    if (ruta === '/api/sedes' && m === 'POST') {
      if (!clave()) return mal(403, MALA);
      if (central) return mal(409, 'Este Crewdeck es una sede de otro: las invitaciones se crean en la central');
      const w = vpn();
      if (!w.activa || !w.endpoint) return mal(409, 'Primero enciende la VPN (Red → VPN) con la dirección pública de casa');
      const nombre = String(b.nombre || '').trim();
      if (!nombre || [...nombre].length > 40) return mal(400, 'Ponle un nombre de hasta 40 letras (por ejemplo, «Trabajo»)');
      for (let i = sedes.length - 1; i >= 0; i--) if (sedes[i].estado === 'pendiente' && sedes[i].caduca < ahora()) sedes.splice(i, 1);
      if (sedes.some((s) => s.nombre.toLowerCase() === nombre.toLowerCase())) return mal(409, 'Ya hay una sede con ese nombre');
      if (sedes.length >= 20) return mal(409, 'Ya hay demasiadas sedes');
      const s = poner(nombre), invitacion = 'crewdeck-sede1:' + crypto.randomBytes(300).toString('base64url');
      return bien({ id: s.id, nombre, ip: s.ip, caduca: s.caduca, invitacion, qr_svg: qr(invitacion) }, 201);
    }
    if (ruta === '/api/sedes/unirse' && m === 'POST') {
      await espera(300);
      if (!clave()) return mal(403, MALA);
      if (central) return mal(409, 'Este Crewdeck ya es sede de otro: desenlázalo antes');
      if (sedes.length) return mal(409, 'Este Crewdeck es central de otras sedes: no puede ser sede a la vez');
      const i = String(b.invitacion || '').trim();
      if (!/^crewdeck-sede1:[\w-]{6,}$/.test(i)) return mal(400, 'Esa invitación no es válida: cópiala completa, empieza por «crewdeck-sede1:»');
      if (i.includes('caducada')) return mal(410, 'La invitación caducó: pide otra en la central');
      if (i.includes('lejos')) return mal(502, 'No se pudo hablar con la central por el túnel (tiempo agotado). Revisa que su puerto UDP esté abierto en el router y que la dirección sea la correcta.');
      central = unida({ visibles_central: [V('10.99.0.20', null, 'NAS')] });
      return bien({ enlazada: true, nombre: 'Trabajo', red_vista: central.red_vista, central: central.nombre });
    }
    if (ruta === '/api/sedes/central') {
      if (!central) return mal(404, 'Este Crewdeck no es sede de otro');
      if (m === 'PUT') { const v = leer(b.visibles, central.red_lan); if (typeof v === 'string') return mal(400, v); central.visibles = v; return bien({ visibles: v }); }
      if (m === 'DELETE') { if (!clave()) return mal(403, MALA); const avisada = central.vivo; central = null; return bien({ desenlazada: true, central_avisada: avisada }); }
    }
    const x = /^\/api\/sedes\/(\d+)$/.exec(ruta), i = x ? sedes.findIndex((s) => s.id === Number(x[1])) : -1;
    if (x && (m === 'PUT' || m === 'DELETE')) {
      if (m === 'DELETE' && !clave()) return mal(403, MALA);
      if (i < 0) return mal(404, 'Esa sede no existe');
      if (m === 'DELETE') { sedes.splice(i, 1); return bien({ quitada: Number(x[1]) }); }
      const v = leer(b.visibles, CASA);
      if (typeof v === 'string') return mal(400, v);
      sedes[i].visibles = v;
      return bien({ visibles: v });
    }
    return mal(404, 'No existe');
  }
  return { apiSedes };
};
