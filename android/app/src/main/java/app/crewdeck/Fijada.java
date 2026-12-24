package app.crewdeck;

import android.content.Context;
import android.content.SharedPreferences;
import android.net.http.SslCertificate;
import android.net.http.SslError;
import android.os.Bundle;
import android.util.Base64;

import java.io.ByteArrayInputStream;
import java.net.URI;
import java.net.URL;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.util.HashSet;
import java.util.Set;

import javax.net.ssl.HostnameVerifier;
import javax.net.ssl.HttpsURLConnection;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLPeerUnverifiedException;
import javax.net.ssl.TrustManager;
import javax.net.ssl.TrustManagerFactory;
import javax.net.ssl.X509TrustManager;

/**
 * HTTPS con el certificado propio de Crewdeck (revisión externa, punto 7). Crewdeck firma su certificado con una llave
 * fija; la app guarda la huella de esa llave por servidor (`sha256//…`, como `curl --pinnedpubkey`) y solo acepta un
 * certificado sin autoridad si su llave es esa. Lo demás de internet se comprueba como siempre.
 *
 * La huella llega en el QR de Mis dispositivos (`&h=`). Si se escribe la dirección a mano, la primera vez se fija la
 * que dé el servidor (como SSH) y se enseña para compararla con la del panel.
 */
final class Fijada {
    private static boolean instalada;

    private Fijada() { }

    private static SharedPreferences prefs(Context c) {
        return c.getApplicationContext().getSharedPreferences("crewdeck-huellas", Context.MODE_PRIVATE);
    }

    /** `https://host:puerto` de una dirección (sin ruta). */
    static String origen(String url) {
        try {
            URI u = new URI(url.trim());
            int p = u.getPort();
            return u.getScheme().toLowerCase() + "://" + u.getHost().toLowerCase() + (p > 0 ? ":" + p : "");
        } catch (Exception e) {
            return "";
        }
    }

    static boolean valida(String h) {
        return h != null && h.matches("sha256//[A-Za-z0-9+/=]{44}");
    }

    static void fijar(Context c, String url, String huella) {
        if (!valida(huella)) return;
        String o = origen(url);
        if (o.startsWith("https://")) prefs(c).edit().putString(o, huella).commit();
    }

    static String huella(Context c, String url) {
        return prefs(c).getString(origen(url), "");
    }

    private static Set<String> todas(Context c) {
        Set<String> v = new HashSet<>();
        for (Object x : prefs(c).getAll().values()) if (x instanceof String && valida((String) x)) v.add((String) x);
        return v;
    }

    static String huellaDe(X509Certificate cert) {
        try {
            byte[] h = MessageDigest.getInstance("SHA-256").digest(cert.getPublicKey().getEncoded());
            return "sha256//" + Base64.encodeToString(h, Base64.NO_WRAP);
        } catch (Exception e) {
            return "";
        }
    }

    /** Una vez por proceso: las conexiones HTTPS aceptan, además de lo normal, los servidores con la huella fijada. */
    static synchronized void instalar(Context c) {
        if (instalada) return;
        final Context app = c.getApplicationContext();
        try {
            TrustManagerFactory f = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
            f.init((KeyStore) null);
            X509TrustManager sistema = null;
            for (TrustManager t : f.getTrustManagers()) if (t instanceof X509TrustManager) sistema = (X509TrustManager) t;
            final X509TrustManager base = sistema;
            X509TrustManager tm = new X509TrustManager() {
                @Override public void checkClientTrusted(X509Certificate[] ch, String t) throws CertificateException { base.checkClientTrusted(ch, t); }
                @Override public X509Certificate[] getAcceptedIssuers() { return base.getAcceptedIssuers(); }
                @Override public void checkServerTrusted(X509Certificate[] ch, String t) throws CertificateException {
                    try {
                        base.checkServerTrusted(ch, t);
                    } catch (CertificateException e) {
                        if (ch == null || ch.length == 0 || !todas(app).contains(huellaDe(ch[0]))) throw e;
                    }
                }
            };
            SSLContext ctx = SSLContext.getInstance("TLS");
            ctx.init(null, new TrustManager[]{tm}, null);
            HttpsURLConnection.setDefaultSSLSocketFactory(ctx.getSocketFactory());
            final HostnameVerifier normal = HttpsURLConnection.getDefaultHostnameVerifier();
            HttpsURLConnection.setDefaultHostnameVerifier((host, sesion) -> {
                if (normal.verify(host, sesion)) return true;
                try {
                    java.security.cert.Certificate[] cs = sesion.getPeerCertificates();
                    return cs.length > 0 && cs[0] instanceof X509Certificate && todas(app).contains(huellaDe((X509Certificate) cs[0]));
                } catch (SSLPeerUnverifiedException e) {
                    return false;
                }
            });
            instalada = true;
        } catch (Exception ignorar) { }
    }

