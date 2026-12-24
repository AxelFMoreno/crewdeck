# Prueba del encargo 69 (DLNA) con un núcleo de verdad, un `docker` de mentira, un ayudante de root de mentira y una
# página de estado de MiniDLNA de mentira (CREWDECK_DLNA_ESTADO).
#   python3 -I pruebas/dlna-local.py <binario crewdeck x86_64>
# MiniDLNA de verdad, el anuncio en la red y el cortafuegos real van en la VM (con una tele o con `gssdp-discover`).
import http.cookiejar, http.server, json, os, secrets, socketserver, subprocess, sys, tempfile, threading, time, urllib.error, urllib.request
BIN, PUERTO = sys.argv[1], 18421
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c
DATOS = tempfile.mkdtemp(prefix='crewdeck-dlna69-')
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

# ---------- docker de mentira: imagen, run, inspect, rm y volume; apunta cada orden ----------
FALSO = os.path.join(DATOS, 'falso'); FBIN = os.path.join(FALSO, 'bin'); os.makedirs(FBIN)
with open(os.path.join(FBIN, 'docker'), 'w') as f:
    f.write(f"""#!/usr/bin/env python3
import json, os, shutil, sys, time
F = {FALSO!r}
a = sys.argv[1:]
if 'crewdeck-dlna' not in ' '.join(a) and a[:1] != ['build']: sys.exit(0)
open(os.path.join(F, 'ordenes.log'), 'a').write(json.dumps(a) + '\\n')
if a[:2] == ['image', 'inspect']: sys.exit(0 if os.path.exists(os.path.join(F, 'imagen')) else 1)
if a[:1] == ['build']:
    assert 'minidlna' in open(os.path.join(a[-1], 'Dockerfile')).read()
    time.sleep(1); open(os.path.join(F, 'imagen'), 'w').close(); sys.exit(0)
if a[:2] == ['rm', '-f']:
    if os.path.exists(os.path.join(F, 'corriendo')): os.remove(os.path.join(F, 'corriendo'))
    sys.exit(0)
if a[:1] == ['run']:
    src = next(x for x in a if 'dst=/etc/crewdeck/minidlna.conf' in x).split('src=')[1].split(',')[0]
    shutil.copy(src, os.path.join(F, 'conf-visto'))
    open(os.path.join(F, 'corriendo'), 'w').close(); print('abc123'); sys.exit(0)
if a[:1] == ['inspect']:
    if os.path.exists(os.path.join(F, 'corriendo')): print('running'); sys.exit(0)
    print('Error: No such object: crewdeck-dlna', file=sys.stderr); sys.exit(1)
sys.exit(0)
""")
os.chmod(os.path.join(FBIN, 'docker'), 0o755)
def ordenes(): return [json.loads(l) for l in open(os.path.join(FALSO, 'ordenes.log'))] if os.path.exists(os.path.join(FALSO, 'ordenes.log')) else []
def corridas(): return [o for o in ordenes() if o[:1] == ['run']]

# ---------- ayudante de mentira (root): cf_dlna; «sin-ufw» imita un equipo sin ufw ----------
import socket
SOCK = os.path.join(DATOS, 'ayudante.sock'); PEDIDOS = []; AY = {'modo': 'bien'}
class Ayudante(socketserver.StreamRequestHandler):
    def handle(self):
        p = json.loads(self.rfile.readline()); PEDIDOS.append(p)
        if p['accion'] != 'cf_dlna' or set(p['args']) != {'abrir'}: r = {'error': 'Acción desconocida'}
        elif AY['modo'] == 'sin-ufw': r = {'error': 'Este equipo no tiene ufw (el cortafuegos de Ubuntu): instálalo con «sudo apt install ufw»'}
        elif AY['modo'] == 'falla': r = {'error': 'ERROR: Could not load logging rules'}
        else: r = {'ok': {'ok': True}}
        self.wfile.write((json.dumps(r) + '\n').encode())
ay = socketserver.ThreadingUnixStreamServer(SOCK, Ayudante)
threading.Thread(target=ay.serve_forever, daemon=True).start()
def cf(): return [p['args']['abrir'] for p in PEDIDOS if p['accion'] == 'cf_dlna']

