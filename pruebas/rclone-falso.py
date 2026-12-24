#!/usr/bin/env python3
# rclone de mentira para pruebas/nubes-local.py (encargo 53). Imita lo que usa Crewdeck:
#   version · obscure - · lsf · about --json · copy/check/delete con --use-json-log · authorize <tipo> --auth-no-open-browser
# Las «nubes» son carpetas: `n<id>:ruta` → $FAKE_NUBES/n<id>/ruta. Lee --config y exige que exista la sección.
# Para provocar cosas:
#   - S3 con secret_access_key «mala» o WebDAV con otra contraseña que «buena» → 403.
#   - Un archivo «no-se-puede*» en el origen → error y código 1.
#   - Un archivo «cambia-al-copiar*» se copia distinto (la comprobación lo ve).
#   - FAKE_RCLONE_LENTO=<segundos por archivo> para poder cancelar.
#   - authorize: el código «bueno» da el token; otro, un error.
import base64, http.server, json, os, shutil, sys, threading, time

args = sys.argv[1:]
def opcion(n, por_defecto=None):
    return args[args.index(n) + 1] if n in args and args.index(n) + 1 < len(args) else por_defecto

def salir_error(msg, codigo=1):
    if '--use-json-log' in args:
        print(json.dumps({'level': 'error', 'msg': msg, 'source': 'falso', 'time': 'x'}), file=sys.stderr)
    else:
        print(f'2026/12/21 10:00:00 ERROR : {msg}', file=sys.stderr)
    sys.exit(codigo)

def conf():
    secs, actual = {}, None
    ruta = opcion('--config')
    if not ruta or not os.path.exists(ruta): return {}
    for l in open(ruta):
        l = l.strip()
        if l.startswith('[') and l.endswith(']'):
            actual = l[1:-1]; secs[actual] = {}
        elif '=' in l and actual:
            k, v = l.split('=', 1); secs[actual][k.strip()] = v.strip()
    return secs

def lugar(r):
    """n<id>:ruta → carpeta; una ruta absoluta queda igual."""
    if r.startswith('/'): return r
    nombre, _, ruta = r.partition(':')
    s = conf().get(nombre)
    if s is None: salir_error(f'Failed to create file system for "{r}": didn\'t find section in config file')
    if s.get('type') == 's3' and s.get('secret_access_key') == 'mala': salir_error('Failed to lsf: AccessDenied: Access Denied status code: 403')
    if s.get('type') == 'webdav' and s.get('pass') != 'OBS' + base64.b64encode(b'buena').decode(): salir_error('Failed to lsf: 401 Unauthorized')
    if s.get('type') in ('drive', 'onedrive', 'dropbox') and 'access_token' not in s.get('token', ''): salir_error('Failed to create file system: empty token found')
    return os.path.join(os.environ['FAKE_NUBES'], nombre, ruta)

def stats(b, tb, t, tt, err=0):
    print(json.dumps({'level': 'notice', 'msg': 'Transferred', 'stats': {'bytes': b, 'totalBytes': tb, 'transfers': t, 'totalTransfers': tt, 'speed': 1024.0, 'errors': err}, 'time': 'x'}), file=sys.stderr, flush=True)

def archivos(base):
    for d, _, fs in os.walk(base):
        for f in sorted(fs):
            p = os.path.join(d, f)
            yield os.path.relpath(p, base), p

orden = args[0] if args else ''
if orden == 'version':
    print('rclone v1.68.2\n- os/version: falso'); sys.exit(0)
if orden == 'obscure':
    print('OBS' + base64.b64encode(sys.stdin.read().encode()).decode()); sys.exit(0)
if orden == 'lsf':
    d = lugar(args[1])
    os.makedirs(d, exist_ok=True)
    for x in sorted(os.listdir(d)):
        if os.path.isdir(os.path.join(d, x)): print(x + '/')
    sys.exit(0)
if orden == 'about':
    nombre = args[1].split(':')[0]
    lugar(args[1])
    if conf().get(nombre, {}).get('type') == 's3': salir_error('about is not supported by this remote')
    print(json.dumps({'total': 15 * 2**30, 'used': 5 * 2**30, 'free': 10 * 2**30})); sys.exit(0)
