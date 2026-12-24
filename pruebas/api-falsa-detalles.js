/* API falsa del encargo 55b: horario de energía, NFS y SSH de root.
   - GET/PUT/DELETE /api/equipos/{id}/horario
   - GET/POST /api/nfs, DELETE /api/nfs/{id}  (NFS sin instalar hasta POST /api/instalar/nfs)
   - GET/PUT /api/sistema/ssh
   Opciones: --sin-rtc (este servidor no puede despertarse solo), --ssh-abierto (root entra con contraseña), --sin-ssh, --nfs (ya instalado). */
'use strict';

module.exports = ({ json, error, opcion, equipoDe }) => {
  const ahora = () => Math.floor(Date.now() / 1000);
  const H = new Map(), NFS = [], SSH = { instalado: !opcion('sin-ssh'), root: opcion('ssh-abierto') ? 'yes' : 'prohibit-password' };
  let sigNfs = 1;
  const instalado = (q) => !!(global.CREWDECK_INSTALADO || {})[q];

  // La próxima vez (segundos UTC) de «HH:MM» en esos días (0 = domingo), en la hora local de quien corre la prueba.
  function proxima(hora, dias) {
    if (!hora || !dias.length) return null;
    const [h, m] = hora.split(':').map(Number), d = new Date();
    for (let i = 0; i < 9; i++) {
      const x = new Date(d.getFullYear(), d.getMonth(), d.getDate() + i, h, m, 0);
      if (x > d && dias.includes(x.getDay())) return Math.floor(x / 1000);
    }
    return null;
  }
  function vista(id) {
    const e = equipoDe(id), h = H.get(id) || null, rtc = id === 0 && !opcion('sin-rtc'), mac = id !== 0 && !!(e && e.mac);
    return {
      horario: h && { ...h, proximo_apagar: h.activo ? proxima(h.apagar, h.dias_apagar) : null, proximo_encender: h.activo ? proxima(h.encender, h.dias_encender) : null },
      este_servidor: id === 0, rtc, mac, puede_encender: id === 0 ? rtc : mac,
    };
  }
  const hora = (x) => { const m = /^(\d{1,2}):(\d{2})$/.exec(x || ''); return m && +m[1] < 24 && +m[2] < 60 ? `${m[1].padStart(2, '0')}:${m[2]}` : null; };
  const dias = (l) => (Array.isArray(l) && l.length && new Set(l).size === l.length && l.every((d) => Number.isInteger(d) && d >= 0 && d <= 6) ? [...l].sort() : null);
  const privada = (r) => {
    const m = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})(?:\/(\d{1,2}))?$/.exec((r || '').trim());
    if (!m) return null;
    const o = m.slice(1, 5).map(Number), p = m[5] === undefined ? 32 : Number(m[5]);
    if (o.some((x) => x > 255) || p < 8 || p > 32) return null;
    const ok = (o[0] === 10 && p >= 8) || (o[0] === 172 && o[1] >= 16 && o[1] <= 31 && p >= 12) || (o[0] === 192 && o[1] === 168 && p >= 16);
    return ok ? (p === 32 ? o.join('.') : `${o.join('.')}/${p}`) : null;
  };

  async function apiDetalles(req, res, ruta, m, b, yo, exigir) {
    const hor = /^\/api\/equipos\/(\d+)\/horario$/.exec(ruta);
    const nfs = ruta === '/api/nfs' || /^\/api\/nfs\/\d+$/.test(ruta);
    if (!hor && !nfs && ruta !== '/api/sistema/ssh') return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
    b = b || {};

    if (hor) {
      const id = Number(hor[1]);
      if (!equipoDe(id)) return error(res, 404, 'Ese equipo no existe'), true;
      if (m === 'GET') return json(res, 200, vista(id)), true;
      if (m === 'DELETE') { H.delete(id); return json(res, 200, vista(id)), true; }
      if (m !== 'PUT') return error(res, 405, 'Método no permitido'), true;
      const v = vista(id), r = { activo: b.activo !== false };
      for (const k of ['apagar', 'encender']) {
        if (b[k] == null || b[k] === '') { r[k] = null; r[`dias_${k}`] = []; continue; }
        r[k] = hora(b[k]);
        if (!r[k]) return error(res, 400, `La hora de ${k} debe ser HH:MM (por ejemplo 01:00)`), true;
        r[`dias_${k}`] = dias(b[`dias_${k}`]);
        if (!r[`dias_${k}`]) return error(res, 400, `Elige al menos un día para ${k}`), true;
      }
      if (!r.apagar && !r.encender) return error(res, 400, 'Pon al menos una hora: de apagar o de encender'), true;
      if (r.encender && id === 0 && !v.rtc) return error(res, 400, 'Este servidor no tiene un reloj que pueda despertarlo: solo se puede programar el apagado'), true;
      if (r.encender && id === 0 && !r.apagar) return error(res, 400, 'Este servidor solo se puede encender solo si el horario también lo apaga'), true;
      if (r.encender && id !== 0 && !v.mac) return error(res, 400, 'Aún no sé la MAC de ese equipo: sin ella no se puede encender por la red'), true;
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      H.set(id, r);
      return json(res, 200, vista(id)), true;
    }

    if (nfs) {
      const est = () => ({ ayudante: true, instalado: opcion('nfs') || instalado('nfs'), activo: NFS.length > 0, exportaciones: NFS, servidor: 'crewdeck-vm' });
      if (ruta === '/api/nfs' && m === 'GET') return json(res, 200, est()), true;
      if (ruta === '/api/nfs' && m === 'POST') {
        const red = privada(b.red);
        if (!red) return error(res, 400, 'Red no válida: escribe una IP o una red privada, como 192.168.0.0/24'), true;
        if (!String(b.fuente || '').startsWith('disco:')) return error(res, 400, 'Solo se comparten carpetas de discos montados desde el panel'), true;
        if (!est().instalado) return error(res, 400, 'El servidor NFS no está instalado'), true;
        if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
        const x = { id: sigNfs++, fuente: b.fuente, ruta: b.ruta || '/', red, solo_lectura: b.solo_lectura !== false, creado: ahora(), disponible: true };
        NFS.push(x);
        return json(res, 201, { id: x.id, ruta: x.ruta, red }), true;
      }
      const id = Number(ruta.split('/').pop()), k = NFS.findIndex((x) => x.id === id);
      if (m === 'DELETE') {
        if (k < 0) return error(res, 404, 'Esa carpeta no se comparte por NFS'), true;
        NFS.splice(k, 1);
        return json(res, 200, { id, quitada: true }), true;
      }
      return error(res, 405, 'Método no permitido'), true;
    }

    const est = () => (SSH.instalado || instalado('ssh') ? { ayudante: true, instalado: true, permitrootlogin: SSH.root, passwordauthentication: 'yes', nuestro: SSH.root !== 'yes' } : { ayudante: true, instalado: false });
    if (m === 'GET') return json(res, 200, est()), true;
    if (m === 'PUT') {
      if (b.permitir_contrasena && String(b.confirmar || '').trim().toLowerCase() !== 'permitir') return error(res, 428, 'Para dejar entrar a root con contraseña, escribe «permitir»'), true;
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      SSH.root = b.permitir_contrasena ? 'yes' : 'prohibit-password';
      return json(res, 200, est()), true;
    }
    return error(res, 405, 'Método no permitido'), true;
  }
  return { apiDetalles };
};
