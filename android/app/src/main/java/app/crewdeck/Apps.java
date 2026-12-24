package app.crewdeck;

import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.net.ConnectivityManager;
import android.net.NetworkCapabilities;
import android.os.BatteryManager;
import android.os.SystemClock;
import android.provider.Settings;
import android.system.Os;
import android.system.OsConstants;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.RandomAccessFile;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;

/**
 * Apps de servidor del teléfono (fase 5, Android parte 2, B2). Crewdeck solo manda el id de una app de `apps.json` y sus
 * opciones; qué se instala y qué se ejecuta lo dice ese archivo, que va en el APK. Aquí se vuelve a validar todo.
 *
 * Dos hilos: `obras` instala, actualiza y quita (puede tardar minutos) y `vigia` revisa cada 5 s: enciende lo que debe
 * estar encendido, relanza lo que se cae y pausa por temperatura, enchufe o datos móviles.
 */
final class Apps {
    static final Set<String> ORDENES = new HashSet<>(Arrays.asList("app_instalar", "app_encender", "app_apagar", "app_reiniciar",
            "app_actualizar", "app_cambiar", "app_quitar", "app_registro", "apps_limites", "apps_quitar_todo"));
    private static final int MAX_ENCENDIDAS = 3, MAX_CAIDAS = 3, REGISTRO_MAX = 1 << 20;
    private static final long LIBRE_MINIMO = 2L << 30, VENTANA_CAIDAS = 600_000, ARRANQUE_MS = 60_000, MEDIR_DISCO_MS = 600_000;

    /** Orden rechazada: su texto llega tal cual a la pantalla de Crewdeck. */
    static final class No extends Exception {
        No(String m) { super(m); }
    }

    private static final class App {
        final String id;
        int puerto;
        boolean alArrancar, querida, instalada;
        String version = "", secretos = "", error, tarea, fase;
        JSONObject opciones = new JSONObject();
        java.lang.Process p;
        boolean lista;
        long desde, esperaPuerto, ocupa;
        final ArrayDeque<Long> caidas = new ArrayDeque<>();
        App(String id) { this.id = id; }
    }

    private final Context c;
    private final Runnable cambio;
    private final Motor motor;
    private final File carpeta;
    private final SharedPreferences pref;
    private final Map<String, JSONObject> lista = new LinkedHashMap<>();
    private final Map<String, App> apps = new LinkedHashMap<>();
    private final ExecutorService obras = Executors.newSingleThreadExecutor();
    private final ScheduledExecutorService vigia = Executors.newSingleThreadScheduledExecutor();
    private JSONObject limites = new JSONObject();
    private String motorError, pausa, visto = "";
    private boolean preparando, quitandoTodo, cerrado;
    private long discoMedido, motorOcupa;
    private final Pausa cuidado = new Pausa();

    Apps(Context c, Runnable cambio) {
        this.c = c.getApplicationContext();
        this.cambio = cambio;
        motor = new Motor(c);
        carpeta = new File(c.getFilesDir(), "apps");
        pref = c.getSharedPreferences("apps", Context.MODE_PRIVATE);
        cargar();
        vigia.scheduleWithFixedDelay(this::revisar, 1, 5, TimeUnit.SECONDS);
    }

    /** Al cerrarse el servicio se paran todas; `querida` no cambia, así que vuelven con él. */
    void cerrar() {
        obras.shutdownNow();
        vigia.shutdownNow();
        new Thread(() -> {
            synchronized (this) {
                cerrado = true;
                for (App a : apps.values()) parar(a);
            }
        }, "cerrar-apps").start();
    }

    // ---------- Guardado ----------

