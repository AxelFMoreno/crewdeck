package app.crewdeck;

import android.content.Context;
import android.content.SharedPreferences;
import com.wireguard.android.backend.GoBackend;
import com.wireguard.android.backend.Statistics;
import com.wireguard.android.backend.Tunnel;
import com.wireguard.config.Config;
import com.wireguard.config.InetNetwork;
import com.wireguard.config.Interface;
import com.wireguard.config.Peer;
import com.wireguard.crypto.Key;
import com.wireguard.crypto.KeyPair;
import java.net.InetAddress;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Encargo 68c: el modo VPN de la app con la VPN de Crewdeck (contrato en PLAN-FASE7 §68).
 *
 * - **Claves:** el teléfono genera su par de WireGuard al conectarse con un código; la clave privada se guarda sellada
 *   con el Keystore y **nunca sale del teléfono**. El núcleo solo recibe la pública (`clave_wg`).
 * - **Camino:** si Crewdeck tiene una dirección pública (`endpoint`), primero UDP directo; si en 5 s no hay saludo de
 *   WireGuard, por el WebSocket del túnel (`PuenteWs`), con el par apuntando a `127.0.0.1:<puerto del puente>`.
 * - La propia app queda fuera del túnel (así el WebSocket y el panel no se meten en la VPN).
 * - Para que Android la mantenga siempre encendida: Ajustes de Android → VPN → Crewdeck → «VPN siempre activa».
 */
final class Vpn {
    private Vpn() { }

    private static GoBackend backend;
    private static PuenteWs puente;
    private static volatile String estado = "apagada", detalle = "";
    private static final Tunnel TUNEL = new Tunnel() {
        @Override public String getName() { return "crewdeck"; }
        @Override public void onStateChange(Tunnel.State s) { if (s == Tunnel.State.DOWN && !"apagada".equals(estado)) poner("apagada", ""); }
    };

    private static SharedPreferences p(Context c) { return c.getSharedPreferences("vpn", Context.MODE_PRIVATE); }

    private static synchronized GoBackend backend(Context c) {
        if (backend == null) backend = new GoBackend(c.getApplicationContext());
        return backend;
    }

    private static void poner(String e, String d) { estado = e; detalle = d == null ? "" : d; }

    /** apagada, conectando, directa, tunel, reconectando, sin-permiso, error. */
    static String estado() { return estado; }
    static String detalle() { return detalle; }

    /** ¿Tiene este teléfono la VPN de Crewdeck (el servidor le dio un par)? */
    static boolean disponible(Context c) { return !p(c).getString("config", "").isEmpty() && !Ajustes.abrir(p(c).getString("privada", "")).isEmpty(); }

    static boolean todoElTrafico(Context c) { return p(c).getBoolean("todo", false); }
    static void ponerTodo(Context c, boolean si) { p(c).edit().putBoolean("todo", si).apply(); }

    /** Al conectar con un código: un par nuevo. La privada queda pendiente hasta saber si el servidor dio la VPN. */
    static String clavePublicaNueva(Context c) {
        KeyPair k = new KeyPair();
        p(c).edit().putString("pendiente", Ajustes.sellar(k.getPrivateKey().toBase64())).commit();
        return k.getPublicKey().toBase64();
    }

    /** Respuesta de `POST /api/dispositivos/conectar`: con `vpn`, guarda la configuración; sin ella, la olvida. */
    static void alConectar(Context c, JSONObject vpn) {
        SharedPreferences.Editor e = p(c).edit();
        String pend = p(c).getString("pendiente", "");
        if (vpn != null && vpn.has("direccion") && !pend.isEmpty()) e.putString("privada", pend).putString("config", vpn.toString());
        else e.remove("privada").remove("config");
        e.remove("pendiente").commit();
        if (vpn == null) apagar(c);
    }

    static void olvidar(Context c) {
        apagar(c);
        p(c).edit().clear().commit();
    }

