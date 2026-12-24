package app.crewdeck;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ApplicationInfo;
import android.content.pm.ServiceInfo;
import android.net.wifi.WifiManager;
import android.os.BatteryManager;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.os.StatFs;
import android.system.Os;
import android.system.OsConstants;
import android.util.Log;

import org.json.JSONObject;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayDeque;
import java.util.Arrays;
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.TimeUnit;

/**
 * Crewdeck Lite (PLAN-FASE5, parte 3): el núcleo de Crewdeck dentro del Alpine de la app, como servidor de la casa.
 * Lo enciende, lo vigila cada 5 s, lo relanza si cae (hasta 3 veces en 10 min; después se queda en error con su registro),
 * lo detiene para cuidar el teléfono (`Cuidado`) y, cuando ya hay administrador, vincula el teléfono consigo mismo
 * («Este teléfono») para que sus medidas y sus apps salgan en el panel. Para detenerlo se manda SIGTERM al núcleo, no a
 * PRoot, para que cierre bien su base de datos.
 */
public class Servidor extends Service {
    static final String CANAL = "servidor", DIRECCION = "http://127.0.0.1:8080";
    /** El agente de equipo ya se arrancó en esta vida del servicio. */
    private volatile boolean agenteEnMarcha;
    static final int PUERTO = 8080, AVISO = 3;
    static final long LIBRE_MIN = 3L << 30;
    private static final String DETENER = "detener", REINICIAR = "reiniciar", REINTENTAR = "reintentar";
    private static final long CADA_MS = 5_000, CAIDAS_MS = 10 * 60_000, REGISTRO_MAX = 2 << 20;

    /** Lo que se ve en la app (la web no puede decirlo si el núcleo no está). */
    static volatile String estado = "Apagado";
    static volatile boolean listo = false;
    static volatile String error = null;
    static volatile boolean enMarcha = false;
    /** Pasando a una computadora (L4): su dirección mientras se espera a que termine de restaurar. */
    static volatile String traspasoA = null;
    static volatile String avisoTraspaso = null;

    private volatile boolean seguir = true, reiniciar = false, reintentar = false;
    private final Object despertador = new Object();
    private Thread hilo;
    private PowerManager.WakeLock wl;
    private WifiManager.WifiLock wifi;
    private File lite, datos, registro, pid;
    private Process p;

    static void arrancar(Context c) {
        new Ajustes(c).ponerServidorActivo(true);
        c.startForegroundService(new Intent(c, Servidor.class));
    }

    /** Detenerlo a propósito: no vuelve al encender el teléfono. */
    static void detener(Context c) {
        new Ajustes(c).ponerServidorActivo(false);
        if (enMarcha) c.startService(new Intent(c, Servidor.class).setAction(DETENER));
    }

    /** Volver a lanzarlo (al abrirlo a la red de casa, o tras un error). */
    static void reiniciar(Context c) {
        c.startForegroundService(new Intent(c, Servidor.class).setAction(REINICIAR));
    }

    static void reintentar(Context c) {
        c.startForegroundService(new Intent(c, Servidor.class).setAction(REINTENTAR));
    }

    /**
     * Vuelta atrás (L4): se da de baja en la computadora y el teléfono vuelve a ser el servidor con sus datos de antes y
     * su vínculo consigo mismo. Hace red: no llamarlo desde el hilo principal.
     */
    static void volver(Context c) {
        Ajustes a = new Ajustes(c);
        String servidor = a.servidor(), token = a.token();
        if (!servidor.isEmpty() && !servidor.equals(DIRECCION)) Red.pedir("POST", servidor + "/api/equipo-agente/baja", token, new JSONObject(), 15);
        c.stopService(new Intent(c, Agente.class));
        a.olvidar();
        a.recuperarVinculoLocal(DIRECCION);
        a.ponerLite(true);
        a.ponerPanel(DIRECCION);
        avisoTraspaso = null;
        arrancar(c);
        if (a.vinculado()) Agente.arrancar(c);
    }

