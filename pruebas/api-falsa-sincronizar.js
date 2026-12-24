/* API falsa del encargo 57b: sincronizar con computadoras (Syncthing).
   - GET /api/sincronizar, POST /api/sincronizar/computadoras, DELETE /api/sincronizar/computadoras/{id}.
   Syncthing queda instalado con --syncthing o al instalarlo con el botón común (/api/instalar/syncthing).
   Con --syncthing-caido, instalado pero sin responder. Con --pc-vieja, admin ya sincroniza una PC que no se ve hace 9 días. */
'use strict';

const ID_SERVIDOR = 'SRVSRVS-RVSRVSR-VSRVSRV-SRVSRVS-RVSRVSR-VSRVSRV-SRVSRVS-RVSRVSR';

module.exports = ({ json, error, opcion, nombreEquipo }) => {
  const C = [];
  let sig = 1;
  const instalado = () => opcion('syncthing') || opcion('syncthing-caido') || opcion('pc-vieja') || !!(global.CREWDECK_INSTALADO || {}).syncthing;
  if (opcion('pc-vieja')) C.push({ id: sig++, usuario: 'admin', nombre: 'PC del estudio', dispositivo: 'AAAAAAA-BBBBBBB-CCCCCCC-DDDDDDD-EEEEEEE-FFFFFFF-GGGGGGG-HHHHHHH', carpeta: { tipo: 'personal', id: 1, nombre: 'Carpeta de admin' }, conectada: false, ultima_vez: new Date(Date.now() - 9 * 86400e3).toISOString(), completado: 100, creado: 0 });
  const normal = (s) => { const t = String(s || '').replace(/[^a-z0-9]/gi, '').toUpperCase(); return t.length === 56 && /^[A-Z2-7]+$/.test(t) ? t.match(/.{7}/g).join('-') : null; };

  async function apiSincronizar(req, res, ruta, m, b, yo, exigir, usuarios) {
    if (ruta !== '/api/sincronizar' && !ruta.startsWith('/api/sincronizar/')) return false;
    if (!yo) return error(res, 401, 'Inicia sesión'), true;
    if (yo.rol === 'invitado') return error(res, 403, 'Los invitados no pueden sincronizar carpetas'), true;
    b = b || {};
    const admin = yo.rol === 'administrador';
    const carpetas = [{ tipo: 'personal', id: yo.id, nombre: `Mi carpeta (${yo.usuario})` }, ...(admin ? [{ tipo: 'carpeta', id: 1, nombre: 'Proyectos' }, { tipo: 'carpeta', id: 2, nombre: 'Fotos de la casa' }] : [])];
    if (ruta === '/api/sincronizar' && m === 'GET') {
      if (!instalado()) return json(res, 200, { instalado: false, funcionando: false, computadoras: [], carpetas }), true;
      if (opcion('syncthing-caido')) return json(res, 200, { instalado: true, funcionando: false, error: 'Syncthing no responde (¿está encendido?)', computadoras: [], carpetas }), true;
      const comps = C.filter((c) => admin || c.usuario === yo.usuario).map((c) => ({ ...c, mio: c.usuario === yo.usuario }));
      return json(res, 200, { instalado: true, funcionando: true, id_servidor: ID_SERVIDOR, nombre_servidor: nombreEquipo(), qr: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 4"><rect width="4" height="4"/></svg>', computadoras: comps, carpetas }), true;
    }
    if (ruta === '/api/sincronizar/computadoras' && m === 'POST') {
      const dev = normal(b.dispositivo);
      if (!dev) return error(res, 400, 'Ese ID no parece de Syncthing: son 8 grupos de 7 letras y números (Syncthing → Acciones → Mostrar ID)'), true;
      if (!String(b.nombre || '').trim()) return error(res, 400, 'Ponle un nombre a la computadora'), true;
      const carp = carpetas.find((c) => b.carpeta && c.tipo === b.carpeta.tipo && c.id === b.carpeta.id);
      if (!carp) return error(res, 403, 'Esa carpeta no la puedes sincronizar'), true;
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      if (dev === ID_SERVIDOR) return error(res, 400, 'Ese es el ID de este servidor: pega el de tu computadora'), true;
      if (C.some((c) => c.dispositivo === dev && c.carpeta.tipo === carp.tipo && c.carpeta.id === carp.id)) return error(res, 409, 'Esa computadora ya sincroniza esa carpeta'), true;
      const c = { id: sig++, usuario: yo.usuario, nombre: b.nombre.trim(), dispositivo: dev, carpeta: carp, conectada: false, ultima_vez: null, completado: null, creado: Math.floor(Date.now() / 1000) };
      C.push(c);
      global.CREWDECK_ULTIMA_PC = { ...c };
      return json(res, 201, { id: c.id, dispositivo: dev }), true;
    }
    const mm = /^\/api\/sincronizar\/computadoras\/(\d+)$/.exec(ruta);
    if (mm && m === 'DELETE') {
      const c = C.find((x) => x.id === Number(mm[1]) && (admin || x.usuario === yo.usuario));
      if (!c) return error(res, 404, 'Esa computadora no existe'), true;
      C.splice(C.indexOf(c), 1);
      return json(res, 200, { id: c.id, quitado: true }), true;
    }
    return error(res, 404, 'No existe'), true;
  }
  return { apiSincronizar, ID_SERVIDOR };
};
