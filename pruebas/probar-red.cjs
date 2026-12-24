// Prueba del bloqueo de la red de casa en la caja de pruebas (nucleo/src/probar.js), sin Playwright ni Docker.
// Uso: node pruebas/probar-red.cjs
// 1) La función que decide (privada / casaDe / decidir) con casos fijos.
// 2) El proxy de verdad en 127.0.0.1 contra un servidor web local: bloquea 127.0.0.1 y localhost salvo que sean la
//    dirección pedida, por HTTP y por CONNECT, y deja pasar la dirección pedida solo en su puerto.
'use strict';
const assert = require('assert');
const http = require('http');
const net = require('net');
const path = require('path');
const p = require(path.join(__dirname, '..', 'nucleo', 'src', 'probar.js'));

let fallos = 0;
async function caso(nombre, f) {
  try { await f(); console.log('bien  ' + nombre); } catch (e) { fallos++; console.log('MAL   ' + nombre + ': ' + (e && e.message)); }
}

(async () => {
  await caso('rangos de casa', () => {
    for (const ip of ['10.1.2.3', '172.16.0.1', '172.17.0.1', '172.31.255.255', '192.168.0.33', '127.0.0.1', '127.9.9.9', '169.254.169.254',
      '100.64.0.1', '100.127.255.255', '0.0.0.0', '224.0.0.251', '255.255.255.255', '::1', '::', 'fc00::1', 'fd12:3456::1', 'fe80::1',
      'ff02::fb', '::ffff:192.168.0.1', '::ffff:7f00:1', '64:ff9b::a00:1', '::c0a8:1', 'localhost', '', 'no es ip']) {
      assert.strictEqual(p.privada(ip), true, ip);
    }
    for (const ip of ['8.8.8.8', '1.1.1.1', '172.32.0.1', '172.15.255.255', '100.128.0.1', '192.169.0.1', '11.0.0.1', '2606:4700::1111',
      '::ffff:8.8.8.8', '2001:4860:4860::8888']) {
      assert.strictEqual(p.privada(ip), false, ip);
    }
  });

  await caso('excepción solo para una dirección pedida de casa', () => {
    assert.deepStrictEqual(p.casaDe('http://192.168.0.20:8080/x', ['192.168.0.20']), { host: '192.168.0.20', puertos: [8080], ips: ['192.168.0.20'] });
    assert.deepStrictEqual(p.casaDe('https://nas.casa/', ['10.0.0.5']).puertos, [80, 443]);
    assert.deepStrictEqual(p.casaDe('http://[::1]:3000/', ['::1']).host, '::1');
    assert.strictEqual(p.casaDe('https://ejemplo.com/', ['93.184.216.34']), null, 'web de fuera: sin excepción');
    assert.strictEqual(p.casaDe('https://mixto.com/', ['93.184.216.34', '192.168.0.1']), null, 'mitad y mitad: sin excepción');
    assert.strictEqual(p.casaDe('http://nadie.invalid/', []), null);
    assert.strictEqual(p.casaDe('about:blank', []), null);
  });

  await caso('decidir cada conexión', () => {
    const casa = p.casaDe('http://miweb.casa:8080/', ['192.168.0.20']);
    // La dirección pedida: siempre a las IPs del principio, aunque el DNS ahora diga otra cosa.
    assert.deepStrictEqual(p.decidir('MiWeb.Casa.', 8080, ['10.9.9.9'], casa), { ips: ['192.168.0.20'] });
    // Mismo host, otro puerto: no (ni SSH ni el router del mismo equipo).
    assert.strictEqual(p.decidir('miweb.casa', 22, ['192.168.0.20'], casa).motivo, 'red de casa');
    // Otro equipo de casa, Docker, el propio equipo: no.
    for (const [h, d] of [['192.168.0.1', ['192.168.0.1']], ['172.17.0.1', ['172.17.0.1']], ['localhost', ['127.0.0.1', '::1']], ['router.casa', ['192.168.0.1']]]) {
      assert.strictEqual(p.decidir(h, 80, d, casa).motivo, 'red de casa', h);
    }
    // Fuera: sí, y solo a las IPs públicas (un nombre que responde también con una de casa no lleva a ella).
    assert.deepStrictEqual(p.decidir('cdn.ejemplo.com', 443, ['104.16.1.1', '192.168.0.1'], casa), { ips: ['104.16.1.1'] });
    // Rebinding contra una web de fuera: al empezar era pública (sin excepción) y ahora responde con una de casa.
    const fuera = p.casaDe('https://malo.ejemplo/', ['93.184.216.34']);
    assert.strictEqual(p.decidir('malo.ejemplo', 443, ['192.168.0.1'], fuera).motivo, 'red de casa');
    assert.strictEqual(p.decidir('nadie.invalid', 80, [], null).motivo, 'no se encontró el nombre');
    assert.strictEqual(p.decidir('x.com', 0, ['8.8.8.8'], null).motivo, 'puerto no válido');
    // Pareja 80/443 de una web de casa pedida en 80 (la redirección a https).
    const nas = p.casaDe('http://nas.casa/', ['10.0.0.5']);
    assert.deepStrictEqual(p.decidir('nas.casa', 443, [], nas), { ips: ['10.0.0.5'] });
  });

  // El proxy de verdad, contra un servidor web en 127.0.0.1.
  const web = http.createServer((req, res) => res.end('hola ' + req.url));
  await new Promise((ok) => web.listen(0, '127.0.0.1', ok));
  const pw = web.address().port;
  const pedirHttp = (proxyPuerto, url) => new Promise((ok, mal) => {
    const r = http.request({ host: '127.0.0.1', port: proxyPuerto, path: url, headers: { host: new URL(url).host } }, (res) => {
      let b = ''; res.on('data', (c) => { b += c; }); res.on('end', () => ok([res.statusCode, b]));
    });
    r.on('error', mal); r.end();
  });
  const pedirConnect = (proxyPuerto, destino) => new Promise((ok, mal) => {
    const s = net.connect(proxyPuerto, '127.0.0.1', () => s.write('CONNECT ' + destino + ' HTTP/1.1\r\nHost: ' + destino + '\r\n\r\n'));
    let b = '';
    s.on('data', (c) => {
      b += c;
      if (b.includes('\r\n\r\n') && !b.includes('hola')) {
        if (!b.startsWith('HTTP/1.1 200')) { s.destroy(); ok(b.split('\r\n')[0]); return; }
        s.write('GET /tunel HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n');
      }
    });
    s.on('end', () => ok(b.split('\r\n')[0] + (b.includes('hola /tunel') ? ' +tunel' : '')));
    s.on('error', mal);
  });

  await caso('proxy sin excepción: 127.0.0.1 y localhost bloqueados', async () => {
    const bloq = [];
    const srv = await p.proxy(null, bloq);
    const pp = srv.address().port;
    const [c1] = await pedirHttp(pp, 'http://127.0.0.1:' + pw + '/a');
    assert.strictEqual(c1, 403);
    const [c2] = await pedirHttp(pp, 'http://localhost:' + pw + '/a');
    assert.strictEqual(c2, 403);
    assert.strictEqual(await pedirConnect(pp, '127.0.0.1:' + pw), 'HTTP/1.1 403 Forbidden');
    assert.strictEqual(await pedirConnect(pp, '[::1]:' + pw), 'HTTP/1.1 403 Forbidden');
    assert.strictEqual(await pedirConnect(pp, '172.17.0.1:80'), 'HTTP/1.1 403 Forbidden');
    assert.ok(bloq.length === 5 && bloq.every((x) => x.startsWith('bloqueada (red de casa): ')), JSON.stringify(bloq));
    srv.close();
  });

  await caso('proxy con la dirección pedida de casa: solo ese host y puerto', async () => {
    const bloq = [];
    const srv = await p.proxy(p.casaDe('http://localhost:' + pw + '/', await p.resolver('localhost')), bloq);
    const pp = srv.address().port;
    const [c, b] = await pedirHttp(pp, 'http://localhost:' + pw + '/pagina');
    assert.deepStrictEqual([c, b], [200, 'hola /pagina']);
    assert.strictEqual(await pedirConnect(pp, 'localhost:' + pw), 'HTTP/1.1 200 Connection Established +tunel');
    // El mismo servidor por otro nombre (127.0.0.1) u otro puerto del mismo nombre: no.
    assert.strictEqual((await pedirHttp(pp, 'http://127.0.0.1:' + pw + '/'))[0], 403);
    assert.strictEqual(await pedirConnect(pp, 'localhost:' + (pw === 65535 ? 1 : pw + 1)), 'HTTP/1.1 403 Forbidden');
    assert.strictEqual(bloq.length, 2);
    srv.close();
  });

  web.close();
  console.log(fallos ? 'FALLOS: ' + fallos : 'TODO BIEN');
  process.exit(fallos ? 1 : 0);
})();
