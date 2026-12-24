/* API falsa del encargo 66 (Forgejo con un botón). Opciones:
   --forgejo         ya instalado y listo (cuenta «admin», destino encendido)
   --forgejo-falla   la instalación termina con error al arrancar el contenedor */
'use strict';
module.exports = ({ json, error, opcion }) => {
  const FASES = ['Bajando la imagen de Forgejo (unos 100 MB)…', 'Arrancando Forgejo…', 'Creando las cuentas…'];
  const S = opcion('forgejo') ? { estado: 'lista', puerto: 3000, admin: 'admin', destino: true } : { estado: 'no' };
  const cuentas = opcion('forgejo') ? [{ usuario: 'admin', correo: 'admin@crewdeck.local', rol: 'administrador' }] : [];
  let paso = 0;
  const RESERVADOS = ['crewdeck', 'admin', 'api', 'user', 'explore', 'ghost'];
  const usuarioOk = (u) => /^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$/.test(u) && !/[-._]$/.test(u);
  function avanzar() {
    if (S.estado !== 'preparando') return;
    paso++;
    if (paso <= FASES.length) { S.fase = FASES[paso - 1]; return; }
    if (opcion('forgejo-falla')) { Object.assign(S, { estado: 'error', fase: null, error: 'docker: Error response from daemon: port is already allocated.' }); return; }
    Object.assign(S, { estado: 'lista', fase: null, error: null, destino: true });
  }
  const vista = (u) => ({ estado: S.estado, fase: S.fase || null, error: S.error || null, funcionando: S.estado === 'lista', version: S.estado === 'lista' ? '11.0.3+gitea-1.22.0' : null,
    puerto: S.puerto || null, url: S.puerto ? `http://localhost:${S.puerto}/` : null, admin: S.admin || null, destino: S.estado === 'lista' && !!S.destino, usuario_sugerido: u.usuario.toLowerCase(), imagen: 'codeberg.org/forgejo/forgejo:15.0.14' });
  function destino() { return S.estado === 'lista' && S.destino ? { base: `http://127.0.0.1:${S.puerto}`, admin: S.admin } : null; }
  async function apiForgejo(req, res, ruta, m, cuerpo, yo, claveOk) {
    if (!ruta.startsWith('/api/forgejo')) return false;
    const fin = (c, d) => (json(res, c, d), true), mal = (c, t) => (error(res, c, t), true);
    if (!yo) return mal(401, 'Inicia sesión.');
    if (yo.rol !== 'administrador') return mal(403, 'Esto solo lo puede hacer un administrador');
    if (ruta === '/api/forgejo' && m === 'GET') { avanzar(); return fin(200, vista(yo)); }
    const validarCuenta = () => {
      const u = String(cuerpo.usuario || '').trim();
      if (!usuarioOk(u) || RESERVADOS.includes(u.toLowerCase())) return 'El usuario de Forgejo lleva de 1 a 40 letras sin acentos, números, guion, guion bajo o punto (y no puede ser «crewdeck» ni «admin»)';
      if (String(cuerpo.contrasena || '').length < 8) return 'La contraseña de Forgejo debe tener al menos 8 caracteres';
      if (cuerpo.correo && !/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(cuerpo.correo)) return 'Ese correo no parece válido';
      return null;
    };
    if (ruta === '/api/forgejo/instalar' && m === 'POST') {
      const v = validarCuenta(); if (v) return mal(400, v);
      if (S.estado === 'preparando') return mal(409, 'Forgejo ya se está instalando');
      if (S.estado === 'lista') return mal(409, 'Forgejo ya está instalado');
      if (cuerpo.puerto != null && (cuerpo.puerto < 1024 || cuerpo.puerto > 65535)) return mal(400, 'Elige un puerto a partir del 1024, distinto del de Crewdeck');
      if (!claveOk(cuerpo.mi_contrasena)) return mal(403, 'Tu contraseña no es correcta');
      paso = 0;
      Object.assign(S, { estado: 'preparando', fase: 'Empezando…', error: null, puerto: cuerpo.puerto || 3000, admin: String(cuerpo.usuario).trim(), destino: false });
      cuentas.length = 0; cuentas.push({ usuario: S.admin, correo: cuerpo.correo || `${S.admin}@crewdeck.local`, rol: 'administrador' });
      return fin(202, { estado: 'preparando', puerto: S.puerto });
    }
    if (S.estado !== 'lista' && ruta !== '/api/forgejo/quitar') return mal(409, 'Forgejo no está instalado');
    if (ruta === '/api/forgejo/destino' && m === 'PUT') { S.destino = !!cuerpo.activo; return fin(200, { destino: S.destino }); }
    if (ruta === '/api/forgejo/cuentas' && m === 'GET') return fin(200, { cuentas });
    if (ruta === '/api/forgejo/cuentas' && m === 'POST') {
      const v = validarCuenta(); if (v) return mal(400, v);
      if (!['administrador', 'usuario'].includes(cuerpo.rol)) return mal(400, 'El rol es administrador o usuario');
      if (!claveOk(cuerpo.mi_contrasena)) return mal(403, 'Tu contraseña no es correcta');
      const u = String(cuerpo.usuario).trim();
      if (cuentas.some((c) => c.usuario.toLowerCase() === u.toLowerCase())) return mal(409, `Ya hay una cuenta «${u}» o con ese correo en Forgejo`);
      const c = { usuario: u, correo: cuerpo.correo || `${u}@crewdeck.local`, rol: cuerpo.rol };
      cuentas.push(c);
      return fin(201, c);
    }
    if (ruta === '/api/forgejo/quitar' && m === 'POST') {
      if (S.estado === 'no') return mal(404, 'Forgejo no está instalado');
      if (!claveOk(cuerpo.mi_contrasena)) return mal(403, 'Tu contraseña no es correcta');
      for (const k of Object.keys(S)) delete S[k];
      S.estado = 'no';
      return fin(200, { quitado: true, datos_borrados: !!cuerpo.borrar_datos });
    }
    return mal(404, 'No existe esa ruta de la API.');
  }
  return { apiForgejo, destino };
};
