# Prueba del encargo 57b (sincronizar con Syncthing) con un núcleo de verdad y un Syncthing de mentira (su API REST).
#   python3 -I pruebas/sincronizar-local.py <binario crewdeck x86_64>
# Syncthing de verdad, instalado con el botón y sincronizando contra otro, va en la VM.
import http.cookiejar, json, os, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18401
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-sinc57-')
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



# ---------- Syncthing de mentira: su API REST, con la clave de su config.xml ----------
import http.server, threading
CLAVE_ST = 'ClaveFalsa-' + secrets.token_hex(8)
ID_SRV = 'SRVSRVS-RVSRVSR-VSRVSRV-SRVSRVS-RVSRVSR-VSRVSRV-SRVSRVS-RVSRVSR'
ST = {'opciones': {}, 'devices': {}, 'folders': {}, 'peticiones': [], 'caido': False}
class Falso(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def responder(self, cod, v=None):
        b = json.dumps(v if v is not None else {}).encode()
        self.send_response(cod); self.send_header('content-type', 'application/json'); self.send_header('content-length', str(len(b))); self.end_headers(); self.wfile.write(b)
    def hacer(self, m):
        n = int(self.headers.get('content-length') or 0)
        cuerpo = json.loads(self.rfile.read(n) or b'null') if n else None
        ST['peticiones'].append((m, self.path, cuerpo, self.headers.get('x-api-key')))
        if ST['caido']: return self.responder(503, {'error': 'caído'})
        if self.headers.get('x-api-key') != CLAVE_ST: return self.responder(403, {'error': 'CSRF Error'})
        p = self.path
        if m == 'GET' and p == '/rest/system/status': return self.responder(200, {'myID': ID_SRV})
        if m == 'PATCH' and p == '/rest/config/options': ST['opciones'].update(cuerpo); return self.responder(200)
        if p.startswith('/rest/config/devices/'):
            d = p.rsplit('/', 1)[1]
            if m == 'PUT': ST['devices'][d] = cuerpo; return self.responder(200)
            if m == 'DELETE': ST['devices'].pop(d, None); return self.responder(200)
        if p.startswith('/rest/config/folders/'):
            f = p.rsplit('/', 1)[1]
            if m == 'PUT': ST['folders'][f] = cuerpo; return self.responder(200)
            if m == 'DELETE':
                if f not in ST['folders']: return self.responder(404, {'error': 'no such folder'})
                ST['folders'].pop(f); return self.responder(200)
        if m == 'GET' and p == '/rest/system/connections':
            return self.responder(200, {'connections': {d: {'connected': d.startswith('MFZ')} for d in ST['devices']}})
        if m == 'GET' and p == '/rest/stats/device':
            return self.responder(200, {d: {'lastSeen': '2026-12-21T10:00:00.5-07:00' if d.startswith('MFZ') else '1970-01-01T00:00:00Z'} for d in ST['devices']})
        if m == 'GET' and p.startswith('/rest/db/completion'): return self.responder(200, {'completion': 87.5})
        return self.responder(404, {'error': 'falso: ' + m + ' ' + p})
    def do_GET(self): self.hacer('GET')
    def do_PUT(self): self.hacer('PUT')
    def do_PATCH(self): self.hacer('PATCH')
    def do_DELETE(self): self.hacer('DELETE')
srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Falso)
threading.Thread(target=srv.serve_forever, daemon=True).start()
ENV = {'CREWDECK_SYNCTHING': f'http://127.0.0.1:{srv.server_address[1]}'}
CONF = os.path.join(DATOS, '.local', 'state', 'syncthing')

