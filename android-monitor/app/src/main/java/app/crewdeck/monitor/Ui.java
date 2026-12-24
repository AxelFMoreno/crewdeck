package app.crewdeck.monitor;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;


/** Colores, fuentes y vistas propias (anillos, barras, historial, botón «mantén pulsado»). Vienen de Rack. */
final class Ui {
    private Ui() { }

    public static final int FONDO = 0xFF0B0F14, SUP = 0xFF121820, SUP2 = 0xFF1A222C, LINEA = 0xFF26303C, RIEL = 0xFF080B0F;
    public static final int TEXTO = 0xFFE8EDF3, SUAVE = 0xFF94A0AE, TENUE = 0xFF5F6B79;
    public static final int OK = 0xFF34D399, AVISO = 0xFFFBBF24, MAL = 0xFFF87171, AZUL = 0xFF60A5FA, MORADO = 0xFFA78BFA,
            TURQUESA = 0xFF2DD4BF, ROSA = 0xFFF472B6, NARANJA = 0xFFB4532A;

    // Iconos (Material Symbols Rounded, por código)
    public static final String I_DNS = "", I_STORAGE = "", I_MEMORY = "", I_TERMINAL = "", I_MOVIL = "",
            I_INICIO = "", I_PRINT = "", I_DOCKER = "", I_AVISOS = "", I_NOCHE = "", I_OK = "",
            I_DISCO = "", I_ERROR = "", I_BACKUP = "", I_PAUSA = "", I_LUZ = "", I_PARAR = "",
            I_FOTO = "", I_ATRAS = "", I_APAGAR = "", I_REINICIAR = "", I_CONSOLA = "",
            I_ESCRITORIO = "", I_AJUSTES = "", I_PLAY = "", I_STOP = "", I_PUNTO = "",
            I_SIN_CAM = "", I_SIN_RED = "", I_AVISO = "", I_VEL = "", I_CLIMA = "";

    public static Typeface normal, semi, negrita, simbolos;
    public static float d = 1f;

    public static void iniciar(Context c) {
        // El diseño está hecho a 1280×800: todo se escala al lado largo real de la pantalla (no a la densidad)
        android.util.DisplayMetrics m = c.getResources().getDisplayMetrics();
        d = Math.max(m.widthPixels, m.heightPixels) / 1280f;
        try {
            normal = Typeface.createFromAsset(c.getAssets(), "inter-400.ttf");
            semi = Typeface.createFromAsset(c.getAssets(), "inter-600.ttf");
            negrita = Typeface.createFromAsset(c.getAssets(), "inter-800.ttf");
            simbolos = Typeface.createFromAsset(c.getAssets(), "simbolos.ttf");
        } catch (Exception e) { normal = semi = negrita = Typeface.DEFAULT; simbolos = Typeface.DEFAULT; }
    }

    public static int dp(float v) { return Math.round(v * d); }

    public static TextView texto(Context c, String t, float sp, int color, Typeface f) {
        TextView v = new TextView(c);
        v.setText(t); v.setTextSize(TypedValue.COMPLEX_UNIT_PX, sp * d); v.setTextColor(color); v.setTypeface(f);
        v.setIncludeFontPadding(false); v.setSingleLine(false);
        return v;
    }
    public static TextView icono(Context c, String cod, float sp, int color) {
        TextView v = texto(c, cod, sp, color, simbolos); v.setGravity(Gravity.CENTER); return v;
    }

    public static GradientDrawable fondo(int color, float radio) {
        GradientDrawable g = new GradientDrawable(); g.setColor(color); g.setCornerRadius(dp(radio)); return g;
    }
    public static GradientDrawable tarjeta() {
        GradientDrawable g = fondo(SUP, 18); g.setStroke(dp(1), LINEA); return g;
    }
    public static int alfa(int color, float a) { return (color & 0x00FFFFFF) | (Math.round(a * 255) << 24); }

    /** Chip de estado: punto + texto con fondo translúcido del mismo color. */
    public static TextView chip(Context c, String t, int color) {
        TextView v = texto(c, "●  " + t, 12.5f, color, negrita);
        v.setBackgroundDrawable(fondo(alfa(color, .14f), 14));
        v.setPadding(dp(10), dp(5), dp(10), dp(5)); v.setSingleLine(true);
        return v;
    }

