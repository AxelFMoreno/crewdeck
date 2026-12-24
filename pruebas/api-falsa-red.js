'use strict';
/*
  Red falsa para la API de pruebas («Contrato de S4e» y «Contrato de S4f» de PLAN-FASE2.md): interfaces,
  puertos abiertos y cambios con cuenta atrás. Todo en memoria. Solo administradores.
  - Con --red-sin-ayudante: puertos_completos false. Con --red-nm: gestor NetworkManager (cambiar → 400).
  - Con --red-segundos N la cuenta atrás dura N s (60 por defecto; la respuesta dice siempre `segundos`).
  - La «dirección nueva» de una IP fija es 127.0.0.1 en el mismo puerto: el navegador no lleva ahí la
    cookie de localhost, como pasa con la IP nueva de verdad.
  - Wifi («Contrato de S4j»): wlp2s0 ve «CasaPrueba» (clave `clave-wifi-prueba`), «CasaPrueba-5G» (la misma),
    «Vecino» y «Cafe libre» (abierta). Con la clave buena se conecta y se confirma solo; con otra, nada y a los
    N s vuelve lo anterior. Con --wifi-sin-iw buscar da 400; con --wifi-guardada ya está en «CasaPrueba».
*/
module.exports = function crearRed({ json, error, opcion, valor }) {
  const SEG = Number(valor('red-segundos', 60));
  const ahora = () => Date.now();
  const R = {
    nombre_equipo: 'crewdeck-prueba',
    gestor: opcion('red-nm') ? 'NetworkManager' : 'netplan (systemd-networkd)',
    dns: ['192.168.0.1', '1.1.1.1'],
    interfaces: [
      { nombre: 'enp3s0', tipo: 'cable', uso: null, mac: '84:47:09:04:bc:9f', estado: 'up', conectada: true, mtu: 1500, velocidad_mbps: 1000,
        ipv4: ['192.168.0.50/24'], ipv6: [{ direccion: 'fe80::8647:9ff:fe04:bc9f', ambito: 'enlace' }], dhcp: true, puerta_enlace: ['192.168.0.1'] },
      { nombre: 'enp4s0', tipo: 'cable', uso: null, mac: '84:47:09:04:bc:a0', estado: 'down', conectada: false, mtu: 1500, velocidad_mbps: null,
        ipv4: [], ipv6: [], dhcp: false, puerta_enlace: [] },
      { nombre: 'wlp2s0', tipo: 'wifi', uso: null, mac: 'a4:c3:f0:11:22:33', estado: 'down', conectada: false, mtu: 1500, velocidad_mbps: null,
        ipv4: [], ipv6: [], dhcp: false, puerta_enlace: [] },
      { nombre: 'docker0', tipo: 'virtual', uso: 'docker', mac: '02:42:7a:10:00:01', estado: 'up', conectada: true, mtu: 1500, velocidad_mbps: null,
        ipv4: ['172.17.0.1/16'], ipv6: [], dhcp: false, puerta_enlace: [] },
      { nombre: 'br-5f1c2a9e0d11', tipo: 'virtual', uso: 'docker', mac: '02:42:5f:1c:2a:9e', estado: 'up', conectada: true, mtu: 1500, velocidad_mbps: null,
        ipv4: ['172.18.0.1/16'], ipv6: [], dhcp: false, puerta_enlace: [] },
      { nombre: 'virbr0', tipo: 'virtual', uso: 'máquinas virtuales', mac: '52:54:00:ab:cd:ef', estado: 'up', conectada: true, mtu: 1500, velocidad_mbps: null,
        ipv4: ['192.168.100.1/24'], ipv6: [], dhcp: false, puerta_enlace: [] },
      { nombre: 'tailscale0', tipo: 'virtual', uso: 'vpn', mac: null, estado: 'unknown', conectada: true, mtu: 1280, velocidad_mbps: null,
        ipv4: ['100.101.102.103/32'], ipv6: [{ direccion: 'fd7a:115c:a1e0::1', ambito: 'global' }], dhcp: false, puerta_enlace: [] },
    ],
    puertos: [
      { puerto: 22, proto: 'tcp', direcciones: ['0.0.0.0', '::'], solo_local: false, servicio: 'SSH', proceso: 'sshd', contenedor: null, crewdeck: false },
      { puerto: 53, proto: 'udp', direcciones: ['127.0.0.53'], solo_local: true, servicio: 'DNS del sistema', proceso: 'systemd-resolve', contenedor: null, crewdeck: false },
      { puerto: 139, proto: 'tcp', direcciones: ['0.0.0.0'], solo_local: false, servicio: 'Samba (SMB)', proceso: 'smbd', contenedor: null, crewdeck: false },
      { puerto: 445, proto: 'tcp', direcciones: ['0.0.0.0', '::'], solo_local: false, servicio: 'Samba (SMB)', proceso: 'smbd', contenedor: null, crewdeck: false },
      { puerto: 631, proto: 'tcp', direcciones: ['127.0.0.1', '::1'], solo_local: true, servicio: null, proceso: 'cupsd', contenedor: null, crewdeck: false },
      { puerto: 5000, proto: 'tcp', direcciones: ['0.0.0.0'], solo_local: false, servicio: 'App: frigate', proceso: 'docker-proxy', contenedor: 'frigate', crewdeck: false },
      { puerto: 5353, proto: 'udp', direcciones: ['0.0.0.0'], solo_local: false, servicio: 'Avahi (mDNS)', proceso: 'avahi-daemon', contenedor: null, crewdeck: false },
      { puerto: 8080, proto: 'tcp', direcciones: ['0.0.0.0', '::'], solo_local: false, servicio: 'Crewdeck', proceso: 'crewdeck', contenedor: null, crewdeck: true },
      { puerto: 8090, proto: 'tcp', direcciones: ['0.0.0.0', '::'], solo_local: false, servicio: 'App: mooi-web', proceso: 'docker-proxy', contenedor: 'mooi-web', crewdeck: false },
      { puerto: 9091, proto: 'tcp', direcciones: ['127.0.0.1'], solo_local: true, servicio: 'Ayudante de Crewdeck', proceso: 'crewdeck-ayudante', contenedor: null, crewdeck: true },
    ],
    pendiente: null, // { token, interfaz, antes, hasta, temporizador }
  };
  // Wifi: lo guardado (la clave nunca sale por la API) y a qué red está conectada.
  const WIFI_CLAVE = 'clave-wifi-prueba';
  const REDES = [
    { ssid: 'CasaPrueba', senal_dbm: -48, segura: true, banda: '2,4 GHz' },
    { ssid: 'CasaPrueba-5G', senal_dbm: -61, segura: true, banda: '5 GHz' },
    { ssid: 'Cafe libre', senal_dbm: -70, segura: false, banda: '2,4 GHz' },
    { ssid: 'Vecino', senal_dbm: -84, segura: true, banda: '2,4 GHz' },
  ];
  const W = { guardada: null, clave: '', conectada: null };
  const wlan = () => R.interfaces.find((x) => x.tipo === 'wifi');
  const wifiConectar = (ssid) => {
    const i = wlan(); W.conectada = ssid;
    Object.assign(i, { estado: 'up', conectada: true, ipv4: ['192.168.0.88/24'], dhcp: true, puerta_enlace: ['192.168.0.1'] });
  };
  const wifiSoltar = () => {
    const i = wlan(); W.conectada = null;
    Object.assign(i, { estado: 'down', conectada: false, ipv4: [], dhcp: false, puerta_enlace: [] });
  };
  if (opcion('wifi-guardada')) { W.guardada = { ssid: 'CasaPrueba', prioridad: 'cable', modo: 'dhcp', con_clave: true }; W.clave = WIFI_CLAVE; wifiConectar('CasaPrueba'); }
  const calidad = (d) => Math.max(0, Math.min(100, 2 * (d + 100)));
  const principal = () => {
    const i = R.interfaces.find((x) => x.tipo !== 'virtual' && x.conectada && x.ipv4.length && x.puerta_enlace.length);
    return i ? { interfaz: i.nombre, ip: i.ipv4[0].split('/')[0], puerta_enlace: i.puerta_enlace[0] } : null;
  };
  const vista = () => ({
    nombre_equipo: R.nombre_equipo, gestor: R.gestor, principal: principal(), dns: [...R.dns],
    interfaces: R.interfaces.map((i) => ({ ...i, ipv4: [...i.ipv4], ipv6: i.ipv6.map((x) => ({ ...x })), puerta_enlace: [...i.puerta_enlace],
      ...(i.tipo === 'wifi' ? { wifi: { ssid: W.conectada, senal_dbm: W.conectada ? (REDES.find((r) => r.ssid === W.conectada) || { senal_dbm: -60 }).senal_dbm : null, guardada: W.guardada ? { ...W.guardada } : null } } : {}) })),
    puertos: R.puertos.map((p) => ({ ...p, direcciones: [...p.direcciones] })),
    puertos_completos: !opcion('red-sin-ayudante'),
    pendiente: R.pendiente ? { interfaz: R.pendiente.interfaz, quedan: Math.max(0, Math.ceil((R.pendiente.hasta - ahora()) / 1000)) } : null,
  });
  const copia = (i) => JSON.parse(JSON.stringify(i));
  const volver = () => {
    const p = R.pendiente;
    if (!p) return;
    clearTimeout(p.temporizador);
    const i = R.interfaces.find((x) => x.nombre === p.interfaz);
    Object.assign(i, p.antes.interfaz); R.dns = p.antes.dns;
    if (p.antes.w) Object.assign(W, p.antes.w);
    R.pendiente = null;
  };
  const IPV4 = /^(25[0-5]|2[0-4]\d|1?\d?\d)(\.(25[0-5]|2[0-4]\d|1?\d?\d)){3}$/;
  const conMascara = (d) => typeof d === 'string' && /^[^/]+\/(\d|[12]\d|3[0-2])$/.test(d) && IPV4.test(d.split('/')[0]);

  async function apiRed(req, res, ruta, m, cuerpo, yo, exigir) {
    if (ruta !== '/api/sistema/red' && !ruta.startsWith('/api/sistema/red/')) return false;
    const b = cuerpo || {};
    // Confirmar va sin sesión: desde la dirección nueva el navegador no tiene cookie.
    if (m === 'POST' && ruta === '/api/sistema/red/confirmar') {
      if (typeof b.token !== 'string' || !/^[0-9a-f]{48}$/i.test(b.token)) return error(res, 400, 'Confirmación no válida'), true;
      if (!R.pendiente || b.token !== R.pendiente.token) return error(res, 410, 'Ya no hay ningún cambio que confirmar: pasó el tiempo o ya se confirmó.'), true;
      R.pendiente.aplicar();
      clearTimeout(R.pendiente.temporizador); R.pendiente = null;
      return json(res, 200, { ok: true }), true;
    }
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Esto solo lo puede hacer un administrador'), true;
    if (m === 'GET' && ruta === '/api/sistema/red') return json(res, 200, vista()), true;
    const mb = ruta.match(/^\/api\/sistema\/red\/wifi\/([^/]+)\/redes$/);
    if (m === 'GET' && mb) {
      const i = R.interfaces.find((x) => x.nombre === decodeURIComponent(mb[1]));
      if (!i || i.tipo !== 'wifi') return error(res, 400, 'No es una interfaz wifi'), true;
      if (opcion('wifi-sin-iw')) return error(res, 400, 'Falta iw para buscar redes: instálalo con «sudo apt install iw»'), true;
      await new Promise((ok) => setTimeout(ok, Number(valor('wifi-espera', 1200))));
      return json(res, 200, { conectada: W.conectada, redes: REDES.map((r) => ({ ...r, calidad: calidad(r.senal_dbm), conectada: r.ssid === W.conectada })) }), true;
    }
    if (m === 'POST' && ruta === '/api/sistema/red/deshacer') {
      if (!R.pendiente) return error(res, 409, 'No hay ningún cambio de red pendiente.'), true;
      volver();
      return json(res, 200, { ok: true }), true;
    }
    if (m === 'POST' && ruta === '/api/sistema/red/nombre') {
      const n = typeof b.nombre === 'string' ? b.nombre.trim() : '';
      if (!/^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(n)) return error(res, 400, 'El nombre lleva de 1 a 63 caracteres: minúsculas, números y guiones (sin guion al principio ni al final).'), true;
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      const antes = R.nombre_equipo; R.nombre_equipo = n;
      return json(res, 200, { nombre: n, antes }), true;
    }
    if (m === 'POST' && ruta === '/api/sistema/red/cambiar') {
      if (R.gestor !== 'netplan (systemd-networkd)') return error(res, 400, `Este equipo gestiona la red con ${R.gestor}: por ahora Crewdeck solo sabe cambiarla con netplan (Ubuntu Server).`), true;
      if (R.pendiente) return error(res, 400, 'Ya hay un cambio de red esperando confirmación: confírmalo o deshazlo antes.'), true;
      const i = R.interfaces.find((x) => x.nombre === b.interfaz);
      if (!i) return error(res, 400, 'Esa interfaz no existe.'), true;
      if (i.tipo !== 'cable' && i.tipo !== 'wifi') return error(res, 400, 'Interfaz no válida (de cable o wifi)'), true;
      const wifi = i.tipo === 'wifi';
      if (b.modo !== 'dhcp' && b.modo !== 'fija' && !(wifi && b.modo === 'quitar')) return error(res, 400, 'Modo no válido'), true;
      if (wifi && b.modo !== 'quitar') {
        const ssid = typeof b.ssid === 'string' ? b.ssid : '', clave = typeof b.clave === 'string' ? b.clave : '';
        if (!ssid || Buffer.byteLength(ssid) > 32 || /[\x00-\x1f]/.test(ssid)) return error(res, 400, 'Nombre de red wifi no válido'), true;
        if (clave && !/^[\x20-\x7e]{8,63}$/.test(clave)) return error(res, 400, 'La contraseña del wifi debe tener de 8 a 63 caracteres (o ninguna si la red es abierta)'), true;
      }
      if (wifi && b.modo === 'quitar' && !W.guardada) return error(res, 400, 'No hay ninguna red wifi guardada en esta interfaz'), true;
      const dns = Array.isArray(b.dns) ? b.dns.map((d) => String(d).trim()).filter(Boolean) : [];
      const malo = dns.find((d) => !IPV4.test(d));
      if (malo) return error(res, 400, `«${malo}» no es una dirección IPv4 válida para DNS.`), true;
      if (b.modo === 'fija') {
        if (!conMascara(b.direccion)) return error(res, 400, 'La dirección debe ser una IPv4 con máscara, por ejemplo 192.168.0.50/24.'), true;
        if (b.puerta_enlace && !IPV4.test(b.puerta_enlace)) return error(res, 400, 'La puerta de enlace no es una IPv4 válida.'), true;
      }
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      const token = require('crypto').randomBytes(24).toString('hex');
      const antes = { interfaz: copia(i), dns: [...R.dns], w: wifi ? { ...W, guardada: W.guardada && { ...W.guardada } } : null };
      const host = String(req.headers.host || 'localhost:8080'), puerto = host.includes(':') ? host.split(':').pop() : '80';
      const nuevaIp = b.modo === 'fija' ? b.direccion.split('/')[0] : null;
      R.pendiente = { token, interfaz: i.nombre, antes, hasta: ahora() + SEG * 1000 + 2000 };
      R.pendiente.temporizador = setTimeout(volver, SEG * 1000 + 2000);
      // En la API falsa la «dirección nueva» (127.0.0.1) ya responde antes de aplicar: si se confirma antes, se aplica ya.
      R.pendiente.aplicar = () => {
        if (R.pendiente.aplicado) return;
        R.pendiente.aplicado = true;
        if (b.modo === 'fija') { i.dhcp = false; i.ipv4 = [b.direccion]; i.puerta_enlace = b.puerta_enlace ? [b.puerta_enlace] : []; }
        else { i.dhcp = true; i.ipv4 = ['192.168.0.77/24']; i.puerta_enlace = ['192.168.0.1']; }
        if (dns.length) R.dns = dns;
      };
      if (wifi) {
        // Lo guardado cambia ya (como el estado del núcleo); la conexión llega a los 2 s si la clave es buena.
        const red = REDES.find((r) => r.ssid === b.ssid);
        const buena = b.modo === 'quitar' || (red && (red.segura ? b.clave === WIFI_CLAVE : !b.clave));
        if (b.modo === 'quitar') { W.guardada = null; W.clave = ''; }
        else { W.guardada = { ssid: b.ssid, prioridad: b.prioridad === 'wifi' ? 'wifi' : 'cable', modo: b.modo, con_clave: !!b.clave }; W.clave = b.clave || ''; }
        R.pendiente.aplicar = () => {
          if (R.pendiente.aplicado) return;
          R.pendiente.aplicado = true;
          if (b.modo === 'quitar') wifiSoltar();
          else if (buena) { wifiConectar(b.ssid); if (b.modo === 'fija') { i.dhcp = false; i.ipv4 = [b.direccion]; i.puerta_enlace = b.puerta_enlace ? [b.puerta_enlace] : []; } }
          else wifiSoltar();
          if (dns.length) R.dns = dns;
        };
        setTimeout(() => { if (R.pendiente && R.pendiente.token === token) R.pendiente.aplicar(); }, 2000);
        if (buena && b.modo === 'dhcp') setTimeout(() => { if (R.pendiente && R.pendiente.token === token) { clearTimeout(R.pendiente.temporizador); R.pendiente = null; } }, 3500);
      } else {
        setTimeout(() => { if (R.pendiente && R.pendiente.token === token) R.pendiente.aplicar(); }, 2000);
        // Con DHCP el núcleo confirma solo en cuanto hay concesión (aquí, 1,5 s después de aplicar).
        if (!nuevaIp) setTimeout(() => { if (R.pendiente && R.pendiente.token === token) { clearTimeout(R.pendiente.temporizador); R.pendiente = null; } }, 3500);
      }
      return json(res, 200, {
        token, segundos: SEG, aplica_en: 2, interfaz: i.nombre, nueva_ip: nuevaIp,
        confirmar_en: nuevaIp ? `http://127.0.0.1:${puerto}/#/red/confirmar/${token}` : null,
      }), true;
    }
    return error(res, 404, 'No existe.'), true;
  }

  // ---------- Cortafuegos («Contrato de S4i»): ufw simulado ----------
  // Con --cf-sin-ufw → 501; con --cf-sin-ayudante → 503; --cf-segundos N para la cuenta atrás.
  const CF_SEG = Number(valor('cf-segundos', 60));
  const PC = 8080;
  const CF = {
    activo: false, por_defecto: 'deny (incoming), allow (outgoing), disabled (routed)', pendiente: null,
    reglas: [
      { texto: 'allow from 192.168.0.0/24 to any port 5000 proto tcp', accion: 'allow', puerto: '5000', proto: 'tcp', desde: '192.168.0.0/24', nota: 'Crewdeck: frigate solo en casa' },
      { texto: 'deny 5353/udp', accion: 'deny', puerto: '5353', proto: 'udp', desde: null, nota: 'Crewdeck' },
    ],
  };
  const incluye = (p, n) => String(p || '').split(',').some((x) => { const [a, b] = x.split(':'); return b === undefined ? Number(a) === n : Number(a) <= n && n <= Number(b); });
  const abreTodo = (reglas, n) => reglas.some((r) => r.accion === 'allow' && !r.desde && (!r.proto || r.proto === 'tcp') && incluye(r.puerto, n));
  const puertoValido = (p) => {
    const n = (x) => /^\d{1,5}$/.test(x) && Number(x) >= 1 && Number(x) <= 65535;
    const [a, b, c] = p.split(':');
    return c === undefined && (b === undefined ? n(a) : n(a) && n(b) && Number(a) < Number(b));
  };
  const cidr = (d) => { const [ip, m] = d.split('/'); return IPV4.test(ip) && (m === undefined || (/^\d{1,2}$/.test(m) && Number(m) <= 32)); };
  const ponerRegla = (accion, puerto, proto, desde, nota) => {
    const texto = desde ? `${accion} from ${desde} to any port ${puerto}${proto ? ` proto ${proto}` : ''}` : `${accion} ${puerto}${proto ? `/${proto}` : ''}`;
    CF.reglas.push({ texto, accion, puerto, proto: proto || null, desde: desde || null, nota });
    return texto;
  };
  const vistaCf = () => {
    const visto = new Set(), puertos = [];
    for (const p of R.puertos) {
      if (p.solo_local || visto.has(p.puerto + p.proto)) continue;
      visto.add(p.puerto + p.proto);
      const abre = (r) => r.accion === 'allow' && incluye(r.puerto, p.puerto);
      const llega = p.contenedor ? 'docker' : !CF.activo ? 'abierto'
        : CF.reglas.some((r) => abre(r) && !r.desde && (!r.proto || r.proto === p.proto)) ? 'abierto'
          : CF.reglas.some(abre) ? 'limitado' : 'cerrado';
      puertos.push({ puerto: p.puerto, proto: p.proto, proceso: p.proceso, desde_fuera: llega });
    }
    return {
      activo: CF.activo, por_defecto: CF.por_defecto, pendiente: !!CF.pendiente, puerto_crewdeck: PC,
      aviso_docker: 'Los puertos que publican las apps de Docker no pasan por este cortafuegos: Docker los abre por su cuenta. Para cerrar uno, quítalo de la app.',
      reglas: CF.reglas.map((r) => ({ ...r, protegida: CF.activo && r.accion === 'allow' && !r.desde && r.puerto === String(PC) })),
      puertos,
    };
  };
  const apagarCf = () => { if (CF.pendiente) clearTimeout(CF.pendiente.temporizador); CF.pendiente = null; CF.activo = false; };

  async function apiCortafuegos(req, res, ruta, m, cuerpo, yo, exigir) {
    const base = '/api/sistema/cortafuegos';
    if (ruta !== base && !ruta.startsWith(base + '/')) return false;
    const b = cuerpo || {};
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Esto solo lo puede hacer un administrador'), true;
    if (opcion('cf-sin-ufw')) return error(res, 501, 'Este equipo no tiene ufw (el cortafuegos de Ubuntu): instálalo con «sudo apt install ufw»'), true;
    if (opcion('cf-sin-ayudante')) return error(res, 503, 'El ayudante del sistema no está en marcha'), true;
    if (m === 'GET' && ruta === base) return json(res, 200, vistaCf()), true;
    if (m === 'POST' && (ruta === base + '/activar' || ruta === base + '/desactivar')) {
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      if (ruta.endsWith('/desactivar')) { apagarCf(); return json(res, 200, { activo: false }), true; }
      if (CF.pendiente) return error(res, 409, 'Ya hay una activación esperando confirmación'), true;
      if (CF.activo) return error(res, 409, 'El cortafuegos ya está activo'), true;
      const puestas = [];
      if (!abreTodo(CF.reglas, PC)) { ponerRegla('allow', String(PC), 'tcp', null, 'Crewdeck: panel'); puestas.push(`${PC}/tcp (Crewdeck)`); }
      if (!abreTodo(CF.reglas, 22)) { ponerRegla('allow', '22', 'tcp', null, 'Crewdeck: SSH'); puestas.push('22/tcp (SSH)'); }
      if (!CF.reglas.some((r) => r.nota === 'Crewdeck: SMB')) { ponerRegla('allow', '139,445', 'tcp', null, 'Crewdeck: SMB'); ponerRegla('allow', '137,138', 'udp', null, 'Crewdeck: SMB'); puestas.push('SMB (carpetas compartidas)'); }
      CF.activo = true;
      const token = require('crypto').randomBytes(24).toString('hex');
      CF.pendiente = { token, temporizador: setTimeout(apagarCf, CF_SEG * 1000) };
      return json(res, 200, { token, segundos: CF_SEG, reglas_puestas: puestas }), true;
    }
    if (m === 'POST' && ruta === base + '/confirmar') {
      if (typeof b.token !== 'string' || !/^[0-9a-f]{48}$/i.test(b.token)) return error(res, 400, 'Confirmación no válida'), true;
      if (!CF.pendiente || CF.pendiente.token !== b.token) return error(res, 410, 'No hay nada que confirmar (¿pasaron los 60 s?)'), true;
      clearTimeout(CF.pendiente.temporizador); CF.pendiente = null;
      return json(res, 200, { confirmado: true }), true;
    }
    if (m === 'POST' && ruta === base + '/reglas') {
      const accion = b.accion;
      if (accion !== 'allow' && accion !== 'deny') return error(res, 400, 'La acción debe ser «allow» (permitir) o «deny» (bloquear)'), true;
      const puerto = String(b.puerto || '').trim();
      if (!puertoValido(puerto)) return error(res, 400, 'Puerto no válido: un número de 1 a 65535 o un rango como 6000:6010'), true;
      const proto = b.proto || 'tcp';
      if (!['tcp', 'udp', 'ambos'].includes(proto)) return error(res, 400, 'Protocolo no válido: tcp, udp o ambos'), true;
      if (proto === 'ambos' && puerto.includes(':')) return error(res, 400, 'Un rango de puertos necesita tcp o udp'), true;
      const desde = String(b.desde || '').trim();
      if (desde && !cidr(desde)) return error(res, 400, '«Desde» no válido: una IPv4 (192.168.0.20) o una red (192.168.0.0/24)'), true;
      const nota = String(b.nota || '').trim();
      if ([...nota].length > 40 || !/^[\p{L}\p{N} ._-]*$/u.test(nota)) return error(res, 400, 'La nota admite hasta 40 letras, números, espacios y . - _'), true;
      if (accion === 'deny' && Number(puerto) === PC && !puerto.includes(':')) return error(res, 400, `No se puede bloquear el puerto de Crewdeck (${PC}): te quedarías fuera`), true;
      const regla = ponerRegla(accion, puerto, proto === 'ambos' ? null : proto, desde, nota ? `Crewdeck: ${nota}` : 'Crewdeck');
      return json(res, 201, { regla }), true;
    }
    const mq = /^\/api\/sistema\/cortafuegos\/reglas\/(\d+)$/.exec(ruta);
    if (m === 'DELETE' && mq) {
      const i = Number(mq[1]) - 1, r = CF.reglas[i];
      if (!r) return error(res, 404, 'Esa regla no existe'), true;
      const sin = CF.reglas.filter((_, j) => j !== i);
      if (CF.activo && abreTodo(CF.reglas, PC) && !abreTodo(sin, PC)) return error(res, 409, `Es la regla que deja entrar a Crewdeck (${PC}): si la quitas con el cortafuegos activo te quedarías fuera`), true;
      CF.reglas = sin;
      return json(res, 200, { quitada: r.texto }), true;
    }
    return error(res, 404, 'No existe.'), true;
  }
  return { apiRed, apiCortafuegos };
};
