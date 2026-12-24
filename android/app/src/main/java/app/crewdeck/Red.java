package app.crewdeck;

import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;

/** Peticiones HTTP con JSON. El token va en la cabecera Authorization, nunca en la dirección. */
final class Red {
    static final class Respuesta {
        final int codigo;
        final JSONObject json;
        Respuesta(int codigo, JSONObject json) { this.codigo = codigo; this.json = json; }
        boolean bien() { return codigo >= 200 && codigo < 300; }
        String error() { return json != null ? json.optString("error", "Error " + codigo) : (codigo == 0 ? "Sin conexión" : "Error " + codigo); }
    }

    static Respuesta pedir(String metodo, String url, String token, JSONObject cuerpo, int segundos) {
        HttpURLConnection c = null;
        try {
            c = (HttpURLConnection) new URL(url).openConnection();
            c.setRequestMethod(metodo);
            c.setConnectTimeout(8000);
            c.setReadTimeout(segundos * 1000);
            c.setInstanceFollowRedirects(false);
            c.setRequestProperty("Content-Type", "application/json");
            if (token != null && !token.isEmpty()) c.setRequestProperty("Authorization", "Bearer " + token);
            if (cuerpo != null) {
                c.setDoOutput(true);
                try (OutputStream o = c.getOutputStream()) { o.write(cuerpo.toString().getBytes(StandardCharsets.UTF_8)); }
            }
            int codigo = c.getResponseCode();
            InputStream in = codigo < 400 ? c.getInputStream() : c.getErrorStream();
            JSONObject j = null;
            if (in != null) {
                ByteArrayOutputStream b = new ByteArrayOutputStream();
                byte[] buf = new byte[8192];
                int n;
                while ((n = in.read(buf)) > 0 && b.size() < 2_000_000) b.write(buf, 0, n);
                in.close();
                try { j = new JSONObject(b.toString("UTF-8")); } catch (Exception ignorar) { }
            }
            return new Respuesta(codigo, j);
        } catch (Exception e) {
            // Sin datos de la petición (ni ruta ni cuerpo): solo qué falló, para poder diagnosticarlo con adb logcat.
            android.util.Log.w("Crewdeck", "Red: " + e);
            return new Respuesta(0, null);
        } finally {
            if (c != null) c.disconnect();
        }
    }
}
