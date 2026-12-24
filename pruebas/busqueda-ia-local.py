# Prueba de la búsqueda por significado (encargo 70) con un núcleo de verdad y un Ollama de mentira que da vectores.
#   python3 -I pruebas/busqueda-ia-local.py <binario crewdeck x86_64>
# Activar (baja el modelo si falta), elegir carpetas (con permisos), qué se lee y qué no (sensibles, ocultos, binarios,
# enlaces, grandes), quién ve qué al buscar (notas propias y compartidas, archivos de sus carpetas), cambios, borrados,
# invitados y desactivar. El Ollama de verdad (granite-embedding:278m) va en la VM.
import http.cookiejar, http.server, json, os, secrets, socketserver, subprocess, sys, tempfile, threading, time, urllib.error, urllib.parse, urllib.request

BIN, PUERTO, PUERTO_OLLAMA = sys.argv[1], 18470, 18436
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-bia70-')
URL_OLLAMA = f'http://127.0.0.1:{PUERTO_OLLAMA}'
U = f'http://127.0.0.1:{PUERTO}'

class Cliente:
    def __init__(self):
        self.op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
    def api(self, m, r, d=None):
        q = urllib.request.Request(U + r, method=m, data=json.dumps(d).encode() if d is not None else None, headers={'content-type': 'application/json', 'origin': U})
        try:
            with self.op.open(q, timeout=60) as x: s, t = x.status, x.read()
        except urllib.error.HTTPError as e: s, t = e.code, e.read()
        except OSError as e: return 0, str(e)
        try: return s, json.loads(t or b'null')
        except ValueError: return s, t.decode(errors='replace')

LOG = open(os.path.join(DATOS, 'nucleo.log'), 'a+')
FALSO = os.path.join(DATOS, 'falso')
os.makedirs(FALSO)
with open(os.path.join(FALSO, 'docker'), 'w') as f:
    f.write("#!/bin/sh\necho 'Error: No such object' >&2\nexit 1\n")
os.chmod(os.path.join(FALSO, 'docker'), 0o755)
P = {}
def arrancar():
    env = {'PATH': FALSO + ':' + os.environ['PATH'], 'HOME': DATOS, 'CREWDECK_DATOS': DATOS, 'CREWDECK_PUERTO': str(PUERTO), 'CREWDECK_OLLAMA_URL': 'http://127.0.0.1:1'}
    P['p'] = subprocess.Popen([BIN, 'servir'], stdout=LOG, stderr=subprocess.STDOUT, env=env)
    for _ in range(80):
        if Cliente().api('GET', '/api/estado')[0] == 200: return
        time.sleep(.25)
def parar():
    P['p'].terminate()
    try: P['p'].wait(10)
    except subprocess.TimeoutExpired: P['p'].kill()

# Ollama de mentira: vectores por temas (pan, luz, perro) para que «se parezca» lo que trata de lo mismo.
TEMAS = [('pan', 'elote', 'receta', 'harina', 'horno'), ('luz', 'cfe', 'recibo', 'factura', 'electricidad'), ('perro', 'gato', 'mascota', 'veterinario')]
OL = {'modelos': {}, 'entradas': [], 'embeds': 0}
def vector(t):
    t = t.lower()
    return [float(sum(t.count(p) for p in tema)) for tema in TEMAS] + [0.3]
