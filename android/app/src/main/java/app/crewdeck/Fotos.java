package app.crewdeck;

import android.app.job.JobInfo;
import android.app.job.JobParameters;
import android.app.job.JobScheduler;
import android.app.job.JobService;
import android.content.ComponentName;
import android.content.ContentResolver;
import android.content.ContentUris;
import android.content.Context;
import android.content.SharedPreferences;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.provider.MediaStore;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.File;
import java.io.FileOutputStream;
import java.io.FileReader;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/**
 * Encargo 57a: respaldo automático de fotos y videos a la carpeta personal del usuario en Crewdeck.
 *
 * Sin dependencias: JobScheduler (un trabajo cada hora y otro cuando MediaStore cambia) y HttpURLConnection.
 * El token del teléfono va sellado con el Keystore (como el del agente) y solo abre `/api/fotos/*` en el núcleo.
 * La subida se reanuda: se pregunta cuántos bytes tiene el servidor y se sigue desde ahí.
 * Nunca borra nada del teléfono: liberar espacio es un botón aparte (Principal), con confirmación de Android.
 */
public class Fotos extends JobService {
    static final int TRABAJO_HORA = 5701, TRABAJO_CAMBIOS = 5702;
    private volatile boolean parar = false;
    private static volatile boolean corriendo = false;

    // ---------- ajustes (SharedPreferences propias del respaldo) ----------

    static SharedPreferences p(Context c) { return c.getSharedPreferences("crewdeck-fotos", Context.MODE_PRIVATE); }
    static String servidor(Context c) { return p(c).getString("servidor", ""); }
    static String token(Context c) { return Ajustes.abrir(p(c).getString("token", "")); }
    static String nombre(Context c) { return p(c).getString("nombre", ""); }
    static boolean conectado(Context c) { return !servidor(c).isEmpty() && !token(c).isEmpty(); }
    static boolean activo(Context c) { return p(c).getBoolean("activo", false); }
    static boolean conFotos(Context c) { return p(c).getBoolean("fotos", true); }
    static boolean conVideos(Context c) { return p(c).getBoolean("videos", true); }
    static boolean soloWifi(Context c) { return p(c).getBoolean("wifi", true); }
    static boolean soloCargando(Context c) { return p(c).getBoolean("carga", false); }
    static String estado(Context c) { return p(c).getString("estado", ""); }

    static void guardarConexion(Context c, String servidor, String token, String nombre) {
        p(c).edit().putString("servidor", servidor).putString("token", Ajustes.sellar(token)).putString("nombre", nombre).putString("estado", "").commit();
    }

    /** Misma conexión en otra dirección (de http a https, punto 7): el token y lo demás no cambian. */
    static void cambiarDireccion(Context c, String servidor) {
        p(c).edit().putString("servidor", servidor).commit();
    }

    static void olvidar(Context c) {
        cancelar(c);
        p(c).edit().clear().commit();
        new File(c.getFilesDir(), "fotos-subidas.txt").delete();
    }

    static void poner(Context c, String clave, boolean v) {
        p(c).edit().putBoolean(clave, v).commit();
        programar(c);
    }

    private static void ponerEstado(Context c, String s) { p(c).edit().putString("estado", s).apply(); }

    // ---------- lo ya subido (un id por línea en un archivo privado) ----------

    static synchronized Set<String> subidas(Context c) {
        Set<String> s = new HashSet<>();
        File f = new File(c.getFilesDir(), "fotos-subidas.txt");
        if (!f.exists()) return s;
        try (BufferedReader r = new BufferedReader(new FileReader(f))) {
            String l;
            while ((l = r.readLine()) != null) if (!l.isEmpty()) s.add(l);
        } catch (Exception ignorar) { }
        return s;
    }

    static synchronized void anotar(Context c, List<String> ids) {
        if (ids.isEmpty()) return;
        try (OutputStream o = new FileOutputStream(new File(c.getFilesDir(), "fotos-subidas.txt"), true)) {
            StringBuilder b = new StringBuilder();
            for (String id : ids) b.append(id).append('\n');
            o.write(b.toString().getBytes(StandardCharsets.UTF_8));
        } catch (Exception ignorar) { }
    }

