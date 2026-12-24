# Prueba de las nubes y las copias (encargo 53) con un núcleo de verdad en una carpeta temporal de esta máquina.
#   python3 -I pruebas/nubes-local.py <binario crewdeck x86_64>
# rclone es de mentira (pruebas/rclone-falso.py): las «nubes» son carpetas. Así se prueban la API, el archivo de
# claves (que no sale por la API), conectar S3, WebDAV, Drive y OneDrive (con la dirección pegada), comprobar,
# copiar y migrar con la comprobación, las diferencias, los errores, cancelar y la contraseña.
# Montar y los respaldos a una nube necesitan el ayudante (root): van en la VM, con un rclone de verdad.
import base64, http.cookiejar, http.server, json, os, secrets, shutil, stat, subprocess, sys, tempfile, threading, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18394
RAIZ = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-nubes-')
NUBES = os.path.join(DATOS, 'nubes-falsas'); os.makedirs(NUBES)
FALSO = os.path.join(DATOS, 'rclone'); shutil.copy(os.path.join(RAIZ, 'pruebas', 'rclone-falso.py'), FALSO); os.chmod(FALSO, 0o755)
LOCAL = os.path.join(DATOS, 'local'); os.makedirs(os.path.join(LOCAL, 'fotos', '2026'))
for n, t in [('fotos/a.jpg', 'A' * 3000), ('fotos/2026/b.jpg', 'B' * 5000), ('fotos/nota.txt', 'hola')]:
    open(os.path.join(LOCAL, n), 'w').write(t)

