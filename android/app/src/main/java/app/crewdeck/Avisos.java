package app.crewdeck;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;
import android.webkit.CookieManager;

import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;

/**
 * Avisos de los agentes como notificaciones del teléfono (X6): escucha `GET /api/avisos/eventos` (SSE) con la sesión
 * del panel. Crewdeck ya filtra por las salas y los tipos que eligió el usuario. Si la sesión caduca, avisa una vez.
 */
public class Avisos extends Service {
    static final String CANAL = "avisos", CANAL_FIJO = "avisos-activos";
    static volatile String estado = "Apagados";
    private volatile boolean seguir = true;
    private Thread hilo;
    private volatile HttpURLConnection con;
    private int siguiente = 100;

    static void arrancar(Context c) {
        c.startForegroundService(new Intent(c, Avisos.class));
    }

    static String cookie(String servidor) {
        try {
            String c = CookieManager.getInstance().getCookie(servidor);
            return c == null ? "" : c;
        } catch (Exception e) {
            return "";
        }
    }

    static boolean haySesion(String servidor) {
        return cookie(servidor).contains("crewdeck_sesion=");
    }

    @Override
    public IBinder onBind(Intent i) { return null; }

    @Override
    public void onCreate() {
        Idioma.iniciar(this);
        super.onCreate();
        NotificationManager nm = getSystemService(NotificationManager.class);
        nm.createNotificationChannel(new NotificationChannel(CANAL, Idioma.t("Avisos de los agentes"), NotificationManager.IMPORTANCE_HIGH));
        nm.createNotificationChannel(new NotificationChannel(CANAL_FIJO, Idioma.t("Avisos activos"), NotificationManager.IMPORTANCE_MIN));
        Notification n = new Notification.Builder(this, CANAL_FIJO)
                .setSmallIcon(R.drawable.icono)
                .setContentTitle(Idioma.t("Crewdeck"))
                .setContentText(Idioma.t("Recibiendo los avisos de los agentes"))
                .setOngoing(true)
                .setContentIntent(PendingIntent.getActivity(this, 1, new Intent(this, Panel.class), PendingIntent.FLAG_IMMUTABLE))
                .build();
        if (Build.VERSION.SDK_INT >= 34) startForeground(2, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        else startForeground(2, n);
        hilo = new Thread(this::bucle, "avisos");
        hilo.start();
    }

    @Override
    public int onStartCommand(Intent i, int f, int id) { return START_STICKY; }

    @Override
    public void onDestroy() {
        seguir = false;
        HttpURLConnection c = con;
        if (c != null) c.disconnect();
        if (hilo != null) hilo.interrupt();
        estado = "Apagados";
        super.onDestroy();
    }

    private void bucle() {
        Ajustes a = new Ajustes(this);
        long espera = 5_000;
        while (seguir) {
            String servidor = a.panelServidor();
            if (servidor.isEmpty() || !a.panelAvisos()) { stopSelf(); return; }
            String ck = cookie(servidor);
            if (!ck.contains("crewdeck_sesion=")) { sinSesion(); return; }
            try {
                HttpURLConnection c = (HttpURLConnection) new URL(servidor + "/api/avisos/eventos").openConnection();
                con = c;
                c.setConnectTimeout(15_000);
                c.setReadTimeout(120_000);
                c.setRequestProperty("Cookie", ck);
                c.setRequestProperty("Accept", "text/event-stream");
                int cod = c.getResponseCode();
                if (cod == 401) { sinSesion(); return; }
                if (cod != 200) throw new Exception("HTTP " + cod);
                if (a.avisosPorEncender() && encenderEnServidor(servidor, ck)) a.avisosEncendidos();
                estado = "Recibiendo";
                espera = 5_000;
                BufferedReader r = new BufferedReader(new InputStreamReader(c.getInputStream(), StandardCharsets.UTF_8));
                String linea, evento = "";
                StringBuilder datos = new StringBuilder();
                while (seguir && (linea = r.readLine()) != null) {
                    if (linea.isEmpty()) {
                        if ("aviso".equals(evento) && datos.length() > 0) mostrar(new JSONObject(datos.toString()));
                        evento = "";
                        datos.setLength(0);
                    } else if (linea.startsWith("event:")) evento = linea.substring(6).trim();
                    else if (linea.startsWith("data:")) datos.append(linea.substring(5).trim());
                }
            } catch (Exception e) {
                estado = "Sin conexión; reintentando";
            }
            if (!seguir) return;
            try { Thread.sleep(espera); } catch (InterruptedException e) { return; }
            espera = Math.min(espera * 2, 120_000);
        }
    }

    /**
     * Que Crewdeck mande los avisos a este usuario (su preferencia «activo» del panel). Se hace una vez al activarlos en
     * la app, y en cuanto hay sesión: si se activaron antes de iniciar sesión, antes no llegaba ninguno.
     */
    static boolean encenderEnServidor(String servidor, String ck) {
        try {
            HttpURLConnection c = (HttpURLConnection) new URL(servidor + "/api/yo/avisos").openConnection();
            c.setRequestMethod("PUT");
            c.setConnectTimeout(10_000);
            c.setReadTimeout(10_000);
            c.setDoOutput(true);
            c.setRequestProperty("Cookie", ck);
            c.setRequestProperty("Content-Type", "application/json");
            c.getOutputStream().write("{\"activo\":true}".getBytes(StandardCharsets.UTF_8));
            int cod = c.getResponseCode();
            c.disconnect();
            return cod == 200;
        } catch (Exception e) {
            return false;
        }
    }

    private void sinSesion() {
        estado = "Inicia sesión en el panel";
        notificar(9, "Crewdeck", "Tu sesión del panel caducó: ábrelo e inicia sesión para seguir recibiendo avisos.", "");
        stopSelf();
    }

    static String titulo(JSONObject d) {
        String ag = d.optString("agente", "Un agente"), sala = d.optString("sala_nombre", "");
        String en = sala.isEmpty() ? "" : " · " + sala;
        switch (d.optString("tipo")) {
            case "aprobacion": return ag + " pide permiso" + en;
            case "limite": return "Límite de uso" + en;
            case "pausa": return "Sala en pausa" + en;
            case "error": return ag + ": algo falló" + en;
            case "seguridad": return "Alerta de seguridad de Crewdeck";
            default: return ag + " respondió" + en;
        }
    }

    private void mostrar(JSONObject d) {
        String texto = d.optString("texto", "");
        if (texto.length() > 300) texto = texto.substring(0, 300) + "…";
        long sala = d.optLong("sala", 0);
        // Prueba real del 25-dic: con el chat abierto y conversando también llegaba la notificación de cada respuesta.
        String tipo = d.optString("tipo");
        if (!"aprobacion".equals(tipo) && !"seguridad".equals(tipo) && Panel.salaAbierta(sala)) return;
        notificar(siguiente++, titulo(d), texto, sala > 0 ? "#/chat/" + sala : "");
        if (siguiente > 10_000) siguiente = 100;
    }

    private void notificar(int id, String titulo, String texto, String ruta) {
        Intent abrir = new Intent(this, Panel.class).putExtra("ruta", ruta).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP);
        Notification n = new Notification.Builder(this, CANAL)
                .setSmallIcon(R.drawable.icono)
                .setContentTitle(Idioma.t(titulo))
                .setContentText(Idioma.t(texto))
                .setStyle(new Notification.BigTextStyle().bigText(Idioma.t(texto)))
                .setAutoCancel(true)
                // Con la pantalla bloqueada solo se ve el título (quién y qué pasó), no el mensaje ni los comandos.
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(new Notification.Builder(this, CANAL).setSmallIcon(R.drawable.icono).setContentTitle(Idioma.t(titulo)).build())
                .setContentIntent(PendingIntent.getActivity(this, id, abrir, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT))
                .build();
        getSystemService(NotificationManager.class).notify(id, n);
    }
}
