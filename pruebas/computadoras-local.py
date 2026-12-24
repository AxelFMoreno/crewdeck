# Prueba del respaldo de computadoras (encargo 54) con un núcleo de verdad en una carpeta temporal de esta máquina.
#   python3 -I pruebas/computadoras-local.py <binario crewdeck x86_64>
# Sin el ayudante no se pueden crear carpetas compartidas (Samba lo escribe root): aquí van las validaciones del uso,
# que no quede nada a medias si el ayudante falta, la API de computadoras y el historial mezclado. La detección
# (Mac, Windows, Déjà Dup, restic) y la sección de Samba las prueban las pruebas del núcleo; Samba de verdad, en la VM.
import http.cookiejar, json, os, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18395
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-comp-')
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

CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar()
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    s, r = n.api('GET', '/api/computadoras')
    ok(s == 200 and r['carpetas'] == [] and r['direccion'].startswith('\\\\') and r['direccion_mac'].startswith('smb://') and isinstance(r['avahi'], bool), f'GET /api/computadoras vacío ({r})')
    s, r = n.api('POST', '/api/computadoras/revisar')
    ok(s == 200 and isinstance(r.get('revisado'), int), 'revisar ahora: deja la hora')
    s, r = n.api('GET', '/api/smb')
    ok(s == 200 and 'avahi' in r, 'GET /api/smb dice si hay avahi')
    base = {'nombre': 'Macs', 'fuente': 'disco:datos', 'ruta': '/', 'usuarios': ['ana']}
    for cambio, que in [({'uso': 'nube'}, 'Uso no válido'), ({'uso': 'timemachine', 'solo_lectura': True}, 'lectura y escritura'), ({'uso': 'computadoras', 'usuarios': []}, 'al menos un usuario'),
                        ({'uso': 'timemachine', 'max_gb': 5}, 'de 10 a 100 000'), ({'uso': 'timemachine', 'aviso_dias': 400}, 'de 0 (nunca) a 365')]:
        s, r = n.api('POST', '/api/smb/compartidas', {**base, **cambio})
        ok(s == 400 and que in r.get('error', ''), f'{cambio}: {s} {r.get("error")}')
    s, r = n.api('POST', '/api/smb/compartidas', {**base, 'uso': 'timemachine', 'max_gb': 500})
    ok(s in (400, 404, 503), f"válida, pero sin disco montado ni ayudante: {s} {r.get('error')}")
    ok(n.api('GET', '/api/smb')[1]['compartidas'] == [], 'no queda nada a medias')
    s, r = n.api('GET', '/api/respaldos/historial')
    ok(s == 200 and r['historial'] == [], 'el historial de Respaldos responde con las computadoras mezcladas (vacío)')
    s, r = n.api('GET', '/api/respaldos/historial?receta=1')
    ok(s == 200, 'y con filtro de receta')
    n.parar(); n.arrancar()
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    ok(n.api('GET', '/api/computadoras')[0] == 200, 'tras reiniciar (migración de columnas ya hecha) sigue bien')
finally:
    n.parar()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
