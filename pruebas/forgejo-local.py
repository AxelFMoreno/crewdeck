# Prueba del encargo 66 (Forgejo con un botón) con un núcleo de verdad, un `docker` de mentira y un Forgejo de mentira
# (su API y git por HTTP).
#   python3 -I pruebas/forgejo-local.py <binario crewdeck x86_64> [puerto]
# El Forgejo de mentira comprueba los permisos de cada token como el de verdad (encargo 66b).
import base64, http.cookiejar, json, os, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 18403
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-forgejo66-')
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



# ---------- docker de mentira (apunta cada orden) y Forgejo de mentira (su API y git por HTTP «tonto») ----------
import http.server, shutil, threading
FALSO = os.path.join(DATOS, 'falso'); os.makedirs(FALSO)
TOKEN = 'ab' * 20
TOKEN_GIT = 'cd' * 20
with open(os.path.join(FALSO, 'docker'), 'w') as f:
    f.write(f"""#!/usr/bin/env python3
import json, os, sys, time
F = {FALSO!r}
a = sys.argv[1:]
open(os.path.join(F, 'ordenes.log'), 'a').write(json.dumps(a) + '\\n')
if a[:1] == ['pull']:
    if os.path.exists(os.path.join(F, 'pull-falla')):
        print('Error response from daemon: manifest unknown', file=sys.stderr); sys.exit(1)
    time.sleep(.5); sys.exit(0)
if a[:2] == ['rm', '-f']:
    sys.exit(0)
if a[:1] == ['run']:
    print('abc123'); sys.exit(0)
if a[:5] == ['exec', '-u', 'git', 'crewdeck-forgejo', 'forgejo']:
    if 'create' in a:
        if os.path.exists(os.path.join(F, 'servicio')):
            print('Command error: CreateUser: user already exists [name: crewdeck]', file=sys.stderr); sys.exit(1)
        open(os.path.join(F, 'servicio'), 'w').write('1'); sys.exit(0)
    if 'generate-access-token' in a:
        permisos = a[a.index('--scopes') + 1]
        t = {TOKEN!r} if 'write:admin' in permisos else {TOKEN_GIT!r}
        tk = os.path.join(F, 'tokens.json')
        d = json.load(open(tk)) if os.path.exists(tk) else {{}}
        d[t] = permisos.split(','); json.dump(d, open(tk, 'w'))
        print('2026/12/21 19:00:00 ...WARN cosas'); print(t); sys.exit(0)
print('orden no esperada', a, file=sys.stderr); sys.exit(1)
""")
os.chmod(os.path.join(FALSO, 'docker'), 0o755)
REPOS = os.path.join(FALSO, 'repos')
FG = {'usuarios': {}, 'peticiones': [], 'repos': [], 'git': []}

def permisos(t):
    tk = os.path.join(FALSO, 'tokens.json')
    return json.load(open(tk)).get(t, []) if t and os.path.exists(tk) else []
def puede(t, categoria, escribir):
    # Como Forgejo: «write:x» incluye «read:x»; «all» lo incluye todo.
    p = permisos(t)
    return 'all' in p or f'write:{categoria}' in p or (not escribir and f'read:{categoria}' in p)

