# Prueba del encargo 60 («Mi router») con un núcleo de verdad y un router de mentira (CREWDECK_PUERTA).
#   python3 -I pruebas/router-local.py <binario crewdeck x86_64>
import http.cookiejar, json, os, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18402
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-router60-')
class Nucleo:
    def __init__(self):
        self.u = f'http://127.0.0.1:{PUERTO}'
        self.op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self.log = open(os.path.join(DATOS, 'nucleo.log'), 'a+')
    def arrancar(self, extra=None):
        env = {'PATH': os.environ['PATH'], 'HOME': DATOS, 'CREWDECK_DATOS': DATOS, 'CREWDECK_PUERTO': str(PUERTO), **(extra or {})}
        self.p = subprocess.Popen([BIN, 'servir'], stdout=self.log, stderr=subprocess.STDOUT, env=env)
        for _ in range(80):
            if self.api('GET', '/api/estado')[0] == 200: return
            time.sleep(.25)
    def parar(self):
        self.p.terminate()
        try: self.p.wait(10)
        except subprocess.TimeoutExpired: self.p.kill()
    def api(self, m, r, d=None):
        q = urllib.request.Request(self.u + r, method=m, data=json.dumps(d).encode() if d is not None else None, headers={'content-type': 'application/json', 'origin': self.u})
        try:
            with self.op.open(q, timeout=60) as x: s, t = x.status, x.read()
        except urllib.error.HTTPError as e: s, t = e.code, e.read()
        except OSError as e: return 0, str(e)
        try: return s, json.loads(t or b'null')
        except ValueError: return s, t.decode(errors='replace')
    def crudo(self, m, r, b=None, tipo='application/octet-stream'):
        q = urllib.request.Request(self.u + r, method=m, data=b, headers={'content-type': tipo, 'origin': self.u})
        try:
            with self.op.open(q, timeout=60) as x: return x.status, dict(x.headers), x.read()
        except urllib.error.HTTPError as e: return e.code, dict(e.headers), e.read()



# ---------- Router de mentira: una página web en un puerto local, y un puerto cerrado ----------
import http.server, socket, threading
class Pagina(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        b = b'<html><title>Router</title></html>'
        self.send_response(200); self.send_header('content-type', 'text/html'); self.send_header('content-length', str(len(b))); self.end_headers(); self.wfile.write(b)
srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Pagina)
threading.Thread(target=srv.serve_forever, daemon=True).start()
PR = srv.server_address[1]
s_ = socket.socket(); s_.bind(('127.0.0.1', 0)); CERRADO = s_.getsockname()[1]; s_.close()

CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar({'CREWDECK_PUERTA': f'127.0.0.1:{PR}'})
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    ok(n.api('POST', '/api/usuarios', {'usuario': 'lucia', 'contrasena': 'otra-clave-123', 'rol': 'miembro', 'mi_contrasena': CLAVE})[0] == 201, 'un miembro')

    print('Lo que se ofrece')
    s, r = n.api('GET', '/api/accesos/router')
    url = f'http://127.0.0.1:{PR}'
    ok(s == 200 and r == {'puerta': '127.0.0.1', 'url': url, 'responde': True, 'ya': False, 'descartado': False}, f'la puerta, con página web ({r})')
    m = Nucleo()
    m.api('POST', '/api/sesion', {'usuario': 'lucia', 'contrasena': 'otra-clave-123'})
    ok(m.api('GET', '/api/accesos/router')[0] == 403 and m.api('POST', '/api/accesos/router', {})[0] == 403, 'un miembro no')

    print('Añadir')
    ok(n.api('GET', '/api/accesos')[1]['activo'] is False, 'Mis apps empieza apagado')
    s, r = n.api('POST', '/api/accesos/router', {'compartido': False})
    ok(s == 201 and r['nombre'] == 'Mi router' and r['tipo'] == 'local' and r['url'] == url and not r['compartido'], f'añadido como acceso de la red de casa ({s} {r})')
    s, l = n.api('GET', '/api/accesos')
    ok(l['activo'] is True and [a['nombre'] for a in l['accesos']] == ['Mi router'], 'y Mis apps se enciende')
    ok(n.api('GET', '/api/accesos/router')[1]['ya'] is True, 'ya no se ofrece')
    s, r = n.api('POST', '/api/accesos/router', {'compartido': True})
    ok(s == 409, f'otra vez: 409 ({s})')
    ok(m.api('GET', '/api/accesos')[1]['accesos'] == [], 'el suyo no lo ve lucia')
    s, b = n.api('GET', '/api/bitacora?tipo=sistema')
    ok('añadió «Mi router»' in json.dumps(b, ensure_ascii=False), 'queda en la bitácora')

    print('Descartar')
    n.api('DELETE', f'/api/accesos/{l["accesos"][0]["id"]}')
    ok(n.api('GET', '/api/accesos/router')[1]['ya'] is False, 'si lo quita, se vuelve a ofrecer')
    ok(n.api('POST', '/api/accesos/router/descartar')[0] == 200 and n.api('GET', '/api/accesos/router')[1]['descartado'] is True, '«No, gracias» se recuerda')
    s, r = n.api('POST', '/api/accesos/router', {'compartido': True})
    ok(s == 201 and r['compartido'] and any(a['nombre'] == 'Mi router' for a in m.api('GET', '/api/accesos')[1]['accesos']), 'aun así se puede añadir para toda la casa, y lucia lo ve')
    n.api('DELETE', f'/api/accesos/{r["id"]}')
    n.parar()

    print('Sin página web')
    n.arrancar({'CREWDECK_PUERTA': f'127.0.0.1:{CERRADO}'})
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    t = time.time(); s, r = n.api('GET', '/api/accesos/router')
    ok(s == 200 and r['responde'] is False and r['ya'] is False and time.time() - t < 5, f'un puerto cerrado: no responde, sin esperar de más ({r})')
    s, r = n.api('POST', '/api/accesos/router', {})
    ok(s == 502 and 'no responde' in r['error'], f'y no se añade ({s})')
    n.parar()

    print('Sin puerta de enlace')
    n.arrancar({'CREWDECK_PUERTA': 'basura'})
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    ok(n.api('GET', '/api/accesos/router') == (200, {'puerta': None}), 'sin puerta: no hay nada que ofrecer')
    ok(n.api('POST', '/api/accesos/router', {})[0] == 404, 'ni que añadir')
finally:
    n.parar()
    srv.shutdown()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
