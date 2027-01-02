'use strict';
/*
  Respaldos con recetas, falsos para la API de pruebas (PLAN-FASE5.md, «Contrato de X2»).
  - GET|POST /api/respaldos, PUT|DELETE /api/respaldos/{id}, GET /api/respaldos/historial?receta=,
    POST /api/respaldos/{id}/ahora | probar | cancelar | restaurar | clave, GET /api/respaldos/{id}/copias.
  Con --respaldos hay dos recetas: «Fotos y documentos» (disco, al día, 3 copias) y «Nube de la casa» (S3, el último falló).
  --respaldos-ajenas: «Fotos y documentos» tiene además dos copias de otro Crewdeck en su destino («propia: false»).
  --sin-restic: el servidor no tiene restic. Los trabajos duran unos 8 s (--lento: 20 s) y avanzan solos;
  una receta cuyo nombre diga «falla» falla al respaldar. Destino «/mnt/datos/sistema» → 400.
*/
module.exports = function crearRespaldos({ json, error, opcion, equipos, nubes: nubesConectadas = () => [], nube = () => null, computadoras = () => [] }) {
  const ahora = () => Math.floor(Date.now() / 1000);
  const espera = (ms) => new Promise((ok) => setTimeout(ok, ms));
  const GB = 1024 ** 3, MB = 1024 ** 2;
  const DURA = opcion('lento') ? 20 : 8;
  const carpetas = [{ id: 1, nombre: 'fotos', ruta: '/mnt/crewdeck/fotos' }, { id: 2, nombre: 'documentos', ruta: '/mnt/crewdeck/documentos' }, { id: 3, nombre: 'musica', ruta: '/mnt/crewdeck/musica' }];
  const discos = ['datos', 'respaldos'];
  const volumenes = ['jellyfin_config', 'immich_db'];
  const recetas = [], historial = [], copias = new Map(), claves = new Map(), nubes = new Set();
  let sigId = 1, sigHist = 1;
  const hex = (n) => [...Array(n)].map(() => '0123456789abcdef'[Math.floor(Math.random() * 16)]).join('');
  const iso = (s) => new Date(s * 1000).toISOString();

  function rutasDe(origenes) {
    return origenes.map((o) => (o.tipo === 'carpeta' ? (carpetas.find((c) => c.id === o.valor) || {}).ruta
      : o.tipo === 'disco' ? '/mnt/crewdeck/' + o.valor : o.tipo === 'volumen' ? '/var/lib/docker/volumes/' + o.valor : o.tipo === 'forgejo' ? '/var/lib/crewdeck/forgejo' : '/var/lib/crewdeck')).filter(Boolean);
  }
  function origenTexto(o) {
    if (o.tipo === 'carpeta') { const c = carpetas.find((x) => x.id === o.valor); return c ? 'Carpeta ' + c.nombre : 'Carpeta que ya no existe'; }
    return o.tipo === 'disco' ? 'Disco ' + o.valor : o.tipo === 'volumen' ? 'Volumen ' + o.valor : o.tipo === 'forgejo' ? 'Forgejo de Crewdeck' : 'Datos de Crewdeck';
  }
  function destinoTexto(d) {
    if (d.tipo === 'disco') return d.ruta;
    if (d.tipo === 'equipo') { const e = equipos().find((x) => x.id === d.equipo); return `${e ? e.nombre : 'equipo que ya no existe'}:${d.ruta}`; }
    if (d.tipo === 'nube') { const n = nube(d.nube); return `${n ? n.nombre : 'nube quitada'}:/${d.ruta}`; }
    return `${d.endpoint}/${d.bucket}${d.prefijo ? '/' + d.prefijo : ''}`;
  }
  function nuevaCopia(r, t, nuevos) {
    const id = hex(64);
    const c = { id, corto: id.slice(0, 8), fecha: iso(t), rutas: rutasDe(r.origenes), propia: true, equipo: 'crewdeck',
      resumen: { files_new: nuevos, files_changed: 3, total_files_processed: 4210 + nuevos, data_added: nuevos * 2.1 * MB, total_bytes_processed: 38.4 * GB } };
    copias.get(r.id).push(c);
    return c;
  }
  function vista(r) {
    avanzar(r);
    const cs = copias.get(r.id) || [];
    const t = r.trabajo ? { ...r.trabajo } : null;
    if (t) delete t.inicio;
    return { id: r.id, nombre: r.nombre, origenes: r.origenes, destino: r.destino, origenes_texto: r.origenes.map(origenTexto), destino_texto: destinoTexto(r.destino),
      cada_horas: r.cada_horas, hora: r.hora, retencion: r.retencion, prueba_dias: r.prueba_dias, activa: r.activa, creada: r.creada,
      ultimo_intento: r.ultimo_intento, ultimo_ok: r.ultimo_ok, ultima_prueba: r.ultima_prueba,
      nube_configurada: r.destino.tipo === 's3' && nubes.has(r.id), trabajo: t, copias: cs.length, ultima_copia: cs[cs.length - 1] || null };
  }
  // Los trabajos avanzan con el tiempo: cada lectura los pone al día.
  function avanzar(r) {
    const t = r.trabajo;
    if (!t || !t.corriendo) return;
    const pasado = (Date.now() - t.inicio) / 1000, frac = Math.min(1, pasado / DURA);
    if (frac < 1) {
      if (t.accion === 'respaldar') {
        t.fase = frac < 0.15 ? 'abriendo el destino' : frac < 0.9 ? 'copiando' : 'limpiando copias viejas';
        const total = 38.4 * GB;
        t.progreso = frac < 0.15 ? null : { porcentaje: Math.round(Math.min(1, (frac - 0.15) / 0.75) * 100), hechos: Math.round(Math.min(1, (frac - 0.15) / 0.75) * total), total, quedan_s: Math.max(0, Math.round(DURA * 0.9 - pasado)) };
      } else if (t.accion === 'probar') t.fase = frac < 0.6 ? 'comprobando una parte de los datos' : 'restaurando un archivo al azar';
      else t.fase = 'restaurando';
      return;
    }
    terminar(r, true);
  }
  function terminar(r, natural, error) {
    const t = r.trabajo, fin = ahora();
    let ok = natural && !error, resumen = null;
    if (natural && t.accion === 'respaldar' && /falla/i.test(r.nombre)) { ok = false; error = 'No se pudo abrir el destino: el disco no está montado'; }
    if (ok && t.accion === 'respaldar') {
      const nuevo = (copias.get(r.id) || []).length === 0;
      const c = nuevaCopia(r, fin, 12);
      resumen = { copia: c.id, archivos: c.resumen.total_files_processed, archivos_nuevos: 12, archivos_cambiados: 3, datos_nuevos: 25.2 * MB, total: 38.4 * GB, segundos: DURA, no_leidos: [], repositorio_nuevo: nuevo };
      r.ultimo_ok = fin;
    } else if (ok && t.accion === 'probar') {
      resumen = { detalle: 'datos comprobados y /mnt/crewdeck/fotos/2025/playa.jpg restaurado bien (3,1 MB)' };
      r.ultima_prueba = fin;
    } else if (ok) resumen = { destino: t.destino };
    Object.assign(t, { fase: ok ? 'hecho' : 'falló', progreso: null, termino: fin, ok, error: ok ? null : error || 'Cancelado', resumen, corriendo: false });
    const h = historial.find((x) => x.trabajo === t.id);
    if (h) Object.assign(h, { termino: fin, ok, error: t.error, resumen });
  }
  function lanzar(r, accion, por, extra) {
    avanzar(r);
    if (r.trabajo && r.trabajo.corriendo) return false;
    const id = hex(12), t = ahora();
    r.trabajo = { id, accion, fase: 'empezando', progreso: null, empezo: t, termino: null, ok: null, error: null, resumen: null, corriendo: true, inicio: Date.now(), ...extra };
    r.ultimo_intento = t;
    historial.unshift({ id: sigHist++, trabajo: id, receta: r.id, receta_nombre: r.nombre, accion, empezo: t, termino: null, ok: false, error: null, resumen: null, por });
    return true;
  }
  function crearReceta(p) {
    const r = { id: sigId++, creada: ahora(), ultimo_intento: null, ultimo_ok: null, ultima_prueba: null, trabajo: null, ...p };
    recetas.push(r);
    copias.set(r.id, []);
    claves.set(r.id, p.clave || ['marea', 'tinta', 'faro', 'nube', 'trigo', 'roble'].map((w, i) => w + (i * 7 + r.id)).join('-'));
    return r;
  }

  if (opcion('respaldos')) {
    const t = ahora();
    const a = crearReceta({ nombre: 'Fotos y documentos', origenes: [{ tipo: 'carpeta', valor: 1 }, { tipo: 'carpeta', valor: 2 }, { tipo: 'crewdeck' }],
      destino: { tipo: 'disco', ruta: '/mnt/crewdeck/respaldos/casa' }, cada_horas: 24, hora: 3, retencion: { diarios: 7, semanales: 4, mensuales: 12 }, prueba_dias: 30, activa: true });
    a.creada = t - 40 * 86400;
    for (const [d, n] of [[3, 120], [2, 8], [1, 14]]) nuevaCopia(a, t - d * 86400 + 2 * 3600, n);
    a.ultimo_intento = a.ultimo_ok = t - 86400 + 2 * 3600;
    a.ultima_prueba = t - 9 * 86400;
    a.trabajo = { id: hex(12), accion: 'respaldar', fase: 'hecho', progreso: null, empezo: a.ultimo_ok - 95, termino: a.ultimo_ok, ok: true, error: null, corriendo: false,
      resumen: { copia: copias.get(a.id)[2].id, archivos: 4224, archivos_nuevos: 14, archivos_cambiados: 3, datos_nuevos: 29.4 * MB, total: 38.4 * GB, segundos: 95, no_leidos: [], repositorio_nuevo: false } };
    const b = crearReceta({ nombre: 'Nube de la casa', origenes: [{ tipo: 'volumen', valor: 'immich_db' }, { tipo: 'disco', valor: 'datos' }],
      destino: { tipo: 's3', endpoint: 'https://s3.ejemplo.com', bucket: 'casa-respaldos', prefijo: 'crewdeck' }, cada_horas: 168, hora: 4, retencion: { diarios: 0, semanales: 8, mensuales: 12 }, prueba_dias: 0, activa: true });
    nubes.add(b.id);
    // Con --respaldos-ajenas, el destino de «Fotos» tiene además una copia más nueva y otra más vieja de otro Crewdeck.
    if (opcion('respaldos-ajenas')) {
      const ajena = (dias) => Object.assign(nuevaCopia(a, t - dias * 86400, 30), { propia: false, equipo: 'nas-<viejo>', rutas: ['/mnt/crewdeck/musica'] });
      ajena(0.1); ajena(30);
      copias.get(a.id).sort((x, y) => x.fecha.localeCompare(y.fecha));
    }
    b.creada = t - 20 * 86400;
    nuevaCopia(b, t - 14 * 86400, 900);
    b.ultimo_ok = t - 14 * 86400;
    b.ultimo_intento = t - 7 * 86400;
    b.trabajo = { id: hex(12), accion: 'respaldar', fase: 'falló', progreso: null, empezo: b.ultimo_intento, termino: b.ultimo_intento + 12, ok: false, corriendo: false, resumen: null,
      error: 'No se pudo entrar a la nube: la clave de acceso no es válida (403)' };
    historial.push(
      { id: 0, receta: b.id, receta_nombre: b.nombre, accion: 'respaldar', empezo: b.ultimo_intento, termino: b.ultimo_intento + 12, ok: false, error: b.trabajo.error, resumen: null, por: 'horario' },
      { id: 0, receta: a.id, receta_nombre: a.nombre, accion: 'respaldar', empezo: a.ultimo_ok - 95, termino: a.ultimo_ok, ok: true, error: null, resumen: a.trabajo.resumen, por: 'horario' },
      { id: 0, receta: a.id, receta_nombre: a.nombre, accion: 'restaurar', empezo: t - 5 * 86400, termino: t - 5 * 86400 + 40, ok: true, error: null, resumen: { destino: '/mnt/crewdeck/respaldos/restaurado-Fotos_y_documentos-2026-12-12_1010' }, por: 'admin' },
      { id: 0, receta: a.id, receta_nombre: a.nombre, accion: 'probar', empezo: a.ultima_prueba, termino: a.ultima_prueba + 30, ok: true, error: null, resumen: { detalle: 'datos comprobados y /mnt/crewdeck/documentos/recibo.pdf restaurado bien (220 KB)' }, por: 'horario' },
      { id: 0, receta: b.id, receta_nombre: b.nombre, accion: 'respaldar', empezo: b.ultimo_ok - 600, termino: b.ultimo_ok, ok: true, error: null, resumen: { archivos: 18000, archivos_nuevos: 18000, archivos_cambiados: 0, datos_nuevos: 12.6 * GB, total: 12.6 * GB, segundos: 600, no_leidos: [], repositorio_nuevo: true }, por: 'admin' });
    historial.sort((x, y) => y.empezo - x.empezo).forEach((h) => { h.id = sigHist++; });
  }

  // Validación como en el núcleo (lo justo para probar los mensajes).
  function validar(b, id) {
    const nombre = String(b.nombre || '').trim();
    if (!nombre || nombre.length > 60) return ['El nombre va de 1 a 60 caracteres'];
    if (recetas.some((r) => r.nombre === nombre && r.id !== id)) return [null, 409, 'Ya hay una receta con ese nombre'];
    const or = Array.isArray(b.origenes) ? b.origenes : [];
    if (!or.length || or.length > 20) return ['Elige de 1 a 20 cosas que respaldar'];
    const origenes = [];
    for (const o of or) {
      if (o.tipo === 'carpeta') { if (!carpetas.some((c) => c.id === Number(o.valor))) return ['Esa carpeta ya no existe']; origenes.push({ tipo: 'carpeta', valor: Number(o.valor) }); }
      else if (o.tipo === 'disco') { if (!discos.includes(o.valor)) return ['Disco no válido']; origenes.push({ tipo: 'disco', valor: o.valor }); }
      else if (o.tipo === 'volumen') { if (!volumenes.includes(o.valor)) return ['Volumen de Docker no válido']; origenes.push({ tipo: 'volumen', valor: o.valor }); }
      else if (o.tipo === 'crewdeck') origenes.push({ tipo: 'crewdeck' });
      else if (o.tipo === 'forgejo') origenes.push({ tipo: 'forgejo' });
      else return ['Tipo de origen desconocido (carpeta, disco, volumen o crewdeck)'];
    }
    const d = b.destino || {};
    let destino;
    if (d.tipo === 'disco') {
      if (!/^\/[A-Za-z0-9/_.-]+$/.test(d.ruta || '')) return ['El destino va como /ruta/carpeta en un disco de este servidor, fuera de las carpetas del sistema (solo letras, números, / _ . -)'];
      if (/^\/(etc|usr|bin|boot|var|proc|sys|root)(\/|$)|sistema/.test(d.ruta)) return ['Ese destino es una carpeta del sistema: elige un disco o una carpeta de datos'];
      destino = { tipo: 'disco', ruta: d.ruta };
    } else if (d.tipo === 'equipo') {
      if (!/^\/[A-Za-z0-9/_.-]+$/.test(d.ruta || '')) return ['La carpeta del otro equipo va como /ruta/absoluta (solo letras, números, / _ . -)'];
      const e = equipos().find((x) => x.id === Number(d.equipo));
      if (!e) return ['Ese equipo no existe'];
      if (e.via === 'agente') return ['Ese equipo usa el agente de equipo: para respaldar en él hace falta vincularlo por SSH'];
      destino = { tipo: 'equipo', equipo: e.id, ruta: d.ruta };
    } else if (d.tipo === 's3') {
      if (!/^https?:\/\/[A-Za-z0-9.-]+(:\d+)?$/.test(d.endpoint || '')) return ['La dirección de la nube va como https://servidor (sin rutas)'];
      if (!/^[a-z0-9.-]{3,63}$/.test(d.bucket || '')) return ['El nombre del bucket: 3 a 63 minúsculas, números, punto o guion'];
      if (d.prefijo && !/^[A-Za-z0-9/_.-]+$/.test(d.prefijo)) return ['La carpeta dentro del bucket no es válida'];
      destino = { tipo: 's3', endpoint: d.endpoint, bucket: d.bucket, prefijo: d.prefijo || '' };
    } else if (d.tipo === 'nube') {
      const n = nube(Number(d.nube));
      if (!n) return ['Esa nube no existe'];
      if (!/^[A-Za-z0-9][A-Za-z0-9/_.-]*$/.test(d.ruta || '') || /(^|\/)\.\.?(\/|$)/.test(d.ruta)) return ['La carpeta dentro de la nube no es válida'];
      destino = { tipo: 'nube', nube: n.id, base: n.ajustes.bucket ? `${n.ajustes.bucket}${n.ajustes.prefijo ? '/' + n.ajustes.prefijo : ''}` : (n.ajustes.carpeta || ''), ruta: d.ruta };
      n.usada_por.push(String(b.nombre || '').trim());
    } else return ['Elige a dónde va el respaldo (disco, equipo o s3)'];
    const cada = Number(b.cada_horas == null ? 24 : b.cada_horas);
    if (![1, 6, 12, 24, 168].includes(cada)) return ['Cada cuánto: 1, 6, 12, 24 o 168 horas'];
    const hora = Number(b.hora == null ? 3 : b.hora);
    if (!(hora >= 0 && hora <= 23)) return ['La hora va de 0 a 23'];
    const prueba = Number(b.prueba_dias == null ? 30 : b.prueba_dias);
    if (!(prueba >= 0 && prueba <= 365)) return ['La prueba de restauración: cada 0 (nunca) a 365 días'];
    const rt = b.retencion || {}, num = (k, def) => (rt[k] == null ? def : Number(rt[k]));
    const retencion = { diarios: num('diarios', 7), semanales: num('semanales', 4), mensuales: num('mensuales', 12) };
    if (Object.values(retencion).some((v) => !(Number.isInteger(v) && v >= 0 && v <= 1000))) return ['La retención va de 0 a 1000'];
    return [null, 0, '', { nombre, origenes, destino, cada_horas: cada, hora, retencion, prueba_dias: prueba, activa: b.activa !== false }];
  }

  async function apiRespaldos(req, res, ruta, m, cuerpo, yo, contrasenaBien) {
    if (ruta !== '/api/respaldos' && !ruta.startsWith('/api/respaldos/')) return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
    const b = cuerpo || {};
    if (ruta === '/api/respaldos' && m === 'GET') {
      return json(res, 200, { recetas: [...recetas].sort((x, y) => x.nombre.localeCompare(y.nombre)).map(vista),
        posibles: { carpetas, discos, volumenes, forgejo: true, equipos: equipos().filter((e) => !e.local).map((e) => ({ id: e.id, nombre: e.nombre })), nubes: nubesConectadas() }, restic: !opcion('sin-restic') }), true;
    }
    if (ruta === '/api/respaldos' && m === 'POST') {
      await espera(500);
      const [msg, cod, txt, p] = validar(b);
      if (msg) return error(res, 400, msg), true;
      if (cod) return error(res, cod, txt), true;
      if (p.destino.tipo === 's3' && !(b.s3 && b.s3.access_key && b.s3.secret)) return error(res, 400, 'Faltan las credenciales de la nube (clave de acceso y secreta)'), true;
      if (b.clave != null && String(b.clave).length < 8) return error(res, 400, 'Esa clave no abre el respaldo que hay en el destino'), true;
      const r = crearReceta({ ...p, clave: b.clave || undefined });
      if (p.destino.tipo === 's3') nubes.add(r.id);
      return json(res, 201, vista(r)), true;
    }
    if (ruta === '/api/respaldos/historial' && m === 'GET') {
      recetas.forEach(avanzar);
      const q = new URL(req.url, 'http://x').searchParams.get('receta');
      const v = [...historial.filter((h) => !q || h.receta === Number(q)), ...(q ? [] : computadoras())].sort((x, y) => y.empezo - x.empezo).slice(0, 300).map(({ trabajo, ...h }) => h);
      return json(res, 200, { historial: v }), true;
    }
    const mm = ruta.match(/^\/api\/respaldos\/(\d+)(?:\/(ahora|probar|cancelar|restaurar|clave|copias))?$/);
    if (!mm) return error(res, 404, 'No existe.'), true;
    const r = recetas.find((x) => x.id === Number(mm[1]));
    if (!r) return error(res, 404, 'Esa receta no existe'), true;
    const acc = mm[2];
    if (!acc && m === 'PUT') {
      await espera(400);
      const [msg, cod, txt, p] = validar(b, r.id);
      if (msg) return error(res, 400, msg), true;
      if (cod) return error(res, cod, txt), true;
      if (copias.get(r.id).length && JSON.stringify(p.destino) !== JSON.stringify(r.destino)) return error(res, 409, 'Esta receta ya tiene copias: no se puede cambiar el destino (crea otra receta)'), true;
      if (p.destino.tipo === 's3' && !nubes.has(r.id) && !(b.s3 && b.s3.access_key && b.s3.secret)) return error(res, 400, 'Faltan las credenciales de la nube (clave de acceso y secreta)'), true;
      if (p.destino.tipo === 's3' && b.s3) nubes.add(r.id);
      Object.assign(r, p);
      return json(res, 200, vista(r)), true;
    }
    if (!acc && m === 'DELETE') {
      if (!contrasenaBien(b.mi_contrasena)) return error(res, 403, 'Contraseña incorrecta'), true;
      await espera(400);
      recetas.splice(recetas.indexOf(r), 1);
      return json(res, 200, { ok: true, copias_conservadas_en: destinoTexto(r.destino) }), true;
    }
    if (acc === 'copias' && m === 'GET') {
      await espera(300);
      return json(res, 200, { copias: [...copias.get(r.id)].reverse() }), true;
    }
    if (m !== 'POST') return error(res, 405, 'Método no permitido.'), true;
    if (acc === 'clave') {
      if (!contrasenaBien(b.mi_contrasena)) return error(res, 403, 'Contraseña incorrecta'), true;
      return json(res, 200, { clave: claves.get(r.id) }), true;
    }
    if (acc === 'cancelar') {
      avanzar(r);
      if (!r.trabajo || !r.trabajo.corriendo) return error(res, 409, 'No hay ningún trabajo en marcha'), true;
      await espera(300);
      terminar(r, false, 'Cancelado por ' + yo.usuario);
      return json(res, 200, { ok: true }), true;
    }
    if (opcion('sin-restic')) return error(res, 501, 'Falta restic en el servidor: vuelve a correr el instalador de Crewdeck'), true;
    if (acc === 'restaurar') {
      if (!contrasenaBien(b.mi_contrasena)) return error(res, 403, 'Contraseña incorrecta'), true;
      const cs = copias.get(r.id);
      if (!cs.length) return error(res, 409, 'Esta receta todavía no tiene copias'), true;
      if (b.copia !== 'latest' && !cs.some((c) => c.id === b.copia)) return error(res, 400, 'Copia no válida'), true;
      const rt = String(b.ruta || '').trim().replace(/\/+$/, '');
      if (rt && (!rt.startsWith('/') || rt.split('/').includes('..'))) return error(res, 400, 'Ruta no válida'), true;
      const f = new Date(), p2 = (n) => String(n).padStart(2, '0');
      const limpio = r.nombre.replace(/[^A-Za-z0-9-]/g, '_');
      const base = r.destino.tipo === 'disco' ? r.destino.ruta.replace(/\/[^/]+$/, '') || '/srv' : '/srv/crewdeck-restaurado';
      const destino = `${base}/restaurado-${limpio}-${f.getFullYear()}-${p2(f.getMonth() + 1)}-${p2(f.getDate())}_${p2(f.getHours())}${p2(f.getMinutes())}`;
      if (!lanzar(r, 'restaurar', yo.usuario, { destino })) return error(res, 409, 'Ya hay un trabajo en marcha en esta receta'), true;
      return json(res, 200, { destino }), true;
    }
    if (!lanzar(r, acc === 'ahora' ? 'respaldar' : 'probar', yo.usuario)) return error(res, 409, 'Ya hay un trabajo en marcha en esta receta'), true;
    if (acc === 'probar' && !copias.get(r.id).some((c) => c.propia)) { terminar(r, false, 'No hay copias que probar todavía: haz un respaldo primero'); }
    return json(res, 200, { ok: true }), true;
  }
  return { apiRespaldos, recetas: () => recetas };
};
