package app.crewdeck.monitor;

import android.app.Activity;
import android.app.AlertDialog;
import android.media.Ringtone;
import android.media.RingtoneManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Calendar;
import java.util.Collections;
import java.util.Comparator;
import java.util.Date;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;

import static app.crewdeck.monitor.Ui.*;

/**
 * Crewdeck Monitor: el monitoreo de Crewdeck a pantalla completa en una tablet vieja (diseño de Rack, 1280×800).
 * Solo lectura. Páginas: Inicio (equipos, almacenamiento, avisos), Equipos (ficha con la CPU de la última hora) y
 * Avisos; modo noche (reloj grande) de 21:00 a 7:00 o al tocar «Noche».
 */
public class Principal extends Activity {
    private static final Locale ES = new Locale("es", "MX");
    private static final int CADA_MS = 10000, MUESTRA_CADA = 3;   // datos cada 10 s; la medida propia cada 30 s
    private Red red;
    private Medidas medidas;
    private final Handler h = new Handler(Looper.getMainLooper());

    private FrameLayout raiz, contenido, capaNoche;
    private LinearLayout riel;
    private TextView titulo, estadoCab, hora, fecha, nocheHora, nocheFecha;
    private LinearLayout nocheEquipos;

    private JSONArray equipos = new JSONArray(), avisos = new JSONArray();
    private final Set<Long> avisosVistos = new HashSet<Long>();
    private boolean primeraCarga = true;
    private String fallo = null;
    private String pagina = "inicio";
    private long eqSel = -1, histDe = -1, histCuando = 0;
    private double[] hist = new double[0];
    private int avisosSinVer = 0;
    private long ultimoToque = System.currentTimeMillis(), despiertaHasta = 0;
    private boolean nocheForzada = false;

    private volatile boolean activo;
    private Thread hilo;
    private String pantalla = "";   // "vincular", "espera" o "monitor"