    private void cargar() {
        try {
            try (InputStream i = c.getAssets().open("apps.json")) {
                ByteArrayOutputStream o = new ByteArrayOutputStream();
                byte[] b = new byte[8192];
                int n;
                while ((n = i.read(b)) > 0) o.write(b, 0, n);
                JSONArray l = new JSONObject(o.toString("UTF-8")).getJSONArray("apps");
                for (int k = 0; k < l.length(); k++) lista.put(l.getJSONObject(k).getString("id"), l.getJSONObject(k));
            }
            limites = new JSONObject(pref.getString("limites", "{}"));
            // Tras reiniciar el teléfono solo vuelven las de «al arrancar»; si solo se reinició Crewdeck, las que estaban.
            int arranque = Settings.Global.getInt(c.getContentResolver(), Settings.Global.BOOT_COUNT, 0);
            boolean otro = arranque != pref.getInt("arranque", -1);
            JSONArray l = new JSONArray(pref.getString("apps", "[]"));
            for (int k = 0; k < l.length(); k++) {
                JSONObject o = l.getJSONObject(k);
                App a = new App(o.getString("id"));
                if (!lista.containsKey(a.id)) continue;
                a.puerto = o.getInt("puerto");
                a.alArrancar = o.optBoolean("al_arrancar");
                a.querida = otro ? a.alArrancar : o.optBoolean("querida");
                a.instalada = o.optBoolean("instalada");
                a.version = o.optString("version");
                a.secretos = o.optString("secretos");
                a.opciones = o.optJSONObject("opciones") == null ? new JSONObject() : o.getJSONObject("opciones");
                if (!a.instalada) a.error = "La instalación se quedó a medias: enciéndela para repetirla";
                Motor.pararViejo(pid(a));
                apps.put(a.id, a);
            }
            pref.edit().putInt("arranque", arranque).apply();
            guardar();
        } catch (Exception e) {
            motorError = "No se pudo leer lo instalado (" + e.getClass().getSimpleName() + ")";
        }
    }

    private void guardar() {
        JSONArray l = new JSONArray();
        try {
            for (App a : apps.values()) l.put(new JSONObject().put("id", a.id).put("puerto", a.puerto).put("al_arrancar", a.alArrancar).put("querida", a.querida)
                    .put("instalada", a.instalada).put("version", a.version).put("secretos", a.secretos).put("opciones", a.opciones));
        } catch (JSONException ignorar) { }
        pref.edit().putString("apps", l.toString()).putString("limites", limites.toString()).commit();
    }

    private File suya(App a) { return new File(carpeta, a.id); }
    private File datos(App a) { return new File(suya(a), "datos"); }
    /** Música: la misma carpeta en todas las apps, para subirla con Dufs o Syncthing y oírla con Navidrome. */
    private File musica() { return new File(carpeta, "comun/musica"); }
    private File registro(App a) { return new File(suya(a), "registro.txt"); }
    private File pid(App a) { return new File(suya(a), "pid"); }

    // ---------- Lo que ve Crewdeck ----------

    /** El campo `apps` de la medida. Ningún secreto sale de aquí. */
    synchronized JSONObject estado() {
        JSONObject r = new JSONObject();
        try {
            String no = motor.noApto();
            r.put("apto", no == null);
            if (no != null) r.put("motivo", no);
            JSONObject m = new JSONObject().put("estado", preparando ? "preparando" : motorError != null ? "error" : motor.listo() ? "listo" : "no");
            if (motor.listo()) m.put("alpine", Motor.ALPINE).put("ocupa", motorOcupa);
            if (motorError != null) m.put("error", motorError);
            r.put("motor", m).put("libre", libre());
            r.put("limites", new JSONObject().put("temperatura_max", maxima()).put("solo_enchufado", soloEnchufado()).put("solo_wifi", soloWifi()));
            Map<Integer, List<Integer>> hijos = null;
            JSONArray l = new JSONArray();
            for (App a : apps.values()) {
                String e = estadoDe(a);
                JSONObject o = new JSONObject().put("id", a.id).put("version", a.version).put("estado", e).put("puerto", a.puerto).put("al_arrancar", a.alArrancar).put("ocupa", a.ocupa);
                String motivo = e.equals("error") ? a.error : e.equals("pausada") ? pausa : "quitar".equals(a.tarea) ? "Se está quitando" : null;
                if (motivo != null) o.put("motivo", motivo);
                if (e.equals("instalando")) o.put("progreso", new JSONObject().put("fase", a.tarea == null ? "encender" : a.fase).put("porcentaje", JSONObject.NULL));
                if (e.equals("encendida")) {
                    if (hijos == null) hijos = procesos();
                    try { o.put("memoria", memoria(Integer.parseInt(leer(pid(a)).trim()), hijos)); } catch (IOException | NumberFormatException ignorar) { }
                }
                l.put(o);
            }
            r.put("apps", l);
        } catch (JSONException ignorar) { }
        return r;
    }