# ---------- la página de estado de MiniDLNA ----------
class Estado(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        b = b'<HTML><BODY><h3>Media library</h3><table border=1 cellpadding=10><tr><td>Audio files</td><td>340</td></tr><tr><td>Video files</td><td>12</td></tr><tr><td>Image files</td><td>1500</td></tr></table></BODY></HTML>'
        self.send_response(200); self.send_header('Content-Type', 'text/html'); self.send_header('Content-Length', str(len(b))); self.end_headers(); self.wfile.write(b)
est = http.server.HTTPServer(('127.0.0.1', 0), Estado)
threading.Thread(target=est.serve_forever, daemon=True).start()

ENV = {'PATH': FBIN + ':' + os.environ['PATH'], 'CREWDECK_AYUDANTE_SOCKET': SOCK, 'CREWDECK_DLNA_ESTADO': f'127.0.0.1:{est.server_address[1]}'}
def esperar(n, cond, seg=20):
    r = None
    for _ in range(seg * 5):
        r = n.api('GET', '/api/dlna')[1]
        if cond(r): return r
        time.sleep(.2)
    return r

MEDIOS = os.path.join(DATOS, 'medios')
for x in ('peliculas', 'musica', 'fotos'): os.makedirs(os.path.join(MEDIOS, x))
CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar(ENV)
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    ok(Nucleo().api('GET', '/api/dlna')[0] == 401, 'sin sesión: 401')
    ids = {}
    for x in ('peliculas', 'musica', 'fotos'):
        s, r = n.api('POST', '/api/carpetas', {'nombre': x, 'ruta': os.path.join(MEDIOS, x)})
        ids[x] = next(c['id'] for c in (r['carpetas'] if isinstance(r, dict) else r) if c['nombre'] == x)
    print('Apagado')
    s, d = n.api('GET', '/api/dlna')
    ok(s == 200 and d['activo'] is False and d['estado'] == 'no_existe' and d['carpetas'] == [] and len(d['disponibles']) == 3, f'apagado, con las tres carpetas para elegir ({d.get("estado")})')
    ok(d['nombre'].startswith('Crewdeck') and [t['id'] for t in d['tipos']] == ['V', 'A', 'P', ''], f'nombre por omisión ({d["nombre"]}) y los cuatro tipos')
    print('Validación')
    for cuerpo, que in [({'nombre': 'x\nport=1', 'carpetas': [{'id': ids['peliculas'], 'tipo': 'V'}]}, 'un nombre con salto de línea'),
                        ({'nombre': 'Tele', 'carpetas': []}, 'sin carpetas'),
                        ({'nombre': 'Tele', 'carpetas': [{'id': 999, 'tipo': 'V'}]}, 'una carpeta que no existe'),
                        ({'nombre': 'Tele', 'carpetas': [{'id': ids['peliculas'], 'tipo': 'X'}]}, 'un tipo raro')]:
        s, r = n.api('PUT', '/api/dlna', cuerpo)
        ok(s == 400, f'{que}: 400 ({r.get("error")})')
    ok(corridas() == [] and not any(o[:1] == ['build'] for o in ordenes()), 'y no se tocó Docker')
    print('Encender')
    s, d = n.api('PUT', '/api/dlna', {'nombre': 'Tele de la sala', 'carpetas': [{'id': ids['peliculas'], 'tipo': 'V'}, {'id': ids['musica'], 'tipo': 'A'}, {'id': ids['fotos'], 'tipo': 'P'}]})
    ok(s == 200 and d['estado'] == 'preparando' and d['activo'] is True, f'empieza a prepararse ({s} {d.get("estado")} {d.get("fase")})')
    ok(n.api('PUT', '/api/dlna', {'nombre': 'Otra', 'carpetas': [{'id': ids['peliculas'], 'tipo': 'V'}]})[0] == 409, 'otro cambio mientras tanto: 409')
    d = esperar(n, lambda r: r['estado'] == 'funcionando')
    ok(d['estado'] == 'funcionando' and d['error'] is None and d['aviso'] is None, f'encendido ({d.get("estado")} {d.get("error")} {d.get("aviso")})')
    ok(d['archivos'] == {'videos': 12, 'musica': 340, 'fotos': 1500}, f'cuenta los archivos de la página de estado ({d.get("archivos")})')
    ok(sum(1 for o in ordenes() if o[:1] == ['build']) == 1, 'construyó su imagen (una vez)')
    a = corridas()[-1]; t = ' '.join(a)
    for x in ['--network host', '--read-only', '--cap-drop ALL', 'no-new-privileges', '--user 1600:1600', '--restart unless-stopped', 'crewdeck-dlna:/var/cache/minidlna']:
        ok(x in t, f'docker run: {x}')
    for k, x in ids.items():
        ok(f'type=bind,src={os.path.realpath(os.path.join(MEDIOS, k))},dst=/medios/{x},readonly' in t, f'«{k}» entra de solo lectura en /medios/{x}')
    ok(f'--group-add {os.stat(MEDIOS).st_gid}' in t or os.stat(MEDIOS).st_gid == 0, 'con el grupo de las carpetas, para poder leerlas')
    ok(a[-1] == 'crewdeck-dlna:1', 'sin «-R» la primera vez (lee todo al empezar)')
    c = open(os.path.join(FALSO, 'conf-visto')).read()
    ok('friendly_name=Tele de la sala\n' in c and f'media_dir=V,/medios/{ids["peliculas"]}\n' in c and f'media_dir=A,/medios/{ids["musica"]}\n' in c and f'media_dir=P,/medios/{ids["fotos"]}\n' in c, 'su configuración: nombre y cada carpeta con su tipo')
    ok('wide_links=no\n' in c and 'port=8200\n' in c and 'inotify=yes\n' in c, 'sin seguir enlaces fuera de las carpetas, puerto 8200 y cambios al momento')
    ok(oct(os.stat(os.path.join(DATOS, 'dlna', 'minidlna.conf')).st_mode & 0o777) == '0o644', 'la configuración se puede leer desde el contenedor (644)')
    ok(cf() == [True], f'pidió a root abrir sus puertos ({cf()})')
    print('Cambiar, volver a leer, sin ufw y con fallo del cortafuegos')
    AY['modo'] = 'sin-ufw'
    s, d = n.api('PUT', '/api/dlna', {'nombre': 'Tele de la sala', 'carpetas': [{'id': ids['peliculas'], 'tipo': ''}, {'id': ids['fotos'], 'tipo': 'P'}]})
    d = esperar(n, lambda r: r['estado'] == 'funcionando')
    c = open(os.path.join(FALSO, 'conf-visto')).read()
    ok(d['aviso'] is None and f'media_dir=/medios/{ids["peliculas"]}\n' in c and f'/medios/{ids["musica"]}' not in c, 'cambiar: «De todo» sin letra y sin la música; sin ufw no hay aviso')
    ok(sum(1 for o in ordenes() if o[:1] == ['build']) == 1 and len(corridas()) == 2, 'no vuelve a construir la imagen')
    AY['modo'] = 'falla'
    s, d = n.api('POST', '/api/dlna/releer')
    ok(s == 200, 'volver a leer')
    d = esperar(n, lambda r: r['estado'] == 'funcionando' and len(corridas()) == 3)
    ok(corridas()[-1][-1] == '-R', 'con «-R» (todo desde cero)')
    ok('Could not load logging rules' in (d['aviso'] or ''), f'si el cortafuegos falla, lo avisa ({d.get("aviso")})')
    AY['modo'] = 'bien'
    print('Borrar una carpeta que compartía')
    s, r = n.api('DELETE', f'/api/carpetas/{ids["fotos"]}')
    ok(s == 200, 'borrar «fotos»')
    d = esperar(n, lambda r: r['estado'] == 'funcionando' and len(corridas()) == 4)
    c = open(os.path.join(FALSO, 'conf-visto')).read()
    ok(len(corridas()) == 4 and f'/medios/{ids["fotos"]}' not in c and [x['nombre'] for x in d['carpetas']] == ['peliculas'], 'se vuelve a encender sin ella')
    print('Una carpeta que ya no existe en el disco')
    os.rename(os.path.join(MEDIOS, 'peliculas'), os.path.join(MEDIOS, 'peliculas-movida'))
    s, d = n.api('PUT', '/api/dlna', {'nombre': 'Tele de la sala', 'carpetas': [{'id': ids['peliculas'], 'tipo': 'V'}]})
    d = esperar(n, lambda r: r['estado'] != 'preparando')
    ok('Ninguna de las carpetas' in (d['error'] or ''), f'lo dice ({d.get("error")})')
    os.rename(os.path.join(MEDIOS, 'peliculas-movida'), os.path.join(MEDIOS, 'peliculas'))
    s, d = n.api('PUT', '/api/dlna', {'nombre': 'Tele de la sala', 'carpetas': [{'id': ids['peliculas'], 'tipo': 'V'}, {'id': ids['musica'], 'tipo': 'A'}]})
    d = esperar(n, lambda r: r['estado'] == 'funcionando')
    ok(d['error'] is None, 'al volver la carpeta, enciende')
    print('Apagar')
    antes = len(cf())
    s, d = n.api('DELETE', '/api/dlna')
    ok(s == 200 and d['activo'] is False and d['estado'] == 'no_existe', f'apagado ({d.get("estado")})')
    ok(['volume', 'rm', 'crewdeck-dlna'] in ordenes() and cf()[antes:] == [False], 'quita su volumen y pide a root cerrar sus puertos')
    ok(sorted(x['nombre'] for x in d['carpetas']) == ['musica', 'peliculas'], 'recuerda las carpetas para la próxima vez')
    ok(n.api('POST', '/api/dlna/releer')[0] == 409, 'volver a leer, apagado: 409')
    print('Reiniciar')
    n.parar(); n.arrancar(ENV)
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    d = n.api('GET', '/api/dlna')[1]
    ok(d['activo'] is False and d['nombre'] == 'Tele de la sala' and len(d['carpetas']) == 2, 'tras reiniciar sigue apagado, con su nombre y sus carpetas')
finally:
    n.parar()
print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'))
sys.exit(1 if fallos else 0)
