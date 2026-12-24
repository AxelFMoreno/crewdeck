/* API falsa del encargo 64: IA local (Ollama y Open WebUI).
   - GET /api/ia-local, GET /api/ia-local/gpu?equipo=, POST /api/ia-local/instalar
   - POST /api/ia-local/servidores, DELETE /api/ia-local/servidores/{id}
   - POST|DELETE /api/ia-local/servidores/{id}/modelos, POST /api/ia-local/agentes, PUT /api/ia-local/agentes/{id}
   - PUT /api/ia-local/servidores/{id} (apagar_min), POST /api/ia-local/servidores/{id}/energia (encender|apagar),
     PUT /api/equipos/{id}/mac (la MAC del equipo de la IA)
   Opciones: --ia-detectado (hay un Ollama en este servidor sin añadir), --ia (uno ya instalado con un modelo),
   --ia-gpu (este servidor tiene una NVIDIA lista), --ia-caido (el Ollama instalado no responde),
   --ia-remoto (otro instalado en nas-casa «solo a través de Crewdeck», apagado y sin MAC conocida),
   --ia-sin-sudo (el usuario de nas-casa no puede apagar sin contraseña).
   La instalación, las bajadas y el encendido avanzan una fase por consulta. */
'use strict';

const SUGERIDOS = [['llama3.2:1b', '1,3 GB', 'El más ligero: para equipos modestos y sin GPU.'], ['llama3.2:3b', '2 GB', 'Rápido y suficiente para tareas sencillas; va bien sin GPU.'],
  ['gemma3:4b', '3,3 GB', 'Equilibrado, de Google; mejor con GPU.'], ['qwen2.5:7b', '4,7 GB', 'Buen español y razonamiento; pide GPU o paciencia.'], ['qwen2.5-coder:7b', '4,7 GB', 'Para programar.']];
const FASES = ['Revisando la GPU…', 'Bajando Ollama…', 'Arrancando Ollama…', 'Esperando a que Ollama responda…'];
const URL_LOCAL = 'http://127.0.0.1:11434';
const modeloValido = (m) => typeof m === 'string' && /^[A-Za-z0-9][A-Za-z0-9._:/-]{0,149}$/.test(m) && !m.includes('..');
const mismo = (a, b) => (a.includes(':') ? a : a + ':latest') === (b.includes(':') ? b : b + ':latest');