    /** Hay algo a medias: conviene medir más seguido. */
    synchronized boolean ocupado() {
        if (preparando || quitandoTodo) return true;
        for (App a : apps.values()) if (a.tarea != null || estadoDe(a).equals("instalando")) return true;
        return false;
    }

    private String estadoDe(App a) {
        if ("quitar".equals(a.tarea)) return "apagada";
        if (a.tarea != null) return "instalando";
        if (a.error != null) return "error";
        if (!a.querida) return "apagada";
        if (pausa != null) return "pausada";
        return a.p != null && a.lista ? "encendida" : "instalando";
    }

    // ---------- Órdenes ----------

    /** Las largas contestan «empezado»; el avance va en la medida. */
    String ordenar(String accion, JSONObject o, byte[] clave) throws Exception {
        if (accion.equals("app_registro")) return verRegistro(una(o));
        synchronized (this) {
            if (cerrado) throw new No("Crewdeck se está cerrando en el teléfono");
            if (quitandoTodo) throw new No("Se está quitando todo: espera a que termine");
            switch (accion) {
                case "app_instalar": instalar(o, clave); break;
                case "app_cambiar": cambiar(o, clave); break;
                case "apps_limites": ponerLimites(o); break;
                case "apps_quitar_todo": quitarTodo(); break;
                default: {
                    App a = una(o);
                    if (a.tarea != null) throw new No("Espera a que termine de instalarse");
                    switch (accion) {
                        case "app_apagar": a.querida = false; a.error = a.instalada ? null : a.error; parar(a); break;
                        case "app_reiniciar": parar(a); encender(a); break;
                        case "app_encender": encender(a); break;
                        case "app_actualizar": exigirRed(); obra(a, "actualizar", () -> ponerPaquetes(a, true)); break;
                        case "app_quitar": quitar(a, o.optBoolean("borrar_datos")); break;
                        default: throw new No("orden no permitida en Android: " + accion);
                    }
                }
            }
            guardar();
        }
        vigia.execute(this::revisar);
        cambio.run();
        return "empezado";
    }

    private synchronized App una(JSONObject o) throws No {
        App a = apps.get(o.optString("app"));
        if (a == null) throw new No("Esa app no está instalada");
        return a;
    }

    private void instalar(JSONObject o, byte[] clave) throws Exception {
        String id = o.optString("app"), no = motor.noApto();
        JSONObject d = lista.get(id);
        if (d == null) throw new No("Esa app no está en la lista");
        if (no != null) throw new No(no);
        if (apps.containsKey(id)) throw new No("Esa app ya está instalada");
        App a = new App(id);
        a.puerto = puerto(o.optInt("puerto", d.getInt("puerto")), a);
        a.alArrancar = o.optBoolean("al_arrancar");
        ponerOpciones(a, o, clave, true);
        JSONObject secretos = secretos(a);
        JSONArray l = d.getJSONArray("opciones");
        for (int i = 0; i < l.length(); i++) {
            JSONObject x = l.getJSONObject(i);
            if (x.getBoolean("obligatoria") && !a.opciones.has(x.getString("id")) && !secretos.has(x.getString("id"))) throw new No("Falta «" + x.getString("nombre") + "»");
        }
        if (libre() - d.getLong("tamano") < LIBRE_MINIMO) throw new No("No hay espacio: deben quedar 2 GB libres");
        exigirRed();
        exigirHueco(a);
        a.querida = true;
        apps.put(id, a);
        obra(a, "instalar", () -> ponerPaquetes(a, false));
    }

    private void encender(App a) throws No {
        exigirHueco(a);
        if (!a.instalada) exigirRed();
        a.querida = true;
        a.error = null;
        a.caidas.clear();
        a.esperaPuerto = 0;
        if (!a.instalada) obra(a, "instalar", () -> ponerPaquetes(a, false));
    }

