/* API falsa del encargo 68a: Tailscale en el servidor.
   - GET /api/tailscale, POST /api/tailscale/conectar, /desconectar, /cerrar-sesion.
   - POST /api/_prueba/tailscale-aceptar: imita que la persona inició sesión en Tailscale (con la ruta aprobada si {ruta:true}).
   Opciones: --tailscale (instalado, sin sesión), --tailscale-conectado (conectado, ruta de casa sin aprobar),
   --tailscale-caido (instalado, pero tailscaled no responde). También queda instalado con el botón común. */
'use strict';
module.exports = ({ json, error, opcion }) => {
  const SUBRED = '192.168.0.0/24', ENLACE = 'https://login.tailscale.com/a/1a2b3c4d5e';
  const S = { estado: opcion('tailscale-conectado') ? 'conectado' : 'sin-sesion', subred: opcion('tailscale-conectado') ? SUBRED : null, aprobada: false, lecturas: 0, modo: 'sencillo' };
  const instalado = () => opcion('tailscale') || opcion('tailscale-conectado') || opcion('tailscale-caido') || !!(global.CREWDECK_INSTALADO || {}).tailscale;
  const QR = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10"/></svg>';
  function vista() {
    if (!instalado()) return { instalado: false, estado: 'no', subred_casa: SUBRED };
    if (opcion('tailscale-caido')) return { instalado: true, estado: 'parado', error: 'failed to connect to local tailscaled; it doesn\'t appear to be running', subred_casa: SUBRED };
    const v = { instalado: true, estado: S.estado, enlace: null, qr: null, ip: null, ipv6: null, nombre: null, dns: null, red: null, subred: S.subred, ruta_aprobada: S.aprobada, en_linea: 0, consola: 'https://login.tailscale.com/admin/machines', subred_casa: SUBRED, modo: S.modo };
    if (S.estado === 'inicia-sesion') Object.assign(v, { enlace: ENLACE, qr: QR });
    if (S.estado === 'conectado') Object.assign(v, { ip: '100.101.102.103', ipv6: 'fd7a:115c:a1e0::1', nombre: 'crewdeck', dns: 'crewdeck.tail1234.ts.net', red: 'lucas@ejemplo.com', en_linea: 2 });
    return v;
  }
  async function apiTailscale(req, res, ruta, m, b, yo, claveOk) {
    if (ruta === '/api/_prueba/tailscale-aceptar' && m === 'POST') { S.estado = 'conectado'; S.aprobada = !!(b && b.ruta); json(res, 200, { ok: true }); return true; }
    if (!ruta.startsWith('/api/tailscale')) return false;
    const fin = (c, d) => (json(res, c, d), true), mal = (c, t) => (error(res, c, t), true);
    if (!yo) return mal(401, 'Inicia sesión.');
    if (yo.rol !== 'administrador') return mal(403, 'Esto solo lo puede hacer un administrador');
    b = b || {};
    if (ruta === '/api/tailscale' && m === 'GET') {
      // «conectando» dura una lectura y luego aparece el enlace.
      if (S.estado === 'conectando' && ++S.lecturas > 1) S.estado = 'inicia-sesion';
      return fin(200, vista());
    }
    if (!instalado()) return mal(409, 'Tailscale no está instalado');
    if (ruta === '/api/tailscale/conectar' && m === 'POST') {
      if (opcion('tailscale-caido')) return mal(502, 'Tailscale no responde: failed to connect to local tailscaled');
      if (!claveOk(b.mi_contrasena)) return mal(403, 'Tu contraseña no es correcta');
      if (b.modo !== undefined && !['sencillo', 'cerrado'].includes(b.modo)) return mal(400, 'Modo no válido');
      if (b.modo) S.modo = b.modo;
      S.subred = b.red_casa === false ? null : SUBRED;
      S.estado = 'conectando'; S.lecturas = 0;
      return fin(202, { estado: 'conectando', subred: S.subred, modo: S.modo });
    }
    if (ruta === '/api/tailscale/desconectar' && m === 'POST') { S.estado = 'apagado'; return fin(200, vista()); }
    if (ruta === '/api/tailscale/cerrar-sesion' && m === 'POST') {
      if (!claveOk(b.mi_contrasena)) return mal(403, 'Tu contraseña no es correcta');
      S.estado = 'sin-sesion'; S.aprobada = false;
      return fin(200, vista());
    }
    return mal(404, 'No existe esa ruta de la API.');
  }
  return { apiTailscale };
};
