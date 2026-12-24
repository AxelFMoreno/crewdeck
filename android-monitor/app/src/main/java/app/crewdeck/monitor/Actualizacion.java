package app.crewdeck.monitor;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Intent;
import android.content.SharedPreferences;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.ParcelFileDescriptor;
import android.widget.Toast;

import org.json.JSONObject;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.security.MessageDigest;

/**
 * Actualizaciones de Crewdeck Monitor (versión 1.0): la tablet le pregunta a su
 * Crewdeck (`/api/apps-android/version`) y él le sirve el APK de la última versión, ya comprobado. Cada 12 h como
 * mucho. El APK se comprueba con su suma sha256 y Android solo lo instala encima si va firmado con la misma llave.
 */
final class Actualizacion {
    private static final String APP = "monitor";
    private static final long CADA = 12L * 3600 * 1000;

    private Actualizacion() { }

    private static long miCodigo(Activity a) {
        try { return a.getPackageManager().getPackageInfo(a.getPackageName(), 0).versionCode; } catch (Exception e) { return Long.MAX_VALUE; }
    }

    /** Desde el hilo de fondo del monitor: si toca, pregunta y, si hay una versión más nueva, la ofrece. */
    static void comprobar(final Activity act, final Red red) {
        SharedPreferences p = red.prefs();
        if (System.currentTimeMillis() - p.getLong("act_comprobado", 0) < CADA) return;
        Red.Respuesta r = red.pedir("GET", red.servidor() + "/api/apps-android/version", null, "token", 20);
        if (r.codigo == 0) return;
        p.edit().putLong("act_comprobado", System.currentTimeMillis()).apply();
        final JSONObject x = r.json.optJSONObject(APP);
        if (!r.bien() || x == null || x.optLong("codigo") <= miCodigo(act) || !x.optString("sha256").matches("[0-9a-f]{64}")) return;
        act.runOnUiThread(new Runnable() { public void run() { ofrecer(act, red, x); } });
    }

    private static void ofrecer(final Activity act, final Red red, final JSONObject x) {
        if (act.isFinishing()) return;
        String notas = x.optString("notas");
        new AlertDialog.Builder(act)
                .setTitle("Hay una versión nueva de Crewdeck Monitor")
                .setMessage("Versión " + x.optString("version") + (notas.isEmpty() ? "" : "\n\n" + notas))
                .setNegativeButton("Más tarde", null)
                .setPositiveButton("Actualizar", new android.content.DialogInterface.OnClickListener() {
                    public void onClick(android.content.DialogInterface d, int w) { bajar(act, red, x); }
                })
                .show();
    }

    /** Antes de Android 7 el instalador lee un file:// de la caché externa; desde la 7, el proveedor propio. */
    private static File archivo(Activity act) {
        File base = Build.VERSION.SDK_INT < 24 && act.getExternalCacheDir() != null ? act.getExternalCacheDir() : act.getCacheDir();
        return new File(base, "actualizacion/crewdeck-monitor.apk");
    }

    private static void bajar(final Activity act, final Red red, final JSONObject x) {
        Toast.makeText(act, "Bajando la versión nueva…", Toast.LENGTH_SHORT).show();
        new Thread(new Runnable() { public void run() {
            String error = null;
            File f = archivo(act);
            try {
                f.getParentFile().mkdirs();
                HttpURLConnection h = red.abrir(red.servidor() + "/api/apps-android/" + APP + "/apk", 120);
                if (h.getResponseCode() != 200) throw new Exception("Error " + h.getResponseCode());
                MessageDigest md = MessageDigest.getInstance("SHA-256");
                InputStream in = h.getInputStream();
                FileOutputStream o = new FileOutputStream(f);
                try {
                    byte[] buf = new byte[65536];
                    long total = 0;
                    int n;
                    while ((n = in.read(buf)) > 0) {
                        o.write(buf, 0, n);
                        md.update(buf, 0, n);
                        if ((total += n) > 200L << 20) throw new Exception("demasiado grande");
                    }
                } finally { o.close(); in.close(); h.disconnect(); }
                StringBuilder s = new StringBuilder();
                for (byte b : md.digest()) s.append(String.format("%02x", b));
                if (!s.toString().equals(x.optString("sha256"))) throw new Exception("El APK descargado no coincide con su suma");
                f.setReadable(true, false);
            } catch (Exception e) {
                error = e.getMessage();
                f.delete();
            }
            final String err = error;
            act.runOnUiThread(new Runnable() { public void run() {
                if (err != null) { Toast.makeText(act, "No se pudo bajar la actualización: " + err, Toast.LENGTH_LONG).show(); return; }
                instalar(act);
            } });
        } }).start();
    }

    private static void instalar(Activity act) {
        Intent i = new Intent(Intent.ACTION_VIEW);
        Uri u = Build.VERSION.SDK_INT < 24 ? Uri.fromFile(archivo(act)) : Uri.parse("content://" + act.getPackageName() + ".actualizacion/crewdeck-monitor.apk");
        i.setDataAndType(u, "application/vnd.android.package-archive");
        i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
        try { act.startActivity(i); } catch (Exception e) { Toast.makeText(act, "No se pudo abrir el instalador: " + e.getMessage(), Toast.LENGTH_LONG).show(); }
    }

    /** Da al instalador de Android el APK bajado (Android 7 o más; solo ese archivo y solo lectura). */
    public static final class Proveedor extends ContentProvider {
        @Override public boolean onCreate() { return true; }

        @Override public ParcelFileDescriptor openFile(Uri uri, String modo) throws java.io.FileNotFoundException {
            if (!"crewdeck-monitor.apk".equals(uri.getLastPathSegment()) || !"r".equals(modo)) throw new java.io.FileNotFoundException();
            return ParcelFileDescriptor.open(new File(getContext().getCacheDir(), "actualizacion/crewdeck-monitor.apk"), ParcelFileDescriptor.MODE_READ_ONLY);
        }

        @Override public String getType(Uri uri) { return "application/vnd.android.package-archive"; }
        @Override public Cursor query(Uri u, String[] p, String s, String[] a, String o) { return null; }
        @Override public Uri insert(Uri u, ContentValues v) { return null; }
        @Override public int delete(Uri u, String s, String[] a) { return 0; }
        @Override public int update(Uri u, ContentValues v, String s, String[] a) { return 0; }
    }
}