    static void unirSubidas(Context c, JSONArray ya) {
        if (ya == null) return;
        Set<String> s = subidas(c);
        List<String> nuevas = new ArrayList<>();
        for (int i = 0; i < ya.length(); i++) { String x = ya.optString(i); if (!x.isEmpty() && !s.contains(x)) nuevas.add(x); }
        anotar(c, nuevas);
    }

    // ---------- programar ----------

    static void programar(Context c) {
        JobScheduler js = c.getSystemService(JobScheduler.class);
        if (js == null) return;
        if (!conectado(c) || !activo(c)) { cancelar(c); return; }
        int red = soloWifi(c) ? JobInfo.NETWORK_TYPE_UNMETERED : JobInfo.NETWORK_TYPE_ANY;
        ComponentName yo = new ComponentName(c, Fotos.class);
        js.schedule(new JobInfo.Builder(TRABAJO_HORA, yo).setRequiredNetworkType(red).setRequiresCharging(soloCargando(c))
                .setPeriodic(60 * 60 * 1000L).setPersisted(true).build());
        programarCambios(c);
    }

    /** Cuando la cámara guarda algo nuevo. Este tipo de trabajo se vuelve a programar después de cada vuelta. */
    static void programarCambios(Context c) {
        JobScheduler js = c.getSystemService(JobScheduler.class);
        if (js == null || !conectado(c) || !activo(c)) return;
        JobInfo.Builder b = new JobInfo.Builder(TRABAJO_CAMBIOS, new ComponentName(c, Fotos.class))
                .setRequiredNetworkType(soloWifi(c) ? JobInfo.NETWORK_TYPE_UNMETERED : JobInfo.NETWORK_TYPE_ANY)
                .setRequiresCharging(soloCargando(c))
                .setTriggerContentUpdateDelay(10_000).setTriggerContentMaxDelay(120_000);
        if (conFotos(c)) b.addTriggerContentUri(new JobInfo.TriggerContentUri(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, JobInfo.TriggerContentUri.FLAG_NOTIFY_FOR_DESCENDANTS));
        if (conVideos(c)) b.addTriggerContentUri(new JobInfo.TriggerContentUri(MediaStore.Video.Media.EXTERNAL_CONTENT_URI, JobInfo.TriggerContentUri.FLAG_NOTIFY_FOR_DESCENDANTS));
        js.schedule(b.build());
    }

    /** «Respaldar ahora»: una vez, en cuanto haya la red elegida. */
    static void ahora(Context c) {
        JobScheduler js = c.getSystemService(JobScheduler.class);
        if (js == null || !conectado(c)) return;
        js.schedule(new JobInfo.Builder(5703, new ComponentName(c, Fotos.class))
                .setRequiredNetworkType(soloWifi(c) ? JobInfo.NETWORK_TYPE_UNMETERED : JobInfo.NETWORK_TYPE_ANY).build());
    }

    static void cancelar(Context c) {
        JobScheduler js = c.getSystemService(JobScheduler.class);
        if (js == null) return;
        js.cancel(TRABAJO_HORA);
        js.cancel(TRABAJO_CAMBIOS);
        js.cancel(5703);
    }

    @Override
    public boolean onStartJob(JobParameters params) {
        Idioma.iniciar(this);
        parar = false;
        new Thread(() -> {
            correr(this, () -> parar);
            if (params.getJobId() == TRABAJO_CAMBIOS) programarCambios(this);
            jobFinished(params, false);
        }).start();
        return true;
    }

    @Override
    public boolean onStopJob(JobParameters params) {
        parar = true;
        return true;
    }

    interface Parar { boolean ya(); }

    // ---------- el respaldo ----------

    static final class Medio {
        final String id; final Uri uri; final String nombre; final long tam; final long fecha; final boolean video;
        Medio(String id, Uri uri, String nombre, long tam, long fecha, boolean video) { this.id = id; this.uri = uri; this.nombre = nombre; this.tam = tam; this.fecha = fecha; this.video = video; }
    }

