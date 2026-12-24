/* API falsa de las apps de servidor en un teléfono (/api/equipos/{id}/apps…). Contrato en PLAN-FASE5.md, «Plan de Android, parte 2».
   Necesita --android --monitoreo, que crean «tablet-sala». Opciones:
     --android-apps         motor listo, Dufs encendida y Syncthing en pausa por calor
     --android-apps-vacia   apto, sin motor ni apps
     --android-apps-no      teléfono de 32 bits: no apto
   Sin opciones responde 404 (app de Crewdeck antigua). Una opción con «falla» en el valor deja la instalación en error.
   Las órdenes se notan en la medida siguiente (~0,6 s). POST /api/_prueba/android-apps {callado:true} deja de medir; {libre:n}; {motorMal:true} hace fallar el motor al instalar;
   {poner:[app, campos]} cambia una app; {sinRespuesta:true} hace que lo que pregunta al teléfono dé 504. Siempre devuelve lo recibido en la última orden. */
'use strict';
module.exports = ({ json, error, opcion, equipos }) => {
  const MB = 1024 ** 2, GB = 1024 ** 3, ahora = () => Math.floor(Date.now() / 1000), HOST = 'http://192.168.0.104:';
  const con = opcion('android-apps'), no = opcion('android-apps-no'), hay = con || no || opcion('android-apps-vacia');
  const CAT = [
    { id: 'dufs', nombre: 'Dufs', descripcion: 'Tus archivos por web y WebDAV, con usuario y contraseña.', icono: 'i-carpeta', tamano: 3 * MB, puerto: 5000, opciones: [{ id: 'usuario', nombre: 'Usuario', tipo: 'texto', obligatoria: true }, { id: 'contrasena', nombre: 'Contraseña', tipo: 'secreto', obligatoria: true }, { id: 'carpeta', nombre: 'Carpeta', tipo: 'carpeta', obligatoria: false }] },
    { id: 'syncthing', nombre: 'Syncthing', descripcion: 'Mantiene carpetas iguales entre tus equipos.', icono: 'i-sedes', tamano: 32 * MB, puerto: 8384, opciones: [{ id: 'usuario', nombre: 'Usuario', tipo: 'texto', obligatoria: true }, { id: 'contrasena', nombre: 'Contraseña', tipo: 'secreto', obligatoria: true }] },
    { id: 'navidrome', nombre: 'Navidrome', descripcion: 'Tu música desde cualquier app compatible con Subsonic.', icono: 'i-volumen', tamano: 73 * MB, puerto: 4533, opciones: [{ id: 'contrasena', nombre: 'Contraseña de «admin»', tipo: 'secreto', obligatoria: true, inicial: true }] },
  ];
  const T = { motor: con ? { estado: 'listo', alpine: '3.22', ocupa: 61 * MB } : { estado: 'no' }, libre: 63 * GB, limites: { temperatura_max: 45, solo_enchufado: false, solo_wifi: true }, apps: [], momento: ahora(), callado: false, motorMal: false, sinRespuesta: false, ultima: null };
  const una = (id, x) => { const c = CAT.find((y) => y.id === id); return { id, nombre: c.nombre, version: { dufs: '0.43.0-r1', syncthing: '1.29.7-r2', navidrome: '0.56.1-r0' }[id], estado: 'apagada', puerto: c.puerto, ocupa: c.tamano * 3, al_arrancar: true, ...x }; };
  if (con) T.apps = [una('dufs', { estado: 'encendida', memoria: 9 * MB }), una('syncthing', { estado: 'pausada', motivo: 'El teléfono llegó a 45 °C. Vuelve sola cuando baje a 40.', al_arrancar: false })];
  const medir = () => { if (!T.callado) T.momento = Math.max(ahora(), T.momento + 1); };
  const luego = (f, ms = 600) => setTimeout(() => { f(); medir(); }, ms);
  setInterval(() => { if (!T.callado && ahora() - T.momento > 20) T.momento = ahora(); }, 5000).unref();
  const enciende = (a) => { a.estado = 'encendida'; a.memoria = { dufs: 9, syncthing: 74, navidrome: 58 }[a.id] * MB; delete a.motivo; };
  const apaga = (a) => { a.estado = 'apagada'; delete a.memoria; delete a.motivo; };
  function instalar(b) {
    const mal = Object.values(b.opciones || {}).some((v) => /falla/.test(v)), a = una(b.app, { estado: 'instalando', puerto: b.puerto, al_arrancar: !!b.al_arrancar, ocupa: 0, version: '' });
    const pasos = [['descargar', 35], ['descargar', 80], ['instalar', null]];
    const seguir = () => {
      const p = pasos.shift();
      if (p) { a.progreso = { fase: p[0], porcentaje: p[1] }; if (!T.apps.includes(a)) T.apps.push(a); return luego(seguir, 1500); }
      delete a.progreso; Object.assign(a, { ...una(b.app), puerto: b.puerto, al_arrancar: !!b.al_arrancar });
      if (mal) { a.estado = 'error'; a.motivo = 'No arrancó: el programa se cerró al empezar.'; } else enciende(a);
    };
    if (T.motor.estado === 'listo') return luego(seguir);
    luego(() => { T.motor = { estado: 'preparando' }; }, 300);
    luego(() => { if (T.motorMal) { T.motor = { estado: 'error', error: 'la descarga de Alpine no coincide con su huella' }; return; } T.motor = { estado: 'listo', alpine: '3.22', ocupa: 61 * MB }; luego(seguir, 300); }, 2500);
  }
  async function apiAndroidApps(req, res, ruta, m, b, yo, clave) {
    b = b || {};
    const di = (c, v) => (json(res, c, v), true), mal = (c, t) => (error(res, c, t), true);
    if (ruta === '/api/_prueba/android-apps') {
      for (const k of ['callado', 'libre', 'motorMal', 'sinRespuesta']) if (b[k] !== undefined) T[k] = b[k];
      if (b.callado) T.momento = ahora() - 900;
      if (b.poner) { Object.assign(T.apps.find((a) => a.id === b.poner[0]), b.poner[1]); medir(); }
      return di(200, { ultima: T.ultima });
    }
    const r = ruta.match(/^\/api\/equipos\/(\d+)\/apps(?:\/([a-z]+)(?:\/([a-z]+))?)?$/);
    if (!r) return false;
    if (!yo) return mal(401, 'Inicia sesión.');
    if (yo.rol !== 'administrador') return mal(403, 'Solo un administrador puede hacer esto');
    const e = equipos().find((x) => x.id === Number(r[1]) && /^android-/.test(x.version || ''));
    if (!e || !hay) return mal(404, 'Ese equipo no existe o su app no puede tener apps de servidor');
    const [, , id, sub] = r, a = id && T.apps.find((x) => x.id === id);
    if (!id && m === 'GET') return di(200, { apto: !no, ...(no ? { motivo: 'Hace falta un procesador de 64 bits.' } : {}), motor: T.motor, libre: T.libre, limites: T.limites, apps: T.apps.map((x) => ({ ...x, url: HOST + x.puerto + '/' })), catalogo: CAT.map((c) => ({ ...c, instalada: T.apps.some((x) => x.id === c.id) })), momento: T.momento });
    if (m !== 'GET') T.ultima = { m, ruta: ruta.replace(/^\/api\/equipos\/\d+/, ''), cuerpo: { ...b, ...(b.mi_contrasena ? { mi_contrasena: '***' } : {}) } };
    const puertoMal = (p, de) => (!Number.isInteger(p) || p < 1024 || p > 65535 ? [400, 'El puerto va de 1024 a 65535'] : T.apps.some((x) => x.puerto === p && x.id !== de) ? [409, `El puerto ${p} ya lo usa otra app del teléfono`] : null);
    if (m !== 'GET' && T.sinRespuesta) return mal(504, 'El teléfono no responde: mira que esté encendido y con wifi');
    if (!id && m === 'POST') {
      const c = CAT.find((x) => x.id === b.app);
      if (!c) return mal(400, 'Esa app no está en la lista');
      if (no) return mal(409, 'Este teléfono no puede tener apps');
      if (T.apps.some((x) => x.id === c.id)) return mal(409, 'Esa app ya está instalada');
      const falta = c.opciones.find((o) => o.obligatoria && !(b.opciones || {})[o.id]);
      if (falta) return mal(400, `Falta «${falta.nombre}»`);
      const p = puertoMal(b.puerto === undefined ? c.puerto : b.puerto, c.id);
      if (p) return mal(...p);
      if (T.libre - c.tamano < 2 * GB) return mal(409, 'No hay espacio: deben quedar 2 GB libres');
      instalar({ ...b, puerto: b.puerto || c.puerto });
      return di(202, { app: c.id, estado: 'instalando' });
    }
    if (!id && m === 'DELETE') {
      if (!clave(b.mi_contrasena)) return mal(403, 'Esa no es tu contraseña');
      luego(() => { T.apps = []; T.motor = { estado: 'no' }; });
      return di(202, {});
    }
    if (id === 'limites' && m === 'PUT') {
      if (!Number.isInteger(b.temperatura_max) || b.temperatura_max < 35 || b.temperatura_max > 50) return mal(400, 'La temperatura va de 35 a 50');
      luego(() => { T.limites = { temperatura_max: b.temperatura_max, solo_enchufado: !!b.solo_enchufado, solo_wifi: !!b.solo_wifi }; });
      return di(202, {});
    }
    if (!a) return mal(404, 'Esa app no está instalada');
    if (sub === 'registro' && m === 'GET') return T.sinRespuesta ? mal(504, 'El teléfono no responde: mira que esté encendido y con wifi') : di(200, { lineas: id === 'dufs' ? ['Listening on:', `  ${HOST}${a.puerto}/`, '192.168.0.20 "GET /<b>fotos</b>/" 200'] : [] });
    if (sub && m === 'POST') {
      if (!['encender', 'apagar', 'reiniciar', 'actualizar'].includes(sub)) return mal(404, 'No existe esa acción');
      if (a.estado === 'instalando') return mal(409, 'Espera a que termine de instalarse');
      luego(() => { if (sub === 'apagar') apaga(a); else if (sub !== 'actualizar' || a.estado === 'encendida') enciende(a); });
      return di(202, {});
    }
    if (!sub && m === 'PUT') {
      const p = b.puerto !== undefined && puertoMal(b.puerto, id);
      if (p) return mal(...p);
      luego(() => { if (b.puerto) a.puerto = b.puerto; if (b.al_arrancar !== undefined) a.al_arrancar = b.al_arrancar; });
      return di(202, {});
    }
    if (!sub && m === 'DELETE') {
      if (!clave(b.mi_contrasena)) return mal(403, 'Esa no es tu contraseña');
      luego(() => { T.apps = T.apps.filter((x) => x !== a); });
      return di(202, {});
    }
    return mal(405, 'Método no permitido.');
  }
  return { apiAndroidApps };
};
