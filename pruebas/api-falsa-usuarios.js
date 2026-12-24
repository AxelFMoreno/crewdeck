'use strict';
/*
  Usuarios y roles falsos para la API de pruebas («Contrato de S4d» de PLAN-FASE2.md), con las mismas
  reglas que nucleo/src/usuarios.rs: solo administradores, todo cambio pide `mi_contrasena` (403 si es
  mala), nunca se queda sin administrador (409), no te quitas a ti mismo ni cambias aquí tu contraseña.
  Al quitar un usuario devuelve `carpeta_personal_apartada` (S4h).
*/
module.exports = function crearUsuarios({ json, error, E, hash, crearUsuario, ahora, alQuitar }) {
  const ROLES = ['administrador', 'miembro', 'invitado'];
  const MIN = 10;
  const NOMBRE_OK = /^[A-Za-z0-9._-]{3,32}$/;
  const porId = (id) => [...E.usuarios.values()].find((u) => u.id === id) || null;
  const admins = () => [...E.usuarios.values()].filter((u) => u.rol === 'administrador').length;
  const sesionesDe = (u) => [...E.sesiones.values()].filter((s) => s.usuario === u.usuario && s.expira > ahora());
  const cerrarDe = (u) => { let n = 0; for (const [t, s] of E.sesiones) if (s.usuario === u.usuario) { E.sesiones.delete(t); n++; } return n; };
  const vista = (u) => {
    const ss = [...E.sesiones.values()].filter((s) => s.usuario === u.usuario);
    return { id: u.id, usuario: u.usuario, rol: u.rol, totp_activo: !!u.totp_activo, creado: u.creado,
      sesiones: sesionesDe(u).length, ultima_sesion: ss.length ? Math.max(...ss.map((s) => s.creada)) : null };
  };
  const contrasenaOk = (yo, c) => typeof c === 'string' && hash(c, yo.sal) === yo.hash;

  return function apiUsuarios(req, res, ruta, m, cuerpo, yo) {
    if (ruta !== '/api/usuarios' && !ruta.startsWith('/api/usuarios/')) return false;
    if (yo.rol !== 'administrador') { error(res, 403, 'Esto solo lo puede hacer un administrador'); return true; }
    if (ruta === '/api/usuarios' && m === 'GET') {
      const l = [...E.usuarios.values()].sort((a, b) => (b.rol === 'administrador') - (a.rol === 'administrador') || a.usuario.localeCompare(b.usuario));
      json(res, 200, { usuarios: l.map(vista), roles: ROLES, yo: yo.id, min_contrasena: MIN });
      return true;
    }
    if (ruta === '/api/usuarios' && m === 'POST') {
      const { usuario, contrasena, rol, mi_contrasena } = cuerpo;
      if (typeof usuario !== 'string' || !NOMBRE_OK.test(usuario)) return error(res, 400, 'Nombre no válido: de 3 a 32 letras (sin acentos), números, punto, - y _'), true;
      if (!ROLES.includes(rol)) return error(res, 400, 'Rol no válido'), true;
      if (typeof contrasena !== 'string' || [...contrasena].length < MIN) return error(res, 400, `La contraseña debe tener al menos ${MIN} caracteres`), true;
      if (!contrasenaOk(yo, mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      if ([...E.usuarios.keys()].some((k) => k.toLowerCase() === usuario.toLowerCase())) return error(res, 409, 'Ya existe un usuario con ese nombre'), true;
      const u = crearUsuario(usuario, contrasena, { rol });
      json(res, 201, { id: u.id, usuario, rol });
      return true;
    }
    const mm = /^\/api\/usuarios\/(\d+)$/.exec(ruta);
    if (!mm) { error(res, 404, 'No existe'); return true; }
    const id = Number(mm[1]), u = porId(id);
    if (!u) { error(res, 404, 'Ese usuario no existe'); return true; }
    if (m === 'PUT') {
      const { rol, contrasena, quitar_totp, cerrar_sesiones, mi_contrasena } = cuerpo;
      if (rol != null) {
        if (!ROLES.includes(rol)) return error(res, 400, 'Rol no válido'), true;
        if (u.rol === 'administrador' && rol !== 'administrador' && admins() <= 1) return error(res, 409, 'Es el único administrador: nombra antes a otro'), true;
      }
      if (contrasena != null) {
        if (typeof contrasena !== 'string' || [...contrasena].length < MIN) return error(res, 400, `La contraseña debe tener al menos ${MIN} caracteres`), true;
        if (id === yo.id) return error(res, 400, 'Tu propia contraseña se cambia en Ajustes > Seguridad'), true;
      }
      if (!contrasenaOk(yo, mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      const hecho = [];
      if (rol != null && rol !== u.rol) { u.rol = rol; hecho.push('rol'); }
      if (contrasena != null) { u.hash = hash(contrasena, u.sal); hecho.push('contrasena'); }
      if (quitar_totp && u.totp_activo) { u.totp_activo = false; hecho.push('totp'); }
      let cerradas = 0;
      if ((cerrar_sesiones || contrasena != null || hecho.includes('rol')) && id !== yo.id) cerradas = cerrarDe(u);
      json(res, 200, { id, cambiado: hecho, sesiones_cerradas: cerradas });
      return true;
    }
    if (m === 'DELETE') {
      if (id === yo.id) return error(res, 400, 'No puedes quitar tu propia cuenta: que lo haga otro administrador'), true;
      if (u.rol === 'administrador' && admins() <= 1) return error(res, 409, 'Es el único administrador'), true;
      if (!contrasenaOk(yo, cuerpo.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      cerrarDe(u);
      E.usuarios.delete(u.usuario);
      const apartada = alQuitar ? alQuitar(u) : null;
      json(res, 200, { id, usuario: u.usuario, quitado: true, carpeta_personal_apartada: apartada });
      return true;
    }
    error(res, 405, 'Método no permitido.');
    return true;
  };
};
