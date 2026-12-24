package app.crewdeck.monitor;

import android.content.Context;
import android.content.SharedPreferences;
import android.util.Base64;

import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URI;
import java.net.URL;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.Provider;
import java.security.cert.CertificateException;
import java.security.cert.X509Certificate;
import java.util.List;
import java.util.Map;

import javax.net.ssl.HostnameVerifier;
import javax.net.ssl.HttpsURLConnection;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLSession;
import javax.net.ssl.SSLSocketFactory;
import javax.net.ssl.TrustManager;
import javax.net.ssl.TrustManagerFactory;
import javax.net.ssl.X509TrustManager;

/**
 * Conexión con Crewdeck.
 *
 * - TLS con Conscrypt dentro de la app: Android 4.4 no trae los cifrados TLS 1.2 con AES-GCM que exige el servidor.
 * - Huella fijada (como la app de Crewdeck, `Fijada.java`): Crewdeck usa un certificado propio; se acepta si su llave
 *   coincide con la huella `sha256//…` guardada al vincular (la primera vez, la que da `/api/estado`, como SSH).
 * - Vinculación como cualquier equipo («agente de equipo»): código de Crewdeck → token. Con el token se pide una
 *   entrada de monitor de un solo uso y se canjea por la cookie `crewdeck_monitor`, que solo sirve para leer.
 */
final class Red {
    static final class Respuesta {
        final int codigo; final JSONObject json; final String cookie;
        Respuesta(int codigo, JSONObject json, String cookie) { this.codigo = codigo; this.json = json == null ? new JSONObject() : json; this.cookie = cookie; }
        boolean bien() { return codigo >= 200 && codigo < 300; }
        String error() {
            if (codigo == 0) return json.optString("error", "Sin conexión con Crewdeck");
            String e = json.optString("error", "");
            return e.length() > 0 ? e : "Error " + codigo;
        }
    }

    private final SharedPreferences prefs;
    private static SSLSocketFactory fabrica;
    private static Provider conscrypt;

    Red(Context c) { prefs = c.getApplicationContext().getSharedPreferences("monitor", Context.MODE_PRIVATE); }

    SharedPreferences prefs() { return prefs; }
    String servidor() { return prefs.getString("servidor", ""); }
    String huella() { return prefs.getString("huella", ""); }
    String token() { return prefs.getString("token", ""); }
    String nombre() { return prefs.getString("nombre", ""); }
    long equipo() { return prefs.getLong("equipo", -1); }
    boolean vinculada() { return token().length() == 64 && servidor().length() > 0; }
    void olvidar() { prefs.edit().remove("token").remove("cookie").remove("equipo").remove("nombre").apply(); }

    /** Conexión GET al servidor con el token de esta tablet (para bajar un archivo grande, como el APK). */
    HttpURLConnection abrir(String url, int segundos) throws Exception {
        HttpURLConnection c = (HttpURLConnection) new URL(url).openConnection();
        if (c instanceof HttpsURLConnection) {
            ((HttpsURLConnection) c).setSSLSocketFactory(fabrica());
            ((HttpsURLConnection) c).setHostnameVerifier(verificador);
        }
        c.setInstanceFollowRedirects(false);
        c.setConnectTimeout(8000);
        c.setReadTimeout(segundos * 1000);
        c.setRequestProperty("Authorization", "Bearer " + token());
        return c;
    }

    // ---------------- TLS ----------------
    static String huellaDe(X509Certificate cert) {
        try {
            byte[] h = MessageDigest.getInstance("SHA-256").digest(cert.getPublicKey().getEncoded());
            return "sha256//" + Base64.encodeToString(h, Base64.NO_WRAP);
        } catch (Exception e) { return ""; }
    }
    static boolean valida(String h) { return h != null && h.matches("sha256//[A-Za-z0-9+/=]{44}"); }

