// Crewdeck instalado como app (PWA, ene-2027): abre sin conexión con la última versión de la interfaz y muestra las
// notificaciones Web Push aunque la app esté cerrada (en iPhone es la única forma). No guarda datos de la API.
'use strict';
const CASCARA = 'crewdeck-panel-v1';
const BASE = ['/', '/app.js', '/estilo.css', '/crewdeck.webmanifest', '/iconos/crewdeck.svg', '/iconos/crewdeck-192.png'];

self.addEventListener('install', (ev) => {
  ev.waitUntil(caches.open(CASCARA).then((c) => c.addAll(BASE)).catch(() => {}).then(() => self.skipWaiting()));
});
self.addEventListener('activate', (ev) => {
  ev.waitUntil(caches.keys().then((ks) => Promise.all(ks.filter((k) => k.startsWith('crewdeck-panel-v') && k !== CASCARA).map((k) => caches.delete(k))))
    .then(() => self.clients.claim()));
});

// La interfaz, primero de la red (siempre la versión del servidor); sin conexión, la guardada.
async function deRed(req, clave) {
  try {
    const r = await fetch(req);
    if (r.ok && r.type === 'basic') (await caches.open(CASCARA)).put(clave, r.clone());
    return r;
  } catch (e) {
    const g = await caches.match(clave, { cacheName: CASCARA, ignoreSearch: true });
    if (g) return g;
    throw e;
  }
}
self.addEventListener('fetch', (ev) => {
  const req = ev.request, u = new URL(req.url);
  if (req.method !== 'GET' || u.origin !== self.location.origin || u.pathname.startsWith('/api/') || u.pathname.startsWith('/chat')) return;
  if (req.mode === 'navigate') { ev.respondWith(deRed(req, '/')); return; }
  if (BASE.includes(u.pathname) || u.pathname.startsWith('/iconos/')) ev.respondWith(deRed(req, u.pathname));
});

// ---- Web Push (compartido con chat-sw.js) ----
// Safari retira la suscripción si un push no muestra nada: en Apple siempre se enseña. En los demás, si la app está a
// la vista ya sale el aviso dentro, y no se repite.
const APPLE = /Safari/.test(self.navigator.userAgent) && !/Chrome|Chromium|Android|Edg\//.test(self.navigator.userAgent);
self.addEventListener('push', (ev) => {
  let d = {};
  try { d = ev.data ? ev.data.json() : {}; } catch (e) { d = { cuerpo: ev.data ? ev.data.text() : '' }; }
  ev.waitUntil(self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((cs) => {
    if (!APPLE && cs.some((c) => c.visibilityState === 'visible' && c.focused)) return null;
    return self.registration.showNotification(d.titulo || 'Crewdeck', {
      body: d.cuerpo || '', tag: d.tag || undefined, renotify: !!d.tag, icon: '/iconos/crewdeck-192.png', badge: '/iconos/crewdeck-192.png', data: { url: d.url || '/' },
    });
  }));
});
self.addEventListener('notificationclick', (ev) => {
  ev.notification.close();
  const url = new URL((ev.notification.data && ev.notification.data.url) || '/', self.location.origin);
  if (url.origin !== self.location.origin) return;
  ev.waitUntil(self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((cs) => {
    const c = cs.find((x) => !new URL(x.url).pathname.startsWith('/chat'));
    if (c) return c.focus().then((w) => ((w || c).navigate ? (w || c).navigate(url.href) : null)).catch(() => null);
    return self.clients.openWindow(url.href);
  }));
});
