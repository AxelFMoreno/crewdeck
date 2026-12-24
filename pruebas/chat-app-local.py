# Prueba de Crewdeck Chat (encargo 52) con un núcleo de verdad en una carpeta temporal de esta máquina.
#   python3 -I pruebas/chat-app-local.py <binario crewdeck x86_64>
# Sin el ayudante (root) no se puede encender el túnel, así que el dominio del chat no se pone aquí: lo que filtra
# por dominio está en las pruebas unitarias (chat_app.rs) y en la VM con el túnel. Aquí: la app en /chat, el
# manifest y los iconos, /api/chat/app, el PIN de aprobaciones (contraseña, formato, quitar, bloqueo) y que sin
# dominio del chat las cabeceras del túnel no cambian nada.
import http.cookiejar, json, os, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18392
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-chat-')

class Nucleo:
    def __init__(self):
        self.u = f'http://127.0.0.1:{PUERTO}'
        self.op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self.log = open(os.path.join(DATOS, 'nucleo.log'), 'a+')
        self.p = None
    def arrancar(self):
        env = {'PATH': os.environ['PATH'], 'HOME': DATOS, 'CREWDECK_DATOS': DATOS, 'CREWDECK_PUERTO': str(PUERTO)}
        self.p = subprocess.Popen([BIN, 'servir'], stdout=self.log, stderr=subprocess.STDOUT, env=env)
        for _ in range(80):
            if self.api('GET', '/api/estado')[0] == 200: return
            time.sleep(.25)
    def parar(self):
        self.p.terminate()
        try: self.p.wait(10)
        except subprocess.TimeoutExpired: self.p.kill()
    def crudo(self, m, r, h=None):
        q = urllib.request.Request(self.u + r, method=m, headers=h or {})
        try:
            with self.op.open(q, timeout=30) as x: return x.status, {k.lower(): v for k, v in x.headers.items()}, x.read()
        except urllib.error.HTTPError as e: return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()
    def api(self, m, r, d=None, h=None):
        q = urllib.request.Request(self.u + r, method=m, data=json.dumps(d).encode() if d is not None else None, headers={'content-type': 'application/json', 'origin': self.u, **(h or {})})
        try:
            with self.op.open(q, timeout=30) as x: s, t = x.status, x.read()
        except urllib.error.HTTPError as e: s, t = e.code, e.read()
        except OSError as e: return 0, str(e)
        try: return s, json.loads(t or b'null')
        except ValueError: return s, t.decode(errors='replace')

CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar()
try:
    # ---------- La app ----------
    for r in ['/chat', '/chat/']:
        s, h, c = n.crudo('GET', r)
        t = c.decode()
        ok(s == 200 and 'text/html' in h.get('content-type', '') and h.get('cache-control') == 'no-cache', f'{r}: página ({s})')
        ok('<title>Crewdeck Chat</title>' in t and 'href="/chat.webmanifest"' in t and 'src="/app.js' in t and 'href="/estilo.css' in t and 'src="app.js' not in t, f'{r}: título, manifest y rutas absolutas')
        ok(h.get('x-frame-options') == 'DENY' and h.get('x-content-type-options') == 'nosniff', f'{r}: cabeceras de seguridad')
    s, h, c = n.crudo('GET', '/chat.webmanifest')
    man = json.loads(c)
    ok(s == 200 and 'manifest' in h.get('content-type', '') and h.get('cache-control') == 'no-cache', f'manifest: tipo y sin caché ({h.get("content-type")})')
    ok(man['scope'] == '/chat' and man['start_url'] == '/chat' and man['name'] == 'Crewdeck Chat', 'manifest: scope y start_url en /chat')
    for i in man['icons']:
        s, h, c = n.crudo('GET', i['src'])
        ok(s == 200 and h.get('content-type', '').startswith('image/') and len(c) > 300, f'icono {i["src"]} ({h.get("content-type")}, {len(c)} bytes)')
    s, h, c = n.crudo('GET', '/chat-sw.js')
    ok(s == 200 and 'javascript' in h.get('content-type', '') and h.get('cache-control') == 'no-cache' and b'notificationclick' in c, 'service worker: servido y sin caché')
    s, h, c = n.crudo('GET', '/')
    ok(s == 200 and b'<title>Crewdeck</title>' in c and b'chat.webmanifest' not in c, 'el panel sigue igual en /')

    # ---------- Cuenta ----------
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    s, _ = n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})
    ok(s == 200, f'cuenta de administrador ({s})')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})

    # ---------- /api/chat/app ----------
    s, r = n.api('GET', '/api/chat/app')
    ok(s == 200 and r == {'por_chat': False, 'panel': '/', 'pin': False}, f'/api/chat/app en casa: {r}')
    # Sin dominio del chat, lo que pone el túnel no cambia nada (falla cerrado solo cuando hay chat publicado).
    s, r = n.api('GET', '/api/chat/app', h={'cf-connecting-ip': '203.0.113.7', 'host': 'chat.midominio.com'})
    ok(s == 200 and r['por_chat'] is False, f'sin dominio del chat: Cf-Connecting-Ip y otro Host no lo vuelven chat ({r})')
    s, r = n.api('GET', '/api/salas', h={'cf-connecting-ip': '203.0.113.7', 'host': 'otro.midominio.com'})
    s2, _ = n.api('GET', '/api/bitacora', h={'cf-connecting-ip': '203.0.113.7', 'host': 'otro.midominio.com'})
    ok(s == 200 and s2 == 200, f'sin dominio del chat: el panel entero responde con cabeceras del túnel ({s}, {s2})')
    s, r = n.api('POST', '/api/tunel/comprobar')
    ok(s == 409, f'comprobar sin dominios: 409 ({s})')

    # ---------- PIN de aprobaciones ----------
    s, r = n.api('GET', '/api/yo/pin')
    ok(s == 200 and r == {'pin': False, 'propio': False}, f'sin PIN: {r}')
    s, r = n.api('PUT', '/api/yo/pin', {'pin': '2468'})
    ok(s in (400, 422), f'sin contraseña: {s}')
    s, r = n.api('PUT', '/api/yo/pin', {'pin': '2468', 'mi_contrasena': 'mala-' + secrets.token_hex(3)})
    ok(s == 403, f'contraseña equivocada: {s}')
    for malo in ['12', '123456789', '12a4', '']:
        s, r = n.api('PUT', '/api/yo/pin', {'pin': malo, 'mi_contrasena': CLAVE})
        ok(s == 400 and '4 a 8' in r.get('error', ''), f'PIN «{malo}»: {s}')
    s, r = n.api('PUT', '/api/yo/pin', {'pin': ' 2468 ', 'mi_contrasena': CLAVE})
    ok(s == 200 and r == {'pin': True, 'propio': True}, f'PIN puesto: {r}')
    ok(n.api('GET', '/api/chat/app')[1]['pin'] is True, '/api/chat/app sabe que hay PIN')
    s, r = n.api('GET', '/api/bitacora?tipo=sistema')
    ok(s == 200 and any('PIN de aprobaciones' in x.get('texto', '') for x in r.get('lineas', [])), 'queda en la bitácora')
    s, r = n.api('DELETE', '/api/yo/pin', {'mi_contrasena': CLAVE})
    ok(s == 200 and r == {'pin': False, 'propio': False}, f'PIN quitado: {r}')
    s, r = n.api('GET', '/api/yo/pin')
    ok(s == 200 and r['pin'] is False, 'sin PIN otra vez')

    # ---------- Aprobaciones: en casa nada cambia ----------
    s, r = n.api('POST', '/api/aprobaciones/999', {'decision': 'aprobar'})
    ok(s == 404, f'aprobar en casa no pide PIN (404 de una que no existe: {s})')

    # ---------- Sin sesión ----------
    n.op = urllib.request.build_opener()
    ok(n.api('GET', '/api/chat/app')[0] == 401 and n.api('GET', '/api/yo/pin')[0] == 401, 'sin sesión: 401')
finally:
    n.parar()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
