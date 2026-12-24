package app.crewdeck;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.net.ConnectivityManager;
import android.net.NetworkCapabilities;
import android.net.TrafficStats;
import android.os.BatteryManager;
import android.os.Build;
import android.os.Environment;
import android.os.IBinder;
import android.os.PowerManager;
import android.os.StatFs;
import android.os.SystemClock;

import org.json.JSONArray;
import org.json.JSONObject;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;

import javax.crypto.Cipher;
import javax.crypto.spec.IvParameterSpec;
import javax.crypto.spec.SecretKeySpec;

/**
 * El agente de equipo en Android (el mismo protocolo que `crewdeck equipo`, fase 4, M6 y M7):
 * cada 30 s manda sus medidas a Crewdeck, recoge órdenes (solo las de las apps de servidor, `Apps`) y hace de vigilante:
 * si Crewdeck deja de responder avisa por Telegram (por wifi o por datos móviles) y avisa otra vez cuando vuelve.
 */
public class Agente extends Service {
    static final String CANAL = "agente";
    static final int CADA_MS = 30_000;
    static volatile String estado = "Arrancando";
    static volatile long ultimoOk = 0;

    private volatile boolean seguir = true;
    private Thread medir, recoger;
    private Apps apps;
    private final Object despertador = new Object();
    private boolean medirYa = false;
    private PowerManager.WakeLock wl;

    static void arrancar(Context c) {
        Intent i = new Intent(c, Agente.class);
        c.startForegroundService(i);
    }

    @Override
    public IBinder onBind(Intent i) { return null; }

    @Override
    public void onCreate() {
        Idioma.iniciar(this);
        super.onCreate();
        NotificationManager nm = getSystemService(NotificationManager.class);
        nm.createNotificationChannel(new NotificationChannel(CANAL, Idioma.t("Crewdeck en marcha"), NotificationManager.IMPORTANCE_MIN));
        Intent abrir = new Intent(this, Principal.class);
        Notification n = new Notification.Builder(this, CANAL)
                .setSmallIcon(R.drawable.icono)
                .setContentTitle(Idioma.t("Crewdeck"))
                .setContentText(Idioma.t("Conectado a tu Crewdeck"))
                .setOngoing(true)
                .setContentIntent(PendingIntent.getActivity(this, 0, abrir, PendingIntent.FLAG_IMMUTABLE))
                .build();
        // «Uso especial»: vigila siempre (dataSync solo deja 6 h al día desde Android 15).
        if (Build.VERSION.SDK_INT >= 34) startForeground(1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        else startForeground(1, n);
        // Sin el procesador dormido entre medida y medida (el teléfono vive enchufado).
        wl = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "crewdeck:agente");
        wl.acquire();
        apps = new Apps(this, this::medirPronto);
        medir = new Thread(this::bucleMedidas, "medidas");
        recoger = new Thread(this::bucleOrdenes, "ordenes");
        medir.start();
        recoger.start();
    }

    @Override
    public int onStartCommand(Intent i, int f, int id) { return START_STICKY; }

    @Override
    public void onDestroy() {
        seguir = false;
        if (medir != null) medir.interrupt();
        if (recoger != null) recoger.interrupt();
        if (apps != null) apps.cerrar();
        if (wl != null && wl.isHeld()) wl.release();
        super.onDestroy();
    }

    private static void dormir(long ms) {
        try { Thread.sleep(ms); } catch (InterruptedException ignorar) { }
    }

    /** Algo cambió en las apps: la medida sale ya, sin esperar a la siguiente vuelta. */
    private void medirPronto() {
        synchronized (despertador) { medirYa = true; despertador.notifyAll(); }
    }

    private void esperarMedida(long ms) {
        // Crewdeck fecha las medidas en segundos: dos en el mismo segundo parecerían la misma.
        dormir(1100);
        synchronized (despertador) {
            if (!medirYa && seguir) try { despertador.wait(ms); } catch (InterruptedException ignorar) { }
            medirYa = false;
        }
    }

