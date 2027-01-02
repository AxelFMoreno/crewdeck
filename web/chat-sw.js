// Crewdeck Chat (encargo 52): la app abre sin conexión con lo último que se vio de las salas,
// y muestra los avisos del sistema (en Android solo se pueden desde aquí).
'use strict';
const CASCARA = 'crewdeck-chat-v2', DATOS = 'crewdeck-chat-datos';
const BASE = ['/chat', '/app.js', '/estilo.css', '/chat.webmanifest', '/iconos/chat.svg', '/iconos/chat-192.png'];
// Lo que se guarda para leer sin conexión. Nada de lo que escribe, ni el flujo de eventos.
const GUARDAR = /^\/api\/(salas(\/\d+(\/mensajes)?)?|agentes|usuarios|estado|yo|yo\/avisos|chat\/app|aprobaciones)$/;

self.addEventListener('install', (ev) => {
  ev.waitUntil(caches.open(CASCARA).then((c) => c.addAll(BASE)).then(() => self.skipWaiting()));
});
self.addEventListener('activate', (ev) => {
  ev.waitUntil(caches.keys().then((ks) => Promise.all(ks.filter((k) => k.startsWith('crewdeck-chat-v') && k !== CASCARA).map((k) => caches.delete(k))))
    .then(() => self.clients.claim()));
});

async function deRed(req, cache, clave) {
  try {
    const r = await fetch(req);
    if (r.status === 401) await caches.delete(DATOS); // sesión cerrada o caducada: fuera lo guardado
    else if (r.ok) (await caches.open(cache)).put(clave, r.clone());
    return r;
  } catch (e) {
    const g = await caches.match(clave, { cacheName: cache, ignoreSearch: cache === CASCARA });
    if (g) return g;
    throw e;
  }
}

self.addEventListener('fetch', (ev) => {
  const req = ev.request, u = new URL(req.url);
  if (req.method !== 'GET' || u.origin !== self.location.origin) return;
  if (u.pathname.startsWith('/api/')) {
    if (GUARDAR.test(u.pathname)) ev.respondWith(deRed(req, DATOS, req));
    return;
  }
  if (req.mode === 'navigate') { ev.respondWith(deRed(req, CASCARA, '/chat')); return; }
  if (BASE.includes(u.pathname) || u.pathname.startsWith('/iconos/')) ev.respondWith(deRed(req, CASCARA, u.pathname));
});

// Web Push (ene-2027): avisos con la app cerrada. Safari retira la suscripción si un push no muestra nada: en Apple
// siempre se enseña; en los demás, si la app está a la vista ya sale el aviso dentro.
const APPLE = /Safari/.test(self.navigator.userAgent) && !/Chrome|Chromium|Android|Edg\//.test(self.navigator.userAgent);
self.addEventListener('push', (ev) => {
  let d = {};
  try { d = ev.data ? ev.data.json() : {}; } catch (e) { d = { cuerpo: ev.data ? ev.data.text() : '' }; }
  ev.waitUntil(self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((cs) => {
    if (!APPLE && cs.some((c) => c.visibilityState === 'visible' && c.focused)) return null;
    return self.registration.showNotification(d.titulo || 'Crewdeck Chat', {
      body: d.cuerpo || '', tag: d.tag || undefined, renotify: !!d.tag, icon: '/iconos/chat-192.png', badge: '/iconos/chat-192.png', data: { url: d.url || '/chat' },
    });
  }));
});

self.addEventListener('notificationclick', (ev) => {
  ev.notification.close();
  // Solo direcciones de este mismo Crewdeck (auditoría 2027-01-02, como en sw.js).
  const u = new URL((ev.notification.data && ev.notification.data.url) || '/chat', self.location.origin);
  if (u.origin !== self.location.origin) return;
  const url = u.href;
  ev.waitUntil(self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((cs) => {
    const c = cs.find((x) => new URL(x.url).pathname.startsWith('/chat'));
    if (c) return c.focus().then((w) => (w || c).navigate ? (w || c).navigate(url) : null).catch(() => null);
    return self.clients.openWindow(url);
  }));
});