    /** Hace falta haber pasado por `VpnService.prepare` (lo hace Principal). Bloquea: llamar fuera del hilo principal. */
    static synchronized void encender(Context c) {
        try {
            JSONObject v = new JSONObject(p(c).getString("config", "{}"));
            String priv = Ajustes.abrir(p(c).getString("privada", ""));
            if (priv.isEmpty() || !v.has("direccion")) { poner("error", "Este teléfono no tiene la VPN: conéctalo otra vez con un código que la incluya"); return; }
            poner("conectando", "");
            String directo = v.optString("endpoint", "");
            if (!directo.isEmpty() && !"null".equals(directo)) {
                levantar(c, v, priv, directo);
                if (saludo(c, v, 5000)) { poner("directa", directo); return; }
            }
            String[] urls = urlsWs(c, v);
            String ws = urls.length > 0 ? urls[0] : "";
            if (ws.isEmpty()) { apagarTunel(c); poner("error", "No hay cómo llegar: Crewdeck no tiene dirección pública ni túnel"); return; }
            pararPuente();
            puente = new PuenteWs(urls, Fotos.token(c), (que, d) -> {
                if ("conectado".equals(que)) poner("tunel", d);
                else if ("sin-permiso".equals(que)) { apagarTunel(c); poner("sin-permiso", d); }
                else poner("reconectando", d);
            });
            levantar(c, v, priv, "127.0.0.1:" + puente.puerto());
            poner("tunel", ws);
        } catch (Exception e) {
            apagarTunel(c);
            pararPuente();
            poner("error", e.getMessage() == null ? e.toString() : e.getMessage());
        }
    }

    /**
     * Por orden: el dominio del túnel (fuera de casa) y la dirección con que se conectó el teléfono (en casa, o si el
     * dominio no responde). El puente prueba una y, si falla, la otra.
     */
    static String[] urlsWs(Context c, JSONObject v) {
        java.util.LinkedHashSet<String> l = new java.util.LinkedHashSet<>();
        String pub = v.optString("ws_publico", "");
        if (!pub.isEmpty() && !"null".equals(pub)) l.add(pub);
        String s = Fotos.servidor(c);
        if (!s.isEmpty()) l.add(s.replaceFirst("^http", "ws") + v.optString("ws", "/api/vpn/ws"));
        return l.toArray(new String[0]);
    }

    private static void levantar(Context c, JSONObject v, String priv, String endpoint) throws Exception {
        Interface.Builder i = new Interface.Builder()
                .parsePrivateKey(priv)
                .addAddress(InetNetwork.parse(v.getString("direccion")))
                .excludeApplication(c.getPackageName());
        JSONArray dns = v.optJSONArray("dns");
        if (dns != null) for (int k = 0; k < dns.length(); k++) i.addDnsServer(InetAddress.getByName(dns.getString(k)));
        Peer.Builder par = new Peer.Builder()
                .parsePublicKey(v.getString("clave_servidor"))
                .parseEndpoint(endpoint)
                .setPersistentKeepalive(v.optInt("keepalive", 25));
        if (todoElTrafico(c)) {
            par.addAllowedIp(InetNetwork.parse("0.0.0.0/0")).addAllowedIp(InetNetwork.parse("::/0"));
        } else {
            JSONArray r = v.getJSONArray("permitidas");
            for (int k = 0; k < r.length(); k++) par.addAllowedIp(InetNetwork.parse(r.getString(k)));
        }
        Config conf = new Config.Builder().setInterface(i.build()).addPeer(par.build()).build();
        backend(c).setState(TUNEL, Tunnel.State.UP, conf);
    }

    /** ¿Hubo saludo de WireGuard con el servidor en este tiempo? */
    private static boolean saludo(Context c, JSONObject v, long ms) {
        long fin = System.currentTimeMillis() + ms;
        try {
            Key srv = Key.fromBase64(v.getString("clave_servidor"));
            while (System.currentTimeMillis() < fin) {
                Statistics s = backend(c).getStatistics(TUNEL);
                Statistics.PeerStats ps = s.peer(srv);
                if (ps != null && ps.latestHandshakeEpochMillis() > 0) return true;
                Thread.sleep(250);
            }
        } catch (Exception ignorar) { }
        return false;
    }

    private static void apagarTunel(Context c) {
        try { backend(c).setState(TUNEL, Tunnel.State.DOWN, null); } catch (Exception ignorar) { }
    }

    private static void pararPuente() {
        if (puente != null) { puente.parar(); puente = null; }
    }

    static synchronized void apagar(Context c) {
        apagarTunel(c);
        pararPuente();
        poner("apagada", "");
    }

    /** Texto para la pantalla. */
    static String texto() {
        switch (estado) {
            case "conectando": return "Conectando…";
            case "directa": return "Encendida, directa por " + detalle + ".";
            case "tunel": return "Encendida, por el túnel de Crewdeck (sin abrir puertos).";
            case "reconectando": return "Se cortó la conexión con Crewdeck; reintentando…";
            case "sin-permiso": return detalle + ". Pide un código nuevo con «También como VPN».";
            case "error": return "No se pudo encender: " + detalle;
            default: return "Apagada.";
        }
    }
}