# Microsoft Graph de mentira (para la unidad de OneDrive)
class Graph(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        bien = self.headers.get('Authorization') == 'Bearer falso-onedrive' and self.path.startswith('/v1.0/me/drive')
        self.send_response(200 if bien else 401); self.end_headers()
        self.wfile.write(json.dumps({'id': 'b!unidad123', 'driveType': 'personal'} if bien else {'error': {'message': 'InvalidAuthenticationToken'}}).encode())
graph = http.server.HTTPServer(('127.0.0.1', 0), Graph)
threading.Thread(target=graph.serve_forever, daemon=True).start()

class Nucleo:
    def __init__(self):
        self.u = f'http://127.0.0.1:{PUERTO}'
        self.op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self.log = open(os.path.join(DATOS, 'nucleo.log'), 'a+')
    def arrancar(self, extra=None):
        env = {'PATH': os.environ['PATH'], 'HOME': DATOS, 'CREWDECK_DATOS': DATOS, 'CREWDECK_PUERTO': str(PUERTO), 'CREWDECK_RCLONE': FALSO, 'FAKE_NUBES': NUBES,
               'CREWDECK_GRAPH': f'http://127.0.0.1:{graph.server_port}', **(extra or {})}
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

def esperar_copia(n, cid, seg=30):
    fin = time.time() + seg
    while time.time() < fin:
        s, c = n.api('GET', f'/api/copias/{cid}')
        if s == 200 and c['estado'] not in ('en_curso', 'comprobando', 'borrando'): return c
        time.sleep(.3)
    return n.api('GET', f'/api/copias/{cid}')[1]

def get_local(ruta):
    with urllib.request.urlopen(urllib.request.Request('http://127.0.0.1:53682' + ruta), timeout=10) as r: return r.read()

CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar()
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    s, r = n.api('GET', '/api/nubes')
    ok(s == 200 and r['rclone']['instalado'] and r['rclone']['version'] == 'v1.68.2' and r['nubes'] == [], f'GET /api/nubes: rclone {r.get("rclone")}')

    # ---------- S3 ----------
    s3 = {'nombre': 'B2', 'tipo': 's3', 'ajustes': {'endpoint': 's3.us-west-004.backblazeb2.com', 'bucket': 'mis-datos', 'prefijo': 'casa'}, 'claves': {'access_key': 'AK123', 'secret': 'SK-secreta-987'}}
    s, r = n.api('POST', '/api/nubes', s3)
    ok(s == 428, f'sin contraseña: {s}')
    s, r = n.api('POST', '/api/nubes', {**s3, 'mi_contrasena': 'otra'})
    ok(s == 403, f'contraseña mala: {s}')
    for cambio, que in [({'ajustes': {**s3['ajustes'], 'bucket': 'MAL'}}, 'bucket'), ({'ajustes': {**s3['ajustes'], 'endpoint': ''}}, 'endpoint'), ({'claves': {}}, 'Faltan'), ({'tipo': 'ftp'}, 'Tipo'), ({'nombre': ''}, 'nombre')]:
        s, r = n.api('POST', '/api/nubes', {**s3, **cambio, 'mi_contrasena': CLAVE})
        ok(s == 400 and que in r.get('error', ''), f'{list(cambio)[0]} mal: {s} {r.get("error")}')
    s, r = n.api('POST', '/api/nubes', {**s3, 'claves': {'access_key': 'AK', 'secret': 'mala'}, 'mi_contrasena': CLAVE})
    ok(s == 400 and 'No se pudo conectar' in r['error'] and '403' in r['error'], f'claves que la nube rechaza: no se guarda ({r.get("error")})')
    ok(n.api('GET', '/api/nubes')[1]['nubes'] == [], 'y no quedó nada')
    s, b2 = n.api('POST', '/api/nubes', {**s3, 'mi_contrasena': CLAVE})
    ok(s == 201 and b2['tipo'] == 's3' and b2['error'] is None and b2['comprobada'] and b2['fuente'] == f'nube:{b2["id"]}', f'S3 conectada ({s})')
    todo = json.dumps(n.api('GET', '/api/nubes')[1])
    ok('SK-secreta-987' not in todo and 'AK123' not in todo, 'las claves no salen por la API')
    conf = os.path.join(DATOS, 'secretos', 'nubes', 'rclone.conf')
    ok(os.path.exists(conf) and stat.S_IMODE(os.stat(conf).st_mode) == 0o600 and stat.S_IMODE(os.stat(os.path.dirname(conf)).st_mode) == 0o700, 'rclone.conf con 600 (carpeta 700)')
    t = open(conf).read()
    ok(f'[n{b2["id"]}]' in t and 'secret_access_key = SK-secreta-987' in t and 'provider = Other' in t, 'la sección de la nube en rclone.conf')
    ok(b2['espacio'] is None, 'S3 no dice su espacio (about no se admite)')
    s, r = n.api('POST', '/api/nubes', {**s3, 'mi_contrasena': CLAVE})
    ok(s == 409, f'el nombre no se repite: {s}')

    # ---------- WebDAV ----------
    wd = {'nombre': 'Nextcloud', 'tipo': 'webdav', 'ajustes': {'url': 'https://nube.ejemplo.com/dav', 'proveedor': 'nextcloud', 'usuario': 'ana'}, 'claves': {'contrasena': 'mala'}, 'mi_contrasena': CLAVE}
    ok(n.api('POST', '/api/nubes', {**wd, 'ajustes': {**wd['ajustes'], 'url': 'http://nube.ejemplo.com/dav'}})[1].get('error', '').startswith('Por internet'), 'WebDAV por internet sin https: no')
    s, r = n.api('POST', '/api/nubes', wd)
    ok(s == 400 and '401' in r.get('error', ''), f'WebDAV con contraseña mala: {r.get("error")}')
    s, nc = n.api('POST', '/api/nubes', {**wd, 'claves': {'contrasena': 'buena'}})
    ok(s == 201 and nc['espacio'] and nc['espacio']['libre'] == 10 * 2**30, f'WebDAV conectada, con su espacio ({s})')
    t = open(conf).read()
    ok('buena' not in t and 'pass = OBS' in t, 'la contraseña del WebDAV se guarda ofuscada (por la entrada de rclone, no en argumentos)')

    # ---------- OAuth: Drive ----------
    s, r = n.api('POST', '/api/nubes', {'nombre': 'Mi Drive', 'tipo': 'drive', 'ajustes': {}, 'claves': {}, 'mi_contrasena': CLAVE})
    ok(s == 400 and 'conecta tu cuenta' in r['error'], f'Drive sin conectar la cuenta: {r.get("error")}')
    s, r = n.api('POST', '/api/nubes/oauth', {'tipo': 'drive'})
    ok(s == 200 and r['enlace'].startswith('https://cuentas.ejemplo/drive/oauth?state='), f'empezar: el enlace de la cuenta ({r})')
    estado = r['enlace'].split('state=')[1]
    for mala in ['http://evil.com/?state=a&code=b', 'http://127.0.0.1:53682/?state=a', 'hola']:
        s, r = n.api('POST', '/api/nubes/oauth/terminar', {'direccion': mala})
        ok(s == 400, f'dirección no válida: «{mala}» → {s}')
    s, r = n.api('POST', '/api/nubes/oauth/terminar', {'direccion': f'http://127.0.0.1:53682/?state={estado}&code=bueno&scope=drive'})
    ok(s == 200 and r == {'listo': True, 'tipo': 'drive'}, f'pegar la dirección: cuenta conectada ({s} {r})')
    s, r = n.api('POST', '/api/nubes/oauth/terminar', {'direccion': f'http://127.0.0.1:53682/?state={estado}&code=bueno'})
    ok(s == 409, f'la misma dirección otra vez: ya no hay espera ({s})')
    s, dr = n.api('POST', '/api/nubes', {'nombre': 'Mi Drive', 'tipo': 'drive', 'ajustes': {'carpeta': 'Crewdeck'}, 'claves': {}, 'mi_contrasena': CLAVE})
    ok(s == 201 and dr['ajustes'] == {'carpeta': 'Crewdeck'}, f'Drive conectada con el token de la espera ({s})')
    t = open(conf).read()
    ok('scope = drive' in t and 'falso-drive' in t, 'token y scope en rclone.conf')
    # Una espera que la cuenta rechaza
    s, r = n.api('POST', '/api/nubes/oauth', {'tipo': 'dropbox'})
    est2 = r['enlace'].split('state=')[1]
    s, r = n.api('POST', '/api/nubes/oauth/terminar', {'direccion': f'http://127.0.0.1:53682/?state={est2}&error=access_denied'})
    ok(s == 502 and 'no dio permiso' in r['error'], f'la cuenta no dio permiso: {r.get("error")}')
    # Cancelar libera el puerto
    s, r = n.api('POST', '/api/nubes/oauth', {'tipo': 'dropbox'})
    ok(s == 200, 'empezar otra')
    ok(n.api('DELETE', '/api/nubes/oauth')[0] == 200, 'cancelar')
    time.sleep(.5)
    try: get_local('/'); libre = False
    except OSError: libre = True
    ok(libre, 'al cancelar, rclone deja de esperar (puerto 53682 libre)')

    # ---------- OAuth: OneDrive ----------
    tok = json.dumps({'access_token': 'falso-onedrive'})
    s, r = n.api('POST', '/api/nubes', {'nombre': 'OneDrive', 'tipo': 'onedrive', 'ajustes': {}, 'claves': {'token': tok}, 'mi_contrasena': CLAVE})
    ok(s == 400 and 'conecta tu cuenta' in r['error'], 'un token pegado ya no vale: se entra con la cuenta')
    s, r = n.api('POST', '/api/nubes/oauth', {'tipo': 'onedrive'})
    est3 = r['enlace'].split('state=')[1]
    s, r = n.api('POST', '/api/nubes/oauth/terminar', {'direccion': f'http://127.0.0.1:53682/?state={est3}&code=bueno'})
    ok(s == 200, f'OneDrive: cuenta conectada ({s})')
    s, od = n.api('POST', '/api/nubes', {'nombre': 'OneDrive', 'tipo': 'onedrive', 'ajustes': {}, 'claves': {}, 'mi_contrasena': CLAVE})
    ok(s == 201, f'OneDrive guardada ({s} {od.get("error") if isinstance(od, dict) else od})')
    t = open(conf).read()
    ok('drive_id = b!unidad123' in t and 'drive_type = personal' in t, 'OneDrive: la unidad personal, pedida a Microsoft Graph con el token por la entrada de curl')

    # ---------- Cambiar y comprobar ----------
    s, r = n.api('PUT', f'/api/nubes/{b2["id"]}', {'nombre': 'Backblaze', 'claves': {}, 'mi_contrasena': CLAVE})
    ok(s == 200 and r['nombre'] == 'Backblaze' and 'SK-secreta-987' in open(conf).read(), 'cambiar el nombre conserva las claves')
    s, r = n.api('PUT', f'/api/nubes/{b2["id"]}', {'claves': {'access_key': 'AK2', 'secret': 'mala'}, 'mi_contrasena': CLAVE})
    ok(s == 200 and r['error'] and '403' in r['error'], f'claves nuevas que no valen: guardadas, con el error en la tarjeta ({r.get("error")})')
    s, r = n.api('PUT', f'/api/nubes/{b2["id"]}', {'claves': {'access_key': 'AK3', 'secret': 'SK-otra'}, 'mi_contrasena': CLAVE})
    ok(s == 200 and r['error'] is None, 'claves buenas: sin error')
    s, r = n.api('POST', f'/api/nubes/{nc["id"]}/comprobar')
    ok(s == 200 and r['error'] is None and r['comprobada'], 'comprobar')
    s, r = n.api('PUT', f'/api/nubes/{nc["id"]}/montaje', {'montar': True})
    ok(s == 409 and 'ayudante' in r['error'], f'montar sin el ayudante: lo dice ({r.get("error")})')

    # ---------- Copiar ----------
    n.api('POST', '/api/carpetas', {'nombre': 'local', 'ruta': LOCAL})
    fu = n.api('GET', '/api/archivos/fuentes')[1]['fuentes']
    loc = next(f['id'] for f in fu if f['tipo'] == 'carpeta')
    s, r = n.api('POST', '/api/copias', {'origen': {'fuente': loc, 'ruta': '/fotos'}, 'destino': {'fuente': loc, 'ruta': '/fotos/2026'}, 'modo': 'copiar'})
    ok(s == 400 and 'dentro' in r['error'], f'destino dentro del origen: {r.get("error")}')
    s, r = n.api('POST', '/api/copias', {'origen': {'fuente': loc, 'ruta': '../'}, 'destino': {'fuente': f'nube:{nc["id"]}', 'ruta': ''}, 'modo': 'copiar'})
    ok(s in (400, 403), f'origen fuera de la fuente: {s}')
    s, r = n.api('POST', '/api/copias', {'origen': {'fuente': loc, 'ruta': '/fotos'}, 'destino': {'fuente': f'nube:{nc["id"]}', 'ruta': '', 'subcarpeta': 'Fotos'}, 'modo': 'borrar'})
    ok(s == 400, 'modo no válido')
    s, c1 = n.api('POST', '/api/copias', {'origen': {'fuente': loc, 'ruta': '/fotos'}, 'destino': {'fuente': f'nube:{nc["id"]}', 'ruta': '', 'subcarpeta': 'Fotos'}, 'modo': 'copiar'})
    ok(s == 201 and c1['estado'] == 'en_curso' and c1['destino_texto'] == 'Nextcloud/Fotos', f'copiar a la nube: en marcha ({c1.get("destino_texto")})')
    c = esperar_copia(n, c1['id'])
    ok(c['estado'] == 'bien' and c['total_archivos'] == 3 and c['bytes'] == 8004 and c['diferencias'] == [], f'copiada y comprobada: {c["estado"]}, {c["archivos"]}/{c["total_archivos"]}, {c["bytes"]} bytes')
    dest = os.path.join(NUBES, f'n{nc["id"]}', 'Fotos')
    ok(open(os.path.join(dest, '2026', 'b.jpg')).read() == 'B' * 5000 and os.path.exists(os.path.join(LOCAL, 'fotos', 'a.jpg')), 'los archivos están en la nube y el origen sigue')
    ok('Comprobando' in c['registro'], 'el registro cuenta la comprobación')

    # ---------- Diferencias y errores ----------
    open(os.path.join(LOCAL, 'fotos', 'cambia-al-copiar.txt'), 'w').write('x')
    s, c2 = n.api('POST', '/api/copias', {'origen': {'fuente': loc, 'ruta': '/fotos'}, 'destino': {'fuente': f'nube:{nc["id"]}', 'ruta': 'Otra'}, 'modo': 'migrar'})
    c = esperar_copia(n, c2['id'])
    ok(c['estado'] == 'con_diferencias' and c['diferencias'] == ['Distinto: cambia-al-copiar.txt'], f'migrar con una diferencia: {c["estado"]} {c["diferencias"]}')
    ok(os.path.exists(os.path.join(LOCAL, 'fotos', 'a.jpg')), 'con diferencias no se borra el origen')
    os.remove(os.path.join(LOCAL, 'fotos', 'cambia-al-copiar.txt'))
    open(os.path.join(LOCAL, 'fotos', 'no-se-puede.bin'), 'w').write('x')
    s, c3 = n.api('POST', '/api/copias', {'origen': {'fuente': loc, 'ruta': '/fotos'}, 'destino': {'fuente': f'nube:{dr["id"]}', 'ruta': ''}, 'modo': 'copiar'})
    c = esperar_copia(n, c3['id'])
    ok(c['estado'] == 'fallo' and 'permission denied' in (c['error'] or '') and c['errores'] == 1, f'un archivo que no se puede: fallo ({c["error"]})')
    os.remove(os.path.join(LOCAL, 'fotos', 'no-se-puede.bin'))
    s, r = n.api('GET', '/api/monitoreo/avisos?abiertos=true')
    ok(any(a['tipo'] == f'copia:{c3["id"]}:fallo' for a in r.get('avisos', [])), 'aviso abierto por la copia que falló')

    # ---------- Migrar: de la nube a una carpeta ----------
    os.makedirs(os.path.join(LOCAL, 'traido'))
    s, c4 = n.api('POST', '/api/copias', {'origen': {'fuente': f'nube:{nc["id"]}', 'ruta': 'Fotos'}, 'destino': {'fuente': loc, 'ruta': '/traido'}, 'modo': 'migrar'})
    c = esperar_copia(n, c4['id'])
    ok(c['estado'] == 'bien', f'migrar de la nube a una carpeta: {c["estado"]} {c.get("error")}')
    ok(open(os.path.join(LOCAL, 'traido', '2026', 'b.jpg')).read() == 'B' * 5000, 'llegó a la carpeta')
    quedan = [f for _, _, fs in os.walk(dest) for f in fs]
    ok(quedan == [] and not os.path.exists(os.path.join(dest, '2026')), f'el origen en la nube quedó vacío (sin carpetas): {quedan}')

    # ---------- Migrar: lo que llega después de comprobar no se borra ----------
    n.parar(); n.arrancar({'FAKE_RCLONE_LLEGA': '1'})
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    os.makedirs(os.path.join(LOCAL, 'tarde', 'sub')); open(os.path.join(LOCAL, 'tarde', 'sub', 'a.txt'), 'w').write('a')
    s, c5 = n.api('POST', '/api/copias', {'origen': {'fuente': loc, 'ruta': '/tarde'}, 'destino': {'fuente': f'nube:{nc["id"]}', 'ruta': 'Tarde'}, 'modo': 'migrar'})
    c = esperar_copia(n, c5['id'])
    ok(c['estado'] == 'bien' and os.listdir(os.path.join(LOCAL, 'tarde')) == ['llego-tarde.txt'], f'migrar borra solo lo comprobado: queda {os.listdir(os.path.join(LOCAL, "tarde"))}')
    ok(not [x for x in os.listdir(os.path.join(DATOS, 'cache')) if x.startswith('copia-')], 'sin restos de la lista temporal')

    # ---------- Cancelar y el máximo a la vez ----------
    n.parar(); n.arrancar({'FAKE_RCLONE_LENTO': '2'})
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    lado = lambda r: {'origen': {'fuente': loc, 'ruta': '/fotos'}, 'destino': {'fuente': f'nube:{nc["id"]}', 'ruta': r}, 'modo': 'copiar'}
    a1 = n.api('POST', '/api/copias', lado('l1'))[1]; a2 = n.api('POST', '/api/copias', lado('l2'))[1]
    s, r = n.api('POST', '/api/copias', lado('l3'))
    ok(s == 409 and '2 copias' in r['error'], f'una tercera a la vez: {r.get("error")}')
    s, r = n.api('DELETE', f'/api/nubes/{nc["id"]}', {'mi_contrasena': CLAVE})
    ok(s == 409 and 'copia en marcha' in r['error'], 'no se quita una nube con una copia en marcha')
    time.sleep(1)
    s, r = n.api('DELETE', f'/api/copias/{a1["id"]}')
    ok(s == 200 and r == {'cancelando': True}, 'cancelar')
    c = esperar_copia(n, a1['id'], 10)
    ok(c['estado'] == 'cancelada', f'cancelada: {c["estado"]}')
    l = n.api('GET', '/api/copias')[1]['copias']
    ok(len(l) >= 6 and 'registro' not in l[0] and l[0]['origen_texto'] == 'local/fotos', 'la lista: más reciente primero, sin el registro')
    # Reiniciar con una en curso: queda como fallo
    n.parar(); n.arrancar()
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    c = n.api('GET', f'/api/copias/{a2["id"]}')[1]
    ok(c['estado'] == 'fallo' and 'reinició' in c['error'], f'al reiniciar, la que corría queda como fallo ({c["estado"]})')
    ok(n.api('DELETE', f'/api/copias/{a2["id"]}')[0] == 200 and n.api('GET', f'/api/copias/{a2["id"]}')[0] == 404, 'quitar del historial')

    # ---------- Respaldos a la nube (la receta; el trabajo necesita el ayudante) ----------
    s, rp = n.api('POST', '/api/respaldos', {'nombre': 'A la nube', 'origenes': [{'tipo': 'crewdeck'}], 'destino': {'tipo': 'nube', 'nube': b2['id'], 'ruta': 'crewdeck-respaldos/casa'},
                                            'cada_horas': 24, 'hora': 3, 'retencion': {'diarios': 7, 'semanales': 4, 'mensuales': 12}, 'prueba_dias': 30, 'activa': False})
    ok(s == 201 and rp['destino'] == {'tipo': 'nube', 'nube': b2['id'], 'base': 'mis-datos/casa', 'ruta': 'crewdeck-respaldos/casa'} and rp['destino_texto'] == 'Backblaze:/crewdeck-respaldos/casa', f'receta con destino nube ({s} {rp.get("destino") if isinstance(rp, dict) else rp})')
    s, r = n.api('POST', '/api/respaldos', {**{'nombre': 'Mal', 'origenes': [{'tipo': 'crewdeck'}], 'cada_horas': 24, 'hora': 3, 'retencion': {}, 'prueba_dias': 0, 'activa': False}, 'destino': {'tipo': 'nube', 'nube': b2['id'], 'ruta': '../x'}})
    ok(s == 400, 'ruta de nube no válida en la receta')
    ok(n.api('GET', '/api/respaldos')[1]['posibles']['nubes'][0]['nombre'] in ('Backblaze', 'Mi Drive', 'OneDrive'), 'la receta ofrece las nubes conectadas')
    s, r = n.api('DELETE', f'/api/nubes/{b2["id"]}', {'mi_contrasena': CLAVE})
    ok(s == 409 and 'A la nube' in r['error'], f'no se quita una nube que usa una receta: {r.get("error")}')
    s, r = n.api('PUT', f'/api/nubes/{b2["id"]}', {'ajustes': {**s3['ajustes'], 'bucket': 'otro-bucket'}, 'mi_contrasena': CLAVE})
    ok(s == 409, 'ni cambiar a dónde apunta')

    # ---------- Quitar ----------
    s, r = n.api('DELETE', f'/api/nubes/{dr["id"]}', {'mi_contrasena': 'otra'})
    ok(s == 403, 'quitar con contraseña mala: no')
    s, r = n.api('DELETE', f'/api/nubes/{dr["id"]}', {'mi_contrasena': CLAVE})
    ok(s == 200 and f'[n{dr["id"]}]' not in open(conf).read() and len(n.api('GET', '/api/nubes')[1]['nubes']) == 3, 'quitar: fuera su sección')
    s, r = n.api('GET', '/api/bitacora?tipo=sistema')
    ok(sum('nube' in x['texto'] for x in r.get('lineas', [])) >= 4, 'la bitácora cuenta lo que pasó con las nubes')

    # ---------- Sin rclone: el botón (cero terminal); aquí no hay ayudante ----------
    n.parar(); n.arrancar({'CREWDECK_RCLONE': os.path.join(DATOS, 'no-hay-rclone')})
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    s, r = n.api('GET', '/api/nubes')
    ok(s == 200 and r['rclone'] == {'instalado': False, 'version': None}, f'sin rclone: {r.get("rclone")}')
    s, r = n.api('POST', '/api/instalar/rclone', {'mi_contrasena': CLAVE})
    ok(s == 502 and 'ayudante' in r['error'], f'«Instalar rclone» sin el ayudante: {s} {r.get("error")}')
    s, r = n.api('POST', '/api/copias', {'origen': {'fuente': loc, 'ruta': '/fotos'}, 'destino': {'fuente': loc, 'ruta': '/traido'}, 'modo': 'copiar'})
    ok(s == 409 and 'botón «Instalar rclone»' in r['error'] and 'sudo' not in r['error'], f'copiar sin rclone: apunta al botón ({r.get("error")})')
finally:
    n.parar()
    graph.shutdown()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