    private void cambiar(JSONObject o, byte[] clave) throws Exception {
        App a = una(o);
        if (a.tarea != null) throw new No("Espera a que termine de instalarse");
        int puerto = o.has("puerto") ? puerto(o.getInt("puerto"), a) : a.puerto;
        ponerOpciones(a, o, clave, false);
        JSONObject claras = o.optJSONObject("opciones");
        boolean otras = o.optJSONObject("secretos") != null || claras != null && claras.length() > 0;
        a.puerto = puerto;
        if (o.has("al_arrancar")) a.alArrancar = o.getBoolean("al_arrancar");
        if (a.instalada) a.error = null;
        a.caidas.clear();
        a.esperaPuerto = 0;
        parar(a);
        if (otras && a.instalada && lista.get(a.id).has("preparar")) {
            // Si se queda a medias no puede encenderse con la contraseña anterior: cuenta como sin terminar de instalar.
            a.instalada = false;
            obra(a, "cambiar", () -> { preparar(a); synchronized (this) { a.instalada = true; } });
        }
    }

    private void ponerLimites(JSONObject o) throws Exception {
        int t = o.getInt("temperatura_max");
        if (t < 35 || t > 50) throw new No("La temperatura va de 35 a 50");
        limites = new JSONObject().put("temperatura_max", t).put("solo_enchufado", o.optBoolean("solo_enchufado")).put("solo_wifi", o.optBoolean("solo_wifi", true));
    }

    private void quitar(App a, boolean borrarDatos) {
        a.querida = false;
        parar(a);
        obra(a, "quitar", () -> {
            if (motor.listo()) apk(a, "del");
            registro(a).delete();
            if (borrarDatos) Motor.borrar(suya(a));
            synchronized (this) { apps.remove(a.id); }
        });
    }

    private void quitarTodo() throws No {
        for (App a : apps.values()) if (a.tarea != null) throw new No("Espera a que termine de instalarse");
        for (App a : apps.values()) { a.querida = false; parar(a); }
        quitandoTodo = true;
        obras.execute(() -> {
            String mal = null;
            try { motor.quitar(); Motor.borrar(carpeta); } catch (IOException e) { mal = "No se pudo borrar todo: vuelve a intentarlo"; }
            synchronized (this) {
                quitandoTodo = false;
                motorError = mal;
                motorOcupa = 0;
                if (mal == null) apps.clear();
                guardar();
            }
            cambio.run();
        });
    }

    private void exigirRed() throws No {
        if (soloWifi() && !porWifi()) throw new No("El teléfono no está en el wifi y solo puede descargar por wifi");
    }

    private void exigirHueco(App menos) throws No {
        int n = 0;
        for (App a : apps.values()) if (a != menos && a.querida) n++;
        if (n >= MAX_ENCENDIDAS) throw new No("Ya hay " + MAX_ENCENDIDAS + " apps encendidas, el máximo: apaga una antes");
    }

    private int puerto(int n, App suya) throws No {
        if (n < 1024 || n > 65535) throw new No("El puerto va de 1024 a 65535");
        for (App a : apps.values()) if (a != suya && a.puerto == n) throw new No("El puerto " + n + " ya lo usa otra app del teléfono");
        if (n != suya.puerto && !puertoLibre(n)) throw new No("El puerto " + n + " ya está ocupado en el teléfono");
        return n;
    }

    // ---------- Opciones ----------

    private static void validar(String tipo, String nombre, String v) throws No {
        if (tipo.equals("secreto")) {
            int n = v.codePointCount(0, v.length());
            if (n < 8 || n > 64) throw new No("«" + nombre + "» debe tener de 8 a 64 caracteres");
            for (char x : v.toCharArray())
                if (Character.isWhitespace(x) || Character.isISOControl(x) || "|@:,\"'\\{}".indexOf(x) >= 0) throw new No("«" + nombre + "» no puede llevar espacios ni | @ : , \" ' \\ { }");
        } else {
            boolean bien = !v.isEmpty() && v.length() <= 32;
            for (char x : v.toCharArray()) bien &= x >= 'a' && x <= 'z' || x >= 'A' && x <= 'Z' || x >= '0' && x <= '9' || "._-".indexOf(x) >= 0;
            if (!bien) throw new No("«" + nombre + "» va con letras sin acento, números, punto, guion o guion bajo (hasta 32)");
        }
    }