    // ---------- Lo que la app pregunta sin el servicio ----------

    static File carpeta(Context c) { return new File(c.getFilesDir(), "lite"); }
    static File datos(Context c) { return new File(carpeta(c), "datos"); }

    /** El código de primer arranque, mientras no haya administrador (lo deja el núcleo en su carpeta de datos). */
    static String codigoPrimerArranque(Context c) {
        try { return new String(Files.readAllBytes(new File(datos(c), "primer-arranque").toPath()), StandardCharsets.UTF_8).trim(); } catch (IOException e) { return ""; }
    }

    /** ¿Ya se hizo el primer arranque? (Hay datos y ya no queda código.) */
    static boolean conCuenta(Context c) {
        File d = datos(c);
        return new File(d, "crewdeck.db").exists() && !new File(d, "primer-arranque").exists();
    }

    /**
     * El núcleo para este teléfono: va en el APK como biblioteca (`libcrewdeck.so`), porque Android solo deja lanzar
     * programas de la carpeta de bibliotecas y así se actualiza con la app. En una APK de depuración sin núcleo dentro
     * sirve el que deje la prueba en `files/lite/crewdeck-prueba`.
     */
    static File nucleo(Context c) {
        File f = new File(c.getApplicationInfo().nativeLibraryDir, "libcrewdeck.so");
        if (f.canExecute()) return f;
        File prueba = new File(carpeta(c), "crewdeck-prueba");
        boolean depuracion = (c.getApplicationInfo().flags & ApplicationInfo.FLAG_DEBUGGABLE) != 0;
        return depuracion && prueba.isFile() ? prueba : null;
    }

    /** Por qué este teléfono no puede ser el servidor, o null si puede. */
    static String noApto(Context c) {
        String no = new Motor(c).noApto();
        if (no != null) return no;
        if (nucleo(c) == null) return "Esta versión de Crewdeck no trae el servidor para este teléfono.";
        // Lo que ya ocupa Crewdeck cuenta como libre: volver a encenderlo no pide más espacio.
        StatFs fs = new StatFs(c.getFilesDir().getPath());
        if (!new File(carpeta(c), "datos").isDirectory() && fs.getAvailableBytes() < LIBRE_MIN)
            return "Hacen falta 3 GB libres en el teléfono y hay " + fs.getAvailableBytes() / (1 << 20) / 1024.0f + " GB. Libera espacio y vuelve a intentarlo.";
        return null;
    }

    // ---------- El servicio ----------

    @Override
    public IBinder onBind(Intent i) { return null; }

    @Override
    public void onCreate() {
        Idioma.iniciar(this);
        super.onCreate();
        enMarcha = true;
        getSystemService(NotificationManager.class).createNotificationChannel(new NotificationChannel(CANAL, Idioma.t("Crewdeck servidor"), NotificationManager.IMPORTANCE_LOW));
        Notification n = aviso("Encendiendo Crewdeck");
        // «Uso especial»: es el servidor de la casa y tiene que seguir con la pantalla apagada.
        if (Build.VERSION.SDK_INT >= 34) startForeground(AVISO, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        else startForeground(AVISO, n);
        wl = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "crewdeck:servidor");
        wl.acquire();
        lite = carpeta(this);
        datos = datos(this);
        registro = new File(lite, "registro.txt");
        pid = new File(lite, "pid");
        hilo = new Thread(this::bucle, "servidor");
        hilo.start();
    }

