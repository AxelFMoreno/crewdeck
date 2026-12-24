package app.crewdeck;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.ParcelFileDescriptor;
import android.provider.Settings;

import org.json.JSONObject;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.security.MessageDigest;

/**
 * Actualizaciones de la app (versión 1.0): si el teléfono está vinculado a un
 * Crewdeck, se le pregunta a él (`/api/apps-android/version`) y él sirve el APK, ya comprobado; si no (Crewdeck Lite o
 * solo el panel), se mira directamente la última versión publicada. Cada 12 h como mucho, al abrir la app.
 *
 * El APK se comprueba con su suma sha256 y, además, Android solo lo instala encima si va firmado con la misma llave.
 */
final class Actualizacion {
    /** La misma dirección fija que el servidor (nucleo/src/actualizar.rs). */
    static final String DESCARGAS = "https://github.com/AxelFMoreno/crewdeck/releases/latest/download";
    private static final String APP = "android";
    private static final long CADA = 12L * 3600 * 1000;

    private Actualizacion() { }

    private static SharedPreferences prefs(Context c) { return c.getSharedPreferences("crewdeck-actualizacion", Context.MODE_PRIVATE); }

    private static long miCodigo(Context c) {
        try {
            android.content.pm.PackageInfo i = c.getPackageManager().getPackageInfo(c.getPackageName(), 0);
            return Build.VERSION.SDK_INT >= 28 ? i.getLongVersionCode() : i.versionCode;
        } catch (Exception e) { return Long.MAX_VALUE; }
    }

    /** Lo que hay publicado: {version, codigo, notas, url, sha256, token} o null. */
    private static JSONObject ultima(Context c) {
        Ajustes a = new Ajustes(c);
        if (a.vinculado()) {
            Red.Respuesta r = Red.pedir("GET", a.servidor() + "/api/apps-android/version", a.token(), null, 20);
            if (r.bien() && r.json != null && r.json.optJSONObject(APP) != null) {
                JSONObject x = r.json.optJSONObject(APP);
                try {
                    x.put("url", a.servidor() + "/api/apps-android/" + APP + "/apk");
                    x.put("token", a.token());
                } catch (Exception ignorar) { }
                return x;
            }
            if (r.codigo != 0 && r.codigo != 404) return null;
            // Un Crewdeck de antes de la 1.0 (404) o sin red hacia él: se mira lo publicado.
        }
        Red.Respuesta r = pedirPublica(DESCARGAS + "/version.json");
        if (r == null || r.json == null) return null;
        JSONObject x = r.json.optJSONObject(APP);
        if (x == null || !x.optString("archivo").matches("[A-Za-z0-9._-]+\\.apk")) return null;
        try {
            x.put("url", DESCARGAS + "/" + x.optString("archivo"));
            if (x.optString("notas").isEmpty()) x.put("notas", r.json.optString("notas"));
        } catch (Exception ignorar) { }
        return x;
    }

    /** GET que sigue redirecciones (GitHub manda las descargas a otro dominio, siempre https). */
    private static Red.Respuesta pedirPublica(String url) {
        HttpURLConnection h = null;
        try {
            h = (HttpURLConnection) new URL(url).openConnection();
            h.setConnectTimeout(10000);
            h.setReadTimeout(20000);
            h.setInstanceFollowRedirects(true);
            if (h.getResponseCode() != 200) return null;
            byte[] b = leer(h.getInputStream(), 1 << 20);
            return new Red.Respuesta(200, new JSONObject(new String(b, "UTF-8")));
        } catch (Exception e) {
            return null;
        } finally {
            if (h != null) h.disconnect();
        }
    }

    private static byte[] leer(InputStream in, int max) throws Exception {
        java.io.ByteArrayOutputStream o = new java.io.ByteArrayOutputStream();
        byte[] buf = new byte[8192];
        int n;
        while ((n = in.read(buf)) > 0) {
            o.write(buf, 0, n);
            if (o.size() > max) throw new Exception("demasiado grande");
        }
        in.close();
        return o.toByteArray();
    }

    /** Al abrir la app: si toca comprobar y hay una versión más nueva, la ofrece. */
    static void alAbrir(Activity act) {
        SharedPreferences p = prefs(act);
        if (System.currentTimeMillis() - p.getLong("comprobado", 0) < CADA) return;
        new Thread(() -> {
            JSONObject x = ultima(act);
            p.edit().putLong("comprobado", System.currentTimeMillis()).apply();
            if (x == null || x.optLong("codigo") <= miCodigo(act)) return;
            act.runOnUiThread(() -> ofrecer(act, x));
        }).start();
    }

