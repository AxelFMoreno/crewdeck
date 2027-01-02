'use strict';
/*
  Aprobaciones, permisos e historial SSH falsos para la API de pruebas (contratos de E1 y E3 en PLAN-FASE3.md).
  - GET /api/aprobaciones[?pendientes=true], POST /api/aprobaciones/{id} {decision, comentario?, confirmar?}
  - GET/PUT /api/equipos/{id}/permisos, GET /api/equipos/historial?equipo&agente&limite&antes
  El agente eco entiende «!ssh <equipo> | <motivo> | <cmd> | <cmd>…» (como en el núcleo): según su permiso
  lo ejecuta (salida inventada), publica la tarjeta de aprobación en la sala y espera, o lo rechaza.
  Lo peligroso (reboot, rm -rf, mkfs…) siempre pide aprobación y, para aprobar, el nombre del equipo.
  --espera-aprobacion <seg> cambia los 10 min que espera el agente (para probar «caducada»).
  Un comando que contenga «falla» termina con código 1.
  Con --listo: Eco 1 tiene «pedir» en nas-casa y hay unas líneas de historial (60 más con --historial-largo).
*/
module.exports = function crearAprobaciones({ json, error, opcion, valor, agentes, equipos, publicar, emitir }) {
  const ahora = () => Math.floor(Date.now() / 1000);
  const NIVELES = ['prohibido', 'pedir', 'permitido'], ACCIONES = ['ssh'];
  const permisos = new Map();          // `${agente}:${equipo}` → nivel
  const ventanas = new Map();          // `${agente}:${equipo}` → {hasta, por}
  const lista = [];                    // aprobaciones
  const esperas = new Map();           // id → resolver
  const historial = [];
  let sig = 1, hsig = 1;
  const ESPERA = Number(valor('espera-aprobacion', 600)) * 1000;

  const PELIGROS = [
    [/(^|[\s;&|(])(sudo\s+)?(shutdown|poweroff|halt)\b|systemctl\s+poweroff|\binit\s+0\b/, 'apaga el equipo'],
    [/(^|[\s;&|(])(sudo\s+)?reboot\b|systemctl\s+reboot|\binit\s+6\b/, 'reinicia el equipo'],
    [/\brm\s+(-\w*r\w*f|-\w*f\w*r|-r\s+-f|-f\s+-r)/, 'borra carpetas sin preguntar (rm -rf)'],
    [/docker\s+(volume\s+(rm|prune)|system\s+prune)|--volumes|compose\s+down\s+.*-v\b/, 'borra volúmenes o datos de Docker'],
    [/\b(mkfs\S*|wipefs|fdisk|parted|sgdisk)\b/, 'formatea o particiona un disco'],
    [/\bdd\b.*\bof=\/dev\/|>\s*\/dev\/sd/, 'escribe directamente en un disco'],
  ];
  // Como tipos_orden.rs, en pequeño: lo justo para la prueba de pantalla.
  const tipoDe = (c) => (/^(sudo\s+)?(reboot|shutdown|poweroff)\b/.test(c) ? 'energia' : /^(sudo\s+)?(systemctl|service|docker)\s+(start|stop|restart)/.test(c) ? 'servicios'
    : /^(sudo\s+)?(rm|cp|mv|mkdir)\b/.test(c) ? 'archivos' : /^(uptime|ls|cat|df|ps|free)\b/.test(c) ? 'consultar' : 'otro');
  const tiposDe = (cmds) => [...new Set(cmds.map(tipoDe))].sort();
  const peligrosDe = (cmds) => [...new Set(cmds.flatMap((c) => PELIGROS.filter(([r]) => r.test(c)).map(([, t]) => t)))].sort();
  const nivel = (ag, eq) => permisos.get(ag + ':' + eq) || 'prohibido';
  const ventana = (ag, eq) => { const v = ventanas.get(ag + ':' + eq); if (v && v.hasta > Date.now()) return v.por; ventanas.delete(ag + ':' + eq); return null; };
  const avisar = (a) => { if (a.sala) emitir(a.sala, 'aprobacion', { ...a, comandos: [...a.comandos], peligros: [...a.peligros] }); };
  const deMensaje = (mid) => { const a = lista.find((x) => x.mensaje === mid); return a ? { ...a, comandos: [...a.comandos], peligros: [...a.peligros] } : null; };

  function salidaDe(c, eq) {
    if (/falla/.test(c)) return [1, `sh: ${c.split(/\s+/)[0]}: falló a propósito`];
    if (/^uptime\b/.test(c)) return [0, ' 14:02:11 up 12 days,  3:41,  1 user,  load average: 0.21, 0.18, 0.12'];
    if (/^docker\s+ps\b/.test(c)) return [0, 'NAMES     STATUS\nmooi      Up 3 days\njellyfin  Up 12 days'];
    if (/^df\b/.test(c)) return [0, 'Filesystem      Size  Used Avail Use% Mounted on\n/dev/sda1       916G  412G  458G  48% /'];
    return [0, `(${eq.nombre}) ${c}: hecho`];
  }
  function registrar(r, como, por, aprobacion, resultados, codigo, ms) {
    historial.push({ id: hsig++, momento: ahora(), agente: { id: r.agente.id, nombre: r.agente.nombre }, equipo: { id: r.equipo.id, nombre: r.equipo.nombre },
      motivo: r.motivo, comandos: [...r.comandos], como, aprobado_por: por || null, aprobacion: aprobacion || null, resultados: resultados || null, codigo: codigo ?? null, duracion_ms: ms ?? null });
  }
  async function ejecutar(r, como, aprobacion, por) {
    const t0 = Date.now(), resultados = [];
    let ultimo = 0;
    for (const c of r.comandos) {
      await new Promise((ok) => setTimeout(ok, 300));
      const [codigo, salida] = salidaDe(c, r.equipo);
      resultados.push({ comando: c, codigo, salida });
      ultimo = codigo;
      if (codigo !== 0) break;
    }
    registrar(r, como, por, aprobacion, resultados, ultimo, Date.now() - t0);
    if (aprobacion) { const a = lista.find((x) => x.id === aprobacion); a.codigo = ultimo; avisar(a); }
    return { estado: 'hecho', codigo: ultimo, resultados };
  }

  // Lo que hace el eco con «!ssh …» dentro de un turno en la sala s. Devuelve el texto de su respuesta.
  async function pedirSsh(agente, s, resto) {
    const p = resto.split('|').map((x) => x.trim());
    const motivo = p[1] || '', comandos = p.slice(2).filter(Boolean);
    const responde = (o) => 'Respuesta de Crewdeck: ' + JSON.stringify(o);
    if (!motivo || motivo.length > 300) return responde({ error: 'Explica el motivo en una frase (hasta 300 caracteres)' });
    if (!comandos.length || comandos.length > 20) return responde({ error: 'Entre 1 y 20 comandos, de hasta 4000 caracteres cada uno' });
    const eq = equipos().find((x) => x.nombre.toLowerCase() === p[0].toLowerCase());
    if (!eq) return responde({ error: `No hay ningún equipo «${p[0]}». Mira cuáles hay con: crewdeck-ssh --equipos` });
    const r = { agente: { id: agente.id, nombre: agente.nombre }, equipo: { id: eq.id, nombre: eq.nombre }, motivo, comandos };
    let n = nivel(agente.id, eq.id);
    const riesgos = peligrosDe(comandos);
    if (riesgos.length && n !== 'prohibido') n = 'pedir';
    else { const por = ventana(agente.id, eq.id); if (por) return responde(await ejecutar(r, 'ventana', null, por)); }
    if (n === 'permitido') return responde(await ejecutar(r, 'permitido'));
    if (n !== 'pedir') {
      registrar(r, 'prohibido');
      return responde({ estado: 'prohibido', error: `No tienes permiso para comandos SSH en ${eq.nombre}. Si lo necesitas, pídeselo al usuario en el chat.` });
    }
    const a = { id: sig++, agente: r.agente, equipo: r.equipo, sala: s.id, mensaje: null, motivo, comandos, estado: 'pendiente', comentario: null,
      decidido_por: null, decidido_en: null, codigo: null, creada: ahora(), peligros: riesgos, quince: !riesgos.length, tipos: tiposDe(comandos), quince_tipos: riesgos.length ? [] : tiposDe(comandos) };
    lista.push(a);
    const aviso = riesgos.length ? ` (peligroso: ${riesgos.join(', ')})` : '';
    const m = publicar(s, { de: { tipo: 'agente', id: agente.id, nombre: agente.nombre }, texto: `${agente.nombre} solicita comandos SSH en ${eq.nombre}: ${motivo}${aviso}`, tipo: 'aprobacion', alCrear: (x) => { a.mensaje = x.id; } });
    a.mensaje = m.id;
    avisar(a);
    const d = await new Promise((ok) => { esperas.set(a.id, ok); setTimeout(() => ok(null), ESPERA); });
    esperas.delete(a.id);
    if (d && d.aprobar) return responde(await ejecutar(r, 'aprobada', a.id, d.por));
    if (d) { registrar(r, 'rechazada', d.por, a.id); return responde({ estado: 'rechazado', comentario: d.comentario }); }
    if (a.estado === 'pendiente') { a.estado = 'caducada'; a.decidido_en = ahora(); avisar(a); }
    registrar(r, 'caducada', null, a.id);
    return responde({ estado: 'caducado' });
  }

  if (opcion('listo')) {
    permisos.set('1:1', 'pedir');
    const ag = { id: 1, nombre: 'Eco 1' }, eq = { id: 1, nombre: 'nas-casa' }, t = ahora();
    const h = (dt, motivo, comandos, como, por, res, codigo) => historial.push({ id: hsig++, momento: t - dt, agente: ag, equipo: eq, motivo, comandos, como,
      aprobado_por: por, aprobacion: null, resultados: res, codigo, duracion_ms: res ? 820 : null });
    if (opcion('historial-largo')) for (let i = 60; i >= 1; i--) h((3 + i) * 86400, `Revisión diaria ${i}`, ['uptime'], 'permitido', null, [{ comando: 'uptime', codigo: 0, salida: ' up ' + i + ' days' }], 0);
    h(3 * 86400, 'Ver cuánto lleva encendido', ['uptime'], 'aprobada', 'admin', [{ comando: 'uptime', codigo: 0, salida: ' 09:12:40 up 9 days,  1:02,  0 users,  load average: 0.05, 0.10, 0.09' }], 0);
    h(2 * 86400, 'Reiniciar Mooi, no responde', ['docker restart mooi'], 'rechazada', 'admin', null, null);
    h(5 * 3600, 'Revisar el espacio libre', ['df -h /', 'du -sh /srv/falla'], 'aprobada', 'admin',
      [{ comando: 'df -h /', codigo: 0, salida: 'Filesystem      Size  Used Avail Use% Mounted on\n/dev/sda1       916G  412G  458G  48% /' },
       { comando: 'du -sh /srv/falla', codigo: 1, salida: 'du: cannot access /srv/falla: No such file or directory' }], 1);
    // --solicitudes: aprobaciones ya decididas (una ejecutada con su resultado, una rechazada con comentario) y una pendiente.
    if (opcion('solicitudes')) {
      const ap = (dt, motivo, comandos, estado, extra = {}) => { const x = { id: sig++, agente: ag, equipo: eq, sala: 1, mensaje: null, motivo, comandos, estado, comentario: null, decidido_por: estado === 'pendiente' ? null : 'admin',
        decidido_en: estado === 'pendiente' ? null : t - dt + 30, codigo: null, creada: t - dt, peligros: peligrosDe(comandos), pide_pin: false, clase: 'ssh', guiones: [], origen: null, tipos: tiposDe(comandos), quince: false, quince_tipos: [], quince_carpetas: [], ...extra }; lista.push(x); return x; };
      const e1 = ap(7200, 'Instalar la versión nueva de Crewdeck', ['sudo systemctl restart crewdeck'], 'aprobada', { codigo: 0 });
      historial.push({ id: hsig++, momento: t - 7170, agente: ag, equipo: eq, motivo: e1.motivo, comandos: e1.comandos, como: 'aprobada', aprobado_por: 'admin', aprobacion: e1.id,
        resultados: [{ comando: 'sudo systemctl restart crewdeck', codigo: 0, salida: '' }], codigo: 0, duracion_ms: 2400 });
      ap(3600, 'Borrar respaldos antiguos', ['rm -rf /srv/respaldos/2026-11'], 'rechazada', { comentario: 'Primero haz inventario y me lo enseñas.' });
      ap(120, 'Reiniciar Jellyfin: dejó de transcodificar', ['docker restart jellyfin'], 'pendiente');
    }
  }

  async function apiAprobaciones(req, res, ruta, m, cuerpo, yo) {
    const enEquipos = /^\/api\/equipos\/(\d+\/permisos|historial)$/.test(ruta);
    if (ruta !== '/api/aprobaciones' && !ruta.startsWith('/api/aprobaciones/') && !enEquipos) return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
    const q = new URL(req.url, 'http://x').searchParams;
    if (ruta === '/api/aprobaciones') {
      if (m !== 'GET') return error(res, 405, 'Método no permitido'), true;
      const v = (q.get('pendientes') === 'true' ? lista.filter((a) => a.estado === 'pendiente') : lista).slice().reverse().slice(0, 200);
      return json(res, 200, { aprobaciones: v }), true;
    }
    let mr = ruta.match(/^\/api\/aprobaciones\/(\d+)$/);
    if (mr) {
      if (m !== 'POST') return error(res, 405, 'Método no permitido'), true;
      const p = cuerpo || {};
      const dec = { aprobar: [true, false], aprobar_15: [true, true], rechazar: [false, false] }[p.decision];
      if (!dec) return error(res, 400, 'La decisión debe ser aprobar, aprobar_15 o rechazar'), true;
      const a = lista.find((x) => x.id === Number(mr[1]));
      if (!a) return error(res, 404, 'Esa petición no existe'), true;
      if (a.estado !== 'pendiente') return error(res, 409, 'Esa petición ya se respondió o caducó'), true;
      const [aprobar, quince] = dec;
      if (aprobar && a.peligros.length) {
        if (quince) return error(res, 400, 'Lo peligroso se aprueba de una en una (sin los 15 min)'), true;
        if (String(p.confirmar || '').trim().toLowerCase() !== a.equipo.nombre.toLowerCase())
          return error(res, 428, `Es peligroso: para aprobarlo, escribe el nombre del equipo (${a.equipo.nombre})`), true;
      }
      const ok = esperas.get(a.id);
      if (!ok) { a.estado = 'caducada'; a.decidido_en = ahora(); avisar(a); return error(res, 410, 'El agente ya no está esperando esta respuesta'), true; }
      const comentario = String(p.comentario || '').trim().slice(0, 500) || null;
      a.estado = !aprobar ? 'rechazada' : quince ? 'aprobada_15' : 'aprobada';
      a.comentario = comentario; a.decidido_por = yo.usuario; a.decidido_en = ahora();
      if (quince) ventanas.set(a.agente.id + ':' + a.equipo.id, { hasta: Date.now() + 15 * 60000, por: yo.usuario, tipos: a.quince_tipos });
      avisar(a);
      ok({ aprobar, comentario, por: yo.usuario });
      return json(res, 200, a), true;
    }
    if (ruta === '/api/equipos/historial') {
      if (m !== 'GET') return error(res, 405, 'Método no permitido'), true;
      const eq = q.get('equipo') ? Number(q.get('equipo')) : null, ag = q.get('agente') ? Number(q.get('agente')) : null, antes = q.get('antes') ? Number(q.get('antes')) : null;
      const limite = Math.min(500, Math.max(1, Number(q.get('limite')) || 100));
      const v = historial.filter((h) => (eq == null || h.equipo.id === eq) && (ag == null || h.agente.id === ag) && (antes == null || h.id < antes)).reverse().slice(0, limite);
      return json(res, 200, { historial: v }), true;
    }
    mr = ruta.match(/^\/api\/equipos\/(\d+)\/permisos$/);
    const eqId = Number(mr[1]);
    if (!equipos().some((x) => x.id === eqId)) return error(res, 404, 'Ese equipo no existe'), true;
    if (m === 'GET') {
      return json(res, 200, { agentes: agentes().slice().sort((a, b) => a.id - b.id).map((a) => ({ id: a.id, nombre: a.nombre, ssh: nivel(a.id, eqId), ventana: !!ventana(a.id, eqId), ventana_tipos: ventana(a.id, eqId) ? ventanas.get(a.id + ':' + eqId).tipos || [] : [] })),
        niveles: NIVELES, acciones: ACCIONES }), true;
    }
    if (m === 'PUT') {
      const p = cuerpo || {}, accion = p.accion || 'ssh';
      if (!ACCIONES.includes(accion) || !NIVELES.includes(p.nivel)) return error(res, 400, 'Acción o nivel no válidos (niveles: prohibido, pedir, permitido)'), true;
      if (!agentes().some((a) => a.id === Number(p.agente))) return error(res, 404, 'Ese agente no existe'), true;
      permisos.set(Number(p.agente) + ':' + eqId, p.nivel);
      if (p.nivel !== 'permitido') ventanas.delete(Number(p.agente) + ':' + eqId);
      return json(res, 200, { agente: Number(p.agente), equipo: eqId, accion, nivel: p.nivel }), true;
    }
    return error(res, 405, 'Método no permitido'), true;
  }
  return { apiAprobaciones, pedirSsh, deMensaje, buscar: (id) => lista.find((a) => a.id === id) };
};
