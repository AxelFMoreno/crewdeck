package app.crewdeck;

import android.app.Activity;
import android.graphics.Color;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.TextView;

/**
 * Monitor a pantalla completa (tablet del rack, teléfono viejo): pide a Crewdeck una entrada de un solo uso con el token
 * del agente y abre la vista de monitor (solo lectura). La pantalla no se apaga; el modo noche lo pone la vista web.
 */
public class Monitor extends Activity {
    private final Handler h = new Handler(Looper.getMainLooper());
    private WebView web;

    @Override
    protected void onCreate(Bundle b) {
        Idioma.iniciar(this);
        super.onCreate(b);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        web = new WebView(this);
        web.setBackgroundColor(Color.BLACK);
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setAllowFileAccess(false);
        s.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        // Solo navega dentro de su Crewdeck.
        String servidor = new Ajustes(this).servidor();
        web.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView v, android.webkit.WebResourceRequest r) {
                return !r.getUrl().toString().startsWith(servidor + "/");
            }
        });
        setContentView(web);
        pantallaCompleta();
        abrir();
    }

    private void pantallaCompleta() {
        WindowInsetsController c = getWindow().getInsetsController();
        if (c != null) {
            c.hide(WindowInsets.Type.statusBars() | WindowInsets.Type.navigationBars());
            c.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
        }
    }

    private void mensaje(String t) {
        TextView v = new TextView(this);
        v.setText(Idioma.t(t));
        v.setTextColor(0xFFFFF6EE);
        v.setTextSize(20);
        v.setPadding(48, 48, 48, 48);
        v.setBackgroundColor(Color.BLACK);
        setContentView(v);
    }

    private void abrir() {
        Ajustes a = new Ajustes(this);
        if (!a.vinculado()) { mensaje("Este equipo no está vinculado a Crewdeck."); return; }
        new Thread(() -> {
            Red.Respuesta r = Red.pedir("POST", a.servidor() + "/api/equipo-agente/monitor", a.token(), new org.json.JSONObject(), 20);
            h.post(() -> {
                if (r.bien() && r.json != null) {
                    web.loadUrl(a.servidor() + "/api/monitor/entrar?c=" + r.json.optString("entrada"));
                } else if (r.codigo == 0) {
                    mensaje("Sin conexión con Crewdeck. Reintentando…");
                    h.postDelayed(() -> { setContentView(web); abrir(); }, 15_000);
                } else {
                    mensaje(r.error());
                }
            });
        }).start();
    }

    @Override
    public void onWindowFocusChanged(boolean foco) {
        super.onWindowFocusChanged(foco);
        if (foco) pantallaCompleta();
    }

    @Override
    protected void onDestroy() {
        h.removeCallbacksAndMessages(null);
        if (web != null) web.destroy();
        super.onDestroy();
    }
}