    // ---------- Medidas ----------

    // CPU: Android no deja leer /proc/stat. Se mide lo que gastan Crewdeck y sus apps (todos sus procesos son de esta
    // app y sí se pueden leer) entre una medida y la siguiente, sobre todos los núcleos.
    private long cpuAntesT = -1, cpuAntesO;

    /** Tics de CPU de los procesos de esta app (incluidos los hijos que ya terminaron), o -1 si no se pudo leer. */
    static long cpuPropia() {
        String[] l = new java.io.File("/proc").list();
        if (l == null) return -1;
        long t = 0;
        for (String p : l) {
            if (p.isEmpty() || !Character.isDigit(p.charAt(0))) continue;
            try (java.io.BufferedReader r = new java.io.BufferedReader(new java.io.FileReader("/proc/" + p + "/stat"))) {
                String s = r.readLine();
                int i = s == null ? -1 : s.lastIndexOf(')');
                if (i < 0 || i + 2 >= s.length()) continue;
                String[] f = s.substring(i + 2).split(" ");
                // Tras el nombre: estado(0) … utime(11) stime(12) cutime(13) cstime(14).
                if (f.length > 14) t += Long.parseLong(f[11]) + Long.parseLong(f[12]) + Long.parseLong(f[13]) + Long.parseLong(f[14]);
            } catch (Exception ignorar) { /* el proceso terminó o no es nuestro */ }
        }
        return t;
    }

    /** Línea «cpu» del script del monitoreo (total y libre, en tics, antes y ahora), con lo que gastó esta app. */
    private synchronized void lineaCpu(StringBuilder s, int nucleos) {
        long hz = android.system.Os.sysconf(android.system.OsConstants._SC_CLK_TCK);
        long oc = cpuPropia();
        if (hz <= 0 || oc < 0) return;
        long ahora = SystemClock.elapsedRealtime() * hz / 1000 * nucleos;
        if (cpuAntesT >= 0 && ahora > cpuAntesT && oc >= cpuAntesO) {
            s.append("cpu ").append(cpuAntesT).append(' ').append(cpuAntesT - cpuAntesO).append(' ').append(ahora).append(' ').append(ahora - oc).append('\n');
        }
        cpuAntesT = ahora;
        cpuAntesO = oc;
    }

