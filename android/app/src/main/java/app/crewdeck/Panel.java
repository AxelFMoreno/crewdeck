package app.crewdeck;

import android.app.Activity;
import android.content.Intent;
import android.graphics.Color;
import android.net.Uri;
import android.os.Bundle;
import android.webkit.CookieManager;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;

/**
 * El panel de Crewdeck dentro de la app (X6): chat, aprobaciones y todo lo demás, con la sesión del usuario.
 * Solo navega dentro de su Crewdeck; los demás enlaces se abren en el navegador. Si llega con `ruta` (p. ej. `#/chat/3`
 * desde una notificación), va directo ahí.
 */
public class Panel extends Activity {
    static final int ELEGIR = 7;
    private WebView web;
    private ValueCallback<Uri[]> eligiendo;
    /** Lo que se ve ahora en pantalla (null si el panel no está delante): Avisos no avisa de la sala que ya tienes abierta. */
    static volatile String visible;
    private boolean delante;

    @Override
    protected void onCreate(Bundle b) {
        Idioma.iniciar(this);
        super.onCreate(b);
        String servidor = new Ajustes(this).panelServidor();
        if (servidor.isEmpty()) { finish(); return; }
        web = new WebView(this);
        web.setBackgroundColor(Color.parseColor("#FFF6EE"));
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setAllowFileAccess(false);
        s.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        CookieManager.getInstance().setAcceptCookie(true);
        web.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest r) {
                String u = r.getUrl().toString();
                if (u.startsWith(servidor + "/") || u.equals(servidor)) return false;
                // «Mis apps» abre por el intermediario en otro puerto del mismo equipo: también dentro.
                if (mismoEquipo(servidor, r.getUrl())) return false;
                try { startActivity(new Intent(Intent.ACTION_VIEW, r.getUrl())); } catch (Exception ignorar) { }
                return true;
            }

            @Override
            public void onReceivedSslError(WebView v, android.webkit.SslErrorHandler hd, android.net.http.SslError e) {
                // Certificado propio de Crewdeck: solo si su llave es la fijada para este servidor (punto 7).
                if (Fijada.aceptable(Panel.this, e)) { hd.proceed(); return; }
                hd.cancel();
                String m = Idioma.t("El servidor presentó un certificado que este teléfono no conoce, así que no se abre el panel. Si reinstalaste Crewdeck en otro equipo, vuelve a conectar el teléfono con el QR de Ajustes → Mis dispositivos. Si no, alguien podría estar en medio de la red.");
                v.loadDataWithBaseURL(null, "<html><body style='font:16px sans-serif;padding:32px;background:#FFF6EE;color:#3d2a20'><h3>" + Idioma.t("Certificado desconocido") + "</h3><p>" + android.text.Html.escapeHtml(m) + "</p></body></html>", "text/html", "utf-8", null);
            }

            @Override
            public void doUpdateVisitedHistory(WebView v, String url, boolean recarga) {
                if (delante) visible = url;
            }

            @Override
            public void onPageFinished(WebView v, String url) {
                CookieManager.getInstance().flush();
                // Con la sesión iniciada, los avisos en el teléfono pueden arrancar.
                if (new Ajustes(Panel.this).panelAvisos() && Avisos.haySesion(servidor)) Avisos.arrancar(Panel.this);
            }
        });
        web.setWebChromeClient(new WebChromeClient() {
            @Override
            public boolean onShowFileChooser(WebView v, ValueCallback<Uri[]> cb, FileChooserParams p) {
                if (eligiendo != null) eligiendo.onReceiveValue(null);
                eligiendo = cb;
                try { startActivityForResult(p.createIntent(), ELEGIR); } catch (Exception e) { eligiendo = null; return false; }
                return true;
            }
        });
        // Android 15+ dibuja la app de borde a borde: sin esto, la cabecera del panel quedaba debajo de la barra de estado
        // (visto en el S23). El marco deja el hueco de las barras del sistema con el color de fondo del panel.
        android.widget.FrameLayout marco = new android.widget.FrameLayout(this);
        marco.setBackgroundColor(0xFF262624);
        marco.setOnApplyWindowInsetsListener((v, in) -> {
            v.setPadding(in.getSystemWindowInsetLeft(), in.getSystemWindowInsetTop(), in.getSystemWindowInsetRight(), in.getSystemWindowInsetBottom());
            return in.consumeSystemWindowInsets();
        });
        marco.addView(web, new android.widget.FrameLayout.LayoutParams(-1, -1));
        setContentView(marco);
        web.loadUrl(servidor + "/" + ruta(getIntent()) + codigo(servidor, getIntent()));
    }

    static boolean mismoEquipo(String servidor, Uri u) {
        Uri s = Uri.parse(servidor);
        return s.getHost() != null && s.getHost().equalsIgnoreCase(u.getHost()) && ("http".equals(u.getScheme()) || "https".equals(u.getScheme()));
    }

    private static String ruta(Intent i) {
        String r = i == null ? null : i.getStringExtra("ruta");
        return r != null && r.matches("#/[A-Za-z0-9/_-]{0,80}") ? r : "";
    }

    /**
     * Crewdeck Lite: el código de primer arranque ya puesto en el asistente (no hay terminal donde buscarlo). Va tras `#`,
     * así que no sale del teléfono, y solo hacia el núcleo de este mismo teléfono.
     */
    private String codigo(String servidor, Intent i) {
        if (!Servidor.DIRECCION.equals(servidor) || i == null || !i.getBooleanExtra("primer_arranque", false)) return "";
        String c = Servidor.codigoPrimerArranque(this);
        return c.matches("[A-Za-z0-9-]{4,64}") ? "#codigo=" + c : "";
    }

    @Override
    protected void onResume() {
        super.onResume();
        delante = true;
        if (web != null) visible = web.getUrl();
    }

    @Override
    protected void onPause() {
        delante = false;
        visible = null;
        super.onPause();
    }

    /** ¿Está delante el chat de esa sala? (la URL termina en #/chat/<sala>). */
    static boolean salaAbierta(long sala) {
        String v = visible;
        return v != null && sala > 0 && v.endsWith("#/chat/" + sala);
    }

    @Override
    protected void onNewIntent(Intent i) {
        super.onNewIntent(i);
        String r = ruta(i);
        if (!r.isEmpty() && web != null) web.evaluateJavascript("location.hash=" + org.json.JSONObject.quote(r.substring(1)), null);
    }

    @Override
    protected void onActivityResult(int pedido, int resultado, Intent datos) {
        if (pedido == ELEGIR && eligiendo != null) {
            eligiendo.onReceiveValue(WebChromeClient.FileChooserParams.parseResult(resultado, datos));
            eligiendo = null;
        } else super.onActivityResult(pedido, resultado, datos);
    }

    @Override
    public void onBackPressed() {
        if (web != null && web.canGoBack()) web.goBack(); else super.onBackPressed();
    }

    @Override
    protected void onDestroy() {
        if (web != null) web.destroy();
        super.onDestroy();
    }
}
