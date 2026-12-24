/* Crewdeck Chat (encargo 52) en la API falsa.
   - GET /api/chat/app → {por_chat, panel, pin}
   - GET|PUT|DELETE /api/yo/pin {pin?, mi_contrasena}
   - Con --por-chat, todo se trata como si llegara por el dominio del chat: aprobar pide el PIN (428/403, motivo «pin»),
     lo peligroso da 403, y lo que no es del chat da 403 (motivo «solo_chat»).
   - --pin: admin ya tiene el PIN 2468.
   Como en el núcleo, el PIN se comprueba antes de buscar la aprobación. */
module.exports = function ({ json, error, opcion }) {
  const PINES = new Map(); // usuario → pin
  if (opcion('pin')) PINES.set('admin', '2468');
  const porChat = () => opcion('por-chat');
  const permitida = (m, r) => {
    if (r.startsWith('/api/_prueba/')) return true;
    const get = m === 'GET';
    if (['/api/estado', '/api/eventos', '/api/agentes', '/api/usuarios', '/api/aprobaciones', '/api/chat/app'].includes(r)) return get;
    if (r === '/api/sesion') return m === 'POST' || m === 'DELETE';
    if (r === '/api/yo') return get || m === 'PATCH';
    if (r === '/api/yo/avisos') return get || m === 'PUT';
    if (r === '/api/adjuntos') return m === 'POST';
    if (r === '/api/salas/importar') return false;
    return /^\/api\/salas(\/|$)/.test(r) || r.startsWith('/api/adjuntos/') || (m === 'POST' && /^\/api\/aprobaciones\/\d+$/.test(r));
  };
  async function apiChat(req, res, ruta, m, b, yo, exigir, aprobacion) {
    b = b || {};
    if (porChat() && !permitida(m, ruta)) return error(res, 403, 'Desde Crewdeck Chat solo se usa el chat: esto se hace en el panel'), true;
    if (ruta === '/api/chat/app' && m === 'GET') {
      if (!yo) return error(res, 401, 'Inicia sesión'), true;
      return json(res, 200, { por_chat: !!porChat(), panel: porChat() ? 'http://192.168.0.50:8484/' : '/', pin: PINES.has(yo.usuario) }), true;
    }
    if (ruta === '/api/yo/pin') {
      if (!yo) return error(res, 401, 'Inicia sesión'), true;
      if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
      if (m === 'GET') return json(res, 200, { pin: PINES.has(yo.usuario), propio: PINES.has(yo.usuario) }), true;
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      if (m === 'DELETE') { PINES.delete(yo.usuario); return json(res, 200, { pin: false, propio: false }), true; }
      if (m === 'PUT') {
        const p = String(b.pin || '').trim();
        if (!/^\d{4,8}$/.test(p)) return error(res, 400, 'El PIN son de 4 a 8 números'), true;
        PINES.set(yo.usuario, p);
        return json(res, 200, { pin: true, propio: true }), true;
      }
      return error(res, 405, 'Método no permitido'), true;
    }
    const ap = ruta.match(/^\/api\/aprobaciones\/(\d+)$/);
    if (ap && m === 'POST' && porChat() && yo && b.decision !== 'rechazar') {
      const pin = PINES.get(yo.usuario);
      if (!pin) return json(res, 428, { error: 'Para aprobar desde Crewdeck Chat pon un PIN en el panel (Ajustes → Cuenta y seguridad)', motivo: 'sin_pin' }), true;
      if (!String(b.pin || '').trim()) return json(res, 428, { error: 'Escribe tu PIN para aprobar', motivo: 'pin' }), true;
      if (String(b.pin).trim() !== pin) return json(res, 403, { error: 'El PIN no es correcto', motivo: 'pin' }), true;
      const a = aprobacion(Number(ap[1]));
      if (a && (a.peligros || []).length) return json(res, 403, { error: 'Es peligroso: se aprueba en el panel o por Telegram', motivo: 'peligrosa' }), true;
    }
    return false;
  }
  return { apiChat, PINES };
};
