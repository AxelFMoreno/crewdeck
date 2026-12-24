'use strict';
/*
  Explorador de archivos falso para la API de pruebas («Contrato de S4b» de PLAN-FASE2.md):
  fuentes, lista, descargar (y ver=1), subir (cuerpo en bruto), carpeta, renombrar, mover y borrar
  (a la papelera, nunca de verdad). Todo en memoria. Fuentes: «disco:datos» (se puede escribir),
  «carpeta:1» (solo lectura) y «carpeta:2» (su carpeta ya no existe). Solo administradores.
*/
const zlib = require('zlib');

module.exports = function crearArchivos({ json, error }) {
  const LIMITE = 5000;
  const PAPELERA = '.papelera-crewdeck';
  const G = 1024 ** 3;
  const MIMES = { png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp', svg: 'image/svg+xml',
    pdf: 'application/pdf', txt: 'text/plain', md: 'text/markdown', log: 'text/plain', csv: 'text/csv', json: 'application/json', js: 'text/javascript',
    html: 'text/html', zip: 'application/zip', gz: 'application/gzip', mp3: 'audio/mpeg', ogg: 'audio/ogg', wav: 'audio/wav', mp4: 'video/mp4', webm: 'video/webm', mkv: 'video/x-matroska' };
  const mimeDe = (n) => { const m = /\.([A-Za-z0-9]{1,10})$/.exec(n); return (m && MIMES[m[1].toLowerCase()]) || 'application/octet-stream'; };
  const esSensible = (n) => /^\.env/i.test(n) || /\.(db|sqlite3?|key|pem|p12|kdbx)$/i.test(n) || /^id_(rsa|ed25519|ecdsa)$/.test(n);
  const ahora = () => Math.floor(Date.now() / 1000);

  // PNG de un color (para que las vistas previas se vean de verdad).
  function png(w, h, [r, g, b]) {
    const crc = (buf) => { let c = ~0; for (const x of buf) { c ^= x; for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xEDB88320 & -(c & 1)); } return ~c >>> 0; };
    const trozo = (tipo, datos) => { const l = Buffer.alloc(4); l.writeUInt32BE(datos.length); const td = Buffer.concat([Buffer.from(tipo), datos]); const c = Buffer.alloc(4); c.writeUInt32BE(crc(td)); return Buffer.concat([l, td, c]); };
    const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 2;
    const fila = Buffer.alloc(1 + w * 3); for (let x = 0; x < w; x++) { fila[1 + x * 3] = r; fila[2 + x * 3] = g; fila[3 + x * 3] = b; }
    const crudo = Buffer.concat(Array.from({ length: h }, () => fila));
    return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), trozo('IHDR', ihdr), trozo('IDAT', zlib.deflateSync(crudo)), trozo('IEND', Buffer.alloc(0))]);
  }

  // Nodos: { tipo: 'carpeta', hijos: Map } | { tipo: 'archivo', datos } | { tipo: 'enlace_fuera'|'enlace_roto'|'otro', enlace }
  const carpeta = (hijos = {}, hace = 86400) => ({ tipo: 'carpeta', modificado: ahora() - hace, hijos: new Map(Object.entries(hijos)) });
  const archivo = (datos, hace = 3600, tam) => ({ tipo: 'archivo', modificado: ahora() - hace, datos: Buffer.isBuffer(datos) ? datos : Buffer.from(String(datos)), tam });
  const enlace = (tipo, destino) => ({ tipo, modificado: ahora() - 7200, enlace: destino });
  const PDF = '%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj 2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj 3 0 obj<</Type/Page/MediaBox[0 0 200 100]/Parent 2 0 R>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n';

  const FUENTES = [
    { id: 'disco:datos', nombre: 'datos', tipo: 'disco', ruta: '/mnt/crewdeck/datos', existe: true, escritura: true, total: 931 * G, libre: 612 * G,
      raiz: carpeta({
        Fotos: carpeta({
          'atardecer.png': archivo(png(320, 200, [230, 120, 60]), 5000),
          'bosque.png': archivo(png(320, 200, [40, 140, 80]), 6000),
          'mar.jpg': archivo(png(200, 320, [40, 100, 200]), 7000),
          Viaje: carpeta({ 'playa.png': archivo(png(240, 160, [240, 210, 120])) }),
        }, 3000),
        Videos: carpeta({ 'cumple.mp4': archivo(Buffer.alloc(2048), 90000, 734003200) }),
        Musica: carpeta({ 'cancion.mp3': archivo(Buffer.alloc(1024), 200000, 5242880) }),
        Documentos: carpeta({
          'informe.pdf': archivo(PDF, 10000),
          'notas.txt': archivo('Lista de pendientes\n- Revisar discos\n- Compartir Fotos por SMB\n', 1200),
          'presupuesto.csv': archivo('concepto,monto\ndisco,1500\n', 50000),
        }, 4000),
        'Vacía': carpeta({}, 500000),
        'respaldo-2026-12.zip': archivo(Buffer.alloc(4096), 300000, 1288490188),
        'leeme.md': archivo('# Disco de datos\nAquí viven las fotos y los documentos de la casa.\n', 800000),
        '.env': archivo('NO_LEER=1\n', 900000),
        'app.db': archivo(Buffer.alloc(512), 950000),
        '.oculto': archivo('secreto no, solo oculto\n', 990000),
        'a-etc': enlace('enlace_fuera', '/etc'),
        'roto': enlace('enlace_roto', '/mnt/crewdeck/datos/ya-no-esta'),
        'tuberia': enlace('otro', null),
      }) },
    { id: 'carpeta:1', nombre: 'proyectos', tipo: 'carpeta', ruta: '/home/lucas/proyectos', existe: true, escritura: false, total: 465 * G, libre: 280 * G,
      raiz: carpeta({ crewdeck: carpeta({ 'README.md': archivo('# Crewdeck\n') }), 'ideas.txt': archivo('Una idea\n') }) },
    { id: 'carpeta:2', nombre: 'viejo', tipo: 'carpeta', ruta: '/srv/viejo', existe: false, escritura: false, total: null, libre: null, raiz: null },
  ];

  // Carpeta personal de cada usuario (S4h): solo la ve su dueño. lucia y admin traen algo para las capturas.
  const PERSONAL = new Map();
  let YO = null;
  function personalDe(yo) {
    if (!PERSONAL.has(yo.id)) {
      const raiz = yo.usuario === 'lucia' ? carpeta({ Recetas: carpeta({ 'tamales.txt': archivo('Masa, hoja, relleno.\n', 9000) }, 8000), 'foto-perfil.png': archivo(png(200, 200, [120, 90, 200]), 20000), 'pendientes.md': archivo('# Pendientes\n- Pedir acceso a la sala Casa\n', 3000) }, 1000)
        : yo.usuario === 'admin' ? carpeta({ 'notas privadas.txt': archivo('Solo las veo yo.\n', 4000) }, 2000) : carpeta({}, 0);
      PERSONAL.set(yo.id, raiz);
    }
    return { id: 'personal', nombre: 'Mi carpeta', tipo: 'personal', ruta: `/srv/crewdeck/datos/personal/${yo.id}`, existe: true, escritura: true, total: 916 * G, libre: 512 * G, raiz: PERSONAL.get(yo.id) };
  }
  // Al quitar un usuario su carpeta se aparta (no se borra).
  function apartarPersonal(u) {
    if (!PERSONAL.has(u.id) && u.usuario !== 'marta') return null; // marta (--usuarios) ya tiene algo en su carpeta: para probar el aviso
    PERSONAL.delete(u.id);
    return `personal/.borrados/${u.id}-${u.usuario}-${new Date().toISOString().slice(0, 10)}`;
  }
  const vistaFuente = ({ raiz, ...f }) => f;
  const tamDe = (n) => n.tipo === 'archivo' ? (n.tam != null ? n.tam : n.datos.length) : null;

  // ---- Rutas ----
  // Devuelve las partes de una ruta relativa, o un código de error (403 si intenta salir de la fuente).
  function partes(ruta) {
    if (ruta == null || ruta === '') return [];
    if (typeof ruta !== 'string' || ruta.includes('\0')) return 400;
    const p = ruta.split('/').filter((x) => x && x !== '.');
    if (p.includes('..')) return 403;
    return p;
  }
  const unir = (p) => '/' + p.join('/');
  const nombreMalo = (n) => typeof n !== 'string' || !n.trim() || n === '.' || n === '..' || n.includes('/') || n.includes('\0') || [...n].length > 255 || n === PAPELERA;

  function buscar(raiz, p) {
    let n = raiz;
    for (const x of p) { if (!n || n.tipo !== 'carpeta') return null; n = n.hijos.get(x); }
    return n || null;
  }

  // Fuente + ruta → { f, p, nodo } o responde el error y devuelve null.
  function resolver(res, fuente, ruta, { escribir = false, nodo = true } = {}) {
    if (YO && YO.rol === 'miembro' && fuente !== 'personal') return error(res, 403, 'Solo tienes acceso a tu carpeta personal'), null;
    const f = fuente === 'personal' && YO ? personalDe(YO) : FUENTES.find((x) => x.id === fuente);
    if (!f) return error(res, 404, 'No existe esa fuente.'), null;
    if (!f.existe) return error(res, 404, `La carpeta ${f.ruta} ya no existe.`), null;
    const p = partes(ruta);
    if (p === 400) return error(res, 400, 'Ruta no válida.'), null;
    if (p === 403) return error(res, 403, 'Esa ruta queda fuera de la fuente.'), null;
    if (p[0] === PAPELERA) return error(res, 403, 'La papelera no se toca desde aquí.'), null;
    if (escribir && !f.escritura) return error(res, 403, 'Esta fuente es de solo lectura.'), null;
    const n = buscar(f.raiz, p);
    if (nodo && !n) return error(res, 404, 'No existe esa ruta.'), null;
    if (n && n.tipo === 'enlace_fuera') return error(res, 403, 'Ese enlace apunta fuera de la fuente.'), null;
    return { f, p, nodo: n };
  }

  function elemento(nombre, n) {
    return { nombre, tipo: n.tipo, enlace: n.enlace || null, tam: tamDe(n), modificado: n.modificado,
      mime: n.tipo === 'archivo' ? mimeDe(nombre) : null, oculto: nombre.startsWith('.'), sensible: n.tipo === 'archivo' && esSensible(nombre) };
  }

  function lista(f, p, n) {
    const els = [...n.hijos].filter(([k]) => !(p.length === 0 && k === PAPELERA)).map(([k, v]) => elemento(k, v));
    const orden = (e) => (e.tipo === 'carpeta' ? 0 : 1);
    els.sort((a, b) => orden(a) - orden(b) || a.nombre.localeCompare(b.nombre, 'es'));
    return { fuente: f.id, ruta: unir(p), escritura: f.escritura, cortada: els.length > LIMITE, elementos: els.slice(0, LIMITE) };
  }

  const VER = /^(image\/(?!svg)|video\/|audio\/|application\/pdf$|text\/|application\/json$)/;

  function papeleraDe(f) {
    let pap = f.raiz.hijos.get(PAPELERA);
    if (!pap) { pap = carpeta({}, 0); f.raiz.hijos.set(PAPELERA, pap); }
    const dia = new Date().toISOString().slice(0, 19).replace(/:/g, '-');
    let d = pap.hijos.get(dia);
    if (!d) { d = carpeta({}, 0); pap.hijos.set(dia, d); }
    return { nodo: d, ruta: `/${PAPELERA}/${dia}` };
  }

  async function apiArchivos(req, res, ruta, m, cuerpo, yo) {
    if (!ruta.startsWith('/api/archivos/')) return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador' && yo.rol !== 'miembro') return error(res, 403, 'Los invitados no usan el explorador de archivos'), true;
    YO = yo;
    const q = new URL(req.url, 'http://x').searchParams;
    const ruta_m = `${m} ${ruta}`;

    if (ruta_m === 'GET /api/archivos/fuentes') return json(res, 200, { fuentes: [personalDe(yo), ...(yo.rol === 'administrador' ? FUENTES : [])].map(vistaFuente) }), true;

    if (ruta_m === 'GET /api/archivos/lista') {
      const r = resolver(res, q.get('fuente'), q.get('ruta') || '/');
      if (!r) return true;
      if (r.nodo.tipo !== 'carpeta') return error(res, 400, 'Eso no es una carpeta.'), true;
      return json(res, 200, lista(r.f, r.p, r.nodo)), true;
    }

    if (ruta_m === 'GET /api/archivos/descargar') {
      const r = resolver(res, q.get('fuente'), q.get('ruta'));
      if (!r) return true;
      const nombre = r.p[r.p.length - 1] || '';
      if (r.nodo.tipo !== 'archivo') return error(res, 400, 'Solo se pueden descargar archivos.'), true;
      if (esSensible(nombre)) return error(res, 403, 'Este archivo es sensible: no se descarga desde el explorador.'), true;
      const mime = mimeDe(nombre);
      const cab = { 'Cache-Control': 'no-store', 'X-Content-Type-Options': 'nosniff', 'Content-Length': r.nodo.datos.length };
      if (q.get('ver') === '1') {
        if (!VER.test(mime)) return error(res, 400, 'Este tipo de archivo no tiene vista previa.'), true;
        res.writeHead(200, { ...cab, 'Content-Type': mime.startsWith('text/') || mime === 'application/json' ? 'text/plain; charset=utf-8' : mime,
          'Content-Disposition': 'inline', 'Content-Security-Policy': 'sandbox' });
      } else {
        res.writeHead(200, { ...cab, 'Content-Type': 'application/octet-stream', 'Content-Disposition': `attachment; filename*=UTF-8''${encodeURIComponent(nombre)}` });
      }
      res.end(r.nodo.datos);
      return true;
    }

    if (ruta_m === 'POST /api/archivos/subir') {
      const nombre = q.get('nombre');
      const r = resolver(res, q.get('fuente'), q.get('ruta') || '/', { escribir: true });
      if (!r) return true;
      if (r.nodo.tipo !== 'carpeta') return error(res, 400, 'El destino no es una carpeta.'), true;
      if (nombreMalo(nombre)) return error(res, 400, 'Nombre no válido.'), true;
      const ya = r.nodo.hijos.get(nombre);
      if (ya && (ya.tipo === 'carpeta' || q.get('reemplazar') !== '1')) return error(res, 409, `Ya existe «${nombre}» en esta carpeta.`), true;
      const datos = Buffer.isBuffer(cuerpo) ? cuerpo : Buffer.alloc(0);
      r.nodo.hijos.set(nombre, archivo(datos, 0));
      r.f.libre = Math.max(0, r.f.libre - datos.length);
      return json(res, 201, { ruta: unir([...r.p, nombre]), tam: datos.length }), true;
    }

    if (ruta_m === 'POST /api/archivos/carpeta') {
      const r = resolver(res, cuerpo.fuente, cuerpo.ruta || '/', { escribir: true });
      if (!r) return true;
      if (r.nodo.tipo !== 'carpeta') return error(res, 400, 'El destino no es una carpeta.'), true;
      if (nombreMalo(cuerpo.nombre)) return error(res, 400, 'Nombre no válido.'), true;
      const nombre = cuerpo.nombre.trim();
      if (r.nodo.hijos.has(nombre)) return error(res, 409, `Ya existe «${nombre}» en esta carpeta.`), true;
      r.nodo.hijos.set(nombre, carpeta({}, 0));
      return json(res, 201, { ruta: unir([...r.p, nombre]) }), true;
    }

    if (ruta_m === 'POST /api/archivos/renombrar') {
      const r = resolver(res, cuerpo.fuente, cuerpo.ruta, { escribir: true });
      if (!r) return true;
      if (!r.p.length) return error(res, 400, 'La raíz no se puede renombrar.'), true;
      if (nombreMalo(cuerpo.nuevo)) return error(res, 400, 'Nombre no válido.'), true;
      const nuevo = cuerpo.nuevo.trim();
      const padre = buscar(r.f.raiz, r.p.slice(0, -1));
      const viejo = r.p[r.p.length - 1];
      if (nuevo !== viejo && padre.hijos.has(nuevo)) return error(res, 409, `Ya existe «${nuevo}» en esta carpeta.`), true;
      padre.hijos.delete(viejo);
      padre.hijos.set(nuevo, r.nodo);
      r.nodo.modificado = ahora();
      return json(res, 200, { ruta: unir([...r.p.slice(0, -1), nuevo]) }), true;
    }

    if (ruta_m === 'POST /api/archivos/mover' || ruta_m === 'POST /api/archivos/borrar') {
      const borrar = ruta.endsWith('/borrar');
      if (!Array.isArray(cuerpo.rutas) || !cuerpo.rutas.length || cuerpo.rutas.length > 1000) return error(res, 400, 'Indica qué rutas.'), true;
      const r = resolver(res, cuerpo.fuente, borrar ? '/' : cuerpo.destino, { escribir: true });
      if (!r) return true;
      let dest, papelera = null;
      if (borrar) { const pp = papeleraDe(r.f); dest = pp.nodo; papelera = pp.ruta; } else {
        if (r.nodo.tipo !== 'carpeta') return error(res, 400, 'El destino no es una carpeta.'), true;
        dest = r.nodo;
      }
      const hechos = [], fallos = [];
      for (const ru of cuerpo.rutas) {
        const p = partes(ru);
        const falla = (e) => fallos.push({ ruta: String(ru), error: e });
        if (p === 400 || p === 403 || !p.length) { falla(p === 403 ? 'Fuera de la fuente.' : 'Ruta no válida.'); continue; }
        if (p[0] === PAPELERA) { falla('La papelera no se toca desde aquí.'); continue; }
        const n = buscar(r.f.raiz, p);
        if (!n) { falla('No existe.'); continue; }
        const nombre = p[p.length - 1];
        if (!borrar && r.p.length >= p.length && p.every((x, i) => r.p[i] === x)) { falla('No se puede mover una carpeta dentro de sí misma.'); continue; }
        let final = nombre;
        if (dest.hijos.has(final)) {
          if (!borrar) { falla(`Ya existe «${nombre}» en el destino.`); continue; }
          let i = 2; while (dest.hijos.has(`${nombre} (${i})`)) i++; final = `${nombre} (${i})`;
        }
        const padre = buscar(r.f.raiz, p.slice(0, -1));
        if (padre === dest) { falla('Ya está en esa carpeta.'); continue; }
        padre.hijos.delete(nombre);
        dest.hijos.set(final, n);
        hechos.push(unir(p));
      }
      if (borrar) return json(res, 200, { a_la_papelera: hechos, fallos, papelera }), true;
      return json(res, 200, { movidos: hechos, fallos }), true;
    }

    return error(res, 404, 'No existe esa ruta de la API.'), true;
  }

  return { apiArchivos, apartarPersonal, FUENTES, carpeta };
};