    private JSONObject secretos(App a) throws JSONException {
        String s = Ajustes.abrir(a.secretos);
        return s.isEmpty() ? new JSONObject() : new JSONObject(s);
    }

    /** Añade lo que llega a lo que ya tenía. Los secretos vienen cifrados de Crewdeck y se guardan con el Keystore. */
    private void ponerOpciones(App a, JSONObject o, byte[] clave, boolean nueva) throws Exception {
        JSONObject claras = new JSONObject(a.opciones.toString()), secretas = secretos(a);
        JSONObject nuevas = o.optJSONObject("opciones"), s = o.optJSONObject("secretos");
        if (nuevas != null) unir(a, nuevas, claras, false, nueva);
        if (s != null) {
            JSONObject plano;
            try { plano = new JSONObject(Agente.abrir(clave, s.getString("nonce"), s.getString("datos"))); } catch (Exception e) { throw new No("El teléfono no pudo leer la contraseña: vuelve a vincularlo"); }
            unir(a, plano, secretas, true, nueva);
        }
        String sellado = secretas.length() == 0 ? "" : Ajustes.sellar(secretas.toString());
        if (secretas.length() > 0 && sellado.isEmpty()) throw new No("El teléfono no pudo guardar la contraseña cifrada");
        a.opciones = claras;
        a.secretos = sellado;
    }

    private void unir(App a, JSONObject de, JSONObject en, boolean secreto, boolean nueva) throws Exception {
        JSONArray l = lista.get(a.id).getJSONArray("opciones");
        for (Iterator<String> k = de.keys(); k.hasNext(); ) {
            String id = k.next();
            JSONObject x = null;
            for (int i = 0; i < l.length(); i++) if (l.getJSONObject(i).getString("id").equals(id)) x = l.getJSONObject(i);
            if (x == null || x.getString("tipo").equals("secreto") != secreto) throw new No("Hay una opción que esa app no tiene");
            if (!nueva && x.optBoolean("inicial")) throw new No("«" + x.getString("nombre") + "» solo se pone al instalar: después se cambia dentro de " + lista.get(a.id).getString("nombre"));
            validar(x.getString("tipo"), x.getString("nombre"), de.getString(id));
            en.put(id, de.getString(id));
        }
    }

    // ---------- Instalar y quitar (hilo «obras») ----------

    private interface Obra { void hacer() throws Exception; }

    private void obra(App a, String tarea, Obra o) {
        a.tarea = tarea;
        a.fase = tarea.equals("instalar") ? "descargar" : tarea.equals("cambiar") ? "encender" : "instalar";
        a.error = null;
        obras.execute(() -> {
            String mal = null;
            try {
                o.hacer();
            } catch (InterruptedException e) {
                return; // Se cierra el servicio: queda como estaba guardado.
            } catch (Exception e) {
                mal = e.getMessage() == null ? e.getClass().getSimpleName() : e.getMessage();
            }
            synchronized (this) {
                a.tarea = null;
                a.error = mal;
                a.caidas.clear();
                discoMedido = 0;
                guardar();
            }
            if (!vigia.isShutdown()) vigia.execute(this::revisar);
            cambio.run();
        });
    }

    private void ponerPaquetes(App a, boolean actualizar) throws Exception {
        if (!motor.listo()) {
            synchronized (this) { preparando = true; motorError = null; }
            cambio.run();
            String mal = null;
            try { motor.preparar(); } catch (Exception e) { mal = e.getMessage() == null ? e.getClass().getSimpleName() : e.getMessage(); }
            synchronized (this) { preparando = false; motorError = mal; }
            if (mal != null) throw new IOException("No se pudo preparar el motor: " + mal);
        }
        synchronized (this) { a.fase = "instalar"; parar(a); }
        cambio.run();
        apk(a, actualizar ? "actualizar" : "add");
        String v = delPaquete(lista.get(a.id).getJSONArray("paquetes").getString(0), "V:");
        if (v.isEmpty()) throw new IOException("Alpine no instaló el paquete");
        synchronized (this) { a.version = v; }
        // Al actualizar no se repite: pisaría la contraseña que se haya cambiado dentro de la app.
        if (!a.instalada) preparar(a);
        synchronized (this) { a.instalada = true; }
    }

