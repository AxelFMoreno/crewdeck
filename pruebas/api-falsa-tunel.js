/* API falsa del encargo 42 (X4): acceso desde fuera con un túnel de Cloudflare (/api/tunel…).
   Opciones: --sin-cloudflared      falta instalarlo (POST /api/_prueba/tunel {instalado: true} lo «instala»)
             --tunel                encendido y con Cloudflare Access en los dos dominios
             --tunel-abierto        encendido, sin dominio de apps y sin Access
             --tunel-sin-conexion   encendido, pero no conecta con Cloudflare
             --tunel-caido          el ayudante no está en marcha (503)
             --tunel-pwa            los tres dominios (panel, chat y «Mis apps»); --pwa: PWA activada
   Un dominio con «abierto», «roto» o «mudo» da ese resultado al comprobar; los demás salen protegidos.
   Como en el núcleo, al cambiar o apagar el túnel se conservan los dominios y lo último que se comprobó. */
'use strict';
module.exports = ({ json, error, opcion, puerto, instalado = () => {} }) => {
  const INS = {};
  const ahora = () => Math.floor(Date.now() / 1000);
  const T = { instalado: !opcion('sin-cloudflared'), activo: false, configurado: false, conectado: false, dominio: null, dominio_apps: null, dominio_chat: null, access: null, caido: opcion('tunel-caido') };
  const access = (d) => {
    const [codigo, estado, texto] = /roto/.test(d) ? [502, 'sin_destino', 'Cloudflare responde pero no llega a Crewdeck (502): revisa que el dominio apunte a la dirección que indica Crewdeck']
      : /mudo/.test(d) ? [0, 'sin_respuesta', `${d} no responde desde aquí: revisa que el túnel esté conectado y que el dominio apunte a él en Cloudflare`]
        : /abierto/.test(d) ? [200, 'abierto', `${d} se abre sin Cloudflare Access: cualquiera en internet llega a la pantalla de inicio de sesión. Recomendado: crea una aplicación de Access para este dominio`]
          : [302, 'protegido', `${d} está protegido por Cloudflare Access: solo entran los correos que permitiste`];
    return { dominio: d, codigo, estado, texto };
  };
  const comprobar = () => { T.access = { ...(T.dominio ? { panel: access(T.dominio) } : {}), ...(T.dominio_apps ? { apps: access(T.dominio_apps) } : {}), ...(T.dominio_chat ? { chat: access(T.dominio_chat) } : {}), comprobado: ahora() }; return T.access; };
  const encender = (d, a, conectado = true, c = T.dominio_chat) => Object.assign(T, { activo: true, configurado: true, conectado, dominio: d, dominio_apps: a, dominio_chat: c || null });
  if (opcion('tunel')) { encender('crewdeck.midominio.com', 'apps.midominio.com'); comprobar().comprobado -= 7200; }
  if (opcion('tunel-abierto')) { encender('abierto.midominio.com', ''); comprobar(); }
  // --tunel-chat: solo el chat publicado (encargo 52).
  if (opcion('tunel-chat')) { encender('', '', true, 'chat.midominio.com'); comprobar(); }
  // --tunel-pwa: los tres dominios (panel, chat y «Mis apps»), lo que pide la PWA.
  if (opcion('tunel-pwa')) { encender('crewdeck.midominio.com', 'apps.midominio.com', true, 'chat.midominio.com'); comprobar(); }
  // PWA y Web Push (ene-2027): como el núcleo, activarla exige los tres dominios.
  const PWA = { pedida: opcion('pwa') }, PUSH = [];
  const VAPID = require('crypto').createECDH('prime256v1'); VAPID.generateKeys();
  const pwaVer = () => { const faltan = [['panel', T.dominio], ['chat', T.dominio_chat], ['apps', T.dominio_apps]].filter((x) => !x[1]).map((x) => x[0]);
    return { activa: PWA.pedida && !faltan.length, pedida: PWA.pedida, dominios: { panel: T.dominio || null, chat: T.dominio_chat || null, apps: T.dominio_apps || null }, faltan, push: true }; };
  if (opcion('tunel-sin-conexion')) encender('crewdeck.midominio.com', 'apps.midominio.com', false);
  const limpio = (d) => String(d || '').trim().replace(/^https:\/\//, '').replace(/\/+$/, '').toLowerCase();
  const vale = (d) => d.includes('.') && d.split('.').every((p) => /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(p));
  function tokenMal(t) {
    if (t.length < 80 || t.length > 600 || !/^[\w+/=-]+$/.test(t)) return 'Eso no parece un token de túnel: cópialo entero desde Cloudflare (la parte larga tras «--token»)';
    try { const v = JSON.parse(Buffer.from(t, 'base64').toString()); return typeof v.t === 'string' && v.t.length === 36 && v.a && v.s ? '' : 'El token no es de un túnel de Cloudflare'; } catch (e) { return 'El token no se puede leer: cópialo de nuevo'; }
  }
  async function apiTunel(req, res, ruta, m, b, yo, exigir) {
    b = b || {};
    if (ruta === '/api/_prueba/tunel') return Object.assign(T, b), json(res, 200, { ok: true }), true;
    if (ruta === '/api/pwa' || ruta.startsWith('/api/push/') || ruta === '/api/_prueba/push') {
      if (!yo) return error(res, 401, 'Inicia sesión'), true;
      if (ruta === '/api/pwa' && m === 'GET') return json(res, 200, pwaVer()), true;
      if (ruta === '/api/pwa' && m === 'PUT') {
        if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador'), true;
        if (b.activa && pwaVer().faltan.length) return error(res, 400, `Para instalar Crewdeck como app hacen falta los tres dominios del túnel. Falta ${pwaVer().faltan.join(', ')}.`), true;
        PWA.pedida = !!b.activa; return json(res, 200, pwaVer()), true;
      }
      if (ruta === '/api/push/clave' && m === 'GET') return json(res, 200, { clave: VAPID.getPublicKey().toString('base64url') }), true;
      if (ruta === '/api/push/suscripcion' && m === 'POST') {
        if (!/^https:\/\/([a-z0-9-]+\.)*(fcm\.googleapis\.com|push\.services\.mozilla\.com|push\.apple\.com|notify\.windows\.com)\//.test(b.endpoint || '')) return error(res, 400, 'Esa dirección de notificaciones no es de un navegador conocido'), true;
        const i = PUSH.findIndex((x) => x.endpoint === b.endpoint); if (i >= 0) PUSH.splice(i, 1);
        PUSH.push({ usuario: yo.id, ...b }); return json(res, 200, { ok: true }), true;
      }
      if (ruta === '/api/push/suscripcion' && m === 'DELETE') { const i = PUSH.findIndex((x) => x.endpoint === b.endpoint && x.usuario === yo.id); if (i >= 0) PUSH.splice(i, 1); return json(res, 200, { ok: true, quitadas: i >= 0 ? 1 : 0 }), true; }
      if (ruta === '/api/push/probar' && m === 'POST') { const n = PUSH.filter((x) => x.usuario === yo.id).length; return n ? json(res, 200, { enviadas: n, dispositivos: n }) : error(res, 404, 'Este usuario no tiene dispositivos con notificaciones'), true; }
      if (ruta === '/api/_prueba/push') return json(res, 200, PUSH), true;
    }
    // «Cero terminal»: instalar con un botón (POST /api/instalar/{que}); tarda una consulta y, con --instalar-falla, da error.
    const ins = /^\/api\/instalar\/(cloudflared|vms|ups|ssh|rclone|nfs|red|syncthing|tailscale)$/.exec(ruta);
    if (ins) {
      if (!yo) return error(res, 401, 'Inicia sesión'), true;
      if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
      if (m === 'POST') {
        if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
        INS[ins[1]] = 1;
        return json(res, 200, { fase: 'instalando' }), true;
      }
      if (INS[ins[1]] === undefined) return json(res, 200, { fase: 'nada' }), true;
      if (INS[ins[1]]-- > 0) return json(res, 200, { fase: 'instalando' }), true;
      if (opcion('instalar-falla')) return json(res, 200, { fase: 'error', error: 'No se pudo leer la lista de paquetes' }), true;
      instalado(ins[1]);
      if (ins[1] === 'cloudflared') T.instalado = true;
      return json(res, 200, { fase: 'hecho' }), true;
    }
    if (!/^\/api\/tunel(\/|$)/.test(ruta)) return false;
    if (!yo) return error(res, 401, 'Inicia sesión'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
    if (ruta === '/api/tunel/comprobar' && m === 'POST') {
      if (!T.dominio && !T.dominio_chat) return error(res, 409, 'Primero activa el acceso desde fuera'), true;
      return json(res, 200, comprobar()), true;
    }
    if (ruta === '/api/tunel/automatico' && m === 'POST') {
      // Encargo 65: token de API «cf-bueno…» (40 caracteres) vale; «cf-sinpermiso…» no tiene permiso; un dominio «ocupado.» ya tiene DNS.
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      const tk = String(b.api_token || '').trim(), d = limpio(b.dominio), a = limpio(b.dominio_apps), c = limpio(b.dominio_chat);
      if (!/^[A-Za-z0-9_-]{30,200}$/.test(tk)) return error(res, 400, 'Eso no parece un token de API de Cloudflare: créalo en Mi perfil → Tokens de API y cópialo entero'), true;
      if (!(d === '' && c) && !vale(d)) return error(res, 400, 'Escribe el dominio tal cual lo pusiste en Cloudflare (por ejemplo crewdeck.midominio.com), o solo el del chat'), true;
      await new Promise((r) => setTimeout(r, 300));
      if (tk.startsWith('cfsinpermiso')) return error(res, 502, 'El token no tiene permiso para esto: necesita Cuenta → Cloudflare Tunnel: Editar y Zona → DNS: Editar'), true;
      const ocupado = [d, a, c].find((x) => x && x.startsWith('ocupado.'));
      if (ocupado) return error(res, 502, `${ocupado} ya tiene un registro DNS en Cloudflare que no es de un túnel: bórralo allí o elige otro nombre`), true;
      T.automatico = { d, a, c };
      encender(d, a, true, c);
      return json(res, 200, { activo: true, conectado: T.conectado, conexiones: T.conectado ? 4 : 0 }), true;
    }
    if (ruta !== '/api/tunel') return error(res, 404, 'No existe'), true;
    if (T.caido) return error(res, 503, 'El ayudante de Crewdeck no está en marcha'), true;
    if (m === 'GET') {
      return json(res, 200, { instalado: T.instalado, version: T.instalado ? '2026.11.1' : null, ...(T.instalado ? {} : { instalar: 'sudo crewdeck instalar-cloudflared' }), activo: T.activo, configurado: T.configurado,
        conexiones: T.activo ? (T.conectado ? 4 : 0) : null, conectado: T.conectado, dominio: T.dominio, dominio_apps: T.dominio_apps, dominio_chat: T.dominio_chat, destino: `http://localhost:${puerto}`, destino_apps: `http://localhost:${Number(puerto) + 1}`, access: T.access }), true;
    }
    if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
    if (m === 'DELETE') { Object.assign(T, { activo: false, configurado: false, conectado: false, access: null }); return json(res, 200, { activo: false }), true; }
    if (m === 'PUT') {
      const d = limpio(b.dominio), a = limpio(b.dominio_apps), c = limpio(b.dominio_chat), t = String(b.token || '').trim();
      if (c && (!vale(c) || c === d)) return error(res, 400, 'El dominio del chat debe ser otro, tal cual lo pusiste en Cloudflare (por ejemplo chat.midominio.com)'), true;
      if (!(d === '' && c) && !vale(d)) return error(res, 400, 'Escribe el dominio tal cual lo pusiste en Cloudflare (por ejemplo crewdeck.midominio.com), o solo el del chat'), true;
      if (a && !d) return error(res, 400, '«Mis apps» por dominio se abre desde el panel: publica también el panel, o deja vacío el dominio de las apps'), true;
      if (a && (!vale(a) || a === d || a === c)) return error(res, 400, 'El dominio de «Mis apps» debe ser otro (por ejemplo apps.midominio.com)'), true;
      const mal = t ? tokenMal(t) : T.configurado ? '' : 'Pega el token del túnel (en Cloudflare: Networks → Tunnels → tu túnel)';
      if (mal) return error(res, 400, mal), true;
      if (!T.instalado) return error(res, 400, 'Falta cloudflared: instálalo con «sudo crewdeck instalar-cloudflared»'), true;
      if (d !== (T.dominio || '') || a !== (T.dominio_apps || '') || c !== (T.dominio_chat || '')) T.access = null;
      encender(d, a, !/sinred/.test(d || c), c);
      return json(res, 200, { activo: true, conectado: T.conectado, conexiones: T.conectado ? 4 : 0 }), true;
    }
    return error(res, 405, 'Método no permitido'), true;
  }
  return { apiTunel };
};