class Ollama(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    def log_message(self, *a): pass
    def responder(self, codigo, v):
        b = json.dumps(v).encode()
        self.send_response(codigo); self.send_header('Content-Type', 'application/json'); self.send_header('Content-Length', str(len(b))); self.end_headers(); self.wfile.write(b)
    def lineas(self, l):
        self.send_response(200); self.send_header('Content-Type', 'application/x-ndjson'); self.send_header('Transfer-Encoding', 'chunked'); self.end_headers()
        for v in l:
            b = (json.dumps(v) + '\n').encode()
            self.wfile.write(b'%x\r\n%s\r\n' % (len(b), b)); self.wfile.flush(); time.sleep(.2)
        self.wfile.write(b'0\r\n\r\n'); self.wfile.flush()
    def cuerpo(self):
        n = int(self.headers.get('Content-Length') or 0)
        return json.loads(self.rfile.read(n) or b'{}')
    def do_GET(self):
        if self.path == '/api/version': return self.responder(200, {'version': '0.12.6'})
        if self.path == '/api/tags': return self.responder(200, {'models': [{'name': n, 'model': n, 'size': 274_000_000, 'details': {}} for n in OL['modelos']]})
        self.responder(404, {'error': 'no existe'})
    def do_POST(self):
        b = self.cuerpo()
        if self.path == '/api/pull':
            m = b.get('model')
            self.lineas([{'status': 'pulling manifest'}, {'status': 'pulling 970aa74c', 'total': 274_000_000, 'completed': 137_000_000}, {'status': 'success'}])
            OL['modelos'][m + ('' if ':' in m else ':latest')] = 1
            return
        if self.path == '/api/embed':
            m = b.get('model', '')
            if m + ('' if ':' in m else ':latest') not in OL['modelos']: return self.responder(404, {'error': f"model '{m}' not found"})
            ent = b.get('input')
            ent = ent if isinstance(ent, list) else [ent]
            OL['entradas'].extend(ent); OL['embeds'] += 1
            return self.responder(200, {'model': m, 'embeddings': [vector(t) for t in ent]})
        self.responder(404, {'error': 'no existe'})
class Servidor(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True
    def handle_error(self, *a): pass
srv = Servidor(('127.0.0.1', PUERTO_OLLAMA), Ollama)
threading.Thread(target=srv.serve_forever, daemon=True).start()

def esperar(c, cond, segundos=40):
    d = None
    for _ in range(segundos * 4):
        d = c.api('GET', '/api/busqueda-ia')[1]
        if cond(d): return d
        time.sleep(.25)
    return d
def leido(c, minimo):
    return esperar(c, lambda d: not d['repaso']['fase'] and d['repaso']['ultimo'] and d['repaso']['docs'] >= minimo)
def buscar(c, q):
    s, r = c.api('GET', '/api/busqueda-ia/buscar?q=' + urllib.parse.quote(q))
    return s, (r.get('resultados') if isinstance(r, dict) else r)
def titulos(r): return sorted(x['titulo'] for x in r)
def repasar(c, minimo=0):
    antes = c.api('GET', '/api/busqueda-ia')[1]['repaso']['ultimo']
    c.api('POST', '/api/busqueda-ia/repasar')
    return esperar(c, lambda d: not d['repaso']['fase'] and d['repaso']['ultimo'] and d['repaso']['ultimo'] != antes and d['repaso']['docs'] >= minimo) if antes else leido(c, minimo)

CLAVE = 'Prueba-' + secrets.token_hex(6)
arrancar()
try:
    a = Cliente()
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(a.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    a.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    for u, rol in (('lucia', 'miembro'), ('pepe', 'invitado')):
        s, r = a.api('POST', '/api/usuarios', {'usuario': u, 'contrasena': CLAVE, 'rol': rol, 'mi_contrasena': CLAVE})
        ok(s in (200, 201), f'usuario {u} ({rol}) [{s}]')
    l, g = Cliente(), Cliente()
    l.api('POST', '/api/sesion', {'usuario': 'lucia', 'contrasena': CLAVE})
    g.api('POST', '/api/sesion', {'usuario': 'pepe', 'contrasena': CLAVE})
    IDS = {x['usuario']: x['id'] for x in a.api('GET', '/api/usuarios')[1]['usuarios']}

    print('Sin activar')
    d = a.api('GET', '/api/busqueda-ia')[1]
    ok(d['activa'] is False and d['servidores'] == [] and d['modelo'] == 'granite-embedding:278m', 'apagada, sin servidores y con el modelo que hará falta')
    ok(g.api('GET', '/api/busqueda-ia')[0] == 403, 'un invitado: 403')
    ok(buscar(a, 'pan')[0] == 409, 'buscar sin activar: 409')
    ok(l.api('POST', '/api/busqueda-ia/activar', {'servidor': 1})[0] == 403, 'un miembro no activa: 403')
    s, sv = a.api('POST', '/api/ia-local/servidores', {'nombre': 'Ollama falso', 'url': URL_OLLAMA})
    ok(s == 201, f'añadir el Ollama ({s})')
    SID = sv['id']
    d = a.api('GET', '/api/busqueda-ia')[1]
    ok([x['id'] for x in d['servidores']] == [SID], 'aparece para elegir')
    ok('servidores' not in l.api('GET', '/api/busqueda-ia')[1], 'un miembro no ve la lista de servidores')
    ok(a.api('POST', '/api/busqueda-ia/activar', {'servidor': 999})[0] == 400, 'activar con uno que no existe: 400')

    print('Notas y archivos')
    def nota(c, t, cuerpo, compartida=False):
        s, r = c.api('POST', '/api/notas', {'titulo': t, 'cuerpo': cuerpo, 'compartida': compartida})
        return r.get('id') if isinstance(r, dict) else None
    N_PAN = nota(a, 'Receta del pan de elote', 'Moler el elote, harina y al horno.')
    N_LUZ = nota(a, 'Recibo de la CFE', 'La factura de la luz llega cada dos meses.', True)
    N_PERRO = nota(l, 'Mi perro', 'Llevar al perro al veterinario el lunes.')
    ok(all([N_PAN, N_LUZ, N_PERRO]), 'tres notas (una compartida)')
    PA = os.path.join(DATOS, 'personal', str(IDS['admin']))
    os.makedirs(os.path.join(PA, 'recetas', 'sub'), exist_ok=True)
    os.makedirs(os.path.join(PA, 'otra'), exist_ok=True)
    os.makedirs(os.path.join(PA, 'recetas', '.oculta'), exist_ok=True)
    os.makedirs(os.path.join(PA, 'recetas', '.papelera-crewdeck'), exist_ok=True)
    MARCA = 'MARCASECRETA' + secrets.token_hex(4)
    archivos = {
        'recetas/pan.md': '# Pan\nHarina, horno y receta de la abuela.',
        'recetas/sub/elote.txt': 'Pan de elote: receta.',
        'recetas/.env': f'PAN={MARCA}',
        'recetas/clave.pem': f'pan {MARCA}',
        'recetas/config.json': f'{{"pan": "{MARCA}"}}',
        'recetas/foto.jpg': f'pan {MARCA}',
        'recetas/.oculta/pan.md': f'pan {MARCA}',
        'recetas/.papelera-crewdeck/pan.md': f'pan {MARCA}',
        'recetas/grande.txt': 'pan ' * 300_000 + MARCA,
        'otra/pan.txt': f'pan {MARCA}',
    }
    for r, t in archivos.items():
        open(os.path.join(PA, r), 'w').write(t)
    open(os.path.join(PA, 'recetas', 'binario.txt'), 'wb').write(b'pan\x00' + MARCA.encode())
    os.symlink(os.path.join(PA, 'otra'), os.path.join(PA, 'recetas', 'enlace'))
    os.symlink(os.path.join(PA, 'otra', 'pan.txt'), os.path.join(PA, 'recetas', 'enlace.txt'))

    print('Activar')
    s, d = a.api('POST', '/api/busqueda-ia/activar', {'servidor': SID})
    ok(s == 200 and d['activa'] and d['servidor'] == SID, 'activada')
    d = leido(a, 3)
    ok('granite-embedding:278m' in OL['modelos'], 'bajó el modelo que faltaba')
    ok(d['repaso']['docs'] == 3 and d['repaso']['error'] is None, f'leyó las tres notas ({d["repaso"]})')
    ok(not any(e.startswith('search_') for e in OL['entradas']), 'los documentos van sin prefijo (granite no los usa)')

    print('Carpetas')
    ok(l.api('POST', '/api/busqueda-ia/carpetas', {'fuente': 'carpeta:1', 'ruta': '/'})[0] == 403, 'un miembro, otra fuente: 403')
    ok(a.api('POST', '/api/busqueda-ia/carpetas', {'fuente': 'personal', 'ruta': '/recetas/../otra'})[0] == 400, 'con «..»: 400')
    ok(a.api('POST', '/api/busqueda-ia/carpetas', {'fuente': 'personal', 'ruta': '/no-existe'})[0] == 404, 'una que no existe: 404')
    ok(a.api('POST', '/api/busqueda-ia/carpetas', {'fuente': 'personal', 'ruta': '/recetas/pan.md'})[0] == 400, 'un archivo no es carpeta: 400')
    s, d = a.api('POST', '/api/busqueda-ia/carpetas', {'fuente': 'personal', 'ruta': '/recetas/'})
    ok(s == 200 and [(c['fuente'], c['ruta']) for c in d['carpetas']] == [('personal', '/recetas')], f'añadida /recetas ({d.get("carpetas") if isinstance(d, dict) else d})')
    a.api('POST', '/api/busqueda-ia/carpetas', {'fuente': 'personal', 'ruta': '/recetas'})
    ok(len(a.api('GET', '/api/busqueda-ia')[1]['carpetas']) == 1, 'la misma otra vez no se repite')
    s, d = l.api('POST', '/api/busqueda-ia/carpetas', {'fuente': 'personal', 'ruta': '/'})
    ok(s == 200 and len(d['carpetas']) == 1, 'lucia elige su carpeta personal (aunque nunca abrió el explorador)')
    PL = os.path.join(DATOS, 'personal', str(IDS['lucia']))
    ok(os.path.isdir(PL), 'su carpeta personal quedó creada')
    open(os.path.join(PL, 'perro.txt'), 'w').write('Vacunas del perro y del gato.')
    d = repasar(a, 6)
    ok(d['repaso']['docs'] == 6, f'3 notas + pan.md + sub/elote.txt + perro.txt ({d["repaso"]["docs"]})')
    ok(not any(MARCA in e for e in OL['entradas']), 'nunca leyó sensibles, ocultos, papelera, binarios, enlaces, grandes ni otras extensiones')

    print('Buscar')
    s, r = buscar(a, 'cómo hago pan de elote')
    ok(s == 200 and titulos(r) == ['Receta del pan de elote', 'elote.txt', 'pan.md'], f'el administrador: su nota y sus dos archivos ({titulos(r) if s == 200 else r})')
    ok(OL['entradas'][-1] == 'cómo hago pan de elote', 'la pregunta va tal cual')
    x = next(x for x in r if x['titulo'] == 'elote.txt')
    ok(x['tipo'] == 'archivo' and x['fuente'] == 'personal' and x['carpeta'] == '/recetas/sub' and x['archivo'] == 'elote.txt', f'el archivo dice dónde está ({x})')
    x = next(x for x in r if x['tipo'] == 'nota')
    ok(x['nota'] == N_PAN and 0 < x['puntaje'] <= 1 and 'elote' in x['fragmento'], 'la nota, con su id, puntaje y fragmento')
    s, r = buscar(l, 'receta de pan')
    ok(s == 200 and r == [], f'lucia no ve la nota ni los archivos del administrador ({titulos(r) if s == 200 else r})')
    s, r = buscar(l, 'recibo de la luz')
    ok(titulos(r) == ['Recibo de la CFE'], 'lucia ve la nota compartida')
    s, r = buscar(l, 'mi mascota')
    ok(titulos(r) == ['Mi perro', 'perro.txt'], f'lucia: su nota y su archivo ({titulos(r)})')
    s, r = buscar(a, 'mi mascota')
    ok(r == [], 'el administrador no ve la nota privada de lucia ni su carpeta personal')
    ok(buscar(g, 'pan')[0] == 403, 'un invitado no busca: 403')
    ok(buscar(a, 'x')[0] == 400 and buscar(a, 'x' * 501)[0] == 400, 'muy corta o muy larga: 400')

    print('Cambios')
    open(os.path.join(PA, 'recetas', 'pan.md'), 'w').write('# Mascota\nEl gato del vecino.')
    os.utime(os.path.join(PA, 'recetas', 'pan.md'), (time.time() + 5, time.time() + 5))
    a.api('DELETE', f'/api/notas/{N_PAN}')
    n0 = len(OL['entradas'])
    d = repasar(a)
    nuevos = OL['entradas'][n0:]
    ok(len(nuevos) == 1 and 'gato' in nuevos[0], f'solo vuelve a leer lo que cambió ({len(nuevos)} trozos)')
    s, r = buscar(a, 'pan de elote')
    ok(titulos(r) == ['elote.txt'], f'sin la nota borrada ni el archivo que cambió de tema ({titulos(r)})')
    s, r = buscar(a, 'gato')
    ok(titulos(r) == ['pan.md'], 'el archivo cambiado, con su tema nuevo')
    cid = a.api('GET', '/api/busqueda-ia')[1]['carpetas'][0]['id']
    ok(l.api('DELETE', f'/api/busqueda-ia/carpetas/{cid}')[0] == 404, 'lucia no quita la carpeta de otro: 404')
    ok(a.api('DELETE', f'/api/busqueda-ia/carpetas/{cid}')[0] == 200, 'quitar la carpeta')
    ok(buscar(a, 'pan de elote')[1] == [], 'ya no salen sus archivos (aunque el índice aún no se repase)')
    d = repasar(a)
    ok(d['repaso']['docs'] == 3, f'y el repaso los olvida ({d["repaso"]["docs"]})')

    print('Reinicio')
    parar(); arrancar()
    a.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    d = a.api('GET', '/api/busqueda-ia')[1]
    ok(d['activa'] and d['repaso']['docs'] == 3, 'sigue activada y con su índice')
    ok(titulos(buscar(a, 'recibo de luz')[1]) == ['Recibo de la CFE'], 'y busca')

    print('Desactivar')
    ok(l.api('DELETE', '/api/busqueda-ia')[0] == 403, 'un miembro no desactiva: 403')
    s, d = a.api('DELETE', '/api/busqueda-ia')
    ok(s == 200 and not d['activa'] and d['repaso']['docs'] == 0, 'desactivada y sin índice')
    ok(len(l.api('GET', '/api/busqueda-ia')[1]['carpetas']) == 1, 'cada quien conserva sus carpetas')
    ok(buscar(l, 'perro')[0] == 409, 'buscar: 409')
finally:
    parar()
    srv.shutdown()

print('\n' + (f'FALLOS: {fallos}' if fallos else 'TODO BIEN'))
sys.exit(1 if fallos else 0)