    /** Para el panel (WebView): ¿este error de certificado es el de un Crewdeck con su huella fijada? */
    static boolean aceptable(Context c, SslError e) {
        if (e == null || e.getCertificate() == null) return false;
        X509Certificate x = x509(e.getCertificate());
        if (x == null) return false;
        String fijada = huella(c, e.getUrl());
        return !fijada.isEmpty() && fijada.equals(huellaDe(x));
    }

    private static X509Certificate x509(SslCertificate s) {
        try {
            if (android.os.Build.VERSION.SDK_INT >= 29) return s.getX509Certificate();
            Bundle b = SslCertificate.saveState(s);
            byte[] der = b.getByteArray("x509-certificate");
            if (der == null) return null;
            return (X509Certificate) CertificateFactory.getInstance("X.509").generateCertificate(new ByteArrayInputStream(der));
        } catch (Exception e) {
            return null;
        }
    }

    /**
     * Con la dirección que da la persona: si el servidor tiene HTTPS, devuelve la dirección https y la huella fijada
     * ({dirección, huella}); si no (Crewdeck de antes), la misma dirección y "". `huellaQr`: la del QR, si la hay (manda
     * sobre lo que diga el servidor). Hace red: nunca en el hilo principal.
     */
    static String[] descubrir(Context c, String url, String huellaQr) {
        String u = conPuerto(url.trim().replaceAll("/+$", ""));
        url = u;
        String esperada = valida(huellaQr) ? huellaQr : "";
        try {
            if (u.startsWith("http://")) {
                Red.Respuesta r = Red.pedir("GET", u + "/api/estado", null, null, 8);
                String h = r.json == null ? "" : r.json.optString("huella_tls", "");
                if (!valida(h)) return new String[]{u, ""};
                if (esperada.isEmpty()) esperada = h;
                u = "https://" + u.substring(7);
            }
            if (!u.startsWith("https://")) return new String[]{u, ""};
            String vista = huellaDelServidor(u);
            if (vista.isEmpty()) return new String[]{url, ""};
            if (!esperada.isEmpty() && !esperada.equals(vista)) return null; // alguien en medio: no conectar
            fijar(c, u, vista);
            return new String[]{u, vista};
        } catch (Exception e) {
            return new String[]{url, ""};
        }
    }

    /**
     * Una dirección de casa sin puerto (IP privada, «.local» o un nombre sin punto) lleva el de Crewdeck, 8080: si no,
     * el teléfono buscaría el 443 (o el 80), nadie respondería y solo diría «sin conexión». Con dominio (el túnel de
     * Cloudflare, por ejemplo) se deja como está.
     */
    static String conPuerto(String url) {
        try {
            URI x = new URI(url);
            String h = x.getHost();
            if (h == null || x.getPort() > 0) return url;
            String hl = h.toLowerCase();
            boolean casa = hl.matches("(10|127)\\.\\d+\\.\\d+\\.\\d+|192\\.168\\.\\d+\\.\\d+|172\\.(1[6-9]|2\\d|3[01])\\.\\d+\\.\\d+")
                    || hl.endsWith(".local") || !hl.contains(".") || hl.startsWith("[");
            if (!casa) return url;
            String resto = url.substring(url.indexOf(h) + h.length());
            return url.substring(0, url.indexOf(h) + h.length()) + ":8080" + resto;
        } catch (Exception e) {
            return url;
        }
    }

    /** La huella de la llave que presenta el servidor (sin comprobar nada más). "" si no responde por HTTPS. */
    private static String huellaDelServidor(String u) {
        final String[] vista = {""};
        HttpsURLConnection k = null;
        try {
            X509TrustManager anota = new X509TrustManager() {
                @Override public void checkClientTrusted(X509Certificate[] ch, String t) { }
                @Override public X509Certificate[] getAcceptedIssuers() { return new X509Certificate[0]; }
                @Override public void checkServerTrusted(X509Certificate[] ch, String t) throws CertificateException {
                    if (ch == null || ch.length == 0) throw new CertificateException("sin certificado");
                    vista[0] = huellaDe(ch[0]);
                }
            };
            SSLContext ctx = SSLContext.getInstance("TLS");
            ctx.init(null, new TrustManager[]{anota}, null);
            k = (HttpsURLConnection) new URL(u + "/api/salud").openConnection();
            k.setSSLSocketFactory(ctx.getSocketFactory());
            k.setHostnameVerifier((h, s) -> true);
            k.setConnectTimeout(8000);
            k.setReadTimeout(8000);
            k.getResponseCode();
            return vista[0];
        } catch (Exception e) {
            android.util.Log.w("Crewdeck", "Huella: " + e + (vista[0].isEmpty() ? "" : " (huella vista)"));
            return vista[0];
        } finally {
            if (k != null) k.disconnect();
        }
    }

    /** Las primeras letras de la huella, para que la persona la compare con la del panel. */
    static String corta(String h) {
        return valida(h) ? h.substring(8, 20) : "";
    }
}
