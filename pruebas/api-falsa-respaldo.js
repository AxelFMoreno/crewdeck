/* API falsa del respaldo (hito 8): exportar cifrado, descargar, subir, restaurar (archivo y git),
   progreso de la restauración y respaldo automático a git. Sigue el contrato del hito 8 en PLAN-FASE1.md.
   El «cifrado» es de mentira: el paquete es un JSON precedido de la marca CREWDECK-PAQUETE-1 y guarda
   un resumen de la contraseña; sirve para probar la interfaz, no para respaldar nada de verdad.
   Pruebas manuales: un token «malo» hace fallar el destino git (502); la contraseña «contrasena-mala»
   no existe a propósito: cualquier otra distinta de la del paquete da 403. */
'use strict';
const crypto = require('crypto');

module.exports = function respaldoFalso(ctx) {
  const { json, error, E, CODIGO, hash, vacio, nuevaSesionLimpia } = ctx;
  const MARCA = 'CREWDECK-PAQUETE-1\n';
  const DESCARGAS = new Map(); // id → { nombre, datos, creado }
  const SUBIDAS = new Map(); // id → Buffer
  let progreso = null;
  let traspaso = null, enviado = null;
  let git = null; // { url, rama, usuario, cada_horas, chats }
  let tieneToken = false, tieneToken2 = false, ultimo = null, nAhora = 0;
  const espera = (ms) => new Promise((r) => setTimeout(r, ms));
  const id = () => crypto.randomBytes(16).toString('hex');
  const dos = (n) => String(n).padStart(2, '0');
  const URL_GIT = /^https?:\/\/[^/@\s]+\/[^@\s]+$/;
  const NOTA = 'Este respaldo nunca incluye contraseñas, tokens ni cuentas: al restaurarlo habrá que volver a ponerlos.';

  function codigoOk(c) { return String(c || '').replace(/[\s-]/g, '').toUpperCase() === CODIGO; }
  /* Primer arranque: con el código de la terminal. Si no, un administrador con Crewdeck vacío (si no, 409). */
  function puede(res, yo, codigo) {
    if (E.primer_arranque) {
      if (!codigoOk(codigo)) { error(res, 403, 'El código no coincide. Lo muestra la terminal del servidor con «sudo crewdeck codigo».'); return false; }
      return true;
    }
    if (!yo) { error(res, 401, 'Inicia sesión.'); return false; }
    if (yo.rol !== 'administrador') { error(res, 403, 'Solo un administrador puede hacer esto'); return false; }
    if (!vacio()) { error(res, 409, 'Solo se puede restaurar en un Crewdeck vacío (sin agentes, salas, repositorios ni carpetas), para no mezclar'); return false; }
    return true;
  }
  /* La restauración avanza sola en segundo plano: memoria, compose, adjuntos, repos y agentes. */
  function avanzar(avisos) {
    const pasos = ['Memoria', 'Proyectos compose', 'Adjuntos', 'Repositorios', 'Agentes'];
    let i = 0;
    const t = setInterval(() => {
      if (i < pasos.length) { progreso.paso = pasos[i++]; return; }
      clearInterval(t);
      progreso.estado = 'listo'; progreso.paso = 'Listo';
      progreso.avisos.push(...avisos);
    }, 450);
  }
  function cargarUsuarios(lista) {
    E.usuarios.clear(); E.sesiones.clear();
    for (const u of lista) E.usuarios.set(u.usuario, { usuario: u.usuario, sal: u.sal, hash: u.hash, rol: u.rol, tema: u.tema || 'terracota', menu_plegado: false, totp_activo: !!u.totp_activo });
    E.primer_arranque = false;
    nuevaSesionLimpia();
  }

  return async function apiRespaldo(req, res, ruta, m, cuerpo, yo) {
    if (!ruta.startsWith('/api/respaldo/') && !ruta.startsWith('/api/traspaso')) return false;
    const rm = `${m} ${ruta}`;

    /* Crewdeck Lite (L4): traspaso de un teléfono a una computadora. Aquí el «teléfono» llega solo a la segunda
       consulta, con un paquete de la cuenta «ana» (contraseña prueba1234) cifrado con «clave-del-telefono». */
    if (rm === 'POST /api/traspaso/esperar') {
      if (!E.primer_arranque) return error(res, 409, 'Este Crewdeck ya está configurado: el traspaso solo se recibe en uno recién instalado'), true;
      if (!codigoOk(cuerpo.codigo)) return error(res, 403, 'El código de primer arranque no coincide.'), true;
      traspaso = { codigo: 'TRAS2345', mirados: 0, id: null };
      return json(res, 200, { codigo: traspaso.codigo, caduca_en: 1800, direcciones: ['http://192.168.0.10:8080', 'http://10.0.0.5:8080'] }), true;
    }
    if (rm === 'GET /api/traspaso') {
      if (!E.primer_arranque || !traspaso) return json(res, 200, { estado: 'nada' }), true;
      if (!codigoOk(req.headers['x-crewdeck-codigo'])) return error(res, 403, 'El código de primer arranque no coincide.'), true;
      if (++traspaso.mirados < 2) return json(res, 200, { estado: 'esperando', caduca_en: 1700 }), true;
      if (!traspaso.id) {
        const usuarios = [{ usuario: 'ana', sal: 'sal-ana', hash: hash('prueba1234', 'sal-ana'), rol: 'administrador' }];
        const resumen = { formato: 1, version: '0.1.0-falsa', creado: Math.floor(Date.now() / 1000), con_secretos: true, cuentas: { usuarios: 1, notas: 4, salas: 2, accesos: 1 } };
        traspaso.id = id();
        SUBIDAS.set(traspaso.id, Buffer.from(MARCA + JSON.stringify({ clave: hash('clave-del-telefono', 'paquete'), usuarios, resumen })));
      }
      return json(res, 200, { estado: 'recibido', id: traspaso.id, tam: 4096 }), true;
    }
    if (rm === 'POST /api/traspaso/enviar') {
      if (!yo) return error(res, 401, 'Inicia sesión.'), true;
      if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
      await espera(600);
      if (cuerpo.codigo_traspaso === 'MALO2345') return error(res, 403, 'Ese código de traspaso no coincide con el que enseña la computadora'), true;
      if (!/^http:\/\/192\.168\./.test(String(cuerpo.direccion || ''))) return error(res, 502, 'No llego a esa computadora. Revisa la dirección y que estéis en el mismo wifi'), true;
      enviado = { direccion: cuerpo.direccion, codigo: cuerpo.codigo_traspaso, chats: cuerpo.chats };
      return json(res, 200, { ok: true, tam: 4096, servidor: cuerpo.direccion, resumen: { cuentas: { usuarios: 1, notas: 4, salas: 2, accesos: 1 } } }), true;
    }
    if (rm === 'GET /api/traspaso/_enviado') return json(res, 200, enviado || {}), true;

    if (rm === 'POST /api/respaldo/exportar') {
      if (!yo) return error(res, 401, 'Inicia sesión.'), true;
      if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
      if (typeof cuerpo.contrasena !== 'string' || [...cuerpo.contrasena].length < 10) return error(res, 400, 'La contraseña del respaldo debe tener al menos 10 caracteres'), true;
      await espera(1400);
      const chats = cuerpo.chats !== false, adjuntos = cuerpo.adjuntos === true;
      const usuarios = [...E.usuarios.values()].map((u) => ({ usuario: u.usuario, sal: u.sal, hash: u.hash, rol: u.rol, tema: u.tema, totp_activo: u.totp_activo }));
      const resumen = { formato: 1, version: '0.1.0-falsa', creado: Math.floor(Date.now() / 1000), con_secretos: true, chats, adjuntos: adjuntos ? 3 : 0, compose: ['mooi', 'camaras'],
        cuentas: { usuarios: usuarios.length, agentes: 2, carpetas: 1, repos: 1, salas: chats ? 2 : 0, mensajes: chats ? 14 : 0 },
        avisos: ['El agente «Claude A» no tiene una cuenta guardada: al restaurar habrá que vincularla otra vez.',
          'El proyecto compose «mooi» tiene contraseñas escritas dentro del compose.yaml: mejor ponlas en variables aparte.',
          'El repositorio «web» tiene cambios de los agentes sin subir: esos cambios no van en el respaldo.'] };
      const datos = Buffer.from(MARCA + JSON.stringify({ clave: hash(cuerpo.contrasena, 'paquete'), usuarios, resumen }));
      const f = new Date(), nombre = `crewdeck-${f.getFullYear()}${dos(f.getMonth() + 1)}${dos(f.getDate())}-${dos(f.getHours())}${dos(f.getMinutes())}.crewdeck`;
      const i = id();
      DESCARGAS.set(i, { nombre, datos });
      return json(res, 200, { id: i, tam: datos.length, resumen }), true;
    }
    const md = /^\/api\/respaldo\/descargas\/([a-f0-9]+)$/.exec(ruta);
    if (md && m === 'GET') {
      if (!yo) return error(res, 401, 'Inicia sesión.'), true;
      const d = DESCARGAS.get(md[1]);
      if (!d) return error(res, 404, 'Ese respaldo ya no está (caducan a la hora)'), true;
      res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Content-Length': d.datos.length, 'Content-Disposition': `attachment; filename="${d.nombre}"` });
      return res.end(d.datos), true;
    }

    if (rm === 'POST /api/respaldo/subir') {
      if (!puede(res, yo, req.headers['x-crewdeck-codigo'])) return true;
      if (!Buffer.isBuffer(cuerpo) || !cuerpo.slice(0, MARCA.length).equals(Buffer.from(MARCA))) return error(res, 400, 'Ese archivo no es un respaldo cifrado de Crewdeck'), true;
      const i = id();
      SUBIDAS.set(i, cuerpo);
      return json(res, 200, { id: i, tam: cuerpo.length }), true;
    }
    if (rm === 'POST /api/respaldo/restaurar') {
      if (!puede(res, yo, cuerpo.codigo)) return true;
      const b = SUBIDAS.get(String(cuerpo.id || ''));
      if (!b) return error(res, 404, 'Ese archivo ya no está: vuelve a subirlo'), true;
      if (progreso && progreso.estado === 'restaurando') return error(res, 409, 'Ya hay una restauración en marcha'), true;
      await espera(900);
      const p = JSON.parse(b.slice(MARCA.length).toString());
      if (typeof cuerpo.contrasena !== 'string' || hash(cuerpo.contrasena, 'paquete') !== p.clave) return error(res, 403, 'La contraseña no es la de este respaldo'), true;
      SUBIDAS.delete(String(cuerpo.id));
      cargarUsuarios(p.usuarios);
      const nombres = p.usuarios.map((u) => u.usuario);
      progreso = { estado: 'restaurando', paso: 'Datos cargados', avisos: [], usuarios: nombres };
      avanzar(['La carpeta «Fotos» apunta a /srv/datos/fotos, que no existe en este servidor.', 'El agente «Claude A» no tenía cuenta guardada: vincúlala en Agentes.']);
      return json(res, 200, { ok: true, usuarios: nombres, resumen: p.resumen }), true;
    }
    if (rm === 'POST /api/respaldo/restaurar-git') {
      if (!puede(res, yo, cuerpo.codigo)) return true;
      if (progreso && progreso.estado === 'restaurando') return error(res, 409, 'Ya hay una restauración en marcha'), true;
      if (typeof cuerpo.url !== 'string' || !URL_GIT.test(cuerpo.url.trim())) return error(res, 400, 'La dirección debe ser https://servidor/usuario/repo (sin usuario ni token dentro)'), true;
      if (typeof cuerpo.contrasena !== 'string' || [...cuerpo.contrasena].length < 10) return error(res, 400, 'La contraseña nueva debe tener al menos 10 caracteres'), true;
      if (!cuerpo.usuario_git || !cuerpo.token) return error(res, 400, 'Usuario o token no válidos'), true;
      await espera(1200);
      if (cuerpo.token === 'malo') return error(res, 502, 'No se pudo traer el respaldo: Authentication failed'), true;
      const cuentas = ['lucas', 'invitado'];
      if (cuerpo.usuario !== 'lucas') return error(res, 400, `En el respaldo no hay un administrador «${String(cuerpo.usuario || '').trim()}». Cuentas: ${cuentas.join(', ')}`), true;
      const sal = crypto.randomBytes(8).toString('hex');
      cargarUsuarios([{ usuario: 'lucas', sal, hash: hash(cuerpo.contrasena, sal), rol: 'administrador' }, { usuario: 'invitado', sal: 'x', hash: '', rol: 'usuario' }]);
      git = { url: cuerpo.url.trim(), rama: cuerpo.rama || 'main', usuario: cuerpo.usuario_git, cada_horas: 24, chats: true }; tieneToken = true;
      progreso = { estado: 'restaurando', paso: 'Datos cargados', avisos: ['La cuenta «invitado» quedó sin contraseña: un administrador debe ponerle una.', 'El segundo factor (TOTP) no viene en el respaldo de git: vuelve a activarlo en Ajustes.'], usuarios: cuentas };
      avanzar(['Los agentes vuelven sin cuenta: vincúlalos otra vez en Agentes.', 'El repositorio «web» no tenía token: ponlo en Repositorios.']);
      return json(res, 200, { ok: true, usuarios: cuentas, resumen: { formato: 1, chats: true, adjuntos: 0, compose: ['mooi'], con_secretos: false } }), true;
    }
    if (rm === 'GET /api/respaldo/restauracion') {
      if (!E.primer_arranque && !yo) return error(res, 401, 'Inicia sesión.'), true;
      return json(res, 200, progreso || { estado: 'nada' }), true;
    }

    // ---- Respaldo automático a git ----
    if (ruta === '/api/respaldo/git' || ruta === '/api/respaldo/git/ahora' || ruta === '/api/respaldo/git/forgejo') {
      if (!yo) return error(res, 401, 'Inicia sesión.'), true;
      if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
      const vista = () => ({ configurado: !!git, url: git && git.url, rama: git && git.rama, cada_horas: git && git.cada_horas, chats: git && git.chats, tiene_token: tieneToken, url2: (git && git.url2) || null, tiene_token2: tieneToken2, forgejo: true, ultimo, nota: NOTA });
      if (rm === 'GET /api/respaldo/git') return json(res, 200, vista()), true;
      if (rm === 'PUT /api/respaldo/git') {
        const url = typeof cuerpo.url === 'string' ? cuerpo.url.trim() : '';
        if (!URL_GIT.test(url)) return error(res, 400, 'La dirección debe ser https://servidor/usuario/repo (sin usuario ni token dentro: el token va en su campo)'), true;
        const rama = cuerpo.rama || 'main';
        if (!/^[A-Za-z0-9._/-]{1,100}$/.test(rama)) return error(res, 400, 'Rama no válida'), true;
        const h = cuerpo.cada_horas === undefined ? 24 : cuerpo.cada_horas;
        if (!Number.isInteger(h) || h < 1 || h > 168) return error(res, 400, 'Cada cuántas horas: de 1 a 168'), true;
        if (!cuerpo.token && !tieneToken) return error(res, 400, 'Ese token no parece válido'), true;
        await espera(800);
        if (cuerpo.token === 'malo') return error(res, 502, 'No se pudo llegar al repositorio con ese token: Authentication failed'), true;
        let url2 = cuerpo.url2 === undefined ? (git && git.url2) || null : (cuerpo.url2 || '').trim() || null;
        if (url2) {
          if (!URL_GIT.test(url2)) return error(res, 400, 'La dirección de la segunda copia debe ser https://servidor/usuario/repo'), true;
          if (url2 === url) return error(res, 400, 'La segunda copia tiene que ser otro repositorio'), true;
          if (!cuerpo.token2 && !tieneToken2) return error(res, 400, 'Falta el token de la segunda copia'), true;
          if (cuerpo.token2 === 'malo') return error(res, 502, 'Segunda copia: No se pudo llegar al repositorio con ese token: Authentication failed'), true;
          if (cuerpo.token2) tieneToken2 = true;
        } else tieneToken2 = false;
        git = { url, rama, usuario: cuerpo.usuario || (git && git.usuario) || '', cada_horas: h, chats: cuerpo.chats !== false, url2 };
        if (cuerpo.token) tieneToken = true;
        return json(res, 200, vista()), true;
      }
      if (rm === 'POST /api/respaldo/git/forgejo') {
        const cual = cuerpo.cual === 2 ? 2 : 1;
        if (cual === 2) tieneToken2 = true; else tieneToken = true;
        return json(res, 200, { url: 'http://127.0.0.1:3300/crewdeck/crewdeck-respaldo.git', cual }), true;
      }
      if (rm === 'DELETE /api/respaldo/git') { git = null; tieneToken = false; tieneToken2 = false; ultimo = null; return json(res, 200, { ok: true }), true; }
      if (rm === 'POST /api/respaldo/git/ahora') {
        if (!git) return error(res, 404, 'Configura primero el destino'), true;
        await espera(1000);
        nAhora++;
        const momento = Math.floor(Date.now() / 1000);
        ultimo = nAhora % 2 ? { momento, ok: true, commit: crypto.randomBytes(20).toString('hex'), sin_cambios: false, avisos: ['El repositorio «web» tiene cambios de los agentes sin subir: no van en el respaldo.'], segunda: git.url2 ? { ok: true } : null }
          : { momento, ok: true, commit: null, sin_cambios: true, avisos: [], segunda: git.url2 ? { ok: true } : null };
        return json(res, 200, ultimo), true;
      }
      return error(res, 405, 'Método no permitido.'), true;
    }
    return error(res, 404, 'No existe esa ruta de la API.'), true;
  };
};
