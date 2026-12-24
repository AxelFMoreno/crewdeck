# Prueba de exportar notas a Markdown (encargo 59) con un núcleo de verdad.
#   python3 -I pruebas/notas-exportar-local.py <binario crewdeck x86_64>
import io, zipfile, http.cookiejar, json, os, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18399
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-notas59-')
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
            with self.op.open(q, timeout=60) as x: return x.status, {k.lower(): v for k, v in x.headers.items()}, x.read()
        except urllib.error.HTTPError as e: return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()



CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar()
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    ok(n.api('GET', '/api/notas/exportar')[0] == 404, 'sin notas: 404')
    ids = []
    for t, c, et, comp, cu in [('Wifi: invitados', 'Casa/Red', ['wifi'], True, '# Red\n\n- **Casa-Invitados**'), ('wifi: invitados', 'Casa/Red', [], False, 'otra'),
                              ('Suelta', '', [], False, 'sin carpeta'), ('Ñandú "raro"', 'Viajes', ['ideas'], False, 'acentos')]:
        s, r = n.api('POST', '/api/notas', {'titulo': t, 'cuerpo': cu, 'carpeta': c, 'etiquetas': et, 'compartida': comp})
        ids.append(r['id'])
    s, cab, cuerpo = n.crudo('GET', f'/api/notas/{ids[0]}/exportar')
    ok(s == 200 and 'text/markdown' in cab.get('content-type', '') and "filename*=UTF-8''Wifi-%20invitados.md" in cab.get('content-disposition', ''), f'una nota: .md con nombre seguro ({cab.get("content-disposition")})')
    t = cuerpo.decode()
    ok(t.startswith('---\ntitulo: "Wifi: invitados"\ncarpeta: "Casa/Red"\netiquetas: ["wifi"]\nautor: "admin"\ncompartida: true\ncreada: "20') and t.endswith('---\n\n# Red\n\n- **Casa-Invitados**\n'), 'con su ficha arriba y el texto tal cual')
    s, cab, cuerpo = n.crudo('GET', '/api/notas/exportar')
    z = zipfile.ZipFile(io.BytesIO(cuerpo))
    nombres = sorted(z.namelist())
    ok(s == 200 and cab.get('content-type') == 'application/zip' and z.testzip() is None, 'todas: un .zip sano')
    ok(nombres == ['Casa/Red/Wifi- invitados.md', 'Casa/Red/wifi- invitados (2).md', 'Suelta.md', 'Viajes/Ñandú -raro-.md'], f'en sus carpetas, sin choques ({nombres})')
    ok(z.read('Viajes/Ñandú -raro-.md').decode().startswith('---\ntitulo: "Ñandú \\"raro\\""'), 'acentos y comillas bien')
    s, cab, cuerpo = n.crudo('GET', '/api/notas/exportar?carpeta=Casa')
    ok(sorted(zipfile.ZipFile(io.BytesIO(cuerpo)).namelist()) == ['Casa/Red/Wifi- invitados.md', 'Casa/Red/wifi- invitados (2).md'] and 'notas-Casa-' in cab.get('content-disposition', ''), 'solo una carpeta')
    s, cab, cuerpo = n.crudo('GET', '/api/notas/exportar?etiqueta=ideas')
    ok(zipfile.ZipFile(io.BytesIO(cuerpo)).namelist() == ['Viajes/Ñandú -raro-.md'], 'por etiqueta')
    # Otro usuario: solo ve la compartida.
    s, r = n.api('POST', '/api/usuarios', {'usuario': 'lucia', 'contrasena': 'frase larga de lucia', 'rol': 'miembro', 'mi_contrasena': CLAVE})
    ok(s in (200, 201), f'usuaria lucia ({s} {r})')
    m = Nucleo()
    m.api('POST', '/api/sesion', {'usuario': 'lucia', 'contrasena': 'frase larga de lucia'})
    s, cab, cuerpo = m.crudo('GET', '/api/notas/exportar')
    ok(s == 200 and zipfile.ZipFile(io.BytesIO(cuerpo)).namelist() == ['Casa/Red/Wifi- invitados.md'], 'lucia solo exporta la compartida')
    ok(m.crudo('GET', f'/api/notas/{ids[1]}/exportar')[0] == 404, 'y una privada de otro: 404')
    ok(Nucleo().crudo('GET', '/api/notas/exportar')[0] == 401, 'sin sesión: 401')
finally:
    n.parar()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
