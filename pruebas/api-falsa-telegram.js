/* API falsa del encargo 34 (E4): el bot de Telegram (/api/telegram…).
   Opciones: --telegram            el bot ya está puesto y otro administrador («claude») vinculado, si existe
             --telegram-vinculado  además, «admin» tiene su chat vinculado y con PIN
             --telegram-caido      Telegram no responde: bot null y 502 al poner un token
   Vale cualquier token con la forma del de verdad, menos los que acaban en «malo» (los rechaza «Telegram»).
   Para las pruebas: POST /api/_prueba/telegram {texto, nombre} es un mensaje que le llega al bot (/vincular 123456). */
'use strict';
module.exports = ({ json, error, opcion, usuarios }) => {
  const ahora = () => Math.floor(Date.now() / 1000);
  const T = { bot: null, chats: new Map(), codigos: new Map(), ids: new Map() };
  const BOT = { usuario: 'crew_casa_bot', nombre: 'Crewdeck de casa' };
  let sembrado = false;
  function sembrar() {
    if (sembrado || !usuarios().length) return;
    sembrado = true;
    if (!opcion('telegram') && !opcion('telegram-vinculado')) return;
    T.bot = BOT;
    const ad = usuarios().filter((u) => u.rol === 'administrador');
    const yo = ad.find((u) => u.usuario === 'admin'), otro = ad.find((u) => u !== yo);
    if (otro) T.chats.set(otro.id, { telegram: 'Claude @claude_casa', pin: false, vinculado: ahora() - 9 * 86400 });
    if (yo && opcion('telegram-vinculado')) T.chats.set(yo.id, { telegram: 'Lucas @lucas_casa', pin: true, vinculado: ahora() - 2 * 86400 });
  }
  async function apiTelegram(req, res, ruta, m, b, yo, exigir) {
    b = b || {};
    if (ruta !== '/api/telegram' && !ruta.startsWith('/api/telegram/') && ruta !== '/api/_prueba/telegram') return false;
    sembrar();
    if (ruta === '/api/_prueba/telegram') {
      // {de: ID}: escribe esa persona; el ID autorizado se vincula solo y a los desconocidos no se les contesta.
      if (b.de) {
        const mio = [...T.ids].find(([, i]) => i === b.de);
        if (mio) T.chats.set(mio[0], { telegram: b.nombre || 'Lucas', pin: false, vinculado: ahora(), id: b.de });
        return json(res, 200, { respuesta: mio ? 'Listo' : null }), true;
      }
      const c = String(b.texto || '').replace(/^\/vincular\s*/, ''), x = T.codigos.get(c);
      T.codigos.delete(c);
      if (!x || x.hasta < Date.now()) return json(res, 200, { respuesta: 'Ese código no vale o caducó. Genera otro en Crewdeck: Ajustes > Telegram.' }), true;
      const antes = T.chats.get(x.id);
      T.chats.set(x.id, { telegram: b.nombre || 'Lucas @lucas_casa', pin: !!(antes && antes.pin), vinculado: ahora() });
      return json(res, 200, { respuesta: 'Listo: este chat queda vinculado a Crewdeck.' }), true;
    }
    if (!yo) return error(res, 401, 'Inicia sesión'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
    const clave = () => exigir(b.mi_contrasena) || (error(res, 403, 'La contraseña actual no es correcta'), false);
    if (ruta === '/api/telegram' && m === 'GET') {
      const v = [...T.chats].map(([id, c]) => ({ usuario_id: id, usuario: (usuarios().find((u) => u.id === id) || {}).usuario, ...c })).filter((x) => x.usuario).sort((a, z) => a.vinculado - z.vinculado);
      return json(res, 200, { configurado: !!T.bot, bot: opcion('telegram-caido') ? null : T.bot, vinculados: v, yo: v.find((x) => x.usuario_id === yo.id) || null, mi_id: T.ids.get(yo.id) || null }), true;
    }
    if (ruta === '/api/telegram' && m === 'PUT') {
      if (!clave()) return true;
      const t = String(b.token || '').trim();
      if (!/^\d{5,15}:[\w-]{30,60}$/.test(t)) return error(res, 400, 'Ese no parece un token de bot (se ve así: 123456789:ABC…; te lo da @BotFather)'), true;
      if (opcion('telegram-caido')) return error(res, 502, 'No se pudo hablar con Telegram. Revisa la conexión a internet.'), true;
      if (t.endsWith('malo')) return error(res, 502, 'Telegram respondió: Unauthorized'), true;
      T.bot = BOT; T.chats.clear(); T.codigos.clear();
      return json(res, 200, { bot: BOT }), true;
    }
    if (ruta === '/api/telegram' && m === 'DELETE') {
      if (!clave()) return true;
      T.bot = null; T.chats.clear();
      return json(res, 200, { configurado: false }), true;
    }
    if (ruta === '/api/telegram/id' && m === 'PUT') {
      if (!clave()) return true;
      if (!/^\d{5,15}$/.test(String(b.id || '').trim())) return error(res, 400, 'El ID de Telegram es un número'), true;
      T.ids.set(yo.id, Number(b.id));
      const c = T.chats.get(yo.id);
      if (c && c.id !== Number(b.id)) T.chats.delete(yo.id);
      return json(res, 200, { mi_id: Number(b.id), vinculado: T.chats.has(yo.id) }), true;
    }
    const otro = /^\/api\/telegram\/vinculo\/(\d+)$/.exec(ruta);
    if (otro && m === 'DELETE') { T.chats.delete(Number(otro[1])); T.ids.delete(Number(otro[1])); return json(res, 200, { vinculado: false }), true; }
    if (ruta === '/api/telegram/codigo' && m === 'POST') {
      if (!T.bot) return error(res, 409, 'Primero pon el token del bot'), true;
      for (const [c, x] of T.codigos) if (x.id === yo.id) T.codigos.delete(c);
      const c = String(Math.floor(Math.random() * 1e6)).padStart(6, '0'), dura = Number(process.env.CODIGO_DURA) || 600;
      T.codigos.set(c, { id: yo.id, hasta: Date.now() + dura * 1000 });
      return json(res, 200, { codigo: c, caduca_en: dura, orden: '/vincular ' + c }), true;
    }
    if (ruta === '/api/telegram/pin' && m === 'PUT') {
      if (!clave()) return true;
      if (!/^\d{4,8}$/.test(String(b.pin || '').trim())) return error(res, 400, 'El PIN son de 4 a 8 números'), true;
      if (!T.chats.has(yo.id)) return error(res, 409, 'Primero vincula tu chat de Telegram'), true;
      T.chats.get(yo.id).pin = true;
      return json(res, 200, { pin: true }), true;
    }
    if (ruta === '/api/telegram/vinculo' && m === 'DELETE') {
      T.chats.delete(yo.id); T.ids.delete(yo.id);
      return json(res, 200, { vinculado: false }), true;
    }
    return error(res, 404, 'No existe'), true;
  }
  return { apiTelegram };
};
