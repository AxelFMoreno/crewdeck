'use strict';
/*
  Equipos falsos para la API de pruebas («Contrato de S4a» de PLAN-FASE2.md).
  - GET /api/equipos, GET /api/equipos/llave, POST /api/equipos, POST /api/equipos/{id}/probar,
    DELETE /api/equipos/{id}. La terminal de cada equipo la sirve api-falsa-terminal.js.
  Para provocar los errores del contrato al vincular, la dirección (o la contraseña) manda:
    contraseña «mala»            → 502 Usuario o contraseña incorrectos
    dirección con «solollave»    → con contraseña, 502 «no acepta contraseñas» (sin contraseña, entra)
    dirección con «cerrado»      → 502 no acepta conexiones SSH (¿openssh-server?)
    dirección con «lejos»        → 502 No se pudo llegar
    dirección con «huella»       → 502 La huella cambió
    dirección con «cae»          → se vincula, pero Probar falla y Quitar devuelve un aviso
  Equipos administrados: GET /api/equipos/encontrados y POST /api/equipos/encontrados/vincular. Con --encontrados hay dos en la
    red («mini-sala» y «raspi-taller»), los dos con el código 123456 (tras 5 fallos cambia a 654321).
    --encontrados-falla → 500 al buscar. «raspi-taller» no responde al vincular (502).
  Este servidor: --sin-ssh hace que no acepte SSH; sin contraseña solo entra si el usuario es «crewdeck»
  (como si la llave ya estuviera añadida a mano). Con --listo ya existe «nas-casa».
*/
module.exports = function crearEquipos({ json, error, opcion, nombreEquipo }) {
  const LLAVE = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFalsaDePruebaCrewdeck0123456789abcdefghijk crewdeck@' + nombreEquipo();
  const lista = [];
  let sig = 1, llaveCreada = false;
  const ahora = () => Math.floor(Date.now() / 1000);
  const huella = () => 'SHA256:' + Buffer.from(String(Math.random())).toString('base64').replace(/=+$/, '').padEnd(43, 'x').slice(0, 43);
  const HOST_OK = /^[A-Za-z0-9.:-]{1,253}$/, USUARIO = /^[a-z_][a-z0-9_-]{0,31}$/;
  const espera = (ms) => new Promise((ok) => setTimeout(ok, ms));
  const sshLocal = () => !opcion('sin-ssh') || !!(global.CREWDECK_INSTALADO || {}).ssh;
  if (opcion('listo')) {
    llaveCreada = true;
    lista.push({ id: sig++, nombre: 'nas-casa', host: '192.168.0.20', puerto: 22, usuario: 'lucas', local: false, huella: huella(), creado: ahora() - 5 * 86400 });
  }
  // Crewdeck Lite: el teléfono donde corre este mismo Crewdeck.
  if (opcion('equipos-tienda')) lista.push({ id: sig++, nombre: 'pi-taller', host: '192.168.0.30', puerto: 22, usuario: 'pi', local: false, via: 'ssh', huella: huella(), creado: ahora() - 86400 });
  if (opcion('telefono')) lista.push({ id: sig++, nombre: 'Este teléfono', host: '127.0.0.1', puerto: 0, usuario: '', local: false, via: 'agente', version: 'android-0.5.0', huella: null, creado: ahora() - 3600, monitor: false, este_telefono: true });
  const enRed = opcion('encontrados') ? [
    { nombre: 'mini-sala', host: '192.168.0.61', puerto: 8091, version: '0.9.0', arquitectura: 'x86_64', sistema: 'Ubuntu 24.04.1 LTS' },
    { nombre: 'raspi-taller', host: '192.168.0.62', puerto: 8091, version: '0.9.0', arquitectura: 'aarch64', sistema: 'Debian GNU/Linux 12 (bookworm)' }] : [];
  const red = { codigo: '123456', fallos: 0 };
  const orden = () => `mkdir -p ~/.ssh && chmod 700 ~/.ssh && echo '${LLAVE}' >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys`;
  const ordenados = () => [...lista].sort((a, b) => (b.local - a.local) || a.nombre.localeCompare(b.nombre));

  async function apiEquipos(req, res, ruta, m, cuerpo, yo) {
    if (ruta !== '/api/equipos' && !ruta.startsWith('/api/equipos/')) return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
    if (ruta === '/api/equipos' && m === 'GET') {
      return json(res, 200, { equipos: ordenados(), llave_publica: llaveCreada ? LLAVE : null,
        este_servidor: { nombre: nombreEquipo(), ssh: sshLocal(), vinculado: lista.some((x) => x.local) } }), true;
    }
    if (ruta === '/api/equipos/llave' && m === 'GET') { llaveCreada = true; return json(res, 200, { llave_publica: LLAVE, orden: orden() }), true; }
    if (ruta === '/api/equipos' && m === 'POST') {
      const local = cuerpo.local === true;
      const host = local ? '127.0.0.1' : String(cuerpo.host || '').trim();
      const nombre = local && !String(cuerpo.nombre || '').trim() ? nombreEquipo() : String(cuerpo.nombre || '').trim();
      const usuario = String(cuerpo.usuario || '').trim(), puerto = cuerpo.puerto == null ? 22 : Number(cuerpo.puerto);
      const contrasena = typeof cuerpo.contrasena === 'string' ? cuerpo.contrasena : '';
      if (!HOST_OK.test(host) || host.startsWith('-') || !USUARIO.test(usuario) || !Number.isInteger(puerto) || puerto < 1 || puerto > 65535 || [...nombre].length < 1 || [...nombre].length > 60) {
        return error(res, 400, 'Revisa el nombre (1 a 60), la dirección y el usuario (minúsculas, números, - y _)'), true;
      }
      if (local && lista.some((x) => x.local)) return error(res, 409, 'Este servidor ya está vinculado: quítalo primero para cambiar el usuario'), true;
      if (local && !sshLocal()) return error(res, 409, 'Este servidor no acepta SSH: instala openssh-server (sudo apt install openssh-server) y vuelve a intentarlo'), true;
      await espera(900);
      llaveCreada = true;
      const falla = (t) => error(res, 502, t);
      if (/cerrado/.test(host)) return falla('El equipo no acepta conexiones SSH en ese puerto (¿está instalado openssh-server?)'), true;
      if (/lejos/.test(host)) return falla('No se pudo llegar al equipo: revisa la dirección'), true;
      if (/huella/.test(host)) return falla('La huella del equipo cambió: si lo reinstalaste, quítalo y vuelve a vincularlo'), true;
      const soloLlave = /solollave/.test(host) || local;
      if (contrasena) {
        if (contrasena === 'mala') return falla('Usuario o contraseña incorrectos'), true;
        if (/solollave/.test(host)) return falla('Ese equipo no acepta contraseñas por SSH, solo llaves: añade a mano la llave de Crewdeck (botón «Copiar llave») y vincula sin contraseña'), true;
      } else if (!(soloLlave && (!local || usuario === 'crewdeck'))) {
        return falla(`El equipo rechazó la llave de Crewdeck Añade primero la llave de Crewdeck a ~/.ssh/authorized_keys de «${usuario}».`), true;
      }
      if (lista.some((x) => x.nombre === nombre)) return error(res, 409, `Ya hay un equipo llamado «${nombre}»`), true;
      const e = { id: sig++, nombre, host, puerto, usuario, local, huella: huella(), creado: ahora() };
      lista.push(e);
      console.log(`[equipos] vinculado «${nombre}» (${usuario}@${host}:${puerto})${contrasena ? ' con contraseña' : ' sin contraseña'}`);
      return json(res, 201, { ...e, entra_como: usuario }), true;
    }
    if (ruta === '/api/equipos/encontrados' && m === 'GET') {
      await espera(900);
      if (opcion('encontrados-falla')) return error(res, 500, 'No se pudo buscar en la red'), true;
      return json(res, 200, { encontrados: enRed }), true;
    }
    const mdes = ruta.match(/^\/api\/equipos\/(\d+)\/agente\/desinstalar$/);
    if (mdes && m === 'POST') {
      // Desinstalar por SSH: «buena» entra.
      const i = lista.findIndex((y) => y.id === Number(mdes[1]) && y.via === 'agente');
      if (i < 0) return error(res, 409, 'Ese equipo no tiene el agente de equipo'), true;
      await espera(300);
      if (cuerpo.contrasena !== 'buena') return error(res, 502, 'Usuario o contraseña incorrectos'), true;
      lista.splice(i, 1);
      return json(res, 200, { ok: true }), true;
    }
    if (ruta === '/api/equipos/encontrados/vincular' && m === 'POST') {
      const host = String(cuerpo.host || '').trim(), codigo = String(cuerpo.codigo || '').trim();
      if (!/^(10\.|192\.168\.)/.test(host)) return error(res, 400, 'Solo equipos de la red de casa'), true;
      if (!/^\d{6}$/.test(codigo)) return error(res, 400, 'El código son 6 números (sale en el propio equipo)'), true;
      await espera(500);
      const x = enRed.find((y) => y.host === host);
      if (!x || x.nombre === 'raspi-taller') return error(res, 502, 'No se pudo vincular: el equipo no responde'), true;
      if (codigo !== red.codigo) {
        if (++red.fallos === 5) red.codigo = '654321';
        return error(res, 403, 'Código equivocado: míralo en el propio equipo (tras 5 intentos cambia)'), true;
      }
      enRed.splice(enRed.indexOf(x), 1);
      const id = Math.max(sig, ...lista.map((y) => y.id + 1)); sig = id + 1;
      const nombre = String(cuerpo.nombre || '').trim() || x.nombre;
      lista.push({ id, nombre, host, puerto: 22, usuario: 'root', local: false, via: 'agente', version: x.version, mac: null, huella: null, creado: ahora() });
      return json(res, 200, { id, nombre }), true;
    }
    const mp = ruta.match(/^\/api\/equipos\/(\d+)(\/probar)?$/);
    const e = mp && lista.find((x) => x.id === Number(mp[1]));
    if (!mp) return error(res, 404, 'No existe'), true;
    if (!e) return error(res, 404, 'Ese equipo no existe'), true;
    if (mp[2] && m === 'POST') {
      await espera(500);
      if (/cae/.test(e.host)) return json(res, 200, { ok: false, mensaje: 'No se pudo llegar al equipo: revisa la dirección' }), true;
      return json(res, 200, { ok: true, ms: 180 + Math.floor(Math.random() * 120), salida: `${e.usuario}\nLinux 6.8.0-49-generic` }), true;
    }
    if (!mp[2] && m === 'DELETE') {
      lista.splice(lista.indexOf(e), 1);
      return json(res, 200, { ok: true, aviso: /cae/.test(e.host) ? 'No se pudo quitar la llave de Crewdeck de ese equipo (No se pudo llegar al equipo: revisa la dirección). Bórrala a mano de ~/.ssh/authorized_keys.' : null }), true;
    }
    return error(res, 405, 'Método no permitido'), true;
  }
  return { apiEquipos, equipos: () => lista };
};