    private synchronized SSLSocketFactory fabrica() throws Exception {
        if (fabrica != null) return fabrica;
        if (conscrypt == null) conscrypt = org.conscrypt.Conscrypt.newProvider();
        TrustManagerFactory f = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
        f.init((KeyStore) null);
        X509TrustManager s = null;
        for (TrustManager t : f.getTrustManagers()) if (t instanceof X509TrustManager) s = (X509TrustManager) t;
        final X509TrustManager sistema = s;
        X509TrustManager tm = new X509TrustManager() {
            @Override public void checkClientTrusted(X509Certificate[] ch, String t) throws CertificateException { throw new CertificateException("no"); }
            @Override public X509Certificate[] getAcceptedIssuers() { return new X509Certificate[0]; }
            @Override public void checkServerTrusted(X509Certificate[] ch, String t) throws CertificateException {
                if (ch != null && ch.length > 0 && valida(huella()) && huella().equals(huellaDe(ch[0]))) return;
                if (sistema == null) throw new CertificateException("Certificado sin huella fijada");
                sistema.checkServerTrusted(ch, t);
            }
        };
        SSLContext ctx = SSLContext.getInstance("TLS", conscrypt);
        ctx.init(null, new TrustManager[] { tm }, null);
        fabrica = ctx.getSocketFactory();
        return fabrica;
    }

    private final HostnameVerifier verificador = new HostnameVerifier() {
        @Override public boolean verify(String host, SSLSession sesion) {
            try {
                java.security.cert.Certificate[] cs = sesion.getPeerCertificates();
                if (cs.length > 0 && cs[0] instanceof X509Certificate && valida(huella()) && huella().equals(huellaDe((X509Certificate) cs[0]))) return true;
            } catch (Exception ignorada) { }
            return HttpsURLConnection.getDefaultHostnameVerifier().verify(host, sesion);
        }
    };

    // ---------------- Peticiones ----------------
    private static String leer(InputStream in) throws Exception {
        if (in == null) return "";
        ByteArrayOutputStream b = new ByteArrayOutputStream(); byte[] buf = new byte[8192]; int n;
        while ((n = in.read(buf)) > 0) b.write(buf, 0, n);
        in.close(); return b.toString("UTF-8");
    }

    /** Petición síncrona (fuera del hilo de la interfaz). `auth`: "token", "cookie" o null. */
    Respuesta pedir(String metodo, String url, JSONObject cuerpo, String auth, int segundos) {
        HttpURLConnection c = null;
        try {
            c = (HttpURLConnection) new URL(url).openConnection();
            if (c instanceof HttpsURLConnection) {
                ((HttpsURLConnection) c).setSSLSocketFactory(fabrica());
                ((HttpsURLConnection) c).setHostnameVerifier(verificador);
            }
            c.setInstanceFollowRedirects(false);
            c.setRequestMethod(metodo);
            c.setConnectTimeout(8000);
            c.setReadTimeout(segundos * 1000);
            c.setRequestProperty("Accept", "application/json");
            if ("token".equals(auth)) c.setRequestProperty("Authorization", "Bearer " + token());
            if ("cookie".equals(auth)) c.setRequestProperty("Cookie", prefs.getString("cookie", ""));
            if (cuerpo != null) {
                c.setDoOutput(true);
                c.setRequestProperty("Content-Type", "application/json");
                OutputStream o = c.getOutputStream(); o.write(cuerpo.toString().getBytes("UTF-8")); o.close();
            }
            int st = c.getResponseCode();
            String txt = leer(st >= 400 ? c.getErrorStream() : c.getInputStream());
            JSONObject j; try { j = new JSONObject(txt.length() > 0 ? txt : "{}"); } catch (Exception e) { j = new JSONObject(); }
            return new Respuesta(st, j, cookieDe(c.getHeaderFields()));
        } catch (Exception e) {
            JSONObject j = new JSONObject();
            try { j.put("error", explicar(e)); } catch (Exception ignorada) { }
            return new Respuesta(0, j, null);
        } finally {
            if (c != null) try { c.disconnect(); } catch (Exception ignorada) { }
        }
    }

    private static String explicar(Exception e) {
        String m = e.getMessage() == null ? e.getClass().getSimpleName() : e.getMessage();
        if (e instanceof java.net.ConnectException || e instanceof java.net.SocketTimeoutException) return "El servidor no responde";
        if (e instanceof java.net.UnknownHostException) return "No se encuentra el servidor";
        if (e instanceof javax.net.ssl.SSLException || e instanceof CertificateException) return "Conexión segura rechazada: " + m;
        return m;
    }

