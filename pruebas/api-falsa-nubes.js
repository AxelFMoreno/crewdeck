/* Nubes y copias (encargo 53) en la API falsa.
   --nubes: rclone instalado y dos nubes (un Drive montado y un S3). --sin-rclone: rclone sin instalar (lo instala
   POST /api/instalar/rclone, en api-falsa-tunel.js).
   OAuth: el enlace es de mentira; la dirección pegada vale si lleva code=bueno.
   Copias: avanzan solas (25 % cada 400 ms) y luego se comprueban. Un origen con «diferencias» termina con diferencias;
   con «falla», falla; con «lenta», no avanza (para cancelar). */
module.exports = function ({ json, error, opcion, fuentes, carpeta }) {
  const ahora = () => Math.floor(Date.now() / 1000);
  const N = { lista: [], sig: 1, oauth: null, listo: null, copias: [], sigc: 1, rc: { instalado: !opcion('sin-rclone') } };
  const rcAhora = () => { if (global.CREWDECK_INSTALADO && global.CREWDECK_INSTALADO.rclone) N.rc.instalado = true; return N.rc; };
  const TIPOS = ['drive', 'onedrive', 'dropbox', 's3', 'webdav'];
  const fuenteDe = (n) => ({ id: `nube:${n.id}`, nombre: n.nombre, tipo: 'nube', ruta: `/mnt/crewdeck/.nubes/${n.id}`, existe: true, escritura: true, total: null, libre: null, raiz: carpeta({ Documentos: carpeta({}), Fotos: carpeta({}) }) });
  const ponerFuente = (n) => {
    const i = fuentes.findIndex((f) => f.id === `nube:${n.id}`);
    if (n.montada && i < 0) fuentes.push(fuenteDe(n));
    if (!n.montada && i >= 0) fuentes.splice(i, 1);
  };
  const crear = (nombre, tipo, ajustes, extra = {}) => {
    const n = { id: N.sig++, nombre, tipo, ajustes, montar: false, montada: false, comprobada: ahora() - 600, error: null, espacio: tipo === 's3' ? null : { total: 15 * 2 ** 30, usado: 5 * 2 ** 30, libre: 10 * 2 ** 30 }, usada_por: [], ...extra };
    N.lista.push(n); ponerFuente(n); return n;
  };
  if (opcion('nubes')) {
    crear('Mi Drive', 'drive', { carpeta: '' }, { montar: true, montada: true });
    crear('Backblaze', 's3', { endpoint: 's3.us-west-004.backblazeb2.com', bucket: 'mis-datos', prefijo: 'casa', region: '' });
  }
  const ver = (n) => ({ ...n, fuente: `nube:${n.id}`, usada_por: n.usada_por });
  const nube = (id) => N.lista.find((x) => x.id === id);
  const valida = (t, a) => {
    if (t === 's3' && !/^[a-z0-9.-]{3,63}$/.test(a.bucket || '')) return 'El bucket va en minúsculas, con números, guiones o puntos (de 3 a 63)';
    if (t === 's3' && !a.endpoint) return 'Escribe el endpoint de tu S3 (por ejemplo s3.us-west-004.backblazeb2.com)';
    if (t === 'webdav' && !/^https:\/\//.test(a.url || '') && !/^http:\/\/(192\.168\.|10\.|localhost)/.test(a.url || '')) return 'Por internet, el WebDAV va con https://';
    return '';
  };
  const limpio = (t, a) => (t === 's3' ? { endpoint: a.endpoint, bucket: a.bucket, prefijo: a.prefijo || '', region: a.region || '' } : t === 'webdav' ? { url: a.url, proveedor: a.proveedor || 'other', usuario: a.usuario || '', carpeta: a.carpeta || '' } : { carpeta: a.carpeta || '' });
  const texto = (l) => {
    const base = l.fuente.startsWith('nube:') ? (nube(Number(l.fuente.slice(5))) || { nombre: 'nube quitada' }).nombre : l.fuente.split(':')[1];
    return [base, (l.ruta || '').replace(/^\/+|\/+$/g, ''), l.subcarpeta || ''].filter(Boolean).join('/');
  };
  const corre = (c) => ['en_curso', 'comprobando', 'borrando'].includes(c.estado);
  function avanzar() {
    for (const c of N.copias.filter(corre)) {
      if (/lenta/.test(c.origen.ruta)) continue;
      if (c.estado === 'comprobando') {
        c.fin = ahora();
        if (/diferencias/.test(c.origen.ruta)) Object.assign(c, { estado: 'con_diferencias', error: '2 diferencias al comprobar', diferencias: ['Distinto: a.jpg', 'Falta en el destino: b/c.txt'] });
        else Object.assign(c, { estado: 'bien' });
        continue;
      }
      c.bytes = Math.min(c.total_bytes, c.bytes + c.total_bytes / 4); c.archivos = Math.round(c.total_archivos * c.bytes / c.total_bytes);
      if (/falla/.test(c.origen.ruta) && c.bytes >= c.total_bytes / 2) { Object.assign(c, { estado: 'fallo', error: 'b.jpg: Failed to copy: permission denied', errores: 1, fin: ahora() }); continue; }
      if (c.bytes >= c.total_bytes) c.estado = 'comprobando';
    }
  }
  setInterval(avanzar, 400).unref();
  async function apiNubes(req, res, ruta, m, b, yo, exigir) {
    b = b || {};
    if (!/^\/api\/(nubes|copias)(\/|$)/.test(ruta)) return false;
    if (!yo) return error(res, 401, 'Inicia sesión'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
    const sinRclone = () => !rcAhora().instalado && (error(res, 409, 'Falta rclone en este servidor: instálalo con el botón «Instalar rclone» de la página Nubes'), true);
    if (ruta === '/api/nubes' && m === 'GET') {
      const rc = rcAhora();
      return json(res, 200, { rclone: rc.instalado ? { instalado: true, version: 'v1.68.2' } : { instalado: false, version: null }, nubes: N.lista.map(ver) }), true;
    }
    if (ruta === '/api/nubes/oauth' && m === 'POST') {
      if (sinRclone()) return true;
      if (!['drive', 'onedrive', 'dropbox'].includes(b.tipo)) return error(res, 400, 'Esa nube no se conecta así'), true;
      const ci = String(b.cliente_id || '').trim(), cs = String(b.cliente_secreto || '').trim();
      if ((ci || cs) && b.tipo !== 'drive') return error(res, 400, 'El ID de cliente propio solo se usa con Google Drive'), true;
      if ((ci || cs) && !/^[A-Za-z0-9_-]+\.apps\.googleusercontent\.com$/.test(ci)) return error(res, 400, 'El ID de cliente termina en .apps.googleusercontent.com (cópialo de Google Cloud → Credenciales)'), true;
      if (ci && !/^[A-Za-z0-9_-]{10,100}$/.test(cs)) return error(res, 400, 'Falta el secreto del cliente (empieza por GOCSPX-, en la misma ficha de Google Cloud)'), true;
      N.oauth = { tipo: b.tipo, estado: 'e' + Date.now(), cliente: ci || null };
      N.ultimoCliente = ci || null;
      return json(res, 200, { enlace: `https://cuentas.ejemplo/${b.tipo}/oauth?state=${N.oauth.estado}${ci ? `&client_id=${encodeURIComponent(ci)}` : ''}`, tipo: b.tipo, espera_seg: 600 }), true;
    }
    if (ruta === '/api/nubes/oauth' && m === 'DELETE') { N.oauth = null; return json(res, 200, { ok: true }), true; }
    if (ruta === '/api/nubes/oauth/terminar' && m === 'POST') {
      const d = String(b.direccion || '').trim();
      if (!/^http:\/\/(127\.0\.0\.1|localhost):53682\/?\?.*state=.*(code|error)=/.test(d)) return error(res, 400, 'Pega la dirección completa de la página que no abrió: empieza por http://127.0.0.1:53682/ y lleva «code=»'), true;
      if (!N.oauth) return error(res, 409, 'No hay ninguna conexión esperando: vuelve a empezar'), true;
      const t = N.oauth.tipo; N.oauth = null;
      if (!/code=bueno/.test(d)) return error(res, 502, 'La cuenta no dio permiso (o el enlace ya se usó): vuelve a empezar'), true;
      N.listo = t;
      return json(res, 200, { listo: true, tipo: t }), true;
    }
    if (ruta === '/api/nubes' && m === 'POST') {
      if (!exigir(b.mi_contrasena)) return error(res, b.mi_contrasena ? 403 : 428, b.mi_contrasena ? 'La contraseña actual no es correcta' : 'Escribe tu contraseña'), true;
      if (sinRclone()) return true;
      const nombre = String(b.nombre || '').trim();
      if (!nombre || nombre.length > 40) return error(res, 400, 'Ponle un nombre (hasta 40 caracteres)'), true;
      if (!TIPOS.includes(b.tipo)) return error(res, 400, 'Tipo de nube no válido'), true;
      const a = b.ajustes || {}, k = b.claves || {}, mal = valida(b.tipo, a);
      if (mal) return error(res, 400, mal), true;
      if (b.tipo === 's3' && (!k.access_key || !k.secret)) return error(res, 400, 'Faltan la clave de acceso y la secreta'), true;
      if (b.tipo === 's3' && k.secret === 'mala') return error(res, 400, 'No se pudo conectar: AccessDenied: Access Denied status code: 403'), true;
      if (['drive', 'onedrive', 'dropbox'].includes(b.tipo)) {
        if (N.listo !== b.tipo) return error(res, 400, 'Primero conecta tu cuenta'), true;
        N.listo = null;
      }
      if (N.lista.some((x) => x.nombre === nombre)) return error(res, 409, 'Ya hay una nube con ese nombre'), true;
      const n = crear(nombre, b.tipo, limpio(b.tipo, a), { comprobada: ahora() });
      return json(res, 201, ver(n)), true;
    }
    let mm = ruta.match(/^\/api\/nubes\/(\d+)(\/comprobar|\/montaje)?$/);
    if (mm) {
      const n = nube(Number(mm[1]));
      if (!n) return error(res, 404, 'Esa nube no existe'), true;
      if (mm[2] === '/comprobar' && m === 'POST') { n.comprobada = ahora(); n.error = n.ajustes.bucket === 'rota' ? 'Forbidden' : null; return json(res, 200, ver(n)), true; }
      if (mm[2] === '/montaje' && m === 'PUT') {
        if (opcion('sin-ayudante')) return error(res, 409, 'El ayudante del sistema no está en marcha'), true;
        n.montar = n.montada = !!b.montar; ponerFuente(n); return json(res, 200, ver(n)), true;
      }
      if (!mm[2] && (m === 'PUT' || m === 'DELETE')) {
        if (!exigir(b.mi_contrasena)) return error(res, b.mi_contrasena ? 403 : 428, b.mi_contrasena ? 'La contraseña actual no es correcta' : 'Escribe tu contraseña'), true;
        if (m === 'DELETE') {
          if (n.usada_por.length) return error(res, 409, `La usa la receta de respaldo «${n.usada_por.join('», «')}»: quítala o cámbiala primero`), true;
          N.lista = N.lista.filter((x) => x !== n); n.montada = false; ponerFuente(n);
          return json(res, 200, { ok: true }), true;
        }
        const nombre = String(b.nombre || '').trim() || n.nombre;
        if (N.lista.some((x) => x !== n && x.nombre === nombre)) return error(res, 409, 'Ya hay una nube con ese nombre'), true;
        if (b.ajustes) { const mal = valida(n.tipo, b.ajustes); if (mal) return error(res, 400, mal), true; n.ajustes = limpio(n.tipo, b.ajustes); }
        n.nombre = nombre; n.error = (b.claves || {}).secret === 'mala' ? 'AccessDenied: Access Denied status code: 403' : null;
        const f = fuentes.find((x) => x.id === `nube:${n.id}`); if (f) f.nombre = nombre;
        return json(res, 200, ver(n)), true;
      }
      return error(res, 405, 'Método no permitido'), true;
    }
    if (ruta === '/api/copias' && m === 'GET') return json(res, 200, { copias: [...N.copias].reverse().map(({ registro, ...x }) => x), max_a_la_vez: 2 }), true;
    if (ruta === '/api/copias' && m === 'POST') {
      if (sinRclone()) return true;
      const o = b.origen || {}, d = b.destino || {};
      if (!['copiar', 'migrar'].includes(b.modo)) return error(res, 400, 'Elige copiar o migrar'), true;
      if ([o.ruta, d.ruta].some((r) => String(r || '').split('/').includes('..'))) return error(res, 400, 'Ruta no válida'), true;
      if (o.fuente === d.fuente && (d.ruta || '').replace(/\/+$/, '').startsWith((o.ruta || '').replace(/\/+$/, ''))) return error(res, 400, 'El destino no puede estar dentro del origen (ni al revés)'), true;
      if (N.copias.filter(corre).length >= 2) return error(res, 409, 'Ya hay 2 copias en marcha: espera a que termine una'), true;
      const c = { id: N.sigc++, origen: o, destino: d, modo: b.modo, estado: 'en_curso', por: yo.usuario, creada: ahora(), fin: null, bytes: 0, total_bytes: 40 * 2 ** 20, archivos: 0, total_archivos: 12, velocidad: 2 * 2 ** 20, errores: 0, diferencias: [], error: null, registro: '' };
      c.origen_texto = texto(o); c.destino_texto = texto(d);
      N.copias.push(c);
      return json(res, 201, c), true;
    }
    mm = ruta.match(/^\/api\/copias\/(\d+)$/);
    if (mm) {
      const c = N.copias.find((x) => x.id === Number(mm[1]));
      if (!c) return error(res, 404, 'Esa copia no existe'), true;
      if (m === 'GET') return json(res, 200, c), true;
      if (m === 'DELETE') {
        if (corre(c)) { Object.assign(c, { estado: 'cancelada', fin: ahora() }); return json(res, 200, { cancelando: true }), true; }
        N.copias = N.copias.filter((x) => x !== c);
        return json(res, 200, { ok: true }), true;
      }
    }
    return error(res, 404, 'No existe'), true;
  }
  return { apiNubes, posibles: () => N.lista.map((n) => ({ id: n.id, nombre: n.nombre, tipo: n.tipo })), nube, N };
};
