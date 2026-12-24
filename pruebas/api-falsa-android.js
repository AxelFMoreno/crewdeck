'use strict';
/*
  Android por ADB y monitor en tablet, falsos para la API de pruebas (PLAN-FASE5.md, «Android, parte 1», A2 y A3).
  - GET /api/android/encontrados, POST /api/android/emparejar, POST /api/android/conectar,
    POST /api/android/instalar, POST /api/android/{serial}/terminar.
  - PUT /api/equipos/{id}/monitor {activo} (GET /api/equipos ya trae «monitor» en cada equipo).
  - GET /api/monitor/entrar?c=prueba-monitor → cookie «crewdeck_monitor» y 303 a /?v=monitor;
    GET /api/monitor/yo → {equipo, nombre} o 401. Con esa cookie solo se lee el monitoreo (comoMonitor).
  Con --android hay un teléfono en «Emparejar con código» (el código bueno es 123456; 000000 falla con 403),
  uno ya emparejado para «Conectar» y uno por USB sin aceptar que se acepta solo a los 6 s.
  Con --android y --monitoreo además existe «tablet-sala» (app Android, monitor activado, batería 64 % sin enchufar).
  --sin-adb: el servidor no tiene adb. Instalar con un nombre que diga «lejos» responde 504.
*/
module.exports = function crearAndroid({ json, error, opcion, equipos, medidas, cookie }) {
  const ahora = () => Math.floor(Date.now() / 1000);
  const espera = (ms) => new Promise((ok) => setTimeout(ok, ms));
  const GB = 1024 ** 3;
  const lista = equipos();
  const CASA = /^(192\.168\.|10\.|172\.(1[6-9]|2\d|3[01])\.)/;
  const inicio = Date.now();
  const sesiones = new Map();   // token de monitor → id del equipo
  let emparejar = [], conectar = [], disp = [];
  if (opcion('android')) {
    emparejar = [{ nombre: 'adb-R5CW30-pair', host: '192.168.0.35', puerto: 37119, modelo: 'SM-S918B' }];
    conectar = [{ nombre: 'adb-R9TT12-tls', host: '192.168.0.88', puerto: 41235, modelo: 'SM-X210' }];
    disp = [{ serial: 'RZ8T60QWERT', estado: 'unauthorized', modelo: 'Pixel 7a', via: 'usb', aceptaEn: inicio + 6000 }];
  }
  const sig = () => Math.max(0, ...lista.map((x) => x.id)) + 1;
  function nuevoAndroid(nombre, modos, bateria) {
    const id = sig();
    lista.push({ id, nombre, host: '192.168.0.' + (100 + id), puerto: 0, usuario: '', local: false, via: 'agente', version: 'android-0.1.0', mac: null, huella: null, creado: ahora(), monitor: modos.includes('monitor') });
    if (medidas) medidas(id, { cpu: 18, nucleos: 8, carga: 1.4, temp: 36, ram: { total: 6 * GB, usada: 3.9 * GB }, encendido: 5 * 3600, red: { rx_bps: 2.4e4, tx_bps: 6e3 }, bateria,
      discos: [{ montaje: '/data', tamano: 110 * GB, usado: 47 * GB }] });
    return lista[lista.length - 1];
  }
  if (opcion('android') && opcion('monitoreo')) nuevoAndroid('tablet-sala', ['monitor'], { porcentaje: 64, enchufado: false });

  const vistaDisp = () => disp.map((d) => {
    if (d.aceptaEn && Date.now() >= d.aceptaEn) { d.estado = 'device'; delete d.aceptaEn; }
    return { serial: d.serial, estado: d.estado, modelo: d.modelo, via: d.via };
  });
  const sinPuerto = (x) => ({ nombre: x.nombre, host: x.host, puerto: x.puerto });
  const monitorDe = (req) => {
    const t = cookie(req, 'crewdeck_monitor'), id = t && sesiones.get(t), e = id != null && lista.find((x) => x.id === id);
    return e && e.monitor ? e : null;
  };
  const LEE = /^\/api\/monitoreo(\/avisos|\/\d+\/historial)?$/;
  // Con la cookie de monitor solo se leen GET /api/monitoreo, /avisos y /{id}/historial.
  function comoMonitor(req, ruta, m) {
    if (m !== 'GET' || !LEE.test(ruta) || !monitorDe(req)) return null;
    return { usuario: '(monitor)', rol: 'administrador' };
  }

  async function apiAndroid(req, res, ruta, m, cuerpo, yo) {
    const b = cuerpo || {};
    if (ruta === '/api/monitor/entrar' && m === 'GET') {
      const c = new URL(req.url, 'http://x').searchParams.get('c');
      const e = lista.find((x) => x.monitor && /^android-/.test(x.version || ''));
      if (c !== 'prueba-monitor' || !e) return error(res, 403, 'Esta entrada ya se usó o caducó: vuelve a abrir el monitor desde la app'), true;
      const t = require('crypto').randomBytes(16).toString('hex');
      sesiones.set(t, e.id);
      res.writeHead(303, { Location: '/?v=monitor', 'Set-Cookie': `crewdeck_monitor=${t}; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000` });
      return res.end(), true;
    }
    if (ruta === '/api/monitor/yo' && m === 'GET') {
      const e = monitorDe(req);
      if (!e) return error(res, 401, 'No es un monitor: ábrelo desde la app de Crewdeck'), true;
      return json(res, 200, { equipo: e.id, nombre: e.nombre }), true;
    }
    const mm = ruta.match(/^\/api\/equipos\/(\d+)\/monitor$/);
    if (!mm && !ruta.startsWith('/api/android/')) return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
    if (mm) {
      if (m !== 'PUT') return error(res, 405, 'Método no permitido.'), true;
      const e = lista.find((x) => x.id === Number(mm[1]) && x.via === 'agente');
      if (!e) return error(res, 404, 'Ese equipo no existe o no tiene la app / el agente de equipo'), true;
      if (typeof b.activo !== 'boolean') return error(res, 400, 'Falta «activo»'), true;
      await espera(300);
      e.monitor = b.activo;
      if (!b.activo) for (const [t, id] of sesiones) if (id === e.id) sesiones.delete(t);
      return json(res, 200, { monitor: e.monitor }), true;
    }
    if (ruta === '/api/android/encontrados' && m === 'GET') {
      if (opcion('sin-adb')) return json(res, 200, { adb: false, error: 'Falta adb en el servidor: instálalo con sudo apt install adb', dispositivos: [], emparejar: [], conectar: [] }), true;
      return json(res, 200, { adb: true, dispositivos: vistaDisp(), emparejar: emparejar.map(sinPuerto), conectar: conectar.map(sinPuerto) }), true;
    }
    if (ruta === '/api/android/emparejar' && m === 'POST') {
      const host = String(b.host || ''), codigo = String(b.codigo || '');
      if (!CASA.test(host)) return error(res, 400, 'La dirección del teléfono debe ser de la red de casa'), true;
      if (!/^\d{6}$/.test(codigo)) return error(res, 400, 'El código son 6 números (sale en el teléfono)'), true;
      await espera(1200);
      if (codigo !== '123456') return error(res, 403, 'El teléfono no aceptó el código: revisa los números o vuelve a abrir «Emparejar con código»'), true;
      const x = emparejar.find((p) => p.host === host);
      emparejar = emparejar.filter((p) => p.host !== host);
      const serial = `${host}:40123`;
      if (!disp.some((d) => d.serial === serial)) disp.push({ serial, estado: 'device', modelo: (x && x.modelo) || 'Android', via: 'wifi' });
      return json(res, 200, { emparejado: true, serial }), true;
    }
    if (ruta === '/api/android/conectar' && m === 'POST') {
      const host = String(b.host || '');
      if (!CASA.test(host)) return error(res, 400, 'La dirección del teléfono debe ser de la red de casa'), true;
      await espera(800);
      const x = conectar.find((p) => p.host === host);
      if (!x) return error(res, 502, 'No se pudo conectar: el teléfono no respondió (¿sigue encendida la depuración inalámbrica?)'), true;
      conectar = conectar.filter((p) => p !== x);
      const serial = `${host}:${x.puerto}`;
      disp.push({ serial, estado: 'device', modelo: x.modelo, via: 'wifi' });
      return json(res, 200, { serial }), true;
    }
    if (ruta === '/api/android/instalar' && m === 'POST') {
      const d = disp.find((x) => x.serial === b.serial);
      if (!d) return error(res, 400, 'Dispositivo no válido'), true;
      vistaDisp();
      if (d.estado !== 'device') return error(res, 409, 'El teléfono no está listo: acepta «¿Permitir depuración?» en su pantalla'), true;
      const modos = Array.isArray(b.modos) ? b.modos.filter((x) => x === 'vigilante' || x === 'monitor') : [];
      const nombre = String(b.nombre || '').trim() || d.modelo;
      if ([...nombre].length > 60) return error(res, 400, 'El nombre va hasta 60 caracteres'), true;
      await espera(opcion('lento') ? 6000 : 2500);
      if (/lejos/.test(nombre)) return error(res, 504, 'La app se instaló pero no llegó a vincularse: ¿el teléfono llega a http://192.168.0.243:8080?'), true;
      const e = nuevoAndroid(nombre, modos, { porcentaje: 81, enchufado: d.via === 'usb' });
      return json(res, 200, { id: e.id, nombre: e.nombre, servidor: 'http://192.168.0.243:8080', modos }), true;
    }
    const mt = ruta.match(/^\/api\/android\/([^/]+)\/terminar$/);
    if (mt && m === 'POST') {
      const serial = decodeURIComponent(mt[1]), d = disp.find((x) => x.serial === serial);
      if (!d) return error(res, 400, 'Dispositivo no válido'), true;
      await espera(600);
      disp = disp.filter((x) => x !== d);
      return json(res, 200, { depuracion_inalambrica_apagada: d.via === 'wifi' }), true;
    }
    return error(res, 404, 'No existe esa ruta de la API.'), true;
  }
  return { apiAndroid, comoMonitor };
};
