# API de Cloudflare de mentira para probar el encargo 65 (lo que usa nucleo/src/cloudflare.rs).
#   python3 -I pruebas/cloudflare-falso.py PUERTO REGISTRO.jsonl
# Token bueno: el que empieza por «cfbueno». «cfsinpermiso…» falla con el código 10000. Zona: casa.com.
# «ocupado.casa.com» ya tiene un registro A. Cada llamada se apunta en REGISTRO (método, ruta, cuerpo, si llevaba Bearer).
import json, sys, uuid, base64
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
PUERTO, REG = int(sys.argv[1]), sys.argv[2]
CUENTA, ZONA = 'a' * 32, 'b' * 32
TUNELES, DNS = {}, [{'id': 'c' * 32, 'type': 'A', 'name': 'ocupado.casa.com', 'content': '1.2.3.4', 'proxied': False}]
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def r(self, cod, v):
        b = json.dumps(v).encode(); self.send_response(cod); self.send_header('content-type', 'application/json'); self.send_header('content-length', str(len(b))); self.end_headers(); self.wfile.write(b)
    def ok(self, res): self.r(200, {'success': True, 'errors': [], 'result': res})
    def mal(self, cod, n, m): self.r(cod, {'success': False, 'errors': [{'code': n, 'message': m}], 'result': None})
    def todo(self, metodo):
        n = int(self.headers.get('content-length') or 0); cuerpo = json.loads(self.rfile.read(n) or b'null') if n else None
        tk = (self.headers.get('authorization') or '').removeprefix('Bearer ')
        ruta, _, q = self.path.partition('?'); ruta = ruta.removeprefix('/client/v4')
        with open(REG, 'a') as f: f.write(json.dumps({'m': metodo, 'ruta': ruta, 'q': q, 'cuerpo': cuerpo, 'bearer': tk.startswith('cf')}) + '\n')
        if not tk.startswith('cfbueno'):
            return self.mal(403, 10000, 'Authentication error') if tk.startswith('cfsinpermiso') and ruta != '/user/tokens/verify' else (self.ok({'status': 'active'}) if tk.startswith('cfsinpermiso') else self.mal(400, 1000, 'Invalid API Token'))
        p = ruta.strip('/').split('/')
        if ruta == '/user/tokens/verify': return self.ok({'status': 'active'})
        if ruta == '/zones':
            nombre = dict(x.split('=', 1) for x in q.split('&') if '=' in x).get('name')
            return self.ok([{'id': ZONA, 'name': 'casa.com', 'account': {'id': CUENTA}}] if nombre == 'casa.com' else [])
        if p[:3] == ['accounts', CUENTA, 'cfd_tunnel']:
            if len(p) == 3 and metodo == 'POST':
                t = str(uuid.uuid4()); TUNELES[t] = {'id': t, 'name': cuerpo['name'], 'deleted_at': None}; return self.ok(TUNELES[t])
            t = TUNELES.get(p[3]) if len(p) > 3 else None
            if not t: return self.mal(404, 1003, 'Tunnel not found')
            if len(p) == 4: return self.ok(t)
            if p[4] == 'configurations' and metodo == 'PUT': t['config'] = cuerpo['config']; return self.ok(t)
            if p[4] == 'token':
                return self.ok(base64.b64encode(json.dumps({'a': CUENTA, 't': t['id'], 's': base64.b64encode(b'secreto-de-prueba-32-bytes-largo').decode()}).encode()).decode())
        if p[:3] == ['zones', ZONA, 'dns_records']:
            if len(p) == 3 and metodo == 'GET':
                nombre = dict(x.split('=', 1) for x in q.split('&') if '=' in x).get('name')
                return self.ok([d for d in DNS if d['name'] == nombre])
            if len(p) == 3 and metodo == 'POST': d = {**cuerpo, 'id': uuid.uuid4().hex}; DNS.append(d); return self.ok(d)
            if len(p) == 4 and metodo == 'PUT':
                for d in DNS:
                    if d['id'] == p[3]: d.update(cuerpo); return self.ok(d)
        return self.mal(404, 7003, 'No route for that URI')
    def do_GET(self): self.todo('GET')
    def do_POST(self): self.todo('POST')
    def do_PUT(self): self.todo('PUT')
ThreadingHTTPServer(('127.0.0.1', PUERTO), H).serve_forever()
