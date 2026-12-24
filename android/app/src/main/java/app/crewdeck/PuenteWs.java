package app.crewdeck;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.net.SocketAddress;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.Base64;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;

/**
 * Encargo 68c: el lado del teléfono del puente de 68b. WireGuard (wireguard-go) manda sus paquetes a
 * `127.0.0.1:<puerto()>` por UDP; aquí cada paquete va como mensaje binario por el WebSocket `/api/vpn/ws` del núcleo,
 * y lo que vuelve se entrega a WireGuard. Sin dependencias: un cliente WebSocket mínimo (RFC 6455) sobre TLS.
 * La app está fuera del túnel (excludeApplication), así que esta conexión nunca entra en la propia VPN.
 */
final class PuenteWs {
    interface AlCambiar { void estado(String que, String detalle); }

    private static final int MAX = 2048;
    private final String[] urls;
    private final String token;
    private final AlCambiar aviso;
    private final DatagramSocket local;
    private volatile boolean vivo = true;
    private volatile Socket ws;
    private volatile SocketAddress wireguard;

    /** `urls`: por orden de preferencia (el dominio del túnel y la dirección de casa); si una falla, prueba la siguiente. */
    PuenteWs(String[] urls, String token, AlCambiar aviso) throws IOException {
        this.urls = urls;
        this.token = token;
        this.aviso = aviso;
        local = new DatagramSocket(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), 0));
        new Thread(this::bucle, "crewdeck-vpn-ws").start();
        new Thread(this::deWireguard, "crewdeck-vpn-udp").start();
    }

    int puerto() { return local.getLocalPort(); }

    void parar() {
        vivo = false;
        local.close();
        cerrar(ws);
    }

    private static void cerrar(Socket s) {
        if (s != null) try { s.close(); } catch (IOException ignorar) { }
    }

    /** Conecta y reconecta (1, 2, 4… hasta 30 s). 401/403 paran: el teléfono ya no tiene permiso. */
    private void bucle() {
        int espera = 1;
        int i = 0;
        while (vivo) {
            String url = urls[i];
            try {
                Socket s = abrir(url);
                ws = s;
                espera = 1;
                aviso.estado("conectado", url);
                leer(s);
            } catch (Rechazo r) {
                aviso.estado("sin-permiso", r.getMessage());
                vivo = false;
                break;
            } catch (Exception e) {
                if (!vivo) break;
                aviso.estado("reconectando", e.getMessage() == null ? "" : e.getMessage());
            }
            cerrar(ws);
            ws = null;
            // Primero se prueban todas las direcciones; la espera solo crece tras una vuelta entera sin éxito.
            i = (i + 1) % urls.length;
            if (i != 0) continue;
            try { Thread.sleep(espera * 1000L); } catch (InterruptedException e) { break; }
            espera = Math.min(espera * 2, 30);
        }
    }

    static final class Rechazo extends IOException { Rechazo(String m) { super(m); } }

    private Socket abrir(String url) throws IOException {
        URI u = URI.create(url);
        boolean tls = "wss".equals(u.getScheme()) || "https".equals(u.getScheme());
        int p = u.getPort() > 0 ? u.getPort() : (tls ? 443 : 80);
        Socket s;
        if (tls) {
            SSLSocket t = (SSLSocket) SSLSocketFactory.getDefault().createSocket();
            t.connect(new InetSocketAddress(u.getHost(), p), 10_000);
            javax.net.ssl.SSLParameters sp = t.getSSLParameters();
            sp.setEndpointIdentificationAlgorithm("HTTPS"); // comprueba el nombre del certificado
            sp.setServerNames(java.util.Collections.singletonList(new javax.net.ssl.SNIHostName(u.getHost()))); // SNI: el túnel de Cloudflare lo exige (el socket se creó sin nombre)
            t.setSSLParameters(sp);
            t.startHandshake();
            s = t;
        } else {
            s = new Socket();
            s.connect(new InetSocketAddress(u.getHost(), p), 10_000);
        }
        s.setTcpNoDelay(true);
        s.setSoTimeout(200_000); // el núcleo cierra a los 180 s sin tráfico; WireGuard manda algo cada 25 s
        byte[] k = new byte[16];
        new SecureRandom().nextBytes(k);
        String clave = Base64.getEncoder().encodeToString(k);
        String ruta = (u.getRawPath() == null || u.getRawPath().isEmpty()) ? "/" : u.getRawPath();
        String host = u.getHost() + (u.getPort() > 0 ? ":" + u.getPort() : "");
        String pedido = "GET " + ruta + " HTTP/1.1\r\nHost: " + host + "\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                + "Sec-WebSocket-Key: " + clave + "\r\nSec-WebSocket-Version: 13\r\nAuthorization: Bearer " + token + "\r\n\r\n";
        OutputStream o = s.getOutputStream();
        o.write(pedido.getBytes(StandardCharsets.US_ASCII));
        o.flush();
        InputStream in = s.getInputStream();
        StringBuilder cab = new StringBuilder();
        while (!cab.toString().endsWith("\r\n\r\n")) {
            int c = in.read();
            if (c < 0 || cab.length() > 8192) throw new IOException("respuesta cortada");
            cab.append((char) c);
        }
        String primera = cab.substring(0, Math.max(0, cab.indexOf("\r\n")));
        String[] partes = primera.split(" ");
        int codigo = partes.length > 1 ? Integer.parseInt(partes[1]) : 0;
        if (codigo == 401 || codigo == 403) { cerrar(s); throw new Rechazo(codigo == 401 ? "El teléfono ya no está conectado a Crewdeck" : "Este teléfono no tiene permiso para la VPN"); }
        if (codigo != 101) { cerrar(s); throw new IOException(codigo == 503 ? "La VPN de Crewdeck está apagada" : "El servidor respondió " + codigo); }
        String esperado = aceptar(clave);
        if (!cab.toString().toLowerCase(java.util.Locale.ROOT).contains("sec-websocket-accept: " + esperado.toLowerCase(java.util.Locale.ROOT))) {
            cerrar(s);
            throw new IOException("Respuesta de WebSocket no válida");
        }
        return s;
    }

    static String aceptar(String clave) {
        try {
            java.security.MessageDigest sha = java.security.MessageDigest.getInstance("SHA-1");
            return Base64.getEncoder().encodeToString(sha.digest((clave + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").getBytes(StandardCharsets.US_ASCII)));
        } catch (Exception e) { return ""; }
    }

    /** Lo que llega del núcleo va a WireGuard. */
    private void leer(Socket s) throws IOException {
        InputStream in = s.getInputStream();
        byte[] cab = new byte[2];
        while (vivo) {
            leerTodo(in, cab, 2);
            int op = cab[0] & 0x0f;
            long n = cab[1] & 0x7f;
            if (n == 126) { byte[] b = new byte[2]; leerTodo(in, b, 2); n = ((b[0] & 0xff) << 8) | (b[1] & 0xff); }
            else if (n == 127) { byte[] b = new byte[8]; leerTodo(in, b, 8); n = 0; for (byte x : b) n = (n << 8) | (x & 0xff); }
            if (n > 65536) throw new IOException("mensaje demasiado grande");
            byte[] datos = new byte[(int) n];
            leerTodo(in, datos, (int) n);
            if (op == 8) throw new IOException("el servidor cerró la conexión");
            if (op == 9) { mandar(s, 10, datos, datos.length); continue; } // ping → pong
            SocketAddress wg = wireguard;
            if (op == 2 && wg != null && n > 0) local.send(new DatagramPacket(datos, datos.length, wg));
        }
    }

    private static void leerTodo(InputStream in, byte[] b, int n) throws IOException {
        int k = 0;
        while (k < n) {
            int r = in.read(b, k, n - k);
            if (r < 0) throw new IOException("conexión cerrada");
            k += r;
        }
    }

    /** Lo que manda WireGuard va al núcleo (si el WebSocket está abierto; si no, se pierde y WireGuard reintenta). */
    private void deWireguard() {
        byte[] buf = new byte[MAX];
        while (vivo) {
            DatagramPacket p = new DatagramPacket(buf, buf.length);
            try { local.receive(p); } catch (IOException e) { if (!vivo) return; continue; }
            wireguard = p.getSocketAddress();
            Socket s = ws;
            if (s == null) continue;
            try { mandar(s, 2, p.getData(), p.getLength()); } catch (IOException e) { cerrar(s); }
        }
    }

    private static final SecureRandom AZAR = new SecureRandom();

    /** Un mensaje del cliente: siempre con máscara (RFC 6455 §5.3). */
    private static void mandar(Socket s, int op, byte[] datos, int n) throws IOException {
        byte[] m = new byte[4];
        AZAR.nextBytes(m);
        int cab = n < 126 ? 2 : 4;
        byte[] f = new byte[cab + 4 + n];
        f[0] = (byte) (0x80 | op);
        if (n < 126) f[1] = (byte) (0x80 | n);
        else { f[1] = (byte) (0x80 | 126); f[2] = (byte) (n >> 8); f[3] = (byte) n; }
        System.arraycopy(m, 0, f, cab, 4);
        for (int i = 0; i < n; i++) f[cab + 4 + i] = (byte) (datos[i] ^ m[i & 3]);
        synchronized (s) {
            OutputStream o = s.getOutputStream();
            o.write(f);
            o.flush();
        }
    }
}