    @Override
    public int onStartCommand(Intent i, int f, int id) {
        String que = i == null ? null : i.getAction();
        if (DETENER.equals(que)) seguir = false;
        else if (REINICIAR.equals(que)) reiniciar = true;
        else if (REINTENTAR.equals(que)) reintentar = true;
        despertar();
        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        seguir = false;
        despertar();
        // El hilo apaga el núcleo con SIGTERM; se le da un momento antes de soltar el servicio.
        if (hilo != null) try { hilo.join(12_000); } catch (InterruptedException ignorar) { }
        soltarWifi();
        if (wl != null && wl.isHeld()) wl.release();
        listo = false;
        estado = "Apagado";
        enMarcha = false;
        Log.i("Crewdeck", "servidor: apagado");
        super.onDestroy();
    }

    private void despertar() {
        synchronized (despertador) { despertador.notifyAll(); }
    }

    private void esperar(long ms) {
        synchronized (despertador) {
            if (seguir && !reiniciar && !reintentar) try { despertador.wait(ms); } catch (InterruptedException ignorar) { }
        }
    }

    private void poner(String e) {
        if (e.equals(estado)) return;
        estado = e;
        Log.i("Crewdeck", "servidor: " + e);
        getSystemService(NotificationManager.class).notify(AVISO, aviso(e));
    }

    private Notification aviso(String texto) {
        Intent abrir = new Intent(this, Principal.class);
        return new Notification.Builder(this, CANAL)
                .setSmallIcon(R.drawable.icono)
                .setContentTitle(Idioma.t("Crewdeck: este teléfono es tu servidor"))
                .setContentText(Idioma.t(texto))
                .setOngoing(true)
                .setContentIntent(PendingIntent.getActivity(this, 0, abrir, PendingIntent.FLAG_IMMUTABLE))
                .build();
    }

    private void bucle() {
        Motor m = new Motor(this);
        Cuidado cuidado = new Cuidado();
        ArrayDeque<Long> caidas = new ArrayDeque<>();
        int sinRespuesta = 0;
        boolean preparado = false;
        try {
            while (seguir) {
                if (reintentar) { reintentar = false; caidas.clear(); error = null; }
                if (reiniciar) { reiniciar = false; apagar(); }
                if (!preparado && error == null) try {
                    preparar(m);
                    pararViejo();
                    preparado = true;
                } catch (Exception e) {
                    // Sin red la primera vez, sin espacio…: se queda en error hasta «Reintentar».
                    error = "No se pudo preparar Crewdeck: " + e.getMessage();
                }
                String motivo = cuidar(cuidado);
                if (error != null) {
                    poner(error);
                } else if (motivo != null) {
                    apagar();
                    listo = false;
                    poner("Detenido para cuidar el teléfono. " + motivo);
                } else if (!vivo()) {
                    // Se cerró sin que nadie lo pidiera: cuenta como caída.
                    if (p != null && caida(caidas)) continue;
                    try { encender(m); } catch (IOException e) { error = "No se pudo encender Crewdeck: " + e.getMessage(); continue; }
                    sinRespuesta = 0;
                } else if (contesta()) {
                    sinRespuesta = 0;
                    listo = true;
                    poner(traspasoA != null ? "Pasando tus datos a la computadora: termina allí con la contraseña" : conCuenta(this) ? (new Ajustes(this).servidorRed() ? "En marcha y abierto a la red de casa" : "En marcha (solo en este teléfono)") : "Listo para el primer arranque");
                    enlazarConmigo();
                    // Si Android cerró la app (o se actualizó), el servidor vuelve pero el agente de equipo no: sin él no
                    // llegan las medidas ni las apps del teléfono. Una vez por vida del servicio basta (es START_STICKY).
                    if (!agenteEnMarcha) {
                        Ajustes aj = new Ajustes(this);
                        if (aj.vinculado() && DIRECCION.equals(aj.servidor())) { Agente.arrancar(this); agenteEnMarcha = true; }
                    }
                    if (traspaso()) { seguir = false; break; }
                } else if (++sinRespuesta >= 3) {
                    // Vivo pero 15 s sin contestar: también es una caída.
                    apagar();
                    sinRespuesta = 0;
                    if (caida(caidas)) continue;
                }
                esperar(CADA_MS);
            }
        } catch (Exception e) {
            error = "Crewdeck se detuvo: " + e.getMessage();
            poner(error);
        } finally {
            apagar();
            listo = false;
        }
        if (!seguir) {
            stopForeground(STOP_FOREGROUND_REMOVE);
            stopSelf();
        }
    }

