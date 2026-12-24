/* API falsa del encargo 43 (X5): despliegues (/api/despliegues…). Mismas reglas y textos que nucleo/src/despliegues.rs.
   Opciones: --despliegues         recetas de ejemplo: «Panel de casa» (producción, v3 y v2), «Blog» (última fallida) y «Notas» (sin desplegar)
             --despliegues-fuera   además, horario activo y ahora fuera
             --despliegues-lento   cada línea de la salida tarda 1,5 s en vez de 0,25 s
   Un repositorio o receta con «falla» en el nombre, o la orden «false», termina mal.
   POST /api/_prueba/despliegues {fuera: true|false} fija si ahora está dentro o fuera; {terminar: true} acaba lo que esté en marcha. */
'use strict';
module.exports = ({ json, error, opcion, equipos, repos, respaldos }) => {
  const ahora = () => Math.floor(Date.now() / 1000);
  const D = { recetas: [], sig: 1, hist: [], sigD: 1, horario: { activo: false, dias: [0, 1, 2, 3, 4, 5, 6], desde: '02:00', hasta: '05:00' }, fuera: false };
  const cola = new Map();
  const commit = (n) => (n * 2654435761 % 4294967296).toString(16).padStart(8, '0').repeat(5);
  const nom = (l, id) => { const x = l.find((y) => y.id === id); return { id, nombre: x ? x.nombre : 'ya no existe' }; };
  const dentro = () => !D.horario.activo || !D.fuera;
  const versiones = (r) => {
    const h = D.hist.filter((x) => x.receta === r.id && x.estado === 'hecho').sort((a, b) => b.id - a.id), a = h[0];
    const b = a && h.filter((x) => x.version < a.version).sort((x, y) => y.version - x.version || y.id - x.id)[0];
    const v = (x) => (x ? { version: x.version, commit: x.commit } : null);
    return [v(a), v(b)];
  };
  const ver = (x, con) => ({ ...x, salida: con ? x.salida : null });
  const vista = (r) => {
    const [actual, anterior] = versiones(r);
    return { ...r, repo: nom(repos(), r.repo), equipo: nom(equipos(), r.equipo), actual, anterior, en_curso: cola.has(r.id), ultimos: D.hist.filter((x) => x.receta === r.id).sort((a, b) => b.id - a.id).slice(0, 5).map((x) => ver(x)) };
  };
  function validar(p) {
    const n = String(p.nombre || '').trim();
    if (!n || n.length > 60) return 'El nombre va de 1 a 60 caracteres';
    if (!/^[A-Za-z0-9][A-Za-z0-9/_.-]*$/.test(p.rama || '') || p.rama.includes('..')) return 'Rama no válida';
    const c = String(p.carpeta || '');
    if (!/^\/[A-Za-z0-9/_.-]+$/.test(c) || c.split('/').some((x) => x === '..' || x === '.') || ['/etc', '/usr', '/bin', '/var', '/root', '/home', '/boot', '/srv'].includes(c.replace(/\/+$/, ''))) return 'La carpeta es una ruta absoluta propia del proyecto (p. ej. /opt/miapp), sin espacios ni «..»';
    if (p.metodo === 'orden') { if (!String(p.orden || '').trim() || p.orden.length > 2000) return 'Escribe la orden que arranca el proyecto (hasta 2000 caracteres)'; } else if (p.metodo !== 'compose') return 'El método es «compose» o «orden»';
    if (!Array.isArray(p.conservar) || p.conservar.length > 30 || p.conservar.some((x) => !/^[A-Za-z0-9_.*-][A-Za-z0-9/_.*-]*$/.test(x) || x.split('/').includes('..'))) return 'Lo que se conserva son rutas relativas a la carpeta (p. ej. .env o datos/), hasta 30';
    if (!repos().some((x) => x.id === p.repo)) return 'Ese repositorio no existe';
    const e = equipos().find((x) => x.id === p.equipo);
    if (!e) return 'Ese equipo no existe';
    if (e.via === 'agente') return 'Ese equipo usa el agente de equipo: los despliegues van por SSH (vincúlalo por SSH)';
    if (p.respaldo != null && !respaldos().some((x) => x.id === p.respaldo)) return 'Esa receta de respaldo no existe';
    return '';
  }
  const limpia = (p) => ({ nombre: p.nombre.trim(), repo: p.repo, rama: p.rama, equipo: p.equipo, carpeta: p.carpeta.replace(/\/+$/, ''), metodo: p.metodo, orden: p.metodo === 'orden' ? p.orden.trim() : null, conservar: p.conservar, produccion: !!p.produccion, respaldo: p.respaldo == null ? null : p.respaldo });
  function lineas(r, x) {
    const v = vista(r), mal = /falla/i.test(r.nombre + v.repo.nombre) || r.orden === 'false', l = [`Receta «${r.nombre}»: ${v.repo.nombre} ${r.rama} (${x.commit.slice(0, 10)}) → ${v.equipo.nombre}:${r.carpeta}`];
    if (r.produccion && r.respaldo != null) l.push('Respaldo previo…', 'Respaldo previo hecho.');
    l.push('Copiado.');
    if (r.metodo === 'orden') l.push(`$ ${r.orden}`); else l.push('$ docker compose up -d --build --remove-orphans 2>&1', '#1 [internal] load build definition from Dockerfile', '#1 DONE 0.0s', '#5 [2/4] WORKDIR /app', '#5 CACHED', '#6 [3/4] COPY . .', '#6 DONE 0.3s', '#7 [4/4] RUN npm ci --omit=dev', '#7 4.812 added 94 packages in 4s', '#7 DONE 5.1s', ' Container web-1  Recreate', ' Container web-1  Started');
    if (mal) l.push('ERROR: la orden terminó con código 1'); else { if (x.vuelta_a == null) l.push(`Etiqueta v${x.prox} (subida al remoto)`); l.push(`Hecho: v${x.vuelta_a == null ? x.prox : x.vuelta_a} en marcha.`); }
    return [l, mal];
  }
  function acabar(r, x, mal) {
    clearInterval(cola.get(r.id)); cola.delete(r.id);
    if (!mal) { x.version = x.vuelta_a == null ? x.prox : x.vuelta_a; if (x.vuelta_a == null) x.etiqueta_subida = true; }
    delete x.prox; x.estado = mal ? 'fallo' : 'hecho'; x.fin = ahora();
  }
  function nuevo(r, vuelta, por, motivo, ant) {
    const prox = 1 + Math.max(0, ...D.hist.filter((y) => y.receta === r.id).map((y) => y.version || 0));
    const x = { id: D.sigD++, receta: r.id, version: null, vuelta_a: vuelta ? vuelta.version : null, rama: r.rama, commit: vuelta ? vuelta.commit : commit(D.sigD + r.id), estado: 'en_curso', por, de_agente: /^.+ \(aprobó/.test(por), motivo: motivo || null, etiqueta_subida: null, inicio: ahora() - (ant || 0), fin: null, salida: '', prox };
    D.hist.push(x);
    return x;
  }
  function correr(r, x) {
    const [l, mal] = lineas(r, x);
    x.salida = l.shift() + '\n';
    x.resto = () => { x.salida += l.splice(0).join('\n') + '\n'; delete x.resto; acabar(r, x, mal); };
    Object.defineProperty(x, 'resto', { enumerable: false });
    cola.set(r.id, setInterval(() => { x.salida += l.shift() + '\n'; if (!l.length) acabar(r, x, mal); }, opcion('despliegues-lento') ? 1500 : 250));
  }
  let sembrado = !opcion('despliegues') && !opcion('despliegues-fuera');
  function sembrar() {
    if (sembrado || !repos().length || !equipos().length) return;
    sembrado = true;
    const eq = equipos()[0].id, [a, b] = repos(), base = { rama: 'main', equipo: eq, metodo: 'compose', orden: null, conservar: ['.env', 'datos/'], produccion: false, respaldo: null };
    const rs = [{ ...base, nombre: 'Panel de casa', repo: a.id, carpeta: '/opt/panel', produccion: true }, { ...base, nombre: 'Blog', repo: b.id, carpeta: '/opt/blog', metodo: 'orden', orden: 'npm ci && sudo systemctl restart blog', conservar: ['.env', 'subidas/'] }, { ...base, nombre: 'Notas', repo: b.id, rama: 'estable', carpeta: '/opt/notas' }].map((r) => { const x = { id: D.sig++, ...r }; D.recetas.push(x); return x; });
    const pasado = (r, hace, tarda, mal, por, motivo) => { const x = nuevo(r, null, por, motivo, hace), [l] = lineas(r, x); x.salida = (mal ? [...l.slice(0, -2), 'npm error code ENOSPC', 'ERROR: la orden terminó con código 1'] : l).join('\n') + '\n'; acabar(r, x, mal); x.fin = x.inicio + tarda; };
    pasado(rs[0], 9 * 86400, 74, false, 'admin', 'Primera versión');
    pasado(rs[0], 5 * 86400, 48, false, 'Claude A (aprobó admin)', 'Corrige el inicio de sesión en el celular');
    pasado(rs[0], 26 * 3600, 51, false, 'admin', '');
    pasado(rs[1], 3 * 86400, 22, false, 'admin', '');
    pasado(rs[1], 2 * 3600, 9, true, 'admin', 'Nueva portada');
    if (opcion('despliegues-fuera')) { D.horario = { activo: true, dias: [1, 2, 3, 4, 5], desde: '23:00', hasta: '05:00' }; D.fuera = true; }
  }
  async function apiDespliegues(req, res, ruta, m, b, yo) {
    b = b || {};
    const di = (c, v) => (json(res, c, v), true), no = (c, t) => (error(res, c, t), true);
    if (ruta === '/api/_prueba/despliegues') {
      if (b.fuera !== undefined) D.fuera = b.fuera;
      if (b.terminar) D.hist.filter((x) => x.resto).forEach((x) => x.resto());
      return di(200, { ok: true });
    }
    if (!/^\/api\/despliegues(\/|$)/.test(ruta)) return false;
    if (!yo) return no(401, 'Inicia sesión');
    if (yo.rol !== 'administrador') return no(403, 'Solo un administrador puede hacer esto');
    sembrar();
    const hor = () => ({ horario: D.horario, ahora_dentro: dentro() });
    if (ruta === '/api/despliegues/horario') {
      if (m === 'GET') return di(200, hor());
      const h = (x) => /^([01]\d|2[0-3]):[0-5]\d$/.test(x || '');
      if (!h(b.desde) || !h(b.hasta) || b.desde === b.hasta || !Array.isArray(b.dias) || b.dias.some((x) => !(x >= 0 && x <= 6)) || (b.activo && !b.dias.length)) return no(400, 'Horas en formato HH:MM, distintas, y al menos un día (0 = domingo … 6 = sábado)');
      D.horario = { activo: !!b.activo, dias: b.dias, desde: b.desde, hasta: b.hasta };
      return di(200, hor());
    }
    if (ruta === '/api/despliegues' && m === 'GET') {
      const q = new URL(req.url, 'http://x').searchParams, r = q.get('receta');
      return di(200, { despliegues: D.hist.filter((x) => !r || x.receta === Number(r)).sort((x, y) => y.id - x.id).slice(0, Math.min(200, Number(q.get('limite')) || 50)).map((x) => ver(x)) });
    }
    let k = /^\/api\/despliegues\/(\d+)$/.exec(ruta);
    if (k && m === 'GET') { const x = D.hist.find((y) => y.id === Number(k[1])); return x ? di(200, ver(x, true)) : no(404, 'Ese despliegue no existe'); }
    k = /^\/api\/despliegues\/recetas(?:\/(\d+)(?:\/(desplegar|volver))?)?$/.exec(ruta);
    if (!k) return no(404, 'No existe');
    if (!k[1] && m === 'GET') return di(200, { recetas: [...D.recetas].sort((x, y) => x.nombre.localeCompare(y.nombre)).map(vista), ...hor() });
    const r = k[1] && D.recetas.find((x) => x.id === Number(k[1]));
    if (k[1] && !r) return no(404, 'Esa receta no existe');
    if (k[2] && m === 'POST') {
      if (cola.has(r.id)) return no(409, 'Ya hay un despliegue de esta receta en marcha');
      const ant = versiones(r)[1];
      if (k[2] === 'volver' && !ant) return no(409, 'No hay una versión anterior a la que volver');
      if (r.produccion && !dentro() && String(b.confirmar || '').trim().toLowerCase() !== r.nombre.toLowerCase()) return no(428, `Es producción y estás fuera del horario de mantenimiento: para seguir, escribe el nombre de la receta (${r.nombre})`);
      const x = nuevo(r, k[2] === 'volver' ? ant : null, yo.usuario, b.motivo);
      correr(r, x);
      return di(202, { id: x.id });
    }
    if (m === 'DELETE' && r) { if (cola.has(r.id)) return no(409, 'Hay un despliegue en marcha'); D.recetas = D.recetas.filter((x) => x !== r); return di(200, { ok: true }); }
    if ((m === 'PUT' && r) || (m === 'POST' && !r)) {
      const p = { rama: 'main', metodo: 'compose', conservar: ['.env', 'datos/'], ...b }, t = validar(p);
      if (t) return no(400, t);
      if (D.recetas.some((x) => x !== r && x.nombre === p.nombre.trim())) return no(409, 'Ya hay una receta con ese nombre');
      if (r) return Object.assign(r, limpia(p)), di(200, vista(r));
      const n = { id: D.sig++, ...limpia(p) }; D.recetas.push(n);
      return di(201, vista(n));
    }
    return no(405, 'Método no permitido');
  }
  return { apiDespliegues };
};
