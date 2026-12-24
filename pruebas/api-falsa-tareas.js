/* API falsa del encargo 51: tareas programadas (/api/tareas…). Mismas reglas y textos que nucleo/src/tareas.rs.
   Opciones: --tareas   dos de ejemplo: «Limpiar la caché» (contenedor «web» de este servidor, cada día a las 03:00, última bien)
                        y «Revisar respaldos» (mensaje a agentes en la primera sala, los lunes a las 09:00, última fallida).
   Una orden con «false» termina mal; con «sleep» tarda 1,5 s. La contraseña de quien guarda es la de su cuenta (prueba1234). */
'use strict';
module.exports = ({ json, error, opcion, equipos, salas }) => {
  const ahora = () => Math.floor(Date.now() / 1000);
  const T = { lista: [], sig: 1, hist: [], sigH: 1, corriendo: new Set() };
  const nom = (l, id) => { const x = l.find((y) => y.id === id); return { id, nombre: x ? x.nombre : null }; };
  // Cron de 5 campos: lo justo para validar y dar las próximas veces (hora local de esta máquina).
  function campo(t, lo, hi) {
    const s = new Set();
    for (const parte of t.split(',')) {
      const m = /^(\*|\d{1,2}(?:-\d{1,2})?)(?:\/(\d{1,2}))?$/.exec(parte);
      if (!m) return null;
      const paso = m[2] ? +m[2] : 1;
      let [a, b] = m[1] === '*' ? [lo, hi] : m[1].split('-').map(Number);
      if (b === undefined) b = m[2] ? hi : a;
      if (!paso || a < lo || b > hi || a > b) return null;
      for (let x = a; x <= b; x += paso) s.add(x);
    }
    return s;
  }
  function leer(cron) {
    const p = String(cron || '').trim().split(/\s+/);
    if (p.length !== 5) return 'El horario lleva 5 campos: minuto, hora, día del mes, mes y día de la semana (por ejemplo «0 3 * * 1»)';
    const nombres = ['minuto', 'hora', 'día del mes', 'mes', 'día de la semana'], rangos = [[0, 59], [0, 23], [1, 31], [1, 12], [0, 7]];
    const c = p.map((x, i) => campo(x, ...rangos[i]));
    const malo = c.findIndex((x) => !x);
    if (malo >= 0) return `El campo «${nombres[malo]}» no es válido: «${p[malo]}»`;
    if (c[4].has(7)) { c[4].delete(7); c[4].add(0); }
    if (c[0].size > 12) return 'Como mucho 12 veces por hora (cada 5 minutos)';
    return { c, diaTodo: p[2].startsWith('*'), semTodo: p[4].startsWith('*'), p };
  }
  function proximas(r, n) {
    const v = [];
    const d = new Date(); d.setSeconds(0, 0); d.setMinutes(d.getMinutes() + 1);
    for (let i = 0; i < 60 * 24 * 1500 && v.length < n; i++) {
      const [mi, h, dm, me, ds] = r.c, dd = dm.has(d.getDate()), ww = ds.has(d.getDay());
      const dia = me.has(d.getMonth() + 1) && (!r.diaTodo && !r.semTodo ? dd || ww : dd && ww);
      if (!dia) { d.setHours(24, 0, 0, 0); continue; }
      if (!h.has(d.getHours())) { d.setHours(d.getHours() + 1, 0, 0, 0); continue; }
      if (mi.has(d.getMinutes())) v.push(Math.floor(d.getTime() / 1000));
      d.setMinutes(d.getMinutes() + 1);
    }
    return v;
  }
  function cuando(cron) {
    const p = cron.split(' '), n = (x) => /^\d+$/.test(x), hm = `${String(+p[1]).padStart(2, '0')}:${String(+p[0]).padStart(2, '0')}`;
    const N = ['domingos', 'lunes', 'martes', 'miércoles', 'jueves', 'viernes', 'sábados'];
    if (p[2] === '*' && p[3] === '*' && p[4] === '*') {
      if (/^\*\/\d+$/.test(p[0]) && p[1] === '*') return `Cada ${+p[0].slice(2)} minutos`;
      if (n(p[0]) && p[1] === '*') return +p[0] === 0 ? 'Cada hora en punto' : `Cada hora, en el minuto ${+p[0]}`;
      if (n(p[0]) && n(p[1])) return `Cada día a las ${hm}`;
    }
    if (n(p[0]) && n(p[1]) && p[3] === '*') {
      if (p[2] === '*' && p[4] !== '*') {
        const s = [...campo(p[4], 0, 7)].map((x) => x % 7), k = [1, 2, 3, 4, 5, 6, 0].filter((x) => s.includes(x)), clave = k.join(',');
        const t = clave === '1,2,3,4,5' ? 'De lunes a viernes' : clave === '6,0' ? 'Los fines de semana' : k.length === 7 ? 'Todos los días'
          : `Los ${k.length > 1 ? k.slice(0, -1).map((x) => N[x]).join(', ') + ' y ' + N[k[k.length - 1]] : N[k[0]]}`;
        return `${t} a las ${hm}`;
      }
      if (n(p[2]) && p[4] === '*') return `El día ${+p[2]} de cada mes a las ${hm}`;
    }
    return `Con el horario «${cron}»`;
  }
  const vista = (t) => {
    const r = leer(t.cron), u = T.hist.filter((x) => x.tarea === t.id && x.estado !== 'saltada').sort((a, b) => b.id - a.id)[0];
    const sala = t.sala != null ? salas().find((s) => s.id === t.sala) : null;
    return {
      ...t, cuando: typeof r === 'string' ? t.cron : cuando(t.cron), proximas: t.activa && typeof r !== 'string' ? proximas(r, 3) : [],
      equipo: t.equipo != null ? nom(equipos(), t.equipo) : null, sala: t.sala != null ? { id: t.sala, nombre: sala ? sala.nombre : null } : null,
      agentes: t.agentes.map((a) => ({ id: a, nombre: ((sala && sala.agentes.find((x) => x.id === a)) || {}).nombre || null })),
      en_curso: T.corriendo.has(t.id), ultima: u ? { id: u.id, estado: u.estado, inicio: u.inicio, fin: u.fin, codigo: u.codigo } : null,
    };
  };
  function validar(p) {
    const n = String(p.nombre || '').trim();
    if (!n || n.length > 60) return 'El nombre va de 1 a 60 caracteres';
    const r = leer(p.cron);
    if (typeof r === 'string') return r;
    if (!proximas(r, 1).length) return 'Ese horario no toca nunca (¿un 31 de febrero?)';
    if (!(p.limite_min >= 1 && p.limite_min <= 120)) return 'El límite de tiempo va de 1 a 120 minutos';
    const orden = () => (!String(p.orden || '').trim() || p.orden.length > 2000 ? 'Escribe la orden (hasta 2000 caracteres)' : '');
    const ssh = (id) => { const e = equipos().find((x) => x.id === id); return !e ? 'Ese equipo no existe' : e.via === 'agente' ? 'Ese equipo usa el agente de equipo y no admite órdenes: elige uno vinculado por SSH' : ''; };
    if (p.tipo === 'contenedor') {
      if (!/^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$/.test(String(p.contenedor || '').trim())) return 'Elige el contenedor';
      return (p.equipo != null && ssh(p.equipo)) || orden();
    }
    if (p.tipo === 'equipo') return p.equipo == null ? 'Elige el equipo' : ssh(p.equipo) || orden();
    if (p.tipo === 'agente') {
      if (p.sala == null) return 'Elige la sala';
      const s = salas().find((x) => x.id === p.sala);
      if (!s) return 'Esa sala no existe';
      if (!s.agentes.length) return 'Esa sala no tiene agentes';
      if ((p.agentes || []).some((a) => !s.agentes.some((x) => x.id === a))) return 'Ese agente no está en la sala';
      if (!String(p.mensaje || '').trim() || p.mensaje.length > 4000) return 'Escribe el mensaje (hasta 4000 caracteres)';
      return '';
    }
    return 'El tipo es «contenedor», «equipo» o «agente»';
  }
  const limpia = (p) => ({
    nombre: p.nombre.trim(), tipo: p.tipo, cron: p.cron.trim().split(/\s+/).join(' '), limite_min: p.limite_min ?? 10, avisar: p.avisar !== false, activa: p.activa !== false,
    equipo: p.tipo === 'agente' ? null : p.equipo ?? null, contenedor: p.tipo === 'contenedor' ? p.contenedor.trim() : null, orden: p.tipo === 'agente' ? null : p.orden.trim(),
    sala: p.tipo === 'agente' ? p.sala : null, agentes: p.tipo === 'agente' ? [...new Set(p.agentes || [])] : [], mensaje: p.tipo === 'agente' ? p.mensaje.trim() : null,
  });
  function lanzar(t, por) {
    if (T.corriendo.has(t.id)) return null;
    T.corriendo.add(t.id);
    const h = { id: T.sigH++, tarea: t.id, inicio: ahora(), fin: null, estado: 'en_curso', codigo: null, por, salida: '' };
    T.hist.push(h);
    const fallar = t.tipo !== 'agente' && /false/.test(t.orden), lento = t.tipo !== 'agente' && /sleep/.test(t.orden);
    setTimeout(() => {
      Object.assign(h, { fin: ahora(), estado: fallar ? 'fallo' : 'bien', codigo: fallar ? 1 : 0,
        salida: t.tipo === 'agente' ? 'Mensaje publicado en la sala, a nombre de admin.' : fallar ? 'sh: algo salió mal' : `ok\nhecho: ${t.orden}` });
      T.corriendo.delete(t.id);
    }, lento ? 1500 : 200);
    return h.id;
  }
  if (opcion('tareas')) {
    const t0 = ahora();
    T.lista.push({ id: T.sig++, nombre: 'Limpiar la caché', tipo: 'contenedor', cron: '0 3 * * *', equipo: null, contenedor: 'web', orden: 'rm -rf /tmp/cache/*', sala: null, agentes: [], mensaje: null, limite_min: 10, avisar: true, activa: true, creada: t0 - 5 * 86400, por: 'admin' });
    T.lista.push({ id: T.sig++, nombre: 'Revisar respaldos', tipo: 'agente', cron: '0 9 * * 1', equipo: null, contenedor: null, orden: null, sala: 1, agentes: [], mensaje: 'Revisa que los respaldos de anoche hayan salido bien.', limite_min: 10, avisar: true, activa: true, creada: t0 - 9 * 86400, por: 'admin' });
    T.hist.push({ id: T.sigH++, tarea: 1, inicio: t0 - 9 * 3600, fin: t0 - 9 * 3600 + 3, estado: 'bien', codigo: 0, por: 'horario', salida: 'ok' });
    T.hist.push({ id: T.sigH++, tarea: 2, inicio: t0 - 2 * 86400, fin: t0 - 2 * 86400, estado: 'fallo', codigo: -1, por: 'horario', salida: 'Quien creó la tarea ya no existe: edítala y guárdala para que los mensajes vayan a tu nombre' });
  }
  async function apiTareas(req, res, ruta, m, cuerpo, yo, verificar) {
    if (!ruta.startsWith('/api/tareas')) return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Esto solo lo puede hacer un administrador'), true;
    const rm = `${m} ${ruta}`, id = Number((/^\/api\/tareas\/(\d+)/.exec(ruta) || [])[1]);
    const t = T.lista.find((x) => x.id === id);
    const clave = (p, antes) => {
      const ordenes = p.tipo !== 'agente' && (!antes || antes.tipo !== p.tipo || antes.orden !== p.orden || antes.equipo !== p.equipo || antes.contenedor !== p.contenedor);
      if (!ordenes) return '';
      if (!cuerpo.contrasena) return [428, 'Escribe tu contraseña: esta tarea ejecuta órdenes por su cuenta'];
      if (!verificar(cuerpo.contrasena)) return [403, 'La contraseña actual no es correcta'];
      return '';
    };
    if (rm === 'GET /api/tareas') return json(res, 200, { tareas: [...T.lista].sort((a, b) => a.nombre.localeCompare(b.nombre)).map(vista), docker_local: true }), true;
    if (rm === 'POST /api/tareas/cron') {
      const r = leer(cuerpo.cron);
      if (typeof r === 'string') return error(res, 400, r), true;
      const v = proximas(r, 3);
      if (!v.length) return error(res, 400, 'Ese horario no toca nunca (¿un 31 de febrero?)'), true;
      const s = r.p.join(' ');
      return json(res, 200, { cron: s, cuando: cuando(s), proximas: v }), true;
    }
    if (rm === 'GET /api/tareas/historial') {
      const q = new URL(req.url, 'http://x').searchParams, f = Number(q.get('tarea')) || null, lim = Math.min(500, Number(q.get('limite')) || 50);
      return json(res, 200, { historial: T.hist.filter((x) => !f || x.tarea === f).sort((a, b) => b.id - a.id).slice(0, lim).map(({ salida, ...x }) => ({ ...x, nombre: (T.lista.find((y) => y.id === x.tarea) || {}).nombre || null })) }), true;
    }
    const mh = /^GET \/api\/tareas\/historial\/(\d+)$/.exec(rm);
    if (mh) {
      const h = T.hist.find((x) => x.id === +mh[1]);
      if (!h) return error(res, 404, 'Esa vez ya no está en el historial'), true;
      const tt = T.lista.find((y) => y.id === h.tarea);
      return json(res, 200, { ...h, nombre: tt ? tt.nombre : null, tipo: tt ? tt.tipo : null }), true;
    }
    if (rm === 'POST /api/tareas' || /^PUT \/api\/tareas\/\d+$/.test(rm)) {
      if (m === 'PUT' && !t) return error(res, 404, 'Esa tarea no existe'), true;
      const p = { limite_min: 10, ...cuerpo }, e = validar(p);
      if (e) return error(res, 400, e), true;
      const l = limpia(p), c = clave(l, t);
      if (c) return error(res, c[0], c[1]), true;
      if (T.lista.some((x) => x !== t && x.nombre.toLowerCase() === l.nombre.toLowerCase())) return error(res, 409, 'Ya hay una tarea con ese nombre'), true;
      if (t) { Object.assign(t, l, { por: yo.usuario }); return json(res, 200, vista(t)), true; }
      const n = { id: T.sig++, ...l, creada: ahora(), por: yo.usuario };
      T.lista.push(n);
      return json(res, 201, vista(n)), true;
    }
    if (/^DELETE \/api\/tareas\/\d+$/.test(rm)) {
      if (!t) return error(res, 404, 'Esa tarea no existe'), true;
      T.lista = T.lista.filter((x) => x !== t); T.hist = T.hist.filter((x) => x.tarea !== t.id);
      return json(res, 200, { ok: true }), true;
    }
    if (/^POST \/api\/tareas\/\d+\/activa$/.test(rm)) {
      if (!t) return error(res, 404, 'Esa tarea no existe'), true;
      t.activa = !!cuerpo.activa;
      return json(res, 200, vista(t)), true;
    }
    if (/^POST \/api\/tareas\/\d+\/ahora$/.test(rm)) {
      if (!t) return error(res, 404, 'Esa tarea no existe'), true;
      const h = lanzar(t, yo.usuario);
      if (h == null) return error(res, 409, 'Esa tarea ya está corriendo'), true;
      return json(res, 200, { historial: h }), true;
    }
    return error(res, 404, 'No existe'), true;
  }
  return { apiTareas, lista: () => T.lista };
};
