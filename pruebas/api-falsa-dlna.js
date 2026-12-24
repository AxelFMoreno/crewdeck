/* API falsa del encargo 69: el servidor DLNA (televisores y bocinas).
   - GET /api/dlna, PUT /api/dlna {nombre, carpetas:[{id,tipo}]}, POST /api/dlna/releer, DELETE /api/dlna.
   La primera vez «prepara» unos 3 s (la imagen) y después queda encendido; luego cuenta los archivos.
   Opciones: --dlna-puerto-ocupado (al encender, el puerto 8200 lo usa otro programa). */
'use strict';
module.exports = ({ json, error, opcion, carpetas }) => {
  const TIPOS = [{ id: 'V', nombre: 'Películas y videos' }, { id: 'A', nombre: 'Música' }, { id: 'P', nombre: 'Fotos' }, { id: '', nombre: 'De todo' }];
  const D = { activo: false, nombre: 'Crewdeck (servidor-casa)', elegidas: [], hasta: 0, error: null, aviso: null, imagen: false, releidas: 0 };
  const valido = (n) => typeof n === 'string' && n.trim().length >= 1 && [...n.trim()].length <= 40 && /^[\p{L}\p{N} .\-_()']+$/u.test(n.trim());
  function vista() {
    const ahora = Date.now(), prep = D.hasta > ahora;
    const existentes = carpetas();
    const elegidas = D.elegidas.map((x) => ({ ...existentes.find((c) => c.id === x.id), tipo: x.tipo })).filter((c) => c.nombre);
    const enc = D.activo && !prep && !D.error;
    const cuenta = (t) => elegidas.filter((c) => c.tipo === t || c.tipo === '').length;
    return { activo: D.activo, nombre: D.nombre, estado: prep ? 'preparando' : enc ? 'funcionando' : D.activo ? 'parado' : 'no_existe',
      fase: prep ? (D.primera ? 'Preparando el servidor (la primera vez tarda unos minutos)…' : 'Encendiendo…') : null, error: prep ? null : D.error, aviso: prep ? null : D.aviso,
      carpetas: elegidas.map((c) => ({ id: c.id, nombre: c.nombre, ruta: c.ruta, tipo: c.tipo })), disponibles: existentes.map((c) => ({ id: c.id, nombre: c.nombre, ruta: c.ruta })),
      archivos: enc ? { videos: 12 * cuenta('V'), musica: 340 * cuenta('A'), fotos: 1500 * cuenta('P') } : null, puerto: 8200, tipos: TIPOS };
  }
  async function apiDlna(req, res, ruta, m, b, yo) {
    if (!ruta.startsWith('/api/dlna')) return false;
    const fin = (c, d) => (json(res, c, d), true), mal = (c, t) => (error(res, c, t), true);
    if (!yo) return mal(401, 'Inicia sesión.');
    if (yo.rol !== 'administrador') return mal(403, 'Esto solo lo puede hacer un administrador');
    const prep = D.hasta > Date.now();
    if (ruta === '/api/dlna' && m === 'GET') return fin(200, vista());
    if (ruta === '/api/dlna' && m === 'PUT') {
      if (!b || !valido(b.nombre)) return mal(400, "El nombre debe tener de 1 a 40 caracteres: letras, números, espacio y . - _ ( ) '");
      if (!Array.isArray(b.carpetas) || !b.carpetas.length) return mal(400, 'Elige al menos una carpeta');
      const ids = carpetas().map((c) => c.id);
      if (b.carpetas.some((c) => !ids.includes(c.id))) return mal(400, 'Una de las carpetas ya no existe');
      if (b.carpetas.some((c) => !TIPOS.some((t) => t.id === c.tipo))) return mal(400, 'Tipo de carpeta desconocido');
      if (prep) return mal(409, 'Espera a que termine el cambio anterior');
      Object.assign(D, { activo: true, nombre: b.nombre.trim(), elegidas: b.carpetas.map((c) => ({ id: c.id, tipo: c.tipo })), hasta: Date.now() + (D.imagen ? 1000 : 3000), error: null, aviso: null, primera: !D.imagen });
      setTimeout(() => { D.imagen = true; }, 3000);
      if (opcion('dlna-puerto-ocupado')) D.error = 'El puerto 8200 ya lo usa otro programa de este equipo (¿otro servidor DLNA, como Jellyfin o Plex?)';
      return fin(200, vista());
    }
    if (ruta === '/api/dlna/releer' && m === 'POST') {
      if (!D.activo) return mal(409, 'El servidor DLNA está apagado');
      if (prep) return mal(409, 'Espera a que termine el cambio anterior');
      D.hasta = Date.now() + 1000; D.releidas++; D.primera = false;
      return fin(200, vista());
    }
    if (ruta === '/api/dlna' && m === 'DELETE') {
      if (prep) return mal(409, 'Espera a que termine el cambio anterior');
      Object.assign(D, { activo: false, error: null, aviso: null });
      return fin(200, vista());
    }
    return mal(404, 'No existe');
  }
  return { apiDlna, estado: () => D };
};
