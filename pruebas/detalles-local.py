# Prueba de la personalización (encargo 55a) con un núcleo de verdad en una carpeta temporal de esta máquina.
#   python3 -I pruebas/detalles-local.py <binario crewdeck x86_64>
# Fondo por usuario (validación por firma, 600, cambio de formato, quitar), idioma (del servidor y del usuario),
# imagen del equipo (solo administradores, bitácora) y el diccionario dentro del binario. Sin root: no hace falta el ayudante.
import http.cookiejar, json, os, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18396
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-det-')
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


PNG = bytes([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) + b'\x01' * 64
JPG = b'\xff\xd8\xff\xe0' + b'\x00' * 64
CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar()
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE, 'idioma': 'en'})[0] == 200, 'cuenta de administrador (servidor en inglés)')
    ok(n.api('GET', '/api/estado')[1].get('idioma') == 'en', 'el servidor dice su idioma antes de iniciar sesión')
    s, h, b = n.crudo('GET', '/idiomas/en.json')
    ok(s == 200 and json.loads(b).get('Inicio') == 'Home', 'el diccionario va dentro del binario')
    anon = Nucleo()
    ok(anon.crudo('GET', '/api/yo/fondo')[0] == 401 and anon.crudo('GET', '/api/personalizacion/equipo')[0] == 401, 'sin sesión no hay fondo ni imagen del equipo')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    s, yo = n.api('GET', '/api/yo')
    ok(s == 200 and yo['fondo'] == 'ninguno' and yo['fondo_propio'] is None and yo['idioma'] == 'en' and yo['equipo_imagen'] is None, f'GET /api/yo: sin fondo, idioma del servidor ({yo})')

    print('Fondo e idioma')
    for cambio, que in [({'fondo': 'nubes'}, 'Fondo'), ({'fondo': 'propio'}, 'imagen'), ({'idioma': 'fr'}, 'Idioma')]:
        s, r = n.api('PATCH', '/api/yo', cambio)
        ok(s == 400 and que in r.get('error', ''), f'{cambio}: {s} {r.get("error") if isinstance(r, dict) else r}')
    s, yo = n.api('PATCH', '/api/yo', {'fondo': 'malla', 'idioma': 'es'})
    ok(s == 200 and yo['fondo'] == 'malla' and yo['idioma'] == 'es' and yo['usuario'] == 'admin', 'PATCH fondo e idioma (y devuelve el usuario completo)')
    s, h, b = n.crudo('PUT', '/api/yo/fondo', b'GIF89a' + b'x' * 40, 'image/png')
    ok(s == 400, f'un GIF disfrazado de PNG: {s}')
    s, h, b = n.crudo('PUT', '/api/yo/fondo', b'\xff\xd8\xff' + b'\x00' * (4 * 1024 * 1024), 'image/jpeg')
    ok(s in (400, 413), f'más de 4 MB: {s}')
    s, h, b = n.crudo('PUT', '/api/yo/fondo', PNG, 'image/png')
    yo = json.loads(b) if s == 200 else {}
    ok(s == 200 and yo.get('fondo') == 'propio' and yo.get('fondo_propio'), f'subir PNG: se vuelve el fondo ({s})')
    s, h, b = n.crudo('GET', '/api/yo/fondo')
    hl = {k.lower(): v for k, v in h.items()}
    ok(s == 200 and b == PNG and hl.get('content-type') == 'image/png' and hl.get('x-content-type-options') == 'nosniff' and 'private' in hl.get('cache-control', ''), 'se sirve tal cual, con su tipo, nosniff y privada')
    archivos = os.listdir(os.path.join(DATOS, 'personalizacion'))
    ok(any(a.startswith('fondo-') and a.endswith('.png') for a in archivos), f'guardado en personalizacion/ ({archivos})')
    modo = oct(os.stat(os.path.join(DATOS, 'personalizacion', [a for a in archivos if a.startswith('fondo-')][0])).st_mode & 0o777)
    ok(modo == '0o600', f'con permisos 600 ({modo})')
    s, h, b = n.crudo('PUT', '/api/yo/fondo', JPG, 'image/jpeg')
    archivos = os.listdir(os.path.join(DATOS, 'personalizacion'))
    ok(s == 200 and [a for a in archivos if a.startswith('fondo-')] == [[a for a in archivos if a.startswith('fondo-')][0]] and any(a.endswith('.jpg') for a in archivos), f'cambiarla por un JPEG no deja el PNG ({archivos})')

    print('Imagen del equipo y un miembro')
    s, h, b = n.crudo('PUT', '/api/personalizacion/equipo', PNG, 'image/png')
    ok(s == 200 and json.loads(b).get('equipo_imagen'), 'el administrador pone la imagen del equipo')
    ok(n.api('POST', '/api/usuarios', {'usuario': 'lucia', 'contrasena': 'otra-clave-123', 'rol': 'miembro', 'mi_contrasena': CLAVE})[0] == 201, 'crear un miembro')
    m = Nucleo()
    m.api('POST', '/api/sesion', {'usuario': 'lucia', 'contrasena': 'otra-clave-123'})
    s, yo = m.api('GET', '/api/yo')
    ok(s == 200 and yo['fondo'] == 'ninguno' and yo['fondo_propio'] is None and yo['idioma'] == 'en' and yo['equipo_imagen'], f'el miembro: fondo suyo (ninguno), idioma del servidor, ve la imagen del equipo ({yo})')
    ok(m.crudo('GET', '/api/yo/fondo')[0] == 404, 'no puede ver el fondo de otro')
    ok(m.crudo('GET', '/api/personalizacion/equipo')[0] == 200, 'sí ve la imagen del equipo')
    ok(m.crudo('PUT', '/api/personalizacion/equipo', PNG, 'image/png')[0] == 403 and m.crudo('DELETE', '/api/personalizacion/equipo')[0] == 403, 'pero no la cambia ni la quita')
    s, r = n.api('GET', '/api/bitacora?tipo=sistema')
    ok(s == 200 and 'imagen del equipo' in json.dumps(r, ensure_ascii=False).lower(), 'la imagen del equipo queda en la bitácora')

    print('Quitar y reiniciar')
    s, yo = n.api('DELETE', '/api/yo/fondo')
    ok(s == 200 and yo['fondo'] == 'ninguno' and yo['fondo_propio'] is None, 'quitar mi imagen: vuelve a «ninguno»')
    ok(not any(a.startswith('fondo-') for a in os.listdir(os.path.join(DATOS, 'personalizacion'))), 'y se borra el archivo')
    n.parar(); n.arrancar()
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    s, yo = n.api('GET', '/api/yo')
    ok(s == 200 and yo['fondo'] == 'ninguno' and yo['idioma'] == 'es' and yo['equipo_imagen'], 'tras reiniciar se conserva todo')
    s, yo = n.api('DELETE', '/api/personalizacion/equipo')
    ok(s == 200 and yo['equipo_imagen'] is None and os.listdir(os.path.join(DATOS, 'personalizacion')) == [], 'quitar la imagen del equipo')
finally:
    n.parar()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
