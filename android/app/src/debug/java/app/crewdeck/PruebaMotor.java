package app.crewdeck;

import android.app.Activity;
import android.os.Bundle;
import android.util.Log;
import android.view.WindowManager;
import android.widget.ScrollView;
import android.widget.TextView;

import java.io.File;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.concurrent.TimeUnit;

/**
 * Prueba del motor (B1) en un teléfono o emulador: prepara Alpine, instala dufs con apk y comprueba que responde en su puerto.
 *   adb shell am start -n app.crewdeck/.PruebaMotor ; adb logcat -s PruebaMotor
 * Todo lo que arranca lo para al terminar, y dufs escucha solo en el propio teléfono.
 */
public class PruebaMotor extends Activity {
    private static final int PUERTO = 15999;
    private static boolean corriendo = false;
    private TextView v;
    private int mal = 0;

    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        v = new TextView(this);
        v.setPadding(32, 64, 32, 32);
        ScrollView s = new ScrollView(this);
        s.addView(v);
        setContentView(s);
        if (corriendo) { di("Ya hay una prueba en marcha"); return; }
        corriendo = true;
        new Thread(() -> { try { probar(); } finally { corriendo = false; } }, "prueba-motor").start();
    }

    private void di(String t) {
        Log.i("PruebaMotor", t);
        runOnUiThread(() -> v.append(t + "\n"));
    }

    private boolean ok(boolean c, String t) {
        if (!c) mal++;
        di((c ? "bien · " : "MAL · ") + t);
        return c;
    }

    private static String cola(String t) { t = t.trim(); return t.length() > 600 ? "…" + t.substring(t.length() - 600) : t; }

    private static int pedir(String ruta) {
        try {
            HttpURLConnection h = (HttpURLConnection) new URL("http://127.0.0.1:" + PUERTO + ruta).openConnection();
            h.setConnectTimeout(1000);
            h.setReadTimeout(3000);
            int r = h.getResponseCode();
            try (InputStream i = r < 400 ? h.getInputStream() : h.getErrorStream()) { while (i != null && i.read() >= 0) { } }
            h.disconnect();
            return r;
        } catch (Exception e) { return 0; }
    }

    private void probar() {
        Motor m = new Motor(this);
        java.lang.Process p = null;
        File pid = new File(getFilesDir(), "prueba-dufs.pid"), reg = new File(getFilesDir(), "prueba-dufs.log");
        try {
            String no = m.noApto();
            if (!ok(no == null, "teléfono apto" + (no == null ? "" : ": " + no))) return;
            long t = System.currentTimeMillis();
            m.preparar();
            ok(m.listo(), "Alpine " + Motor.ALPINE + " preparado en " + (System.currentTimeMillis() - t) + " ms");
            Motor.Resultado r = m.ejecutar(30, "/bin/cat", "/etc/alpine-release");
            if (!ok(r.bien() && r.salida.trim().equals(Motor.ALPINE), "un programa de Alpine ve su propia raíz: " + r.codigo + " " + cola(r.salida))) return;
            r = m.ejecutar(30, "/bin/sh", "-c", "id -u; exit 7");
            ok(r.codigo == 7 && r.salida.trim().equals("0"), "cree ser root y devuelve su código de salida: " + r.codigo + " " + cola(r.salida));
            t = System.currentTimeMillis();
            r = m.ejecutar(3, "/bin/sleep", "60");
            ok(r.codigo == -1 && System.currentTimeMillis() - t < 10_000, "una orden que no acaba se corta a tiempo");
            t = System.currentTimeMillis();
            r = m.ejecutar(300, "/sbin/apk", "add", "--no-cache", "dufs");
            if (!ok(r.bien(), "apk instala dufs (" + (System.currentTimeMillis() - t) + " ms): " + r.codigo + " " + cola(r.salida))) return;
            ok(pedir("/") == 0, "el puerto está libre antes de encender");
            reg.delete();
            p = m.lanzar(reg, pid, "/usr/bin/dufs", "-b", "127.0.0.1", "-p", String.valueOf(PUERTO), "-a", "prueba:prueba@/:rw", "/etc");
            int c = 0;
            for (int i = 0; i < 40 && c == 0 && p.isAlive(); i++) { Thread.sleep(500); c = pedir("/"); }
            ok(c == 401, "dufs responde en su puerto y pide contraseña: " + c);
            Motor.parar(p, pid);
            boolean fin = p.waitFor(5, TimeUnit.SECONDS);
            Thread.sleep(500);
            ok(fin && pedir("/") == 0, "al pararlo no queda nada escuchando");
        } catch (Exception e) {
            ok(false, "error: " + e);
        } finally {
            if (p != null && p.isAlive()) Motor.parar(p, pid);
            pid.delete();
            try {
                if (mal > 0 && reg.isFile()) di("registro de dufs: " + cola(new String(java.nio.file.Files.readAllBytes(reg.toPath()), "UTF-8")));
            } catch (Exception ignorar) { }
            di(mal == 0 ? "TODO BIEN" : "FALLOS: " + mal);
        }
    }
}