    /** Fotos y videos del teléfono (lo que el usuario eligió respaldar), del más nuevo al más viejo. */
    static List<Medio> medios(Context c, boolean fotos, boolean videos) {
        List<Medio> l = new ArrayList<>();
        if (fotos) leer(c, MediaStore.Images.Media.EXTERNAL_CONTENT_URI, "i:", false, l);
        if (videos) leer(c, MediaStore.Video.Media.EXTERNAL_CONTENT_URI, "v:", true, l);
        l.sort((a, b) -> Long.compare(b.fecha, a.fecha));
        return l;
    }

    private static void leer(Context c, Uri base, String pre, boolean video, List<Medio> l) {
        String[] cols = {MediaStore.MediaColumns._ID, MediaStore.MediaColumns.DISPLAY_NAME, MediaStore.MediaColumns.SIZE, MediaStore.MediaColumns.DATE_TAKEN, MediaStore.MediaColumns.DATE_ADDED, MediaStore.MediaColumns.DATE_MODIFIED};
        String donde = Build.VERSION.SDK_INT >= 29 ? MediaStore.MediaColumns.IS_PENDING + "=0" : null;
        try (Cursor k = c.getContentResolver().query(base, cols, donde, null, null)) {
            if (k == null) return;
            while (k.moveToNext()) {
                long id = k.getLong(0), tam = k.getLong(2), tomada = k.getLong(3), agregada = k.getLong(4), modificada = k.getLong(5);
                if (tam <= 0) continue;
                // Sin fecha de la cámara (EXIF), la del archivo: la de alta en MediaStore cambia al copiar o restaurar la galería.
                long fecha = tomada > 0 ? tomada / 1000 : modificada > 0 ? modificada : agregada;
                String nombre = k.getString(1) != null ? k.getString(1) : (pre.replace(":", "") + id);
                l.add(new Medio(pre + id, ContentUris.withAppendedId(base, id), nombre, tam, fecha, video));
            }
        } catch (SecurityException e) {
            // Sin permiso para leer fotos: lo dice la pantalla.
        }
    }

    static void correr(Context c, Parar parar) {
        if (corriendo) return;
        corriendo = true;
        try {
            String s = servidor(c), t = token(c);
            if (s.isEmpty() || t.isEmpty()) return;
            Red.Respuesta yo = Red.pedir("GET", s + "/api/fotos/yo", t, null, 30);
            if (yo.codigo == 401) { ponerEstado(c, "Este teléfono ya no está conectado a Crewdeck. Conéctalo otra vez desde Ajustes → Mis dispositivos."); return; }
            if (!yo.bien() || yo.json == null) { ponerEstado(c, "No se pudo llegar a Crewdeck (" + yo.error() + "). Se intentará de nuevo."); return; }
            unirSubidas(c, yo.json.optJSONArray("ya_subidas"));
            if (!activo(c)) return;
            Set<String> hechas = subidas(c);
            List<Medio> faltan = new ArrayList<>();
            for (Medio m : medios(c, conFotos(c), conVideos(c))) if (!hechas.contains(m.id)) faltan.add(m);
            int n = 0;
            for (Medio m : faltan) {
                if (parar.ya()) break;
                ponerEstado(c, "Subiendo " + (n + 1) + " de " + faltan.size() + "…");
                String r = subir(c, s, t, m, parar);
                if (r == null) { List<String> uno = new ArrayList<>(); uno.add(m.id); anotar(c, uno); n++; }
                else { ponerEstado(c, r); return; }
            }
            p(c).edit().putLong("ultima", System.currentTimeMillis() / 1000).apply();
            int quedan = faltan.size() - n;
            ponerEstado(c, quedan == 0 ? "Al día." : "Faltan " + quedan + ": se sigue en la próxima vuelta.");
        } finally {
            corriendo = false;
        }
    }

