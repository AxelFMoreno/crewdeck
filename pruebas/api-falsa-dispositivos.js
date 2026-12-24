/* API falsa del encargo 57a: teléfonos conectados (Ajustes → Mis dispositivos).
   - GET /api/dispositivos, POST /api/dispositivos/codigo, POST /api/dispositivos/conectar (lo que haría la app),
     DELETE /api/dispositivos/{id} {mi_contrasena}.
   Con --telefono-viejo, admin ya tiene un teléfono que lleva 9 días sin respaldar, y lucia uno suyo.
   Con --vpn-telefono (68b), la VPN de Crewdeck está encendida: el código puede incluirla (solo administradores) y al
   conectar la app manda su clave_wg. */
'use strict';

module.exports = ({ json, error, opcion, usuarios }) => {
  const D = [];
  const codigos = new Map();
  let sig = 1;
  const ahora = () => Math.floor(Date.now() / 1000);
  if (opcion('telefono-viejo')) {
    D.push({ id: sig++, usuario: 'admin', nombre: 'Galaxy de Lucas', modelo: 'samsung SM-S918B', creado: ahora() - 40 * 86400, ultima_vez: ahora() - 9 * 86400, ultima_ip: '192.168.0.50', fotos: 1234, bytes: 5.2e9, ultima_foto: ahora() - 9 * 86400 });
    D.push({ id: sig++, usuario: 'lucia', nombre: 'Pixel de Lucía', modelo: 'Google Pixel 8', creado: ahora() - 3 * 86400, ultima_vez: ahora() - 600, ultima_ip: '192.168.0.51', fotos: 0, bytes: 0, ultima_foto: null });
  }
  const vista = (d, yo) => ({ permisos: ['fotos'], vpn_ip: null, ...d, mio: d.usuario === yo.usuario });
  const conVpn = opcion('vpn-telefono');
  let sigIp = 2;

  async function apiDispositivos(req, res, ruta, m, b, yo, exigir) {
    if (ruta !== '/api/dispositivos' && !ruta.startsWith('/api/dispositivos/')) return false;
    b = b || {};
    if (ruta === '/api/dispositivos/conectar' && m === 'POST') {
      const c = codigos.get(String(b.codigo || '').replace(/[^a-z0-9]/gi, '').toUpperCase());
      if (!c || c.caduca < ahora()) return error(res, 403, 'El código no es válido o ya caducó: pide otro en Crewdeck'), true;
      const clave = String(b.clave_wg || '').trim();
      if (c.vpn && !/^[A-Za-z0-9+/]{43}=$/.test(clave)) return error(res, 400, 'Este código incluye la VPN y la app no mandó su clave: actualiza la app de Crewdeck'), true;
      codigos.delete(c.codigo);
      let d = D.find((x) => x.usuario === c.usuario && x.nombre === b.nombre && x.modelo === (b.modelo || ''));
      if (d) d.ultima_vez = ahora();
      else { d = { id: sig++, usuario: c.usuario, nombre: b.nombre || 'Teléfono', modelo: b.modelo || '', creado: ahora(), ultima_vez: ahora(), ultima_ip: '192.168.0.60', fotos: 0, bytes: 0, ultima_foto: null }; D.push(d); }
      let vpn = null;
      d.permisos = ['fotos']; d.vpn_ip = null;
      if (c.vpn) {
        d.permisos = ['fotos', 'vpn']; d.vpn_ip = `10.73.0.${sigIp++}`;
        vpn = { direccion: d.vpn_ip + '/32', dns: [], permitidas: ['10.73.0.0/24', '192.168.0.0/24'], clave_servidor: 'S'.repeat(43) + '=', endpoint: null, ws: '/api/vpn/ws', keepalive: 25 };
      }
      return json(res, 201, { token: 'falso-' + d.id, dispositivo: { id: d.id, nombre: d.nombre }, usuario: c.usuario, ya_subidas: [], vpn }), true;
    }
    if (!yo) return error(res, 401, 'Inicia sesión'), true;
    if (ruta === '/api/dispositivos' && m === 'GET') {
      const todos = yo.rol === 'administrador';
      return json(res, 200, { dispositivos: D.filter((d) => todos || d.usuario === yo.usuario).map((d) => vista(d, yo)), dias_aviso: 7, vpn_disponible: todos && conVpn }), true;
    }
    if (yo.rol === 'invitado') return error(res, 403, 'Los invitados no pueden conectar teléfonos'), true;
    if (ruta === '/api/dispositivos/codigo' && m === 'POST') {
      if (!/^https?:\/\/[^\s"'<>]+$/.test(b.direccion || '')) return error(res, 400, 'Dirección no válida'), true;
      if (b.vpn && yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede dar acceso a la VPN'), true;
      if (b.vpn && !conVpn) return error(res, 409, 'Enciende antes la VPN de Crewdeck (Red → VPN)'), true;
      const codigo = Array.from({ length: 8 }, () => 'ABCDEFGHJKMNPQRSTUVWXYZ23456789'[Math.floor(Math.random() * 31)]).join('');
      codigos.set(codigo, { codigo, usuario: yo.usuario, caduca: ahora() + 600, vpn: !!b.vpn });
      global.CREWDECK_CODIGO_TELEFONO = codigo;
      const enlace = `crewdeck://conectar?d=${encodeURIComponent(b.direccion)}&c=${codigo}`;
      return json(res, 200, { codigo, enlace, qr: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" class="qr-falso"><rect width="10" height="10" fill="#000"/></svg>', caduca: ahora() + 600, vpn: !!b.vpn }), true;
    }
    const mm = /^\/api\/dispositivos\/(\d+)$/.exec(ruta);
    if (mm && m === 'DELETE') {
      const d = D.find((x) => x.id === Number(mm[1]) && (x.usuario === yo.usuario || yo.rol === 'administrador'));
      if (!d) return error(res, 404, 'Ese teléfono no existe'), true;
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      D.splice(D.indexOf(d), 1);
      return json(res, 200, { id: d.id, quitado: true }), true;
    }
    return error(res, 404, 'No existe'), true;
  }
  return { apiDispositivos, conectarComoApp: (codigo, nombre, modelo) => ({ codigo, nombre, modelo }) };
};