    /** Lo que una app necesita antes de encenderse, p. ej. que Syncthing guarde su contraseña. Se puede repetir. */
    private void preparar(App a) throws Exception {
        JSONObject d = lista.get(a.id).optJSONObject("preparar");
        if (d == null) return;
        Map<String, String> entorno;
        String entrada;
        String[] orden;
        synchronized (this) {
            entorno = entorno(a);
            // En la orden, solo opciones claras: se ve en la lista de procesos. Los secretos, por la entrada.
            orden = orden(a, d.getJSONArray("orden"));
            entrada = rellenar(a, d.getString("entrada"), a.opciones, secretos(a));
        }
        Motor.Resultado r = motor.ejecutar(120, entorno, enlaces(a), entrada + "\n", orden);
        if (r.bien()) return;
        String[] x = r.salida.replace(entrada, "***").trim().split("\n");
        throw new IOException(r.codigo == -1 ? "No terminó de prepararse en 2 minutos" : "No se pudo preparar: " + x[x.length - 1]);
    }

    private void apk(App a, String que) throws Exception {
        List<String> l = new ArrayList<>(Arrays.asList("/sbin/apk", "--no-cache", que.equals("del") ? "del" : "add"));
        if (que.equals("actualizar")) l.add("--upgrade");
        JSONArray p = lista.get(a.id).getJSONArray("paquetes");
        for (int i = 0; i < p.length(); i++) l.add(p.getString(i));
        Motor.Resultado r = motor.ejecutar(900, l.toArray(new String[0]));
        if (r.bien()) return;
        String[] x = r.salida.trim().split("\n");
        throw new IOException(r.codigo == -1 ? "Alpine tardó más de 15 minutos" : "Alpine no pudo: " + x[x.length - 1]);
    }

    /** Un campo de un paquete en la base de datos de apk (V: versión, I: tamaño instalado). */
    private String delPaquete(String nombre, String campo) {
        for (String ruta : new String[]{"lib/apk/db/installed", "usr/lib/apk/db/installed"}) {
            try {
                boolean dentro = false;
                for (String s : leer(new File(motor.raiz(), ruta)).split("\n")) {
                    if (s.startsWith("P:")) dentro = s.substring(2).equals(nombre);
                    else if (dentro && s.startsWith(campo)) return s.substring(2).trim();
                }
            } catch (IOException ignorar) { }
        }
        return "";
    }

    // ---------- Vigía ----------

    private void revisar() {
        try {
            boolean medir;
            synchronized (this) {
                if (cerrado) return;
                pausa = motivoDePausa();
                for (App a : apps.values()) if (a.tarea == null && a.instalada) revisar(a);
                medir = SystemClock.elapsedRealtime() - discoMedido > MEDIR_DISCO_MS || discoMedido == 0;
            }
            if (medir) medirDisco();
            StringBuilder s = new StringBuilder();
            synchronized (this) { for (App a : apps.values()) s.append(a.id).append(estadoDe(a)).append(a.ocupa).append(' '); }
            if (!s.toString().equals(visto)) { visto = s.toString(); cambio.run(); }
        } catch (Exception e) {
            // Una vuelta que falla no puede parar las siguientes (el programador las cancelaría).
            android.util.Log.w("crewdeck", "apps: " + e);
        }
    }

