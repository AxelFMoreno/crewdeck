/* API falsa del encargo 56: complementos (la caja de pruebas y, desde el 2026-12-24, Modelado 3D, Buscador y
   Multimedia, estos solo en este servidor).
   - GET /api/complementos, POST /api/complementos/{que}/instalar
   - PATCH/DELETE /api/complementos/instalados/{id}, POST /api/complementos/instalados/{id}/probar
   La instalación pasa por dos fases (una por consulta) y queda lista; con --caja-falla, falla.
   Una dirección con «error» devuelve errores de consola y de red. */
'use strict';

// Un PNG de verdad de 2×2 (la captura de mentira).
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAFklEQVR4nGP8z8DAwMDAxMDAwMDAAAANHQEDasKb6QAAAABJRU5ErkJggg==';
const CATALOGO = [
  ['pruebas', 'Caja de pruebas', 'Playwright y Chromium en un contenedor: tus agentes abren tus webs, sacan capturas y ven los errores sin tocar tu equipo.', true, null],
  ['modelado', 'Modelado 3D', 'Tus agentes hacen modelos 3D escribiéndolos en código: 3dbuildllm para formas orgánicas y Sculta para piezas en milímetros. Devuelven la imagen y las mallas (GLB, STL, 3MF) y pueden publicarlas en la sala.', true, 'Usa 3dbuildllm (o-bin, MIT) y Sculta (wrong-nebula, GPL-3.0): la imagen se construye en tu servidor desde su código.'],
  ['buscador', 'Buscador', 'SearXNG: tus agentes buscan en internet y reciben títulos, direcciones y resúmenes, sin abrir su salida a todos los sitios.', true, 'SearXNG (AGPL-3.0).'],
  ['ia-local', 'IA local', 'Ollama (y Open WebUI) para tareas baratas o privadas, con tu GPU si la hay. Sus modelos se usan como agentes en las salas.', false, 'Se instala en Ajustes → IA local.'],
  ['git-local', 'Git local', 'Forgejo: el historial de todo, sin depender de GitHub.', false, 'Se instala desde Repositorios, con «Instalar Forgejo».'],
  ['compilador', 'Compilador', 'Apps Android y otros proyectos, compilados fuera de tu equipo.', false, null],
  ['multimedia', 'Multimedia', 'Quitar fondos (rembg), convertir y recortar video y audio (ffmpeg) y trabajar con PDF (texto, imágenes, unir).', true, 'rembg (MIT), ffmpeg, poppler y qpdf.'],
  ['dlna', 'Televisores y bocinas (DLNA)', 'Que la tele, la consola o las bocinas de la casa vean tus carpetas de películas, música y fotos sin instalar nada.', false, 'Se enciende en Ajustes → Televisores y bocinas.'],
];
const FASES = ['Bajando la imagen de Playwright (unos 2 GB)…', 'Instalando Playwright…'];
const SOLO_AQUI = ['modelado', 'buscador', 'multimedia'];
const DETALLES = {
  pruebas: ['Se bajan unos 2 GB.', 'Abre las direcciones que le pidan, también las de tu red. Cada prueba queda en la bitácora.', 'url'],
  modelado: ['Se bajan unos 3 GB y se compila Sculta: puede tardar más de media hora.', 'Cada modelo se procesa sin red en un contenedor desechable. Queda en la bitácora.', null],
  buscador: ['Se baja unos 300 MB.', 'Las búsquedas salen a internet desde el buscador y quedan en la bitácora. No abre páginas.', 'buscar'],
  multimedia: ['Se bajan unos 2 GB (con el modelo para quitar fondos).', 'Cada trabajo se hace sin red en un contenedor desechable, hasta 100 MB. Queda en la bitácora.', null],
};

