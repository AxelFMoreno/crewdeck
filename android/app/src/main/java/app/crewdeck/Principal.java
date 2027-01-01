package app.crewdeck;

import android.app.Activity;
import android.content.Intent;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.provider.Settings;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.provider.MediaStore;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.Toast;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/**
 * Pantalla de la app: vincular con un Crewdeck (sola, si la instaló el servidor por ADB con los datos en el intent,
 * o a mano con la dirección y un código de Equipos → Agregar), y ver el estado.
 */
public class Principal extends Activity {
    // Paleta del panel web (oscuro con el naranja de Crewdeck). Rediseño «Tablero» elegido el 2026-12-23.
    static final int FONDO = 0xFF262624, OSCURO = 0xFF1F1E1D, TARJETA = 0xFF2C2C2A, TARJETA2 = 0xFF30302E, BORDE = 0xFF3A3A35,
            TEXTO3 = 0xFF9A988E, ACENTO2 = 0xFFEC9A72, BIEN = 0xFF7FB069, APAGADO = 0xFF4A4A44;
    // Nombres de antes, que usan las secciones que no cambiaron (servidor Lite, fotos…), con los colores nuevos.
    static final int TERRACOTA = 0xFFD97757, PAPEL = FONDO, TINTA = 0xFFFAF9F5, SUAVE = 0xFFC2C0B6;
    private final Handler h = new Handler(Looper.getMainLooper());
    private Ajustes a;
    private TextView estado;
    private LinearLayout caja;
    private boolean abiertoMonitor = false;
    /** Pantalla de la app: «inicio» (tablero), «fotos», «telefono» o «ajustes». */
    private String vista = "inicio";
    /** En la bienvenida: 0 conectarme a mi servidor, 1 este teléfono como servidor, 2 monitorear. */
    private int camino = 0;
    /** Mostrar el formulario del código aunque ya esté conectado (para volver a conectarlo con la VPN). */
    private boolean verConectar = false;
    /** Si el servidor contestó a /api/salud la última vez (punto verde de la cabecera); null = sin comprobar. */
    private Boolean servidorResponde = null;

