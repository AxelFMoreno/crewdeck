'use strict';
/*
  Monitoreo falso para la API de pruebas (contratos M1–M7 de PLAN-FASE4.md).
  - GET /api/monitoreo, GET /api/monitoreo/{id}/historial, GET /api/monitoreo/avisos, GET|PUT /api/monitoreo/reglas,
    GET /api/monitoreo/smart, GET|PUT /api/monitoreo/ups, POST /api/monitoreo/ups/buscar.
  - POST /api/equipos/{id}/energia, PUT /api/equipos/{id}/mac, GET /api/equipos/energia/historial,
    GET /api/equipos/{id}/docker, POST /api/equipos/{id}/docker/{c}/{accion},
    POST /api/equipos/agente/codigo, GET /api/equipos/{id}/agente, PUT /api/equipos/{id}/vigilante.
  Con --monitoreo se añaden equipos de ejemplo (además de «nas-casa» de --listo):
    «i5-apps» con el agente de equipo, «raspberry» que no responde, «nas-casa» sin sudoers ni grupo docker.
  --sin-upsc: el servidor no tiene nut-client. --sin-telegram: el vigilante responde 409.
  Al pedir un código de agente, a los 4 s aparece un equipo nuevo con via «agente».
  --equipo-sin-docker: «pc-taller» (SSH, sin Docker) para «Instalar Docker»: GET /docker/estado, POST /docker/instalar,
    POST /api/equipos/{id}/ayudante y /agente/instalar con `equipo` (sudo con «buena»; «sinsudo» responde sin_sudo).
*/
module.exports = function crearMonitoreo({ json, error, opcion, equipos, nombreEquipo }) {
  const ahora = () => Math.floor(Date.now() / 1000);
  const espera = (ms) => new Promise((ok) => setTimeout(ok, ms));
  const GB = 1024 ** 3;
  const lista = equipos();
  const MED = new Map();   // id → medidas fijas del equipo
  const DEF = { cpu: [90, 10, 'CPU', '%'], ram: [90, 10, 'Memoria', '%'], temp: [85, 5, 'Temperatura', '°C'], disco: [90, 0, 'Disco más lleno', '%'], sin_respuesta: [0, 3, 'Sin respuesta', ''] };
  const reglasTodos = Object.fromEntries(Object.entries(DEF).map(([t, [u, m]]) => [t, { umbral: u, minutos: m, activa: true }]));
  const reglasEq = new Map();   // id → {tipo: {umbral, minutos, activa}}
  const avisos = [], energia = [], codigos = new Map();
  let sigAviso = 1, sigEnergia = 1;
  const ups = { fuentes: ['ups@localhost'], apagar: { activo: false, bateria: 30, minutos: 10, equipos: [], este_servidor: true } };

  if (opcion('monitoreo')) {
    const t = ahora();
    const nas = lista.find((x) => x.nombre === 'nas-casa');
    if (nas) Object.assign(nas, { via: 'ssh', mac: '00:11:32:aa:bb:01' });
    const sig = () => Math.max(0, ...lista.map((x) => x.id)) + 1;
    lista.push({ id: sig(), nombre: 'i5-apps', host: '192.168.0.31', puerto: 22, usuario: 'root', local: false, via: 'agente', version: '0.9.0', mac: '3c:7c:3f:12:34:56', huella: null, creado: t - 2 * 86400 });
    lista.push({ id: sig(), nombre: 'raspberry', host: '192.168.0.44', puerto: 22, usuario: 'pi', local: false, via: 'ssh', mac: null, huella: 'SHA256:abc', creado: t - 9 * 86400 });
    // --equipo-sin-docker: «pc-taller» por SSH sin Docker; su cuenta usa sudo con la contraseña «buena» («sinsudo» = no puede).
    if (opcion('equipo-sin-docker')) lista.push({ id: sig(), nombre: 'pc-taller', host: '192.168.0.52', puerto: 22, usuario: 'ana', local: false, via: 'ssh', mac: null, huella: 'SHA256:def', creado: t - 3600, sinDocker: true });
    const rasp = lista.find((x) => x.nombre === 'raspberry'), i5 = lista.find((x) => x.nombre === 'i5-apps');
    MED.set(0, { cpu: 23.4, nucleos: 4, carga: 0.92, temp: 51, ram: { total: 16 * GB, usada: 6.2 * GB }, encendido: 9 * 86400 + 3600 * 5, red: { rx_bps: 1.2e6, tx_bps: 3.4e5 },
      discos: [{ montaje: '/', tamano: 240 * GB, usado: 92 * GB }, { montaje: '/srv/datos', tamano: 3.6 * 1024 * GB, usado: 3.35 * 1024 * GB }] });
    if (nas) MED.set(nas.id, { cpu: 8.1, nucleos: 2, carga: 0.3, temp: 44, ram: { total: 2 * GB, usada: 1.1 * GB }, encendido: 41 * 86400, red: { rx_bps: 2.1e5, tx_bps: 8.8e6 },
      discos: [{ montaje: '/volume1', tamano: 1.8 * 1024 * GB, usado: 1.1 * 1024 * GB }] });
    MED.set(i5.id, { cpu: 94.6, nucleos: 4, carga: 3.9, temp: 88, ram: { total: 8 * GB, usada: 7.5 * GB }, encendido: 3 * 86400, red: { rx_bps: 4.5e4, tx_bps: 1.2e4 }, bateria: { porcentaje: 87, enchufado: true },
      discos: [{ montaje: '/', tamano: 120 * GB, usado: 61 * GB }] });
    MED.set(rasp.id, { cpu: 12, nucleos: 4, carga: 0.2, temp: null, ram: { total: 4 * GB, usada: 0.9 * GB }, encendido: 86400, red: { rx_bps: 0, tx_bps: 0 },
      discos: [{ montaje: '/', tamano: 32 * GB, usado: 11 * GB }], caido: true, ultimo_ok: t - 47 * 60 });
    reglasEq.set(i5.id, { temp: { umbral: 92, minutos: 5, activa: true } });
    const av = (e, tipo, valor, umbral, empezo, termino, texto) => avisos.push({ id: sigAviso++, equipo: { id: e.id, nombre: e.nombre }, tipo, valor, umbral, empezo, termino, texto });
    av(rasp, 'sin_respuesta', null, null, t - 44 * 60, null, 'raspberry no responde: No se pudo llegar al equipo (tiempo agotado)');
    av(i5, 'cpu', 94.6, 90, t - 26 * 60, null, 'i5-apps lleva 26 min con la CPU al 95 % (límite 90 %)');
    av({ id: 0, nombre: nombreEquipo() }, 'disco', 93, 90, t - 3 * 3600, null, `${nombreEquipo()}: /srv/datos está al 93 % (límite 90 %)`);
    av({ id: 0, nombre: nombreEquipo() }, 'smart:WD-WX11A:ciclos', 1450, 1000, t - 5 * 3600, null, 'El disco WDC WD10EZEX (WD-WX11A) aparcó el cabezal 1450 veces hoy');
    av(i5, 'temp', 93, 92, t - 30 * 3600, t - 29 * 3600, 'i5-apps llegó a 93 °C (límite 92 °C)');
    av({ id: 0, nombre: nombreEquipo() }, 'ups:ups@localhost:luz', null, null, t - 50 * 3600, t - 50 * 3600 + 420, 'Se fue la luz: el UPS ups@localhost va con batería');
    energia.push({ id: sigEnergia++, momento: t - 3 * 86400, equipo: { id: i5.id, nombre: i5.nombre }, accion: 'reiniciar', por: 'admin', ok: true, detalle: '' });
    if (nas) energia.push({ id: sigEnergia++, momento: t - 86400, equipo: { id: nas.id, nombre: nas.nombre }, accion: 'apagar', por: 'admin', ok: false, detalle: 'Falta la línea de sudoers' });
    energia.push({ id: sigEnergia++, momento: t - 50 * 3600 + 400, equipo: { id: 0, nombre: nombreEquipo() }, accion: 'docker reiniciar jellyfin', por: 'UPS', ok: true, detalle: '' });
  }
  const medDe = (id) => {
    if (!MED.has(id)) MED.set(id, { cpu: 5 + (id * 7) % 30, nucleos: 2, carga: 0.2, temp: 40, ram: { total: 4 * GB, usada: 1.5 * GB }, encendido: 3600, red: { rx_bps: 1e4, tx_bps: 1e4 }, discos: [{ montaje: '/', tamano: 64 * GB, usado: 20 * GB }] });
    return MED.get(id);
  };
  const equipoDe = (id) => (Number(id) === 0 ? { id: 0, nombre: nombreEquipo(), este: true } : lista.find((x) => x.id === Number(id)));
  const midiendo = () => [{ id: 0, nombre: nombreEquipo(), este_servidor: true }, ...lista.filter((x) => !x.local).map((x) => ({ id: x.id, nombre: x.nombre, este_servidor: false }))];
  function vistaEquipo(e) {
    const m = medDe(e.id), t = ahora();
    return { id: e.id, nombre: e.nombre, este_servidor: e.este_servidor, responde: m.caido ? false : true, error: m.caido ? 'No se pudo llegar al equipo (tiempo agotado)' : null,
      medido: t - 20, ultimo_ok: m.caido ? m.ultimo_ok : t - 20, cpu: m.cpu, nucleos: m.nucleos, carga: m.carga, temp: m.temp, ram: m.ram, encendido: m.encendido, red: m.red, bateria: m.bateria || null, discos: m.discos };
  }
  function historial(id, horas) {
    const m = medDe(id), paso = Math.max(60, Math.round(horas * 3600 / 360)), n = Math.min(360, Math.floor(horas * 3600 / paso)), fin = ahora() - (ahora() % paso);
    const puntos = [];
    for (let i = n - 1; i >= 0; i--) {
      const mo = fin - i * paso, f = (n - i) / n, ola = Math.sin(mo / 2400) * 0.5 + Math.sin(mo / 517) * 0.25;
      if (m.caido && i < 3) continue;
      if (id !== 0 && i > n * 0.42 && i < n * 0.47 && horas >= 24) { puntos.push([mo, null, null, null, null, null, null, null]); continue; }
      const lleno = Math.max(...m.discos.map((d) => d.usado / d.tamano * 100));
      puntos.push([mo, Math.max(0, Math.min(100, m.cpu * (0.6 + 0.5 * f) + ola * 12)), Math.max(0, Math.min(100, m.ram.usada / m.ram.total * 100 + ola * 6)),
        m.temp == null ? null : Math.round(m.temp + ola * 6), Math.max(0, m.carga * (0.7 + ola * 0.4)), Math.round((lleno - 2 + 2 * f) * 10) / 10,
        Math.max(0, m.red.rx_bps * (1 + ola)), Math.max(0, m.red.tx_bps * (1 - ola * 0.8))]);
    }
    return { paso, columnas: ['momento', 'cpu', 'ram', 'temp', 'carga', 'disco', 'rx_bps', 'tx_bps'], puntos };
  }
  function reglas(id) {
    const propias = id == null ? null : reglasEq.get(id) || {};
    return Object.entries(DEF).map(([tipo, [u, mi, nombre, unidad]]) => {
      const p = propias && propias[tipo], b = p || reglasTodos[tipo];
      return { tipo, nombre, unidad, umbral: tipo === 'sin_respuesta' ? null : b.umbral, minutos: b.minutos, activa: b.activa, propia: id == null ? true : !!p, por_defecto: { umbral: tipo === 'sin_respuesta' ? null : u, minutos: mi } };
    });
  }
  const vistaUps = () => {
    const sinUpsc = opcion('sin-upsc'), t = ahora();
    return { upsc: !sinUpsc, cada: 15, fuentes: ups.fuentes, apagar: ups.apagar,
      ups: sinUpsc ? [] : ups.fuentes.map((f, i) => (f === 'ups@localhost'
        ? { fuente: f, responde: true, error: null, estado: 'red', estado_texto: 'OL', carga: 100, autonomia_s: 2460, consumo_pct: 18, voltaje: 127, marca: 'APC', modelo: 'Back-UPS 900', en_bateria_desde: null, apagado_hecho: false }
        : i % 2 ? { fuente: f, responde: true, error: null, estado: 'bateria', estado_texto: 'OB DISCHRG', carga: 64, autonomia_s: 780, consumo_pct: 31, voltaje: 0, marca: 'CyberPower', modelo: 'CP1500', en_bateria_desde: t - 300, apagado_hecho: false }
          : { fuente: f, responde: false, error: 'Data stale', estado: 'sin_datos', estado_texto: '', carga: null, autonomia_s: null, consumo_pct: null, voltaje: null, marca: null, modelo: null, en_bateria_desde: null, apagado_hecho: false })) };
  };
  const MAC = /^[0-9a-f]{2}(:[0-9a-f]{2}){5}$/;
  const anotarEnergia = (e, accion, por, ok, detalle) => energia.unshift({ id: sigEnergia++, momento: ahora(), equipo: { id: e.id, nombre: e.nombre }, accion, por, ok, detalle: detalle || '' });
  const CONT = new Map();
  const contDe = (id) => {
    if (!CONT.has(id)) CONT.set(id, [
      { id: 'a1b2c3', nombre: 'jellyfin', imagen: 'jellyfin/jellyfin:10.9', estado: 'running', texto: 'Up 3 hours (healthy)', salud: 'bien', proyecto: 'media', puertos: '8096->8096/tcp' },
      { id: 'd4e5f6', nombre: 'pihole', imagen: 'pihole/pihole:latest', estado: 'running', texto: 'Up 2 days (unhealthy)', salud: 'mal', proyecto: null, puertos: '53->53/udp, 8080->80/tcp' },
      { id: 'a7b8c9', nombre: 'respaldo-nocturno', imagen: 'restic/restic:0.17', estado: 'exited', texto: 'Exited (0) 9 hours ago', salud: null, proyecto: null, puertos: '' },
    ]);
    return CONT.get(id);
  };

  async function apiMonitoreo(req, res, ruta, m, cuerpo, yo, exigir) {
    const mon = ruta === '/api/monitoreo' || ruta.startsWith('/api/monitoreo/');
    const eqx = !/\/agente\/desinstalar$/.test(ruta) && /^\/api\/equipos\/(\d+\/(energia|mac|docker|agente|vigilante|arreglar|ayudante)(\/.*)?|energia\/historial|agente\/(codigo|instalar))$/.test(ruta);
    if (!mon && !eqx) return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
    const q = new URL(req.url, 'http://x').searchParams, b = cuerpo || {};
    if (ruta === '/api/monitoreo' && m === 'GET') {
      return json(res, 200, { cada: 60, avisos_abiertos: avisos.filter((a) => a.termino == null).length, equipos: midiendo().map(vistaEquipo) }), true;
    }
    let mm = ruta.match(/^\/api\/monitoreo\/(\d+)\/historial$/);
    if (mm && m === 'GET') {
      const id = Number(mm[1]);
      if (!equipoDe(id)) return error(res, 404, 'Ese equipo no existe'), true;
      const h = Math.max(1, Math.min(168, Number(q.get('horas')) || 24));
      return json(res, 200, historial(id, h)), true;
    }
    if (ruta === '/api/monitoreo/avisos' && m === 'GET') {
      let l = [...avisos].sort((a, b2) => ((a.termino == null) === (b2.termino == null) ? b2.empezo - a.empezo : a.termino == null ? -1 : 1));
      if (q.get('abiertos') === 'true') l = l.filter((a) => a.termino == null);
      if (q.get('equipo') != null && q.get('equipo') !== '') l = l.filter((a) => a.equipo.id === Number(q.get('equipo')));
      if (q.get('antes')) l = l.filter((a) => a.id < Number(q.get('antes')));
      return json(res, 200, { avisos: l.slice(0, Math.min(200, Number(q.get('limite')) || 50)) }), true;
    }
    if (ruta === '/api/monitoreo/reglas' && m === 'GET') {
      const id = q.get('equipo') != null && q.get('equipo') !== '' ? Number(q.get('equipo')) : null;
      if (id != null && !equipoDe(id)) return error(res, 404, 'Ese equipo no existe'), true;
      return json(res, 200, { reglas: reglas(id) }), true;
    }
    if (ruta === '/api/monitoreo/reglas' && m === 'PUT') {
      const id = b.equipo == null ? null : Number(b.equipo);
      if (id != null && !equipoDe(id)) return error(res, 404, 'Ese equipo no existe'), true;
      if (!DEF[b.tipo]) return error(res, 400, 'Tipo de regla no válido'), true;
      if (b.heredar === true) {
        if (id == null) return error(res, 400, '«heredar» es solo para un equipo'), true;
        const p = reglasEq.get(id); if (p) delete p[b.tipo];
        return json(res, 200, { reglas: reglas(id) }), true;
      }
      const porc = b.tipo !== 'temp';
      if (b.umbral != null && (typeof b.umbral !== 'number' || (porc ? b.umbral < 1 || b.umbral > 100 : b.umbral < 30 || b.umbral > 120))) return error(res, 400, porc ? 'El límite va de 1 a 100 %' : 'El límite va de 30 a 120 °C'), true;
      if (b.minutos != null && (!Number.isInteger(b.minutos) || b.minutos < 0 || b.minutos > 1440)) return error(res, 400, 'Los minutos van de 0 a 1440'), true;
      const base = id == null ? reglasTodos : (reglasEq.get(id) || reglasEq.set(id, {}).get(id));
      const antes = base[b.tipo] || { ...reglasTodos[b.tipo] };
      base[b.tipo] = { umbral: b.umbral ?? antes.umbral, minutos: b.minutos ?? antes.minutos, activa: b.activa ?? antes.activa };
      if (base[b.tipo].activa === false) for (const a of avisos) if (a.termino == null && a.tipo === b.tipo && (id == null || a.equipo.id === id)) a.termino = ahora();
      console.log(`[monitoreo] regla ${b.tipo} ${id == null ? 'para todos' : 'del equipo ' + id}: ${JSON.stringify(base[b.tipo])}`);
      return json(res, 200, { reglas: reglas(id) }), true;
    }
    if (ruta === '/api/monitoreo/smart' && m === 'GET') {
      return json(res, 200, { revisado: ahora() - 1800, cada_horas: 6, ciclos_dia_aviso: 1000, discos: [
        { disco: '/dev/sda', modelo: 'Samsung SSD 870 EVO 250GB', serie: 'S6PNNM0T', bien: true, temperatura: 34, horas: 12011, reasignados: 0, pendientes: 0, irrecuperables: 0, ciclos_cabezal: null, ciclos_dia: null, desgaste_pct: 7, problemas: [] },
        { disco: '/dev/sdb', modelo: 'WDC WD10EZEX', serie: 'WD-WX11A', bien: true, temperatura: 41, horas: 30420, reasignados: 0, pendientes: 0, irrecuperables: 0, ciclos_cabezal: 57211, ciclos_dia: 1450, desgaste_pct: null, problemas: ['El cabezal aparcó 1450 veces hoy (aviso desde 1000)'] },
        { disco: '/dev/sdc', modelo: 'ST4000VN008', serie: 'ZDH4XYZ', bien: false, temperatura: 46, horas: 41870, reasignados: 24, pendientes: 3, irrecuperables: 1, ciclos_cabezal: 2210, ciclos_dia: 4, desgaste_pct: null, problemas: ['El disco dice que va a fallar', '24 sectores reasignados, 3 pendientes y 1 irrecuperable'] },
      ] }), true;
    }
    if (ruta === '/api/monitoreo/ups' && m === 'GET') return json(res, 200, vistaUps()), true;
    if (ruta === '/api/monitoreo/ups' && m === 'PUT') {
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      const fuentes = Array.isArray(b.fuentes) ? b.fuentes.map(String) : ups.fuentes;
      if (fuentes.some((f) => !/^[A-Za-z0-9_.-]+@[A-Za-z0-9_.:-]+$/.test(f))) return error(res, 400, 'Cada UPS va como nombre@equipo (por ejemplo ups@192.168.0.50)'), true;
      const a = { ...ups.apagar, ...(b.apagar || {}) };
      if (!(a.bateria >= 5 && a.bateria <= 95)) return error(res, 400, 'La batería va de 5 a 95 %'), true;
      if (!(Number.isInteger(a.minutos) && a.minutos >= 0 && a.minutos <= 240)) return error(res, 400, 'Los minutos van de 0 a 240'), true;
      if ((a.equipos || []).some((id) => !lista.some((x) => x.id === id && !x.local))) return error(res, 400, 'Uno de los equipos no existe'), true;
      if (a.activo && !(a.equipos || []).length && !a.este_servidor) return error(res, 400, 'Elige al menos un equipo para apagar'), true;
      ups.fuentes = fuentes; ups.apagar = a;
      console.log(`[monitoreo] UPS: ${JSON.stringify(ups)}`);
      return json(res, 200, vistaUps()), true;
    }
    if (ruta === '/api/monitoreo/ups/buscar' && m === 'POST') {
      await espera(500);
      if (b.equipo == null) return json(res, 200, { equipo: null, ups: ['ups@localhost'] }), true;
      const e = equipoDe(b.equipo);
      if (!e) return error(res, 404, 'Ese equipo no existe'), true;
      if (e.nombre !== 'nas-casa') return error(res, 502, `${e.nombre} no tiene NUT (no responde en el puerto 3493)`), true;
      return json(res, 200, { equipo: e.id, ups: [`ups@${e.host}`] }), true;
    }
    if (ruta === '/api/equipos/energia/historial' && m === 'GET') {
      let l = energia;
      if (q.get('equipo') != null && q.get('equipo') !== '') l = l.filter((x) => x.equipo.id === Number(q.get('equipo')));
      return json(res, 200, { historial: l.slice(0, Number(q.get('limite')) || 50) }), true;
    }
    if (ruta === '/api/equipos/agente/instalar' && m === 'POST') {
      // Instalar por SSH: la contraseña «buena» entra; tarda un poco, como el de verdad.
      if (!b.host || !b.usuario) return error(res, 400, 'Revisa la dirección y el usuario'), true;
      await espera(600);
      if (b.contrasena !== 'buena') return error(res, 502, 'Usuario o contraseña incorrectos'), true;
      const ay = b.equipo != null && lista.find((x) => x.id === Number(b.equipo));
      if (b.equipo != null) {
        if (!ay || ay.via !== 'ssh') return error(res, 400, 'Solo para equipos vinculados por SSH'), true;
        ay.ayudante = true;
        return json(res, 200, { ok: true, id: ay.id, nombre: ay.nombre }), true;
      }
      const id = Math.max(0, ...lista.map((x) => x.id)) + 1, nombre = String(b.nombre || '').trim() || String(b.host);
      lista.push({ id, nombre, host: String(b.host), puerto: 22, usuario: 'root', local: false, via: 'agente', version: '0.9.0', mac: null, huella: null, creado: ahora() });
      return json(res, 200, { ok: true, id, nombre }), true;
    }
    if (ruta === '/api/equipos/agente/codigo' && m === 'POST') {
      const codigo = Array.from({ length: 8 }, () => 'ABCDEFGHJKLMNPQRSTUVWXYZ'[Math.floor(Math.random() * 24)]).join('');
      const nombre = String(b.nombre || '').trim() || 'equipo-nuevo';
      codigos.set(codigo, nombre);
      setTimeout(() => {
        if (!codigos.has(codigo)) return;
        codigos.delete(codigo);
        const id = Math.max(0, ...lista.map((x) => x.id)) + 1;
        lista.push({ id, nombre, host: '192.168.0.' + (60 + id), puerto: 22, usuario: 'root', local: false, via: 'agente', version: '0.9.0', mac: null, huella: null, creado: ahora() });
        console.log(`[monitoreo] el agente de «${nombre}» se vinculó (código ${codigo})`);
      }, 4000);
      return json(res, 200, { codigo, caduca_en: 900, arquitectura: 'x86_64', orden: `curl -fsSL http://192.168.0.243:8080/api/equipo-agente/instalar.sh | sudo sh -s -- ${codigo}` }), true;
    }
    mm = ruta.match(/^\/api\/equipos\/(\d+)\/(energia|mac|docker|agente|vigilante|arreglar|ayudante)(?:\/([^/]+)(?:\/([^/]+))?)?$/);
    if (!mm) return error(res, 404, 'No existe'), true;
    const id = Number(mm[1]), e = equipoDe(id), que = mm[2];
    if (!e) return error(res, 404, 'Ese equipo no existe'), true;
    const agente = e.via === 'agente';
    if (que === 'energia' && m === 'POST') {
      const acc = b.accion;
      if (!['encender', 'reiniciar', 'apagar'].includes(acc)) return error(res, 400, 'Acción no válida'), true;
      if (acc === 'encender') {
        if (id === 0) return error(res, 400, 'Este servidor ya está encendido'), true;
        if (!e.mac) return error(res, 409, 'Aún no se sabe la MAC de este equipo: escríbela o espera a que responda una vez'), true;
        anotarEnergia(e, 'encender', yo.usuario, true);
        return json(res, 200, { ok: true, mensaje: `Paquete de encendido enviado a ${e.mac}. Si tiene Wake-on-LAN, arrancará en un minuto.` }), true;
      }
      if (b.confirmar !== e.nombre) return error(res, 428, `Escribe «${e.nombre}» para confirmar`), true;
      await espera(400);
      if (e.nombre === 'nas-casa' && !e.arrEnergia) {
        anotarEnergia(e, acc, yo.usuario, false, 'Falta la línea de sudoers');
        return error(res, 502, `El usuario ${e.usuario} no puede ${acc} sin contraseña (sudo: a password is required). Crewdeck puede darle ese permiso con «Arreglar».`), true;
      }
      anotarEnergia(e, acc, yo.usuario, true);
      return json(res, 200, { ok: true, mensaje: acc === 'reiniciar' ? `${e.nombre} se está reiniciando.` : `${e.nombre} se está apagando.` }), true;
    }
    if (que === 'arreglar' && m === 'POST') {
      // «Arreglar»: la contraseña de sudo del equipo de mentira es «buena».
      if (!['energia', 'docker'].includes(b.que)) return error(res, 404, 'No hay ningún arreglo con ese nombre'), true;
      if (!b.contrasena) return error(res, 428, `Escribe la contraseña de «${e.usuario}» en ese equipo`), true;
      if (b.contrasena !== 'buena') return error(res, 403, `Esa no es la contraseña de «${e.usuario}» en ese equipo`), true;
      e[b.que === 'energia' ? 'arrEnergia' : 'arrDocker'] = true;
      return json(res, 200, { ok: true }), true;
    }
    if (que === 'mac' && m === 'PUT') {
      const mac = String(b.mac || '').trim().toLowerCase();
      if (mac && !MAC.test(mac)) return error(res, 400, 'La MAC va como aa:bb:cc:dd:ee:ff'), true;
      if (id === 0) return error(res, 400, 'Este servidor no necesita MAC'), true;
      e.mac = mac || null;
      return json(res, 200, { id, mac: e.mac }), true;
    }
    if (que === 'docker' && !mm[3] && m === 'GET') {
      if (id === 0) return error(res, 400, 'Este servidor tiene su propia página Docker'), true;
      if (MED.get(id) && MED.get(id).caido) return error(res, 502, 'No se pudo llegar al equipo (tiempo agotado)'), true;
      if (e.sinDocker) return error(res, 502, 'Ese equipo no tiene Docker'), true;
      if (e.nombre === 'nas-casa' && !e.arrDocker) return error(res, 502, `El usuario ${e.usuario} no puede usar Docker en ese equipo. Crewdeck puede añadirlo al grupo docker con «Arreglar».`), true;
      const cs = contDe(id);
      return json(res, 200, { equipo: id, encendidos: cs.filter((c) => c.estado === 'running').length, contenedores: [...cs].sort((a, c) => (c.estado === 'running') - (a.estado === 'running')) }), true;
    }
    // «Instalar Docker» (§5.35).
    if (que === 'docker' && mm[3] === 'estado' && !mm[4] && m === 'GET') {
      await espera(300);
      if (agente) return json(res, 200, { via: 'agente', docker: e.sinDocker ? 'no' : 'si', compatible: true, oficial: true, ayudante: true }), true;
      return json(res, 200, { via: 'ssh', docker: e.sinDocker ? 'no' : 'si', version: e.sinDocker ? null : '27.5.1', distro: 'ubuntu', compatible: true, oficial: true, sudo_sin_clave: false, ayudante: !!e.ayudante }), true;
    }
    if (que === 'docker' && mm[3] === 'instalar' && !mm[4] && m === 'POST') {
      if (!['distro', 'oficial'].includes(b.variante)) return error(res, 400, 'La variante es «distro» u «oficial»'), true;
      await espera(900);
      if (!agente && !e.ayudante) {
        if (!b.contrasena) return error(res, 428, `Escribe la contraseña de «${e.usuario}» en ese equipo`), true;
        if (b.contrasena === 'sinsudo') return res.writeHead(403, { 'Content-Type': 'application/json' }), res.end(JSON.stringify({ error: `«${e.usuario}» no puede usar sudo en ese equipo`, sin_sudo: true })), true;
        if (b.contrasena !== 'buena') return error(res, 403, `Esa no es la contraseña de «${e.usuario}» en ese equipo`), true;
      }
      e.sinDocker = false;
      anotarEnergia(e, `instalar Docker (${b.variante})`, yo.usuario, true);
      return json(res, 200, { ok: true, version: b.variante === 'oficial' ? '29.1.3' : '27.5.1' }), true;
    }
    if (que === 'ayudante' && m === 'POST') {
      if (e.via !== 'ssh') return error(res, 400, 'Solo para equipos vinculados por SSH'), true;
      const codigo = Array.from({ length: 8 }, () => 'ABCDEFGHJKLMNPQRSTUVWXYZ'[Math.floor(Math.random() * 24)]).join('');
      setTimeout(() => { e.ayudante = true; }, 4000);
      return json(res, 200, { codigo, caduca_en: 900, orden: `curl -fsSL http://192.168.0.243:8080/api/equipo-agente/instalar.sh | sudo sh -s -- ${codigo}` }), true;
    }
    if (que === 'docker' && mm[3] && mm[4] && m === 'POST') {
      const c = contDe(id).find((x) => x.nombre === decodeURIComponent(mm[3]) || x.id === mm[3]), acc = mm[4];
      if (!c || !['arrancar', 'reiniciar', 'detener'].includes(acc)) return error(res, 400, 'Nombre o acción no válidos'), true;
      await espera(500);
      if (acc === 'detener') Object.assign(c, { estado: 'exited', texto: 'Exited (0) Less than a second ago', salud: null });
      else Object.assign(c, { estado: 'running', texto: 'Up Less than a second', salud: c.salud ? 'empezando' : null });
      anotarEnergia(e, `docker ${acc} ${c.nombre}`, yo.usuario, true);
      return json(res, 200, { ok: true }), true;
    }
    if (que === 'agente' && m === 'GET') {
      if (!agente) return error(res, 404, 'Este equipo no usa el agente de equipo'), true;
      return json(res, 200, { id, responde: true, ultimo: ahora() - 12, version: e.version, vigilante: e.vigilante || { minutos: 0, listo: false } }), true;
    }
    if (que === 'vigilante' && m === 'PUT') {
      if (!agente) return error(res, 404, 'Este equipo no usa el agente de equipo'), true;
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      const mi = b.minutos;
      if (!(Number.isInteger(mi) && (mi === 0 || (mi >= 2 && mi <= 60)))) return error(res, 400, 'Los minutos van de 2 a 60 (0 = no vigilar)'), true;
      if (opcion('sin-telegram')) return error(res, 409, 'Falta Telegram: configura el bot y vincula a un administrador en Ajustes > Telegram'), true;
      e.vigilante = { minutos: mi, listo: false };
      if (mi) setTimeout(() => { if (e.vigilante && e.vigilante.minutos === mi) e.vigilante.listo = true; }, 3000);
      return json(res, 200, { id, responde: true, ultimo: ahora() - 5, version: e.version, vigilante: e.vigilante }), true;
    }
    return error(res, 405, 'Método no permitido'), true;
  }
  return { apiMonitoreo, medidas: (id, m) => MED.set(id, m), equipoDe };
};