    /** Apunta una caída; con 3 en 10 minutos deja de relanzarlo y se queda en error. */
    private boolean caida(ArrayDeque<Long> caidas) {
        long ahora = System.currentTimeMillis();
        caidas.addLast(ahora);
        while (!caidas.isEmpty() && ahora - caidas.peekFirst() > CAIDAS_MS) caidas.removeFirst();
        p = null;
        listo = false;
        if (caidas.size() < 3) return false;
        error = "Crewdeck se cerró 3 veces en 10 minutos. Mira su registro en la app.";
        return true;
    }

    /** Alpine con git, curl y certificados (una sola vez). Los datos de Crewdeck van fuera de Alpine. */
    private void preparar(Motor m) throws Exception {
        String no = noApto(this);
        if (no != null) throw new IOException(no);
        if (!datos.isDirectory() && !datos.mkdirs()) throw new IOException("No se pudo crear la carpeta de datos");
        if (!m.listo()) { poner("Preparando el sistema base (la primera vez tarda un poco)"); m.preparar(); }
        File marca = new File(lite, "paquetes");
        if (!marca.isFile() || !Motor.ALPINE.equals(leer(marca))) {
            poner("Instalando lo que necesita Crewdeck (git, curl y certificados)");
            Motor.Resultado r = m.ejecutar(300, "/sbin/apk", "add", "--no-cache", "git", "curl", "ca-certificates");
            if (!r.bien()) throw new IOException("no se pudieron instalar git y curl: " + ultimas(r.salida));
            Files.write(marca.toPath(), Motor.ALPINE.getBytes(StandardCharsets.UTF_8));
        }
        // Donde se ve el núcleo dentro de Alpine (PRoot necesita que exista algo en esa ruta para enlazarlo).
        File dentro = new File(m.raiz(), "usr/local/bin/crewdeck");
        dentro.getParentFile().mkdirs();
        if (!dentro.exists()) dentro.createNewFile();
    }

    private void encender(Motor m) throws IOException {
        poner("Encendiendo Crewdeck");
        if (registro.length() > REGISTRO_MAX) registro.renameTo(new File(lite, "registro.1.txt"));
        boolean red = new Ajustes(this).servidorRed();
        Map<String, String> entorno = new HashMap<>();
        entorno.put("CREWDECK_MODO", "android");
        // El núcleo no abre a la red antes del primer arranque aunque se le pida.
        entorno.put("CREWDECK_ESCUCHA", red ? "0.0.0.0" : "127.0.0.1");
        p = m.lanzar(registro, pid, entorno, Arrays.asList(nucleo(this).getPath() + ":/usr/local/bin/crewdeck", datos.getPath() + ":/datos"),
                "/usr/local/bin/crewdeck", "servir", "--datos", "/datos", "--puerto", String.valueOf(PUERTO));
        p.getOutputStream().close();
        if (red) tomarWifi(); else soltarWifi();
        for (int i = 0; i < 120 && p.isAlive() && seguir; i++) {
            if (contesta()) return;
            try { Thread.sleep(250); } catch (InterruptedException e) { return; }
        }
    }

    private boolean vivo() { return p != null && p.isAlive(); }

    private static boolean contesta() {
        return Red.pedir("GET", DIRECCION + "/api/estado", null, null, 4).codigo == 200;
    }