class Forgejo(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def responder(self, cod, v=None, crudo=None, tipo='application/json'):
        b = crudo if crudo is not None else json.dumps(v if v is not None else {}).encode()
        self.send_response(cod); self.send_header('content-type', tipo); self.send_header('content-length', str(len(b))); self.end_headers(); self.wfile.write(b)
    def hacer(self, m):
        n = int(self.headers.get('content-length') or 0)
        cuerpo = json.loads(self.rfile.read(n)) if n else None
        p = self.path
        FG['peticiones'].append((m, p, cuerpo, self.headers.get('authorization')))
        if m == 'GET' and p == '/api/healthz': return self.responder(200, {'status': 'pass'})
        if m == 'GET' and p == '/api/v1/version': return self.responder(200, {'version': '15.0.14'})
        if p.startswith('/api/'):
            a = (self.headers.get('authorization') or '').removeprefix('token ')
            if not permisos(a): return self.responder(401, {'message': 'token is required'})
            categoria = 'admin' if p.startswith('/api/v1/admin/') else 'repository'
            if not puede(a, categoria, m != 'GET'): return self.responder(403, {'message': f'token does not have at least one of required scope(s): [{"write" if m != "GET" else "read"}:{categoria}]'})
            if m == 'DELETE' and p.startswith('/api/v1/repos/'):
                _, _, _, _, u, r = p.split('/')
                d = os.path.join(REPOS, u, r + '.git')
                if not os.path.isdir(d): return self.responder(404, {'message': 'not found'})
                shutil.rmtree(d); FG['repos'] = [x for x in FG['repos'] if (x[0], x[1]['name']) != (u, r)]
                return self.responder(204, crudo=b'')
            if m == 'POST' and p == '/api/v1/admin/users':
                u = cuerpo['username']
                if u.lower() in {x.lower() for x in FG['usuarios']}: return self.responder(422, {'message': f'user already exists [name: {u}]'})
                FG['usuarios'][u] = {'login': u, 'email': cuerpo['email'], 'is_admin': False, 'clave': cuerpo['password']}
                return self.responder(201, {'login': u})
            if m == 'PATCH' and p.startswith('/api/v1/admin/users/'):
                u = p.rsplit('/', 1)[1]; FG['usuarios'][u]['is_admin'] = bool(cuerpo.get('admin')); return self.responder(200, {})
            if m == 'GET' and p.startswith('/api/v1/admin/users'):
                lista = [{'login': 'crewdeck', 'email': 'crewdeck@crewdeck.local', 'is_admin': True}] + [{k: v for k, v in x.items() if k != 'clave'} for x in FG['usuarios'].values()]
                return self.responder(200, lista)
            if m == 'POST' and p.startswith('/api/v1/admin/users/') and p.endswith('/repos'):
                u = p.split('/')[5]
                d = os.path.join(REPOS, u, cuerpo['name'] + '.git')
                if os.path.exists(d): return self.responder(409, {'message': 'repository already exists'})
                subprocess.run(['git', 'init', '-q', '--bare', '-b', 'main', d], check=True)
                subprocess.run(['git', '-C', d, 'update-server-info'], check=True)
                FG['repos'].append((u, cuerpo))
                return self.responder(201, {'full_name': f'{u}/{cuerpo["name"]}'})
            return self.responder(404, {'message': 'falso: ' + m + ' ' + p})
        # git por HTTP «tonto»: archivos del repositorio bare, con usuario y token (repository de lectura, como Forgejo).
        a = self.headers.get('authorization') or ''
        try: us, tk = base64.b64decode(a.removeprefix('Basic ')).decode().split(':', 1)
        except Exception: us, tk = '', ''
        if not puede(tk, 'repository', False):
            b = b'{}'; self.send_response(401); self.send_header('www-authenticate', 'Basic realm="Gitea"'); self.send_header('content-length', '2'); self.end_headers(); self.wfile.write(b); return
        FG['git'].append(tk)
        ruta = os.path.normpath(os.path.join(REPOS, p.split('?')[0].lstrip('/')))
        if m == 'GET' and ruta.startswith(REPOS) and os.path.isfile(ruta): return self.responder(200, crudo=open(ruta, 'rb').read(), tipo='application/octet-stream')
        return self.responder(404, {'message': 'no existe'})
    def do_GET(self): self.hacer('GET')
    def do_POST(self): self.hacer('POST')
    def do_PATCH(self): self.hacer('PATCH')
    def do_DELETE(self): self.hacer('DELETE')
srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Forgejo)
threading.Thread(target=srv.serve_forever, daemon=True).start()
BASE = f'http://127.0.0.1:{srv.server_address[1]}'
ENV = {'PATH': FALSO + ':' + os.environ['PATH'], 'CREWDECK_FORGEJO_URL': BASE}
def ordenes(): return [json.loads(l) for l in open(os.path.join(FALSO, 'ordenes.log'))] if os.path.exists(os.path.join(FALSO, 'ordenes.log')) else []
def esperar(n, hasta='lista', seg=40):
    for _ in range(seg * 4):
        s, r = n.api('GET', '/api/forgejo')
        if r.get('estado') in (hasta, 'error'): return r
        time.sleep(.25)
    return r