    private static void ofrecer(Activity act, JSONObject x) {
        if (act.isFinishing()) return;
        String notas = x.optString("notas");
        new AlertDialog.Builder(act)
                .setTitle(Idioma.t("Hay una versión nueva de Crewdeck"))
                .setMessage(Idioma.t("Versión") + " " + x.optString("version") + (notas.isEmpty() ? "" : "\n\n" + notas))
                .setNegativeButton(Idioma.t("Más tarde"), null)
                .setPositiveButton(Idioma.t("Actualizar"), (d, w) -> bajarEInstalar(act, x))
                .show();
    }

    private static void bajarEInstalar(Activity act, JSONObject x) {
        android.widget.Toast.makeText(act, Idioma.t("Bajando la versión nueva…"), android.widget.Toast.LENGTH_SHORT).show();
        new Thread(() -> {
            String error = null;
            File f = new File(act.getCacheDir(), "actualizacion/crewdeck.apk");
            try {
                f.getParentFile().mkdirs();
                HttpURLConnection h = (HttpURLConnection) new URL(x.optString("url")).openConnection();
                h.setConnectTimeout(10000);
                h.setReadTimeout(60000);
                // Al servidor propio, con el token del agente y sin seguir redirecciones; a lo publicado, siguiéndolas.
                String token = x.optString("token");
                h.setInstanceFollowRedirects(token.isEmpty());
                if (!token.isEmpty()) h.setRequestProperty("Authorization", "Bearer " + token);
                if (h.getResponseCode() != 200) throw new Exception("Error " + h.getResponseCode());
                String suma = x.optString("sha256", h.getHeaderField("X-Sha256"));
                if (suma == null || !suma.matches("[0-9a-f]{64}")) throw new Exception(Idioma.t("La versión publicada no trae su suma"));
                MessageDigest md = MessageDigest.getInstance("SHA-256");
                try (InputStream in = h.getInputStream(); FileOutputStream o = new FileOutputStream(f)) {
                    byte[] buf = new byte[65536];
                    long total = 0;
                    int n;
                    while ((n = in.read(buf)) > 0) {
                        o.write(buf, 0, n);
                        md.update(buf, 0, n);
                        if ((total += n) > 300L << 20) throw new Exception("demasiado grande");
                    }
                }
                h.disconnect();
                StringBuilder s = new StringBuilder();
                for (byte b : md.digest()) s.append(String.format("%02x", b));
                if (!s.toString().equals(suma)) throw new Exception(Idioma.t("El APK descargado no coincide con su suma"));
            } catch (Exception e) {
                error = e.getMessage();
                f.delete();
            }
            String err = error;
            act.runOnUiThread(() -> {
                if (err != null) {
                    android.widget.Toast.makeText(act, Idioma.t("No se pudo bajar la actualización") + ": " + err, android.widget.Toast.LENGTH_LONG).show();
                    return;
                }
                instalar(act);
            });
        }).start();
    }

    /** Abre el instalador de Android con el APK bajado (pide antes el permiso de instalar apps, si falta). */
    static void instalar(Activity act) {
        if (!act.getPackageManager().canRequestPackageInstalls()) {
            android.widget.Toast.makeText(act, Idioma.t("Permite a Crewdeck instalar apps y vuelve a pulsar «Actualizar»"), android.widget.Toast.LENGTH_LONG).show();
            prefs(act).edit().putLong("comprobado", 0).apply();
            act.startActivity(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + act.getPackageName())));
            return;
        }
        Intent i = new Intent(Intent.ACTION_VIEW);
        i.setDataAndType(Uri.parse("content://" + act.getPackageName() + ".actualizacion/crewdeck.apk"), "application/vnd.android.package-archive");
        i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
        act.startActivity(i);
    }

    /** Da al instalador de Android el APK bajado (solo ese archivo, solo lectura y solo a quien recibe el permiso). */
    public static final class Proveedor extends ContentProvider {
        @Override public boolean onCreate() { return true; }

        @Override public ParcelFileDescriptor openFile(Uri uri, String modo) throws java.io.FileNotFoundException {
            if (!"crewdeck.apk".equals(uri.getLastPathSegment()) || !"r".equals(modo)) throw new java.io.FileNotFoundException();
            return ParcelFileDescriptor.open(new File(getContext().getCacheDir(), "actualizacion/crewdeck.apk"), ParcelFileDescriptor.MODE_READ_ONLY);
        }

        @Override public String getType(Uri uri) { return "application/vnd.android.package-archive"; }
        @Override public Cursor query(Uri u, String[] p, String s, String[] a, String o) { return null; }
        @Override public Uri insert(Uri u, ContentValues v) { return null; }
        @Override public int delete(Uri u, String s, String[] a) { return 0; }
        @Override public int update(Uri u, ContentValues v, String s, String[] a) { return 0; }
    }
}