    @Override
    protected void onCreate(Bundle b) {
        Idioma.iniciar(this);
        super.onCreate(b);
        a = new Ajustes(this);
        if (Build.VERSION.SDK_INT >= 33) requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, 1);
        pintar();
        desdeIntent(getIntent());
        pasarAHttps();
        Actualizacion.alAbrir(this);
    }

    /**
     * Punto 7 de la revisión externa: las direcciones guardadas por http de un Crewdeck que ya tiene HTTPS pasan a
     * https, con la huella de su llave fijada (la primera vez, como SSH). Las de este mismo teléfono no cambian.
     */
    private void pasarAHttps() {
        new Thread(() -> {
            String[][] dirs = {{"fotos", Fotos.servidor(this)}, {"panel", a.panelServidor()}, {"equipo", a.servidor()}};
            java.util.HashMap<String, String[]> hecho = new java.util.HashMap<>();
            boolean cambio = false;
            for (String[] d : dirs) {
                String u = d[1];
                if (u == null || !u.startsWith("http://") || u.startsWith("http://127.0.0.1") || u.startsWith("http://localhost")) continue;
                String[] dx = hecho.containsKey(u) ? hecho.get(u) : Fijada.descubrir(this, u, null);
                hecho.put(u, dx);
                if (dx == null || !dx[0].startsWith("https://")) continue;
                if (d[0].equals("fotos")) Fotos.cambiarDireccion(this, dx[0]);
                else if (d[0].equals("panel")) a.ponerPanel(dx[0]);
                else a.cambiarServidor(dx[0]);
                cambio = true;
            }
            if (cambio) h.post(this::pintar);
        }).start();
    }

    @Override
    protected void onNewIntent(Intent i) {
        super.onNewIntent(i);
        desdeIntent(i);
    }

    /** Datos que manda Crewdeck al instalar por ADB: `servidor`, `codigo` y opcionalmente `nombre` y `modos`. */
    private void desdeIntent(Intent i) {
        // Encargo 57a: el QR de Ajustes → Mis dispositivos abre «crewdeck://conectar?d=<dirección>&c=<código>».
        if (i != null && Intent.ACTION_VIEW.equals(i.getAction()) && i.getData() != null && "crewdeck".equals(i.getData().getScheme()) && "conectar".equals(i.getData().getHost())) {
            confirmarEnlace(i.getData().getQueryParameter("d"), i.getData().getQueryParameter("c"), i.getData().getQueryParameter("h"));
            setIntent(new Intent(this, Principal.class));
            return;
        }
        if (i == null || a.vinculado()) return;
        String servidor = i.getStringExtra("servidor"), codigo = i.getStringExtra("codigo");
        if (servidor != null && codigo != null) {
            // Que no vuelva a preguntar al girar la pantalla o volver a la app.
            setIntent(new Intent(this, Principal.class));
            confirmarVincular(servidor, codigo, i.getStringExtra("nombre"), i.getStringExtra("modos"));
        }
    }

    /**
     * Segunda auditoría (2026-12-22): la actividad es exportada, así que cualquier app instalada puede mandar estos
     * extras (no solo Crewdeck por ADB) y, sin preguntar, dejaría el teléfono vinculado a su servidor, que le mandaría
     * órdenes. Como con «crewdeck://conectar»: se enseña a qué dirección y qué podrá hacer, y solo se vincula (y se
     * guarda algo) si la persona acepta.
     */
    private void confirmarVincular(String servidor, String codigo, String nombre, String modos) {
        String s = servidor.trim().replaceAll("/+$", "");
        if (!(s.startsWith("http://") || s.startsWith("https://")) || codigo.trim().isEmpty()) {
            if (estado != null) estado.setText(Idioma.t("La dirección empieza por http:// y el código sale en Crewdeck."));
            return;
        }
        Uri u = Uri.parse(s);
        String host = u.getHost() == null ? s : u.getHost() + (u.getPort() > 0 ? ":" + u.getPort() : "");
        StringBuilder m = new StringBuilder(Idioma.t("Solo acepta si acabas de instalar Crewdeck en este teléfono desde tu panel (Equipos → Android por ADB)."));
        m.append("\n\n").append(Idioma.t("Dirección:")).append(" ").append(host);
        if (s.startsWith("http://")) m.append("\n").append(Idioma.t("Sin cifrar (http): úsalo solo en la red de tu casa."));
        m.append("\n\n").append(Idioma.t("Ese Crewdeck podrá mandar órdenes a este teléfono (instalar y encender apps) y ver sus medidas."));
        new android.app.AlertDialog.Builder(this)
                .setTitle(Idioma.t("¿Vincular este teléfono?"))
                .setMessage(m.toString())
                .setCancelable(false)
                .setPositiveButton(Idioma.t("Vincular"), (d, w) -> { if (!a.vinculado()) vincular(s, codigo, nombre, modos); })
                .setNegativeButton(Idioma.t("Cancelar"), null)
                .show();
    }

    private TextView texto(String s, float tam, int color, boolean negrita) {
        TextView t = new TextView(this);
        t.setText(Idioma.t(s));
        t.setTextSize(tam);
        t.setTextColor(color);
        t.setLineSpacing(0, 1.15f);
        if (negrita) t.setTypeface(Typeface.DEFAULT_BOLD);
        t.setPadding(0, dp(6), 0, dp(6));
        return t;
    }

    /** Texto sin el margen de arriba y abajo (dentro de tarjetas y filas). */
    private TextView textoSin(String s, float tam, int color, boolean negrita) {
        TextView t = texto(s, tam, color, negrita);
        t.setPadding(0, 0, 0, 0);
        return t;
    }

    private Button boton(String s, boolean principal, View.OnClickListener l) {
        Button x = new Button(this);
        x.setText(Idioma.t(s));
        x.setAllCaps(false);
        x.setTextSize(15);
        x.setTypeface(principal ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
        x.setTextColor(principal ? OSCURO : TINTA);
        x.setStateListAnimator(null);
        x.setBackground(toque(principal ? forma(TERRACOTA, 16, 0) : forma(0, 16, BORDE)));
        x.setOnClickListener(l);
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(-1, dp(52));
        p.topMargin = dp(10);
        x.setLayoutParams(p);
        return x;
    }

    private EditText campo(String pista, int tipo) {
        EditText e = new EditText(this);
        e.setHint(Idioma.t(pista));
        e.setInputType(tipo);
        e.setTextColor(TINTA);
        e.setHintTextColor(TEXTO3);
        e.setTextSize(15);
        e.setBackground(forma(TARJETA2, 12, BORDE));
        e.setPadding(dp(14), dp(12), dp(14), dp(12));
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(-1, -2);
        p.topMargin = dp(8);
        e.setLayoutParams(p);
        return e;
    }

    private int dp(int x) { return Math.round(x * getResources().getDisplayMetrics().density); }

    private GradientDrawable forma(int color, int radio, int borde) {
        GradientDrawable g = new GradientDrawable();
        g.setColor(color);
        g.setCornerRadius(dp(radio));
        if (borde != 0) g.setStroke(dp(1), borde);
        return g;
    }

    /** Fondo con la onda de Android al tocar. */
    private android.graphics.drawable.Drawable toque(GradientDrawable fondo) {
        return new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x33FFFFFF), fondo, null);
    }

    private android.widget.ImageView icono(int res, int color, int tam) {
        android.widget.ImageView i = new android.widget.ImageView(this);
        i.setImageResource(res);
        i.setColorFilter(color);
        i.setLayoutParams(new LinearLayout.LayoutParams(dp(tam), dp(tam)));
        return i;
    }

    /** Icono dentro de un cuadro redondeado de color suave (tarjeta de la VPN, bienvenida). */
    private android.widget.FrameLayout cuadroIcono(int res, int color, int fondo, int tam, int lado) {
        android.widget.FrameLayout f = new android.widget.FrameLayout(this);
        f.setBackground(forma(fondo, 14, 0));
        android.widget.ImageView i = icono(res, color, tam);
        f.addView(i, new android.widget.FrameLayout.LayoutParams(dp(tam), dp(tam), Gravity.CENTER));
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(dp(lado), dp(lado));
        f.setLayoutParams(p);
        return f;
    }

    private LinearLayout fila() {
        LinearLayout l = new LinearLayout(this);
        l.setOrientation(LinearLayout.HORIZONTAL);
        l.setGravity(Gravity.CENTER_VERTICAL);
        return l;
    }

    private LinearLayout columna() {
        LinearLayout l = new LinearLayout(this);
        l.setOrientation(LinearLayout.VERTICAL);
        return l;
    }

    private LinearLayout tarjeta() {
        LinearLayout t = columna();
        t.setBackground(forma(TARJETA, 22, BORDE));
        t.setPadding(dp(18), dp(18), dp(18), dp(18));
        return t;
    }

    private void espacio(int alto) { caja.addView(new View(this), new LinearLayout.LayoutParams(1, dp(alto))); }

    private LinearLayout.LayoutParams peso() { return new LinearLayout.LayoutParams(0, -2, 1f); }

    /** Interruptor grande (VPN): pista naranja con la bolita a la derecha si está encendido. */
    private View interruptor(boolean on, boolean activo, String descripcion, View.OnClickListener l) {
        android.widget.FrameLayout pista = new android.widget.FrameLayout(this);
        pista.setBackground(forma(on ? TERRACOTA : APAGADO, 17, 0));
        pista.setPadding(dp(3), dp(3), dp(3), dp(3));
        View bola = new View(this);
        GradientDrawable b = new GradientDrawable();
        b.setShape(GradientDrawable.OVAL);
        b.setColor(TINTA);
        bola.setBackground(b);
        pista.addView(bola, new android.widget.FrameLayout.LayoutParams(dp(28), dp(28), on ? Gravity.END : Gravity.START));
        pista.setContentDescription(Idioma.t(descripcion));
        pista.setEnabled(activo);
        pista.setAlpha(activo ? 1f : 0.4f);
        if (activo) pista.setOnClickListener(l);
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(dp(58), dp(34));
        p.leftMargin = dp(12);
        pista.setLayoutParams(p);
        return pista;
    }

    private void pintar() {
        h.removeCallbacksAndMessages(null);
        estadoVpn = null;
        estadoFotos = null;
        ajustarAtras();
        LinearLayout raiz = columna();
        raiz.setBackgroundColor(FONDO);
        // targetSdk 36: la app va de borde a borde; el contenido respeta la barra de estado y la de gestos.
        raiz.setOnApplyWindowInsetsListener((v, in) -> {
            v.setPadding(in.getSystemWindowInsetLeft(), in.getSystemWindowInsetTop(), in.getSystemWindowInsetRight(), in.getSystemWindowInsetBottom());
            return in;
        });
        ScrollView sv = new ScrollView(this);
        sv.setFillViewport(true);
        caja = columna();
        caja.setPadding(dp(20), dp(20), dp(20), dp(24));
        sv.addView(caja);
        raiz.addView(sv, new LinearLayout.LayoutParams(-1, 0, 1f));
        setContentView(raiz);
        // Iconos claros en las barras del sistema (el fondo es oscuro). Después de setContentView: antes no hay ventana.
        if (Build.VERSION.SDK_INT >= 30 && getWindow().getInsetsController() != null)
            getWindow().getInsetsController().setSystemBarsAppearance(0, android.view.WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS | android.view.WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS);
        estado = texto("", 15, SUAVE, false);
        if (a.lite()) {
            if ("ajustes".equals(vista)) { subtitulo("Ajustes"); seccionServidorAjustes(); } else tableroServidor();
            if (a.servidorActivo() && Servidor.conCuenta(this) && Servidor.error == null) raiz.addView(barraServidor());
            return;
        }
        if (!a.cliente() && !a.vinculado() && a.panelServidor().isEmpty()) { eleccion(); return; }
        if (a.monitorear() && !a.vinculado()) { seccionMonitorear(); return; }
        // Tablet del rack: solo su vínculo y el monitor (se abre solo).
        if (a.vinculado() && a.modos().contains("monitor") && !Fotos.conectado(this)) { cabecera(false); espacio(12); seccionTelefono(); return; }
        switch (vista) {
            case "fotos": subtitulo("Respaldo de fotos"); seccionFotos(); break;
            case "telefono": subtitulo("Este teléfono"); seccionTelefono(); break;
            case "ajustes": subtitulo("Ajustes"); seccionAjustes(); break;
            default: tablero();
        }
        raiz.addView(barra());
    }

    private void ir(String v) { vista = v; verConectar = false; pintar(); }

    @Override
    public void onBackPressed() {
        if (!"inicio".equals(vista)) { ir("inicio"); return; }
        super.onBackPressed();
    }

    /** Android 13+ (y siempre con targetSdk 36): «atrás» en una pantalla secundaria vuelve al inicio en vez de salir. */
    private android.window.OnBackInvokedCallback atrasCb;

    private void ajustarAtras() {
        if (Build.VERSION.SDK_INT < 33) return;
        boolean quiero = !"inicio".equals(vista);
        if (quiero && atrasCb == null) {
            atrasCb = () -> ir("inicio");
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, atrasCb);
        } else if (!quiero && atrasCb != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(atrasCb);
            atrasCb = null;
        }
    }

    /** El servidor del teléfono: el del respaldo y la VPN o, si no, el del panel. */
    private String miServidor() { return Fotos.conectado(this) ? Fotos.servidor(this) : a.panelServidor(); }

    /** Logo, «Crewdeck» y (en el tablero) el servidor con un punto verde si contesta. */
    private void cabecera(boolean conServidor) {
        LinearLayout f = fila();
        android.widget.ImageView logo = new android.widget.ImageView(this);
        logo.setImageResource(R.drawable.icono);
        logo.setBackground(forma(TERRACOTA, 9, 0));
        logo.setClipToOutline(true);
        f.addView(logo, new LinearLayout.LayoutParams(dp(32), dp(32)));
        TextView n = textoSin("Crewdeck", 20, TINTA, true);
        LinearLayout.LayoutParams pn = peso();
        pn.leftMargin = dp(10);
        f.addView(n, pn);
        String srv = miServidor();
        if (a.lite()) {
            boolean va = a.servidorActivo() && Servidor.listo && Servidor.error == null;
            f.addView(chipCabecera("Este teléfono", va ? BIEN : a.servidorActivo() ? TEXTO3 : APAGADO, v -> ir("ajustes")), new LinearLayout.LayoutParams(-2, dp(36)));
        } else if (conServidor && !srv.isEmpty()) {
            Uri u = Uri.parse(srv);
            LinearLayout chip = fila();
            chip.setPadding(dp(12), 0, dp(14), 0);
            chip.setBackground(toque(forma(TARJETA, 18, BORDE)));
            View punto = new View(this);
            GradientDrawable g = new GradientDrawable();
            g.setShape(GradientDrawable.OVAL);
            g.setColor(servidorResponde == null ? TEXTO3 : servidorResponde ? BIEN : TERRACOTA);
            punto.setBackground(g);
            chip.addView(punto, new LinearLayout.LayoutParams(dp(8), dp(8)));
            TextView host = textoSin(u.getHost() == null ? srv : u.getHost(), 14, TINTA, false);
            host.setPadding(dp(8), 0, 0, 0);
            host.setMaxWidth(dp(150));
            host.setSingleLine(true);
            host.setEllipsize(android.text.TextUtils.TruncateAt.END);
            chip.addView(host);
            chip.setContentDescription(Idioma.t("Servidor") + " " + host.getText() + ". " + Idioma.t("Abrir los ajustes"));
            chip.setOnClickListener(v -> ir("ajustes"));
            f.addView(chip, new LinearLayout.LayoutParams(-2, dp(36)));
            comprobarServidor(srv);
        }
        caja.addView(f);
    }

    private View chipCabecera(String texto, int colorPunto, View.OnClickListener l) {
        LinearLayout chip = fila();
        chip.setPadding(dp(12), 0, dp(14), 0);
        chip.setBackground(toque(forma(TARJETA, 18, BORDE)));
        View punto = new View(this);
        GradientDrawable g = new GradientDrawable();
        g.setShape(GradientDrawable.OVAL);
        g.setColor(colorPunto);
        punto.setBackground(g);
        chip.addView(punto, new LinearLayout.LayoutParams(dp(8), dp(8)));
        TextView t = textoSin(texto, 14, TINTA, false);
        t.setPadding(dp(8), 0, 0, 0);
        chip.addView(t);
        chip.setContentDescription(Idioma.t(texto) + ". " + Idioma.t("Abrir los ajustes"));
        chip.setOnClickListener(l);
        return chip;
    }

    /** ¿Contesta el servidor? (GET /api/salud, sin sesión). Si cambia, se repinta la cabecera. */
    private void comprobarServidor(String srv) {
        new Thread(() -> {
            Red.Respuesta r = Red.pedir("GET", srv + "/api/salud", null, null, 5);
            Boolean ahora = r.bien();
            h.post(() -> { if (!ahora.equals(servidorResponde) && "inicio".equals(vista)) { servidorResponde = ahora; pintar(); } else servidorResponde = ahora; });
        }).start();
    }

    /** Título de una pantalla secundaria con el botón de volver al inicio. */
    private void subtitulo(String s) {
        LinearLayout f = fila();
        android.widget.FrameLayout atras = cuadroIcono(R.drawable.ic_atras, TINTA, TARJETA, 22, 44);
        atras.setBackground(toque(forma(TARJETA, 22, BORDE)));
        atras.setContentDescription(Idioma.t("Volver"));
        atras.setOnClickListener(v -> ir("inicio"));
        f.addView(atras);
        TextView t = textoSin(s, 22, TINTA, true);
        LinearLayout.LayoutParams p = peso();
        p.leftMargin = dp(14);
        f.addView(t, p);
        caja.addView(f);
        espacio(14);
    }

    /** Inicio: la VPN siempre a la vista, los accesos y lo que falta por activar. */
    private void tablero() {
        cabecera(true);
        espacio(18);
        boolean fc = Fotos.conectado(this);
        if (!fc || verConectar) { tarjetaConectar(); espacio(14); }
        tarjetaVpn();
        espacio(14);
        String ps = a.panelServidor();
        LinearLayout r1 = fila(), r2 = fila();
        r1.setBaselineAligned(false);
        r2.setBaselineAligned(false);
        r1.addView(mosaico(R.drawable.ic_panel, "Panel", ps.isEmpty() ? "Sin dirección" : "Chat y agentes", TEXTO3, v -> abrirPanel(null)), peso());
        r1.addView(new View(this), new LinearLayout.LayoutParams(dp(12), 1));
        r1.addView(mosaico(R.drawable.ic_fotos, "Fotos", !fc ? "Sin conectar" : Fotos.activo(this) ? "Respaldo encendido" : "Respaldo apagado",
                fc && Fotos.activo(this) ? BIEN : TEXTO3, v -> ir("fotos")), peso());
        r2.addView(mosaico(R.drawable.ic_carpeta, "Archivos", "Mi carpeta", TEXTO3, v -> abrirPanel("#/archivos")), peso());
        r2.addView(new View(this), new LinearLayout.LayoutParams(dp(12), 1));
        r2.addView(mosaico(R.drawable.ic_telefono, "Este teléfono", a.vinculado() ? "En Monitoreo" : "Sin vincular", a.vinculado() ? BIEN : TEXTO3, v -> ir("telefono")), peso());
        caja.addView(r1);
        espacio(12);
        caja.addView(r2);
        if (!ps.isEmpty() && !a.panelAvisos()) {
            espacio(14);
            LinearLayout t = tarjeta();
            LinearLayout f = fila();
            f.addView(icono(R.drawable.ic_chat, ACENTO2, 24));
            TextView ti = textoSin("Avisos en el teléfono", 16, TINTA, true);
            LinearLayout.LayoutParams p = peso();
            p.leftMargin = dp(12);
            f.addView(ti, p);
            t.addView(f);
            TextView d = textoSin("Las aprobaciones y los avisos de tus agentes, aunque la pantalla esté bloqueada.", 14, SUAVE, false);
            d.setPadding(0, dp(8), 0, 0);
            t.addView(d);
            t.addView(boton("Activar los avisos", false, v -> cambiarAvisos(true)));
            caja.addView(t);
        }
        if (Servidor.conCuenta(this)) seccionServidorAntes();
    }

    private View mosaico(int ic, String titulo, String sub, int colorSub, View.OnClickListener l) {
        LinearLayout m = columna();
        m.setBackground(toque(forma(TARJETA, 20, BORDE)));
        m.setPadding(dp(16), dp(16), dp(16), dp(16));
        m.setMinimumHeight(dp(120));
        m.addView(icono(ic, ACENTO2, 26));
        // Espacio fijo, no elástico: con peso, dentro del ScrollView (fillViewport) del teléfono en vertical la tarjeta se
        // estiraba hasta llenar la pantalla y lo de abajo (Archivos, Este teléfono, avisos) quedaba fuera, sin poder llegar.
        m.addView(new View(this), new LinearLayout.LayoutParams(1, dp(22)));
        m.addView(textoSin(titulo, 16, TINTA, true));
        TextView s = textoSin(sub, 13, colorSub, false);
        s.setPadding(0, dp(3), 0, 0);
        m.addView(s);
        m.setClickable(true);
        m.setContentDescription(Idioma.t(titulo) + ". " + Idioma.t(sub));
        m.setOnClickListener(l);
        return m;
    }

    private void abrirPanel(String ruta) {
        if (a.panelServidor().isEmpty()) {
            Toast.makeText(this, Idioma.t("Primero escribe la dirección de tu Crewdeck."), Toast.LENGTH_SHORT).show();
            ir("ajustes");
            return;
        }
        Intent i = new Intent(this, Panel.class);
        if (ruta != null) i.putExtra("ruta", ruta);
        startActivity(i);
    }

    /** Conectar el teléfono con un código (respaldo de fotos, avisos y, si el código la incluye, la VPN). */
    private void tarjetaConectar() {
        LinearLayout t = tarjeta();
        LinearLayout f = fila();
        f.addView(cuadroIcono(R.drawable.ic_conectar, ACENTO2, 0x29D97757, 24, 44));
        TextView ti = textoSin(verConectar ? "Conectar con un código nuevo" : "Conecta este teléfono", 17, TINTA, true);
        LinearLayout.LayoutParams p = peso();
        p.leftMargin = dp(12);
        f.addView(ti, p);
        t.addView(f);
        TextView d = textoSin("En el panel, desde casa: Ajustes → Mis dispositivos → «Conectar un teléfono». Escanea el código QR o escribe aquí la dirección y el código. Marca «También como VPN» para entrar a casa desde fuera.", 14, SUAVE, false);
        d.setPadding(0, dp(10), 0, dp(4));
        t.addView(d);
        t.addView(boton("Escanear el código QR", true, v -> escanearQr()));
        TextView o = textoSin("o escribe los datos:", 13, SUAVE, false);
        o.setPadding(0, dp(8), 0, 0);
        t.addView(o);
        EditText dir = campo("Dirección (http://192.168.0.10:8080)", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        String ps = !miServidor().isEmpty() ? miServidor() : a.servidor();
        if (!escritoDir.isEmpty()) dir.setText(escritoDir); else if (!ps.isEmpty()) dir.setText(ps);
        EditText cod = campo("Código (ABCD-2345)", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS);
        if (!escritoCod.isEmpty()) cod.setText(escritoCod);
        t.addView(dir);
        t.addView(cod);
        t.addView(boton("Conectar con código", false, v -> conectarFotos(dir.getText().toString(), cod.getText().toString())));
        if (verConectar) t.addView(boton("Cancelar", false, v -> { verConectar = false; pintar(); }));
        estadoFotos = texto("", 14, TERRACOTA, false);
        ocultarSiVacio(estadoFotos);
        t.addView(estadoFotos);
        caja.addView(t);
    }

    // ---------- VPN de Crewdeck (encargo 68c; tarjeta siempre visible desde el rediseño) ----------
    private TextView estadoVpn;

    private void tarjetaVpn() {
        boolean fc = Fotos.conectado(this), disp = fc && Vpn.disponible(this);
        String e = Vpn.estado();
        boolean on = disp && !"apagada".equals(e) && !"error".equals(e) && !"sin-permiso".equals(e);
        LinearLayout t = tarjeta();
        LinearLayout f = fila();
        f.addView(cuadroIcono(R.drawable.ic_escudo, on ? ACENTO2 : TEXTO3, on ? 0x2ED97757 : 0xFF33332F, 26, 48));
        LinearLayout col = columna();
        col.addView(textoSin("VPN de casa", 17, TINTA, true));
        String sub = disp ? Vpn.texto() : fc ? "Este teléfono se conectó sin la VPN" : "Sin conectar";
        estadoVpn = textoSin(sub, 14, "error".equals(e) || "sin-permiso".equals(e) ? TERRACOTA : SUAVE, false);
        estadoVpn.setPadding(0, dp(2), 0, 0);
        col.addView(estadoVpn);
        LinearLayout.LayoutParams pc = peso();
        pc.leftMargin = dp(14);
        f.addView(col, pc);
        f.addView(interruptor(on, disp, on ? "Apagar la VPN" : "Encender la VPN", v -> {
            if (on) { new Thread(() -> { Vpn.apagar(this); h.post(this::pintar); }).start(); return; }
            Intent i = android.net.VpnService.prepare(this);
            if (i != null) startActivityForResult(i, PEDIR_VPN);
            else encenderVpn();
        }));
        t.addView(f);
        if (disp) {
            LinearLayout chips = fila();
            chips.setBaselineAligned(false);
            chips.setPadding(0, dp(14), 0, 0);
            boolean todo = Vpn.todoElTrafico(this);
            chips.addView(chip("Tráfico", todo ? "Todo por casa" : "Solo casa", v -> {
                Vpn.ponerTodo(this, !todo);
                if (!"apagada".equals(Vpn.estado())) encenderVpn(); else pintar();
            }), peso());
            chips.addView(new View(this), new LinearLayout.LayoutParams(dp(8), 1));
            chips.addView(chip("Siempre activa", "Ajustes de Android", v -> siempreActiva()), peso());
            t.addView(chips);
            refrescarVpn();
        } else {
            TextView d = textoSin(fc ? "En el panel: Ajustes → Mis dispositivos, crea un código nuevo marcando «También como VPN» y conéctalo aquí."
                    : "Con un código que tenga «También como VPN», aquí la enciendes y entras a casa desde datos o cualquier wifi.", 14, SUAVE, false);
            d.setPadding(0, dp(12), 0, 0);
            t.addView(d);
            if (fc && !verConectar) t.addView(boton("Escribir un código nuevo", false, v -> { verConectar = true; pintar(); }));
        }
        caja.addView(t);
    }

    /** Un texto de estado que solo ocupa sitio cuando dice algo. */
    private void ocultarSiVacio(TextView t) {
        t.setVisibility(View.GONE);
        t.addTextChangedListener(new android.text.TextWatcher() {
            public void beforeTextChanged(CharSequence c, int i, int n, int d) { }
            public void onTextChanged(CharSequence c, int i, int n, int d) { }
            public void afterTextChanged(android.text.Editable e) { t.setVisibility(e.length() == 0 ? View.GONE : View.VISIBLE); }
        });
    }

    /** Dato pequeño de la tarjeta de la VPN que se puede tocar. */
    private View chip(String etiqueta, String valor, View.OnClickListener l) {
        LinearLayout c = columna();
        c.setBackground(toque(forma(TARJETA2, 12, 0)));
        c.setPadding(dp(12), dp(10), dp(12), dp(10));
        c.addView(textoSin(etiqueta, 12, TEXTO3, false));
        TextView v = textoSin(valor, 14, TINTA, true);
        v.setPadding(0, dp(2), 0, 0);
        c.addView(v);
        c.setClickable(true);
        c.setContentDescription(Idioma.t(etiqueta) + ": " + Idioma.t(valor));
        c.setOnClickListener(l);
        return c;
    }

    private void siempreActiva() {
        new android.app.AlertDialog.Builder(this)
                .setMessage(Idioma.t("Android puede mantener la VPN encendida siempre, también al reiniciar el teléfono. En la siguiente pantalla toca el engranaje de Crewdeck y activa «VPN siempre activa»."))
                .setPositiveButton(Idioma.t("Abrir los ajustes de VPN"), (d, w) -> startActivity(new Intent(Settings.ACTION_VPN_SETTINGS)))
                .setNegativeButton(Idioma.t("Cancelar"), null).show();
    }

    /** Barra de abajo: Inicio, Chat, Monitoreo (del panel) y Ajustes. */
    private View barra() {
        LinearLayout b = fila();
        b.setBackgroundColor(OSCURO);
        b.setPadding(dp(6), dp(6), dp(6), dp(8));
        b.addView(pestana(R.drawable.ic_inicio, "Inicio", "inicio".equals(vista), v -> ir("inicio")), peso());
        b.addView(pestana(R.drawable.ic_chat, "Chat", false, v -> abrirPanel("#/chat")), peso());
        b.addView(pestana(R.drawable.ic_monitoreo, "Monitoreo", false, v -> abrirPanel("#/monitoreo")), peso());
        b.addView(pestana(R.drawable.ic_ajustes, "Ajustes", "ajustes".equals(vista), v -> ir("ajustes")), peso());
        LinearLayout con = columna();
        View borde = new View(this);
        borde.setBackgroundColor(BORDE);
        con.addView(borde, new LinearLayout.LayoutParams(-1, dp(1)));
        con.addView(b);
        return con;
    }

    private View pestana(int ic, String nombre, boolean activa, View.OnClickListener l) {
        LinearLayout p = columna();
        p.setGravity(Gravity.CENTER_HORIZONTAL);
        p.setPadding(0, dp(6), 0, dp(4));
        p.setBackground(toque(forma(0, 12, 0)));
        int color = activa ? TERRACOTA : TEXTO3;
        p.addView(icono(ic, color, 24));
        TextView t = textoSin(nombre, 12, color, activa);
        t.setPadding(0, dp(4), 0, 0);
        t.setGravity(Gravity.CENTER_HORIZONTAL);
        p.addView(t);
        p.setClickable(true);
        p.setContentDescription(Idioma.t(nombre));
        p.setOnClickListener(l);
        return p;
    }

    /** Ajustes: la dirección del panel y sus avisos, la VPN siempre activa y, si no hay nada conectado, cambiar de camino. */
    private void seccionAjustes() {
        seccionPanel();
        if (Fotos.conectado(this) && Vpn.disponible(this)) {
            caja.addView(texto("VPN de casa", 18, TINTA, true));
            caja.addView(boton("Mantenerla siempre encendida", false, v -> siempreActiva()));
            linea();
        }
        if (!Fotos.conectado(this) && !a.vinculado()) {
            caja.addView(texto("Cómo usas Crewdeck", 18, TINTA, true));
            caja.addView(texto("Elegiste conectarte a tu servidor. Si prefieres, usa este teléfono como servidor o como pantalla de monitoreo.", 14, SUAVE, false));
            caja.addView(boton("Elegir otra opción", false, v -> { a.quitarEleccion(); a.quitarPanel(); vista = "inicio"; pintar(); }));
        }
    }

    /** Equipo administrado: lo que antes iba al final de la pantalla única. */
    private void seccionTelefono() {
        if (a.vinculado()) {
            caja.addView(texto("Equipo administrado", 18, TINTA, true));
            caja.addView(texto("Este equipo está conectado a tu Crewdeck", 15, TINTA, false));
            caja.addView(texto("Servidor: " + a.servidor() + "\nNombre: " + a.nombre(), 15, TINTA, false));
            caja.addView(estado);
            caja.addView(texto("Manda su batería, memoria y temperatura a Monitoreo y, si lo activas en Crewdeck, te avisa por Telegram cuando el servidor deja de responder (también con datos móviles).", 14, SUAVE, false));
            PowerManager pm = getSystemService(PowerManager.class);
            if (!pm.isIgnoringBatteryOptimizations(getPackageName())) {
                caja.addView(texto("Para que Android no la cierre, permite que funcione en segundo plano.", 14, TERRACOTA, false));
                caja.addView(boton("Permitir en segundo plano", true, v -> startActivity(new Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:" + getPackageName())))));
            }
            caja.addView(boton("Abrir el monitor", true, v -> startActivity(new Intent(this, Monitor.class))));
            caja.addView(boton("Desvincular", false, v -> desvincular()));
            Agente.arrancar(this);
            refrescar();
            // En modo monitor (tablet del rack) se abre solo.
            if (a.modos().contains("monitor") && !abiertoMonitor) {
                abiertoMonitor = true;
                startActivity(new Intent(this, Monitor.class));
            }
        } else {
            caja.addView(texto("Equipo administrado (opcional)", 18, TINTA, true));
            caja.addView(texto("Para ver la batería, la memoria y la temperatura de este teléfono en Monitoreo. En tu Crewdeck: Equipos → Agregar → con el agente de equipo. Copia aquí la dirección y el código.", 14, SUAVE, false));
            EditText servidor = campo("Dirección (http://192.168.0.10:8080)", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
            if (!miServidor().isEmpty()) servidor.setText(miServidor());
            EditText codigo = campo("Código", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS);
            caja.addView(servidor);
            caja.addView(codigo);
            caja.addView(boton("Vincular", true, v -> vincular(servidor.getText().toString(), codigo.getText().toString(), null, null)));
            caja.addView(estado);
        }
    }

    /** Camino «Monitorear mis servidores»: vincularlo como equipo con el monitor (pantalla fija del rack). */
    private void seccionMonitorear() {
        LinearLayout f = fila();
        android.widget.FrameLayout atras = cuadroIcono(R.drawable.ic_atras, TINTA, TARJETA, 22, 44);
        atras.setBackground(toque(forma(TARJETA, 22, BORDE)));
        atras.setContentDescription(Idioma.t("Elegir otra opción"));
        atras.setOnClickListener(v -> { a.quitarEleccion(); pintar(); });
        f.addView(atras);
        caja.addView(f);
        espacio(16);
        caja.addView(cuadroIcono(R.drawable.ic_monitoreo, 0xFF9FB0FF, 0x297B93FF, 28, 52));
        caja.addView(texto("Monitorear mis servidores", 26, TINTA, true));
        caja.addView(texto("En tu Crewdeck: Equipos → Agregar → «Con el agente de equipo». Escribe aquí la dirección y el código. Este teléfono quedará como pantalla de monitoreo: la salud de tus equipos y avisos cuando algo falla.", 15, SUAVE, false));
        EditText servidor = campo("Dirección (http://192.168.0.10:8080)", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        EditText codigo = campo("Código", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS);
        caja.addView(servidor);
        caja.addView(codigo);
        caja.addView(boton("Vincular", true, v -> vincular(servidor.getText().toString(), codigo.getText().toString(), null, "vigilante,monitor")));
        caja.addView(estado);
    }

    // ---------- Respaldo de fotos y «Compartir» (encargo 57a) ----------

    private static final int PEDIR_FOTOS = 57, BORRAR = 58, PEDIR_VPN = 68, ESCANEAR = 69;
    private TextView estadoFotos;
    // Mensajes de «Liberar espacio» y de permisos: refrescarFotos (cada 2 s) no los pisa durante un rato.
    private String avisoFotos = "";
    private long avisoHasta = 0;

    private void avisarFotos(String s) {
        avisoFotos = s;
        avisoHasta = android.os.SystemClock.elapsedRealtime() + 20_000;
        if (estadoFotos != null) estadoFotos.setText(Idioma.t(s));
    }
    private List<Uri> porBorrar = new ArrayList<>();
    private long bytesPorBorrar = 0;

    private void seccionFotos() {
        if (!Fotos.conectado(this)) {
            caja.addView(texto("Respalda tus fotos y videos en tu carpeta personal de Crewdeck. En el panel: Ajustes → Mis dispositivos → «Conectar un teléfono», y apunta la cámara al código.", 14, SUAVE, false));
            EditText dir = campo("Dirección (http://192.168.0.10:8080)", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
            String ps = !a.panelServidor().isEmpty() ? a.panelServidor() : a.servidor();
            if (!escritoDir.isEmpty()) dir.setText(escritoDir); else if (!ps.isEmpty()) dir.setText(ps);
            EditText cod = campo("Código (ABCD-2345)", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS);
            if (!escritoCod.isEmpty()) cod.setText(escritoCod);
            caja.addView(dir);
            caja.addView(cod);
            caja.addView(boton("Conectar con código", false, v -> conectarFotos(dir.getText().toString(), cod.getText().toString())));
            estadoFotos = texto("", 14, TERRACOTA, false);
            caja.addView(estadoFotos);
            linea();
            return;
        }
        caja.addView(texto("Conectado a " + Fotos.servidor(this) + " como «" + Fotos.nombre(this) + "». Se guardan en tu carpeta personal: Fotos del teléfono.", 14, SUAVE, false));
        boolean on = Fotos.activo(this);
        caja.addView(boton(on ? "Respaldo automático: encendido" : "Encender el respaldo automático", !on, v -> {
            if (!on && !permisoFotos()) { pedirPermisoFotos(); return; }
            Fotos.poner(this, "activo", !on);
            if (!on) Fotos.ahora(this);
            pintar();
        }));
        caja.addView(casilla("Fotos", Fotos.conFotos(this), si -> Fotos.poner(this, "fotos", si)));
        caja.addView(casilla("Videos", Fotos.conVideos(this), si -> Fotos.poner(this, "videos", si)));
        caja.addView(casilla("Solo con Wi-Fi", Fotos.soloWifi(this), si -> Fotos.poner(this, "wifi", si)));
        caja.addView(casilla("Solo mientras carga", Fotos.soloCargando(this), si -> Fotos.poner(this, "carga", si)));
        estadoFotos = texto("", 14, TINTA, false);
        caja.addView(estadoFotos);
        refrescarFotos();
        if (on && !permisoFotos()) caja.addView(texto("Falta el permiso para leer tus fotos: tócalo en «Respaldar ahora».", 14, TERRACOTA, false));
        caja.addView(boton("Respaldar ahora", false, v -> {
            if (!permisoFotos()) { pedirPermisoFotos(); return; }
            new Thread(() -> Fotos.correr(this, () -> false)).start();
            estadoFotos.setText(Idioma.t("Empezando…"));
        }));
        caja.addView(boton("Liberar espacio", false, v -> liberar()));
        caja.addView(boton("Ver mis archivos", false, v -> {
            if (a.panelServidor().isEmpty()) a.ponerPanel(Fotos.servidor(this));
            startActivity(new Intent(this, Panel.class).putExtra("ruta", "#/archivos"));
        }));
        caja.addView(boton("Desconectar este teléfono", false, v -> new android.app.AlertDialog.Builder(this)
                .setMessage(Idioma.t("Deja de respaldar y olvida la conexión en este teléfono. Lo ya respaldado se queda en Crewdeck. Para que el código deje de servir del todo, quítalo también en Ajustes → Mis dispositivos."))
                .setPositiveButton(Idioma.t("Desconectar"), (d, w) -> { Fotos.olvidar(this); new Thread(() -> Vpn.olvidar(this)).start(); pintar(); })
                .setNegativeButton(Idioma.t("Cancelar"), null).show()));
        linea();
    }

    private void encenderVpn() {
        if (estadoVpn != null) estadoVpn.setText(Idioma.t("Conectando…"));
        new Thread(() -> { Vpn.encender(this); h.post(this::pintar); }).start();
    }

    /** Mientras se ve la pantalla, el estado se pone al día cada 2 s (reconexiones del túnel). */
    private void refrescarVpn() {
        if (estadoVpn == null || !Vpn.disponible(this)) return;
        estadoVpn.setText(Idioma.t(Vpn.texto()));
        h.postDelayed(this::refrescarVpn, 2000);
    }

    private void linea() {
        View l = new View(this);
        l.setBackgroundColor(BORDE);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-1, dp(1));
        lp.topMargin = dp(20);
        lp.bottomMargin = dp(12);
        caja.addView(l, lp);
    }

    interface AlCambiar { void cambio(boolean si); }

    private CheckBox casilla(String s, boolean marcada, AlCambiar l) {
        CheckBox c = new CheckBox(this);
        c.setText(Idioma.t(s));
        c.setTextSize(15);
        c.setTextColor(TINTA);
        c.setButtonTintList(android.content.res.ColorStateList.valueOf(TERRACOTA));
        c.setChecked(marcada);
        c.setMinHeight(dp(48));
        c.setOnCheckedChangeListener((b, si) -> l.cambio(si));
        return c;
    }

    private void refrescarFotos() {
        if (estadoFotos == null || !Fotos.conectado(this)) return;
        long ult = Fotos.p(this).getLong("ultima", 0);
        String e = Fotos.estado(this);
        if (android.os.SystemClock.elapsedRealtime() < avisoHasta) estadoFotos.setText(Idioma.t(avisoFotos));
        else estadoFotos.setText(Idioma.t((e.isEmpty() ? (Fotos.activo(this) ? "Esperando la primera vuelta." : "Apagado.") : e)
                + (ult > 0 ? "\nÚltima vuelta completa: " + (System.currentTimeMillis() - ult * 1000 < 60_000 ? "hace un momento" : android.text.format.DateUtils.getRelativeTimeSpanString(ult * 1000)) + "." : "")));
        h.postDelayed(this::refrescarFotos, 2000);
    }

    private String[] permisosFotos() {
        if (Build.VERSION.SDK_INT >= 33) return new String[]{"android.permission.READ_MEDIA_IMAGES", "android.permission.READ_MEDIA_VIDEO", "android.permission.ACCESS_MEDIA_LOCATION"};
        if (Build.VERSION.SDK_INT >= 29) return new String[]{"android.permission.READ_EXTERNAL_STORAGE", "android.permission.ACCESS_MEDIA_LOCATION"};
        return new String[]{"android.permission.READ_EXTERNAL_STORAGE"};
    }

    private boolean permisoFotos() {
        if (Build.VERSION.SDK_INT >= 34 && checkSelfPermission("android.permission.READ_MEDIA_VISUAL_USER_SELECTED") == 0) return true;
        return checkSelfPermission(permisosFotos()[0]) == 0;
    }

    private void pedirPermisoFotos() { requestPermissions(permisosFotos(), PEDIR_FOTOS); }

    @Override
    public void onRequestPermissionsResult(int pedido, String[] permisos, int[] r) {
        super.onRequestPermissionsResult(pedido, permisos, r);
        if (pedido != PEDIR_FOTOS) return;
        if (permisoFotos()) { Fotos.poner(this, "activo", true); Fotos.ahora(this); }
        else avisarFotos("Sin permiso para leer tus fotos no se puede respaldar. Puedes darlo en los ajustes de Android → Apps → Crewdeck → Permisos.");
        pintar();
    }

    /**
     * Auditoría (2026-12-22): cualquier página web u otra app puede abrir «crewdeck://conectar?d=…&c=…». Sin preguntar,
     * un enlace trampa cambiaría el servidor del respaldo de fotos (y la VPN) por uno ajeno. Se enseña a qué dirección
     * va a conectarse y, si ya estaba conectado a otro Crewdeck, que lo va a reemplazar; solo sigue si la persona acepta.
     */
    private void confirmarEnlace(String servidor, String codigo, String huella) {
        String s = servidor == null ? "" : servidor.trim().replaceAll("/+$", "");
        if (!(s.startsWith("http://") || s.startsWith("https://")) || codigo == null || codigo.trim().isEmpty()) { conectarFotos(s, codigo, huella); return; }
        Uri u = Uri.parse(s);
        String host = u.getHost() == null ? s : u.getHost() + (u.getPort() > 0 ? ":" + u.getPort() : "");
        String antes = Fotos.servidor(this);
        StringBuilder m = new StringBuilder(Idioma.t("Solo acepta si acabas de escanear el código QR de tu Crewdeck (Ajustes → Mis dispositivos)."));
        m.append("\n\n").append(Idioma.t("Dirección:")).append(" ").append(host);
        if (Fijada.valida(huella)) m.append("\n").append(Idioma.t("Cifrado, con la huella del QR:")).append(" ").append(Fijada.corta(huella));
        else if (s.startsWith("http://")) m.append("\n").append(Idioma.t("Sin cifrar (http): úsalo solo en la red de tu casa."));
        if (!antes.isEmpty() && !Fijada.origen(antes).replaceFirst("^https?", "").equals(Fijada.origen(s).replaceFirst("^https?", ""))) m.append("\n\n").append(Idioma.t("Este teléfono ya está conectado a otro Crewdeck. Si aceptas, el respaldo de fotos y la VPN pasarán a esta dirección."));
        new android.app.AlertDialog.Builder(this)
                .setTitle(Idioma.t("¿Conectar este teléfono?"))
                .setMessage(m.toString())
                .setPositiveButton(Idioma.t("Conectar"), (d, w) -> conectarFotos(s, codigo, huella))
                .setNegativeButton(Idioma.t("Cancelar"), null)
                .show();
    }

    /** Lo último que la persona escribió en «Conectar»: si falla, los campos no se vacían al repintar. */
    private String escritoDir = "", escritoCod = "";

    private void conectarFotos(String servidor, String codigo) {
        escritoDir = servidor == null ? "" : servidor.trim();
        escritoCod = codigo == null ? "" : codigo.trim();
        conectarFotos(servidor, codigo, null);
    }

    private void conectarFotos(String servidor, String codigo, String huella) {
        String s0 = servidor == null ? "" : servidor.trim().replaceAll("/+$", "");
        String c = codigo == null ? "" : codigo.trim();
        if (!(s0.startsWith("http://") || s0.startsWith("https://")) || c.isEmpty()) {
            if (estadoFotos != null) estadoFotos.setText(Idioma.t("La dirección empieza por http:// y el código sale en Ajustes → Mis dispositivos."));
            return;
        }
        if (!a.lite() && !a.cliente() && !a.vinculado()) a.ponerCliente();
        String yo = nombreEquipo(), modelo = (Build.MANUFACTURER + " " + Build.MODEL).trim();
        Toast.makeText(this, Idioma.t("Conectando con Crewdeck…"), Toast.LENGTH_SHORT).show();
        new Thread(() -> {
            // Punto 7: si el servidor tiene HTTPS, se pasa a https y se fija la huella de su llave (la del QR manda).
            String[] dx = Fijada.descubrir(this, s0, huella);
            if (dx == null) {
                h.post(() -> { if (estadoFotos != null) estadoFotos.setText(Idioma.t("La huella del servidor no coincide con la del código QR: no se conecta. ¿Hay alguien en medio de la red?")); pintar(); });
                return;
            }
            final String s = dx[0];
            Red.Respuesta r;
            // 68c: siempre se manda una clave pública nueva; el servidor solo la usa si el código incluye la VPN.
            try { r = Red.pedir("POST", s + "/api/dispositivos/conectar", null, new JSONObject().put("codigo", c).put("nombre", yo).put("modelo", modelo).put("clave_wg", Vpn.clavePublicaNueva(this)), 30); }
            catch (Exception e) { r = new Red.Respuesta(0, null); }
            Red.Respuesta f = r;
            h.post(() -> {
                if (f.bien() && f.json != null && !f.json.optString("token").isEmpty()) {
                    JSONObject d = f.json.optJSONObject("dispositivo");
                    escritoDir = ""; escritoCod = ""; verConectar = false;
                    Fotos.guardarConexion(this, s, f.json.optString("token"), d != null ? d.optString("nombre", yo) : yo);
                    Fotos.unirSubidas(this, f.json.optJSONArray("ya_subidas"));
                    JSONObject vpn = f.json.optJSONObject("vpn");
                    Vpn.alConectar(this, vpn != null && !vpn.has("error") ? vpn : null);
                    if (a.panelServidor().isEmpty()) a.ponerPanel(s);
                    String extra = vpn == null ? "" : vpn.has("error") ? " La VPN no se pudo preparar: " + vpn.optString("error") : " También puedes encender la VPN de Crewdeck.";
                    Toast.makeText(this, Idioma.t("Conectado. Enciende el respaldo cuando quieras." + extra), Toast.LENGTH_LONG).show();
                    pintar();
                } else {
                    pintar();
                    if (estadoFotos != null) estadoFotos.setText(Idioma.t(f.codigo == 0
                            ? "No se pudo conectar: el servidor no responde. Revisa la dirección y el puerto (normalmente :8080) y que estés en el wifi de casa."
                            : "No se pudo conectar: " + f.error()));
                }
            });
        }).start();
    }

    /** Liberar espacio: lo ya respaldado (y confirmado por el servidor) con más de 30 días; Android pide confirmarlo. */
    private void liberar() {
        if (Build.VERSION.SDK_INT < 30) {
            new android.app.AlertDialog.Builder(this).setMessage(Idioma.t("Liberar espacio necesita Android 11 o más nuevo. Puedes borrar a mano desde la galería lo que ya esté en Crewdeck.")).setPositiveButton(Idioma.t("Entendido"), null).show();
            return;
        }
        if (!permisoFotos()) { pedirPermisoFotos(); return; }
        avisarFotos("Buscando lo que ya está respaldado…");
        new Thread(() -> {
            long limite = System.currentTimeMillis() / 1000 - 30L * 86400;
            java.util.Set<String> hechas = Fotos.subidas(this);
            List<Fotos.Medio> cand = new ArrayList<>();
            for (Fotos.Medio m : Fotos.medios(this, true, true)) if (m.fecha < limite && hechas.contains(m.id)) cand.add(m);
            List<String> ids = new ArrayList<>();
            for (Fotos.Medio m : cand) ids.add(m.id);
            java.util.Set<String> ok = ids.isEmpty() ? new java.util.HashSet<>() : Fotos.confirmadas(this, ids);
            List<Uri> uris = new ArrayList<>();
            long bytes = 0;
            if (ok != null) for (Fotos.Medio m : cand) if (ok.contains(m.id)) { uris.add(m.uri); bytes += m.tam; }
            long b2 = bytes;
            h.post(() -> {
                if (ok == null) { avisarFotos("No se pudo comprobar con Crewdeck. Inténtalo con conexión."); return; }
                if (uris.isEmpty()) { avisarFotos("No hay nada que liberar: lo respaldado con más de 30 días ya no está en el teléfono, o aún no se ha subido."); return; }
                porBorrar = uris;
                bytesPorBorrar = b2;
                new android.app.AlertDialog.Builder(this)
                        .setTitle(Idioma.t("Liberar espacio"))
                        .setMessage(Idioma.t("Hay " + uris.size() + " fotos y videos de hace más de 30 días que ya están en Crewdeck (" + android.text.format.Formatter.formatShortFileSize(this, b2) + "). ¿Borrarlos de este teléfono? Android te pedirá confirmarlo y los dejará un tiempo en su papelera."))
                        .setPositiveButton(Idioma.t("Borrar del teléfono"), (d, w) -> {
                            try {
                                android.app.PendingIntent pi = MediaStore.createTrashRequest(getContentResolver(), porBorrar, true);  // a la papelera de Android, como dice el mensaje
                                startIntentSenderForResult(pi.getIntentSender(), BORRAR, null, 0, 0, 0);
                            } catch (Exception e) { avisarFotos("Android no dejó borrar: " + e.getMessage()); }
                        })
                        .setNegativeButton(Idioma.t("Cancelar"), null).show();
            });
        }).start();
    }

    /** Abre el lector de QR dentro de la app (pide el permiso de la cámara la primera vez). */
    private void escanearQr() {
        com.google.zxing.integration.android.IntentIntegrator ii = new com.google.zxing.integration.android.IntentIntegrator(this);
        ii.setDesiredBarcodeFormats(com.google.zxing.integration.android.IntentIntegrator.QR_CODE);
        ii.setPrompt(Idioma.t("Apunta al código QR de Ajustes → Mis dispositivos"));
        ii.setBeepEnabled(false);
        ii.setOrientationLocked(false);
        ii.setRequestCode(ESCANEAR);
        try { ii.initiateScan(); } catch (Exception e) { Toast.makeText(this, Idioma.t("No se pudo abrir la cámara."), Toast.LENGTH_LONG).show(); }
    }

    /** Lo leído: solo vale el enlace de vinculación de Crewdeck; pasa por la misma confirmación que abrirlo desde la cámara. */
    private void leidoQr(String texto) {
        Uri u = texto == null ? null : Uri.parse(texto.trim());
        if (u != null && "crewdeck".equals(u.getScheme()) && "conectar".equals(u.getHost())) {
            confirmarEnlace(u.getQueryParameter("d"), u.getQueryParameter("c"), u.getQueryParameter("h"));
            return;
        }
        Toast.makeText(this, Idioma.t("Ese código QR no es de Crewdeck: usa el de Ajustes → Mis dispositivos → «Conectar un teléfono»."), Toast.LENGTH_LONG).show();
    }

    @Override
    protected void onActivityResult(int pedido, int resultado, Intent datos) {
        super.onActivityResult(pedido, resultado, datos);
        if (pedido == ESCANEAR) {
            com.google.zxing.integration.android.IntentResult r = com.google.zxing.integration.android.IntentIntegrator.parseActivityResult(resultado, datos);
            if (r != null && r.getContents() != null) leidoQr(r.getContents());
            return;
        }
        if (pedido == PEDIR_VPN) {
            if (resultado == RESULT_OK) encenderVpn();
            else Toast.makeText(this, Idioma.t("Sin el permiso de Android no se puede crear la VPN."), Toast.LENGTH_LONG).show();
            return;
        }
        if (pedido != BORRAR) return;
        if (resultado != RESULT_OK) { avisarFotos("No se borró nada."); return; }
        int n = porBorrar.size();
        long b = bytesPorBorrar;
        String s = Fotos.servidor(this), t = Fotos.token(this);
        new Thread(() -> {
            try { Red.pedir("POST", s + "/api/fotos/liberado", t, new JSONObject().put("cantidad", n).put("bytes", b), 20); } catch (Exception ignorar) { }
        }).start();
        avisarFotos("Listo: se liberaron " + android.text.format.Formatter.formatShortFileSize(this, b) + " (" + n + " fotos y videos, en la papelera de Android unos días).");
    }

    // ---------- Crewdeck Lite: este teléfono como servidor (PLAN-FASE5, parte 3) ----------

    /** La primera vez (rediseño 2026-12-23): tres caminos con su icono; se elige uno y «Continuar». */
    private void eleccion() {
        android.widget.ImageView logo = new android.widget.ImageView(this);
        logo.setImageResource(R.drawable.icono);
        logo.setBackground(forma(TERRACOTA, 11, 0));
        logo.setClipToOutline(true);
        caja.addView(logo, new LinearLayout.LayoutParams(dp(40), dp(40)));
        espacio(6);
        caja.addView(texto("¿Cómo vas a usar Crewdeck?", 28, TINTA, true));
        caja.addView(texto("Elige una opción. Puedes cambiarla después en Ajustes.", 15, SUAVE, false));
        espacio(10);
        caja.addView(opcionCamino(0, R.drawable.ic_conectar, ACENTO2, 0x29D97757, "Conectarme a mi servidor",
                "Ya tienes Crewdeck en una computadora. Desde aquí abres el panel, entras a casa con la VPN, respaldas tus fotos y recibes avisos."));
        caja.addView(opcionCamino(1, R.drawable.ic_servidor_tel, 0xFF9FCB8A, 0x297FB069, "Usar este teléfono como servidor",
                "Sin computadora: el panel, los agentes, tus archivos y las apps viven en el teléfono. Cuando tengas una, lo pasas todo a ella."));
        caja.addView(opcionCamino(2, R.drawable.ic_monitoreo, 0xFF9FB0FF, 0x297B93FF, "Monitorear mis servidores",
                "Una pantalla fija, como una tablet junto al rack, con la salud de tus equipos: temperatura, discos, memoria y avisos cuando algo falla."));
        TextView aviso = texto("", 14, TERRACOTA, false);
        caja.addView(aviso);
        View relleno = new View(this);
        caja.addView(relleno, new LinearLayout.LayoutParams(1, 0, 1f));
        Button seguir = boton("Continuar", true, v -> {
            if (camino == 1) {
                String no = Servidor.noApto(this);
                if (no != null) { aviso.setText(Idioma.t(no)); return; }
                a.ponerLite(true);
                a.ponerPanel(Servidor.DIRECCION);
                Servidor.arrancar(this);
            } else if (camino == 2) a.ponerMonitorear(true);
            else a.ponerCliente();
            vista = "inicio";
            pintar();
        });
        ((LinearLayout.LayoutParams) seguir.getLayoutParams()).height = dp(56);
        caja.addView(seguir);
    }

    private View opcionCamino(int n, int ic, int color, int fondo, String titulo, String descripcion) {
        boolean elegido = camino == n;
        LinearLayout c = fila();
        c.setGravity(Gravity.TOP);
        GradientDrawable g = forma(elegido ? TARJETA2 : TARJETA, 20, 0);
        g.setStroke(dp(2), elegido ? TERRACOTA : BORDE);
        c.setBackground(toque(g));
        c.setPadding(dp(16), dp(16), dp(16), dp(16));
        c.addView(cuadroIcono(ic, color, fondo, 28, 52));
        LinearLayout col = columna();
        col.addView(textoSin(titulo, 17, TINTA, true));
        TextView d = textoSin(descripcion, 14, SUAVE, false);
        d.setPadding(0, dp(4), 0, 0);
        col.addView(d);
        LinearLayout.LayoutParams pc = peso();
        pc.leftMargin = dp(16);
        c.addView(col, pc);
        c.setClickable(true);
        c.setContentDescription(Idioma.t(titulo) + (elegido ? ", " + Idioma.t("elegida") : "") + ". " + Idioma.t(descripcion));
        c.setOnClickListener(v -> { camino = n; pintar(); });
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(-1, -2);
        p.topMargin = dp(12);
        c.setLayoutParams(p);
        return c;
    }

    private String firmaServidor = "";

    /** Crewdeck Lite, diseño aprobado (2026-12-23): tarjeta del servidor con interruptor, accesos y barra propia.
     *  Solo lo que funciona en el teléfono: nada de «necesitas una computadora». */
    private void tableroServidor() {
        boolean activo = a.servidorActivo(), cuenta = Servidor.conCuenta(this);
        // Tras actualizar la app Android no siempre avisa (MY_PACKAGE_REPLACED): si debía estar encendido y no lo está, se arranca.
        if (activo && !Servidor.enMarcha) Servidor.arrancar(this);
        firmaServidor = firma();
        cabecera(false);
        espacio(18);
        if (Servidor.traspasoA != null) {
            LinearLayout t = tarjeta();
            t.addView(textoSin("Pasando tus datos a " + Servidor.traspasoA, 16, TINTA, true));
            TextView d = textoSin("Escribe en la computadora la contraseña que pusiste aquí. Cuando acabe, este teléfono pasa a ser uno de sus equipos solo; mientras, todo sigue funcionando aquí.", 14, SUAVE, false);
            d.setPadding(0, dp(8), 0, 0);
            t.addView(d);
            caja.addView(t);
            espacio(14);
        }
        if (Servidor.avisoTraspaso != null) { caja.addView(texto(Servidor.avisoTraspaso, 14, TERRACOTA, false)); espacio(8); }
        if (activo && Servidor.error != null) {
            LinearLayout t = tarjeta();
            t.setBackground(forma(TARJETA, 22, TERRACOTA));
            t.addView(textoSin("El servidor no pudo arrancar", 17, TINTA, true));
            TextView reg = texto("", 12, SUAVE, false);
            reg.setTypeface(Typeface.MONOSPACE);
            ocultarSiVacio(reg);
            t.addView(boton("Reintentar", true, v -> { Servidor.error = null; Servidor.reintentar(this); pintar(); }));
            t.addView(boton("Ver el registro", false, v -> reg.setText(Servidor.registro(this))));
            t.addView(reg);
            caja.addView(t);
            espacio(14);
        } else if (activo && !cuenta) {
            tarjetaPrimerPaso();
            espacio(14);
        }
        tarjetaServidor(activo);
        if (activo && cuenta && Servidor.error == null) {
            espacio(14);
            LinearLayout r1 = fila(), r2 = fila();
            r1.setBaselineAligned(false);
            r2.setBaselineAligned(false);
            r1.addView(mosaico(R.drawable.ic_panel, "Panel", "Notas, equipos, ajustes", TEXTO3, v -> abrirLocal(null)), peso());
            r1.addView(new View(this), new LinearLayout.LayoutParams(dp(12), 1));
            r1.addView(mosaico(R.drawable.ic_apps, "Apps", "Instalar y manejar", TEXTO3, v -> abrirLocal("#/tienda")), peso());
            r2.addView(mosaico(R.drawable.ic_carpeta, "Archivos", "Mi carpeta", TEXTO3, v -> abrirLocal("#/archivos")), peso());
            r2.addView(new View(this), new LinearLayout.LayoutParams(dp(12), 1));
            r2.addView(mosaico(R.drawable.ic_respaldo, "Respaldo", "Copia cifrada", TEXTO3, v -> abrirLocal("#/respaldos")), peso());
            caja.addView(r1);
            espacio(12);
            caja.addView(r2);
        }
        if (activo && !getSystemService(PowerManager.class).isIgnoringBatteryOptimizations(getPackageName())) {
            espacio(14);
            caja.addView(tarjetaSegundoPlano());
        }
        refrescarServidor();
    }

    private void abrirLocal(String ruta) {
        Intent i = new Intent(this, Panel.class);
        if (ruta != null) i.putExtra("ruta", ruta);
        startActivity(i);
    }

    private void tarjetaPrimerPaso() {
        LinearLayout t = tarjeta();
        t.setBackground(forma(TARJETA, 22, TERRACOTA));
        LinearLayout f = fila();
        f.addView(cuadroIcono(R.drawable.ic_conectar, ACENTO2, 0x2ED97757, 26, 48));
        LinearLayout col = columna();
        col.addView(textoSin("Primer paso: tu cuenta", 17, TINTA, true));
        TextView sub = textoSin("El código ya va puesto", 14, SUAVE, false);
        sub.setPadding(0, dp(2), 0, 0);
        col.addView(sub);
        LinearLayout.LayoutParams pc = peso();
        pc.leftMargin = dp(14);
        f.addView(col, pc);
        t.addView(f);
        String c = Servidor.codigoPrimerArranque(this);
        if (!c.isEmpty()) {
            LinearLayout cod = fila();
            cod.setBackground(forma(TARJETA2, 12, 0));
            cod.setPadding(dp(12), dp(10), dp(12), dp(10));
            cod.addView(textoSin("Código de primer arranque", 13, TEXTO3, false), peso());
            TextView v = textoSin(c, 15, TINTA, true);
            v.setLetterSpacing(0.08f);
            cod.addView(v);
            LinearLayout.LayoutParams pcod = new LinearLayout.LayoutParams(-1, -2);
            pcod.topMargin = dp(12);
            t.addView(cod, pcod);
        }
        Button b = boton("Crear mi cuenta", true, v -> startActivity(new Intent(this, Panel.class).putExtra("primer_arranque", true)));
        b.setEnabled(Servidor.listo);
        t.addView(b);
        caja.addView(t);
    }

    private void tarjetaServidor(boolean on) {
        LinearLayout t = tarjeta();
        LinearLayout f = fila();
        f.addView(cuadroIcono(R.drawable.ic_servidor_tel, on ? ACENTO2 : TEXTO3, on ? 0x2ED97757 : 0xFF33332F, 26, 48));
        LinearLayout col = columna();
        col.addView(textoSin("Servidor", 17, TINTA, true));
        estado.setTextSize(14);
        estado.setTextColor(SUAVE);
        estado.setPadding(0, dp(2), 0, 0);
        estado.setText(Idioma.t(estadoServidor()));
        col.addView(estado);
        LinearLayout.LayoutParams pc = peso();
        pc.leftMargin = dp(14);
        f.addView(col, pc);
        f.addView(interruptor(on, true, on ? "Detener el servidor" : "Encender el servidor", v -> {
            if (on) {
                new android.app.AlertDialog.Builder(this)
                        .setTitle(Idioma.t("¿Detener el servidor?"))
                        .setMessage(Idioma.t("Nadie podrá entrar a Crewdeck ni a sus apps hasta que lo enciendas otra vez."))
                        .setNegativeButton(Idioma.t("Cancelar"), null)
                        .setPositiveButton(Idioma.t("Detener"), (d, w) -> { Servidor.detener(this); pintar(); })
                        .show();
                return;
            }
            String no = Servidor.noApto(this);
            if (no != null) { estado.setText(Idioma.t(no)); estado.setTextColor(TERRACOTA); return; }
            Servidor.arrancar(this);
            pintar();
        }));
        t.addView(f);
        if (on) {
            Intent bat = registerReceiver(null, new android.content.IntentFilter(Intent.ACTION_BATTERY_CHANGED));
            String bateria = "—", temp = "—";
            if (bat != null) {
                int nivel = bat.getIntExtra(android.os.BatteryManager.EXTRA_LEVEL, -1), escala = bat.getIntExtra(android.os.BatteryManager.EXTRA_SCALE, 100);
                boolean carga = bat.getIntExtra(android.os.BatteryManager.EXTRA_PLUGGED, 0) != 0;
                if (nivel >= 0 && escala > 0) bateria = Math.round(nivel * 100f / escala) + " %" + (carga ? " +" : "");
                int dec = bat.getIntExtra(android.os.BatteryManager.EXTRA_TEMPERATURE, Integer.MIN_VALUE);
                if (dec != Integer.MIN_VALUE) temp = Math.round(dec / 10f) + " °C";
            }
            android.os.StatFs fs = new android.os.StatFs(getFilesDir().getAbsolutePath());
            String libre = Math.round(fs.getAvailableBytes() / 1e9) + " GB";
            LinearLayout chips = fila();
            chips.setBaselineAligned(false);
            chips.setPadding(0, dp(14), 0, 0);
            chips.addView(chip("Batería", bateria, null), peso());
            chips.addView(new View(this), new LinearLayout.LayoutParams(dp(8), 1));
            chips.addView(chip("Temperatura", temp, null), peso());
            chips.addView(new View(this), new LinearLayout.LayoutParams(dp(8), 1));
            chips.addView(chip("Libre", libre, null), peso());
            t.addView(chips);
            // Abrir o cerrar a la red de casa, en una sola fila que se toca.
            boolean red = a.servidorRed();
            String ip = ipWifi();
            LinearLayout fr = fila();
            fr.setBackground(toque(forma(TARJETA2, 12, 0)));
            fr.setPadding(dp(12), dp(10), dp(12), dp(10));
            fr.addView(icono(R.drawable.ic_wifi, SUAVE, 20));
            LinearLayout cr = columna();
            cr.addView(textoSin(red ? "Abierto en la red de casa" : "Solo en este teléfono", 14, TINTA, true));
            TextView sr = textoSin(red ? (ip == null ? "Ahora sin wifi" : "https://" + ip + ":" + Servidor.PUERTO) : "Ábrelo para entrar desde otro equipo de casa", 12, TEXTO3, false);
            sr.setPadding(0, dp(2), 0, 0);
            cr.addView(sr);
            LinearLayout.LayoutParams pcr = peso();
            pcr.leftMargin = dp(12);
            fr.addView(cr, pcr);
            fr.addView(textoSin(red ? "Cerrar" : "Abrir", 13, ACENTO2, true));
            fr.setClickable(true);
            fr.setContentDescription(Idioma.t(red ? "Cerrar a la red de casa" : "Abrir a la red de casa"));
            fr.setOnClickListener(v -> { a.ponerServidorRed(!red); Servidor.reiniciar(this); pintar(); });
            LinearLayout.LayoutParams pfr = new LinearLayout.LayoutParams(-1, -2);
            pfr.topMargin = dp(8);
            t.addView(fr, pfr);
        }
        caja.addView(t);
    }

    private View tarjetaSegundoPlano() {
        LinearLayout t = tarjeta();
        LinearLayout f = fila();
        f.addView(icono(R.drawable.ic_escudo, ACENTO2, 24));
        TextView ti = textoSin("Que siga encendido", 16, TINTA, true);
        LinearLayout.LayoutParams p = peso();
        p.leftMargin = dp(12);
        f.addView(ti, p);
        t.addView(f);
        TextView d = textoSin("Para que Android no lo cierre con la pantalla apagada, permite que funcione en segundo plano.", 14, SUAVE, false);
        d.setPadding(0, dp(8), 0, 0);
        t.addView(d);
        t.addView(boton("Permitir en segundo plano", false, v -> startActivity(new Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:" + getPackageName())))));
        return t;
    }

    private String estadoServidor() {
        if (!a.servidorActivo()) return "Detenido · toca para encender";
        if (Servidor.listo) return "Encendido";
        return !Servidor.enMarcha || "Apagado".equals(Servidor.estado) ? "Arrancando…" : Servidor.estado;
    }

    /** Ajustes del modo servidor: cuidados del teléfono y detenerlo. */
    private void seccionServidorAjustes() {
        firmaServidor = firma();
        boolean activo = a.servidorActivo();
        if (activo && !getSystemService(PowerManager.class).isIgnoringBatteryOptimizations(getPackageName())) { caja.addView(tarjetaSegundoPlano()); espacio(14); }
        caja.addView(texto("Cuidados del teléfono", 18, TINTA, true));
        caja.addView(texto("Se detiene solo si el teléfono pasa de 48 °C o le queda menos del 10 % sin enchufar, y vuelve solo.", 14, SUAVE, false));
        if (Servidor.conCuenta(this)) caja.addView(texto("Si desinstalas la app, Android borra el servidor con todos sus datos. Haz respaldos desde Inicio → Respaldo.", 14, TERRACOTA, false));
        caja.addView(boton("Más ajustes en el panel", false, v -> abrirLocal("#/ajustes")));
        if (activo) caja.addView(boton("Detener el servidor", false, v -> new android.app.AlertDialog.Builder(this)
                .setTitle(Idioma.t("¿Detener el servidor?"))
                .setMessage(Idioma.t("Nadie podrá entrar a Crewdeck ni a sus apps hasta que lo enciendas otra vez."))
                .setNegativeButton(Idioma.t("Cancelar"), null)
                .setPositiveButton(Idioma.t("Detener"), (d, w) -> { Servidor.detener(this); ir("inicio"); })
                .show()));
        refrescarServidor();
    }

    /** Barra de abajo del modo servidor: Inicio, Apps, Archivos y Ajustes. */
    private View barraServidor() {
        LinearLayout b = fila();
        b.setBackgroundColor(OSCURO);
        b.setPadding(dp(6), dp(6), dp(6), dp(8));
        b.addView(pestana(R.drawable.ic_inicio, "Inicio", "inicio".equals(vista), v -> ir("inicio")), peso());
        b.addView(pestana(R.drawable.ic_apps, "Apps", false, v -> abrirLocal("#/tienda")), peso());
        b.addView(pestana(R.drawable.ic_carpeta, "Archivos", false, v -> abrirLocal("#/archivos")), peso());
        b.addView(pestana(R.drawable.ic_ajustes, "Ajustes", "ajustes".equals(vista), v -> ir("ajustes")), peso());
        LinearLayout con = columna();
        View borde = new View(this);
        borde.setBackgroundColor(BORDE);
        con.addView(borde, new LinearLayout.LayoutParams(-1, dp(1)));
        con.addView(b);
        return con;
    }

    /** Lo que cambia los botones: si cambia, se vuelve a pintar la pantalla; si no, solo el texto del estado. */
    private String firma() {
        return a.lite() + "|" + (Servidor.traspasoA != null) + "|" + a.servidorActivo() + "|" + Servidor.conCuenta(this) + "|" + Servidor.listo + "|" + (Servidor.error != null) + "|" + a.vinculado() + "|" + a.servidorRed();
    }

    private void refrescarServidor() {
        if (!firma().equals(firmaServidor)) { pintar(); return; }
        if ("inicio".equals(vista)) estado.setText(Idioma.t(estadoServidor()));
        h.postDelayed(this::refrescarServidor, 2000);
    }

    /** L4: los datos de cuando este teléfono era el servidor siguen aquí hasta que se borren a propósito. */
    private void seccionServidorAntes() {
        View linea = new View(this);
        linea.setBackgroundColor(BORDE);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-1, dp(1));
        lp.topMargin = dp(20);
        lp.bottomMargin = dp(12);
        caja.addView(linea, lp);
        caja.addView(texto("El servidor de antes", 18, TINTA, true));
        if (Servidor.avisoTraspaso != null) caja.addView(texto(Servidor.avisoTraspaso, 14, TINTA, false));
        caja.addView(texto("Este teléfono fue tu servidor y sus datos siguen aquí, por si quieres volver atrás.", 14, SUAVE, false));
        caja.addView(boton("Volver a usarlo como servidor", false, v -> new android.app.AlertDialog.Builder(this)
                .setTitle(Idioma.t("¿Volver a usar este teléfono como servidor?"))
                .setMessage(Idioma.t("Dejará de ser un equipo de " + a.servidor() + " y volverá a ser tu servidor con los datos de antes. Lo que hayas cambiado en la computadora desde entonces no estará aquí."))
                .setNegativeButton(Idioma.t("Cancelar"), null)
                .setPositiveButton(Idioma.t("Volver"), (d, w) -> volverAServidor())
                .show()));
        caja.addView(boton("Borrar el servidor de antes", false, v -> {
            EditText e = campo("Escribe BORRAR", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS);
            new android.app.AlertDialog.Builder(this)
                    .setTitle(Idioma.t("Borrar el servidor de antes"))
                    .setMessage(Idioma.t("Se borran del teléfono las cuentas, notas y demás datos de cuando era el servidor. Tu Crewdeck en la computadora no cambia. No se puede deshacer."))
                    .setView(e)
                    .setNegativeButton(Idioma.t("Cancelar"), null)
                    .setPositiveButton(Idioma.t("Borrar"), (d, w) -> {
                        if (!"BORRAR".equals(e.getText().toString().trim().toUpperCase())) { estado.setText(Idioma.t("No se borró nada: hay que escribir BORRAR.")); return; }
                        new Thread(() -> {
                            try { Motor.borrar(Servidor.carpeta(this)); } catch (Exception ignorar) { }
                            a.olvidarVinculoLocal();
                            h.post(this::pintar);
                        }).start();
                    })
                    .show();
        }));
    }

    /** Vuelta atrás: se da de baja en la computadora y el teléfono vuelve a ser el servidor con sus datos. */
    private void volverAServidor() {
        String no = Servidor.noApto(this);
        if (no != null) { estado.setText(Idioma.t(no)); return; }
        estado.setText(Idioma.t("Volviendo…"));
        new Thread(() -> {
            Servidor.volver(this);
            h.post(this::pintar);
        }).start();
    }

    static String ipWifi() {
        try {
            for (java.net.NetworkInterface n : java.util.Collections.list(java.net.NetworkInterface.getNetworkInterfaces()))
                if (n.isUp() && !n.isLoopback()) for (java.net.InetAddress i : java.util.Collections.list(n.getInetAddresses()))
                    if (i instanceof java.net.Inet4Address && i.isSiteLocalAddress()) return i.getHostAddress();
        } catch (Exception ignorar) { }
        return null;
    }

    /** El panel de Crewdeck (chat, aprobaciones…) y sus avisos como notificaciones. */
    private void seccionPanel() {
        caja.addView(texto("Panel", 18, TINTA, true));
        String ps = a.panelServidor();
        if (ps.isEmpty()) {
            caja.addView(texto("Abre Crewdeck en la app con tu usuario: chat con los agentes, aprobaciones y lo demás, con avisos en el teléfono.", 14, SUAVE, false));
            EditText dir = campo("Dirección (http://192.168.0.10:8080)", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
            if (!a.servidor().isEmpty()) dir.setText(a.servidor());
            caja.addView(dir);
            TextView aviso = texto("", 14, TERRACOTA, false);
            ocultarSiVacio(aviso);
            caja.addView(boton("Usar el panel", true, v -> {
                String s = dir.getText().toString().trim().replaceAll("/+$", "");
                if (!(s.startsWith("http://") || s.startsWith("https://"))) { aviso.setText(Idioma.t("La dirección empieza por http:// o https://")); return; }
                aviso.setText(Idioma.t("Comprobando…"));
                new Thread(() -> {
                    // Punto 7: con HTTPS, la primera vez se fija la huella de su llave (como SSH) y se enseña.
                    String[] dx = Fijada.descubrir(this, s, null);
                    h.post(() -> {
                        String final_ = dx == null ? s : dx[0];
                        a.ponerPanel(final_);
                        if (dx != null && !dx[1].isEmpty()) Toast.makeText(this, Idioma.t("Conexión cifrada. Huella del servidor:") + " " + Fijada.corta(dx[1]), Toast.LENGTH_LONG).show();
                        startActivity(new Intent(this, Panel.class));
                        pintar();
                    });
                }).start();
            }));
            caja.addView(aviso);
        } else {
            caja.addView(texto(ps, 14, SUAVE, false));
            caja.addView(boton("Abrir el panel", true, v -> startActivity(new Intent(this, Panel.class))));
            boolean on = a.panelAvisos();
            caja.addView(boton(on ? "Avisos en el teléfono: activados" : "Activar avisos en el teléfono", !on, v -> cambiarAvisos(!on)));
            if (on) {
                TextView ea = texto("Avisos: " + Avisos.estado + ". Qué avisos llegan se elige en el panel: Ajustes → Avisos.", 13, SUAVE, false);
                caja.addView(ea);
                // El servicio cambia de estado solo (conectando, recibiendo…): se repinta mientras la línea esté en pantalla.
                Runnable[] r = new Runnable[1];
                r[0] = () -> {
                    if (!ea.isAttachedToWindow()) return;
                    ea.setText(Idioma.t("Avisos: " + Avisos.estado + ". Qué avisos llegan se elige en el panel: Ajustes → Avisos."));
                    h.postDelayed(r[0], 2000);
                };
                h.postDelayed(r[0], 2000);
            }
            caja.addView(boton("Usar otra dirección", false, v -> {
                a.quitarPanel();
                stopService(new Intent(this, Avisos.class));
                android.webkit.CookieManager.getInstance().removeAllCookies(null);
                pintar();
            }));
        }
        View linea = new View(this);
        linea.setBackgroundColor(BORDE);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-1, dp(1));
        lp.topMargin = dp(20);
        lp.bottomMargin = dp(12);
        caja.addView(linea, lp);
    }

    private void cambiarAvisos(boolean si) {
        a.ponerAvisos(si);
        if (!si) { stopService(new Intent(this, Avisos.class)); pintar(); return; }
        String s = a.panelServidor();
        if (!Avisos.haySesion(s)) {
            estado.setText(Idioma.t("Primero inicia sesión en el panel."));
            startActivity(new Intent(this, Panel.class));
            pintar();
            return;
        }
        Avisos.arrancar(this);
        pintar();
    }

    private void refrescar() {
        estado.setText(Idioma.t("Estado: " + Agente.estado));
        h.postDelayed(this::refrescar, 2000);
    }

    @Override
    protected void onDestroy() {
        h.removeCallbacksAndMessages(null);
        super.onDestroy();
    }

    private void vincular(String servidor, String codigo, String nombre, String modos) {
        String s0 = servidor.trim().replaceAll("/+$", "");
        String c = codigo.trim().toUpperCase();
        if (!(s0.startsWith("http://") || s0.startsWith("https://")) || c.isEmpty()) {
            estado.setText(Idioma.t("La dirección empieza por http:// y el código sale en Crewdeck."));
            return;
        }
        String yo = nombre != null && !nombre.trim().isEmpty() ? nombre.trim() : nombreEquipo();
        estado.setText(Idioma.t("Vinculando…"));
        new Thread(() -> {
            String[] dx = Fijada.descubrir(this, s0, null);
            if (dx == null) { h.post(() -> estado.setText(Idioma.t("La huella del servidor cambió: no se vincula."))); return; }
            final String s = dx[0];
            Red.Respuesta r;
            try {
                r = Red.pedir("POST", s + "/api/equipo-agente/vincular", null,
                        new JSONObject().put("codigo", c).put("nombre", yo).put("version", "android-" + BuildConfigVersion.nombre(this)), 30);
            } catch (Exception e) {
                r = new Red.Respuesta(0, null);
            }
            Red.Respuesta f = r;
            h.post(() -> {
                if (f.bien() && f.json != null && !f.json.optString("token").isEmpty()) {
                    a.vincular(s, f.json.optString("token"), f.json.optLong("id"), f.json.optString("nombre", yo), modos == null ? "vigilante" : modos);
                    pintar();
                } else {
                    estado.setText(Idioma.t("No se pudo vincular: " + f.error()));
                }
            });
        }).start();
    }

    private String nombreEquipo() {
        String n = Settings.Global.getString(getContentResolver(), Settings.Global.DEVICE_NAME);
        return n != null && !n.isEmpty() ? n : Build.MODEL;
    }

    private void desvincular() {
        String servidor = a.servidor(), token = a.token();
        new Thread(() -> {
            Red.pedir("POST", servidor + "/api/equipo-agente/baja", token, new JSONObject(), 15);
            h.post(() -> {
                a.olvidar();
                stopService(new Intent(this, Agente.class));
                pintar();
            });
        }).start();
    }
}