    private void revisar(App a) {
        if (!a.querida || a.error != null || pausa != null) { if (a.p != null) parar(a); return; }
        long ahora = SystemClock.elapsedRealtime();
        if (a.p != null && !a.p.isAlive()) {
            a.p = null;
            while (!a.caidas.isEmpty() && ahora - a.caidas.peek() > VENTANA_CAIDAS) a.caidas.poll();
            a.caidas.add(ahora);
            if (a.caidas.size() > MAX_CAIDAS) { a.error = "Se cerró sola varias veces seguidas: mira su registro"; return; }
        }
        if (a.p == null) {
            // El puerto puede tardar unos segundos en soltarse tras pararla.
            if (!puertoLibre(a.puerto)) {
                if (a.esperaPuerto == 0) a.esperaPuerto = ahora;
                else if (ahora - a.esperaPuerto > 20_000) a.error = "El puerto " + a.puerto + " está ocupado en el teléfono: cámbialo";
                return;
            }
            a.esperaPuerto = 0;
            try { lanzar(a); } catch (Exception e) { a.error = "No se pudo encender: " + e.getMessage(); }
        } else if (!a.lista) {
            if (contesta(a.puerto)) a.lista = true;
            else if (ahora - a.desde > ARRANQUE_MS) { parar(a); a.error = "No contestó en su puerto en un minuto: mira su registro"; }
        } else {
            recortar(registro(a));
        }
    }

    private void lanzar(App a) throws Exception {
        Map<String, String> entorno = entorno(a);
        String[] orden = orden(a, lista.get(a.id).getJSONArray("orden"));
        a.lista = false;
        a.desde = SystemClock.elapsedRealtime();
        a.p = motor.lanzar(registro(a), pid(a), entorno, enlaces(a), orden);
        a.p.getOutputStream().close();
    }

    private List<String> enlaces(App a) throws IOException {
        File dentro = new File(datos(a), "musica");
        for (File f : new File[]{dentro, musica()}) if (!f.isDirectory() && !f.mkdirs()) throw new IOException("no se pudo crear su carpeta");
        return Arrays.asList(datos(a).getPath() + ":/datos", musica().getPath() + ":/datos/musica");
    }

    private Map<String, String> entorno(App a) throws Exception {
        JSONObject env = lista.get(a.id).getJSONObject("entorno"), secretos = secretos(a);
        Map<String, String> m = new HashMap<>();
        for (Iterator<String> k = env.keys(); k.hasNext(); ) { String n = k.next(); m.put(n, rellenar(a, env.getString(n), a.opciones, secretos)); }
        return m;
    }

    private static String[] orden(App a, JSONArray l) throws Exception {
        String[] r = new String[l.length()];
        for (int i = 0; i < r.length; i++) r[i] = rellenar(a, l.getString(i), a.opciones);
        return r;
    }

    private static String rellenar(App a, String v, JSONObject... opciones) throws Exception {
        v = v.replace("{puerto}", String.valueOf(a.puerto));
        for (JSONObject o : opciones)
            for (Iterator<String> x = o.keys(); x.hasNext(); ) { String y = x.next(); v = v.replace("{" + y + "}", o.getString(y)); }
        // Sin su contraseña (Keystore perdido, por ejemplo) no se enciende abierta a todo el wifi.
        if (v.matches(".*\\{[a-z_]+\\}.*")) throw new IOException("falta una opción: ponla en sus ajustes");
        return v;
    }

    private void parar(App a) {
        if (a.p != null) Motor.parar(a.p, pid(a));
        a.p = null;
        a.lista = false;
        pid(a).delete();
    }