if orden == 'copy':
    o, d = lugar(args[1]), lugar(args[2])
    if not os.path.isdir(o): salir_error(f'directory not found: {args[1]}')
    l = list(archivos(o)); tb = sum(os.path.getsize(p) for _, p in l)
    lento = float(os.environ.get('FAKE_RCLONE_LENTO', '0'))
    b = t = err = 0
    stats(0, tb, 0, len(l))
    for rel, p in l:
        if os.path.basename(p).startswith('no-se-puede'):
            err += 1
            print(json.dumps({'level': 'error', 'msg': 'Failed to copy: permission denied', 'object': rel, 'time': 'x'}), file=sys.stderr, flush=True)
            continue
        dst = os.path.join(d, rel); os.makedirs(os.path.dirname(dst), exist_ok=True)
        shutil.copyfile(p, dst)
        if os.path.basename(p).startswith('cambia-al-copiar'):
            with open(dst, 'a') as f: f.write('x')
        b += os.path.getsize(p); t += 1
        if lento: time.sleep(lento)
        stats(b, tb, t, len(l), err)
    for dd, ds, _ in os.walk(o):
        for x in ds: os.makedirs(os.path.join(d, os.path.relpath(os.path.join(dd, x), o)), exist_ok=True)
    stats(b, tb, t, len(l), err)
    sys.exit(1 if err else 0)
if orden == 'check':
    o, d = lugar(args[1]), lugar(args[2])
    dif = 0; iguales = []
    for rel, p in archivos(o):
        q = os.path.join(d, rel)
        if not os.path.exists(q): print('- ' + rel); dif += 1
        elif open(p, 'rb').read() != open(q, 'rb').read(): print('* ' + rel); dif += 1
        else: print('= ' + rel); iguales.append(rel)
    if opcion('--match'):
        with open(opcion('--match'), 'w') as f: f.writelines(x + '\n' for x in iguales)
    if os.environ.get('FAKE_RCLONE_LLEGA') and '--match' in args:  # un archivo que aparece después de comprobar
        with open(os.path.join(o, 'llego-tarde.txt'), 'w') as f: f.write('nuevo')
    if dif: print(json.dumps({'level': 'error', 'msg': f'{dif} differences found', 'time': 'x'}), file=sys.stderr)
    sys.exit(1 if dif else 0)
if orden == 'delete':
    o = lugar(args[1])
    for rel in open(opcion('--files-from-raw')).read().splitlines(): os.remove(os.path.join(o, rel))
    sys.exit(0)
if orden == 'rmdirs':
    o = lugar(args[1])
    for dd, ds, _ in sorted(os.walk(o), key=lambda x: -len(x[0])):
        if dd != o:
            try: os.rmdir(dd)
            except OSError: pass
    sys.exit(0)
if orden == 'authorize':
    tipo = args[1]
    estado = 'estado-' + str(os.getpid())
    hecho = threading.Event(); resultado = {}
    class H(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a): pass
        def do_GET(self):
            from urllib.parse import urlparse, parse_qs
            u = urlparse(self.path); q = parse_qs(u.query)
            if u.path == '/auth':
                self.send_response(302); self.send_header('Location', f'https://cuentas.ejemplo/{tipo}/oauth?state={estado}'); self.end_headers(); return
            if u.path == '/' and q.get('state') == [estado] and q.get('code') == ['bueno']:
                resultado['ok'] = True
                self.send_response(200); self.end_headers(); self.wfile.write(b'Success'); hecho.set(); return
            resultado['ok'] = False
            self.send_response(200); self.end_headers(); self.wfile.write(b'Error: state mismatch or access denied'); hecho.set()
    s = http.server.HTTPServer(('127.0.0.1', 53682), H)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    print(f'2026/12/21 10:00:00 NOTICE: If your browser doesn\'t open automatically go to the following link: http://127.0.0.1:53682/auth?state={estado}', file=sys.stderr, flush=True)
    print('2026/12/21 10:00:00 NOTICE: Log in and authorize rclone for access', file=sys.stderr, flush=True)
    if not hecho.wait(600): sys.exit(1)
    if not resultado.get('ok'):
        print('2026/12/21 10:00:00 ERROR : Failed to get token: access denied', file=sys.stderr, flush=True); sys.exit(1)
    tok = json.dumps({'access_token': f'falso-{tipo}', 'token_type': 'Bearer', 'refresh_token': 'r', 'expiry': '2026-12-31T00:00:00Z'})
    print(f'Paste the following into your remote machine --->\n{tok}\n<---End paste', flush=True)
    s.shutdown(); sys.exit(0)
salir_error(f'orden desconocida: {orden}')