PC1 = 'MFZWI3D-BONSGYC-YLTMRWG-C43ENR5-QXGZDMM-FZWI3DP-BONSGYY-LTMRWAD'
PC2 = 'AAAAAAA-BBBBBBB-CCCCCCC-DDDDDDD-EEEEEEE-FFFFFFF-GGGGGGG-HHHHHHH'
CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar(ENV)
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})

    print('Sin Syncthing')
    s, r = n.api('GET', '/api/sincronizar')
    ok(s == 200 and r['instalado'] is False and r['carpetas'][0]['tipo'] == 'personal', f'sin config.xml: no instalado ({r})')
    ok(not ST['peticiones'], 'y ni lo intenta')

    print('Instalado')
    os.makedirs(CONF)
    open(os.path.join(CONF, 'config.xml'), 'w').write(f'<configuration version="37">\n  <gui enabled="true" tls="false">\n    <address>127.0.0.1:8385</address>\n    <apikey>{CLAVE_ST}</apikey>\n  </gui>\n</configuration>\n')
    carpeta = os.path.join(DATOS, 'proyectos'); os.makedirs(carpeta)
    s, r = n.api('POST', '/api/carpetas', {'nombre': 'Proyectos', 'ruta': carpeta})
    ok(s in (200, 201), f'una carpeta de Crewdeck ({s} {r})')
    s, r = n.api('GET', '/api/sincronizar')
    ok(s == 200 and r['funcionando'] and r['id_servidor'] == ID_SRV and '<svg' in r['qr'], 'lee la clave de config.xml y da el ID del servidor con su QR')
    ok(all(p[3] == CLAVE_ST for p in ST['peticiones']), 'siempre con su clave (X-API-Key)')
    ok(ST['opciones'].get('globalAnnounceEnabled') is False and ST['opciones'].get('relaysEnabled') is False and ST['opciones'].get('urAccepted') == -1, 'apaga el anuncio global, los relevos y las estadísticas')
    ok([(c['tipo'], c['nombre'].lower()) for c in r['carpetas']] == [('personal', 'mi carpeta (admin)'), ('carpeta', 'proyectos')], f'el administrador puede elegir su carpeta y las de Crewdeck ({r["carpetas"]})')
    cid = r['carpetas'][1]['id']

    print('Agregar')
    for cuerpo, st_, que in [
        ({'dispositivo': 'ABC', 'nombre': 'x', 'carpeta': {'tipo': 'personal', 'id': 1}, 'mi_contrasena': CLAVE}, 400, '8 grupos'),
        ({'dispositivo': PC1, 'nombre': ' ', 'carpeta': {'tipo': 'personal', 'id': 1}, 'mi_contrasena': CLAVE}, 400, 'nombre'),
        ({'dispositivo': PC1, 'nombre': 'PC', 'carpeta': {'tipo': 'personal', 'id': 99}, 'mi_contrasena': CLAVE}, 403, 'no la puedes'),
        ({'dispositivo': PC1, 'nombre': 'PC', 'carpeta': {'tipo': 'personal', 'id': 1}, 'mi_contrasena': 'mala'}, 403, 'contraseña'),
        ({'dispositivo': ID_SRV, 'nombre': 'PC', 'carpeta': {'tipo': 'personal', 'id': 1}, 'mi_contrasena': CLAVE}, 400, 'este servidor'),
    ]:
        s, r = n.api('POST', '/api/sincronizar/computadoras', cuerpo)
        ok(s == st_ and que in r.get('error', ''), f'{que}: {s} {r.get("error")}')
    s, r = n.api('POST', '/api/sincronizar/computadoras', {'dispositivo': PC1.lower().replace('-', ' '), 'nombre': 'Mi  PC', 'carpeta': {'tipo': 'personal', 'id': 1}, 'mi_contrasena': CLAVE})
    ok(s == 201 and r['dispositivo'] == PC1, f'agregada (el ID se normaliza) ({s} {r})')
    ok(ST['devices'][PC1]['name'] == 'Mi PC' and ST['devices'][PC1]['addresses'] == ['dynamic'] and ST['devices'][PC1]['autoAcceptFolders'] is False, 'el dispositivo en Syncthing')
    f = ST['folders']['crewdeck-p1']
    ok(f['path'] == os.path.join(DATOS, 'personal', '1') and f['devices'] == [{'deviceID': PC1}] and f['versioning']['params']['cleanoutDays'] == '30' and f['type'] == 'sendreceive', f'la carpeta personal compartida con ella ({f["path"]})')
    ok(n.api('POST', '/api/sincronizar/computadoras', {'dispositivo': PC1, 'nombre': 'otra', 'carpeta': {'tipo': 'personal', 'id': 1}, 'mi_contrasena': CLAVE})[0] == 409, 'otra vez la misma: 409')
    s, r = n.api('POST', '/api/sincronizar/computadoras', {'dispositivo': PC2, 'nombre': 'Laptop', 'carpeta': {'tipo': 'personal', 'id': 1}, 'mi_contrasena': CLAVE})
    ok(s == 201 and ST['folders']['crewdeck-p1']['devices'] == [{'deviceID': PC1}, {'deviceID': PC2}], 'una segunda computadora se suma a la misma carpeta')
    s, r = n.api('POST', '/api/sincronizar/computadoras', {'dispositivo': PC1, 'nombre': 'Mi PC', 'carpeta': {'tipo': 'carpeta', 'id': cid}, 'mi_contrasena': CLAVE})
    ok(s == 201 and ST['folders'][f'crewdeck-c{cid}']['path'] == carpeta, 'y una carpeta de Crewdeck, con su ruta')

    print('Estado')
    s, r = n.api('GET', '/api/sincronizar')
    cs = {(c['dispositivo'], c['carpeta']['tipo']): c for c in r['computadoras']}
    a = cs[(PC1, 'personal')]
    ok(a['conectada'] and a['completado'] == 87.5 and a['ultima_vez'].startswith('2026-12-21') and a['mio'] and a['nombre'] == 'Mi PC', f'conectada, al 87,5 % ({a})')
    ok(cs[(PC2, 'personal')]['conectada'] is False and cs[(PC2, 'personal')]['ultima_vez'] is None, 'la otra, aún sin conectarse (sin la fecha de 1970)')

    print('Quitar')
    pid = cs[(PC2, 'personal')]['id']
    s, r = n.api('DELETE', f'/api/sincronizar/computadoras/{pid}')
    ok(s == 200 and ST['folders']['crewdeck-p1']['devices'] == [{'deviceID': PC1}] and PC2 not in ST['devices'], 'quitar la laptop: sale de la carpeta y, como no comparte nada más, de Syncthing')
    for c in [cs[(PC1, 'personal')], cs[(PC1, 'carpeta')]]:
        n.api('DELETE', f'/api/sincronizar/computadoras/{c["id"]}')
    ok(ST['folders'] == {} and ST['devices'] == {}, 'sin computadoras no queda nada en Syncthing')
    s, r = n.api('GET', '/api/bitacora?tipo=sistema')
    t = json.dumps(r, ensure_ascii=False)
    ok('conectó la computadora «Mi PC» para sincronizar «Mi carpeta (admin)»' in t and 'dejó de sincronizar con la computadora «Laptop»' in t, 'queda en la bitácora')

    print('Si Syncthing no responde')
    ST['caido'] = True
    s, r = n.api('GET', '/api/sincronizar')
    ok(s == 200 and r['instalado'] and r['funcionando'] is False and r.get('error'), f'lo dice ({r.get("error")})')
    s, r = n.api('POST', '/api/sincronizar/computadoras', {'dispositivo': PC1, 'nombre': 'PC', 'carpeta': {'tipo': 'personal', 'id': 1}, 'mi_contrasena': CLAVE})
    ok(s == 503, f'y no deja agregar ({s})')
    ok(n.api('GET', '/api/sincronizar')[0] == 200, 'sin romper nada')
finally:
    n.parar()
    srv.shutdown()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