    // ======================================================================
    @Override protected void onCreate(Bundle b) {
        super.onCreate(b);
        Ui.iniciar(this);
        red = new Red(this);
        medidas = new Medidas(this);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON | WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED
                | WindowManager.LayoutParams.FLAG_DISMISS_KEYGUARD | WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON);
        raiz = new FrameLayout(this); raiz.setBackgroundColor(FONDO);
        setContentView(raiz);
        if (red.vinculada()) armar(); else pantallaVincular(null);
    }

    @Override protected void onResume() {
        super.onResume(); pantallaCompleta();
        if (red.vinculada()) arrancar();
        h.removeCallbacks(reloj); h.post(reloj);
    }
    @Override protected void onPause() { super.onPause(); parar(); h.removeCallbacks(reloj); }
    @Override public void onWindowFocusChanged(boolean f) { super.onWindowFocusChanged(f); if (f) pantallaCompleta(); }
    @Override public void onBackPressed() { if (!"inicio".equals(pagina)) ir("inicio"); }

    private void pantallaCompleta() {
        int f = View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN;
        if (Build.VERSION.SDK_INT >= 19) f |= View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY;
        getWindow().getDecorView().setSystemUiVisibility(f);
    }

    @Override public boolean dispatchTouchEvent(MotionEvent e) {
        if (e.getAction() == MotionEvent.ACTION_DOWN) {
            ultimoToque = System.currentTimeMillis();
            if (capaNoche != null && capaNoche.getVisibility() == View.VISIBLE) { despiertaHasta = ultimoToque + 3 * 60000; nocheForzada = false; revisarNoche(); return true; }
        }
        return super.dispatchTouchEvent(e);
    }

    // ======================================================================
    // Bucle de datos (un hilo): monitoreo y avisos cada 10 s, historial de la ficha cada minuto, la medida propia cada 30 s.
    private void arrancar() {
        if (hilo != null) return;
        activo = true;
        hilo = new Thread(new Runnable() { public void run() { bucle(); } }, "monitor");
        hilo.start();
    }
    private void parar() { activo = false; Thread t = hilo; hilo = null; if (t != null) t.interrupt(); }
    private void despertarBucle() { Thread t = hilo; if (t != null) t.interrupt(); }

    private void bucle() {
        int vuelta = 0, rechazos = 0;
        while (activo) {
            try {
                if (vuelta++ % MUESTRA_CADA == 0) {
                    int st = red.enviarMuestra(medidas.tomar(), "android-monitor-" + version());
                    rechazos = st == 401 ? rechazos + 1 : 0;
                    if (rechazos >= 3) { sinEquipo(); return; }
                }
                if (red.prefs().getString("cookie", "").length() == 0) {
                    Red.Respuesta f = red.abrirSesion();
                    if (f != null) {
                        if (f.codigo == 401) { sinEquipo(); return; }
                        final String txt = f.error(); final boolean sinActivar = f.codigo == 403;
                        h.post(new Runnable() { public void run() { if (sinActivar) pantallaEspera(txt); else { fallo = txt; if ("monitor".equals(pantalla)) pintar(); } } });
                        dormir(sinActivar ? 15000 : CADA_MS);
                        continue;
                    }
                }
                Actualizacion.comprobar(this, red);
                Red.Respuesta m = red.get("/api/monitoreo");
                if (m.codigo == 401 || m.codigo == 403) { red.prefs().edit().remove("cookie").apply(); dormir(2000); continue; }
                if (!m.bien()) { final String txt = m.error(); h.post(new Runnable() { public void run() { fallo = txt; if ("monitor".equals(pantalla)) pintar(); } }); dormir(CADA_MS); continue; }
                Red.Respuesta a = red.get("/api/monitoreo/avisos?abiertos=true&limite=50");
                final JSONArray eq = m.json.optJSONArray("equipos") == null ? new JSONArray() : m.json.optJSONArray("equipos");
                final JSONArray av = a.bien() && a.json.optJSONArray("avisos") != null ? a.json.optJSONArray("avisos") : avisos;
                long sel = eqSel;
                double[] nuevoHist = null; long nuevoDe = -1;
                if ("equipos".equals(pagina) && sel >= 0 && (sel != histDe || System.currentTimeMillis() - histCuando > 60000)) {
                    Red.Respuesta r = red.get("/api/monitoreo/" + sel + "/historial?horas=1");
                    if (r.bien()) { nuevoHist = serie(r.json, 1); nuevoDe = sel; }
                }
                final double[] nh = nuevoHist; final long nd = nuevoDe;
                h.post(new Runnable() { public void run() {
                    fallo = null; equipos = eq; recibirAvisos(av);
                    if (nh != null) { hist = nh; histDe = nd; histCuando = System.currentTimeMillis(); }
                    if (!"monitor".equals(pantalla)) armar(); else pintar();
                } });
            } catch (Exception e) {
                if (!activo) return;
            }
            dormir(CADA_MS);
        }
    }
    private void dormir(long ms) { try { Thread.sleep(ms); } catch (InterruptedException ignorada) { } }

    private void sinEquipo() {
        red.olvidar();
        h.post(new Runnable() { public void run() { parar(); pantallaVincular("Crewdeck ya no reconoce esta tablet (la quitaron de Equipos). Vincúlala otra vez."); } });
    }

    /** Columna `col` del historial, repartida en huecos regulares (los que faltan, NaN). */
    private static double[] serie(JSONObject j, int col) {
        long paso = Math.max(1, j.optLong("paso", 30)), horas = Math.max(1, j.optLong("horas", 1));
        int n = (int) Math.max(2, horas * 3600 / paso);
        double[] v = new double[n];
        for (int i = 0; i < n; i++) v[i] = Double.NaN;
        JSONArray p = j.optJSONArray("puntos");
        if (p == null || p.length() == 0) return v;
        long fin = p.optJSONArray(p.length() - 1).optLong(0), inicio = fin - (n - 1) * paso;
        for (int i = 0; i < p.length(); i++) {
            JSONArray x = p.optJSONArray(i); if (x == null || x.isNull(col)) continue;
            int k = (int) ((x.optLong(0) - inicio) / paso);
            if (k >= 0 && k < n) v[k] = x.optDouble(col);
        }
        return v;
    }

    private void recibirAvisos(JSONArray av) {
        boolean nuevo = false;
        for (int i = 0; i < av.length(); i++) {
            JSONObject a = av.optJSONObject(i); if (a == null) continue;
            if (avisosVistos.add(a.optLong("id")) && !primeraCarga) { nuevo = true; if (!"avisos".equals(pagina)) avisosSinVer++; }
        }
        primeraCarga = false;
        avisos = av;
        if (nuevo) { despiertaHasta = System.currentTimeMillis() + 5 * 60000; nocheForzada = false; sonar(); revisarNoche(); }
        if (riel != null) pintarRiel();
    }
    private void sonar() {
        try { Ringtone r = RingtoneManager.getRingtone(this, RingtoneManager.getDefaultUri(RingtoneManager.TYPE_NOTIFICATION)); if (r != null) r.play(); } catch (Exception ignorada) { }
    }

    // ======================================================================
    // Vincular y esperar a que se active el monitor
    private LinearLayout cajaCentral(String ico, int color, String t, String texto) {
        raiz.removeAllViews(); riel = null; contenido = null; capaNoche = null;
        LinearLayout caja = columna(this); caja.setBackgroundDrawable(tarjeta()); caja.setPadding(dp(36), dp(32), dp(36), dp(32));
        if (ico == null) { ImageView logo = new ImageView(this); logo.setImageResource(R.drawable.icono); caja.addView(logo, lp(dp(64), dp(64))); }
        else { TextView logo = icono(this, ico, 34, FONDO); logo.setBackgroundDrawable(fondo(color, 18)); caja.addView(logo, lp(dp(64), dp(64))); }
        TextView tt = texto(this, t, 26, TEXTO, negrita); tt.setPadding(0, dp(18), 0, dp(6)); caja.addView(tt);
        caja.addView(texto(this, texto, 15, SUAVE, normal));
        ScrollView s = new ScrollView(this); s.setFillViewport(true);
        FrameLayout f = new FrameLayout(this); s.addView(f);
        f.addView(caja, new FrameLayout.LayoutParams(dp(560), ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER));
        ((FrameLayout.LayoutParams) caja.getLayoutParams()).setMargins(0, dp(30), 0, dp(30));
        raiz.addView(s, new FrameLayout.LayoutParams(-1, -1));
        return caja;
    }

    private void pantallaVincular(String error) {
        pantalla = "vincular"; parar();
        LinearLayout caja = cajaCentral(null, 0, "Crewdeck Monitor",
                "Muestra el monitoreo de tu Crewdeck en esta tablet. En Crewdeck: Equipos → Agregar equipo → «Con código». Escribe aquí la dirección y el código.");
        final EditText url = campo(red.servidor().replace("https://", ""), "192.168.0.108:8080", InputType.TYPE_TEXT_VARIATION_URI | InputType.TYPE_CLASS_TEXT);
        final EditText cod = campo("", "Código de Crewdeck", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        final EditText nom = campo(red.nombre().length() > 0 ? red.nombre() : "Tablet " + Build.MODEL, "Nombre de esta tablet", InputType.TYPE_CLASS_TEXT);
        caja.addView(etiqueta("Dirección de Crewdeck")); caja.addView(url, margen(lp(-1, dp(56)), 0, 6, 0, 0));
        caja.addView(etiqueta("Código")); caja.addView(cod, margen(lp(-1, dp(56)), 0, 6, 0, 0));
        caja.addView(etiqueta("Nombre en Crewdeck")); caja.addView(nom, margen(lp(-1, dp(56)), 0, 6, 0, 0));
        final TextView err = texto(this, error == null ? "" : error, 14, MAL, semi); err.setPadding(0, dp(12), 0, 0); caja.addView(err);
        View b = boton(this, I_OK, "Vincular", FONDO, AZUL, new View.OnClickListener() { public void onClick(final View v) {
            final String u = url.getText().toString(), c = cod.getText().toString(), n = nom.getText().toString().trim();
            if (u.trim().length() == 0 || c.trim().length() == 0) { err.setTextColor(MAL); err.setText("Escribe la dirección y el código que da Crewdeck."); return; }
            err.setTextColor(SUAVE); err.setText("Vinculando…"); v.setEnabled(false);
            new Thread(new Runnable() { public void run() {
                final String e = red.vincular(u, c, n.length() > 0 ? n : "Tablet " + Build.MODEL, "android-monitor-" + version());
                h.post(new Runnable() { public void run() {
                    v.setEnabled(true);
                    if (e != null) { err.setTextColor(MAL); err.setText(e); return; }
                    primeraCarga = true; avisosVistos.clear();
                    pantallaEspera("Conectando con Crewdeck…"); arrancar();
                } });
            } }).start();
        } });
        caja.addView(b, margen(lp(-1, dp(58)), 0, 18, 0, 0));
        caja.addView(pie(), margen(lp(-1, -2), 0, 16, 0, 0));
    }

    /** Vinculada, pero aún sin entrar (p. ej. falta activar el monitor en Crewdeck). */
    private void pantallaEspera(String motivo) {
        boolean sinActivar = motivo != null && motivo.toLowerCase(ES).contains("activ");
        if ("espera".equals(pantalla) && raiz.getTag() != null && raiz.getTag().equals(motivo)) return;
        pantalla = "espera"; raiz.setTag(motivo);
        LinearLayout caja = cajaCentral(sinActivar ? I_AVISO : I_DNS, sinActivar ? AVISO : AZUL,
                sinActivar ? "Falta activar el monitor" : "Conectando…",
                sinActivar ? "Esta tablet ya está vinculada como «" + red.nombre() + "». En Crewdeck, ve a Equipos y enciende «Monitor» en su tarjeta. Se abre sola en cuanto lo actives."
                        : motivo);
        TextView srv = texto(this, "Crewdeck: " + red.servidor().replace("https://", ""), 13, TENUE, semi); srv.setPadding(0, dp(14), 0, 0); caja.addView(srv);
        LinearLayout f = fila(this);
        f.addView(boton(this, I_REINICIAR, "Reintentar", FONDO, AZUL, new View.OnClickListener() { public void onClick(View v) { arrancar(); despertarBucle(); } }), margen(new LinearLayout.LayoutParams(0, dp(56), 1), 0, 0, 6, 0));
        f.addView(new Mantener(this, I_SIN_RED, "Desvincular", 0xFFFCA5A5, alfa(MAL, .12f), true, new Mantener.Accion() { public void hecha() { desvincular(); } }), margen(new LinearLayout.LayoutParams(0, dp(56), 1), 6, 0, 0, 0));
        caja.addView(f, margen(lp(-1, -2), 0, 20, 0, 0));
        TextView n = texto(this, "Desvincular: mantén pulsado 2 s.", 12, TENUE, normal); n.setPadding(0, dp(10), 0, 0); caja.addView(n);
    }

    private void desvincular() {
        parar();
        new Thread(new Runnable() { public void run() {
            red.baja(); red.olvidar();
            h.post(new Runnable() { public void run() { equipos = new JSONArray(); avisos = new JSONArray(); pantallaVincular(null); } });
        } }).start();
    }

    private TextView etiqueta(String t) { TextView v = texto(this, t, 13, SUAVE, semi); v.setPadding(0, dp(18), 0, 0); return v; }
    private EditText campo(String valor, String pista, int tipo) {
        EditText e = new EditText(this); e.setText(valor); e.setHint(pista); e.setInputType(tipo); e.setSingleLine(true);
        e.setTextColor(TEXTO); e.setHintTextColor(TENUE); e.setTypeface(semi); e.setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, 17 * Ui.d);
        e.setBackgroundDrawable(fondo(SUP2, 12)); e.setPadding(dp(14), 0, dp(14), 0); return e;
    }
    private TextView pie() { return texto(this, "Crewdeck Monitor " + version() + " · solo lectura", 11.5f, TENUE, normal); }

    // ======================================================================
    // Estructura: riel + cabecera + contenido + capa de noche
    private void armar() {
        pantalla = "monitor"; raiz.setTag(null);
        raiz.removeAllViews();
        LinearLayout todo = fila(this); todo.setGravity(Gravity.TOP);
        riel = columna(this); riel.setBackgroundColor(RIEL); riel.setGravity(Gravity.CENTER_HORIZONTAL); riel.setPadding(0, dp(18), 0, dp(18));
        ImageView logo = new ImageView(this); logo.setImageResource(R.drawable.icono);
        logo.setOnLongClickListener(new View.OnLongClickListener() { public boolean onLongClick(View v) { ajustes(); return true; } });
        riel.addView(logo, margen(lp(dp(52), dp(52)), 0, 0, 0, 14));
        todo.addView(riel, lp(dp(104), -1));
        LinearLayout main = columna(this);
        LinearLayout cabecera = fila(this); cabecera.setPadding(dp(26), 0, dp(20), 0);
        titulo = texto(this, "Inicio", 24, TEXTO, negrita); cabecera.addView(titulo);
        estadoCab = texto(this, "", 14, OK, negrita); estadoCab.setPadding(dp(13), dp(7), dp(13), dp(7)); estadoCab.setSingleLine(true); estadoCab.setEllipsize(TextUtils.TruncateAt.END);
        LinearLayout hueco = fila(this); hueco.addView(estadoCab, lp(-2, -2));
        cabecera.addView(hueco, margen(new LinearLayout.LayoutParams(0, -2, 1), 18, 0, 18, 0));
        fecha = texto(this, "", 15, SUAVE, semi); cabecera.addView(fecha, margen(lp(-2, -2), 0, 0, 20, 0));
        hora = texto(this, "", 30, TEXTO, negrita); cabecera.addView(hora);
        TextView aj = icono(this, I_AJUSTES, 24, TENUE); aj.setOnClickListener(new View.OnClickListener() { public void onClick(View v) { ajustes(); } });
        cabecera.addView(aj, margen(lp(dp(44), dp(44)), 14, 0, 0, 0));
        main.addView(cabecera, lp(-1, dp(76)));
        View sep = new View(this); sep.setBackgroundColor(LINEA); main.addView(sep, lp(-1, Math.max(1, dp(1))));
        contenido = new FrameLayout(this); main.addView(contenido, pesoV(1));
        todo.addView(main, peso(1));
        raiz.addView(todo, new FrameLayout.LayoutParams(-1, -1));
        armarNoche();
        pintarRiel(); reloj.run(); pintar();
    }

    private static final String[][] PAGINAS = { { "inicio", I_INICIO, "Inicio" }, { "equipos", I_DNS, "Equipos" }, { "avisos", I_AVISOS, "Avisos" } };

    private void pintarRiel() {
        while (riel.getChildCount() > 1) riel.removeViewAt(1);
        for (final String[] p : PAGINAS) riel.addView(botonRiel(p[1], p[2], p[0].equals(pagina), "avisos".equals(p[0]) ? avisosSinVer : 0, new View.OnClickListener() { public void onClick(View v) { ir(p[0]); } }), margen(lp(dp(84), -2), 0, 0, 0, 6));
        View hueco = new View(this); riel.addView(hueco, pesoV(1));
        riel.addView(botonRiel(I_NOCHE, "Noche", false, 0, new View.OnClickListener() { public void onClick(View v) { despiertaHasta = 0; nocheForzada = true; revisarNoche(); } }), lp(dp(84), -2));
    }
    private View botonRiel(String ico, String t, boolean act, int insignia, View.OnClickListener l) {
        FrameLayout f = new FrameLayout(this);
        LinearLayout c = columna(this); c.setGravity(Gravity.CENTER); c.setPadding(0, dp(12), 0, dp(10));
        if (act) c.setBackgroundDrawable(fondo(SUP2, 16));
        c.addView(icono(this, ico, 30, act ? AZUL : SUAVE), lp(-1, dp(34)));
        TextView tv = texto(this, t, 12, act ? TEXTO : SUAVE, semi); tv.setGravity(Gravity.CENTER); c.addView(tv, margen(lp(-1, -2), 0, 5, 0, 0));
        f.addView(c); f.setOnClickListener(l);
        if (insignia > 0) {
            TextView n = texto(this, String.valueOf(Math.min(insignia, 99)), 11.5f, 0xFFFFFFFF, negrita); n.setGravity(Gravity.CENTER); n.setBackgroundDrawable(fondo(MAL, 10));
            FrameLayout.LayoutParams p = new FrameLayout.LayoutParams(dp(22), dp(20), Gravity.TOP | Gravity.RIGHT); p.setMargins(0, dp(6), dp(14), 0); f.addView(n, p);
        }
        return f;
    }

    private void ir(String p) {
        pagina = p;
        if ("avisos".equals(p)) avisosSinVer = 0;
        if ("equipos".equals(p)) despertarBucle();   // el historial de la ficha, ya
        pintarRiel(); pintar();
    }

    // ======================================================================
    // Lectura de datos
    static double num(JSONObject o, String k) { if (o == null || o.isNull(k)) return Double.NaN; return o.optDouble(k, Double.NaN); }
    static double pctDe(double usado, double total) { return Double.isNaN(usado) || Double.isNaN(total) || total <= 0 ? Double.NaN : usado * 100 / total; }
    static String pct(double v) { return Double.isNaN(v) ? "—" : Math.round(v) + "%"; }
    static String grados(double v) { return Double.isNaN(v) ? "—" : Math.round(v) + "°"; }
    static String bytes(double b) {
        if (Double.isNaN(b)) return "—";
        String[] u = { "B", "KB", "MB", "GB", "TB", "PB" }; int i = 0;
        while (b >= 1024 && i < u.length - 1) { b /= 1024; i++; }
        return (b >= 100 || i == 0 ? String.valueOf(Math.round(b)) : String.format(ES, "%.1f", b)) + " " + u[i];
    }
    static String velocidad(double bps) { if (Double.isNaN(bps)) return "—"; double mb = bps * 8 / 1e6; return mb >= 10 ? Math.round(mb) + " Mb/s" : String.format(ES, "%.1f Mb/s", mb); }
    static String duracion(long s) { long dd = s / 86400, hh = (s % 86400) / 3600, mm = (s % 3600) / 60; return dd > 0 ? dd + " d " + hh + " h" : hh > 0 ? hh + " h " + mm + " min" : mm + " min"; }
    static String hace(long ts) {
        long s = System.currentTimeMillis() / 1000 - ts;
        if (s < 60) return "hace un momento";
        if (s < 3600) return "hace " + s / 60 + " min";
        if (s < 86400) return "hace " + s / 3600 + " h";
        return "hace " + s / 86400 + " d";
    }

    static boolean responde(JSONObject e) { return !e.isNull("responde") && e.optBoolean("responde"); }
    static boolean caido(JSONObject e) { return !e.isNull("responde") && !e.optBoolean("responde"); }
    static double cpu(JSONObject e) { return num(e, "cpu"); }
    static double ram(JSONObject e) { JSONObject r = e.optJSONObject("ram"); return pctDe(num(r, "usada"), num(r, "total")); }
    static double temp(JSONObject e) { return num(e, "temp"); }
    static JSONObject bateria(JSONObject e) { return e.optJSONObject("bateria"); }
    /** Discos de mayor a menor ocupación: {montaje, %, usado, tamaño}. */
    static List<Object[]> discos(JSONObject e) {
        List<Object[]> l = new ArrayList<Object[]>(); JSONArray a = e.optJSONArray("discos"); if (a == null) return l;
        for (int i = 0; i < a.length(); i++) { JSONObject d = a.optJSONObject(i); if (d == null) continue; double p = pctDe(num(d, "usado"), num(d, "tamano")); if (!Double.isNaN(p)) l.add(new Object[] { d.optString("montaje"), p, num(d, "usado"), num(d, "tamano"), e.optString("nombre") }); }
        Collections.sort(l, new Comparator<Object[]>() { public int compare(Object[] x, Object[] y) { return Double.compare((Double) y[1], (Double) x[1]); } });
        return l;
    }
    static double discoMax(JSONObject e) { List<Object[]> l = discos(e); return l.isEmpty() ? Double.NaN : (Double) l.get(0)[1]; }

    static int tono(double p, int base) { return Double.isNaN(p) ? TENUE : p >= 90 ? MAL : p >= 75 ? AVISO : base; }
    static int tonoTemp(double t) { return Double.isNaN(t) ? TENUE : t >= 85 ? MAL : t >= 75 ? AVISO : OK; }

    private List<JSONObject> avisosDe(JSONObject e) {
        List<JSONObject> l = new ArrayList<JSONObject>();
        for (int i = 0; i < avisos.length(); i++) { JSONObject a = avisos.optJSONObject(i); if (a != null && a.optJSONObject("equipo") != null && a.optJSONObject("equipo").optLong("id") == e.optLong("id")) l.add(a); }
        return l;
    }
    /** {texto, color} del chip de un equipo. */
    private Object[] estado(JSONObject e) {
        if (e.isNull("responde")) return new Object[] { "Sin medir", TENUE };
        if (caido(e)) return new Object[] { "Sin respuesta", MAL };
        int n = avisosDe(e).size();
        if (n > 0) return new Object[] { n == 1 ? "1 aviso" : n + " avisos", AVISO };
        return new Object[] { "OK", OK };
    }
    private String icoDe(JSONObject e) { return bateria(e) != null ? I_MOVIL : e.optBoolean("este_servidor") ? I_DNS : I_TERMINAL; }
    private int colorDe(JSONObject e) { return bateria(e) != null ? ROSA : e.optBoolean("este_servidor") ? AZUL : TURQUESA; }
    private String sub(JSONObject e, boolean conEncendido) {
        List<String> p = new ArrayList<String>();
        if (e.optBoolean("este_servidor")) p.add("Servidor"); else if (e.optLong("id") == red.equipo()) p.add("Esta tablet");
        if (e.optInt("nucleos", 0) > 0) p.add(e.optInt("nucleos") + " núcleos");
        if (conEncendido && responde(e) && !e.isNull("encendido")) p.add("encendido " + duracion(e.optLong("encendido")));
        return TextUtils.join(" · ", p);
    }

    // ======================================================================
    // Reloj, cabecera y noche
    private final Runnable reloj = new Runnable() { public void run() {
        Date ahora = new Date();
        String hh = new SimpleDateFormat("HH:mm", ES).format(ahora), ff = new SimpleDateFormat("EEEE d 'de' MMMM", ES).format(ahora);
        if (hora != null) hora.setText(hh);
        if (fecha != null) fecha.setText(ff);
        if (nocheHora != null) { nocheHora.setText(hh); nocheFecha.setText(ff); }
        revisarNoche();
        if (!"inicio".equals(pagina) && System.currentTimeMillis() - ultimoToque > 3 * 60000L) ir("inicio");
        h.removeCallbacks(this);
        h.postDelayed(this, 15000 - (System.currentTimeMillis() % 15000));
    } };

    private void pintarCabecera() {
        if (estadoCab == null) return;
        int total = equipos.length(), on = 0, caidos = 0;
        for (int i = 0; i < total; i++) { JSONObject e = equipos.optJSONObject(i); if (e == null) continue; if (responde(e)) on++; if (caido(e)) caidos++; }
        int na = avisos.length();
        String t; int c;
        if (fallo != null) { t = "Sin conexión con Crewdeck: " + fallo + ". Reintentando…"; c = MAL; }
        else if (caidos > 0) { t = (caidos == 1 ? "1 equipo no responde" : caidos + " equipos no responden") + (na > 0 ? " · " + (na == 1 ? "1 aviso" : na + " avisos") : ""); c = MAL; }
        else if (na > 0) { t = (na == 1 ? "1 aviso abierto" : na + " avisos abiertos") + " · " + on + " de " + total + " encendidos"; c = AVISO; }
        else { t = "Todo en orden · " + on + " de " + total + " encendidos"; c = OK; }
        estadoCab.setText("●  " + t); estadoCab.setTextColor(c == OK ? TEXTO : c); SpannableColor.pintarPunto(estadoCab, c);
        estadoCab.setBackgroundDrawable(fondo(alfa(c, .12f), 20));
    }

    private void armarNoche() {
        capaNoche = new FrameLayout(this); capaNoche.setBackgroundColor(0xFF000000); capaNoche.setVisibility(View.GONE);
        LinearLayout c = columna(this); c.setGravity(Gravity.CENTER_HORIZONTAL);
        nocheHora = texto(this, "", 200, 0xFF3A4250, negrita); nocheHora.setGravity(Gravity.CENTER); nocheHora.setSingleLine(true); c.addView(nocheHora, lp(-1, -2));
        nocheFecha = texto(this, "", 26, 0xFF2B323C, semi); nocheFecha.setGravity(Gravity.CENTER); c.addView(nocheFecha, margen(lp(-1, -2), 0, 10, 0, 0));
        nocheEquipos = fila(this); nocheEquipos.setGravity(Gravity.CENTER); c.addView(nocheEquipos, margen(lp(-2, -2), 0, 60, 0, 0));
        capaNoche.addView(c, new FrameLayout.LayoutParams(-1, -2, Gravity.CENTER));   // a lo ancho: con wrap_content, Android 4.4 recortaba el reloj
        TextView toca = texto(this, "Toca para despertar", 14, 0xFF232931, semi);
        capaNoche.addView(toca, new FrameLayout.LayoutParams(-2, -2, Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL));
        ((FrameLayout.LayoutParams) toca.getLayoutParams()).bottomMargin = dp(26);
        raiz.addView(capaNoche, new FrameLayout.LayoutParams(-1, -1));
    }

    private boolean esHoraDeNoche() {
        if (!red.prefs().getBoolean("noche_auto", true)) return false;
        int desde = red.prefs().getInt("noche_desde", 21), hasta = red.prefs().getInt("noche_hasta", 7);
        int hh = Calendar.getInstance().get(Calendar.HOUR_OF_DAY);
        return desde > hasta ? (hh >= desde || hh < hasta) : (hh >= desde && hh < hasta);
    }

    private void revisarNoche() {
        if (capaNoche == null) return;
        boolean ahora = System.currentTimeMillis() >= despiertaHasta && (nocheForzada || esHoraDeNoche());
        boolean antes = capaNoche.getVisibility() == View.VISIBLE;
        if (ahora != antes) {
            capaNoche.setVisibility(ahora ? View.VISIBLE : View.GONE);
            WindowManager.LayoutParams w = getWindow().getAttributes(); w.screenBrightness = ahora ? 0.02f : -1f; getWindow().setAttributes(w);
            if (!ahora) pintar();
        }
        if (ahora) pintarNoche();
    }

    private void pintarNoche() {
        nocheEquipos.removeAllViews();
        for (int i = 0; i < equipos.length(); i++) {
            JSONObject e = equipos.optJSONObject(i); if (e == null) continue;
            int c = (Integer) estado(e)[1];
            int col = c == OK ? 0xFF1F6F50 : c == AVISO ? 0xFF6B5414 : c == MAL ? 0xFF6B2020 : 0xFF2B323C;
            TextView t = texto(this, "●  " + e.optString("nombre"), 18, 0xFF3A4250, negrita);
            SpannableColor.pintarPunto(t, col);
            nocheEquipos.addView(t, margen(lp(-2, -2), 17, 0, 17, 0));
        }
    }

    // ======================================================================
    // Páginas
    private void pintar() {
        if (contenido == null) return;
        pintarCabecera();
        if (capaNoche != null && capaNoche.getVisibility() == View.VISIBLE) { pintarNoche(); return; }
        int scroll = 0;
        if (contenido.getChildCount() > 0 && contenido.getChildAt(0) instanceof ScrollView) scroll = contenido.getChildAt(0).getScrollY();
        contenido.removeAllViews();
        View v;
        if ("equipos".equals(pagina)) { titulo.setText("Equipos"); v = paginaEquipo(); }
        else if ("avisos".equals(pagina)) { titulo.setText("Avisos"); v = paginaAvisos(); }
        else { titulo.setText("Inicio"); v = paginaInicio(); }
        contenido.addView(v, new FrameLayout.LayoutParams(-1, -1));
        if (scroll > 0 && v instanceof ScrollView) { final View sv = v; final int y = scroll; sv.post(new Runnable() { public void run() { sv.scrollTo(0, y); } }); }
    }

    private LinearLayout tarj() { LinearLayout t = columna(this); t.setBackgroundDrawable(tarjeta()); t.setPadding(dp(16), dp(16), dp(16), dp(16)); return t; }

    private LinearLayout cabTarjeta(String ico, int color, String nombre, String sub) {
        LinearLayout f = fila(this);
        TextView i = icono(this, ico, 22, color); i.setBackgroundDrawable(fondo(SUP2, 12)); f.addView(i, lp(dp(38), dp(38)));
        LinearLayout c = columna(this); TextView n = texto(this, nombre, 16, TEXTO, negrita); n.setSingleLine(true); n.setEllipsize(TextUtils.TruncateAt.END); c.addView(n);
        if (sub != null && sub.length() > 0) { TextView s = texto(this, sub, 11.5f, SUAVE, normal); s.setSingleLine(true); s.setEllipsize(TextUtils.TruncateAt.END); c.addView(s, margen(lp(-2, -2), 0, 3, 0, 0)); }
        f.addView(c, margen(new LinearLayout.LayoutParams(0, -2, 1), 10, 0, 0, 0));
        return f;
    }
    private TextView tituloTarjeta(String t) { return texto(this, t, 18, TEXTO, negrita); }
    private View anillo(double v, String txt, int color, String et) { Anillo a = new Anillo(this); a.poner(v, txt, color, et); return a; }
    private View dato(String k, String v) {
        LinearLayout d = columna(this); d.setBackgroundDrawable(fondo(SUP2, 10)); d.setPadding(dp(9), dp(7), dp(9), dp(8));
        TextView kk = texto(this, k, 10.5f, TENUE, semi); kk.setSingleLine(true); d.addView(kk);
        TextView tv = texto(this, v, 13.5f, TEXTO, negrita); tv.setSingleLine(true); tv.setEllipsize(TextUtils.TruncateAt.END); d.addView(tv, margen(lp(-2, -2), 0, 3, 0, 0)); return d;
    }
    private View datoGrande(String k, String v) {
        LinearLayout d = columna(this); d.setBackgroundDrawable(fondo(SUP2, 12)); d.setPadding(dp(12), dp(10), dp(12), dp(11));
        TextView kk = texto(this, k, 12, TENUE, semi); kk.setSingleLine(true); d.addView(kk);
        TextView vv = texto(this, v, 17, TEXTO, negrita); vv.setSingleLine(true); vv.setEllipsize(TextUtils.TruncateAt.END); d.addView(vv, margen(lp(-2, -2), 0, 4, 0, 0)); return d;
    }
    private TextView vacio(String t) { TextView v = texto(this, t, 14, TENUE, semi); v.setPadding(0, dp(18), 0, 0); return v; }

    // ---------------- Inicio ----------------
    private View paginaInicio() {
        ScrollView s = new ScrollView(this); s.setFillViewport(true);
        LinearLayout p = columna(this); p.setPadding(dp(20), dp(18), dp(20), dp(18));
        int n = equipos.length(), porFila = Math.max(1, Math.min(4, n));
        if (n == 0) {
            TextView t = texto(this, fallo != null ? "Sin conexión con Crewdeck. Reintentando…" : "Cargando el monitoreo…", 18, SUAVE, semi); t.setGravity(Gravity.CENTER);
            p.addView(t, lp(-1, dp(262)));
        }
        for (int i = 0; i < n; i += porFila) {
            LinearLayout f = fila(this); f.setGravity(Gravity.TOP);
            for (int k = 0; k < porFila; k++) {
                JSONObject e = i + k < n ? equipos.optJSONObject(i + k) : null;
                View v = e == null ? new View(this) : tarjetaEquipo(e);
                f.addView(v, margen(new LinearLayout.LayoutParams(0, dp(262), 1), k == 0 ? 0 : 7, 0, k == porFila - 1 ? 0 : 7, 0));
            }
            p.addView(f, margen(lp(-1, -2), 0, i == 0 ? 0 : 14, 0, 0));
        }
        LinearLayout abajo = fila(this); abajo.setGravity(Gravity.TOP);
        abajo.addView(tarjetaAlmacenamiento(), margen(new LinearLayout.LayoutParams(0, -1, 3), 0, 0, 7, 0));
        abajo.addView(tarjetaAvisos(5), margen(new LinearLayout.LayoutParams(0, -1, 2), 7, 0, 0, 0));
        p.addView(abajo, margen(new LinearLayout.LayoutParams(-1, 0, 1), 0, 14, 0, 0));
        ((LinearLayout.LayoutParams) abajo.getLayoutParams()).height = n > 4 ? dp(330) : 0;
        if (n <= 4) abajo.setMinimumHeight(dp(300));
        s.addView(p); return s;
    }

    private View tarjetaEquipo(final JSONObject e) {
        LinearLayout t = tarj(); t.setPadding(dp(14), dp(14), dp(14), dp(14));
        t.addView(cabTarjeta(icoDe(e), colorDe(e), e.optString("nombre"), sub(e, false)));
        Object[] est = estado(e);
        LinearLayout ch = fila(this); ch.addView(chip(this, (String) est[0], (Integer) est[1])); t.addView(ch, margen(lp(-1, -2), 0, 10, 0, 0));
        if (caido(e)) {
            LinearLayout c = columna(this); c.setGravity(Gravity.CENTER);
            c.addView(icono(this, I_SIN_RED, 40, TENUE));
            long ok = e.isNull("ultimo_ok") ? 0 : e.optLong("ultimo_ok");
            TextView x = texto(this, ok > 0 ? "Sin respuesta desde " + hace(ok) : "Aún no ha respondido nunca", 13, SUAVE, semi); x.setGravity(Gravity.CENTER); x.setPadding(0, dp(8), 0, 0);
            c.addView(x);
            t.addView(c, margen(pesoV(1), 0, 10, 0, 0));
        } else if (e.isNull("responde")) {
            TextView x = texto(this, "La primera medida llega en un minuto.", 13, SUAVE, semi); x.setGravity(Gravity.CENTER);
            t.addView(x, margen(pesoV(1), 0, 10, 0, 0));
        } else {
            double c = cpu(e), r = ram(e), tp = temp(e), dm = discoMax(e); JSONObject b = bateria(e);
            LinearLayout an = fila(this);
            an.addView(anillo(c, pct(c), tono(c, AZUL), "CPU"), peso(1));
            an.addView(anillo(r, pct(r), tono(r, MORADO), "RAM"), peso(1));
            if (b != null) { double bp = num(b, "porcentaje"); an.addView(anillo(bp, pct(bp), bp <= 15 ? MAL : OK, b.optBoolean("enchufado") ? "Enchufada" : "Sin enchufar"), peso(1)); }
            else if (!Double.isNaN(tp)) an.addView(anillo(Math.min(100, tp), grados(tp), tonoTemp(tp), "Temp."), peso(1));
            else an.addView(anillo(dm, pct(dm), tono(dm, OK), "Disco"), peso(1));
            t.addView(an, margen(lp(-1, dp(80)), 0, 10, 0, 0));
            String[][] dd = b != null
                    ? new String[][] { { "Temp.", grados(tp) }, { "Disco", pct(dm) } }
                    : !Double.isNaN(tp) ? new String[][] { { "Disco", pct(dm) }, { "Red", "↓ " + velocidad(num(e.optJSONObject("red"), "rx_bps")) } }
                    : new String[][] { { "Encendido", e.isNull("encendido") ? "—" : duracion(e.optLong("encendido")) }, { "Red", "↓ " + velocidad(num(e.optJSONObject("red"), "rx_bps")) } };
            LinearLayout mi = fila(this);
            for (int i = 0; i < dd.length; i++) mi.addView(dato(dd[i][0], dd[i][1]), margen(new LinearLayout.LayoutParams(0, -2, 1), i == 0 ? 0 : 3, 0, i == dd.length - 1 ? 0 : 3, 0));
            t.addView(mi, margen(lp(-1, -2), 0, 10, 0, 0));
        }
        if (caido(e) || avisosDe(e).size() > 0) t.setBackgroundDrawable(conBorde((Integer) est[1]));
        t.setOnClickListener(new View.OnClickListener() { public void onClick(View v) { eqSel = e.optLong("id"); ir("equipos"); } });
        return t;
    }
    private static android.graphics.drawable.GradientDrawable conBorde(int color) {
        android.graphics.drawable.GradientDrawable g = fondo(SUP, 18); g.setStroke(dp(1), alfa(color, .55f)); return g;
    }

    private View tarjetaAlmacenamiento() {
        LinearLayout t = tarj();
        t.addView(tituloTarjeta("Almacenamiento"));
        List<Object[]> todos = new ArrayList<Object[]>();
        for (int i = 0; i < equipos.length(); i++) { JSONObject e = equipos.optJSONObject(i); if (e != null && responde(e)) todos.addAll(discos(e)); }
        Collections.sort(todos, new Comparator<Object[]>() { public int compare(Object[] x, Object[] y) { return Double.compare((Double) y[1], (Double) x[1]); } });
        if (todos.isEmpty()) t.addView(vacio("Ningún equipo informa discos todavía."));
        for (int i = 0; i < Math.min(5, todos.size()); i++) t.addView(filaDisco(todos.get(i), true), margen(lp(-1, -2), 0, 12, 0, 0));
        return t;
    }
    private View filaDisco(Object[] d, boolean conEquipo) {
        LinearLayout c = columna(this);
        LinearLayout r = fila(this);
        TextView nm = texto(this, (conEquipo ? d[4] + "  " : "") + d[0], 13.5f, TEXTO, normal); nm.setSingleLine(true); nm.setEllipsize(TextUtils.TruncateAt.END);
        r.addView(nm, new LinearLayout.LayoutParams(0, -2, 1));
        r.addView(texto(this, bytes((Double) d[2]) + " de " + bytes((Double) d[3]), 12, TENUE, normal), margen(lp(-2, -2), 8, 0, 12, 0));
        r.addView(texto(this, pct((Double) d[1]), 13.5f, TEXTO, negrita));
        c.addView(r);
        Progreso pr = new Progreso(this); pr.poner((Double) d[1], tono((Double) d[1], AZUL)); c.addView(pr, margen(lp(-1, dp(8)), 0, 6, 0, 0));
        return c;
    }

    // ---------------- Avisos ----------------
    private View tarjetaAvisos(int max) {
        LinearLayout t = tarj();
        LinearLayout c = fila(this); c.addView(tituloTarjeta("Avisos"), new LinearLayout.LayoutParams(0, -2, 1));
        if (avisos.length() > 0) c.addView(chip(this, avisos.length() + (avisos.length() == 1 ? " abierto" : " abiertos"), MAL));
        t.addView(c);
        for (int i = 0; i < Math.min(max, avisos.length()); i++) t.addView(filaAviso(avisos.optJSONObject(i), true));
        if (avisos.length() > max) { TextView m = texto(this, "y " + (avisos.length() - max) + " más", 13, AZUL, negrita); m.setPadding(0, dp(10), 0, 0); m.setOnClickListener(new View.OnClickListener() { public void onClick(View v) { ir("avisos"); } }); t.addView(m); }
        if (avisos.length() == 0) t.addView(vacio("Sin avisos abiertos. Todo tranquilo."));
        return t;
    }
    private static Object[] icoAviso(String tipo) {
        if ("sin_respuesta".equals(tipo)) return new Object[] { I_SIN_RED, MAL };
        if ("disco".equals(tipo)) return new Object[] { I_DISCO, AVISO };
        if ("cpu".equals(tipo)) return new Object[] { I_VEL, AZUL };
        if ("ram".equals(tipo)) return new Object[] { I_MEMORY, MORADO };
        if ("temp".equals(tipo)) return new Object[] { I_ERROR, MAL };
        return new Object[] { I_AVISO, AVISO };
    }
    private View filaAviso(JSONObject a, boolean conEquipo) {
        Object[] ia = icoAviso(a.optString("tipo")); int color = (Integer) ia[1];
        LinearLayout f = fila(this); f.setPadding(0, dp(11), 0, dp(11));
        TextView i = icono(this, (String) ia[0], 22, color); i.setBackgroundDrawable(fondo(alfa(color, .14f), 11)); f.addView(i, lp(dp(38), dp(38)));
        LinearLayout c = columna(this); TextView t = texto(this, a.optString("texto"), 14, TEXTO, negrita); t.setMaxLines(2); c.addView(t);
        JSONObject eq = a.optJSONObject("equipo");
        if (conEquipo && eq != null) { TextView d = texto(this, eq.optString("nombre"), 12, SUAVE, normal); d.setSingleLine(true); c.addView(d, margen(lp(-2, -2), 0, 3, 0, 0)); }
        f.addView(c, margen(new LinearLayout.LayoutParams(0, -2, 1), 12, 0, 8, 0));
        f.addView(texto(this, hace(a.optLong("empezo")), 12, TENUE, semi));
        return f;
    }
    private View paginaAvisos() {
        ScrollView s = new ScrollView(this); LinearLayout p = columna(this); p.setPadding(dp(20), dp(18), dp(20), dp(18));
        p.addView(tarjetaAvisos(50), lp(-1, -2)); s.addView(p); return s;
    }

    // ---------------- Ficha de un equipo ----------------
    private JSONObject equipoSel() {
        JSONObject primero = null;
        for (int i = 0; i < equipos.length(); i++) { JSONObject e = equipos.optJSONObject(i); if (e == null) continue; if (primero == null) primero = e; if (e.optLong("id") == eqSel) return e; }
        if (primero != null) eqSel = primero.optLong("id");
        return primero;
    }
    private View paginaEquipo() {
        LinearLayout p = columna(this); p.setPadding(dp(20), dp(14), dp(20), dp(18));
        final JSONObject e = equipoSel();
        HorizontalScrollView hs = new HorizontalScrollView(this); hs.setHorizontalScrollBarEnabled(false);
        LinearLayout sel = fila(this);
        for (int i = 0; i < equipos.length(); i++) {
            final JSONObject x = equipos.optJSONObject(i); if (x == null) continue;
            boolean act = e != null && x.optLong("id") == e.optLong("id");
            TextView b = texto(this, "●  " + x.optString("nombre"), 14, act ? TEXTO : SUAVE, negrita); SpannableColor.pintarPunto(b, (Integer) estado(x)[1]);
            b.setBackgroundDrawable(fondo(act ? SUP2 : SUP, 14)); b.setPadding(dp(16), dp(11), dp(16), dp(11));
            b.setOnClickListener(new View.OnClickListener() { public void onClick(View v) { eqSel = x.optLong("id"); hist = new double[0]; pintar(); despertarBucle(); } });
            sel.addView(b, margen(lp(-2, -2), 0, 0, 8, 0));
        }
        hs.addView(sel); p.addView(hs, lp(-1, -2));
        if (e == null) { p.addView(vacio("Sin equipos.")); return p; }
        LinearLayout cuerpo = fila(this); cuerpo.setGravity(Gravity.TOP);
        LinearLayout izq = columna(this);
        if (responde(e)) {
            LinearLayout cpu = tarj();
            LinearLayout cc = fila(this); cc.addView(texto(this, "CPU · última hora", 16, TEXTO, negrita), new LinearLayout.LayoutParams(0, -2, 1));
            double cv = cpu(e);
            cc.addView(texto(this, "ahora " + pct(cv) + (e.isNull("carga") ? "" : " · carga " + String.format(ES, "%.2f", e.optDouble("carga"))), 12.5f, SUAVE, normal));
            cpu.addView(cc);
            Historial hv = new Historial(this); hv.poner(histDe == e.optLong("id") ? hist : new double[0], tono(cv, AZUL));
            cpu.addView(hv, margen(lp(-1, dp(110)), 0, 12, 0, 0));
            JSONObject ram = e.optJSONObject("ram"), rd = e.optJSONObject("red"), b = bateria(e);
            String[][] ds = {
                { "RAM", bytes(num(ram, "usada")) + " / " + bytes(num(ram, "total")) },
                b != null ? new String[] { "Batería", pct(num(b, "porcentaje")) + (b.optBoolean("enchufado") ? " · enchufada" : "") } : new String[] { "Temperatura", grados(temp(e)) },
                { "Encendido", e.isNull("encendido") ? "—" : duracion(e.optLong("encendido")) },
                { "Red", "↓ " + velocidad(num(rd, "rx_bps")) + "  ↑ " + velocidad(num(rd, "tx_bps")) } };
            LinearLayout d4 = fila(this);
            for (int i = 0; i < ds.length; i++) d4.addView(datoGrande(ds[i][0], ds[i][1]), margen(new LinearLayout.LayoutParams(0, -2, i == 3 ? 1.4f : 1), i == 0 ? 0 : 5, 0, i == 3 ? 0 : 5, 0));
            cpu.addView(d4, margen(lp(-1, -2), 0, 14, 0, 0));
            izq.addView(cpu, lp(-1, -2));
            LinearLayout dis = tarj(); dis.addView(texto(this, "Discos", 16, TEXTO, negrita));
            List<Object[]> l = discos(e);
            if (l.isEmpty()) dis.addView(vacio("No informa discos."));
            for (int i = 0; i < Math.min(4, l.size()); i++) dis.addView(filaDisco(l.get(i), false), margen(lp(-1, -2), 0, 12, 0, 0));
            izq.addView(dis, margen(pesoV(1), 0, 14, 0, 0));
        } else {
            LinearLayout t = tarj(); t.setGravity(Gravity.CENTER);
            t.addView(icono(this, caido(e) ? I_SIN_RED : I_DNS, 64, TENUE));
            long ok = e.isNull("ultimo_ok") ? 0 : e.optLong("ultimo_ok");
            TextView tx = texto(this, e.isNull("responde") ? e.optString("nombre") + ": la primera medida llega en un minuto" : e.optString("nombre") + " no responde", 20, SUAVE, negrita); tx.setGravity(Gravity.CENTER); tx.setPadding(0, dp(12), 0, 0); t.addView(tx);
            if (ok > 0) t.addView(texto(this, "Última respuesta " + hace(ok), 13, TENUE, normal));
            if (e.optString("error").length() > 0 && !e.isNull("error")) { TextView er = texto(this, e.optString("error"), 13, TENUE, normal); er.setGravity(Gravity.CENTER); er.setPadding(0, dp(6), 0, 0); t.addView(er); }
            izq.addView(t, pesoV(1));
        }
        cuerpo.addView(izq, new LinearLayout.LayoutParams(0, -1, 1));
        cuerpo.addView(columnaDatos(e), margen(new LinearLayout.LayoutParams(dp(330), -1), 14, 0, 0, 0));
        p.addView(cuerpo, margen(pesoV(1), 0, 14, 0, 0));
        return p;
    }

    private View columnaDatos(JSONObject e) {
        LinearLayout t = tarj();
        t.addView(cabTarjeta(icoDe(e), colorDe(e), e.optString("nombre"), sub(e, true)));
        Object[] est = estado(e);
        LinearLayout ch = fila(this); ch.addView(chip(this, (String) est[0], (Integer) est[1])); t.addView(ch, margen(lp(-1, -2), 0, 10, 0, 4));
        List<JSONObject> av = avisosDe(e);
        ScrollView s = new ScrollView(this); LinearLayout l = columna(this);
        if (av.isEmpty()) l.addView(vacio("Sin avisos abiertos en este equipo."));
        for (JSONObject a : av) l.addView(filaAviso(a, false));
        s.addView(l); t.addView(s, pesoV(1));
        TextView n = texto(this, "Solo lectura: desde este monitor no se puede cambiar nada.", 12, TENUE, normal); n.setPadding(0, dp(10), 0, 0); t.addView(n);
        return t;
    }

    // ---------------- Ajustes ----------------
    private void ajustes() {
        LinearLayout c = columna(this); c.setPadding(dp(26), dp(22), dp(26), dp(22)); c.setBackgroundColor(SUP);
        c.addView(texto(this, "Ajustes del monitor", 20, TEXTO, negrita));
        c.addView(texto(this, "Crewdeck: " + red.servidor().replace("https://", "") + (fallo == null ? " · conectado" : " · sin conexión"), 13, SUAVE, normal), margen(lp(-1, -2), 0, 8, 0, 0));
        c.addView(texto(this, "Esta tablet: «" + red.nombre() + "»", 13, SUAVE, normal), margen(lp(-1, -2), 0, 4, 0, 0));
        String hu = red.huella();
        if (hu.length() > 0) { TextView x = texto(this, "Huella del certificado: " + hu.substring(8, Math.min(hu.length(), 24)) + "…", 12, TENUE, normal); c.addView(x, margen(lp(-1, -2), 0, 4, 0, 0)); }
        final boolean auto = red.prefs().getBoolean("noche_auto", true);
        final AlertDialog[] dl = new AlertDialog[1];
        c.addView(boton(this, I_NOCHE, auto ? "Modo noche automático: sí (21:00 a 7:00)" : "Modo noche automático: no", TEXTO, SUP2, new View.OnClickListener() { public void onClick(View v) {
            red.prefs().edit().putBoolean("noche_auto", !auto).apply(); dl[0].dismiss(); revisarNoche(); } }), margen(lp(-1, dp(56)), 0, 18, 0, 0));
        LinearLayout f = fila(this);
        f.addView(boton(this, I_OK, "Cerrar", FONDO, AZUL, new View.OnClickListener() { public void onClick(View v) { dl[0].dismiss(); } }), margen(new LinearLayout.LayoutParams(0, dp(56), 1), 0, 0, 6, 0));
        f.addView(new Mantener(this, I_SIN_RED, "Desvincular", 0xFFFCA5A5, alfa(MAL, .12f), true, new Mantener.Accion() { public void hecha() { dl[0].dismiss(); desvincular(); } }), margen(new LinearLayout.LayoutParams(0, dp(56), 1), 6, 0, 0, 0));
        c.addView(f, margen(lp(-1, -2), 0, 10, 0, 0));
        TextView ver = texto(this, "Crewdeck Monitor " + version() + " · Desvincular: mantén pulsado 2 s · también se abre manteniendo el logo", 11.5f, TENUE, normal); ver.setPadding(0, dp(14), 0, 0); c.addView(ver);
        dl[0] = new AlertDialog.Builder(this).setView(c).create(); dl[0].show();
        dl[0].getWindow().setLayout(dp(620), ViewGroup.LayoutParams.WRAP_CONTENT);
    }
    private String version() { try { return getPackageManager().getPackageInfo(getPackageName(), 0).versionName; } catch (Exception e) { return ""; } }
}