    /** Las mismas líneas que el script del monitoreo (`monitoreo.rs`), más `bateria`. La CPU es la de Crewdeck y sus apps. */
    String medidas() {
        StringBuilder s = new StringBuilder();
        int nucleos = Runtime.getRuntime().availableProcessors();
        s.append("nucleos ").append(nucleos).append('\n');
        lineaCpu(s, nucleos);
        android.app.ActivityManager.MemoryInfo m = new android.app.ActivityManager.MemoryInfo();
        getSystemService(android.app.ActivityManager.class).getMemoryInfo(m);
        s.append("mem MemTotal: ").append(m.totalMem / 1024).append('\n');
        s.append("mem MemAvailable: ").append(m.availMem / 1024).append('\n');
        s.append("encendido ").append(SystemClock.elapsedRealtime() / 1000).append('\n');
        Intent b = registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
        if (b != null) {
            int t = b.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, Integer.MIN_VALUE);
            if (t != Integer.MIN_VALUE) s.append("temp ").append(t * 100).append('\n');
            int nivel = b.getIntExtra(BatteryManager.EXTRA_LEVEL, -1), escala = b.getIntExtra(BatteryManager.EXTRA_SCALE, 100);
            int enchufe = b.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0);
            if (nivel >= 0 && escala > 0) s.append("bateria ").append(nivel * 100 / escala).append(' ').append(enchufe != 0 ? 1 : 0).append('\n');
        }
        long rx = TrafficStats.getTotalRxBytes(), tx = TrafficStats.getTotalTxBytes();
        if (rx >= 0 && tx >= 0) s.append("red ").append(rx).append(' ').append(tx).append('\n');
        StatFs fs = new StatFs(Environment.getDataDirectory().getPath());
        long total = fs.getTotalBytes();
        s.append("disco ").append(total).append(' ').append(total - fs.getAvailableBytes()).append(" /data\n");
        return s.toString();
    }

    private void bucleMedidas() {
        Ajustes a = new Ajustes(this);
        int rechazos = 0;
        cargarVigilante(a);
        while (seguir) {
            if (!a.vinculado()) { estado = "Sin vincular"; stopSelf(); return; }
            try {
                JSONObject cuerpo = new JSONObject().put("salida", medidas()).put("docker", JSONObject.NULL)
                        .put("version", "android-" + BuildConfigVersion.nombre(this)).put("vigilante_v", a.vigilanteV())
                        .put("apps", apps.estado());
                Red.Respuesta r = Red.pedir("POST", a.servidor() + "/api/equipo-agente/muestra", a.token(), cuerpo, 30);
                if (r.bien()) {
                    rechazos = 0;
                    ultimoOk = System.currentTimeMillis();
                    estado = "Conectado";
                    recibirVigilante(a, r.json);
                } else if (r.codigo == 401) {
                    // Tres seguidos: lo quitaron desde Crewdeck.
                    if (++rechazos >= 3) {
                        estado = "Crewdeck ya no reconoce este equipo";
                        a.olvidar();
                        stopSelf();
                        return;
                    }
                } else {
                    estado = "Sin respuesta de Crewdeck (" + r.error() + ")";
                }
            } catch (Exception e) {
                estado = "Error: " + e.getMessage();
            }
            vigilar(a);
            esperarMedida(apps.ocupado() ? 5000 : CADA_MS);
        }
    }

    /** Órdenes: solo las de las apps de servidor. Reiniciar o apagar el teléfono no existe; se contesta para no hacer esperar. */
    private void bucleOrdenes() {
        Ajustes a = new Ajustes(this);
        while (seguir) {
            if (!a.vinculado()) { dormir(15_000); continue; }
            Red.Respuesta r = Red.pedir("GET", a.servidor() + "/api/equipo-agente/ordenes", a.token(), null, 120);
            if (!r.bien() || r.json == null) { dormir(15_000); continue; }
            JSONArray l = r.json.optJSONArray("ordenes");
            for (int i = 0; l != null && i < l.length(); i++) {
                try {
                    JSONObject o = l.getJSONObject(i);
                    boolean ok = false;
                    String salida, accion = o.optString("accion");
                    if (!Apps.ORDENES.contains(accion)) {
                        salida = "orden no permitida en Android: " + accion;
                    } else try {
                        salida = apps.ordenar(accion, new JSONObject(o.optString("objetivo")), claveTransporte(a.token()));
                        ok = true;
                    } catch (Apps.No e) {
                        salida = e.getMessage();
                    } catch (Exception e) {
                        salida = "El teléfono no pudo con la orden (" + e.getClass().getSimpleName() + ")";
                    }
                    JSONObject res = new JSONObject().put("id", o.get("id")).put("ok", ok).put("salida", salida);
                    Red.pedir("POST", a.servidor() + "/api/equipo-agente/resultado", a.token(), res, 30);
                } catch (Exception ignorar) { }
            }
        }
    }

    // ---------- Vigilante ----------

    private String vigToken = null, vigServidor = "Crewdeck";
    private long[] vigChats = new long[0];
    private int vigMinutos = 5;
    private long avisado = 0;

    private void cargarVigilante(Ajustes a) {
        String j = a.vigilante();
        if (j.isEmpty()) { vigToken = null; return; }
        try {
            JSONObject o = new JSONObject(j);
            vigToken = o.getString("token");
            JSONArray c = o.getJSONArray("chats");
            vigChats = new long[c.length()];
            for (int i = 0; i < c.length(); i++) vigChats[i] = c.getLong(i);
            vigMinutos = Math.max(2, Math.min(60, o.optInt("minutos", 5)));
            vigServidor = o.optString("servidor", "Crewdeck");
        } catch (Exception e) {
            vigToken = null;
        }
    }

    /** Clave de transporte: sha256("crewdeck-vigilante:" + token), igual que `equipo_agente::clave_transporte`. */
    static byte[] claveTransporte(String token) throws Exception {
        return MessageDigest.getInstance("SHA-256").digest(("crewdeck-vigilante:" + token).getBytes(StandardCharsets.UTF_8));
    }

    static byte[] hex(String s) {
        byte[] b = new byte[s.length() / 2];
        for (int i = 0; i < b.length; i++) b[i] = (byte) Integer.parseInt(s.substring(2 * i, 2 * i + 2), 16);
        return b;
    }

    /** ChaCha20-Poly1305 (Android 9+), con la etiqueta al final como en Rust. */
    static String abrir(byte[] clave, String nonce, String datos) throws Exception {
        Cipher c = Cipher.getInstance("ChaCha20-Poly1305");
        c.init(Cipher.DECRYPT_MODE, new SecretKeySpec(clave, "ChaCha20"), new IvParameterSpec(hex(nonce)));
        return new String(c.doFinal(hex(datos)), StandardCharsets.UTF_8);
    }

    private void recibirVigilante(Ajustes a, JSONObject r) {
        if (r == null) return;
        Object v = r.opt("vigilante");
        try {
            if ("no".equals(v)) {
                a.ponerVigilante("", null);
                vigToken = null;
            } else if (v instanceof JSONObject) {
                JSONObject o = (JSONObject) v;
                String plano = abrir(claveTransporte(a.token()), o.getString("nonce"), o.getString("datos"));
                a.ponerVigilante(o.getString("v"), plano);
                cargarVigilante(a);
            }
        } catch (Exception e) {
            estado = "Vigilante: no se pudieron leer sus datos";
        }
    }

    private String porDonde() {
        ConnectivityManager cm = getSystemService(ConnectivityManager.class);
        NetworkCapabilities nc = cm.getNetworkCapabilities(cm.getActiveNetwork());
        if (nc == null) return "sin red";
        if (nc.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) return "wifi";
        if (nc.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) return "datos móviles";
        return "red";
    }

    private void vigilar(Ajustes a) {
        if (vigToken == null || ultimoOk == 0) return;
        long sinVer = System.currentTimeMillis() - ultimoOk;
        String yo = a.nombre().isEmpty() ? Build.MODEL : a.nombre();
        if (avisado == 0 && sinVer >= vigMinutos * 60_000L) {
            String red = porDonde();
            String causa = red.equals("wifi") ? "el wifi funciona pero el servidor no contesta: ¿se apagó, se fue la luz o se detuvo el servicio?"
                    : red.equals("datos móviles") ? "no hay wifi: puede que se haya ido la luz o se cayera el router"
                    : "este teléfono tampoco tiene red";
            if (telegram(String.format("Crewdeck (%s) no responde desde hace %d min: %s. Te avisa %s (Android, por %s).", vigServidor, sinVer / 60_000, causa, yo, red)))
                avisado = System.currentTimeMillis();
        } else if (avisado != 0 && sinVer < 60_000) {
            long caido = (System.currentTimeMillis() - avisado) / 60_000 + vigMinutos;
            telegram(String.format("Crewdeck (%s) vuelve a responder (estuvo caído unos %d min). Te avisa %s.", vigServidor, caido, yo));
            avisado = 0;
        }
    }

    private boolean telegram(String texto) {
        boolean alguno = false;
        for (long chat : vigChats) {
            try {
                JSONObject c = new JSONObject().put("chat_id", chat).put("text", texto);
                if (Red.pedir("POST", "https://api.telegram.org/bot" + vigToken + "/sendMessage", null, c, 20).bien()) alguno = true;
            } catch (Exception ignorar) { }
        }
        return alguno;
    }
}
