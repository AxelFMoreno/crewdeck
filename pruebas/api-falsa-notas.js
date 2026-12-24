'use strict';
/*
  Notas y bitácora falsas para la API de pruebas (contrato de X1 en PLAN-FASE5.md).
  - GET /api/notas?q=&carpeta=&etiqueta=, GET/PUT/DELETE /api/notas/{id}, POST /api/notas
  - GET /api/bitacora?dia=&tipo=, PUT /api/bitacora/resumen, POST /api/bitacora/resumen/probar (administradores)
  Con --listo: unas notas (privadas, compartidas, de un agente con HTML para probar el escapado, de lucia)
  y líneas de bitácora de hoy, ayer y hace 5 días. Con --telegram-vinculado el resumen se puede activar.
*/
module.exports = function crearNotas({ json, error, opcion, usuarios }) {
  const ahora = () => Math.floor(Date.now() / 1000);
  const notas = [];
  const bitacora = [];
  let sig = 1, bsig = 1;
  const resumen = { frecuencia: 'no', hora: 21 };
  const TIPOS = [['agente', 'Agentes'], ['aprobacion', 'Aprobaciones'], ['aviso', 'Avisos'], ['energia', 'Energía'], ['respaldo', 'Respaldos'], ['equipo', 'Equipos'], ['nota', 'Notas'], ['sistema', 'Sistema']];
  const telegram = () => opcion('telegram-vinculado');
  const dos = (n) => String(n).padStart(2, '0');
  const diaDe = (seg) => { const d = new Date(seg * 1000); return `${d.getFullYear()}-${dos(d.getMonth() + 1)}-${dos(d.getDate())}`; };

  function anotar(tipo, texto, enlace, momento) {
    bitacora.push({ id: bsig++, momento: momento || ahora(), tipo, texto, enlace: enlace || null });
  }

  const extracto = (c) => {
    const t = c.split('\n').map((l) => l.replace(/^[#>\-* ]+/, '')).filter((l) => l.trim()).join(' ');
    return t.length > 160 ? t.slice(0, 160) + '…' : t;
  };
  const puedeEditar = (n, u) => n.dueno === u.id || (n.compartida && u.rol === 'administrador');
  const visible = (n, u) => n.compartida || n.dueno === u.id;
  function vista(n, u, completa) {
    const v = { id: n.id, titulo: n.titulo, carpeta: n.carpeta, etiquetas: [...n.etiquetas], compartida: n.compartida, autor: n.autor,
      de_agente: n.agente != null, creada: n.creada, cambiada: n.cambiada, cambiada_por: n.cambiada_por, mia: n.dueno === u.id, puedo_editar: puedeEditar(n, u) };
    if (completa) v.cuerpo = n.cuerpo; else v.extracto = extracto(n.cuerpo);
    return v;
  }
  function limpiar(p) {
    const titulo = String(p.titulo || '').trim();
    if (!titulo) return [null, 'Ponle un título a la nota'];
    if ([...titulo].length > 200) return [null, 'El título es muy largo (máximo 200 caracteres)'];
    const cuerpo = String(p.cuerpo || '').replace(/\r\n/g, '\n');
    if (Buffer.byteLength(cuerpo) > 200 * 1024) return [null, 'La nota es muy grande (máximo 200 KB)'];
    const partes = String(p.carpeta || '').split('/').map((x) => x.trim()).filter(Boolean);
    if (partes.some((x) => x === '.' || x === '..')) return [null, 'La carpeta no puede tener «..»'];
    const et = [];
    for (const e of Array.isArray(p.etiquetas) ? p.etiquetas : []) {
      const t = String(e).trim();
      if (!t) continue;
      if (t.includes(',')) return [null, 'Las etiquetas no pueden tener comas'];
      if (!et.some((x) => x.toLowerCase() === t.toLowerCase())) et.push(t);
    }
    if (et.length > 20) return [null, 'Máximo 20 etiquetas'];
    return [{ titulo, cuerpo, carpeta: partes.join('/'), etiquetas: et }, null];
  }
  function nueva(datos) {
    const t = datos.creada || ahora();
    const n = { id: sig++, compartida: false, dueno: null, agente: null, creada: t, cambiada: t, cambiada_por: datos.autor, ...datos };
    notas.push(n);
    return n;
  }

  let sembrado = false;
  function sembrar() {
    if (sembrado || !opcion('listo')) return;
    sembrado = true;
    const admin = usuarios().find((u) => u.rol === 'administrador');
    const t = ahora();
    nueva({ titulo: 'Contraseñas no, ideas sí', cuerpo: '# Ideas para la casa\n\n- Poner el NAS en **otra** habitación\n- [x] Cambiar el router\n- [ ] Revisar el UPS\n\nMás en https://ejemplo.org/guia', carpeta: 'Casa', etiquetas: ['ideas', 'casa'], dueno: admin.id, autor: admin.usuario, creada: t - 86400 * 3, cambiada: t - 3600 });
    nueva({ titulo: 'Puertos abiertos del router', cuerpo: '## Puertos\n\n| Puerto | Para |\n|---|---|\n| 443 | Crewdeck |\n| 51820 | VPN |\n\n> Revisar cada mes.', carpeta: 'Casa/Red', etiquetas: ['red'], compartida: true, dueno: admin.id, autor: admin.usuario, creada: t - 86400 * 2, cambiada: t - 7200 });
    nueva({ titulo: 'Cómo reinicié Mooi', cuerpo: 'Pasos que seguí:\n\n1. `docker compose restart mooi`\n2. Revisé los registros\n\n<script>alert("x")</script><img src=x onerror="window.__xss=1">', carpeta: 'Proyectos/Mooi', etiquetas: ['mooi', 'docker'], compartida: true, agente: 1, autor: 'Uno', creada: t - 5400, cambiada: t - 5400, cambiada_por: 'Uno' });
    const lucia = usuarios().find((u) => u.usuario === 'lucia');
    if (lucia) {
      nueva({ titulo: 'Lista del súper de Lucía', cuerpo: 'Leche, pan.', carpeta: '', etiquetas: [], dueno: lucia.id, autor: 'lucia', creada: t - 600 });
      nueva({ titulo: 'Horario de la impresora', cuerpo: 'La impresora se apaga a las 22:00.', carpeta: 'Casa', etiquetas: ['casa'], compartida: true, dueno: lucia.id, autor: 'lucia', creada: t - 900 });
    }
    const hoy0 = new Date(); hoy0.setHours(0, 0, 0, 0);
    const h = (dias, hora, min) => Math.floor(hoy0.getTime() / 1000) - dias * 86400 + hora * 3600 + min * 60;
    const yaPaso = (s) => s <= t;
    [
      [5, 9, 10, 'sistema', 'Crewdeck arrancó (versión 0.5.0)', null],
      [5, 9, 40, 'respaldo', 'Respaldo «Fotos» terminado: 1.2 GB, 3 min', { respaldo: 1 }],
      [1, 8, 0, 'energia', 'Se fue la luz: el UPS aguantó 12 minutos', null],
      [1, 8, 12, 'energia', 'Volvió la luz', null],
      [1, 18, 30, 'equipo', 'nas-casa dejó de responder', { ruta: 'equipos', equipo: 1 }],
      [0, 0, 5, 'sistema', 'Revisión nocturna sin problemas', { ruta: 'red' }],
      [0, 0, 20, 'agente', 'Uno llegó al 90 % de su tope de 5 h', { sala: 1 }],
      [0, 0, 30, 'aprobacion', 'admin aprobó a Eco 1 «Ver cuánto lleva encendido» en nas-casa', { aprobacion: 1, equipo: 1 }],
      [0, 0, 45, 'nota', 'Uno guardó la nota «Cómo reinicié Mooi»', { nota: 3, sala: 1 }],
      [0, 0, 50, 'aviso', 'El disco sdb está al 97 %: <b>sin escapar</b>', { ruta: 'discos' }],
    ].forEach(([d, hh, mm, tipo, texto, enlace]) => { const s = h(d, hh, mm); if (yaPaso(s)) anotar(tipo, texto, enlace, s); else anotar(tipo, texto, enlace, t - 60); });
  }

  async function apiNotas(req, res, ruta, m, cuerpo, yo) {
    const enNotas = ruta === '/api/notas' || /^\/api\/notas\/[^/]+$/.test(ruta);
    const enBit = ruta === '/api/bitacora' || ruta.startsWith('/api/bitacora/');
    if (!enNotas && !enBit) return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    sembrar();
    const q = new URL(req.url, 'http://x').searchParams;

    if (enBit) {
      if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
      if (ruta === '/api/bitacora') {
        if (m !== 'GET') return error(res, 405, 'Método no permitido'), true;
        const dia = q.get('dia') || diaDe(ahora());
        if (!/^\d{4}-\d{2}-\d{2}$/.test(dia)) return error(res, 400, 'El día va como AAAA-MM-DD'), true;
        const tipo = q.get('tipo') || '';
        if (tipo && !TIPOS.some(([k]) => k === tipo)) return error(res, 400, 'Tipo desconocido'), true;
        const lineas = bitacora.filter((l) => diaDe(l.momento) === dia && (!tipo || l.tipo === tipo)).sort((a, b) => b.momento - a.momento || b.id - a.id)
          .map((l) => ({ ...l, enlace: l.enlace ? { ...l.enlace } : null }));
        const dias = [...new Set(bitacora.filter((l) => l.momento > ahora() - 60 * 86400).map((l) => diaDe(l.momento)))].sort().reverse();
        return json(res, 200, { dia, lineas, dias, tipos: TIPOS.map(([id, nombre]) => ({ id, nombre })), resumen: { ...resumen, telegram: telegram() } }), true;
      }
      if (ruta === '/api/bitacora/resumen') {
        if (m !== 'PUT') return error(res, 405, 'Método no permitido'), true;
        const p = cuerpo || {};
        if (!['no', 'diario', 'semanal'].includes(p.frecuencia)) return error(res, 400, 'La frecuencia es «no», «diario» o «semanal»'), true;
        if (!Number.isInteger(p.hora) || p.hora < 0 || p.hora > 23) return error(res, 400, 'La hora va de 0 a 23'), true;
        if (!telegram()) return error(res, 409, 'Primero configura Telegram y vincula el chat de un administrador'), true;
        resumen.frecuencia = p.frecuencia; resumen.hora = p.hora;
        return json(res, 200, { ...resumen, telegram: true }), true;
      }
      if (ruta === '/api/bitacora/resumen/probar') {
        if (m !== 'POST') return error(res, 405, 'Método no permitido'), true;
        if (!telegram()) return error(res, 409, 'Primero configura Telegram y vincula el chat de un administrador'), true;
        const hoy = bitacora.filter((l) => diaDe(l.momento) === diaDe(ahora()));
        return json(res, 200, { texto: `Resumen de hoy en Crewdeck: ${hoy.length} cosas anotadas.` }), true;
      }
      return error(res, 404, 'No existe'), true;
    }

    if (ruta === '/api/notas') {
      if (m === 'GET') {
        const texto = (q.get('q') || '').trim().toLowerCase();
        const carpeta = q.get('carpeta') || '', etiqueta = (q.get('etiqueta') || '').toLowerCase();
        const mias = notas.filter((n) => visible(n, yo));
        const l = mias.filter((n) => (!texto || n.titulo.toLowerCase().includes(texto) || n.cuerpo.toLowerCase().includes(texto))
          && (!carpeta || n.carpeta === carpeta || n.carpeta.startsWith(carpeta + '/'))
          && (!etiqueta || n.etiquetas.some((e) => e.toLowerCase() === etiqueta)))
          .sort((a, b) => b.cambiada - a.cambiada || b.id - a.id);
        const carpetas = [...new Set(mias.map((n) => n.carpeta).filter(Boolean))].sort();
        const etiquetas = [...new Set(mias.flatMap((n) => n.etiquetas))].sort();
        return json(res, 200, { notas: l.map((n) => vista(n, yo, false)), carpetas, etiquetas }), true;
      }
      if (m === 'POST') {
        const [l, mal] = limpiar(cuerpo || {});
        if (mal) return error(res, 400, mal), true;
        const n = nueva({ ...l, compartida: !!(cuerpo || {}).compartida, dueno: yo.id, autor: yo.usuario });
        if (n.compartida) anotar('nota', `${yo.usuario} guardó la nota compartida «${n.titulo}»`, { nota: n.id });
        return json(res, 200, vista(n, yo, true)), true;
      }
      return error(res, 405, 'Método no permitido'), true;
    }
    const id = Number(ruta.split('/').pop());
    const n = notas.find((x) => x.id === id);
    if (!n || !visible(n, yo)) return error(res, 404, 'Esa nota no existe'), true;
    if (m === 'GET') return json(res, 200, vista(n, yo, true)), true;
    if (m === 'PUT') {
      if (!puedeEditar(n, yo)) return error(res, 403, 'Solo su dueño o un administrador puede cambiar esta nota'), true;
      const [l, mal] = limpiar(cuerpo || {});
      if (mal) return error(res, 400, mal), true;
      const antes = n.compartida;
      Object.assign(n, l, { compartida: n.dueno === yo.id ? !!(cuerpo || {}).compartida : n.compartida, cambiada: ahora(), cambiada_por: yo.usuario });
      if (n.compartida || antes) anotar('nota', `${yo.usuario} ${n.compartida && !antes ? 'compartió' : !n.compartida && antes ? 'dejó de compartir' : 'cambió'} la nota «${n.titulo}»`, { nota: n.id });
      return json(res, 200, vista(n, yo, true)), true;
    }
    if (m === 'DELETE') {
      if (!puedeEditar(n, yo)) return error(res, 403, 'Solo su dueño o un administrador puede borrar esta nota'), true;
      notas.splice(notas.indexOf(n), 1);
      if (n.compartida) anotar('nota', `${yo.usuario} borró la nota «${n.titulo}»`, null);
      return json(res, 200, { ok: true }), true;
    }
    return error(res, 405, 'Método no permitido'), true;
  }

  return { apiNotas, anotar };
};
