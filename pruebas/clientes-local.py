# Prueba del encargo 57a (teléfonos y fotos) con un núcleo de verdad.
#   python3 -I pruebas/clientes-local.py <binario crewdeck x86_64>
# Conectar con código, el token que solo abre /api/fotos, subir con un corte y reanudar, nombres, comprobar,
# compartir, volver a conectar (recupera su lista), quitar y reiniciar. La app de verdad va en el emulador y el S23.
import socket, http.cookiejar, json, os, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18400
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-clientes57-')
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



def tel(metodo, ruta, token, cuerpo=None, tipo='application/json'):
    datos = json.dumps(cuerpo).encode() if isinstance(cuerpo, (dict, list)) else cuerpo
    q = urllib.request.Request(f'http://127.0.0.1:{PUERTO}{ruta}', method=metodo, data=datos, headers={'content-type': tipo, **({'authorization': 'Bearer ' + token} if token else {})})
    try:
        with urllib.request.urlopen(q, timeout=60) as x: s, t = x.status, x.read()
    except urllib.error.HTTPError as e: s, t = e.code, e.read()
    try: return s, json.loads(t or b'null')
    except ValueError: return s, t

def cortada(ruta, token, total, mandar):
    """Anuncia `total` bytes, manda solo `mandar` y cierra: como un teléfono que pierde el Wi-Fi."""
    s = socket.create_connection(('127.0.0.1', PUERTO))
    s.sendall(f'PUT {ruta} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nContent-Type: application/octet-stream\r\nContent-Length: {total}\r\n\r\n'.encode() + mandar)
    time.sleep(.5)
    s.close()
    time.sleep(.5)

CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar()
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})

    print('Conectar')
    ok(n.api('POST', '/api/dispositivos/codigo', {'direccion': 'javascript:x'})[0] == 400, 'una dirección rara: 400')
    s, c = n.api('POST', '/api/dispositivos/codigo', {'direccion': f'http://127.0.0.1:{PUERTO}/'})
    ok(s == 200 and len(c['codigo']) == 8 and c['enlace'] == f"crewdeck://conectar?d=http%3A%2F%2F127.0.0.1%3A{PUERTO}&c={c['codigo']}" and c['qr'].startswith('<?xml') or '<svg' in c['qr'], f'código, enlace y QR ({c.get("enlace")})')
    s, r = tel('POST', '/api/dispositivos/conectar', None, {'codigo': 'ZZZZZZZZ', 'nombre': 'x'})
    ok(s == 403, 'código equivocado: 403')
    s, r = tel('POST', '/api/dispositivos/conectar', None, {'codigo': c['codigo'][:4].lower() + '-' + c['codigo'][4:], 'nombre': 'Galaxy  de\nAxel', 'modelo': 'samsung SM-S918B'})
    ok(s == 201 and len(r['token']) == 64 and r['dispositivo']['nombre'] == 'Galaxy de Lucas' and r['ya_subidas'] == [], f'conectado ({s})')
    T = r['token']
    ok(tel('POST', '/api/dispositivos/conectar', None, {'codigo': c['codigo'], 'nombre': 'otro'})[0] == 403, 'el código no sirve dos veces')

    print('El token solo abre lo del teléfono')
    ok(tel('GET', '/api/notas', T)[0] == 401 and tel('GET', '/api/dispositivos', T)[0] == 401 and tel('GET', '/api/sistema', T)[0] == 401, 'con el token no se abre el panel (401)')
    ok(n.api('GET', '/api/fotos/yo')[0] == 401, 'y con la sesión del panel no se sube como teléfono (401)')
    s, r = tel('GET', '/api/fotos/yo', T)
    ok(s == 200 and r['usuario'] == 'admin' and r['carpeta'] == 'Fotos del teléfono/Galaxy de Lucas', 'el teléfono sabe quién es')

    print('Subir y reanudar')
    foto = os.urandom(300_000)
    fecha = 1797811200  # lunes 21 de diciembre de 2026, 00:00 UTC
    ruta = f'/api/fotos/subir?id=i%3A101&nombre=IMG_0001.jpg&tamano={len(foto)}&fecha={fecha}&desde=0'
    cortada(ruta, T, len(foto), foto[:120_000])
    s, r = tel('GET', '/api/fotos/estado?id=i:101', T)
    ok(s == 200 and r['completa'] is False and 0 < r['bytes'] <= 120_000, f'tras el corte, el servidor dice cuánto tiene ({r})')
    hay = r['bytes']
    s, r = tel('PUT', ruta.replace('desde=0', 'desde=5'), T, foto[5:], 'application/octet-stream')
    ok(s == 409 and r['bytes'] == hay, f'desde equivocado: 409 con lo que hay ({s})')
    s, r = tel('PUT', ruta.replace('desde=0', f'desde={hay}'), T, foto[hay:], 'application/octet-stream')
    ok(s == 201 and r['completa'] and r['ruta'].startswith('Fotos del teléfono/Galaxy de Lucas/2026/12/') and r['ruta'].endswith('IMG_0001.jpg'), f'sigue desde ahí y queda en su carpeta ({r.get("ruta")})')
    archivo = os.path.join(DATOS, 'personal', '1', r['ruta'])
    ok(open(archivo, 'rb').read() == foto, 'el archivo, idéntico byte a byte')
    ok(abs(os.stat(archivo).st_mtime - fecha) < 2, 'con la fecha de la foto')
    ok(not os.listdir(os.path.join(DATOS, 'fotos-parciales')), 'sin restos del .parcial')
    s, r = tel('PUT', ruta, T, foto, 'application/octet-stream')
    ok(s == 200 and r['ya'], 'otra vez la misma: ya estaba (200)')
    s, r = tel('PUT', '/api/fotos/subir?id=i%3A102&nombre=IMG_0001.jpg&tamano=5&fecha=1797811200&desde=0', T, b'hola!', 'application/octet-stream')
    ok(s == 201 and r['ruta'].endswith('IMG_0001 (2).jpg'), 'otra con el mismo nombre: « (2)»')
    ok(tel('PUT', '/api/fotos/subir?id=..%2Fx&nombre=a&tamano=1&desde=0', T, b'a', 'application/octet-stream')[0] == 400, 'un id raro: 400')
    s, r = tel('PUT', '/api/fotos/subir?id=i%3A103&nombre=..%2F..%2Fescapar.jpg&tamano=3&desde=0', T, b'abc', 'application/octet-stream')
    ok(s == 201 and '/' not in r['ruta'].split('/')[-1] and r['ruta'].startswith('Fotos del teléfono/'), f'un nombre con ../ no sale de la carpeta ({r.get("ruta")})')
    ok(tel('PUT', '/api/fotos/subir?id=i%3A104&nombre=a&tamano=2&desde=0', T, b'abc', 'application/octet-stream')[0] == 400, 'más bytes de los anunciados: 400')

    print('Liberar espacio y compartir')
    s, r = tel('POST', '/api/fotos/comprobar', T, {'ids': ['i:101', 'i:102', 'i:999', '../x']})
    ok(s == 200 and sorted(r['confirmadas']) == ['i:101', 'i:102'], f'solo confirma lo que está ({r})')
    os.remove(os.path.join(DATOS, 'personal', '1', 'Fotos del teléfono', 'Galaxy de Lucas', '2026', '12', 'IMG_0001 (2).jpg'))
    s, r = tel('POST', '/api/fotos/comprobar', T, {'ids': ['i:101', 'i:102']})
    ok(r['confirmadas'] == ['i:101'], 'si alguien borró el archivo en el servidor, ya no lo confirma (no se borra del teléfono)')
    ok(tel('POST', '/api/fotos/liberado', T, {'cantidad': 1, 'bytes': 300000})[0] == 200, 'avisa de lo liberado')
    s, r = tel('POST', '/api/fotos/compartir?nombre=factura%20luz.pdf', T, b'%PDF-1.4 hola', 'application/octet-stream')
    ok(s == 201 and r['ruta'] == 'Recibidos del teléfono/factura luz.pdf', f'compartir → Recibidos del teléfono ({r})')
    ok(open(os.path.join(DATOS, 'personal', '1', 'Recibidos del teléfono', 'factura luz.pdf'), 'rb').read() == b'%PDF-1.4 hola', 'el archivo compartido, tal cual')

    print('En el panel')
    s, r = n.api('GET', '/api/dispositivos')
    d = r['dispositivos'][0]
    ok(s == 200 and d['nombre'] == 'Galaxy de Lucas' and d['fotos'] == 3 and d['bytes'] == 300_008 and d['mio'] and d['ultima_ip'] == '127.0.0.1', f'la lista con lo respaldado ({d})')
    s, r = n.api('GET', '/api/bitacora?tipo=sistema')
    t = json.dumps(r, ensure_ascii=False)
    ok('conectó el teléfono «Galaxy de Lucas»' in t and 'liberó espacio en «Galaxy de Lucas»' in t, 'conectar y liberar quedan en la bitácora')

    print('Volver a conectar y quitar')
    s, c = n.api('POST', '/api/dispositivos/codigo', {'direccion': f'http://127.0.0.1:{PUERTO}'})
    s, r = tel('POST', '/api/dispositivos/conectar', None, {'codigo': c['codigo'], 'nombre': 'Galaxy de Lucas', 'modelo': 'samsung SM-S918B'})
    ok(s == 201 and r['dispositivo']['id'] == d['id'] and sorted(r['ya_subidas']) == ['i:101', 'i:102', 'i:103'], 'el mismo teléfono (reinstalado) recupera su lista: no vuelve a subir todo')
    ok(tel('GET', '/api/fotos/yo', T)[0] == 401, 'el token viejo ya no sirve')
    T = r['token']
    ok(n.api('DELETE', f'/api/dispositivos/{d["id"]}', {'mi_contrasena': 'mala'})[0] == 403, 'quitar con la contraseña mala: 403')
    s, r = n.api('DELETE', f'/api/dispositivos/{d["id"]}', {'mi_contrasena': CLAVE})
    ok(s == 200 and tel('GET', '/api/fotos/yo', T)[0] == 401, 'quitado: el token deja de servir al momento')
    ok(os.path.exists(archivo), 'y lo respaldado se queda en la carpeta')

    print('Reinicio')
    n.parar(); n.arrancar()
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    ok(n.api('GET', '/api/dispositivos')[1]['dispositivos'] == [], 'tras reiniciar, sigue quitado')
finally:
    n.parar()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