    /** SIGTERM al núcleo (cierra la base de datos) y, si no termina en 10 s, SIGQUIT a PRoot. */
    private void apagar() {
        if (!vivo()) { p = null; return; }
        poner("Deteniendo Crewdeck");
        int n = pidNucleo();
        if (n > 0) try { Os.kill(n, OsConstants.SIGTERM); } catch (Exception ignorar) { }
        boolean bien = false;
        try { bien = n > 0 && p.waitFor(10, TimeUnit.SECONDS); } catch (InterruptedException ignorar) { }
        if (!bien) Motor.parar(p, pid);
        p = null;
        listo = false;
        soltarWifi();
    }

    /** Lo que quedó de una ejecución anterior de la app (si Android la cerró de golpe). */
    private void pararViejo() {
        int n = pidNucleo();
        if (n > 0) {
            try { Os.kill(n, OsConstants.SIGTERM); } catch (Exception ignorar) { }
            for (int i = 0; i < 40 && new File("/proc/" + n).exists(); i++) try { Thread.sleep(250); } catch (InterruptedException e) { break; }
        }
        Motor.pararViejo(pid);
    }

    /** El pid del núcleo (no el de PRoot): el que tiene `servir` en su orden y no es libproot. */
    static int pidNucleo() {
        File[] l = new File("/proc").listFiles();
        if (l != null) for (File f : l) try {
            if (!f.getName().matches("\\d+")) continue;
            String c = new String(Files.readAllBytes(new File(f, "cmdline").toPath()), StandardCharsets.UTF_8);
            if (c.startsWith("/usr/local/bin/crewdeck\0servir\0") && !c.contains("libproot.so")) return Integer.parseInt(f.getName());
        } catch (Exception ignorar) { }
        return -1;
    }