    private String motivoDePausa() {
        Intent b = c.registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
        int decimas = b == null ? 0 : b.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0);
        boolean enchufado = b == null || b.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0;
        return cuidado.motivo(SystemClock.elapsedRealtime(), decimas, maxima(), enchufado, soloEnchufado(), redActiva() != null, porWifi(), soloWifi());
    }

    private int maxima() { return limites.optInt("temperatura_max", 45); }
    private boolean soloEnchufado() { return limites.optBoolean("solo_enchufado", false); }
    private boolean soloWifi() { return limites.optBoolean("solo_wifi", true); }

    private NetworkCapabilities redActiva() {
        ConnectivityManager cm = c.getSystemService(ConnectivityManager.class);
        return cm.getNetworkCapabilities(cm.getActiveNetwork());
    }

    private boolean porWifi() {
        NetworkCapabilities n = redActiva();
        return n != null && (n.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) || n.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET));
    }

    // ---------- Registro y medidas ----------

    private String verRegistro(App a) throws Exception {
        File f = registro(a);
        if (!f.exists()) return "";
        String s = cola(f, 64 << 10);
        JSONObject x;
        synchronized (this) { x = secretos(a); }
        for (Iterator<String> k = x.keys(); k.hasNext(); ) s = s.replace(x.getString(k.next()), "***");
        String[] l = s.split("\n");
        s = String.join("\n", Arrays.asList(l).subList(Math.max(0, l.length - 200), l.length));
        // Crewdeck guarda hasta 32 000 caracteres contando desde el principio: aquí se conserva el final.
        return s.length() > 31_000 ? s.substring(s.length() - 31_000) : s;
    }

    private static String cola(File f, int max) throws IOException {
        try (RandomAccessFile r = new RandomAccessFile(f, "r")) {
            long n = r.length();
            byte[] b = new byte[(int) Math.min(n, max)];
            r.seek(n - b.length);
            r.readFully(b);
            return new String(b, StandardCharsets.UTF_8);
        }
    }

    /** El programa escribe siempre al final (O_APPEND), así que se puede vaciar sin pararlo. */
    private static void recortar(File f) {
        if (f.length() <= REGISTRO_MAX) return;
        try {
            byte[] b = cola(f, 128 << 10).getBytes(StandardCharsets.UTF_8);
            try (RandomAccessFile r = new RandomAccessFile(f, "rw")) { r.setLength(0); r.write(b); }
        } catch (IOException ignorar) { }
    }

    private void medirDisco() {
        List<App> l;
        synchronized (this) { l = new ArrayList<>(apps.values()); discoMedido = SystemClock.elapsedRealtime(); }
        long m = tamano(motor.raiz());
        for (App a : l) {
            long t = tamano(datos(a));
            try { t += Long.parseLong(delPaquete(lista.get(a.id).getJSONArray("paquetes").getString(0), "I:")); } catch (Exception ignorar) { }
            synchronized (this) { a.ocupa = t; }
        }
        synchronized (this) { motorOcupa = m; }
    }

    private static long tamano(File f) {
        if (Files.isSymbolicLink(f.toPath())) return 0;
        File[] l = f.listFiles();
        if (l == null) return f.length();
        long t = 0;
        for (File x : l) t += tamano(x);
        return t;
    }

    private long libre() { return c.getFilesDir().getUsableSpace(); }

    private static boolean puertoLibre(int n) {
        try (ServerSocket s = new ServerSocket()) { s.bind(new InetSocketAddress("0.0.0.0", n)); return true; } catch (IOException e) { return false; }
    }

    private static boolean contesta(int n) {
        try (Socket s = new Socket()) { s.connect(new InetSocketAddress("127.0.0.1", n), 500); return true; } catch (IOException e) { return false; }
    }

    private static String leer(File f) throws IOException { return new String(Files.readAllBytes(f.toPath()), StandardCharsets.UTF_8); }

    /** Hijos de cada proceso. Android solo enseña los de esta app. */
    private static Map<Integer, List<Integer>> procesos() {
        Map<Integer, List<Integer>> m = new HashMap<>();
        String[] l = new File("/proc").list();
        if (l != null) for (String s : l) {
            if (!Character.isDigit(s.charAt(0))) continue;
            try {
                String t = leer(new File("/proc/" + s + "/stat"));
                int padre = Integer.parseInt(t.substring(t.lastIndexOf(')') + 2).split(" ")[1]);
                m.computeIfAbsent(padre, k -> new ArrayList<>()).add(Integer.parseInt(s));
            } catch (IOException | RuntimeException ignorar) { }
        }
        return m;
    }

    private static long memoria(int pid, Map<Integer, List<Integer>> hijos) {
        long t = 0;
        try { t = Long.parseLong(leer(new File("/proc/" + pid + "/statm")).split(" ")[1]) * Os.sysconf(OsConstants._SC_PAGESIZE); } catch (IOException | RuntimeException ignorar) { }
        for (int h : hijos.getOrDefault(pid, new ArrayList<>())) t += memoria(h, hijos);
        return t;
    }
}