module.exports = ({ json, error, opcion, nombreEquipo, equipos }) => {
  const I = [];
  let sig = 1;
  const ahora = () => Math.floor(Date.now() / 1000);
  const destinos = () => [{ id: 0, nombre: nombreEquipo(), este_servidor: true }, ...equipos().filter((e) => !e.local && e.via !== 'agente').map((e) => ({ id: e.id, nombre: e.nombre, este_servidor: false }))];
  const nombre = (id) => (destinos().find((d) => d.id === id) || {}).nombre || null;
  function avanzar(i) {
    if (i.estado !== 'preparando') return;
    if (i.paso < FASES.length) { i.fase = FASES[i.paso++]; return; }
    if (opcion('caja-falla')) Object.assign(i, { estado: 'error', fase: null, error: 'El usuario de ese equipo no puede usar Docker (añádelo al grupo docker)' });
    else Object.assign(i, { estado: 'lista', fase: null, error: null });
  }
  const vista = (i) => ({ id: i.id, complemento: i.complemento, equipo: i.equipo, estado: i.estado, fase: i.fase, error: i.error, agentes: i.agentes, creado: i.creado, equipo_nombre: nombre(i.equipo) });

  async function apiComplementos(req, res, ruta, m, b, yo, exigir) {
    if (ruta !== '/api/complementos' && !ruta.startsWith('/api/complementos/')) return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
    b = b || {};
    if (ruta === '/api/complementos' && m === 'GET') {
      I.forEach(avanzar);
      return json(res, 200, { complementos: CATALOGO.map(([id, n, para, inst, nota]) => ({ id, nombre: n, para, instalable: inst, nota, enlace: { 'ia-local': '#/ajustes/ia-local', dlna: '#/ajustes/dlna' }[id] || null, instalados: I.filter((i) => i.complemento === id).map(vista),
        solo_aqui: SOLO_AQUI.includes(id), tam: (DETALLES[id] || [''])[0], agentes_texto: (DETALLES[id] || ['', ''])[1], probar: (DETALLES[id] || [])[2] || null })), destinos: destinos(), imagen: 'mcr.microsoft.com/playwright:v1.49.1-noble' }), true;
    }
    let mm = /^\/api\/complementos\/([a-z-]+)\/instalar$/.exec(ruta);
    if (mm && m === 'POST') {
      const c = CATALOGO.find((x) => x[0] === mm[1]);
      if (!c) return error(res, 404, 'Ese complemento no existe'), true;
      if (!c[3]) return error(res, 409, 'Ese complemento aún no se puede instalar'), true;
      if (!destinos().some((d) => d.id === b.equipo)) return error(res, 400, 'En ese equipo no se puede instalar: elige este servidor o uno vinculado por SSH'), true;
      if (SOLO_AQUI.includes(c[0]) && b.equipo !== 0) return error(res, 400, 'Este complemento se instala solo en este servidor'), true;
      if (!exigir(b.mi_contrasena)) return error(res, 403, 'La contraseña actual no es correcta'), true;
      let i = I.find((x) => x.complemento === c[0] && x.equipo === b.equipo);
      if (i && i.estado === 'preparando') return error(res, 409, 'Ya se está instalando en ese equipo'), true;
      if (i && i.estado === 'lista') return error(res, 409, 'Ya está instalada en ese equipo'), true;
      if (!i) { i = { id: sig++, complemento: c[0], equipo: b.equipo, agentes: true, creado: ahora() }; I.push(i); }
      Object.assign(i, { estado: 'preparando', fase: null, error: null, paso: 0 });
      return json(res, 202, { id: i.id, estado: 'preparando' }), true;
    }
    mm = /^\/api\/complementos\/instalados\/(\d+)(\/probar)?$/.exec(ruta);
    const i = mm && I.find((x) => x.id === Number(mm[1]));
    if (!mm) return error(res, 404, 'No existe'), true;
    if (!i) return error(res, 404, 'Ese complemento no está instalado'), true;
    if (mm[2] && m === 'POST') {
      if (i.estado !== 'lista') return error(res, 409, 'Aún no está listo'), true;
      if (i.complemento === 'buscador') {
        if (!String(b.q || '').trim()) return error(res, 400, 'Escribe qué buscar'), true;
        return json(res, 200, { resultados: [
          { titulo: 'Pozole rojo tradicional', url: 'https://recetas.example/pozole-rojo', resumen: 'Receta paso a paso del pozole rojo con maíz cacahuazintle, chile guajillo y ancho.', motor: 'duckduckgo' },
          { titulo: 'Pozole - Wikipedia', url: 'https://es.wikipedia.org/wiki/Pozole', resumen: 'El pozole es un caldo hecho a base de granos de maíz de la variedad cacahuazintle.', motor: 'wikipedia' },
        ] }), true;
      }
      if (i.complemento !== 'pruebas') return error(res, 400, 'Este complemento no se prueba desde aquí'), true;
      if (!/^https?:\/\/[^\s"'`\\<>]+$/i.test(String(b.url || '').trim())) return error(res, 400, 'Solo se prueban direcciones http:// o https://'), true;
      const malo = /error/.test(b.url);
      return json(res, 200, { estado: malo ? 500 : 200, url: b.url, titulo: malo ? 'Error' : 'Mi web', consola: malo ? ['Uncaught ReferenceError: x is not defined'] : [], red: malo ? ['500 ' + b.url] : [], error: null, captura: PNG }), true;
    }
    if (m === 'PATCH') { i.agentes = !!b.agentes; return json(res, 200, vista(i)), true; }
    if (m === 'DELETE') {
      if (i.estado === 'preparando') return error(res, 409, 'Espera a que termine de instalarse'), true;
      I.splice(I.indexOf(i), 1);
      return json(res, 200, { id: i.id, quitado: true }), true;
    }
    return error(res, 405, 'Método no permitido'), true;
  }
  return { apiComplementos };
};