module.exports = ({ json, error, opcion, nombreEquipo, equipos, agentes, nuevoAgente, vista, salas, alSala }) => {
  const SV = [];
  const MACS = {};
  let sig = 1;
  const ahora = () => Math.floor(Date.now() / 1000);
  const destinos = () => [{ id: 0, nombre: nombreEquipo(), este_servidor: true }, ...equipos().filter((e) => !e.local && e.via !== 'agente').map((e) => ({ id: e.id, nombre: e.nombre, este_servidor: false }))];
  const gpuDe = (equipo) => (equipo === 0 && opcion('ia-gpu') ? { gpu: 'nvidia', uso: 'nvidia', nombre: 'NVIDIA GeForce RTX 3060, 12288 MiB', lista: true, aviso: null, imagen: 'ollama/ollama:0.12.6' }
    : equipo === 0 ? { gpu: 'cpu', uso: 'cpu', nombre: null, lista: true, aviso: 'No se encontró una GPU compatible (NVIDIA o AMD): irá con el procesador. Usa modelos pequeños.', imagen: 'ollama/ollama:0.12.6' }
      : { gpu: 'nvidia', uso: 'cpu', nombre: null, lista: false, aviso: 'Hay una GPU NVIDIA, pero Docker no la puede usar: falta NVIDIA Container Toolkit. Se instala sin GPU (más lento).', imagen: 'ollama/ollama:0.12.6' });
  if (opcion('ia')) SV.push({ id: sig++, nombre: 'Ollama en ' + nombreEquipo(), url: URL_LOCAL, equipo: 0, instalado: true, gpu: opcion('ia-gpu') ? 'nvidia' : 'cpu', webui: true, estado: 'lista', fase: null, error: null, creado: ahora() - 3600,
    responde: !opcion('ia-caido'), modelos: [{ nombre: 'llama3.2:3b', tam: 2019393189, familia: 'llama', parametros: '3.2B', cuantizacion: 'Q4_K_M' }], bajando: null, paso: 0 });
  if (opcion('ia-remoto')) {
    const eq = equipos().find((e) => e.nombre === 'nas-casa');
    if (eq) SV.push({ id: sig++, nombre: 'Ollama en nas-casa', url: `http://${eq.host}:11434`, equipo: eq.id, instalado: true, gpu: 'nvidia', webui: false, estado: 'lista', fase: null, error: null, creado: ahora() - 7200,
      responde: false, modelos: [{ nombre: 'qwen2.5:7b', tam: 4683087332, familia: 'qwen2', parametros: '7.6B', cuantizacion: 'Q4_K_M' }], bajando: null, paso: 0, exposicion: 'crewdeck', apagar_min: null, encendiendo: 0, apagado: false });
  }
  const detectado = { url: URL_LOCAL, version: '0.12.6', modelos: [{ nombre: 'gemma3:4b', tam: 3338801804, familia: 'gemma3', parametros: '4.3B', cuantizacion: 'Q4_K_M' }] };
  function avanzar(s) {
    if (s.estado === 'preparando') {
      if (s.paso < FASES.length) s.fase = FASES[s.paso++];
      else Object.assign(s, { estado: 'lista', fase: null, responde: true, gpu: gpuDe(s.equipo).uso });
    }
    if (s.encendiendo && !--s.encendiendo) s.responde = true;
    const b = s.bajando;
    if (b && b.estado === 'bajando') {
      if (b.modelo === 'no-existe:1b') Object.assign(b, { estado: 'error', error: 'Ollama dijo: pull model manifest: file does not exist' });
      else if (b.completado < b.total) Object.assign(b, { fase: 'pulling 6a0746a1ec1a', completado: Math.min(b.total, b.completado + b.total / 2) });
      else { s.bajando = { modelo: b.modelo, estado: 'lista' }; s.modelos.push({ nombre: b.modelo, tam: b.total, familia: 'llama', parametros: '1.2B', cuantizacion: 'Q8_0' }); }
    }
  }
  const usan = (s) => agentes().filter((a) => a.local && a.local.servidor === s.id).map((a) => ({ id: a.id, nombre: a.nombre, modelo: a.local.modelo }));
  const vistaS = (s) => {
    const eq = equipos().find((e) => e.id === s.equipo);
    return { id: s.id, nombre: s.nombre, url: s.url, equipo: s.equipo, instalado: s.instalado, gpu: s.gpu, webui: s.webui, estado: s.estado, fase: s.fase, error: s.error, creado: s.creado,
      equipo_nombre: s.equipo === 0 ? nombreEquipo() : eq ? eq.nombre : null, webui_host: s.equipo && eq ? eq.host : null, webui_puerto: 3080, webui_acceso: s.equipo === 0 && s.webui && s.instalado ? 7 : null, agentes: usan(s), bajando: s.bajando,
      responde: s.estado === 'lista' && s.responde, version: s.estado === 'lista' && s.responde ? '0.12.6' : null, modelos: s.estado === 'lista' && s.responde ? s.modelos : [],
      exposicion: s.exposicion || null, apagar_min: s.apagar_min || null,
      tunel: s.exposicion === 'crewdeck' ? (s.responde ? { abierto: true, abriendo: false, error: null } : { abierto: false, abriendo: false, error: 'No se pudo abrir el túnel SSH: el equipo no responde (¿está apagado?)' }) : undefined,
      energia: s.equipo && eq && !eq.local ? { puede: true, mac: MACS[s.equipo] || null, apagar_min: s.apagar_min || null, encendiendo: !!s.encendiendo, apagado: !!s.apagado, en_uso: false, error_apagar: null, sin_usar_seg: 60 } : { puede: false } };
  };

  async function apiIaLocal(req, res, ruta, m, b, yo, exigir) {
    const rm = /^\/api\/equipos\/(\d+)\/mac$/.exec(ruta);
    // La MAC es del equipo (la guarda y contesta Monitoreo): aquí solo se apunta para la tarjeta de la IA y se deja pasar.
    if (rm && m === 'PUT') {
      const mac = String((b || {}).mac || '').trim().toLowerCase();
      if (!mac || /^[0-9a-f]{2}(:[0-9a-f]{2}){5}$/.test(mac)) MACS[Number(rm[1])] = mac || null;
      return false;
    }
    if (ruta !== '/api/ia-local' && !ruta.startsWith('/api/ia-local/')) return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Esto solo lo puede hacer un administrador'), true;
    b = b || {};
    const q = new URL(req.url, 'http://x').searchParams;
    if (ruta === '/api/ia-local' && m === 'GET') {
      SV.forEach(avanzar);
      const hayLocal = SV.some((s) => s.url === URL_LOCAL);
      return json(res, 200, { servidores: SV.map(vistaS), detectado: opcion('ia-detectado') && !hayLocal ? { url: detectado.url, version: detectado.version } : null, destinos: destinos(),
        sugeridos: SUGERIDOS.map(([modelo, tam, para]) => ({ modelo, tam, para })), puerto_webui: 3080, minutos_apagar: [15, 30, 60] }), true;
    }
    if (ruta === '/api/ia-local/gpu' && m === 'GET') {
      const eq = Number(q.get('equipo') || 0);
      if (!destinos().some((d) => d.id === eq)) return error(res, 400, 'En ese equipo no se puede instalar: elige este servidor o uno vinculado por SSH'), true;
      return json(res, 200, gpuDe(eq)), true;
    }
    if (ruta === '/api/ia-local/instalar' && m === 'POST') {
      const d = destinos().find((x) => x.id === b.equipo);
      if (!d) return error(res, 400, 'En ese equipo no se puede instalar: elige este servidor o uno vinculado por SSH'), true;
      if (b.equipo !== 0 && !['red', 'crewdeck'].includes(b.exposicion)) return error(res, 400, 'Elige cómo se llega a Ollama en ese equipo: abierto en la red de casa o solo a través de Crewdeck'), true;
      if (b.webui && b.exposicion === 'crewdeck' && b.equipo !== 0) return error(res, 400, 'Open WebUI no se instala con «Solo a través de Crewdeck» en otro equipo'), true;
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      const url = b.equipo === 0 ? URL_LOCAL : `http://${(equipos().find((e) => e.id === b.equipo) || {}).host}:11434`;
      let s = SV.find((x) => x.url === url || (x.instalado && x.equipo === b.equipo));
      if (s && s.estado === 'preparando') return error(res, 409, 'Ya se está instalando en ese equipo'), true;
      if (s && s.instalado && s.estado === 'lista') return error(res, 409, 'Ya está instalado en ese equipo'), true;
      if (s && !s.instalado) return error(res, 409, 'Ya hay un Ollama en ese equipo en la lista: úsalo, o quítalo de la lista antes de instalar otro'), true;
      if (!s) { s = { id: sig++, nombre: 'Ollama en ' + d.nombre, url, equipo: b.equipo, instalado: true, gpu: null, creado: ahora(), modelos: [], bajando: null, responde: false }; SV.push(s); }
      Object.assign(s, { estado: 'preparando', fase: null, error: null, paso: 0, webui: !!b.webui, exposicion: b.equipo === 0 ? null : b.exposicion });
      return json(res, 202, { id: s.id, estado: 'preparando' }), true;
    }
    if (ruta === '/api/ia-local/servidores' && m === 'POST') {
      const url = String(b.url || '').trim().replace(/\/+$/, '').toLowerCase();
      if (!/^https?:\/\/[a-z0-9.-]+(:\d+)?$/.test(url)) return error(res, 400, 'Escribe solo el equipo y el puerto, por ejemplo http://192.168.0.20:11434'), true;
      if (/^https?:\/\/(8\.|1\.|ollama\.com)/.test(url)) return error(res, 400, 'Solo direcciones de tu casa: una IP privada, localhost o un nombre .local o .lan'), true;
      if (SV.some((s) => s.url === url)) return error(res, 409, 'Ese Ollama ya está en la lista'), true;
      const esLocal = url === URL_LOCAL;
      if (!(esLocal && opcion('ia-detectado')) && !/192\.168\.0\.20/.test(url)) return error(res, 502, `No contesta un Ollama en ${url}`), true;
      const s = { id: sig++, nombre: String(b.nombre || '').trim().slice(0, 40) || 'Ollama', url, equipo: esLocal ? 0 : null, instalado: false, gpu: null, webui: false, estado: 'lista', fase: null, error: null, creado: ahora(),
        responde: true, modelos: esLocal ? detectado.modelos.slice() : [], bajando: null };
      SV.push(s);
      return json(res, 201, { id: s.id, nombre: s.nombre, url, version: '0.12.6' }), true;
    }
    let mm = /^\/api\/ia-local\/servidores\/(\d+)(\/modelos|\/energia)?$/.exec(ruta);
    if (mm) {
      const s = SV.find((x) => x.id === Number(mm[1]));
      if (!s) return error(res, 404, 'Ese servidor de IA local no existe'), true;
      const otro = s.equipo && equipos().some((e) => e.id === s.equipo && !e.local);
      if (!mm[2] && m === 'PUT') {
        const min = b.apagar_min ? Number(b.apagar_min) : null;
        if (min !== null && ![15, 30, 60].includes(min)) return error(res, 400, 'Elige 15, 30 o 60 minutos'), true;
        if (min !== null && !otro) return error(res, 400, 'Este servidor no se apaga desde la IA local: solo el equipo de la tarjeta gráfica, si es otro'), true;
        if (min !== null && opcion('ia-sin-sudo')) return error(res, 409, 'Para apagarlo, el usuario «lucas» de ese equipo necesita poder usar «sudo systemctl poweroff» sin contraseña. Crewdeck se lo da con «Arreglar» en Equipos.'), true;
        s.apagar_min = min;
        return json(res, 200, { id: s.id, apagar_min: min }), true;
      }
      if (mm[2] === '/energia' && m === 'POST') {
        if (!otro) return error(res, 400, 'Este servidor no se enciende ni se apaga desde la IA local'), true;
        const nom = (equipos().find((e) => e.id === s.equipo) || {}).nombre;
        if (b.accion === 'encender') {
          if (!MACS[s.equipo]) return error(res, 409, 'Crewdeck no sabe la MAC de su equipo: escríbela en la tarjeta'), true;
          s.encendiendo = 2; s.apagado = false;
          return json(res, 200, { ok: true, mensaje: 'Enviado el aviso de encendido. Si el equipo tiene activado Wake-on-LAN, arrancará en un momento.' }), true;
        }
        if (b.accion === 'apagar') {
          if (String(b.confirmar || '').trim().toLowerCase() !== String(nom).toLowerCase()) return error(res, 428, `Para apagar, escribe el nombre del equipo (${nom})`), true;
          s.responde = false; s.apagado = true; s.encendiendo = 0;
          return json(res, 200, { ok: true, mensaje: `${nom} se está apagando` }), true;
        }
        return error(res, 400, 'La acción debe ser encender o apagar'), true;
      }
      if (!mm[2] && m === 'DELETE') {
        if (s.estado === 'preparando') return error(res, 409, 'Espera a que termine de instalarse'), true;
        const u = usan(s);
        if (u.length) return error(res, 409, `Lo usan estos agentes: ${u.map((a) => a.nombre).join(', ')}. Bórralos o cámbiales el Ollama antes.`), true;
        SV.splice(SV.indexOf(s), 1);
        const aviso = s.apagado ? 'No se pudo hablar con el equipo (el equipo no responde): sus contenedores se quedaron allí. Si vuelves a instalar en ese equipo, se reemplazan.' : null;
        return json(res, 200, { id: s.id, quitado: true, volumenes: s.instalado, aviso }), true;
      }
      if (mm[2] && m === 'POST') {
        const modelo = String(b.modelo || '').trim();
        if (!modeloValido(modelo)) return error(res, 400, 'Ese nombre de modelo no es válido (por ejemplo: llama3.2:3b)'), true;
        if (!s.responde) return error(res, 502, 'Ese Ollama no responde ahora'), true;
        if (s.bajando && s.bajando.estado === 'bajando') return error(res, 409, 'Ya se está bajando un modelo en ese Ollama: espera a que termine'), true;
        s.bajando = { modelo, estado: 'bajando', fase: 'pulling manifest', completado: 0, total: 1300000000 };
        return json(res, 202, { modelo, estado: 'bajando' }), true;
      }
      if (mm[2] && m === 'DELETE') {
        const modelo = q.get('modelo') || '';
        const u = usan(s).filter((a) => mismo(a.modelo, modelo));
        if (u.length) return error(res, 409, `Lo usan estos agentes: ${u.map((a) => a.nombre).join(', ')}. Cámbiales el modelo o bórralos antes.`), true;
        const i = s.modelos.findIndex((x) => x.nombre === modelo);
        if (i < 0) return error(res, 502, `Ollama dijo: model '${modelo}' not found`), true;
        s.modelos.splice(i, 1);
        return json(res, 200, { modelo, borrado: true }), true;
      }
    }
    if (ruta === '/api/ia-local/agentes' && m === 'POST') {
      const nombre = String(b.nombre || '').trim();
      if (!/^[\p{L}\p{N} ._-]{1,32}$/u.test(nombre)) return error(res, 400, 'El nombre debe tener de 1 a 32 caracteres: letras, números, espacio, punto o guion'), true;
      const s = SV.find((x) => x.id === b.servidor);
      if (!s) return error(res, 404, 'Ese servidor de IA local no existe'), true;
      const mod = s.modelos.find((x) => mismo(x.nombre, String(b.modelo || '')));
      if (!mod) return error(res, 400, `El modelo ${b.modelo} no está bajado en ese Ollama`), true;
      const ids = Array.isArray(b.salas) ? b.salas : [];
      if (ids.some((id) => !salas().some((x) => x.id === id))) return error(res, 400, 'Una de las salas ya no existe'), true;
      if (agentes().some((a) => a.nombre === nombre)) return error(res, 409, 'Ya hay un agente con ese nombre'), true;
      const a = nuevoAgente(nombre, 'ollama', { estado: 'funcionando', local: { servidor: s.id, servidor_nombre: s.nombre, url: s.url, modelo: mod.nombre } });
      ids.forEach((id) => alSala(salas().find((x) => x.id === id), a.id));
      return json(res, 201, vista(a)), true;
    }
    mm = /^\/api\/ia-local\/agentes\/(\d+)$/.exec(ruta);
    if (mm && m === 'PUT') {
      const a = agentes().find((x) => x.id === Number(mm[1]));
      if (!a) return error(res, 404, 'Ese agente no existe'), true;
      if (!a.local) return error(res, 400, 'Ese agente no es de IA local'), true;
      const s = SV.find((x) => x.id === a.local.servidor);
      const mod = s && s.modelos.find((x) => mismo(x.nombre, String(b.modelo || '')));
      if (!mod) return error(res, 400, `El modelo ${b.modelo} no está bajado en ese Ollama`), true;
      a.local.modelo = mod.nombre;
      return json(res, 200, vista(a)), true;
    }
    return error(res, 404, 'No existe'), true;
  }
  // Estado de un agente de IA local: «sin_conexion» si su Ollama no responde.
  const estadoAgente = (a) => { const s = SV.find((x) => a.local && x.id === a.local.servidor); return s && s.responde && s.estado === 'lista' ? 'funcionando' : 'sin_conexion'; };
  return { apiIaLocal, estadoAgente, servidores: () => SV.map(vistaS) };
};
