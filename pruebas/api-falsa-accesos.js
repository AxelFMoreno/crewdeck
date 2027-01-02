/* API falsa del encargo 40 (fase 5): «Mis apps» en el menú (/api/accesos…) y avisos emergentes (/api/yo/avisos, /api/avisos/eventos, que también van por el canal único /api/eventos).
   Opciones: --accesos   «Mis apps» activo con ejemplos (Jellyfin, Mooi, Frigate que no se deja incrustar, enlaces…) y una app
                         de mentira en el puerto siguiente, que hace de intermediario (X4)
             --avisos    avisos emergentes activados para todos
             --sin-dominio-apps  abrir una app responde 409 (falta el dominio de «Mis apps»)
             --apps-con-access   abrir va por el dominio (origen compartido) y la entrada nunca llega (Cloudflare Access la corta)
   Para las pruebas: POST /api/_prueba/aviso {tipo, sala, …} manda ese aviso a quien lo tenga activado. */
'use strict';
const http = require('http');
const TIPOS = ['aprobacion', 'limite', 'pausa', 'error', 'respuesta'];

module.exports = ({ json, error, opcion, puerto, docker }) => {
  const lista = [], descartes = new Map(), prefs = new Map(), av = new Map(), orden = new Map(), subs = new Set(), pases = new Map();
  let sig = 1;
  const activo = (u) => (prefs.has(u.id) ? prefs.get(u.id) : opcion('accesos'));
  const aviso = (u) => av.get(u.id) || { activo: opcion('avisos'), tipos: [...TIPOS], sistema: false };
  const nuevo = (d) => { const a = { id: sig++, usuario: null, url: null, contenedor: null, puerto: null, ruta: '/', seguro: false, icono: null, incrustable: null, deAdmin: true, ...d }; lista.push(a); return a; };
  const admin = (u) => u.rol === 'administrador';
  const visible = (a, u) => a.usuario === null || a.usuario === u.id;
  const editable = (a, u) => a.usuario === u.id || (a.usuario === null && admin(u));
  const dir = (a, host) => (a.tipo === 'contenedor' ? `${a.seguro ? 'https' : 'http'}://${host}:${a.puerto}${a.ruta}` : a.url);
  const vista = (a, u, host) => ({ id: a.id, nombre: a.nombre, tipo: a.tipo, url: dir(a, host), contenedor: a.contenedor, puerto: a.puerto, ruta: a.ruta, seguro: a.seguro,
    icono: a.icono ? (a.icono.startsWith('/') ? a.icono : `/api/accesos/${a.id}/icono`) : null, incrustable: a.incrustable, compartido: a.usuario === null, editable: editable(a, u) });
  const deUsuario = (u) => { const o = orden.get(u.id) || [], p = (a) => { const i = o.indexOf(a.id); return i < 0 ? 1e6 + a.id : i; }; return lista.filter((a) => visible(a, u)).sort((a, b) => p(a) - p(b)); };

  if (opcion('accesos')) {
    nuevo({ nombre: 'Jellyfin', tipo: 'contenedor', contenedor: 'jellyfin', puerto: 8096, incrustable: true });
    nuevo({ nombre: 'Mooi', tipo: 'contenedor', contenedor: 'mooi-web', puerto: 8090, icono: '/api/tienda/apps/1/mooi/icono' });
    nuevo({ nombre: 'Frigate', tipo: 'contenedor', contenedor: 'frigate', puerto: 5000, incrustable: false });
    nuevo({ nombre: 'Router', tipo: 'local', url: 'http://192.168.0.1/', incrustable: true });
    nuevo({ nombre: 'Documentación', tipo: 'externo', url: 'https://example.com/docs', incrustable: true });
    // La app de mentira: lo que el intermediario enseñaría dentro de la ventana.
    http.createServer((req, res) => {
      const c = new URL(req.url, 'http://x').searchParams.get('c'), n = pases.get(c);
      pases.delete(c); // un solo uso, como el de verdad
      res.writeHead(n ? 200 : 403, { 'Content-Type': 'text/html; charset=utf-8' });
      res.end(n ? `<!doctype html><meta name="viewport" content="width=device-width"><style>body{font:16px system-ui;margin:0;background:#10151c;color:#dfe7ef}header{padding:16px 20px;background:#1a2330;font-weight:600}main{padding:20px;display:grid;grid-template-columns:repeat(auto-fill,minmax(130px,1fr));gap:14px}i{height:170px;border-radius:10px;background:linear-gradient(160deg,#2b6cb0,#553c9a)}i:nth-child(3n){background:linear-gradient(160deg,#b7791f,#702459)}i:nth-child(4n){background:linear-gradient(160deg,#2f855a,#234e52)}</style><header>${n} (app de mentira)</header><main>${'<i></i>'.repeat(14)}</main>` : 'Pase caducado');
    }).on('error', () => { /* puerto ocupado: la ventana queda en blanco */ }).listen(puerto + 1);
  }

  const DE_CASA = /^(localhost|[\w-]+|[\w.-]+\.(local|lan|home|internal)|10\.[\d.]+|127\.[\d.]+|192\.168\.[\d.]+|172\.(1[6-9]|2\d|3[01])\.[\d.]+)$/i;
  function validar(p, antes) {
    const v = { ...(antes || { ruta: '/', seguro: false, icono: null, url: null, contenedor: null, puerto: null }) };
    if (p.nombre !== undefined) v.nombre = String(p.nombre).trim().slice(0, 40);
    if (!v.nombre) return 'Ponle un nombre';
    if (p.tipo !== undefined) v.tipo = p.tipo;
    if (!['contenedor', 'local', 'externo'].includes(v.tipo)) return 'Tipo no válido (contenedor, local o externo)';
    if (p.icono !== undefined) v.icono = p.icono ? String(p.icono).trim() : null;
    if (v.icono && !/^(https?:\/\/[^\s/]+|\/api\/tienda\/apps\/)/.test(v.icono)) return 'El icono debe ser una dirección http(s)';
    if (v.tipo === 'contenedor') {
      v.url = null;
      if (p.contenedor !== undefined) v.contenedor = p.contenedor;
      if (!/^[\w.-]{1,128}$/.test(v.contenedor || '')) return 'Contenedor no válido';
      if (p.puerto !== undefined) v.puerto = p.puerto;
      if (!Number.isInteger(v.puerto) || v.puerto < 1 || v.puerto > 65535) return 'Puerto no válido';
      if (p.ruta !== undefined) v.ruta = p.ruta;
      if (!/^\/\S*$/.test(v.ruta)) return 'La ruta empieza por / y no lleva espacios';
      if (p.seguro !== undefined) v.seguro = !!p.seguro;
    } else {
      v.contenedor = null; v.puerto = null; v.ruta = '/';
      if (p.url !== undefined) v.url = String(p.url).trim();
      const m = /^https?:\/\/([^\s/:@\\]+)(:\d+)?(\/\S*)?$/.exec(v.url || '');
      if (!m) return 'La dirección empieza por http:// o https://';
      if (v.tipo === 'local' && !DE_CASA.test(m[1])) return 'Esa dirección no es de la red de casa: guárdala como enlace externo';
      v.seguro = v.url.startsWith('https://');
    }
    return v;
  }
  const guardar = (v, u, compartido) => nuevo({ ...v, id: sig++, usuario: compartido ? null : u.id, deAdmin: compartido || admin(u), incrustable: null });
  const emitirAviso = (d) => { for (const s of subs) { const p = aviso(s.u); if (p.activo && p.tipos.includes(d.tipo)) s.res.write(`event: aviso\ndata: ${JSON.stringify(admin(s.u) ? d : { ...d, aprobacion: null })}\n\n`); } };

  function suscribirAvisos(req, res, u) { const s = { u, res }; subs.add(s); req.on('close', () => subs.delete(s)); }
  async function apiAccesos(req, res, ruta, m, cuerpo, yo) {
    const fin = (c, d) => (json(res, c, d), true), mal = (c, t) => (error(res, c, t), true);
    if (!/^\/api\/(accesos|yo\/avisos|avisos\/eventos|_prueba\/aviso)/.test(ruta)) return false;
    if (!yo) return mal(401, 'Inicia sesión.');
    const host = String(req.headers.host || 'localhost').replace(/:\d+$/, '');
    if (ruta === '/api/_prueba/aviso' && m === 'POST') { emitirAviso(cuerpo); return fin(200, { suscritos: subs.size }); }
    if (ruta === '/api/yo/avisos') {
      if (m === 'GET') return fin(200, { ...aviso(yo), disponibles: TIPOS });
      if (m !== 'PUT') return mal(405, 'Método no permitido.');
      if (cuerpo.tipos && cuerpo.tipos.some((t) => !TIPOS.includes(t))) return mal(400, 'Tipo de aviso no válido');
      const p = { ...aviso(yo) };
      for (const k of ['activo', 'tipos', 'sistema']) if (cuerpo[k] !== undefined) p[k] = cuerpo[k];
      av.set(yo.id, p);
      return fin(200, p);
    }
    if (ruta === '/api/avisos/eventos') {
      res.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache', Connection: 'keep-alive' });
      res.write(': hola\n\n');
      suscribirAvisos(req, res, yo);
      const latido = setInterval(() => res.write(': latido\n\n'), 15000);
      req.on('close', () => clearInterval(latido));
      return true;
    }
    if (ruta === '/api/accesos') {
      if (m === 'GET') return fin(200, { activo: activo(yo), accesos: deUsuario(yo).map((a) => vista(a, yo, host)) });
      if (m !== 'POST') return mal(405, 'Método no permitido.');
      if (cuerpo.compartido && !admin(yo)) return mal(403, 'Solo un administrador comparte accesos con la casa');
      const v = validar(cuerpo, null);
      return typeof v === 'string' ? mal(400, v) : fin(201, vista(guardar(v, yo, !!cuerpo.compartido), yo, host));
    }
    if (ruta === '/api/accesos/ajustes' && m === 'PUT') { prefs.set(yo.id, !!cuerpo.activo); return fin(200, { activo: !!cuerpo.activo }); }
    if (ruta === '/api/accesos/orden' && m === 'PUT') { orden.set(yo.id, (cuerpo.ids || []).map(Number)); return fin(200, { ids: deUsuario(yo).map((a) => a.id) }); }
    if (ruta === '/api/accesos/desde-docker' && m === 'POST') {
      if (!admin(yo)) return mal(403, 'Esto solo lo puede hacer un administrador');
      const c = (docker.C || []).find((x) => x.nombre === cuerpo.contenedor || x.id === cuerpo.contenedor);
      if (!c) return mal(404, 'Ese contenedor no existe');
      const ps = [...new Set((c.puertos || []).filter((p) => p.publico && p.ip !== '::1').map((p) => Number(p.publico)))];
      if (!ps.length) return mal(400, 'Ese contenedor no publica ningún puerto: no se puede abrir desde el navegador');
      const v = validar({ nombre: cuerpo.nombre || c.servicio || c.nombre, tipo: 'contenedor', contenedor: c.nombre, puerto: cuerpo.puerto || ps[0], icono: /^\/api\/tienda/.test(c.icono || '') ? c.icono : null }, null);
      return typeof v === 'string' ? mal(400, v) : fin(201, { acceso: vista(guardar(v, yo, !!cuerpo.compartido), yo, host), puertos: ps });
    }
    // «Mi router» (encargo 60): --router (la puerta 192.168.0.1 responde), --router-mudo (no responde); sin ellos, no hay puerta.
    if (ruta.startsWith('/api/accesos/router')) {
      if (!admin(yo)) return mal(403, 'Esto solo lo puede hacer un administrador');
      if (!opcion('router') && !opcion('router-mudo')) return ruta === '/api/accesos/router' && m === 'GET' ? fin(200, { puerta: null }) : mal(404, 'No se encontró la puerta de enlace de la red');
      const P = '192.168.0.1', url = 'http://192.168.0.1';
      const ya = lista.some((x) => visible(x, yo) && x.tipo === 'local' && /^https?:\/\/192\.168\.0\.1([:/]|$)/.test(x.url || ''));
      if (ruta === '/api/accesos/router' && m === 'GET') return fin(200, { puerta: P, url, responde: opcion('router'), ya, descartado: descartes.get(yo.id) === P });
      if (ruta === '/api/accesos/router/descartar' && m === 'POST') { descartes.set(yo.id, P); return fin(200, { descartado: P }); }
      if (ruta === '/api/accesos/router' && m === 'POST') {
        if (ya) return mal(409, 'Tu router ya está en Mis apps');
        if (!opcion('router')) return mal(502, `El router (${P}) no responde por la web: quizá su página está apagada o usa otro puerto. Añádelo a mano en Ajustes → Mis apps.`);
        const a = guardar({ nombre: 'Mi router', tipo: 'local', url, ruta: '/', seguro: false, icono: null, contenedor: null, puerto: null }, yo, !!cuerpo.compartido);
        prefs.set(yo.id, true);
        return fin(201, vista(a, yo, host));
      }
      return mal(405, 'Método no permitido.');
    }
    if (/^\/api\/accesos\/entrada\/[\w-]+$/.test(ruta) && m === 'GET') return fin(200, { usada: false, pendiente: true });
    const r = /^\/api\/accesos\/(\d+)(?:\/(icono|comprobar|abrir))?$/.exec(ruta);
    if (!r) return mal(404, 'No existe esa ruta de la API.');
    const a = lista.find((x) => x.id === Number(r[1]) && visible(x, yo));
    if (!a) return mal(r[2] === 'abrir' ? 403 : 404, r[2] === 'abrir' ? 'Esa app no existe o no es tuya' : 'Ese acceso no existe');
    if (r[2] === 'icono') return mal(404, 'Sin icono');
    if (r[2] === 'comprobar') {
      if (!admin(yo) && a.usuario !== null) return fin(200, { incrustable: a.incrustable, responde: null });
      const responde = !/apagad/i.test(a.nombre);
      if (responde && a.incrustable === null) a.incrustable = !/frigate|grafana/i.test(a.contenedor || a.url || '');
      return fin(200, { incrustable: responde ? a.incrustable : null, responde });
    }
    if (r[2] === 'abrir') {
      if (m !== 'POST') return mal(405, 'Método no permitido.');
      if (!a.deAdmin) return mal(403, 'Solo se abren por Crewdeck las apps que fijó un administrador');
      if (a.seguro) return mal(403, 'Esta app usa https: ábrela en una pestaña nueva');
      if (a.tipo === 'externo') return mal(403, 'Los enlaces externos se abren en una pestaña nueva');
      if (opcion('sin-dominio-apps')) return mal(409, 'Para abrir apps por el dominio falta el dominio de «Mis apps» (Ajustes → Acceso desde fuera)');
      const c = Math.random().toString(36).slice(2);
      pases.set(c, a.nombre);
      // Mooi recibe un puerto que ya tuvo una app quitada (no quedaban nuevos): la web avisa.
      if (opcion('apps-con-access')) return fin(200, { url: `http://127.0.0.1:${puerto + 1}/_crewdeck/entrar?c=${c}`, aislada: false, heredado: false, entrada: 'h-' + c });
      return fin(200, { url: `http://${host}:${puerto + 1}/_crewdeck/entrar?c=${c}`, aislada: true, heredado: a.nombre === 'Mooi' });
    }
    if (!editable(a, yo)) return mal(403, 'Solo un administrador cambia los accesos compartidos');
    if (m === 'DELETE') { lista.splice(lista.indexOf(a), 1); return fin(200, { quitado: a.id }); }
    if (m !== 'PUT') return mal(405, 'Método no permitido.');
    if (cuerpo.compartido !== undefined) return mal(400, 'Para compartirlo o dejar de compartirlo, crea otro');
    const v = validar(cuerpo, a);
    if (typeof v === 'string') return mal(400, v);
    const antes = dir(a, host);
    Object.assign(a, v);
    if (dir(a, host) !== antes) a.incrustable = null;
    return fin(200, vista(a, yo, host));
  }
  return { apiAccesos, emitirAviso, suscribirAvisos };
};
