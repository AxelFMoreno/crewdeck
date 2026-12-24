'use strict';
/*
  Samba falso para la API de pruebas («Contrato de S4c» de PLAN-FASE2.md): estado, usuarios SMB y
  carpetas compartidas. Todo en memoria. Samba empieza apagado y se enciende con la primera carpeta.
  Fuentes válidas: los discos del explorador falso («disco:datos» montado) y «disco:respaldo», que
  se da por desmontado (sus compartidas salen con disponible: false). Solo administradores.
  Con --sin-ayudante (o la variable SMB_SIN_AYUDANTE=1) responde como si el ayudante estuviera parado.
  Respaldo de computadoras (encargo 54): uso, max_gb y aviso_dias; GET /api/computadoras y POST …/revisar.
  --computadoras: una carpeta Time Machine (dos Mac, uno atrasado) y una de Windows y Linux (un PC). --sin-avahi.
*/
module.exports = function crearSmb({ json, error }) {
  const RESERVADOS = new Set(['homes', 'printers', 'print$', 'global', 'ipc$']);
  const CUENTAS_SISTEMA = new Set(['root', 'lucas', 'crewdeck', 'daemon', 'www-data', 'nobody']);
  const MONTADOS = new Set(['disco:datos']);
  const S = {
    activo: false,
    usuarios: ['tele'],
    compartidas: [
      { id: 1, nombre: 'Respaldos', fuente: 'disco:respaldo', ruta: '/', solo_lectura: true, visible: false, papelera: true, usuarios: ['tele'], creado: Math.floor(Date.now() / 1000) - 86400 * 9 },
    ],
    sig: 2,
    comp: {}, hist: [], revisado: null,
  };
  const ahora = () => Math.floor(Date.now() / 1000);
  if (process.argv.includes('--computadoras')) {
    S.usuarios.push('ana');
    S.compartidas.push({ id: S.sig++, nombre: 'TimeMachine', fuente: 'disco:datos', ruta: '/Respaldos/mac', solo_lectura: false, visible: true, papelera: false, usuarios: ['ana'], creado: ahora() - 86400 * 30, uso: 'timemachine', max_gb: 500, aviso_dias: 7 });
    S.compartidas.push({ id: S.sig++, nombre: 'PCs', fuente: 'disco:datos', ruta: '/Respaldos/pcs', solo_lectura: false, visible: true, papelera: false, usuarios: ['ana'], creado: ahora() - 86400 * 30, uso: 'computadoras', max_gb: null, aviso_dias: 3 });
    S.comp[2] = [{ clave: 'MacBook de Ana.sparsebundle', nombre: 'MacBook de Ana', tipo: 'mac', tam: 182 * 2 ** 30, ultimo: ahora() - 3600 },
      { clave: 'iMac.sparsebundle', nombre: 'iMac', tipo: 'mac', tam: 96 * 2 ** 30, ultimo: ahora() - 86400 * 12 }];
    S.comp[3] = [{ clave: 'ana/OFICINA', nombre: 'OFICINA (ana)', tipo: 'windows', tam: 41 * 2 ** 30, ultimo: ahora() - 7200 }];
    S.hist.push({ id: 'c1', accion: 'computadora', carpeta: 2, carpeta_nombre: 'TimeMachine', equipo: 'MacBook de Ana', tipo: 'mac', empezo: ahora() - 3600, termino: ahora() - 3600, ok: true, tam: 182 * 2 ** 30 },
      { id: 'c2', accion: 'computadora', carpeta: 3, carpeta_nombre: 'PCs', equipo: 'OFICINA (ana)', tipo: 'windows', empezo: ahora() - 7200, termino: ahora() - 7200, ok: true, tam: 41 * 2 ** 30 });
    S.revisado = ahora() - 300;
  }
  const vistaComp = () => ({
    carpetas: S.compartidas.filter((c) => c.uso && c.uso !== 'normal').sort((a, b) => a.nombre.localeCompare(b.nombre)).map((c) => {
      const cs = (S.comp[c.id] || []).map((x) => ({ ...x, atrasada: c.aviso_dias > 0 && ahora() - x.ultimo > c.aviso_dias * 86400 }));
      return { id: c.id, nombre: c.nombre, uso: c.uso, max_gb: c.max_gb, aviso_dias: c.aviso_dias, usuarios: [...c.usuarios], fuente: c.fuente, ruta: c.ruta,
        disponible: MONTADOS.has(c.fuente), usado: cs.reduce((t, x) => t + x.tam, 0), libre: MONTADOS.has(c.fuente) ? 612 * 2 ** 30 : null, computadoras: cs };
    }),
    direccion: '\\\\crewdeck-prueba', direccion_mac: 'smb://crewdeck-prueba.local', avahi: !process.argv.includes('--sin-avahi'), revisado: S.revisado,
  });
  const vista = (c) => ({ ...c, usuarios: [...c.usuarios], disponible: MONTADOS.has(c.fuente) });
  const estado = () => ({
    ayudante: true, instalado: true, activo: S.activo,
    usuarios: [...S.usuarios].sort(), compartidas: S.compartidas.map(vista).sort((a, b) => a.nombre.localeCompare(b.nombre)),
    direccion: '\\\\crewdeck-prueba', direccion_mac: 'smb://crewdeck-prueba.local', avahi: !process.argv.includes('--sin-avahi'),
  });
  const nombreRedMalo = (n) => typeof n !== 'string' || !/^[A-Za-z0-9_-]{1,40}$/.test(n) || RESERVADOS.has(n.toLowerCase());
  const rutaMala = (r) => typeof r !== 'string' || !r.startsWith('/') || r.split('/').some((p) => p === '..');

  function datosCompartida(res, b, id) {
    if (nombreRedMalo(b.nombre)) return error(res, 400, 'El nombre en la red solo puede tener letras, números, guion o guion bajo (y no puede ser «homes», «printers»…).'), null;
    if (typeof b.fuente !== 'string' || !b.fuente.startsWith('disco:')) return error(res, 400, 'Solo se pueden compartir carpetas de discos montados desde el panel.'), null;
    if (!MONTADOS.has(b.fuente)) return error(res, 400, 'Ese disco no está montado.'), null;
    const ruta = b.ruta == null ? '/' : b.ruta;
    if (rutaMala(ruta)) return error(res, 400, 'Ruta no válida.'), null;
    if (S.compartidas.some((c) => c.id !== id && c.nombre.toLowerCase() === b.nombre.toLowerCase())) return error(res, 409, `Ya hay una carpeta compartida llamada «${b.nombre}».`), null;
    const us = Array.isArray(b.usuarios) ? b.usuarios : [];
    const no = us.find((u) => !S.usuarios.includes(u));
    if (no) return error(res, 400, `No existe el usuario SMB «${no}».`), null;
    const uso = b.uso == null ? 'normal' : b.uso;
    if (!['normal', 'timemachine', 'computadoras'].includes(uso)) return error(res, 400, 'Uso no válido'), null;
    const respaldo = uso !== 'normal';
    if (respaldo && b.solo_lectura) return error(res, 400, 'Una carpeta de respaldos tiene que ser de lectura y escritura'), null;
    if (respaldo && !us.length) return error(res, 400, 'Elige al menos un usuario SMB: con él se conecta la computadora'), null;
    if (uso === 'timemachine' && b.max_gb != null && !(Number.isInteger(b.max_gb) && b.max_gb >= 10 && b.max_gb <= 100000)) return error(res, 400, 'El tamaño máximo va de 10 a 100 000 GB (o vacío, sin límite)'), null;
    const aviso = b.aviso_dias == null ? 7 : b.aviso_dias;
    if (!(Number.isInteger(aviso) && aviso >= 0 && aviso <= 365)) return error(res, 400, 'Los días para avisar van de 0 (nunca) a 365'), null;
    return { nombre: b.nombre, fuente: b.fuente, ruta, solo_lectura: !!b.solo_lectura, visible: b.visible !== false, papelera: respaldo ? false : b.papelera !== false, usuarios: [...new Set(us)],
      uso, max_gb: uso === 'timemachine' ? (b.max_gb == null ? null : b.max_gb) : null, aviso_dias: aviso };
  }

  async function apiSmb(req, res, ruta, m, cuerpo, yo) {
    if (ruta === '/api/computadoras' || ruta === '/api/computadoras/revisar') {
      if (!yo) return error(res, 401, 'Inicia sesión.'), true;
      if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
      if (ruta === '/api/computadoras' && m === 'GET') return json(res, 200, vistaComp()), true;
      if (ruta === '/api/computadoras/revisar' && m === 'POST') { S.revisado = ahora(); S.revisiones = (S.revisiones || 0) + 1; return json(res, 200, vistaComp()), true; }
      return error(res, 405, 'Método no permitido'), true;
    }
    if (ruta !== '/api/smb' && !ruta.startsWith('/api/smb/')) return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede compartir carpetas.'), true;
    if (process.env.SMB_SIN_AYUDANTE === '1' || process.argv.includes('--sin-ayudante')) {
      if (m === 'GET' && ruta === '/api/smb') return json(res, 200, { ...estado(), ayudante: false, instalado: false, activo: false, usuarios: [] }), true;
      return error(res, 503, 'El ayudante del sistema no está funcionando.'), true;
    }
    const b = cuerpo || {};
    if (m === 'GET' && ruta === '/api/smb') return json(res, 200, estado()), true;

    if (m === 'POST' && ruta === '/api/smb/usuarios') {
      const n = b.nombre, c = b.contrasena;
      if (typeof n !== 'string' || !/^[a-z][a-z0-9_-]{0,31}$/.test(n)) return error(res, 400, 'El nombre debe empezar por letra y tener solo minúsculas, números, guion o guion bajo.'), true;
      if (CUENTAS_SISTEMA.has(n)) return error(res, 400, `«${n}» ya es una cuenta del sistema: elige otro nombre.`), true;
      if (typeof c !== 'string' || c.length < 8 || c.length > 128) return error(res, 400, 'La contraseña debe tener de 8 a 128 caracteres.'), true;
      if (S.usuarios.includes(n)) return json(res, 200, { nombre: n, nuevo: false }), true;
      S.usuarios.push(n);
      return json(res, 201, { nombre: n, nuevo: true }), true;
    }
    let x = /^\/api\/smb\/usuarios\/([^/]+)$/.exec(ruta);
    if (x && m === 'DELETE') {
      const n = decodeURIComponent(x[1]);
      if (!S.usuarios.includes(n)) return error(res, 404, 'No existe ese usuario SMB.'), true;
      S.usuarios = S.usuarios.filter((u) => u !== n);
      const cambiadas = [];
      for (const c of S.compartidas) if (c.usuarios.includes(n)) { c.usuarios = c.usuarios.filter((u) => u !== n); cambiadas.push(c.nombre); }
      return json(res, 200, { nombre: n, carpetas_cambiadas: cambiadas.length }), true;
    }

    if (m === 'POST' && ruta === '/api/smb/compartidas') {
      const d = datosCompartida(res, b, null);
      if (!d) return true;
      const c = { id: S.sig++, ...d, creado: Math.floor(Date.now() / 1000) };
      S.compartidas.push(c);
      S.activo = true;
      return json(res, 201, { id: c.id, nombre: c.nombre, ruta: c.ruta }), true;
    }
    x = /^\/api\/smb\/compartidas\/(\d+)$/.exec(ruta);
    if (x) {
      const id = +x[1], i = S.compartidas.findIndex((c) => c.id === id);
      if (i < 0) return error(res, 404, 'No existe esa carpeta compartida.'), true;
      if (m === 'PUT') {
        const d = datosCompartida(res, b, id);
        if (!d) return true;
        Object.assign(S.compartidas[i], d);
        return json(res, 200, { id, nombre: d.nombre, ruta: d.ruta }), true;
      }
      if (m === 'DELETE') {
        S.compartidas.splice(i, 1);
        return json(res, 200, { id }), true;
      }
    }
    return error(res, 404, 'No existe esa ruta de la API.'), true;
  }

  return { apiSmb, historial: () => S.hist };
};