    public static LinearLayout fila(Context c) { LinearLayout l = new LinearLayout(c); l.setOrientation(LinearLayout.HORIZONTAL); l.setGravity(Gravity.CENTER_VERTICAL); return l; }
    public static LinearLayout columna(Context c) { LinearLayout l = new LinearLayout(c); l.setOrientation(LinearLayout.VERTICAL); return l; }
    public static LinearLayout.LayoutParams lp(int w, int h) { return new LinearLayout.LayoutParams(w, h); }
    public static LinearLayout.LayoutParams peso(float p) { return new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, p); }
    public static LinearLayout.LayoutParams pesoV(float p) { return new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, p); }
    public static LinearLayout.LayoutParams margen(LinearLayout.LayoutParams l, int iz, int ar, int de, int ab) { l.setMargins(dp(iz), dp(ar), dp(de), dp(ab)); return l; }

    /** Color según umbrales (verde / ámbar / rojo). */
    public static int nivel(double v, double aviso, double mal, int base) { return Double.isNaN(v) ? TENUE : v >= mal ? MAL : v >= aviso ? AVISO : base; }

    // ---------------- Anillo ----------------
    public static class Anillo extends View {
        private final Paint p = new Paint(Paint.ANTI_ALIAS_FLAG), t = new Paint(Paint.ANTI_ALIAS_FLAG);
        private float valor = Float.NaN; private int color = AZUL; private String etiqueta = "", texto = "—";
        private final RectF r = new RectF();
        public Anillo(Context c) { super(c); t.setTextAlign(Paint.Align.CENTER); }
        public void poner(double v, String txt, int col, String et) { valor = (float) v; texto = txt; color = col; etiqueta = et; invalidate(); }
        @Override protected void onDraw(Canvas c) {
            int w = getWidth(), h = getHeight(); float lado = Math.min(w, h - dp(18)); float g = lado * .1f;
            float cx = w / 2f, cy = lado / 2f;
            r.set(cx - lado / 2 + g, cy - lado / 2 + g, cx + lado / 2 - g, cy + lado / 2 - g);
            p.setStyle(Paint.Style.STROKE); p.setStrokeWidth(g); p.setStrokeCap(Paint.Cap.ROUND);
            p.setColor(SUP2); c.drawArc(r, 0, 360, false, p);
            if (!Float.isNaN(valor)) { p.setColor(color); c.drawArc(r, -90, Math.max(2, Math.min(100, valor)) * 3.6f, false, p); }
            t.setColor(TEXTO); t.setTypeface(negrita); t.setTextSize(lado * .22f);
            c.drawText(texto, cx, cy + t.getTextSize() * .36f, t);
            t.setColor(SUAVE); t.setTypeface(semi); t.setTextSize(dp(11));
            c.drawText(etiqueta, cx, lado + dp(14), t);
        }
    }

    // ---------------- Barras (CPU por núcleo) ----------------
    public static class Barras extends View {
        private double[] v = new double[0]; private final Paint p = new Paint(Paint.ANTI_ALIAS_FLAG); private final RectF r = new RectF();
        public Barras(Context c) { super(c); }
        public void poner(double[] valores) { v = valores; invalidate(); }
        @Override protected void onDraw(Canvas c) {
            if (v.length == 0) return; float w = getWidth(), h = getHeight(), hueco = dp(5), ancho = (w - hueco * (v.length - 1)) / v.length;
            for (int i = 0; i < v.length; i++) {
                float x = i * (ancho + hueco); p.setColor(SUP2); r.set(x, 0, x + ancho, h); c.drawRoundRect(r, dp(4), dp(4), p);
                double val = Double.isNaN(v[i]) ? 0 : v[i]; float alto = (float) Math.max(3, Math.min(100, val)) / 100f * h;
                p.setColor(nivel(val, 70, 90, AZUL)); r.set(x, h - alto, x + ancho, h); c.drawRoundRect(r, dp(4), dp(4), p);
            }
        }
    }

    // ---------------- Barra de progreso ----------------
    public static class Progreso extends View {
        private float v; private int color = AZUL; private final Paint p = new Paint(Paint.ANTI_ALIAS_FLAG); private final RectF r = new RectF();
        public Progreso(Context c) { super(c); }
        public void poner(double val, int col) { v = (float) (Double.isNaN(val) ? 0 : Math.max(0, Math.min(100, val))); color = col; invalidate(); }
        @Override protected void onDraw(Canvas c) {
            float w = getWidth(), h = getHeight(); p.setColor(SUP2); r.set(0, 0, w, h); c.drawRoundRect(r, h / 2, h / 2, p);
            if (v > 0) { p.setColor(color); r.set(0, 0, Math.max(h, w * v / 100f), h); c.drawRoundRect(r, h / 2, h / 2, p); }
        }
    }

    // ---------------- Historial (área) ----------------
    /** Una serie de 0 a 100 (p. ej. CPU de la última hora); los huecos (NaN) cortan la línea. */
    public static class Historial extends View {
        private double[] v = new double[0]; private int color = AZUL;
        private final Paint p = new Paint(Paint.ANTI_ALIAS_FLAG), f = new Paint(Paint.ANTI_ALIAS_FLAG);
        public Historial(Context c) { super(c); }
        public void poner(double[] valores, int col) { v = valores; color = col; invalidate(); }
        @Override protected void onDraw(Canvas c) {
            float w = getWidth(), h = getHeight();
            p.setStyle(Paint.Style.STROKE); p.setStrokeWidth(Math.max(1, dp(1))); p.setColor(LINEA);
            for (int i = 1; i < 4; i++) c.drawLine(0, h * i / 4f, w, h * i / 4f, p);
            if (v.length < 2) return;
            android.graphics.Path linea = new android.graphics.Path(), area = new android.graphics.Path();
            boolean dentro = false; float x0 = 0, xa = 0;
            for (int i = 0; i < v.length; i++) {
                float x = w * i / (v.length - 1f);
                if (Double.isNaN(v[i])) { if (dentro) { area.lineTo(xa, h); area.lineTo(x0, h); area.close(); } dentro = false; continue; }
                float y = h - (float) Math.max(0, Math.min(100, v[i])) / 100f * (h - dp(2)) - dp(1);
                if (!dentro) { linea.moveTo(x, y); area.moveTo(x, y); x0 = x; dentro = true; } else { linea.lineTo(x, y); area.lineTo(x, y); }
                xa = x;
            }
            if (dentro) { area.lineTo(xa, h); area.lineTo(x0, h); area.close(); }
            f.setStyle(Paint.Style.FILL); f.setColor(alfa(color, .16f)); c.drawPath(area, f);
            p.setColor(color); p.setStrokeWidth(dp(2)); p.setStrokeJoin(Paint.Join.ROUND); c.drawPath(linea, p);
        }
    }

    // ---------------- Botón «mantén pulsado» ----------------
    /** Para acciones peligrosas: hay que mantenerlo pulsado (por defecto 2 s); la barra inferior muestra el avance. */
    public static class Mantener extends LinearLayout {
        public interface Accion { void hecha(); }
        private final Paint p = new Paint(); private long desde; private final Handler h = new Handler(Looper.getMainLooper());
        private Accion accion; private long ms = 2000; private int color;
        private final Runnable tic = new Runnable() { public void run() { invalidate(); if (desde > 0) { if (SystemClock.uptimeMillis() - desde >= ms) { desde = 0; invalidate(); if (accion != null) accion.hecha(); } else h.postDelayed(this, 30); } } };
        public Mantener(Context c, String ico, String t, int color, int fondoColor, boolean mantener, Accion a) {
            super(c); this.color = color; accion = a; if (!mantener) ms = 0;
            setOrientation(HORIZONTAL); setGravity(Gravity.CENTER); setWillNotDraw(false);
            setBackgroundDrawable(fondo(fondoColor, 16)); setMinimumHeight(dp(58));
            addView(icono(c, ico, 24, color)); TextView tv = texto(c, "  " + t, 16, color, negrita); addView(tv);
        }
        @Override public boolean onTouchEvent(MotionEvent e) {
            if (e.getAction() == MotionEvent.ACTION_DOWN) {
                if (ms == 0) { if (accion != null) accion.hecha(); return true; }
                desde = SystemClock.uptimeMillis(); h.post(tic); return true;
            }
            if (e.getAction() == MotionEvent.ACTION_UP || e.getAction() == MotionEvent.ACTION_CANCEL) { desde = 0; invalidate(); return true; }
            return true;
        }
        @Override protected void dispatchDraw(Canvas c) {
            super.dispatchDraw(c);
            if (desde > 0) { float f = Math.min(1f, (SystemClock.uptimeMillis() - desde) / (float) ms); p.setColor(color); c.drawRect(0, getHeight() - dp(5), getWidth() * f, getHeight(), p); }
        }
    }

    public static View boton(Context c, String ico, String t, int color, int fondoColor, View.OnClickListener l) {
        LinearLayout b = fila(c); b.setGravity(Gravity.CENTER); b.setBackgroundDrawable(fondo(fondoColor, 16)); b.setMinimumHeight(dp(58));
        b.setPadding(dp(12), 0, dp(12), 0);
        b.addView(icono(c, ico, 24, color)); b.addView(texto(c, "  " + t, 16, color, negrita)); b.setOnClickListener(l); return b;
    }
}