    private String cuidar(Cuidado c) {
        Intent b = registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
        if (b == null) return null;
        int t = b.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0);
        int nivel = b.getIntExtra(BatteryManager.EXTRA_LEVEL, -1), escala = b.getIntExtra(BatteryManager.EXTRA_SCALE, 100);
        boolean enchufado = b.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0;
        return c.motivo(System.currentTimeMillis(), t, nivel >= 0 && escala > 0 ? nivel * 100 / escala : -1, enchufado);
    }

    /**
     * Con la cuenta creada, el núcleo deja en `enlace-local` un código de un solo uso para este teléfono: la app se
     * vincula con él por 127.0.0.1 y arranca el agente de equipo (medidas y apps de servidor).
     */
    private void enlazarConmigo() {
        File f = new File(datos, "enlace-local");
        if (!f.isFile()) return;
        Ajustes a = new Ajustes(this);
        // Vinculado a otro Crewdeck: no se toca (la app solo deja uno; Principal no ofrece los dos a la vez).
        if (!a.servidor().isEmpty() && !a.servidor().equals(DIRECCION)) return;
        String codigo = leer(f);
        if (codigo.isEmpty()) return;
        try {
            Red.Respuesta r = Red.pedir("POST", DIRECCION + "/api/equipo-agente/vincular", null,
                    new JSONObject().put("codigo", codigo).put("nombre", "Este teléfono").put("version", "android-" + BuildConfigVersion.nombre(this)), 20);
            if (r.bien() && r.json != null && !r.json.optString("token").isEmpty()) {
                a.vincular(DIRECCION, r.json.optString("token"), r.json.optLong("id"), r.json.optString("nombre", "Este teléfono"), "vigilante");
                Agente.arrancar(this);
                agenteEnMarcha = true;
            }
        } catch (Exception ignorar) { }
    }

    /**
     * Pasar a una computadora (L4): el núcleo deja `datos/traspaso` con la dirección y un código de agente. Cuando la
     * computadora termina de restaurar (deja el primer arranque), el teléfono se vincula a ella, el panel pasa a ella y
     * este deja de ser el servidor. Las apps de servidor siguen encendidas. Devuelve true si ya se hizo.
     */
    private boolean traspaso() {
        File f = new File(datos, "traspaso");
        if (!f.isFile()) { traspasoA = null; return false; }
        String servidor, codigo;
        try {
            JSONObject j = new JSONObject(leer(f));
            servidor = j.getString("servidor");
            codigo = j.getString("codigo");
        } catch (Exception e) { f.renameTo(new File(datos, "traspaso.fallido")); return false; }
        if (System.currentTimeMillis() - f.lastModified() > 24 * 3600_000L) {
            f.renameTo(new File(datos, "traspaso.fallido"));
            avisoTraspaso = "La computadora no terminó de restaurar en 24 horas: este teléfono sigue siendo tu servidor.";
            traspasoA = null;
            return false;
        }
        traspasoA = servidor;
        Red.Respuesta e = Red.pedir("GET", servidor + "/api/estado", null, null, 8);
        if (!e.bien() || e.json == null || e.json.optBoolean("primer_arranque", true)) return false;
        Ajustes a = new Ajustes(this);
        try {
            Red.Respuesta r = Red.pedir("POST", servidor + "/api/equipo-agente/vincular", null,
                    new JSONObject().put("codigo", codigo).put("nombre", nombreTelefono()).put("version", "android-" + BuildConfigVersion.nombre(this)), 20);
            if (!r.bien() || r.json == null || r.json.optString("token").isEmpty()) {
                f.renameTo(new File(datos, "traspaso.fallido"));
                avisoTraspaso = "Tus datos ya están en la computadora, pero no reconoció a este teléfono (" + r.error() + "). Vincúlalo desde la computadora: Equipos → Agregar.";
                traspasoA = null;
                return false;
            }
            if (DIRECCION.equals(a.servidor())) a.guardarVinculoLocal();
            a.vincular(servidor, r.json.optString("token"), r.json.optLong("id"), r.json.optString("nombre", nombreTelefono()), "vigilante");
        } catch (Exception x) { return false; }
        a.ponerPanel(servidor);
        a.ponerLite(false);
        a.ponerServidorActivo(false);
        f.renameTo(new File(datos, "traspaso.hecho"));
        avisoTraspaso = "Listo: tu Crewdeck ya vive en " + servidor + " y este teléfono es uno de sus equipos.";
        traspasoA = null;
        Log.i("Crewdeck", "servidor: pasado a " + servidor);
        // El agente vuelve a arrancar hacia la computadora; sus apps no se paran.
        stopService(new Intent(this, Agente.class));
        Agente.arrancar(this);
        return true;
    }

    private String nombreTelefono() {
        String n = android.provider.Settings.Global.getString(getContentResolver(), android.provider.Settings.Global.DEVICE_NAME);
        return n != null && !n.isEmpty() ? n : Build.MODEL;
    }

    private void tomarWifi() {
        if (wifi != null) return;
        WifiManager w = getApplicationContext().getSystemService(WifiManager.class);
        wifi = w.createWifiLock(Build.VERSION.SDK_INT >= 29 ? WifiManager.WIFI_MODE_FULL_LOW_LATENCY : WifiManager.WIFI_MODE_FULL_HIGH_PERF, "crewdeck:servidor");
        wifi.acquire();
    }

    private void soltarWifi() {
        if (wifi != null && wifi.isHeld()) wifi.release();
        wifi = null;
    }

    static String leer(File f) {
        try { return new String(Files.readAllBytes(f.toPath()), StandardCharsets.UTF_8).trim(); } catch (IOException e) { return ""; }
    }

    /** Las últimas líneas del registro (para enseñarlas en la app si algo falla). */
    static String ultimas(String s) {
        String[] l = s.trim().split("\n");
        return String.join("\n", Arrays.copyOfRange(l, Math.max(0, l.length - 12), l.length));
    }

    static String registro(Context c) {
        File f = new File(carpeta(c), "registro.txt");
        try {
            byte[] b = Files.readAllBytes(f.toPath());
            return ultimas(new String(b, Math.max(0, b.length - 8000), Math.min(b.length, 8000), StandardCharsets.UTF_8));
        } catch (IOException e) { return "(sin registro)"; }
    }
}
