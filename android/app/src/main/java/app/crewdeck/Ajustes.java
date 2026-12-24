package app.crewdeck;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;

import java.nio.charset.StandardCharsets;
import java.security.KeyStore;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * Ajustes de la app. El token del agente y los datos del vigilante (token del bot de Telegram) se guardan cifrados con
 * una llave del Keystore de Android que no sale del teléfono: copiar los archivos de la app a otro equipo no sirve.
 */
final class Ajustes {
    private static final String LLAVE = "crewdeck-ajustes";
    private final SharedPreferences p;

    Ajustes(Context c) {
        p = c.getSharedPreferences("crewdeck", Context.MODE_PRIVATE);
    }

    String servidor() { return p.getString("servidor", ""); }
    String nombre() { return p.getString("nombre", ""); }
    String modos() { return p.getString("modos", "vigilante"); }
    long id() { return p.getLong("id", 0); }
    String token() { return abrir(p.getString("token", "")); }
    String vigilante() { return abrir(p.getString("vigilante", "")); }
    String vigilanteV() { return p.getString("vigilante_v", ""); }
    boolean vinculado() { return !servidor().isEmpty() && !token().isEmpty(); }

    void vincular(String servidor, String token, long id, String nombre, String modos) {
        p.edit().putString("servidor", servidor).putString("token", sellar(token)).putLong("id", id)
                .putString("nombre", nombre).putString("modos", modos).apply();
    }

    /** Misma vinculación en otra dirección (de http a https, punto 7). */
    void cambiarServidor(String servidor) { p.edit().putString("servidor", servidor).commit(); }

    void ponerVigilante(String v, String json) {
        p.edit().putString("vigilante_v", v).putString("vigilante", json == null ? "" : sellar(json)).apply();
    }

    /** Desvincular el equipo: el panel y sus avisos se quedan. */
    void olvidar() {
        p.edit().remove("servidor").remove("token").remove("id").remove("nombre").remove("modos").remove("vigilante").remove("vigilante_v").apply();
    }

    // Panel de Crewdeck en la app (X6): puede ser otro Crewdeck distinto al del equipo.
    String panelServidor() { return p.getString("panel_servidor", ""); }
    boolean panelAvisos() { return p.getBoolean("panel_avisos", false); }
    void ponerPanel(String servidor) { p.edit().putString("panel_servidor", servidor).apply(); }
    // Al activarlos se marca «por encender en el servidor»: el servicio de avisos lo hace en cuanto haya sesión.
    void ponerAvisos(boolean si) { p.edit().putBoolean("panel_avisos", si).putBoolean("avisos_por_encender", si).apply(); }
    boolean avisosPorEncender() { return p.getBoolean("avisos_por_encender", false); }
    void avisosEncendidos() { p.edit().remove("avisos_por_encender").apply(); }
    void quitarPanel() { p.edit().remove("panel_servidor").remove("panel_avisos").remove("avisos_por_encender").apply(); }

    // Crewdeck Lite (parte 3): este teléfono es el servidor. `servidor_red` = abierto a la red de casa.
    /** Qué eligió al abrir la app la primera vez: este teléfono como servidor (Lite) o ya tiene un Crewdeck. */
    boolean lite() { return p.getBoolean("lite", false); }
    boolean cliente() { return p.getBoolean("cliente", false); }
    void ponerLite(boolean si) { p.edit().putBoolean("lite", si).putBoolean("cliente", !si).commit(); }
    void ponerCliente() { p.edit().putBoolean("cliente", true).commit(); }
    /** Bienvenida «Solo quiero entrar a mi casa desde fuera» (encargo 68): la app empieza por la VPN. */
    boolean soloVpn() { return p.getBoolean("solo_vpn", false); }
    void ponerSoloVpn(boolean si) { p.edit().putBoolean("solo_vpn", si).commit(); }
    /** Bienvenida «Monitorear mis servidores» (rediseño 2026-12-23): falta vincularlo como equipo con el monitor. */
    boolean monitorear() { return p.getBoolean("monitorear", false); }
    void ponerMonitorear(boolean si) { p.edit().putBoolean("monitorear", si).putBoolean("cliente", true).commit(); }
    /** «Elegir otra opción» antes de conectar nada: vuelve a la bienvenida de los tres caminos. */
    void quitarEleccion() { p.edit().remove("cliente").remove("solo_vpn").remove("monitorear").commit(); }
    /**
     * Al pasar a una computadora (L4) se guarda el vínculo del teléfono consigo mismo («Este teléfono»): si vuelve a ser
     * el servidor, su núcleo lo sigue reconociendo con ese token.
     */
    void guardarVinculoLocal() {
        p.edit().putString("lite_token", sellar(token())).putLong("lite_id", id()).putString("lite_nombre", nombre()).commit();
    }

    boolean recuperarVinculoLocal(String direccion) {
        String t = abrir(p.getString("lite_token", ""));
        if (t.isEmpty()) return false;
        vincular(direccion, t, p.getLong("lite_id", 0), p.getString("lite_nombre", "Este teléfono"), "vigilante");
        return true;
    }

    void olvidarVinculoLocal() { p.edit().remove("lite_token").remove("lite_id").remove("lite_nombre").commit(); }

    boolean servidorActivo() { return p.getBoolean("servidor_activo", false); }
    boolean servidorRed() { return p.getBoolean("servidor_red", false); }
    void ponerServidorActivo(boolean si) { p.edit().putBoolean("servidor_activo", si).commit(); }
    void ponerServidorRed(boolean si) { p.edit().putBoolean("servidor_red", si).commit(); }

    // ---------- Cifrado con el Keystore ----------

    private static SecretKey llave() throws Exception {
        KeyStore ks = KeyStore.getInstance("AndroidKeyStore");
        ks.load(null);
        if (ks.containsAlias(LLAVE)) return (SecretKey) ks.getKey(LLAVE, null);
        KeyGenerator g = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        g.init(new KeyGenParameterSpec.Builder(LLAVE, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256).build());
        return g.generateKey();
    }

    static String sellar(String plano) {
        if (plano == null || plano.isEmpty()) return "";
        try {
            Cipher c = Cipher.getInstance("AES/GCM/NoPadding");
            c.init(Cipher.ENCRYPT_MODE, llave());
            byte[] iv = c.getIV();
            byte[] ct = c.doFinal(plano.getBytes(StandardCharsets.UTF_8));
            return Base64.encodeToString(iv, Base64.NO_WRAP) + ":" + Base64.encodeToString(ct, Base64.NO_WRAP);
        } catch (Exception e) {
            return "";
        }
    }

    static String abrir(String sellado) {
        if (sellado == null || !sellado.contains(":")) return "";
        try {
            String[] x = sellado.split(":", 2);
            Cipher c = Cipher.getInstance("AES/GCM/NoPadding");
            c.init(Cipher.DECRYPT_MODE, llave(), new GCMParameterSpec(128, Base64.decode(x[0], Base64.NO_WRAP)));
            return new String(c.doFinal(Base64.decode(x[1], Base64.NO_WRAP)), StandardCharsets.UTF_8);
        } catch (Exception e) {
            return "";
        }
    }
}
