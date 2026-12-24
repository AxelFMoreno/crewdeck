package app.crewdeck;

import android.app.Activity;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.OpenableColumns;
import android.widget.Toast;

import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLEncoder;
import java.util.ArrayList;
import java.util.List;

/**
 * Encargo 57a: «Compartir → Crewdeck» desde cualquier app. Sube lo compartido a «Recibidos del teléfono/» de la
 * carpeta personal, con el token del teléfono. No tiene pantalla: avisa con un mensaje corto y se cierra.
 */
public class Compartir extends Activity {
    private final Handler h = new Handler(Looper.getMainLooper());

    @Override
    protected void onCreate(Bundle b) {
        Idioma.iniciar(this);
        super.onCreate(b);
        if (!Fotos.conectado(this)) {
            Toast.makeText(this, Idioma.t("Primero conecta este teléfono: en Crewdeck, Ajustes → Mis dispositivos."), Toast.LENGTH_LONG).show();
            startActivity(new Intent(this, Principal.class));
            finish();
            return;
        }
        List<Uri> uris = new ArrayList<>();
        Intent i = getIntent();
        if (Intent.ACTION_SEND.equals(i.getAction())) {
            Uri u = i.getParcelableExtra(Intent.EXTRA_STREAM);
            if (u != null) uris.add(u);
        } else if (Intent.ACTION_SEND_MULTIPLE.equals(i.getAction())) {
            ArrayList<Uri> l = i.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
            if (l != null) uris.addAll(l);
        }
        if (uris.isEmpty()) { Toast.makeText(this, Idioma.t("No hay nada que mandar."), Toast.LENGTH_SHORT).show(); finish(); return; }
        Toast.makeText(this, Idioma.t(uris.size() == 1 ? "Mandando a Crewdeck…" : "Mandando " + uris.size() + " archivos a Crewdeck…"), Toast.LENGTH_SHORT).show();
        String s = Fotos.servidor(this), t = Fotos.token(this);
        new Thread(() -> {
            int bien = 0;
            String error = null;
            for (Uri u : uris) {
                String r = subir(s, t, u);
                if (r == null) bien++; else error = r;
            }
            int b2 = bien;
            String e2 = error;
            h.post(() -> {
                Toast.makeText(this, Idioma.t(e2 == null ? (b2 == 1 ? "Listo: está en «Recibidos del teléfono»." : "Listo: " + b2 + " archivos en «Recibidos del teléfono».") : "No se pudo mandar todo: " + e2), Toast.LENGTH_LONG).show();
                finish();
            });
        }).start();
    }

    private String nombreDe(Uri u) {
        try (Cursor k = getContentResolver().query(u, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (k != null && k.moveToFirst() && k.getString(0) != null) return k.getString(0);
        } catch (Exception ignorar) { }
        String x = u.getLastPathSegment();
        return x != null ? x : "archivo";
    }

    private String subir(String s, String t, Uri u) {
        HttpURLConnection k = null;
        try (InputStream in = getContentResolver().openInputStream(u)) {
            if (in == null) return "no se pudo abrir el archivo";
            k = (HttpURLConnection) new URL(s + "/api/fotos/compartir?nombre=" + URLEncoder.encode(nombreDe(u), "UTF-8")).openConnection();
            k.setRequestMethod("POST");
            k.setConnectTimeout(10_000);
            k.setReadTimeout(120_000);
            k.setDoOutput(true);
            k.setChunkedStreamingMode(64 * 1024);
            k.setRequestProperty("Authorization", "Bearer " + t);
            k.setRequestProperty("Content-Type", "application/octet-stream");
            try (OutputStream o = k.getOutputStream()) {
                byte[] buf = new byte[64 * 1024];
                int r;
                while ((r = in.read(buf)) > 0) o.write(buf, 0, r);
            }
            int c = k.getResponseCode();
            if (c == 201) return null;
            if (c == 401) return "este teléfono ya no está conectado";
            return "error " + c;
        } catch (Exception e) {
            return "sin conexión con Crewdeck";
        } finally {
            if (k != null) k.disconnect();
        }
    }
}