    /** Sube una foto o video. null si quedó en el servidor; si no, el motivo. */
    static String subir(Context c, String s, String t, Medio m, Parar parar) {
        for (int intento = 0; intento < 3; intento++) {
            if (parar.ya()) return "Pausado por Android: se sigue en la próxima vuelta.";
            long desde;
            try {
                Red.Respuesta e = Red.pedir("GET", s + "/api/fotos/estado?id=" + URLEncoder.encode(m.id, "UTF-8"), t, null, 30);
                if (e.codigo == 401) return "Este teléfono ya no está conectado a Crewdeck.";
                if (!e.bien() || e.json == null) return "No se pudo llegar a Crewdeck: se intentará de nuevo.";
                if (e.json.optBoolean("completa") && e.json.optLong("bytes") == m.tam) return null;
                desde = e.json.optBoolean("completa") ? 0 : e.json.optLong("bytes");
                if (desde > m.tam) desde = 0;
            } catch (Exception x) { return "No se pudo llegar a Crewdeck: se intentará de nuevo."; }
            HttpURLConnection k = null;
            try {
                String url = s + "/api/fotos/subir?id=" + URLEncoder.encode(m.id, "UTF-8") + "&nombre=" + URLEncoder.encode(m.nombre, "UTF-8")
                        + "&tamano=" + m.tam + "&fecha=" + m.fecha + "&desde=" + desde;
                k = (HttpURLConnection) new URL(url).openConnection();
                k.setRequestMethod("PUT");
                k.setConnectTimeout(10_000);
                k.setReadTimeout(120_000);
                k.setDoOutput(true);
                k.setFixedLengthStreamingMode(m.tam - desde);
                k.setRequestProperty("Authorization", "Bearer " + t);
                k.setRequestProperty("Content-Type", "application/octet-stream");
                ContentResolver cr = c.getContentResolver();
                // Con ACCESS_MEDIA_LOCATION, el original con su ubicación (si no, Android la quita del EXIF).
                Uri u = m.uri;
                if (Build.VERSION.SDK_INT >= 29 && c.checkSelfPermission("android.permission.ACCESS_MEDIA_LOCATION") == 0) u = MediaStore.setRequireOriginal(m.uri);
                try (InputStream in = cr.openInputStream(u); OutputStream o = k.getOutputStream()) {
                    if (in == null) return "No se pudo abrir «" + m.nombre + "».";
                    long saltar = desde;
                    while (saltar > 0) { long x = in.skip(saltar); if (x <= 0) break; saltar -= x; }
                    byte[] buf = new byte[64 * 1024];
                    long falta = m.tam - desde;
                    int r;
                    while (falta > 0 && (r = in.read(buf, 0, (int) Math.min(buf.length, falta))) > 0) {
                        if (parar.ya()) return "Pausado por Android: se sigue en la próxima vuelta.";
                        o.write(buf, 0, r);
                        falta -= r;
                    }
                    if (falta > 0) return "«" + m.nombre + "» cambió mientras se subía: se intentará otra vez.";
                }
                int cod = k.getResponseCode();
                if (cod == 200 || cod == 201) return null;
                if (cod == 401) return "Este teléfono ya no está conectado a Crewdeck.";
                if (cod == 507) return "No hay espacio en el servidor.";
                // 202 (cortada) o 409 (otra cantidad de bytes): otra vuelta pregunta dónde quedó.
            } catch (Exception x) {
                // Se cortó la red: otra vuelta pregunta dónde quedó.
            } finally {
                if (k != null) k.disconnect();
            }
        }
        return "La subida se cortó varias veces: se intentará de nuevo.";
    }

    /** Lo que ya está en el servidor, completo, de esta lista (para liberar espacio). */
    static Set<String> confirmadas(Context c, List<String> ids) {
        Set<String> ok = new HashSet<>();
        String s = servidor(c), t = token(c);
        for (int i = 0; i < ids.size(); i += 1000) {
            JSONArray a = new JSONArray();
            for (String id : ids.subList(i, Math.min(ids.size(), i + 1000))) a.put(id);
            try {
                Red.Respuesta r = Red.pedir("POST", s + "/api/fotos/comprobar", t, new JSONObject().put("ids", a), 60);
                if (!r.bien() || r.json == null) return null;
                JSONArray x = r.json.optJSONArray("confirmadas");
                for (int j = 0; x != null && j < x.length(); j++) ok.add(x.optString(j));
            } catch (Exception e) { return null; }
        }
        return ok;
    }
}