    private static String cookieDe(Map<String, List<String>> cab) {
        if (cab == null) return null;
        for (Map.Entry<String, List<String>> e : cab.entrySet()) {
            if (e.getKey() == null || !e.getKey().equalsIgnoreCase("Set-Cookie")) continue;
            for (String v : e.getValue()) { String par = v.split(";")[0].trim(); if (par.startsWith("crewdeck_monitor=")) return par; }
        }
        return null;
    }

    Respuesta get(String ruta) { return pedir("GET", servidor() + ruta, null, "cookie", 20); }

    // ---------------- Vincular ----------------
    /** `http://host:puerto` o `https://…` (sin ruta). Sin puerto, el de Crewdeck (8080). */
    static String normalizar(String d) {
        d = d.trim();
        while (d.endsWith("/")) d = d.substring(0, d.length() - 1);
        if (!d.startsWith("http://") && !d.startsWith("https://")) d = "http://" + d;
        try {
            URI u = new URI(d);
            if (u.getHost() == null) return "";
            int p = u.getPort();
            return u.getScheme() + "://" + u.getHost() + ":" + (p > 0 ? p : 8080);
        } catch (Exception e) { return ""; }
    }

    /**
     * Busca la huella del servidor y lo vincula con el código de Crewdeck (Equipos → Agregar → con código).
     * Devuelve null si va bien o el texto del error. Hace red.
     */
    String vincular(String direccion, String codigo, String nombre, String version) {
        String base = normalizar(direccion);
        if (base.length() == 0) return "Escribe la dirección de Crewdeck (por ejemplo 192.168.0.108:8080)";
        String hostPuerto = base.substring(base.indexOf("://") + 3);
        String huella = "";
        // La huella la da /api/estado por http (como el QR de Crewdeck); luego todo va por https con esa huella.
        Respuesta e = pedir("GET", "http://" + hostPuerto + "/api/estado", null, null, 8);
        if (e.bien()) huella = e.json.optString("huella_tls", "");
        String https = "https://" + hostPuerto;
        prefs.edit().putString("servidor", https).putString("huella", valida(huella) ? huella : "").remove("cookie").remove("token").apply();
        JSONObject b = new JSONObject();
        try { b.put("codigo", codigo.trim().toUpperCase()).put("nombre", nombre).put("version", version); } catch (Exception ignorada) { }
        Respuesta r = pedir("POST", https + "/api/equipo-agente/vincular", b, null, 30);
        if (!r.bien() || r.json.optString("token").length() != 64) return "No se pudo vincular: " + r.error();
        String h2 = r.json.optString("huella", "");
        SharedPreferences.Editor ed = prefs.edit().putString("token", r.json.optString("token")).putLong("equipo", r.json.optLong("id", -1))
                .putString("nombre", r.json.optString("nombre", nombre));
        if (valida(h2)) ed.putString("huella", h2);
        ed.apply();
        return null;
    }

    /**
     * Abre (o renueva) la sesión de monitor: entrada de un solo uso con el token → cookie.
     * Devuelve null si va bien; si no, la respuesta del fallo (403 = monitor sin activar; 401 = equipo quitado).
     */
    Respuesta abrirSesion() {
        Respuesta r = pedir("POST", servidor() + "/api/equipo-agente/monitor", new JSONObject(), "token", 20);
        if (!r.bien()) return r;
        Respuesta s = pedir("GET", servidor() + "/api/monitor/entrar?c=" + r.json.optString("entrada"), null, null, 20);
        if (s.cookie == null) return s.codigo == 303 ? new Respuesta(500, null, null) : s;
        prefs.edit().putString("cookie", s.cookie).apply();
        return null;
    }

    /** La medida de la tablet (como el agente de Crewdeck). Devuelve el código HTTP. */
    int enviarMuestra(String salida, String version) {
        JSONObject b = new JSONObject();
        try { b.put("salida", salida).put("docker", JSONObject.NULL).put("version", version).put("vigilante_v", ""); } catch (Exception ignorada) { }
        return pedir("POST", servidor() + "/api/equipo-agente/muestra", b, "token", 30).codigo;
    }

    /** Al desvincular desde la tablet: que Crewdeck la quite. */
    void baja() { pedir("POST", servidor() + "/api/equipo-agente/baja", new JSONObject(), "token", 15); }
}