CLAVE = 'Prueba-' + secrets.token_hex(6)
CLAVE_FJ = 'Forgejo-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar(ENV)
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    ok(n.api('POST', '/api/usuarios', {'usuario': 'lucia', 'contrasena': 'otra-clave-123', 'rol': 'miembro', 'mi_contrasena': CLAVE})[0] == 201, 'un miembro')
    m = Nucleo(); m.api('POST', '/api/sesion', {'usuario': 'lucia', 'contrasena': 'otra-clave-123'})

    print('Antes de instalar')
    s, r = n.api('GET', '/api/forgejo')
    ok(s == 200 and r['estado'] == 'no' and r['usuario_sugerido'] == 'admin' and r['destino'] is False, f'sin instalar ({r})')
    ok(m.api('GET', '/api/forgejo')[0] == 403 and m.api('POST', '/api/forgejo/instalar', {'usuario': 'x', 'contrasena': 'y'})[0] == 403, 'un miembro no')
    ok(n.api('GET', '/api/forgejo/cuentas')[0] == 409, 'sin Forgejo no hay cuentas')

    print('Validar')
    base_ok = {'usuario': 'lucas', 'contrasena': CLAVE_FJ, 'mi_contrasena': CLAVE}
    for cambio, st_, que in [({'usuario': 'admin'}, 400, '«admin»'), ({'usuario': 'con espacio'}, 400, 'letras'), ({'contrasena': 'corta'}, 400, '8 caracteres'),
                             ({'correo': 'nada'}, 400, 'correo'), ({'puerto': 80}, 400, 'puerto'), ({'mi_contrasena': 'mala'}, 403, '')]:
        s, r = n.api('POST', '/api/forgejo/instalar', {**base_ok, **cambio})
        ok(s == st_ and que in r.get('error', ''), f'{cambio}: {s} {r.get("error")}')
    ok(not ordenes(), 'y no se ejecutó nada')

    print('Instalar')
    s, r = n.api('POST', '/api/forgejo/instalar', {**base_ok, 'correo': 'lucas@casa.mx'})
    ok(s == 202 and r['estado'] == 'preparando', f'202, en segundo plano ({s} {r})')
    ok(n.api('POST', '/api/forgejo/instalar', base_ok)[0] == 409, 'otra vez mientras se instala: 409')
    r = esperar(n)
    ok(r['estado'] == 'lista' and r['funcionando'] and r['version'] == '15.0.14' and r['admin'] == 'lucas' and r['destino'] is True, f'listo, con la cuenta y como destino ({r})')
    o = ordenes()
    run = next(x for x in o if x[0] == 'run')
    ok(o[0] == ['pull', 'codeberg.org/forgejo/forgejo:15.0.14'] and 'FORGEJO__security__INSTALL_LOCK=true' in run and f'{os.path.join(DATOS, "forgejo")}:/data' in run, 'las órdenes de docker')
    ok(not any(CLAVE_FJ in ' '.join(x) or CLAVE in ' '.join(x) for x in o), 'ninguna contraseña en la línea de órdenes')
    t = os.path.join(DATOS, 'secretos', 'forgejo')
    ok(open(t).read() == TOKEN and oct(os.stat(t).st_mode & 0o777) == '0o600', 'el token de la cuenta de servicio, en secretos (600)')
    tg = os.path.join(DATOS, 'secretos', 'forgejo-git')
    ok(open(tg).read() == TOKEN_GIT and oct(os.stat(tg).st_mode & 0o777) == '0o600', 'y el de git, aparte (600)')
    pedidos = sorted(x[x.index('--scopes') + 1] for x in o if 'generate-access-token' in x)
    ok(pedidos == ['write:admin,write:repository', 'write:repository'], f'tokens con lo mínimo, ninguno con «all» ({pedidos})')
    ok(TOKEN not in json.dumps(n.api('GET', '/api/forgejo')[1]), 'y nunca se devuelve')
    u = FG['usuarios'].get('lucas', {})
    ok(u.get('is_admin') and u.get('email') == 'lucas@casa.mx' and u.get('clave') == CLAVE_FJ, 'la cuenta de Lucas, administradora, con su contraseña (solo en Forgejo)')
    ok(CLAVE_FJ not in open(os.path.join(DATOS, 'nucleo.log')).read() and not any(CLAVE_FJ.encode() in open(os.path.join(dp, f), 'rb').read() for dp, _, fs in os.walk(DATOS) if 'falso' not in dp for f in fs if os.path.getsize(os.path.join(dp, f)) < 5_000_000), 'Crewdeck no guarda la contraseña de Forgejo en ningún archivo')
    l = n.api('GET', '/api/accesos')[1]['accesos']
    ok(any(a['nombre'] == 'Forgejo' and a['tipo'] == 'contenedor' and a['contenedor'] == 'crewdeck-forgejo' and a['compartido'] for a in l), 'Forgejo en Mis apps de toda la casa')

    print('Repositorios')
    s, r = n.api('POST', '/api/repos', {'nombre': 'web'})
    rep = next((x for x in (r if isinstance(r, list) else []) if x['nombre'] == 'web'), {})
    ok(s == 200 and rep.get('url') == f'{BASE}/lucas/web.git' and rep.get('tiene_token'), f'sin dirección: se crea en Forgejo y se conecta ({s} {rep or r})')
    ok(FG['repos'] and FG['repos'][-1] == ('lucas', {'name': 'web', 'private': True, 'auto_init': False, 'description': 'Creado desde Crewdeck'}), 'privado, a nombre de Lucas')
    ok(FG['git'] and set(FG['git']) == {TOKEN_GIT}, 'git clona con el token de git (solo write:repository), no con el de administración')
    guardados = [open(os.path.join(DATOS, 'secretos', f)).read() for f in os.listdir(os.path.join(DATOS, 'secretos')) if f.startswith('repo-')]
    ok(guardados and all(TOKEN_GIT in g and TOKEN not in g for g in guardados), 'el token que se guarda con el repositorio es el de git')
    s, r = n.api('POST', '/api/repos', {'nombre': 'apuntes', 'solo_local': True})
    rep = next((x for x in (r if isinstance(r, list) else []) if x['nombre'] == 'apuntes'), {})
    ok(s == 200 and rep.get('url') is None and len(FG['repos']) == 1, '«solo local» no va a Forgejo')
    shutil.rmtree(os.path.join(DATOS, 'repos', 'web'), ignore_errors=True)
    os.makedirs(os.path.join(REPOS, 'lucas', 'choca.git'))
    s, r = n.api('POST', '/api/repos', {'nombre': 'choca'})
    ok(s == 502 and 'ya hay un repositorio' in r.get('error', ''), f'si ya existe en Forgejo, lo dice ({s} {r})')
    ok(os.path.isdir(os.path.join(REPOS, 'lucas', 'choca.git')) and not any(x[0] == 'DELETE' for x in FG['peticiones']), 'y no borra uno que no creó él')
    # Falla la parte local después de crearlo en Forgejo (aquí: ya hay una carpeta con ese nombre): se borra en Forgejo.
    os.makedirs(os.path.join(DATOS, 'repos', 'huerfano'))
    s, r = n.api('POST', '/api/repos', {'nombre': 'huerfano'})
    ok(s == 502 and 'se deshizo el repositorio en Forgejo' in r.get('error', ''), f'falla lo local: lo dice ({s} {r})')
    ok(('DELETE', '/api/v1/repos/lucas/huerfano') in [(x[0], x[1]) for x in FG['peticiones']] and not os.path.exists(os.path.join(REPOS, 'lucas', 'huerfano.git')), 'y el repositorio de Forgejo no queda huérfano')
    ok(not any(x['nombre'] == 'huerfano' for x in n.api('GET', '/api/repos')[1]), 'ni en la lista de Crewdeck')
    os.rmdir(os.path.join(DATOS, 'repos', 'huerfano'))
    s, r = n.api('POST', '/api/repos', {'nombre': 'huerfano'})
    ok(s == 200 and any(x['nombre'] == 'huerfano' and x.get('url') == f'{BASE}/lucas/huerfano.git' for x in r), f'reintentar con el mismo nombre funciona ({s})')
    ok(n.api('PUT', '/api/forgejo/destino', {'activo': False})[1] == {'destino': False}, 'apagar el destino')
    s, r = n.api('POST', '/api/repos', {'nombre': 'sin-forgejo'})
    ok(s == 200 and next(x for x in r if x['nombre'] == 'sin-forgejo')['url'] is None and len(FG['repos']) == 2, 'sin destino: solo local')

    print('Cuentas')
    for cuerpo, st_, que in [({'usuario': 'lucia', 'contrasena': 'lucia-1234', 'rol': 'jefa', 'mi_contrasena': CLAVE}, 400, 'rol'),
                             ({'usuario': 'lucia', 'contrasena': 'lucia-1234', 'rol': 'usuario', 'mi_contrasena': 'mala'}, 403, ''),
                             ({'usuario': 'lucia', 'contrasena': 'lucia-1234', 'rol': 'usuario', 'mi_contrasena': CLAVE}, 201, ''),
                             ({'usuario': 'Lucia', 'contrasena': 'lucia-1234', 'rol': 'usuario', 'mi_contrasena': CLAVE}, 409, 'Ya hay'),
                             ({'usuario': 'beto', 'contrasena': 'beto-12345', 'rol': 'administrador', 'mi_contrasena': CLAVE}, 201, '')]:
        s, r = n.api('POST', '/api/forgejo/cuentas', cuerpo)
        ok(s == st_ and que in r.get('error', ''), f'{cuerpo["usuario"]} {cuerpo["rol"]}: {s} {r.get("error", "")}')
    s, r = n.api('GET', '/api/forgejo/cuentas')
    ok(r['cuentas'] == [{'usuario': 'lucas', 'correo': 'lucas@casa.mx', 'rol': 'administrador'}, {'usuario': 'lucia', 'correo': 'lucia@crewdeck.local', 'rol': 'usuario'}, {'usuario': 'beto', 'correo': 'beto@crewdeck.local', 'rol': 'administrador'}], f'la lista, sin la cuenta de servicio ({r})')
    b = json.dumps(n.api('GET', '/api/bitacora?tipo=sistema')[1], ensure_ascii=False)
    ok('Forgejo listo' in b and 'creó la cuenta «beto» (administrador)' in b and CLAVE_FJ not in b, 'queda en la bitácora, sin contraseñas')

    print('Quitar y reinstalar')
    ok(n.api('POST', '/api/forgejo/quitar', {'mi_contrasena': 'mala'})[0] == 403, 'quitar pide la contraseña')
    s, r = n.api('POST', '/api/forgejo/quitar', {'mi_contrasena': CLAVE})
    ok(s == 200 and r['datos_borrados'] is False and ['rm', '-f', 'crewdeck-forgejo'] in ordenes(), 'quitado')
    ok(n.api('GET', '/api/forgejo')[1]['estado'] == 'no' and not os.path.exists(t) and not os.path.exists(tg) and os.path.isdir(os.path.join(DATOS, 'forgejo')), 'sin token, pero los datos se quedan')
    ok(not any(a['nombre'] == 'Forgejo' for a in n.api('GET', '/api/accesos')[1]['accesos']), 'y sale de Mis apps')
    s, r = n.api('POST', '/api/forgejo/instalar', base_ok)
    r = esperar(n)
    ok(r['estado'] == 'lista' and r['admin'] == 'lucas', f'reinstalar con los datos de antes: la cuenta de servicio y la de Lucas ya estaban, y sigue ({r})')

    print('Si falla')
    n.api('POST', '/api/forgejo/quitar', {'mi_contrasena': CLAVE, 'borrar_datos': True})
    ok(not os.path.exists(os.path.join(DATOS, 'forgejo')), 'borrar sus datos')
    open(os.path.join(FALSO, 'pull-falla'), 'w').write('1')
    n.api('POST', '/api/forgejo/instalar', base_ok)
    r = esperar(n)
    ok(r['estado'] == 'error' and 'manifest unknown' in (r['error'] or ''), f'si no baja la imagen, lo dice ({r.get("error")})')
    ok(n.api('POST', '/api/repos', {'nombre': 'tras-fallo'})[0] == 200, 'y los repositorios siguen siendo locales')
finally:
    n.parar()
    srv.shutdown()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
